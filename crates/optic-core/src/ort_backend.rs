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
pub use crate::models::ModelOutput;
use crate::models::{model_table, tensor_spec_from_dims, ModelEntry, ModelInput};
use crate::pixel::{TensorLayout, TensorSpec};
use optic_protocol::Modality;
use ort::environment::GlobalThreadPoolOptions;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::ValueType;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct OrtConfig {
    pub model_dir: PathBuf,
    pub intra_threads: usize,
    pub inter_threads: usize,
}

impl Default for OrtConfig {
    fn default() -> Self {
        Self {
            model_dir: crate::models::default_model_dir(),
            intra_threads: std::env::var("OPTIC_ORT_INTRA")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(4),
            inter_threads: 1,
        }
    }
}

/// One loaded ONNX session with its probed input description.
pub struct LoadedModel {
    pub modality: Modality,
    pub file: &'static str,
    pub session: Session,
    pub input_name: String,
    /// Input dimensions reported by the model (dynamic dims are `-1`).
    pub input_dims: Vec<i64>,
    /// Probed image input spec (`None` for vector-input models such as the blendshape MLP).
    pub input_spec: Option<TensorSpec>,
    pub output_names: Vec<String>,
}

impl LoadedModel {
    /// Run one image tensor (layout and length taken from the probed spec).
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
        self.run(&shape, input)
    }

    /// Run an arbitrary `f32` input tensor and copy every output into owned buffers.
    pub fn run(&self, shape: &[i64], input: &[f32]) -> Result<Vec<ModelOutput>, EngineError> {
        let tensor = ort::value::Tensor::from_array((shape.to_vec(), input))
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

/// Commit the process-global ORT environment once with a shared intra-op thread pool.
///
/// Without it every session spawns its own intra/inter threads (HeadEye = 3 sessions x 5 threads);
/// with a global pool ort disables the per-session threads and all sessions share one pool.
fn init_shared_thread_pool(intra: usize, inter: usize) -> Result<(), String> {
    static DONE: OnceLock<Result<(), String>> = OnceLock::new();
    DONE.get_or_init(|| {
        let options = GlobalThreadPoolOptions::default()
            .with_intra_threads(intra.max(1))
            .map_err(|e| format!("thread pool intra: {e}"))?
            .with_inter_threads(inter.max(1))
            .map_err(|e| format!("thread pool inter: {e}"))?
            .with_spin_control(true)
            .map_err(|e| format!("thread pool spin: {e}"))?;
        ort::init()
            .with_name("opticbus")
            .with_telemetry(false)
            .with_global_thread_pool(options)
            .commit()
            .map(|_| ())
            .map_err(|e| format!("ort environment: {e}"))
    })
    .clone()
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

    fn build_session(&self, path: &Path) -> Result<Session, String> {
        init_shared_thread_pool(self.config.intra_threads, self.config.inter_threads)?;
        let build = || -> Result<Session, ort::Error> {
            Ok(Session::builder()?
                .with_optimization_level(GraphOptimizationLevel::Level3)?
                .with_intra_threads(self.config.intra_threads)?
                .with_inter_threads(self.config.inter_threads)?
                .with_memory_pattern(false)?
                .with_parallel_execution(false)?
                .with_intra_op_spinning(true)?
                .with_config_entry("session.use_env_allocators", "1")?
                .commit_from_file(path)?)
        };
        build().map_err(|e| e.to_string())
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
        let input_dims = match &input.input_type {
            ValueType::Tensor { dimensions, .. } => dimensions.clone(),
            other => {
                return Err(EngineError::BackendFailure(format!(
                    "{} input is not a tensor: {other:?}",
                    entry.file
                )))
            }
        };
        let input_spec = match entry.input {
            ModelInput::Image { order, unit_range } => Some(
                tensor_spec_from_dims(&input_dims, order, unit_range, entry.fallback).ok_or_else(|| {
                    EngineError::BackendFailure(format!(
                        "{} has unsupported input dims {input_dims:?}",
                        entry.file
                    ))
                })?,
            ),
            ModelInput::Vector => None,
        };
        let output_names: Vec<String> = session.outputs.iter().map(|o| o.name.clone()).collect();
        Ok(LoadedModel {
            modality,
            file: entry.file,
            session,
            input_name,
            input_dims,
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
