//! Offline model asset table shared by the ORT backend and the host's `--check-models` probe.
//!
//! File names, per-modality load order, colour order/range per model and the pure input-layout
//! probe live here so they are available without the `ort-backend` feature.

use crate::pixel::{ColorOrder, TensorLayout, TensorSpec};
use optic_protocol::Modality;

pub const FACE_DETECTOR: &str = "face_detection_yunet_2026may.onnx";
pub const FACE_LANDMARKER: &str = "face_landmarker_v2.onnx";
/// Optional 192x192 FaceMesh (468 points, no iris; paired with the classical iris detector).
pub const FACE_MESH_192: &str = "face_mesh_192.onnx";
pub const FACE_BLENDSHAPES: &str = "face_blendshapes.onnx";
pub const PALM_DETECTOR: &str = "palm_detection.onnx";
pub const HAND_LANDMARKER: &str = "hand_landmarker.onnx";

/// One model output tensor copied into owned `f32` storage.
#[derive(Clone, Debug)]
pub struct ModelOutput {
    pub name: String,
    pub dims: Vec<i64>,
    pub data: Vec<f32>,
}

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
    /// Canonical spec used for dynamic ONNX dims (e.g. YuNet's `[1, 3, -1, -1]`); `None` when
    /// every spatial dim must be static.
    pub fallback: Option<TensorSpec>,
}

const FACE_DETECT: ModelEntry = ModelEntry {
    file: FACE_DETECTOR,
    input: ModelInput::Image {
        order: ColorOrder::Bgr,
        unit_range: false,
    },
    fallback: Some(TensorSpec::yunet_512x288()),
};
const FACE_LM: ModelEntry = ModelEntry {
    file: FACE_LANDMARKER,
    input: ModelInput::Image {
        order: ColorOrder::Rgb,
        unit_range: true,
    },
    fallback: Some(TensorSpec::face_landmarker_256()),
};
const FACE_LM_MESH192: ModelEntry = ModelEntry {
    file: FACE_MESH_192,
    input: ModelInput::Image {
        order: ColorOrder::Rgb,
        unit_range: true,
    },
    fallback: Some(TensorSpec::face_mesh_192()),
};
const BLENDSHAPES: ModelEntry = ModelEntry {
    file: FACE_BLENDSHAPES,
    input: ModelInput::Vector,
    fallback: None,
};
const PALM: ModelEntry = ModelEntry {
    file: PALM_DETECTOR,
    input: ModelInput::Image {
        order: ColorOrder::Rgb,
        unit_range: true,
    },
    fallback: None,
};
const HAND: ModelEntry = ModelEntry {
    file: HAND_LANDMARKER,
    input: ModelInput::Image {
        order: ColorOrder::Rgb,
        unit_range: true,
    },
    fallback: None,
};

/// HeadEye defaults to the 192x192 FaceMesh landmarker (+ classical iris detection, ~3 ms per
/// landmark frame). `OPTIC_FACE_MODEL=v2` (or `478`) falls back to the 478-point
/// `face_landmarker_v2.onnx`; `mesh192` / `192` keeps the default explicitly.
pub fn face_model_is_mesh192() -> bool {
    !matches!(
        std::env::var("OPTIC_FACE_MODEL")
            .ok()
            .as_deref()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("v2") | Some("478") | Some("legacy")
    )
}

/// HeadEye model group for the 478-point landmarker (`false`) or the 192 FaceMesh (`true`).
pub fn head_eye_table(mesh192: bool) -> &'static [ModelEntry] {
    const V2: [ModelEntry; 3] = [FACE_DETECT, FACE_LM, BLENDSHAPES];
    const M192: [ModelEntry; 3] = [FACE_DETECT, FACE_LM_MESH192, BLENDSHAPES];
    if mesh192 {
        &M192
    } else {
        &V2
    }
}

/// Models loaded for a modality, in load order.
pub fn model_table(modality: Modality) -> &'static [ModelEntry] {
    match modality {
        Modality::Guard => &[FACE_DETECT],
        Modality::HeadEye => head_eye_table(face_model_is_mesh192()),
        Modality::Hand => &[PALM, HAND],
        Modality::Idle => &[],
    }
}

/// Resolve a model file inside `dir`: prefer the pre-converted ORT-format `<stem>.ort` when it
/// exists (required by minimal ONNX Runtime builds), otherwise fall back to `<stem>.onnx`.
pub fn model_path(dir: &std::path::Path, file: &str) -> std::path::PathBuf {
    if let Some(stem) = file.strip_suffix(".onnx") {
        let ort = dir.join(format!("{stem}.ort"));
        if ort.is_file() {
            return ort;
        }
    }
    dir.join(file)
}

/// Directory the runtime looks for `*.onnx` in: `<exe dir>/models` when it exists, otherwise
/// `models` relative to the current working directory.
pub fn default_model_dir() -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("models");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    std::path::PathBuf::from("models")
}

