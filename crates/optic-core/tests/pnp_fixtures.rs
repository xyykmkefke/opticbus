//! PnP head-pose regression against real 1280x720 landmark recordings.
//!
//! The fixtures are the 16 pose landmarks (x, y in pixels) of five frames captured with the
//! OpticBus host camera; the reference yaw/pitch/roll values come from an independent
//! Levenberg-Marquardt PnP implementation run on the same canonical face model.

use optic_core::geometry::{solve_head_pose, POSE_LANDMARKS};

fn camera() -> optic_core::geometry::CameraModel {
    optic_core::geometry::CameraModel {
        width: 1280,
        height: 720,
        hfov_deg: optic_core::geometry::CameraModel::DEFAULT_HFOV_DEG,
        ipd_mm: optic_core::geometry::CameraModel::DEFAULT_IPD_MM,
        offset_mm: [0.0; 3],
    }
}

const FIXTURES: [([f32; 32], f32, [f32; 3]); 5] = [
    (
        [
            592.20, 426.74, 647.19, 431.50, 728.07, 431.67, 778.91, 427.75, 690.28, 515.90,
            689.60, 417.30, 684.49, 664.13, 639.27, 577.24, 732.51, 577.66, 687.88, 310.16,
            530.06, 462.29, 817.04, 463.66, 690.16, 436.49, 690.18, 452.48, 690.55, 466.99,
            690.60, 482.76,
        ],
        365.2,
        [-1.600, 2.145, -0.685],
    ),
    (
        [
            550.24, 414.85, 603.83, 420.30, 681.01, 422.46, 735.51, 421.42, 632.59, 504.68,
            639.58, 406.96, 635.11, 658.26, 593.68, 566.48, 681.00, 569.19, 644.17, 301.82,
            513.29, 452.51, 799.60, 462.59, 638.01, 425.82, 636.24, 441.48, 635.11, 455.63,
            633.70, 471.09,
        ],
        364.3,
        [6.086, 3.534, -1.231],
    ),
    (
        [
            569.90, 430.15, 623.36, 434.60, 705.48, 435.02, 758.96, 431.73, 659.97, 518.02,
            663.79, 419.65, 663.92, 666.50, 620.22, 579.68, 708.68, 578.87, 664.67, 313.70,
            522.77, 466.30, 809.25, 468.35, 663.21, 438.86, 662.22, 454.69, 661.66, 469.04,
            660.74, 484.66,
        ],
        360.8,
        [2.857, 3.032, -0.037],
    ),
    (
        [
            613.71, 445.85, 669.08, 448.48, 746.87, 448.53, 795.48, 445.79, 717.78, 532.40,
            713.69, 434.66, 702.42, 672.98, 662.75, 593.03, 748.44, 589.29, 711.88, 330.49,
            537.20, 477.58, 819.56, 477.88, 715.16, 453.70, 716.08, 469.64, 717.24, 484.14,
            718.13, 499.89,
        ],
        374.5,
        [-6.634, 2.012, -1.442],
    ),
    (
        [
            540.76, 433.40, 591.43, 438.86, 670.34, 443.90, 725.75, 447.77, 613.29, 525.73,
            626.40, 428.68, 619.58, 664.79, 581.21, 580.90, 665.59, 587.07, 634.70, 325.17,
            518.08, 462.10, 792.51, 482.74, 623.54, 447.26, 620.59, 462.99, 618.34, 477.34,
            615.72, 492.96,
        ],
        363.9,
        [10.144, 1.931, -2.652],
    ),
];

#[test]
fn pnp_matches_reference_landmarks_from_a_real_camera() {
    let cam = camera();
    for (pts, z0, want) in FIXTURES {
        let mut lm = [[0.0f32; 3]; 478];
        for (k, &idx) in POSE_LANDMARKS.iter().enumerate() {
            lm[idx] = [pts[2 * k], pts[2 * k + 1], 0.0];
        }
        let (got, _t) = solve_head_pose(&lm, &cam, z0).expect("pose solve on real landmarks");
        for k in 0..3 {
            assert!(
                (got[k] - want[k]).abs() < 0.5,
                "component {k}: got {got:?} want {want:?}"
            );
        }
    }
}
