//! Standalone (criterion-free) benchmark for the per-frame pure-compute geometry path.
//! Run with `cargo bench -p optic-core --bench geometry_pipeline`.

use optic_core::engine::{Engine, EngineError, InferenceBackend, RoiTracker, TrackAction};
use optic_core::filter::{OneEuroBank, OneEuroFilter, OneEuroParams};
use optic_core::geometry::{
    gaze_angles, head_euler_deg, solve_head_pose, world_gaze_rad, CalibrationSample, CameraModel,
    GazeCalibration, LM_LEFT_EYE_OUTER, LM_LEFT_IRIS, LM_RIGHT_EYE_OUTER, LM_RIGHT_IRIS,
    POSE_LANDMARKS, POSE_MODEL_MM,
};
use optic_protocol::Modality;
use std::hint::black_box;
use std::time::Instant;

const ITERS: usize = 600;
const WARMUP: usize = 60;
/// Per-frame budget for the whole pure-compute geometry stage (head pose + gaze + calibration +
/// filtering + tracker), excluding pixel conversion and ONNX inference.
const BUDGET_US: f64 = 20.0;

fn report(name: &str, mut samples: Vec<f64>) -> (f64, f64) {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = samples.len();
    let mean = samples.iter().sum::<f64>() / n as f64;
    let p50 = samples[n / 2];
    let p99 = samples[(n * 99) / 100];
    let max = samples[n - 1];
    println!("{name:<48} mean {mean:8.2} us | p50 {p50:8.2} us | p99 {p99:8.2} us | max {max:8.2} us");
    (mean, p99)
}

fn bench<T>(name: &str, mut f: impl FnMut() -> T) -> (f64, f64) {
    for _ in 0..WARMUP {
        black_box(f());
    }
    let mut samples = Vec::with_capacity(ITERS);
    for _ in 0..ITERS {
        let t = Instant::now();
        black_box(f());
        samples.push(t.elapsed().as_secs_f64() * 1e6);
    }
    report(name, samples)
}

fn camera() -> CameraModel {
    CameraModel {
        width: 1280,
        height: 720,
        hfov_deg: CameraModel::DEFAULT_HFOV_DEG,
        ipd_mm: CameraModel::DEFAULT_IPD_MM,
        offset_mm: [0.0, 0.0, 0.0],
    }
}

/// Rotate `p` by the axis-angle vector `r` (Rodrigues).
fn rotate(r: [f32; 3], p: [f32; 3]) -> [f32; 3] {
    let th = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    if th < 1e-9 {
        return p;
    }
    let (s, c) = th.sin_cos();
    let k = [r[0] / th, r[1] / th, r[2] / th];
    let dot = k[0] * p[0] + k[1] * p[1] + k[2] * p[2];
    let cross = [
        k[1] * p[2] - k[2] * p[1],
        k[2] * p[0] - k[0] * p[2],
        k[0] * p[1] - k[1] * p[0],
    ];
    [
        p[0] * c + cross[0] * s + k[0] * dot * (1.0 - c),
        p[1] * c + cross[1] * s + k[1] * dot * (1.0 - c),
        p[2] * c + cross[2] * s + k[2] * dot * (1.0 - c),
    ]
}

/// A 478-point face that is geometrically consistent with [`POSE_MODEL_MM`]: the 16 pose
/// points are the model projected through the camera at a known yaw/pitch/roll and 600 mm
/// distance (so the PnP solve converges instead of being rejected), the eyes/irises are laid
/// out around the projected eye corners.
fn face_landmarks(cam: &CameraModel) -> [[f32; 3]; 478] {
    let fx = cam.fx();
    let (cx, cy) = (cam.width as f32 * 0.5, cam.height as f32 * 0.5);
    let r = [3.0f32.to_radians(), 8.0f32.to_radians(), 1.5f32.to_radians()];
    let t = [12.0f32, -8.0, 600.0];
    let mut lm = [[0.0f32; 3]; 478];
    for (k, &idx) in POSE_LANDMARKS.iter().enumerate() {
        let q = rotate(r, POSE_MODEL_MM[k]);
        let z = q[2] + t[2];
        lm[idx] = [fx * (q[0] + t[0]) / z + cx, fx * (q[1] + t[1]) / z + cy, q[2]];
    }
    let eye_y = (lm[LM_RIGHT_EYE_OUTER][1] + lm[LM_LEFT_EYE_OUTER][1]) * 0.5;
    let eye_x = (lm[LM_RIGHT_EYE_OUTER][0] + lm[LM_LEFT_EYE_OUTER][0]) * 0.5;
    lm[LM_RIGHT_IRIS] = [eye_x - 34.0, eye_y, 0.0];
    lm[LM_LEFT_IRIS] = [eye_x + 34.0, eye_y, 0.0];
    lm
}

fn calibration_samples() -> Vec<CalibrationSample> {
    let mut samples = Vec::new();
    for t in 0..9u8 {
        let uv = [0.1 + 0.4 * (t % 3) as f32, 0.1 + 0.4 * (t / 3) as f32];
        for k in 0..6 {
            let jitter = k as f32 * 0.001;
            let gx = (uv[0] - 0.5) * 0.3 + jitter;
            let gy = (0.5 - uv[1]) * 0.2 - jitter;
            samples.push(CalibrationSample {
                gaze_raw_rad: [gx, gy],
                head_euler_deg: [0.0; 3],
                blend_gaze: [gx, gy, 0.2, 0.3, 0.4],
                target_uv: uv,
                confidence: 1.0,
            });
        }
    }
    samples
}

struct CountingBackend {
    created: u32,
    dropped: u32,
}

impl InferenceBackend for CountingBackend {
    type Session = u32;