/// Build the tensor spec for a model input from its ONNX dimensions.
///
/// Accepts `[1, 3, H, W]` (NCHW) and `[1, H, W, 3]` (NHWC). A dynamic batch dim (`<= 0`) counts
/// as one; dynamic spatial dims (`-1`) fall back to `fallback` when it has the same layout, and
/// are rejected otherwise. Non-3-channel inputs return `None`.
pub fn tensor_spec_from_dims(
    dims: &[i64],
    order: ColorOrder,
    unit_range: bool,
    fallback: Option<TensorSpec>,
) -> Option<TensorSpec> {
    let nchw_fb = fallback.filter(|f| f.layout == TensorLayout::Nchw);
    let nhwc_fb = fallback.filter(|f| f.layout == TensorLayout::Nhwc);
    match *dims {
        [b, 3, h, w] if (b == 1 || b <= 0) && h >= -1 && w >= -1 => {
            let height = if h > 0 { h as usize } else { nchw_fb?.height };
            let width = if w > 0 { w as usize } else { nchw_fb?.width };
            Some(TensorSpec {
                width,
                height,
                layout: TensorLayout::Nchw,
                order,
                unit_range,
            })
        }
        [b, h, w, 3] if (b == 1 || b <= 0) && h >= -1 && w >= -1 => {
            let height = if h > 0 { h as usize } else { nhwc_fb?.height };
            let width = if w > 0 { w as usize } else { nhwc_fb?.width };
            Some(TensorSpec {
                width,
                height,
                layout: TensorLayout::Nhwc,
                order,
                unit_range,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_probe_accepts_nchw_and_nhwc_only() {
        let nchw = tensor_spec_from_dims(&[1, 3, 256, 256], ColorOrder::Rgb, true, None).unwrap();
        assert_eq!(nchw.layout, TensorLayout::Nchw);
        assert_eq!((nchw.width, nchw.height), (256, 256));

        let nhwc = tensor_spec_from_dims(&[1, 192, 192, 3], ColorOrder::Rgb, true, None).unwrap();
        assert_eq!(nhwc, TensorSpec::palm_192());

        let yunet = tensor_spec_from_dims(&[1, 3, 288, 512], ColorOrder::Bgr, false, None).unwrap();
        assert_eq!(yunet, TensorSpec::yunet_512x288());

        // Dynamic batch counts as one; dynamic spatial dims need a matching fallback layout.
        let dyn_batch =
            tensor_spec_from_dims(&[-1, 256, 256, 3], ColorOrder::Rgb, true, None).unwrap();
        assert_eq!(dyn_batch, TensorSpec::face_landmarker_256());
        let dyn_yunet = tensor_spec_from_dims(
            &[1, 3, -1, -1],
            ColorOrder::Bgr,
            false,
            Some(TensorSpec::yunet_512x288()),
        )
        .unwrap();
        assert_eq!(dyn_yunet, TensorSpec::yunet_512x288());
        assert!(tensor_spec_from_dims(
            &[1, 3, -1, -1],
            ColorOrder::Bgr,
            false,
            Some(TensorSpec::face_landmarker_256()),
        )
        .is_none());

        assert!(tensor_spec_from_dims(&[1, 146, 2], ColorOrder::Rgb, true, None).is_none());
        assert!(tensor_spec_from_dims(&[1, 1, 256, 256], ColorOrder::Rgb, true, None).is_none());
    }

    #[test]
    fn default_model_dir_is_a_models_folder() {
        let dir = default_model_dir();
        assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some("models"));
    }

    #[test]
    fn model_table_matches_the_asset_list() {
        assert_eq!(model_table(Modality::Idle).len(), 0);
        assert_eq!(model_table(Modality::Guard)[0].file, FACE_DETECTOR);
        let head = model_table(Modality::HeadEye);
        assert_eq!(head[0].file, FACE_DETECTOR);
        assert_eq!(head[1].file, FACE_MESH_192);
        assert_eq!(head[2].file, FACE_BLENDSHAPES);
        assert!(matches!(head[2].input, ModelInput::Vector));
        let hand = model_table(Modality::Hand);
        assert_eq!(hand[0].file, PALM_DETECTOR);
        assert_eq!(hand[1].file, HAND_LANDMARKER);
    }

    #[test]
    fn model_path_prefers_ort_format_when_present() {
        let dir = std::env::temp_dir().join(format!("opticbus_model_path_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(model_path(&dir, "face_mesh_192.onnx"), dir.join("face_mesh_192.onnx"));
        std::fs::write(dir.join("face_mesh_192.ort"), b"x").unwrap();
        assert_eq!(model_path(&dir, "face_mesh_192.onnx"), dir.join("face_mesh_192.ort"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn head_eye_table_switches_the_landmarker() {
        let v2 = head_eye_table(false);
        assert_eq!(v2[1].file, FACE_LANDMARKER);
        assert_eq!(v2[1].fallback, Some(TensorSpec::face_landmarker_256()));
        let m192 = head_eye_table(true);
        assert_eq!(m192[0].file, FACE_DETECTOR);
        assert_eq!(m192[1].file, FACE_MESH_192);
        assert_eq!(m192[1].fallback, Some(TensorSpec::face_mesh_192()));
        assert_eq!(m192[2].file, FACE_BLENDSHAPES);
    }
}
