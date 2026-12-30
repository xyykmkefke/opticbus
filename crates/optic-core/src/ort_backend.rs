//! Optional ONNX Runtime backend (`ort-backend` feature).
//!
//! Wraps `ort` 2.0.0-rc.9 (ONNX Runtime 1.20.x, `load-dynamic`) behind the engine's
//! [`InferenceBackend`] trait: one session group per modality, configured for low-latency
//! single-stream CPU inference (2 intra-op threads, 1 inter-op thread, memory pattern off,
//! sequential execution, graph optimization level 3). Image input layout and colour order are
//! probed from each model's first input instead of being hard-coded.
//!
//! Runtime verification needs `models/*.onnx` and `onnxruntime.dll` (see `models/README.md`);
//! until those exist only the pure helpers in this module are unit-tested.

use crate::engine::{EngineError, InferenceBackend};
use crate::pixel::{ColorOrder, TensorLayout, TensorSpec};
use optic_protocol::Modality;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::ValueType;
use std::path::{Path, PathBuf};

pub const FACE_DETECTOR: &str = "face_detection_yunet_2026may.onnx";
pub const FACE_LANDMARKER: &str = "face_landmarker_v2.onnx";
pub const FACE_BLENDSHAPES: &str = "face_blendshapes.onnx";
pub const PALM_DETECTOR: &str = "palm_detection.onnx";
pub const HAND_LANDMARKER: &str = "hand_landmarker.onnx";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ModelInput {
    /// Image tensor fed from the pixel pipeline; the spec is probed from the model.
    Image { order: ColorOrder, unit_range: bool },
    /// Vector input built from landmarks (blendshape MLP); no image spec.
    Vector,
}

#[derive(Copy, Clone, Debug)]
pub struct ModelEntry {
    pub file: &'static str,
    pub input: ModelInput,
}

/// Models loaded for a modality, in load order.
pub fn model_table(modality: Modality) -> &'static [ModelEntry] {
    const FACE_DETECT: ModelEntry = ModelEntry {
        file: FACE_DETECTOR,
        input: ModelInput::Image {
            order: ColorOrder::Bgr,
            unit_range: false,
        },
    };
    const FACE_LM: ModelEntry = ModelEntry {
        file: FACE_LANDMARKER,
        input: ModelInput::Image {
            order: ColorOrder::Rgb,
            unit_range: true,
        },
    };
    const BLENDSHAPES: ModelEntry = ModelEntry {
        file: FACE_BLENDSHAPES,
        input: ModelInput::Vector,
    };
    const PALM: ModelEntry = ModelEntry {
        file: PALM_DETECTOR,
        input: ModelInput::Image {
            order: ColorOrder::Rgb,
            unit_range: true,
        },
    };
    const HAND: ModelEntry = ModelEntry {
        file: HAND_LANDMARKER,
        input: ModelInput::Image {
            order: ColorOrder::Rgb,
            unit_range: true,
        },
    };
    match modality {
        Modality::Guard => &[FACE_DETECT],
        Modality::HeadEye => &[FACE_LM, BLENDSHAPES],
        Modality::Hand => &[PALM, HAND],
        Modality::Idle => &[],
    }
}