    fn create_session(&mut self, _modality: Modality) -> Result<Self::Session, EngineError> {
        self.created += 1;
        Ok(self.created)
    }

    fn drop_session(&mut self, _modality: Modality, _session: Self::Session) {
        self.dropped += 1;
    }
}

fn main() {
    let cam = camera();
    let landmarks = face_landmarks(&cam);
    assert!(
        solve_head_pose(&landmarks, &cam, 600.0).is_some(),
        "synthetic landmarks must converge"
    );
    let calib = GazeCalibration::fit(&calibration_samples()).expect("synthetic fit");
    let eye_z = 600.0f32;

    let (pnp_mean, _) = bench("PnP head pose (solve_head_pose, 16 pts)", || {
        solve_head_pose(&landmarks, &cam, eye_z)
    });
    let (euler_mean, _) = bench("head_euler_deg (PnP + 2D fallback)", || {
        head_euler_deg(&landmarks, &cam)
    });
    let euler = head_euler_deg(&landmarks, &cam);
    let (gaze_mean, _) = bench("gaze_angles (iris offsets -> rad)", || {
        gaze_angles(&landmarks, &cam, eye_z)
    });
    let gaze = gaze_angles(&landmarks, &cam, eye_z).expect("finite gaze");
    let (world_mean, _) = bench("world_gaze_rad (head compensation)", || {
        world_gaze_rad(gaze, euler)
    });
    let blend = [gaze[0], gaze[1], 0.2, 0.3, 0.4];
    let (predict_mean, _) = bench("GazeCalibration::predict (11 features)", || {
        calib.predict(gaze, euler, blend)
    });

    let mut filter = OneEuroFilter::new(OneEuroParams::GAZE_UV);
    let (filter_mean, _) = bench("OneEuroFilter::filter (1 channel)", || {
        filter.filter(0.42, 0.016)
    });
    let mut eye_bank = OneEuroBank::<3>::new(OneEuroParams::EYE_CENTER);
    let (eye_bank_mean, _) = bench("OneEuroBank::<3>::update (eye centre mm)", || {
        eye_bank.update(&[12.0, -4.0, 600.0], 0.016)
    });
    let mut uv_bank = OneEuroBank::<2>::new(OneEuroParams::GAZE_UV);
    let (uv_bank_mean, _) = bench("OneEuroBank::<2>::update (screen uv)", || {
        uv_bank.update(&[0.48, 0.52], 0.016)
    });

    let mut tracker = RoiTracker::new(Modality::HeadEye);
    tracker.on_detect(Some(optic_core::engine::Roi::new(640.0, 360.0, 240.0, 240.0)), 0.9);
    let mut landmark_frames = 0usize;
    let (tracker_mean, _) = bench("RoiTracker::next_action (30-frame cycle)", || {
        if let TrackAction::Landmark { .. } = tracker.next_action() {
            landmark_frames += 1;
        }
        tracker.on_detect(Some(optic_core::engine::Roi::new(640.0, 360.0, 240.0, 240.0)), 0.9);
    });
    black_box(landmark_frames);

    let mut engine = Engine::new(CountingBackend {
        created: 0,
        dropped: 0,
    });
    let mut switches = 0u32;
    let (_switch_mean, _) = bench("Engine::set_modality (drop + create)", || {
        let target = if switches.is_multiple_of(2) {
            Modality::Hand
        } else {
            Modality::HeadEye
        };
        switches += 1;
        engine.set_modality(target).expect("mock backend never fails");
    });
    black_box(switches);

    // Worst case: landmarks inconsistent with the model (partial or noisy face) make LM stall
    // until the iteration cap, the solve is rejected and `head_euler_deg` falls back to 2D.
    let mut noisy = landmarks;
    for (i, lm) in noisy.iter_mut().enumerate() {
        lm[0] += (i % 7) as f32 * 6.0;
        lm[1] += (i % 5) as f32 * 5.0;
    }
    let rejected = solve_head_pose(&noisy, &cam, 600.0).is_none();
    let (reject_mean, _) = bench("head_euler_deg, inconsistent landmarks (fallback)", || {
        head_euler_deg(&noisy, &cam)
    });
    println!("  PnP rejected for the inconsistent set: {rejected}");

    let (combined_mean, combined_p99) = bench("combined per-frame geometry stage", || {
        let euler = head_euler_deg(&landmarks, &cam);
        let gaze = gaze_angles(&landmarks, &cam, eye_z).unwrap_or([0.0, 0.0]);
        let world = world_gaze_rad(gaze, euler);
        let uv = calib.predict(world, euler, [world[0], world[1], 0.2, 0.3, 0.4]);
        let eye = eye_bank.update(&[12.0, -4.0, eye_z], 0.016);
        let filtered = uv_bank.update(&uv, 0.016);
        let f = filter.filter(filtered[0], 0.016);
        let action = tracker.next_action();
        (euler, world, uv, eye, filtered, f, action)
    });

    let total_mean = pnp_mean + euler_mean + gaze_mean + world_mean + predict_mean + filter_mean
        + eye_bank_mean + uv_bank_mean + tracker_mean;
    println!();
    println!("per-stage sum (excl. combined loop) : {total_mean:8.2} us");
    println!("combined per-frame mean / p99       : {combined_mean:8.2} / {combined_p99:8.2} us");
    println!("worst case (rejected PnP, 2D fallback): {reject_mean:8.2} us mean");
    println!("budget                              : {BUDGET_US:8.2} us  -> {}",
        if combined_p99 < BUDGET_US { "PASS" } else { "OVER" });
    assert!(
        combined_p99 < BUDGET_US,
        "geometry stage p99 {combined_p99:.2} us exceeds the {BUDGET_US:.0} us budget"
    );
}
