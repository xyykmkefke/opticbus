//! Offline model asset table shared by the ORT backend and the host's `--check-models` probe.
//!
//! File names, per-modality load order, colour order/range per model and the pure input-layout
//! probe live here so they are available without the `ort-backend` feature.

use crate::pixel::{ColorOrder, TensorLayout, TensorSpec};
use optic_protocol::Modality;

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
}