/// Build the tensor spec for a model input from its ONNX dimensions.
///
/// Accepts `[1, 3, H, W]` (NCHW) and `[1, H, W, 3]` (NHWC) with static spatial dimensions and
/// returns `None` for anything else (dynamic dims, non-3-channel input), so the caller can reject
/// the model loudly instead of feeding it the wrong layout.
pub fn tensor_spec_from_dims(
    dims: &[i64],
    order: ColorOrder,
    unit_range: bool,
) -> Option<TensorSpec> {
    match *dims {
        [1, 3, h, w] if h > 0 && w > 0 => Some(TensorSpec {
            width: w as usize,
            height: h as usize,
            layout: TensorLayout::Nchw,
            order,
            unit_range,
        }),
        [1, h, w, 3] if h > 0 && w > 0 => Some(TensorSpec {
            width: w as usize,
            height: h as usize,
            layout: TensorLayout::Nhwc,
            order,
            unit_range,
        }),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct OrtConfig {
    pub model_dir: PathBuf,
    pub intra_threads: usize,
    pub inter_threads: usize,
}

impl Default for OrtConfig {
    fn default() -> Self {
        Self {
            model_dir: PathBuf::from("models"),
            intra_threads: 2,
            inter_threads: 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModelOutput {
    pub name: String,
    pub dims: Vec<i64>,
    pub data: Vec<f32>,
}

/// One loaded ONNX session with its probed input description.
pub struct LoadedModel {
    pub modality: Modality,
    pub file: &'static str,
    pub session: Session,
    pub input_name: String,
    /// Probed image input spec (`None` for vector-input models such as the blendshape MLP).
    pub input_spec: Option<TensorSpec>,
    pub output_names: Vec<String>,
}

impl LoadedModel {
    /// Run one image tensor and copy every output into owned `f32` buffers.
    pub fn run_image(&self, input: &[f32]) -> Result<Vec<ModelOutput>, EngineError> {
        let spec = self
            .input_spec
            .ok_or_else(|| EngineError::BackendFailure(format!("{} has no image input", self.file)))?;
        if input.len() != spec.len() {
            return Err(EngineError::BackendFailure(format!(
                "{} expects {} floats, got {}",
                self.file,
                spec.len(),
                input.len()
            )));
        }
        let shape: Vec<i64> = match spec.layout {
            TensorLayout::Nchw => vec![1, 3, spec.height as i64, spec.width as i64],
            TensorLayout::Nhwc => vec![1, spec.height as i64, spec.width as i64, 3],
        };
        let tensor = ort::value::Tensor::from_array((shape, input))
            .map_err(|e| EngineError::BackendFailure(format!("{} input: {e}", self.file)))?;
        let inputs = ort::inputs![self.input_name.as_str() => tensor]
            .map_err(|e| EngineError::BackendFailure(format!("{} inputs: {e}", self.file)))?;
        let outputs = self
            .session
            .run(inputs)
            .map_err(|e| EngineError::BackendFailure(format!("{} run: {e}", self.file)))?;
        let mut out = Vec::with_capacity(self.output_names.len());
        for name in &self.output_names {
            let (dims, data) = outputs[name.as_str()]
                .try_extract_raw_tensor::<f32>()
                .map_err(|e| EngineError::BackendFailure(format!("{} output {name}: {e}", self.file)))?;
            out.push(ModelOutput {
                name: name.clone(),
                dims: dims.to_vec(),
                data: data.to_vec(),
            });
        }
        Ok(out)
    }
}

/// Engine backend that loads ONNX Runtime sessions from `models/`.
pub struct OrtBackend {
    config: OrtConfig,
}

impl OrtBackend {
    pub fn new(config: OrtConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &OrtConfig {
        &self.config
    }

    fn build_session(&self, path: &Path) -> Result<Session, ort::Error> {
        Session::builder()?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .with_intra_threads(self.config.intra_threads)?
            .with_inter_threads(self.config.inter_threads)?
            .with_memory_pattern(false)?
            .with_parallel_execution(false)?
            .commit_from_file(path)
    }

    fn open(&self, modality: Modality, entry: &ModelEntry) -> Result<LoadedModel, EngineError> {
        let path = self.config.model_dir.join(entry.file);
        if !path.exists() {
            return Err(EngineError::BackendUnavailable(modality));
        }
        let session = self
            .build_session(&path)
            .map_err(|e| EngineError::BackendFailure(format!("{}: {e}", entry.file)))?;
        let input = session
            .inputs
            .first()
            .ok_or_else(|| EngineError::BackendFailure(format!("{} has no inputs", entry.file)))?;
        let input_name = input.name.clone();
        let input_spec = match entry.input {
            ModelInput::Image { order, unit_range } => match &input.input_type {
                ValueType::Tensor { dimensions, .. } => {
                    let spec = tensor_spec_from_dims(dimensions, order, unit_range).ok_or_else(
                        || {
                            EngineError::BackendFailure(format!(
                                "{} has unsupported input dims {dimensions:?}",
                                entry.file
                            ))
                        },
                    )?;
                    Some(spec)
                }
                other => {
                    return Err(EngineError::BackendFailure(format!(
                        "{} input is not a tensor: {other:?}",
                        entry.file
                    )))
                }
            },
            ModelInput::Vector => None,
        };
        let output_names: Vec<String> = session.outputs.iter().map(|o| o.name.clone()).collect();
        Ok(LoadedModel {
            modality,
            file: entry.file,
            session,
            input_name,
            input_spec,
            output_names,
        })
    }
}

impl InferenceBackend for OrtBackend {
    type Session = Vec<LoadedModel>;

    fn create_session(&mut self, modality: Modality) -> Result<Self::Session, EngineError> {
        let table = model_table(modality);
        if table.is_empty() {
            return Err(EngineError::BackendUnavailable(modality));
        }
        let mut loaded = Vec::with_capacity(table.len());
        for entry in table {
            loaded.push(self.open(modality, entry)?);
        }
        Ok(loaded)
    }

    fn drop_session(&mut self, _modality: Modality, session: Self::Session) {
        // Sessions are owned by the engine; dropping the group releases the ORT sessions here.
        drop(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_probe_accepts_nchw_and_nhwc_only() {
        let nchw = tensor_spec_from_dims(&[1, 3, 256, 256], ColorOrder::Rgb, true).unwrap();
        assert_eq!(nchw, TensorSpec::face_landmarker_256());

        let nhwc = tensor_spec_from_dims(&[1, 192, 192, 3], ColorOrder::Rgb, true).unwrap();
        assert_eq!(nhwc.layout, TensorLayout::Nhwc);
        assert_eq!((nhwc.width, nhwc.height), (192, 192));

        let yunet = tensor_spec_from_dims(&[1, 3, 240, 320], ColorOrder::Bgr, false).unwrap();
        assert_eq!(yunet, TensorSpec::yunet_320x240());

        assert!(tensor_spec_from_dims(&[1, 3, -1, -1], ColorOrder::Rgb, true).is_none());
        assert!(tensor_spec_from_dims(&[1, 146, 2], ColorOrder::Rgb, true).is_none());
        assert!(tensor_spec_from_dims(&[1, 1, 256, 256], ColorOrder::Rgb, true).is_none());
    }

    #[test]
    fn model_table_matches_the_asset_list() {
        assert_eq!(model_table(Modality::Idle).len(), 0);
        assert_eq!(model_table(Modality::Guard)[0].file, FACE_DETECTOR);
        let head = model_table(Modality::HeadEye);
        assert_eq!(head[0].file, FACE_LANDMARKER);
        assert_eq!(head[1].file, FACE_BLENDSHAPES);
        assert!(matches!(head[1].input, ModelInput::Vector));
        let hand = model_table(Modality::Hand);
        assert_eq!(hand[0].file, PALM_DETECTOR);
        assert_eq!(hand[1].file, HAND_LANDMARKER);
    }

    #[test]
    fn missing_model_dir_reports_backend_unavailable() {
        let mut backend = OrtBackend::new(OrtConfig {
            model_dir: std::env::temp_dir().join("opticbus_no_such_model_dir"),
            ..OrtConfig::default()
        });
        // No ORT runtime is loaded for this path: the file check happens first.
        assert!(matches!(
            backend.create_session(Modality::HeadEye),
            Err(EngineError::BackendUnavailable(Modality::HeadEye))
        ));
    }
}
