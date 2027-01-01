//! Physical 3D geometry: IPD back-projection, head pose approximation, gaze angles and
//! ridge-regression screen calibration.

/// MediaPipe Face Landmarker indices used by this module.
pub const LM_RIGHT_EYE_OUTER: usize = 33;
pub const LM_RIGHT_EYE_INNER: usize = 133;
pub const LM_LEFT_EYE_INNER: usize = 362;
pub const LM_LEFT_EYE_OUTER: usize = 263;
pub const LM_NOSE_TIP: usize = 1;
pub const LM_CHIN: usize = 152;
pub const LM_FOREHEAD: usize = 10;
pub const LM_RIGHT_IRIS: usize = 468;
pub const LM_LEFT_IRIS: usize = 473;

pub const EYE_RADIUS_MM: f32 = 12.0;
const MIN_IRIS_SPACING_PX: f32 = 4.0;
const NEUTRAL_NOSE_RATIO: f32 = 0.36;

/// Camera model relative to the bound display centre:
/// `+X` user right, `+Y` up, `+Z` toward the user, all in millimetres.
#[derive(Copy, Clone, Debug)]
pub struct CameraModel {
    pub width: usize,
    pub height: usize,
    pub hfov_deg: f32,
    pub ipd_mm: f32,
    /// Camera optical centre relative to the display centre.
    pub offset_mm: [f32; 3],
}

impl CameraModel {
    pub const DEFAULT_IPD_MM: f32 = 63.0;
    pub const DEFAULT_HFOV_DEG: f32 = 78.0;

    pub fn fx(&self) -> f32 {
        (self.width as f32 * 0.5) / (self.hfov_deg.to_radians() * 0.5).tan()
    }

    /// Square pixels assumed: `fy == fx`.
    pub fn fy(&self) -> f32 {
        self.fx()
    }

    /// Built-in laptop webcam: top-bezel centre, `bezel_inset_mm` *below* the top edge of the panel.
    pub fn builtin_offset_mm(screen_height_mm: f32, bezel_inset_mm: f32) -> [f32; 3] {
        [0.0, screen_height_mm * 0.5 - bezel_inset_mm, 0.0]
    }
}

/// Back-project the two iris centres (image pixels) into physical millimetres.
///
/// The image is assumed **not** mirrored: the subject's right eye sits at smaller `u`,
/// so `X = -(u_mid - W/2) * Z / fx` is positive when the user moves to their right.
pub fn backproject_eyes(
    iris_a_px: [f32; 2],
    iris_b_px: [f32; 2],
    cam: &CameraModel,
) -> Option<[f32; 3]> {
    if !iris_a_px.iter().chain(iris_b_px.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let du = (iris_a_px[0] - iris_b_px[0]).abs();
    if du < MIN_IRIS_SPACING_PX {
        return None;
    }
    let fx = cam.fx();
    let z_cam = fx * cam.ipd_mm / du;
    let u_mid = (iris_a_px[0] + iris_b_px[0]) * 0.5;
    let v_mid = (iris_a_px[1] + iris_b_px[1]) * 0.5;
    let x_cam = -(u_mid - cam.width as f32 * 0.5) * z_cam / fx;
    let y_cam = -(v_mid - cam.height as f32 * 0.5) * z_cam / fx;
    let off = cam.offset_mm;
    Some([x_cam + off[0], y_cam + off[1], z_cam + off[2]])
}

#[inline]
fn eye_centre(landmarks: &[[f32; 3]; 478], a: usize, b: usize) -> [f32; 2] {
    [
        (landmarks[a][0] + landmarks[b][0]) * 0.5,
        (landmarks[a][1] + landmarks[b][1]) * 0.5,
    ]
}

/// Landmarks used by the PnP head-pose solve (eye corners, nose, mouth, chin, cheeks).
pub const POSE_LANDMARKS: [usize; 16] = [
    33, 133, 362, 263, 1, 168, 152, 61, 291, 10, 234, 454, 6, 197, 195, 5,
];

/// Canonical 3D positions (mm) of [`POSE_LANDMARKS`] in camera axes (x right, y down,
/// z forward), taken from MediaPipe's `canonical_face_model.obj` (Apache-2.0,
/// google-ai-edge/mediapipe), converted cm -> mm and y/z negated.
pub const POSE_MODEL_MM: [[f32; 3]; 16] = [
    [-44.46, -26.64, -31.73],
    [-18.56, -25.85, -37.58],
    [18.56, -25.85, -37.58],
    [44.46, -26.64, -31.73],
    [0.00, 11.27, -74.76],
    [0.00, -32.71, -52.36],
    [0.00, 94.03, -42.64],
    [-24.56, 43.43, -42.84],
    [24.56, 43.43, -42.84],
    [0.00, -82.62, -44.82],
    [-76.64, -6.73, 24.36],
    [76.64, -6.73, 24.36],
    [0.00, -24.73, -57.89],
    [0.00, -17.28, -63.17],
    [0.00, -10.59, -67.75],
    [0.00, -3.66, -72.43],
];

/// Maximum accepted RMS reprojection error (pixels) for the PnP pose.
pub const POSE_MAX_RMS_PX: f32 = 12.0;

#[inline]
fn rodrigues(r: [f32; 3]) -> [[f32; 3]; 3] {
    let th = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    if th < 1e-9 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let (s, c) = th.sin_cos();
    let k = [r[0] / th, r[1] / th, r[2] / th];
    let v = 1.0 - c;
    [
        [
            c + k[0] * k[0] * v,
            k[0] * k[1] * v - k[2] * s,
            k[0] * k[2] * v + k[1] * s,
        ],
        [
            k[1] * k[0] * v + k[2] * s,
            c + k[1] * k[1] * v,
            k[1] * k[2] * v - k[0] * s,
        ],
        [
            k[2] * k[0] * v - k[1] * s,
            k[2] * k[1] * v + k[0] * s,
            c + k[2] * k[2] * v,
        ],
    ]
}

#[inline]
fn apply3(m: &[[f32; 3]; 3], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2],
    ]
}

fn project_pose(
    m: &[[f32; 3]; 3],
    t: [f32; 3],
    p: [f32; 3],
    fx: f32,
    fy: f32,
    cx: f32,
    cy: f32,
) -> [f32; 2] {
    let q = apply3(m, p);
    let z = (q[2] + t[2]).max(1e-3);
    [
        fx * (q[0] + t[0]) / z + cx,
        fy * (q[1] + t[1]) / z + cy,
    ]
}

#[allow(clippy::needless_range_loop)]
fn solve6(mut a: [[f32; 6]; 6], mut b: [f32; 6]) -> Option<[f32; 6]> {
    for col in 0..6 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for r in (col + 1)..6 {
            if a[r][col].abs() > best {
                best = a[r][col].abs();
                pivot = r;
            }
        }
        if best < 1e-12 || !best.is_finite() {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let inv = 1.0 / a[col][col];
        for c in col..6 {
            a[col][c] *= inv;
        }
        b[col] *= inv;
        for r in 0..6 {
            if r == col {
                continue;
            }
            let f = a[r][col];
            if f == 0.0 {
                continue;
            }
            for c in col..6 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    Some(b)
}

/// Levenberg-Marquardt PnP: solve the head pose `(rvec, tvec)` of [`POSE_MODEL_MM`] against
/// the observed 2D landmarks. Returns `([yaw, pitch, roll]` in degrees, translation mm).
pub fn solve_head_pose(
    landmarks: &[[f32; 3]; 478],
    cam: &CameraModel,
    z0_mm: f32,
) -> Option<([f32; 3], [f32; 3])> {
    let fx = cam.fx();
    let fy = cam.fy();
    let cx = cam.width as f32 * 0.5;
    let cy = cam.height as f32 * 0.5;
    let mut obs = [[0.0f32; 2]; 16];
    for (k, &i) in POSE_LANDMARKS.iter().enumerate() {
        let p = [landmarks[i][0], landmarks[i][1]];
        if !p[0].is_finite() || !p[1].is_finite() {
            return None;
        }
        obs[k] = p;
    }

    let residuals = |r: [f32; 3], t: [f32; 3]| -> [f32; 32] {
        let m = rodrigues(r);
        let mut out = [0.0f32; 32];
        for (k, &p) in POSE_MODEL_MM.iter().enumerate() {
            let q = project_pose(&m, t, p, fx, fy, cx, cy);
            out[2 * k] = q[0] - obs[k][0];
            out[2 * k + 1] = q[1] - obs[k][1];
        }
        out
    };
    let cost_of = |res: &[f32; 32]| -> f32 { res.iter().map(|v| v * v).sum() };

    let mut r = [0.0f32; 3];
    let mut t = [0.0f32, 0.0f32, z0_mm.clamp(150.0, 2000.0)];
    let mut lambda = 1e-2f32;
    let mut res = residuals(r, t);
    let mut cost = cost_of(&res);
    if !cost.is_finite() {
        return None;
    }
    for _ in 0..40 {
        let eps = 1e-3f32;
        let mut j = [[0.0f32; 6]; 32];
        for k in 0..6 {
            let mut r2 = r;
            let mut t2 = t;
            if k < 3 {
                r2[k] += eps;
            } else {
                t2[k - 3] += eps;
            }
            let res2 = residuals(r2, t2);
            for i in 0..32 {
                j[i][k] = (res2[i] - res[i]) / eps;
            }
        }
        let mut h = [[0.0f32; 6]; 6];
        let mut g = [0.0f32; 6];
        for i in 0..32 {
            for a in 0..6 {
                g[a] += j[i][a] * res[i];
                for b in 0..6 {
                    h[a][b] += j[i][a] * j[i][b];
                }
            }
        }
        let mut accepted = false;
        let mut converged = false;
        for _ in 0..12 {
            let mut a = h;
            for d in 0..6 {
                a[d][d] += lambda * h[d][d].max(1e-6);
            }
            let b = [-g[0], -g[1], -g[2], -g[3], -g[4], -g[5]];
            let Some(step) = solve6(a, b) else {
                lambda *= 10.0;
                continue;
            };
            let r_try = [r[0] + step[0], r[1] + step[1], r[2] + step[2]];
            let t_try = [t[0] + step[3], t[1] + step[4], t[2] + step[5]];
            if t_try[2] < 50.0 {
                lambda *= 10.0;
                continue;
            }
            let res_try = residuals(r_try, t_try);
            let cost_try = cost_of(&res_try);
            if cost_try.is_finite() && cost_try < cost {
                let rel = (cost - cost_try) / cost.max(1e-12);
                r = r_try;
                t = t_try;
                res = res_try;
                cost = cost_try;
                lambda = (lambda * 0.3).max(1e-9);
                accepted = true;
                if rel < 1e-5 {
                    converged = true;
                }
                break;
            }
            lambda *= 10.0;
        }
        if !accepted || converged {
            break;
        }
        let rms = (cost / 16.0).sqrt();
        if rms < 0.05 {
            break;
        }
    }
    let rms = (cost / 16.0).sqrt();
    if !rms.is_finite() || rms > POSE_MAX_RMS_PX {
        return None;
    }

    let m = rodrigues(r);
    // Face forward = R * (0, 0, -1) (toward the camera at identity).
    let fwd = [-m[0][2], -m[1][2], -m[2][2]];
    let yaw = (-fwd[0]).atan2(-fwd[2]).to_degrees();
    let pitch = (-fwd[1]).clamp(-1.0, 1.0).asin().to_degrees();
    // Eye line in the head frame: roll positive = tilt toward the subject's right shoulder.
    let le = [
        (POSE_MODEL_MM[2][0] + POSE_MODEL_MM[3][0]) * 0.5,
        (POSE_MODEL_MM[2][1] + POSE_MODEL_MM[3][1]) * 0.5,
        (POSE_MODEL_MM[2][2] + POSE_MODEL_MM[3][2]) * 0.5,
    ];
    let re = [
        (POSE_MODEL_MM[0][0] + POSE_MODEL_MM[1][0]) * 0.5,
        (POSE_MODEL_MM[0][1] + POSE_MODEL_MM[1][1]) * 0.5,
        (POSE_MODEL_MM[0][2] + POSE_MODEL_MM[1][2]) * 0.5,
    ];
    let d = [le[0] - re[0], le[1] - re[1], le[2] - re[2]];
    // Observed eye line (right eye -> left eye) in camera axes.
    let e = apply3(&m, d);
    let roll = (-e[1]).atan2(e[0]).to_degrees();
    Some(([yaw, pitch, roll], t))
}

/// `[Yaw, Pitch, Roll]` in degrees from 478 image-pixel landmarks.
///
/// Signs: yaw positive = subject turns to their right; pitch positive = looks up;
/// roll positive = head tilts toward the subject's right shoulder.
///
/// Uses the 6-DoF PnP solve ([`solve_head_pose`]) and falls back to a 2D nose/eye
/// heuristic when the pose solve is not trustworthy (bad landmark set).
pub fn head_euler_deg(landmarks: &[[f32; 3]; 478], cam: &CameraModel) -> [f32; 3] {
    let dx = landmarks[LM_LEFT_IRIS][0] - landmarks[LM_RIGHT_IRIS][0];
    let dy = landmarks[LM_LEFT_IRIS][1] - landmarks[LM_RIGHT_IRIS][1];
    let ipd_px = (dx * dx + dy * dy).sqrt();
    let z0 = if ipd_px > 1.0 && ipd_px.is_finite() {
        cam.fx() * cam.ipd_mm / ipd_px
    } else {
        450.0
    };
    if let Some((angles, _t)) = solve_head_pose(landmarks, cam, z0) {
        return angles;
    }
    head_euler_deg_2d(landmarks)
}

/// 2D fallback used when the PnP solve is rejected.
fn head_euler_deg_2d(landmarks: &[[f32; 3]; 478]) -> [f32; 3] {
    let right_eye = eye_centre(landmarks, LM_RIGHT_EYE_OUTER, LM_RIGHT_EYE_INNER);
    let left_eye = eye_centre(landmarks, LM_LEFT_EYE_INNER, LM_LEFT_EYE_OUTER);
    let eye_mid = [
        (right_eye[0] + left_eye[0]) * 0.5,
        (right_eye[1] + left_eye[1]) * 0.5,
    ];
    let eye_dx = left_eye[0] - right_eye[0];
    let eye_dy = left_eye[1] - right_eye[1];
    let eye_dist = (eye_dx * eye_dx + eye_dy * eye_dy).sqrt().max(1e-3);

    let roll = eye_dy.atan2(eye_dx);

    let nose = landmarks[LM_NOSE_TIP];
    let yaw = ((eye_mid[0] - nose[0]) / (0.5 * eye_dist)).atan();

    let chin = landmarks[LM_CHIN];
    let eye_to_chin = (chin[1] - eye_mid[1]).abs().max(1e-3);
    let ratio = (nose[1] - eye_mid[1]) / eye_to_chin;
    let pitch = ((NEUTRAL_NOSE_RATIO - ratio) * 1.6).atan();

    [yaw.to_degrees(), pitch.to_degrees(), roll.to_degrees()]
}

/// Raw gaze angles in radians (`+X` = user right, `+Y` = up) from iris offsets.
/// `eye_z_mm` is the eye distance from the camera (from [`backproject_eyes`]).
pub fn gaze_angles(
    landmarks: &[[f32; 3]; 478],
    cam: &CameraModel,
    eye_z_mm: f32,
) -> Option<[f32; 2]> {
    if !eye_z_mm.is_finite() || eye_z_mm <= 1.0 {
        return None;
    }
    let fx = cam.fx();
    let right_eye = eye_centre(landmarks, LM_RIGHT_EYE_OUTER, LM_RIGHT_EYE_INNER);
    let left_eye = eye_centre(landmarks, LM_LEFT_EYE_INNER, LM_LEFT_EYE_OUTER);
    let r_iris = landmarks[LM_RIGHT_IRIS];
    let l_iris = landmarks[LM_LEFT_IRIS];
    if ![r_iris[0], r_iris[1], l_iris[0], l_iris[1]]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }

    // Subject's right = image left (non-mirrored), so the horizontal offset is negated.
    let gx_px = -((r_iris[0] - right_eye[0]) + (l_iris[0] - left_eye[0])) * 0.5;
    let gy_px = -((r_iris[1] - right_eye[1]) + (l_iris[1] - left_eye[1])) * 0.5;

    let scale = eye_z_mm / (EYE_RADIUS_MM * fx);
    let sx = (gx_px * scale).clamp(-1.0, 1.0);
    let sy = (gy_px * scale).clamp(-1.0, 1.0);
    Some([sx.asin(), sy.asin()])
}

// ================= 14-slot (OGCL v8) ridge-regression screen calibration =================

pub const CALIB_MIN_CONFIDENCE: f32 = 0.5;
pub const CALIB_MIN_SAMPLES: usize = 5;
pub const CALIB_RIDGE_LAMBDA: f32 = 1e-3;
/// Fit residual above this means the samples do not describe a screen map (run 9 good: 0.079,
/// run 7 good: 0.121, a session where the user did not look at the targets: 0.384).
pub const CALIB_MAX_RMS: f32 = 0.22;
/// Looking at the left vs the right column must move the head-compensated gaze by at least this
/// much (good sessions: 0.26-0.31 rad; a session without real gaze movement: -0.05 rad).
pub const CALIB_MIN_H_SEPARATION_RAD: f32 = 0.08;
/// The bottom row must sit at least this far below the top row in head-compensated gaze
/// (good sessions: 0.04-0.08 rad; a session without real gaze movement: +0.04 rad).
pub const CALIB_MIN_V_DROP_RAD: f32 = 0.02;
const CALIB_GROUP_EDGE: f32 = 0.34;

const CALIB_MAGIC: [u8; 4] = *b"OGCL";
/// v8: vertical-eyelid interactions (`wy*blink, wy*squint, wy*brow`); v7 quadratic and v6
/// linear records still load.
pub const CALIB_FORMAT_VERSION: u16 = 8;
/// Legacy v7 record version (11 features: quadratic world-gaze terms).
pub const CALIB_FORMAT_VERSION_V7: u16 = 7;
/// Legacy v6 record version (8 linear features, no quadratic terms).
pub const CALIB_FORMAT_VERSION_V6: u16 = 6;
/// Clamped base features: `[world_x, world_y, look_x, look_y, blink, squint, brow]`.
/// Quadratic and interaction terms are derived from the clamped base features.
const CALIB_RAW_FEATURES: usize = 7;
const CALIB_RANGE_FLOATS: usize = CALIB_RAW_FEATURES * 2;
/// Current unified v8 feature row: `[1, wx, wy, wx^2, wy^2, wx*wy, look_x, look_y, blink,
/// squint, brow, wy*blink, wy*squint, wy*brow]`. The quadratic slots stay zero in new v8 fits
/// and are kept so v7 records map directly into the same layout.
const CALIB_FEATURES: usize = 14;
const CALIB_FEATURES_V7: usize = 11;
const CALIB_FEATURES_V6: usize = 8;
/// Active v8 columns: bias, 7 base features and the 3 vertical-eyelid interactions.
const CALIB_ACTIVE_FEATURES: [usize; 11] = [0, 1, 2, 6, 7, 8, 9, 10, 11, 12, 13];
pub const CALIB_BYTES: usize =
    4 + 2 + 2 + CALIB_FEATURES * 2 * 4 + 4 + CALIB_RANGE_FLOATS * 4 + 4;
pub const CALIB_BYTES_V7: usize =
    4 + 2 + 2 + CALIB_FEATURES_V7 * 2 * 4 + 4 + CALIB_RANGE_FLOATS * 4 + 4;
pub const CALIB_BYTES_V6: usize =
    4 + 2 + 2 + CALIB_FEATURES_V6 * 2 * 4 + 4 + CALIB_RANGE_FLOATS * 4 + 4;
/// Maps a legacy v7 weight row to the v8 layout (interaction slots stay zero).
const V7_TO_V8_WEIGHTS: [usize; CALIB_FEATURES_V7] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
/// Maps a legacy v6 weight row to the v8 layout (quadratic and interaction slots stay zero).
const V6_TO_V8_WEIGHTS: [usize; CALIB_FEATURES_V6] = [0, 1, 2, 6, 7, 8, 9, 10];

#[derive(Copy, Clone, Debug)]
pub struct CalibrationSample {
    pub gaze_raw_rad: [f32; 2],
    pub head_euler_deg: [f32; 3],
    /// Blendshape features `[look_x, look_y, blink, squint, brow]`.
    pub blend_gaze: [f32; 5],
    pub target_uv: [f32; 2],
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CalibError {
    TooFewSamples { got: usize, need: usize },
    Degenerate(&'static str),
    PoorFit { rms: f32 },
    Singular,
    BadFormat(&'static str),
}

impl core::fmt::Display for CalibError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CalibError::TooFewSamples { got, need } => {
                write!(f, "need at least {need} confident samples, got {got}")
            }
            CalibError::Degenerate(axis) => {
                write!(f, "samples do not move with the {axis} targets - look at each dot")
            }
            CalibError::PoorFit { rms } => {
                write!(f, "fit residual {rms:.2} is too high - look at each dot and keep the head still")
            }
            CalibError::Singular => write!(f, "normal equations are singular"),
            CalibError::BadFormat(why) => write!(f, "invalid calibration payload: {why}"),
        }
    }
}

impl std::error::Error for CalibError {}

#[derive(Clone, Debug, PartialEq)]
pub struct GazeCalibration {
    /// Format version this calibration was loaded/fitted as: 8 (vertical-eyelid interactions),
    /// 7 (legacy quadratic) or 6 (legacy linear).
    format_version: u16,
    /// Weights in unified v8 feature order. Legacy v6/v7 records are mapped into this layout
    /// with zero slots for features they do not use, so prediction has a single code path.
    weights: [[f32; 2]; CALIB_FEATURES],
    rms_residual: f32,
    /// Clamp range for the `[world_x, world_y, look_x, look_y, blink, squint, brow]` features;
    /// keeps the affine map from extrapolating. Derived terms use the clamped base features.
    feat_min: [f32; CALIB_RAW_FEATURES],
    feat_max: [f32; CALIB_RAW_FEATURES],
}

/// Share of the PnP head yaw/pitch applied to the eye-in-head angle. Physically a head turn of
/// +θ rotates the eyes by −θ (plus ~16% eye-translation parallax), but the PnP yaw itself carries
/// 1-2 deg run-to-run noise, so the full coefficient overcorrects on some sessions and
/// undercorrects on others; half of it minimised the error across the measured sessions.
pub const HEAD_GAZE_GAIN: f32 = 0.5;

/// Head-compensated gaze `[x, y]` in radians: the eye-in-head angle plus [`HEAD_GAZE_GAIN`] times
/// the head orientation (yaw positive = head to the subject's right, pitch positive = up, the
/// same signs as [`gaze_angles`]).
///
/// Fitting separate head-pose coefficients does not work with a still head: the stability gate
/// keeps yaw/pitch within ~1.5 deg during calibration, so the coefficients are unidentifiable
/// and amplify any head-pose drift between sessions (measured: 13.8/rad pitch weight, +0.2 uv
/// shift when the head turned 2.5 deg).
pub fn world_gaze_rad(gaze_raw_rad: [f32; 2], head_euler_deg: [f32; 3]) -> [f32; 2] {
    [
        gaze_raw_rad[0] + HEAD_GAZE_GAIN * head_euler_deg[0].to_radians(),
        gaze_raw_rad[1] + HEAD_GAZE_GAIN * head_euler_deg[1].to_radians(),
    ]
}

/// v8 feature vector `[1, wx, wy, wx^2, wy^2, wx*wy, look_x, look_y, blink, squint, brow,
/// wy*blink, wy*squint, wy*brow]`.
fn feature_row(world: [f32; 2], blend: [f32; 5]) -> [f32; CALIB_FEATURES] {
    [
        1.0,
        world[0],
        world[1],
        world[0] * world[0],
        world[1] * world[1],
        world[0] * world[1],
        blend[0],
        blend[1],
        blend[2],
        blend[3],
        blend[4],
        world[1] * blend[2],
        world[1] * blend[3],
        world[1] * blend[4],
    ]
}

/// Gauss-Jordan elimination with partial pivoting on `[a | b]`, `p` unknowns, 2 outputs.
#[allow(clippy::needless_range_loop)]
fn solve_ridge(
    mut a: [[f32; CALIB_FEATURES]; CALIB_FEATURES],
    mut b: [[f32; 2]; CALIB_FEATURES],
    p: usize,
) -> Option<[[f32; 2]; CALIB_FEATURES]> {
    for col in 0..p {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for r in (col + 1)..p {
            let v = a[r][col].abs();
            if v > best {
                best = v;
                pivot = r;
            }
        }
        if best < 1e-12 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let inv = 1.0 / a[col][col];
        for c in col..p {
            a[col][c] *= inv;
        }
        b[col][0] *= inv;
        b[col][1] *= inv;
        for r in 0..p {
            if r == col {
                continue;
            }
            let factor = a[r][col];
            if factor == 0.0 {
                continue;
            }
            for c in col..p {
                a[r][c] -= factor * a[col][c];
            }
            b[r][0] -= factor * b[col][0];
            b[r][1] -= factor * b[col][1];
        }
    }
    let mut out = [[0.0f32; 2]; CALIB_FEATURES];
    out[..p].copy_from_slice(&b[..p]);
    Some(out)
}

impl GazeCalibration {
    /// Fit `W = (X^T X + lambda I)^-1 X^T Y` in column-normalised coordinates over the
    /// 11 active v8 columns: bias, 7 base features and `wy*blink, wy*squint, wy*brow`.
    /// The quadratic slots of the unified 14-slot layout stay zero in new fits.
    ///
    /// Ridge is applied to the unit-diagonal Gram matrix: the raw columns differ by orders of
    /// magnitude (bias 1, gaze ~0.1 rad, blendshapes ~0.3), so an unscaled `lambda I` would
    /// shrink the small-variance columns toward zero and throw the fit away.
    pub fn fit(samples: &[CalibrationSample]) -> Result<Self, CalibError> {
        let good: Vec<&CalibrationSample> = samples
            .iter()
            .filter(|s| {
                s.confidence >= CALIB_MIN_CONFIDENCE
                    && s.gaze_raw_rad.iter().all(|v| v.is_finite())
                    && s.head_euler_deg.iter().all(|v| v.is_finite())
                    && s.blend_gaze.iter().all(|v| v.is_finite())
                    && s.target_uv.iter().all(|v| v.is_finite())
            })
            .collect();

        let n = good.len();
        if n < CALIB_MIN_SAMPLES {
            return Err(CalibError::TooFewSamples {
                got: n,
                need: CALIB_MIN_SAMPLES,
            });
        }
        let p = CALIB_ACTIVE_FEATURES.len();

        // Reject sessions where the gaze never moved across the grid (e.g. the user was not
        // looking at the dots): the fit would otherwise save a map that predicts noise.
        let mut groups = [(0.0f64, 0usize); 4];
        for s in &good {
            let world = world_gaze_rad(s.gaze_raw_rad, s.head_euler_deg);
            let x_group = if s.target_uv[0] <= CALIB_GROUP_EDGE {
                Some(0)
            } else if s.target_uv[0] >= 1.0 - CALIB_GROUP_EDGE {
                Some(1)
            } else {
                None
            };
            let y_group = if s.target_uv[1] <= CALIB_GROUP_EDGE {
                Some(2)
            } else if s.target_uv[1] >= 1.0 - CALIB_GROUP_EDGE {
                Some(3)
            } else {
                None
            };
            if let Some(g) = x_group {
                groups[g].0 += world[0] as f64;
                groups[g].1 += 1;
            }
            if let Some(g) = y_group {
                groups[g].0 += world[1] as f64;
                groups[g].1 += 1;
            }
        }
        if groups[0].1 > 0 && groups[1].1 > 0 {
            let left = (groups[0].0 / groups[0].1 as f64) as f32;
            let right = (groups[1].0 / groups[1].1 as f64) as f32;
            if right - left < CALIB_MIN_H_SEPARATION_RAD {
                return Err(CalibError::Degenerate("horizontal"));
            }
        }
        if groups[2].1 > 0 && groups[3].1 > 0 {
            let top = (groups[2].0 / groups[2].1 as f64) as f32;
            let bottom = (groups[3].0 / groups[3].1 as f64) as f32;
            if top - bottom < CALIB_MIN_V_DROP_RAD {
                return Err(CalibError::Degenerate("vertical"));
            }
        }

        let mut feat_min = [f32::INFINITY; CALIB_RAW_FEATURES];
        let mut feat_max = [f32::NEG_INFINITY; CALIB_RAW_FEATURES];
        let mut xtx = [[0.0f32; CALIB_FEATURES]; CALIB_FEATURES];
        let mut xty = [[0.0f32; 2]; CALIB_FEATURES];
        for s in &good {
            let world = world_gaze_rad(s.gaze_raw_rad, s.head_euler_deg);
            let mut raw = [0.0f32; CALIB_RAW_FEATURES];
            raw[0] = world[0];
            raw[1] = world[1];
            raw[2..].copy_from_slice(&s.blend_gaze);
            for k in 0..CALIB_RAW_FEATURES {
                feat_min[k] = feat_min[k].min(raw[k]);
                feat_max[k] = feat_max[k].max(raw[k]);
            }
            let full = feature_row(world, s.blend_gaze);
            let mut f = [0.0f32; CALIB_FEATURES];
            for (slot, &idx) in CALIB_ACTIVE_FEATURES.iter().enumerate() {
                f[slot] = full[idx];
            }
            for i in 0..p {
                for j in 0..p {
                    xtx[i][j] += f[i] * f[j];
                }
                xty[i][0] += f[i] * s.target_uv[0];
                xty[i][1] += f[i] * s.target_uv[1];
            }
        }

        let mut scale = [1.0f32; CALIB_FEATURES];
        for j in 0..p {
            let norm = xtx[j][j].sqrt();
            if norm > 1e-6 {
                scale[j] = norm;
            }
        }
        for i in 0..p {
            for j in 0..p {
                xtx[i][j] /= scale[i] * scale[j];
            }
            xty[i][0] /= scale[i];
            xty[i][1] /= scale[i];
            xtx[i][i] += CALIB_RIDGE_LAMBDA;
        }

        let scaled = solve_ridge(xtx, xty, p).ok_or(CalibError::Singular)?;
        let mut weights = [[0.0f32; 2]; CALIB_FEATURES];
        for (slot, &idx) in CALIB_ACTIVE_FEATURES.iter().enumerate() {
            weights[idx] = [scaled[slot][0] / scale[slot], scaled[slot][1] / scale[slot]];
        }
        let mut calib = Self {
            format_version: CALIB_FORMAT_VERSION,
            weights,
            rms_residual: 0.0,
            feat_min,
            feat_max,
        };

        let mut sum = 0.0f64;
        for s in &good {
            let pred = calib.predict_unclamped(s.gaze_raw_rad, s.head_euler_deg, s.blend_gaze);
            let dx = (pred[0] - s.target_uv[0]) as f64;
            let dy = (pred[1] - s.target_uv[1]) as f64;
            sum += dx * dx + dy * dy;
        }
        calib.rms_residual = (sum / n as f64).sqrt() as f32;
        if calib.rms_residual > CALIB_MAX_RMS {
            return Err(CalibError::PoorFit {
                rms: calib.rms_residual,
            });
        }
        Ok(calib)
    }

    pub fn n_features(&self) -> usize {
        match self.format_version {
            CALIB_FORMAT_VERSION_V6 => CALIB_FEATURES_V6,
            CALIB_FORMAT_VERSION_V7 => CALIB_FEATURES_V7,
            _ => CALIB_FEATURES,
        }
    }

    pub fn format_version(&self) -> u16 {
        self.format_version
    }

    pub fn rms_residual(&self) -> f32 {
        self.rms_residual
    }

    pub fn weights(&self) -> &[[f32; 2]; CALIB_FEATURES] {
        &self.weights
    }

    pub fn predict_unclamped(
        &self,
        gaze_raw_rad: [f32; 2],
        head_euler_deg: [f32; 3],
        blend_gaze: [f32; 5],
    ) -> [f32; 2] {
        let world_raw = world_gaze_rad(gaze_raw_rad, head_euler_deg);
        let world = [
            world_raw[0].clamp(self.feat_min[0], self.feat_max[0]),
            world_raw[1].clamp(self.feat_min[1], self.feat_max[1]),
        ];
        let mut blend = [0.0f32; 5];
        for k in 0..5 {
            blend[k] = blend_gaze[k].clamp(self.feat_min[2 + k], self.feat_max[2 + k]);
        }
        let f = feature_row(world, blend);
        let mut out = [0.0f32; 2];
        for i in 0..CALIB_FEATURES {
            out[0] += f[i] * self.weights[i][0];
            out[1] += f[i] * self.weights[i][1];
        }
        out
    }

    /// Screen UV clamped to `[0.0, 1.0]`.
    pub fn predict(
        &self,
        gaze_raw_rad: [f32; 2],
        head_euler_deg: [f32; 3],
        blend_gaze: [f32; 5],
    ) -> [f32; 2] {
        let p = self.predict_unclamped(gaze_raw_rad, head_euler_deg, blend_gaze);
        [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)]
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        if self.format_version == CALIB_FORMAT_VERSION_V6 {
            let mut out = vec![0u8; CALIB_BYTES_V6];
            out[0..4].copy_from_slice(&CALIB_MAGIC);
            out[4..6].copy_from_slice(&CALIB_FORMAT_VERSION_V6.to_le_bytes());
            out[6..8].copy_from_slice(&(CALIB_FEATURES_V6 as u16).to_le_bytes());
            let mut off = 8;
            for i in V6_TO_V8_WEIGHTS {
                for v in self.weights[i] {
                    out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    off += 4;
                }
            }
            out[off..off + 4].copy_from_slice(&self.rms_residual.to_le_bytes());
            off += 4;
            for v in self.feat_min.iter().chain(self.feat_max.iter()) {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
            let crc = crc32(&out[..off]);
            out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
            return out;
        }
        if self.format_version == CALIB_FORMAT_VERSION_V7 {
            let mut out = vec![0u8; CALIB_BYTES_V7];
            out[0..4].copy_from_slice(&CALIB_MAGIC);
            out[4..6].copy_from_slice(&CALIB_FORMAT_VERSION_V7.to_le_bytes());
            out[6..8].copy_from_slice(&(CALIB_FEATURES_V7 as u16).to_le_bytes());
            let mut off = 8;
            for i in V7_TO_V8_WEIGHTS {
                for v in self.weights[i] {
                    out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    off += 4;
                }
            }
            out[off..off + 4].copy_from_slice(&self.rms_residual.to_le_bytes());
            off += 4;
            for v in self.feat_min.iter().chain(self.feat_max.iter()) {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
            let crc = crc32(&out[..off]);
            out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
            return out;
        }
        let mut out = vec![0u8; CALIB_BYTES];
        out[0..4].copy_from_slice(&CALIB_MAGIC);
        out[4..6].copy_from_slice(&CALIB_FORMAT_VERSION.to_le_bytes());
        out[6..8].copy_from_slice(&(CALIB_FEATURES as u16).to_le_bytes());
        let mut off = 8;
        for row in &self.weights {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out[off..off + 4].copy_from_slice(&self.rms_residual.to_le_bytes());
        off += 4;
        for v in self.feat_min.iter().chain(self.feat_max.iter()) {
            out[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        let crc = crc32(&out[..off]);
        out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CalibError> {
        if bytes.len() < 8 {
            return Err(CalibError::BadFormat("short payload"));
        }
        if bytes[0..4] != CALIB_MAGIC {
            return Err(CalibError::BadFormat("magic"));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        let (expected_len, expected_features) = match version {
            CALIB_FORMAT_VERSION_V6 => (CALIB_BYTES_V6, CALIB_FEATURES_V6),
            CALIB_FORMAT_VERSION_V7 => (CALIB_BYTES_V7, CALIB_FEATURES_V7),
            CALIB_FORMAT_VERSION => (CALIB_BYTES, CALIB_FEATURES),
            _ => return Err(CalibError::BadFormat("version")),
        };
        if bytes.len() < expected_len {
            return Err(CalibError::BadFormat("short payload"));
        }
        let bytes = &bytes[..expected_len];
        let n_features = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
        if n_features != expected_features {
            return Err(CalibError::BadFormat("feature count"));
        }
        let crc_at = expected_len - 4;
        let stored_crc = u32::from_le_bytes([
            bytes[crc_at],
            bytes[crc_at + 1],
            bytes[crc_at + 2],
            bytes[crc_at + 3],
        ]);
        if crc32(&bytes[..crc_at]) != stored_crc {
            return Err(CalibError::BadFormat("checksum"));
        }
        let mut stored_weights = [[0.0f32; 2]; CALIB_FEATURES];
        let mut off = 8;
        for row in stored_weights.iter_mut().take(expected_features) {
            for v in row.iter_mut() {
                *v = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
                off += 4;
                if !v.is_finite() {
                    return Err(CalibError::BadFormat("non-finite weight"));
                }
            }
        }
        let mut weights = [[0.0f32; 2]; CALIB_FEATURES];
        if version == CALIB_FORMAT_VERSION_V6 {
            for (slot, v8_idx) in V6_TO_V8_WEIGHTS.iter().enumerate() {
                weights[*v8_idx] = stored_weights[slot];
            }
        } else if version == CALIB_FORMAT_VERSION_V7 {
            for (slot, v8_idx) in V7_TO_V8_WEIGHTS.iter().enumerate() {
                weights[*v8_idx] = stored_weights[slot];
            }
        } else {
            weights = stored_weights;
        }
        let rms_residual = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        off += 4;
        if !rms_residual.is_finite() {
            return Err(CalibError::BadFormat("non-finite residual"));
        }
        let mut ranges = [0.0f32; CALIB_RANGE_FLOATS];
        for v in ranges.iter_mut() {
            *v = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            off += 4;
            if !v.is_finite() {
                return Err(CalibError::BadFormat("non-finite range"));
            }
        }
        let mut feat_min = [0.0f32; CALIB_RAW_FEATURES];
        let mut feat_max = [0.0f32; CALIB_RAW_FEATURES];
        for k in 0..CALIB_RAW_FEATURES {
            if ranges[k] > ranges[CALIB_RAW_FEATURES + k] {
                return Err(CalibError::BadFormat("inverted range"));
            }
            feat_min[k] = ranges[k];
            feat_max[k] = ranges[CALIB_RAW_FEATURES + k];
        }
        Ok(Self {
            format_version: version,
            weights,
            rms_residual,
            feat_min,
            feat_max,
        })
    }
}

// ================= session drift correction (stretch + translate) =================

/// Stretch-translate correction layered on top of a stored calibration:
/// `target = gain * predicted + offset` per screen axis. Fit from a handful of fixation
/// samples to cancel the posture / illumination / pupil-size drift that builds up after
/// calibration; the literature reports such linear corrections stay valid for roughly
/// 10-15 minutes and then need to be re-estimated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DriftCorrection {
    /// `[gain, offset]` for the horizontal screen coordinate.
    pub x: [f32; 2],
    /// `[gain, offset]` for the vertical screen coordinate.
    pub y: [f32; 2],
}

pub const DRIFT_MIN_SAMPLES: usize = 5;
/// Each axis needs this much spread in the predictions, otherwise the gain is unidentifiable.
pub const DRIFT_MIN_SPAN: f32 = 0.25;
pub const DRIFT_MIN_GAIN: f32 = 0.5;
pub const DRIFT_MAX_GAIN: f32 = 2.5;

#[derive(Debug, Clone, PartialEq)]
pub enum DriftError {
    TooFewSamples { got: usize, need: usize },
    Degenerate(&'static str),
    GainOutOfRange { axis: &'static str, gain: f32 },
    NoCalibration,
}

impl core::fmt::Display for DriftError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            DriftError::TooFewSamples { got, need } => {
                write!(f, "need at least {need} confident drift samples, got {got}")
            }
            DriftError::Degenerate(axis) => {
                write!(f, "drift samples do not span the {axis} axis - look at every corner and the centre")
            }
            DriftError::GainOutOfRange { axis, gain } => write!(
                f,
                "drift {axis} gain {gain:.2} is outside [{DRIFT_MIN_GAIN}, {DRIFT_MAX_GAIN}] - keep the head still and look at each dot"
            ),
            DriftError::NoCalibration => write!(f, "no active calibration to correct"),
        }
    }
}

impl std::error::Error for DriftError {}

impl DriftCorrection {
    pub const fn identity() -> Self {
        Self {
            x: [1.0, 0.0],
            y: [1.0, 0.0],
        }
    }

    pub fn is_identity(&self) -> bool {
        (self.x[0] - 1.0).abs() < 1e-6
            && self.x[1].abs() < 1e-6
            && (self.y[0] - 1.0).abs() < 1e-6
            && self.y[1].abs() < 1e-6
    }

    /// Apply the correction and clamp to the screen.
    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        [
            (self.x[0] * uv[0] + self.x[1]).clamp(0.0, 1.0),
            (self.y[0] * uv[1] + self.y[1]).clamp(0.0, 1.0),
        ]
    }

    /// Least-squares stretch-translate per axis from `(predicted, target)` screen pairs.
    pub fn fit(predicted: &[[f32; 2]], target: &[[f32; 2]]) -> Result<Self, DriftError> {
        let pairs: Vec<([f32; 2], [f32; 2])> = predicted
            .iter()
            .zip(target.iter())
            .filter(|(p, t)| {
                p.iter().chain(t.iter()).all(|v| v.is_finite())
            })
            .map(|(p, t)| (*p, *t))
            .collect();
        if pairs.len() < DRIFT_MIN_SAMPLES {
            return Err(DriftError::TooFewSamples {
                got: pairs.len(),
                need: DRIFT_MIN_SAMPLES,
            });
        }
        let px: Vec<f32> = pairs.iter().map(|(p, _)| p[0]).collect();
        let py: Vec<f32> = pairs.iter().map(|(p, _)| p[1]).collect();
        let tx: Vec<f32> = pairs.iter().map(|(_, t)| t[0]).collect();
        let ty: Vec<f32> = pairs.iter().map(|(_, t)| t[1]).collect();
        Ok(Self {
            x: fit_drift_axis(&px, &tx, "horizontal")?,
            y: fit_drift_axis(&py, &ty, "vertical")?,
        })
    }

    /// Robust stretch-translate fit for online click/dwell anchors: Theil-Sen median slope and
    /// offset per axis, then a least-squares refinement on the inliers. Tolerates a minority of
    /// misclicked anchors without letting them drag the gain out of range.
    pub fn fit_robust(predicted: &[[f32; 2]], target: &[[f32; 2]]) -> Result<Self, DriftError> {
        let pairs: Vec<([f32; 2], [f32; 2])> = predicted
            .iter()
            .zip(target.iter())
            .filter(|(p, t)| p.iter().chain(t.iter()).all(|v| v.is_finite()))
            .map(|(p, t)| (*p, *t))
            .collect();
        if pairs.len() < DRIFT_MIN_SAMPLES {
            return Err(DriftError::TooFewSamples {
                got: pairs.len(),
                need: DRIFT_MIN_SAMPLES,
            });
        }
        let px: Vec<f32> = pairs.iter().map(|(p, _)| p[0]).collect();
        let py: Vec<f32> = pairs.iter().map(|(p, _)| p[1]).collect();
        let tx: Vec<f32> = pairs.iter().map(|(_, t)| t[0]).collect();
        let ty: Vec<f32> = pairs.iter().map(|(_, t)| t[1]).collect();
        Ok(Self {
            x: fit_drift_axis_robust(&px, &tx, "horizontal")?,
            y: fit_drift_axis_robust(&py, &ty, "vertical")?,
        })
    }
}

fn median_f32(mut values: Vec<f32>) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2]
    } else {
        0.5 * (values[n / 2 - 1] + values[n / 2])
    })
}

fn fit_drift_axis_robust(pred: &[f32], target: &[f32], axis: &'static str) -> Result<[f32; 2], DriftError> {
    let n = pred.len();
    let lo = pred.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = pred.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if (hi - lo) < DRIFT_MIN_SPAN {
        return Err(DriftError::Degenerate(axis));
    }
    let mut slopes = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            let dp = pred[j] - pred[i];
            if dp.abs() >= 0.04 {
                let s = (target[j] - target[i]) / dp;
                if s.is_finite() {
                    slopes.push(s);
                }
            }
        }
    }
    let gain = median_f32(slopes).ok_or(DriftError::Degenerate(axis))?;
    if !gain.is_finite() {
        return Err(DriftError::Degenerate(axis));
    }
    if !(DRIFT_MIN_GAIN..=DRIFT_MAX_GAIN).contains(&gain) {
        return Err(DriftError::GainOutOfRange { axis, gain });
    }
    let offsets: Vec<f32> = (0..n).map(|i| target[i] - gain * pred[i]).collect();
    let offset = median_f32(offsets.clone()).ok_or(DriftError::Degenerate(axis))?;
    if !offset.is_finite() {
        return Err(DriftError::Degenerate(axis));
    }
    let residuals: Vec<f32> = (0..n)
        .map(|i| (gain * pred[i] + offset - target[i]).abs())
        .collect();
    let med_res = median_f32(residuals.clone()).unwrap_or(0.0);
    let threshold = (med_res * 3.0).max(0.05);
    let inliers: Vec<usize> = (0..n).filter(|&i| residuals[i] <= threshold).collect();
    if inliers.len() >= DRIFT_MIN_SAMPLES && inliers.len() < n {
        let px: Vec<f32> = inliers.iter().map(|&i| pred[i]).collect();
        let tx: Vec<f32> = inliers.iter().map(|&i| target[i]).collect();
        if let Ok(fit) = fit_drift_axis(&px, &tx, axis) {
            return Ok(fit);
        }
    }
    Ok([gain, offset])
}

fn fit_drift_axis(pred: &[f32], target: &[f32], axis: &'static str) -> Result<[f32; 2], DriftError> {
    let n = pred.len() as f64;
    let mut mean_p = 0.0f64;
    let mut mean_t = 0.0f64;
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for (p, t) in pred.iter().zip(target.iter()) {
        mean_p += *p as f64;
        mean_t += *t as f64;
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    mean_p /= n;
    mean_t /= n;
    if (hi - lo) < DRIFT_MIN_SPAN {
        return Err(DriftError::Degenerate(axis));
    }
    let mut var = 0.0f64;
    let mut cov = 0.0f64;
    for (p, t) in pred.iter().zip(target.iter()) {
        let dp = *p as f64 - mean_p;
        var += dp * dp;
        cov += dp * (*t as f64 - mean_t);
    }
    if var < 1e-9 {
        return Err(DriftError::Degenerate(axis));
    }
    let gain = (cov / var) as f32;
    let offset = (mean_t - (cov / var) * mean_p) as f32;
    if !gain.is_finite() || !offset.is_finite() {
        return Err(DriftError::Degenerate(axis));
    }
    if !(DRIFT_MIN_GAIN..=DRIFT_MAX_GAIN).contains(&gain) {
        return Err(DriftError::GainOutOfRange { axis, gain });
    }
    Ok([gain, offset])
}

/// Base calibration plus the current session drift correction: the mapping the pipeline uses.
#[derive(Clone, Debug, PartialEq)]
pub struct GazeMapping {
    pub calibration: GazeCalibration,
    pub drift: DriftCorrection,
}

impl GazeMapping {
    pub fn new(calibration: GazeCalibration) -> Self {
        Self {
            calibration,
            drift: DriftCorrection::identity(),
        }
    }

    pub fn with_drift(calibration: GazeCalibration, drift: DriftCorrection) -> Self {
        Self { calibration, drift }
    }

    /// Calibrated screen UV with the drift correction applied, clamped to `[0.0, 1.0]`.
    pub fn predict(
        &self,
        gaze_raw_rad: [f32; 2],
        head_euler_deg: [f32; 3],
        blend_gaze: [f32; 5],
    ) -> [f32; 2] {
        let uv = self
            .calibration
            .predict_unclamped(gaze_raw_rad, head_euler_deg, blend_gaze);
        self.drift.apply(uv)
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> CameraModel {
        CameraModel {
            width: 1280,
            height: 720,
            hfov_deg: CameraModel::DEFAULT_HFOV_DEG,
            ipd_mm: CameraModel::DEFAULT_IPD_MM,
            offset_mm: [0.0, 0.0, 0.0],
        }
    }

    fn neutral_landmarks() -> [[f32; 3]; 478] {
        let mut lm = [[0.0f32; 3]; 478];
        lm[LM_RIGHT_EYE_OUTER] = [100.0, 100.0, 0.0];
        lm[LM_RIGHT_EYE_INNER] = [120.0, 100.0, 0.0];
        lm[LM_LEFT_EYE_INNER] = [160.0, 100.0, 0.0];
        lm[LM_LEFT_EYE_OUTER] = [180.0, 100.0, 0.0];
        lm[LM_NOSE_TIP] = [140.0, 150.0, 0.0];
        lm[LM_CHIN] = [140.0, 220.0, 0.0];
        lm[LM_FOREHEAD] = [140.0, 60.0, 0.0];
        lm[LM_RIGHT_IRIS] = [110.0, 100.0, 0.0];
        lm[LM_LEFT_IRIS] = [170.0, 100.0, 0.0];
        lm
    }

    #[test]
    fn backprojection_round_trips_a_known_eye_position() {
        let cam = camera();
        let fx = cam.fx();
        let target = [50.0f32, -30.0, 600.0];
        let du = fx * cam.ipd_mm / target[2];
        let u_mid = cam.width as f32 * 0.5 - target[0] * fx / target[2];
        let v_mid = cam.height as f32 * 0.5 - target[1] * fx / target[2];
        let a = [u_mid - du * 0.5, v_mid];
        let b = [u_mid + du * 0.5, v_mid];
        let got = backproject_eyes(a, b, &cam).expect("valid spacing");
        assert!((got[0] - target[0]).abs() < 0.05, "x={}", got[0]);
        assert!((got[1] - target[1]).abs() < 0.05, "y={}", got[1]);
        assert!((got[2] - target[2]).abs() < 0.5, "z={}", got[2]);
    }

    #[test]
    fn backprojection_adds_camera_offset() {
        let mut cam = camera();
        cam.offset_mm = CameraModel::builtin_offset_mm(300.0, 6.0);
        assert_eq!(cam.offset_mm, [0.0, 144.0, 0.0]);
        let fx = cam.fx();
        let du = fx * cam.ipd_mm / 600.0;
        let got = backproject_eyes([600.0, 360.0], [600.0 + du, 360.0], &cam).unwrap();
        assert!((got[1] - 144.0).abs() < 0.05, "y={}", got[1]);
    }

    #[test]
    fn backprojection_rejects_collapsed_iris_spacing() {
        let cam = camera();
        assert!(backproject_eyes([100.0, 100.0], [101.0, 100.0], &cam).is_none());
    }

    #[test]
    fn gaze_angles_zero_at_eye_centre_and_positive_to_user_right() {
        let cam = camera();
        let lm = neutral_landmarks();
        let center = gaze_angles(&lm, &cam, 600.0).unwrap();
        assert!(center[0].abs() < 1e-4 && center[1].abs() < 1e-4);

        let mut shifted = lm;
        // Looking to the subject's right moves the iris toward the image-left eye corner.
        shifted[LM_RIGHT_IRIS][0] -= 3.0;
        shifted[LM_LEFT_IRIS][0] -= 3.0;
        let g = gaze_angles(&shifted, &cam, 600.0).unwrap();
        assert!(g[0] > 0.0, "gx={}", g[0]);
    }

    #[test]
    fn head_euler_signs() {
        let cam = camera();
        let lm = neutral_landmarks();
        let [yaw, pitch, roll] = head_euler_deg(&lm, &cam);
        assert!(yaw.abs() < 0.01, "yaw={yaw}");
        assert!(pitch.abs() < 10.0, "pitch={pitch}");
        assert!(roll.abs() < 0.01, "roll={roll}");

        let mut turned = lm;
        turned[LM_NOSE_TIP][0] = 120.0;
        assert!(head_euler_deg(&turned, &cam)[0] > 10.0);

        let mut tilted = lm;
        tilted[LM_LEFT_EYE_INNER][1] = 110.0;
        tilted[LM_LEFT_EYE_OUTER][1] = 110.0;
        assert!(head_euler_deg(&tilted, &cam)[2] > 1.0);
    }

    fn synthetic_pose(yaw_deg: f32, pitch_deg: f32, roll_deg: f32, z_mm: f32) -> [[f32; 3]; 478] {
        // Camera axes: x right, y down, z forward. Face forward is -z.
        let yaw = yaw_deg.to_radians();
        let pitch = pitch_deg.to_radians();
        let roll = roll_deg.to_radians();
        let ry = [
            [yaw.cos(), 0.0, yaw.sin()],
            [0.0, 1.0, 0.0],
            [-yaw.sin(), 0.0, yaw.cos()],
        ];
        let rx = [
            [1.0, 0.0, 0.0],
            [0.0, pitch.cos(), pitch.sin()],
            [0.0, -pitch.sin(), pitch.cos()],
        ];
        let rz = [
            [roll.cos(), roll.sin(), 0.0],
            [-roll.sin(), roll.cos(), 0.0],
            [0.0, 0.0, 1.0],
        ];
        let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
            let mut o = [[0.0f32; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
                }
            }
            o
        };
        let r = mul(mul(ry, rx), rz);
        let cam = camera();
        let fx = cam.fx();
        let fy = cam.fy();
        let cx = cam.width as f32 * 0.5;
        let cy = cam.height as f32 * 0.5;
        let mut lm = [[0.0f32; 3]; 478];
        for (k, &idx) in POSE_LANDMARKS.iter().enumerate() {
            let p = apply3(&r, POSE_MODEL_MM[k]);
            let z = p[2] + z_mm;
            lm[idx] = [fx * p[0] / z + cx, fy * p[1] / z + cy, 0.0];
        }
        lm
    }

    #[test]
    fn pnp_recovers_a_synthetic_head_pose() {
        let cam = camera();
        for &(yaw, pitch, roll) in &[(0.0f32, 0.0f32, 0.0f32), (15.0, -8.0, 4.0), (-12.0, 10.0, -5.0)] {
            let lm = synthetic_pose(yaw, pitch, roll, 430.0);
            let (got, t) = solve_head_pose(&lm, &cam, 430.0).expect("pose solve");
            assert!((got[0] - yaw).abs() < 0.6, "yaw {yaw} -> {}", got[0]);
            assert!((got[1] - pitch).abs() < 0.6, "pitch {pitch} -> {}", got[1]);
            assert!((got[2] - roll).abs() < 0.6, "roll {roll} -> {}", got[2]);
            assert!((t[2] - 430.0).abs() < 5.0, "z {}", t[2]);
        }
    }

    fn linear_ground_truth(gaze: [f32; 2], head: [f32; 3], blend: [f32; 5]) -> [f32; 2] {
        // Physically signed: +gaze y (eyes up) maps to a smaller screen v (higher on screen).
        let w = [
            [0.5f32, 0.5],
            [1.2, 0.0],
            [0.0, -1.2],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.15, 0.0],
            [0.0, -0.15],
            [0.1, 0.2],
            [-0.08, 0.06],
            [0.12, -0.05],
            [0.2, -0.1],
            [-0.15, 0.12],
            [0.18, 0.08],
        ];
        let f = feature_row(world_gaze_rad(gaze, head), blend);
        let mut uv = [0.0f32; 2];
        for i in 0..CALIB_FEATURES {
            uv[0] += f[i] * w[i][0];
            uv[1] += f[i] * w[i][1];
        }
        uv
    }

    fn sample(gaze: [f32; 2], head: [f32; 3], blend: [f32; 5]) -> CalibrationSample {
        CalibrationSample {
            gaze_raw_rad: gaze,
            head_euler_deg: head,
            blend_gaze: blend,
            target_uv: linear_ground_truth(gaze, head, blend),
            confidence: 1.0,
        }
    }

    #[test]
    fn calibration_recovers_a_linear_map_from_independent_features() {
        // Gaze, blendshape features and head pose vary independently over 4 affinely independent
        // levels each, so all 11 active columns (bias + 10 features) are identifiable.
        let gazes = [[-0.2f32, 0.1], [0.0, -0.15], [0.2, 0.05], [0.1, -0.1]];
        let blends = [
            [-0.3f32, -0.2, 0.1, 0.2, 0.3],
            [0.0, 0.1, 0.2, 0.3, 0.4],
            [0.35, -0.1, 0.3, 0.4, 0.5],
            [0.1, 0.2, 0.4, 0.5, 0.6],
        ];
        let heads = [[-8.0f32, 4.0, 0.0], [0.0, -3.0, 0.0], [9.0, 6.0, 0.0], [4.0, -6.0, 0.0]];
        let mut samples = Vec::new();
        for g in gazes {
            for b in blends {
                for h in heads {
                    samples.push(sample(g, h, b));
                }
            }
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        assert_eq!(calib.format_version(), 8);
        assert_eq!(calib.n_features(), 14);
        assert_eq!(calib.weights()[3], [0.0, 0.0]);
        assert_eq!(calib.weights()[4], [0.0, 0.0]);
        assert_eq!(calib.weights()[5], [0.0, 0.0]);
        assert!(calib.rms_residual() < 0.01, "rms={}", calib.rms_residual());

        let probe_gaze = [0.1, -0.12];
        let probe_head = [6.0, -5.0, 0.0];
        let probe_blend = [0.12, -0.18, 0.25, 0.35, 0.45];
        let got = calib.predict_unclamped(probe_gaze, probe_head, probe_blend);
        let want = linear_ground_truth(probe_gaze, probe_head, probe_blend);
        assert!((got[0] - want[0]).abs() < 0.02, "got={got:?} want={want:?}");
        assert!((got[1] - want[1]).abs() < 0.02, "got={got:?} want={want:?}");
    }

    #[test]
    fn calibration_requires_five_confident_samples() {
        let good: Vec<_> = (0..5)
            .map(|i| {
                let g = [i as f32 * 0.05 - 0.1, 0.05];
                sample(g, [0.0; 3], [0.1 * i as f32 - 0.2, 0.0, 0.1, 0.2, 0.3])
            })
            .collect();
        assert_eq!(GazeCalibration::fit(&good).unwrap().n_features(), 14);

        let four: Vec<_> = good.iter().take(4).copied().collect();
        assert!(matches!(
            GazeCalibration::fit(&four),
            Err(CalibError::TooFewSamples { got: 4, need: 5 })
        ));
    }

    #[test]
    fn five_point_fit_recovers_an_affine_map_without_ridge_bias() {
        // 5 targets x 6 frames, exactly on an 11-active-feature affine map: the normalised ridge
        // must not bias the fit away from the data.
        let targets = [[0.1f32, 0.1], [0.9, 0.1], [0.5, 0.5], [0.1, 0.9], [0.9, 0.9]];
        let mut samples = Vec::new();
        for (t, &uv) in targets.iter().enumerate() {
            for k in 0..6 {
                let jitter = k as f32 * 0.002;
                let gaze = [(uv[0] - 0.5) * 0.4 + jitter, (0.5 - uv[1]) * 0.4 - jitter];
                let head = [(uv[0] - 0.5) * 12.0, (0.5 - uv[1]) * 8.0, 0.0];
                let blend = [
                    (uv[0] - 0.5) * 0.8 + jitter,
                    (0.5 - uv[1]) * 0.6,
                    0.2 + (0.5 - uv[1]) * 0.3 + jitter * 0.5,
                    0.3 + (uv[0] - 0.5) * 0.2,
                    0.4 - (0.5 - uv[1]) * 0.2,
                ];
                let mut s = sample(gaze, head, blend);
                s.target_uv = uv;
                let _ = t;
                samples.push(s);
            }
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        assert_eq!(calib.n_features(), 14);
        assert!(
            calib.rms_residual() < 0.01,
            "exact affine data must fit, rms={}",
            calib.rms_residual()
        );
        for s in &samples {
            let got = calib.predict_unclamped(s.gaze_raw_rad, s.head_euler_deg, s.blend_gaze);
            assert!(
                (got[0] - s.target_uv[0]).abs() < 0.02 && (got[1] - s.target_uv[1]).abs() < 0.02,
                "got={got:?} want={:?}",
                s.target_uv
            );
        }
    }

    #[test]
    fn world_gaze_cancels_head_turn_and_prediction_clamps_to_the_calibrated_range() {
        // A head turn of +θ moves the head-compensated gaze by HEAD_GAZE_GAIN * θ.
        let theta = 12.0f32.to_radians();
        let w = world_gaze_rad([0.0, 0.05], [12.0, 0.0, 0.0]);
        assert!((w[0] - HEAD_GAZE_GAIN * theta).abs() < 1e-6, "world={w:?}");
        assert!((w[1] - 0.05).abs() < 1e-6, "world={w:?}");
        let cancel = world_gaze_rad([-HEAD_GAZE_GAIN * theta, 0.05], [12.0, 0.0, 0.0]);
        assert!(cancel[0].abs() < 1e-6, "world={cancel:?}");

        let mut samples = Vec::new();
        for &gx in &[-0.25f32, 0.0, 0.25] {
            for &gy in &[-0.25f32, 0.0, 0.25] {
                let gaze = [gx, gy];
                let head = [(gx * 20.0), (gy * 20.0), 0.0];
                let blend = [gx * 1.5, -gy * 1.2, 0.2 + gx, 0.3 - gy, 0.4 + gx * 0.5];
                samples.push(sample(gaze, head, blend));
            }
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        let edge_blend = [0.375, 0.3, 0.45, 0.55, 0.525];
        // gx 0.25 + yaw 20 deg = 0.599 rad, at the top of the calibrated world-gaze range.
        let at_edge = calib.predict_unclamped([0.25, -0.25], [20.0, -20.0, 0.0], edge_blend);
        let far = calib.predict_unclamped([0.9, -0.9], [45.0, -40.0, 0.0], [3.0, 3.0, 3.0, 3.0, 3.0]);
        assert_eq!(at_edge, far, "features must clamp to the calibrated range");
    }

    #[test]
    fn low_confidence_samples_are_ignored() {
        let mut samples: Vec<_> = (0..6)
            .map(|i| {
                let g = [i as f32 * 0.05 - 0.1, 0.05];
                let mut s = sample(g, [0.0; 3], [0.05 * i as f32 - 0.1, 0.02, 0.1, 0.2, 0.3]);
                s.target_uv = [0.1 + 0.15 * i as f32, 0.5];
                s
            })
            .collect();
        for _ in 0..4 {
            samples.push(CalibrationSample {
                gaze_raw_rad: [0.5, 0.5],
                head_euler_deg: [0.0; 3],
                blend_gaze: [0.0; 5],
                target_uv: [0.0, 0.0],
                confidence: 0.1,
            });
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        assert_eq!(calib.n_features(), 14);
        assert!(calib.rms_residual() < 0.05, "rms={}", calib.rms_residual());
    }

    #[test]
    fn calibration_bytes_round_trip_and_detect_corruption() {
        let samples: Vec<_> = (0..7)
            .map(|i| {
                let gaze = [i as f32 * 0.05 - 0.15, 0.05];
                let head = [0.0, 0.0, 0.0];
                let blend = [i as f32 * 0.05 - 0.15, -0.05, 0.1, 0.2, 0.3];
                let mut s = sample(gaze, head, blend);
                s.target_uv = [0.1 + 0.12 * i as f32, 0.3];
                s
            })
            .collect();
        let calib = GazeCalibration::fit(&samples).unwrap();
        let bytes = calib.to_bytes();
        assert_eq!(bytes.len(), CALIB_BYTES);
        assert_eq!(CALIB_BYTES, 184);
        assert_eq!(CALIB_BYTES_V7, 160);
        assert_eq!(CALIB_BYTES_V6, 136);
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 8);
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 14);
        let back = GazeCalibration::from_bytes(&bytes).unwrap();
        assert_eq!(back.format_version(), 8);
        assert_eq!(back.n_features(), calib.n_features());
        assert_eq!(back.weights, calib.weights);
        assert_eq!(back.rms_residual, calib.rms_residual);

        let mut corrupt = bytes.clone();
        corrupt[20] ^= 0xFF;
        assert!(GazeCalibration::from_bytes(&corrupt).is_err());
        assert!(GazeCalibration::from_bytes(&bytes[..10]).is_err());
    }

    fn v6_record_bytes(weights: [[f32; 2]; 8], rms: f32, ranges: [f32; 14]) -> Vec<u8> {
        let mut out = vec![0u8; CALIB_BYTES_V6];
        out[0..4].copy_from_slice(&CALIB_MAGIC);
        out[4..6].copy_from_slice(&CALIB_FORMAT_VERSION_V6.to_le_bytes());
        out[6..8].copy_from_slice(&(CALIB_FEATURES_V6 as u16).to_le_bytes());
        let mut off = 8;
        for row in weights {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out[off..off + 4].copy_from_slice(&rms.to_le_bytes());
        off += 4;
        for v in ranges {
            out[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        let crc = crc32(&out[..off]);
        out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    #[test]
    fn legacy_v6_record_loads_predicts_and_reserializes_without_changing_bytes() {
        // v6 feature order: [1, wx, wy, look_x, look_y, blink, squint, brow].
        let weights = [
            [0.5f32, 0.5],
            [1.0, 0.0],
            [0.0, -1.0],
            [0.1, 0.0],
            [0.0, 0.2],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
        ];
        let ranges = [
            -0.5f32, -0.5, -1.0, -1.0, 0.0, 0.0, 0.0,
            0.5, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0,
        ];
        let bytes = v6_record_bytes(weights, 0.07, ranges);
        assert_eq!(bytes.len(), 136);
        let calib = GazeCalibration::from_bytes(&bytes).unwrap();
        assert_eq!(calib.format_version(), 6);
        assert_eq!(calib.n_features(), 8);
        // Quadratic and interaction slots stay zero; linear slots map to the v8 layout.
        assert_eq!(calib.weights()[0], [0.5, 0.5]);
        assert_eq!(calib.weights()[1], [1.0, 0.0]);
        assert_eq!(calib.weights()[2], [0.0, -1.0]);
        assert_eq!(calib.weights()[3], [0.0, 0.0]);
        assert_eq!(calib.weights()[4], [0.0, 0.0]);
        assert_eq!(calib.weights()[5], [0.0, 0.0]);
        assert_eq!(calib.weights()[6], [0.1, 0.0]);
        assert_eq!(calib.weights()[7], [0.0, 0.2]);
        assert_eq!(calib.weights()[8], [0.0, 0.0]);
        assert_eq!(calib.weights()[9], [0.0, 0.0]);
        assert_eq!(calib.weights()[10], [0.0, 0.0]);
        assert_eq!(calib.weights()[11], [0.0, 0.0]);
        assert_eq!(calib.weights()[12], [0.0, 0.0]);
        assert_eq!(calib.weights()[13], [0.0, 0.0]);

        let got = calib.predict_unclamped([0.2, -0.1], [0.0; 3], [0.5, 0.3, 0.2, 0.1, 0.0]);
        assert!((got[0] - 0.75).abs() < 1e-5, "got={got:?}");
        assert!((got[1] - 0.66).abs() < 1e-5, "got={got:?}");
        // Clamping still applies to the seven base features, and predict clamps to [0, 1].
        let far = calib.predict_unclamped([2.0, -2.0], [0.0; 3], [2.0; 5]);
        assert!((far[0] - 1.1).abs() < 1e-5, "far={far:?}");
        assert!((far[1] - 1.2).abs() < 1e-5, "far={far:?}");
        assert_eq!(calib.predict([2.0, -2.0], [0.0; 3], [2.0; 5]), [1.0, 1.0]);

        // A loaded legacy calibration keeps its v6 serialization (and drift fingerprint).
        assert_eq!(calib.to_bytes(), bytes);
        for pos in 0..CALIB_BYTES_V6 {
            let mut mutated = bytes.clone();
            mutated[pos] ^= 0x5A;
            assert!(
                GazeCalibration::from_bytes(&mutated).is_err(),
                "v6 mutation at byte {pos} was accepted"
            );
        }
        assert!(GazeCalibration::from_bytes(&bytes[..CALIB_BYTES_V6 - 1]).is_err());
        assert!(GazeCalibration::from_bytes(&bytes[..8]).is_err());
    }

    fn v7_record_bytes(weights: [[f32; 2]; 11], rms: f32, ranges: [f32; 14]) -> Vec<u8> {
        let mut out = vec![0u8; CALIB_BYTES_V7];
        out[0..4].copy_from_slice(&CALIB_MAGIC);
        out[4..6].copy_from_slice(&CALIB_FORMAT_VERSION_V7.to_le_bytes());
        out[6..8].copy_from_slice(&(CALIB_FEATURES_V7 as u16).to_le_bytes());
        let mut off = 8;
        for row in weights {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out[off..off + 4].copy_from_slice(&rms.to_le_bytes());
        off += 4;
        for v in ranges {
            out[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        let crc = crc32(&out[..off]);
        out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    #[test]
    fn v8_interaction_features_clamp_base_before_deriving() {
        let mut weights = [[0.0f32; 2]; CALIB_FEATURES];
        weights[11] = [1.0, 0.0]; // wy*blink
        let calib = GazeCalibration {
            format_version: CALIB_FORMAT_VERSION,
            weights,
            rms_residual: 0.0,
            feat_min: [-0.2, -0.2, -0.5, -0.5, 0.0, 0.0, 0.0],
            feat_max: [0.2, 0.2, 0.5, 0.5, 1.0, 1.0, 1.0],
        };
        // Within range: wy = -0.1, blink = 0.5 -> interaction -0.05.
        let in_range = calib.predict_unclamped([0.0, -0.1], [0.0; 3], [0.0, 0.0, 0.5, 0.0, 0.0]);
        assert!((in_range[0] + 0.05).abs() < 1e-6, "in_range={in_range:?}");
        // Far outside: base features clamp first, then the interaction is derived.
        let far = calib.predict_unclamped([0.0, 2.0], [0.0; 3], [0.0, 0.0, 2.0, 0.0, 0.0]);
        assert!((far[0] - 0.2).abs() < 1e-6, "far={far:?}");
        assert_eq!(
            far,
            calib.predict_unclamped([0.0, 0.2], [0.0; 3], [0.0, 0.0, 1.0, 0.0, 0.0])
        );
    }

    #[test]
    fn legacy_v7_quadratic_record_loads_predicts_and_reserializes_without_changing_bytes() {
        // v7 feature order: [1, wx, wy, wx^2, wy^2, wx*wy, look_x, look_y, blink, squint, brow].
        let weights = [
            [0.5f32, 0.5],
            [1.0, 0.0],
            [0.0, -1.0],
            [0.4, 0.0],
            [0.0, -0.3],
            [0.2, -0.1],
            [0.1, 0.0],
            [0.0, 0.2],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
        ];
        let ranges = [
            -0.5f32, -0.5, -1.0, -1.0, 0.0, 0.0, 0.0,
            0.5, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0,
        ];
        let bytes = v7_record_bytes(weights, 0.07, ranges);
        assert_eq!(bytes.len(), 160);
        let calib = GazeCalibration::from_bytes(&bytes).unwrap();
        assert_eq!(calib.format_version(), 7);
        assert_eq!(calib.n_features(), 11);
        // Quadratic slots stay active; interaction slots are zero.
        assert_eq!(calib.weights()[0], [0.5, 0.5]);
        assert_eq!(calib.weights()[1], [1.0, 0.0]);
        assert_eq!(calib.weights()[2], [0.0, -1.0]);
        assert_eq!(calib.weights()[3], [0.4, 0.0]);
        assert_eq!(calib.weights()[4], [0.0, -0.3]);
        assert_eq!(calib.weights()[5], [0.2, -0.1]);
        assert_eq!(calib.weights()[6], [0.1, 0.0]);
        assert_eq!(calib.weights()[7], [0.0, 0.2]);
        assert_eq!(calib.weights()[11], [0.0, 0.0]);
        assert_eq!(calib.weights()[12], [0.0, 0.0]);
        assert_eq!(calib.weights()[13], [0.0, 0.0]);

        let got = calib.predict_unclamped([0.2, -0.1], [0.0; 3], [0.5, 0.3, 0.2, 0.1, 0.0]);
        let want = [
            0.5 + 1.0 * 0.2 + 0.4 * 0.04 + 0.2 * (-0.02) + 0.1 * 0.5,
            0.5 - 1.0 * -0.1 - 0.3 * 0.01 - 0.1 * (-0.02) + 0.2 * 0.3,
        ];
        assert!((got[0] - want[0]).abs() < 1e-5, "got={got:?}");
        assert!((got[1] - want[1]).abs() < 1e-5, "got={got:?}");

        // A loaded legacy calibration keeps its v7 serialization (and drift fingerprint).
        assert_eq!(calib.to_bytes(), bytes);
        for pos in 0..CALIB_BYTES_V7 {
            let mut mutated = bytes.clone();
            mutated[pos] ^= 0x5A;
            assert!(
                GazeCalibration::from_bytes(&mutated).is_err(),
                "v7 mutation at byte {pos} was accepted"
            );
        }
        assert!(GazeCalibration::from_bytes(&bytes[..CALIB_BYTES_V7 - 1]).is_err());
    }

    #[test]
    fn vertical_eyelid_interaction_terms_are_fitted_and_round_trip_as_v8() {
        let mut samples = Vec::new();
        for row in 0..3u8 {
            for col in 0..3u8 {
                let uv = [0.1 + 0.4 * col as f32, 0.1 + 0.4 * row as f32];
                for k in 0..6 {
                    let jitter = k as f32 * 0.001;
                    let gx = (uv[0] - 0.5) * 0.5 + jitter;
                    let gy = (0.5 - uv[1]) * 0.4 - jitter;
                    let blend = [gx * 0.5, gy * 0.5, 0.2 + 0.1 * gy, 0.3 - 0.1 * gy, 0.4];
                    let mut s = sample([gx, gy], [0.0; 3], blend);
                    s.target_uv = [
                        0.5 + gx + 0.5 * gy * blend[2] - 0.3 * gy * blend[3],
                        0.5 - gy + 0.4 * gy * blend[2] + 0.6 * gy * blend[3] + 0.2 * gy * blend[4],
                    ];
                    samples.push(s);
                }
            }
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        assert_eq!(calib.format_version(), 8);
        assert_eq!(calib.n_features(), 14);
        assert!(calib.rms_residual() < 0.02, "rms={}", calib.rms_residual());
        for s in &samples {
            let got = calib.predict_unclamped(s.gaze_raw_rad, s.head_euler_deg, s.blend_gaze);
            assert!(
                (got[0] - s.target_uv[0]).abs() < 0.03 && (got[1] - s.target_uv[1]).abs() < 0.03,
                "got={got:?} want={:?}",
                s.target_uv
            );
        }
        let bytes = calib.to_bytes();
        assert_eq!(bytes.len(), CALIB_BYTES);
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 8);
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 14);
        let back = GazeCalibration::from_bytes(&bytes).unwrap();
        assert_eq!(back.format_version(), 8);
        assert_eq!(back.weights, calib.weights);
        assert_eq!(back.rms_residual, calib.rms_residual);
        let probe = calib.predict([0.2, -0.15], [1.0, -1.0, 0.0], [0.1, -0.1, 0.2, 0.3, 0.4]);
        assert_eq!(
            probe,
            back.predict([0.2, -0.15], [1.0, -1.0, 0.0], [0.1, -0.1, 0.2, 0.3, 0.4])
        );
    }

    #[test]
    fn calibration_rejects_sessions_where_the_gaze_did_not_follow_the_grid() {
        // Same (noise) gaze at every target: the horizontal separation check must reject it.
        let mut samples = Vec::new();
        for t in 0..9u8 {
            let uv = [0.1 + 0.4 * (t % 3) as f32, 0.1 + 0.4 * (t / 3) as f32];
            for k in 0..6 {
                let jitter = k as f32 * 0.002;
                let mut s = sample([-0.05 + jitter, 0.09 - jitter], [0.0; 3], [0.1, 0.0, 0.2, 0.3, 0.4]);
                s.target_uv = uv;
                samples.push(s);
            }
        }
        assert!(matches!(
            GazeCalibration::fit(&samples),
            Err(CalibError::Degenerate("horizontal"))
        ));
    }

    #[test]
    fn calibration_rejects_a_poor_fit_residual() {
        // Gaze moves left/right with the columns, but the centre column's targets jump between
        // the two edges, so no affine map explains them and the residual must trip the gate.
        let mut samples = Vec::new();
        for t in 0..9u8 {
            let col = (t % 3) as f32;
            let row = (t / 3) as f32;
            let target_u = if col == 1.0 {
                if row < 1.5 { 0.0 } else { 1.0 }
            } else {
                0.1 + 0.4 * col
            };
            let gaze_x = (0.1 + 0.4 * col - 0.5) * 0.3;
            for k in 0..6 {
                let jitter = k as f32 * 0.001;
                let mut s = sample([gaze_x + jitter, 0.0], [0.0; 3], [0.0; 5]);
                s.target_uv = [target_u, 0.5];
                samples.push(s);
            }
        }
        assert!(matches!(
            GazeCalibration::fit(&samples),
            Err(CalibError::PoorFit { .. })
        ));
    }

    fn grid_samples() -> Vec<CalibrationSample> {
        let mut samples = Vec::new();
        for t in 0..9u8 {
            let uv = [0.1 + 0.4 * (t % 3) as f32, 0.1 + 0.4 * (t / 3) as f32];
            for k in 0..6 {
                let jitter = k as f32 * 0.001;
                let gx = (uv[0] - 0.5) * 0.3 + jitter;
                let gy = (0.5 - uv[1]) * 0.2 - jitter;
                let mut s = sample([gx, gy], [0.0; 3], [gx, gy, 0.2, 0.3, 0.4]);
                s.target_uv = uv;
                samples.push(s);
            }
        }
        samples
    }

    #[test]
    fn calibration_from_bytes_fuzz_and_single_byte_mutations_never_panic() {
        let calib = GazeCalibration::fit(&grid_samples()).unwrap();
        let valid = calib.to_bytes();
        assert_eq!(valid.len(), CALIB_BYTES);
        assert!(GazeCalibration::from_bytes(&valid).is_ok());

        let mut state = 0x243F_6A88_85A3_08D3u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let mut accepted = 0usize;
        for len in 0..=(CALIB_BYTES + 8) {
            for _ in 0..8 {
                let buf: Vec<u8> = (0..len).map(|_| (next() & 0xFF) as u8).collect();
                if let Ok(c) = GazeCalibration::from_bytes(&buf) {
                    accepted += 1;
                    assert!(c.weights.iter().flatten().all(|w| w.is_finite()));
                }
            }
        }
        assert_eq!(accepted, 0, "random bytes must never decode as a calibration");

        // Every single-byte mutation of a valid record is rejected (magic / version / count /
        // checksum / non-finite field / inverted range).
        for pos in 0..CALIB_BYTES {
            let mut m = valid.clone();
            m[pos] ^= 0x5A;
            assert!(
                GazeCalibration::from_bytes(&m).is_err(),
                "mutation at byte {pos} was accepted"
            );
        }

        // A NaN weight with a fixed-up CRC is rejected as non-finite.
        let mut nan = valid.clone();
        nan[8..12].copy_from_slice(&f32::NAN.to_le_bytes());
        let crc = crc32(&nan[..CALIB_BYTES - 4]);
        nan[CALIB_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            GazeCalibration::from_bytes(&nan),
            Err(CalibError::BadFormat("non-finite weight"))
        ));

        // Inverted feature range with a fixed-up CRC is rejected.
        let mut inv = valid;
        // ranges start after 8 header bytes + 14*2*4 weight bytes + 4 residual bytes = 124.
        let range_at = 8 + CALIB_FEATURES * 2 * 4 + 4;
        inv[range_at..range_at + 4].copy_from_slice(&10.0f32.to_le_bytes());
        inv[range_at + CALIB_RAW_FEATURES * 4..range_at + CALIB_RAW_FEATURES * 4 + 4]
            .copy_from_slice(&(-10.0f32).to_le_bytes());
        let crc = crc32(&inv[..CALIB_BYTES - 4]);
        inv[CALIB_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            GazeCalibration::from_bytes(&inv),
            Err(CalibError::BadFormat("inverted range"))
        ));
    }

    #[test]
    fn calibration_fit_survives_non_finite_and_degenerate_samples() {
        let mut samples = grid_samples();
        // Two samples with NaN features are filtered out; the remaining 54 still fit.
        let mut bad = sample([f32::NAN, 0.0], [0.0; 3], [0.0; 5]);
        bad.target_uv = [0.5, 0.5];
        samples.push(bad);
        let mut bad_head = sample([0.0, 0.0], [f32::NAN, 0.0, 0.0], [0.0; 5]);
        bad_head.target_uv = [0.5, 0.5];
        samples.push(bad_head);
        let calib = GazeCalibration::fit(&samples).expect("valid samples still fit");
        let p = calib.predict([0.1, -0.1], [2.0, -1.0, 0.0], [0.1, 0.2, 0.3, 0.4, 0.5]);
        assert!(p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));

        // All-identical features (singular Gram matrix): either a finite fit or a clean error.
        let identical: Vec<_> = (0..8)
            .map(|_| sample([0.05, 0.05], [0.0; 3], [0.0; 5]))
            .collect();
        if let Ok(c) = GazeCalibration::fit(&identical) {
            let q = c.predict([0.05, 0.05], [0.0; 3], [0.0; 5]);
            assert!(q.iter().all(|v| v.is_finite()));
        }

        // All-zero targets: no horizontal/vertical groups, so the gates are skipped and the fit
        // either succeeds with finite output or fails cleanly.
        let zeros: Vec<_> = grid_samples()
            .into_iter()
            .map(|mut s| {
                s.target_uv = [0.0, 0.0];
                s
            })
            .collect();
        if let Ok(c) = GazeCalibration::fit(&zeros) {
            let q = c.predict([0.1, 0.0], [0.0; 3], [0.1, 0.0, 0.2, 0.3, 0.4]);
            assert!(q.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn head_pose_and_gaze_reject_or_survive_degenerate_landmarks() {
        let cam = camera();
        // All-zero landmarks: PnP cannot converge, the 2D fallback still returns finite angles.
        let zeros = [[0.0f32; 3]; 478];
        let e = head_euler_deg(&zeros, &cam);
        assert!(e.iter().all(|v| v.is_finite()), "zero landmarks -> {e:?}");

        // NaN in the iris landmarks: no gaze angles, no panic in the head pose.
        let mut nan = neutral_landmarks();
        nan[LM_RIGHT_IRIS] = [f32::NAN, 0.0, 0.0];
        assert!(gaze_angles(&nan, &cam, 600.0).is_none());
        assert!(gaze_angles(&neutral_landmarks(), &cam, 0.0).is_none());
        assert!(gaze_angles(&neutral_landmarks(), &cam, f32::NAN).is_none());
        let _ = head_euler_deg(&nan, &cam);

        // Extreme coordinates: finite output, no panic.
        let mut far = neutral_landmarks();
        for lm in far.iter_mut() {
            lm[0] *= 1e4;
            lm[1] *= 1e4;
        }
        let e = head_euler_deg(&far, &cam);
        assert!(e.iter().all(|v| v.is_finite()), "far landmarks -> {e:?}");

        // Back-projection with NaN or collapsed spacing returns None.
        assert!(backproject_eyes([f32::NAN, 100.0], [200.0, 100.0], &cam).is_none());
        assert!(backproject_eyes([100.0, 100.0], [f32::INFINITY, 100.0], &cam).is_none());

        // solve_head_pose returns None for non-finite observations.
        let mut nan_obs = neutral_landmarks();
        nan_obs[LM_NOSE_TIP] = [f32::NAN, f32::NAN, 0.0];
        assert!(solve_head_pose(&nan_obs, &cam, 500.0).is_none());
    }

    fn drift_grid() -> [[f32; 2]; 5] {
        [[0.1, 0.1], [0.9, 0.1], [0.5, 0.5], [0.1, 0.9], [0.9, 0.9]]
    }

    #[test]
    fn drift_correction_fit_recovers_stretch_and_translate() {
        let pred = drift_grid();
        // Stretch + translate on both axes, all targets inside the screen.
        let target: Vec<[f32; 2]> = pred
            .iter()
            .map(|p| [p[0] * 0.95 + 0.04, p[1] * 1.1 - 0.02])
            .collect();
        let d = DriftCorrection::fit(&pred, &target).expect("fit");
        assert!((d.x[0] - 0.95).abs() < 1e-4, "{:?}", d);
        assert!((d.x[1] - 0.04).abs() < 1e-4, "{:?}", d);
        assert!((d.y[0] - 1.1).abs() < 1e-4, "{:?}", d);
        assert!((d.y[1] + 0.02).abs() < 1e-4, "{:?}", d);
        for (p, t) in pred.iter().zip(target.iter()) {
            let got = d.apply(*p);
            assert!((got[0] - t[0]).abs() < 1e-4 && (got[1] - t[1]).abs() < 1e-4);
        }
        assert!(!d.is_identity());
        assert!(DriftCorrection::identity().is_identity());
        // Clamps to the screen.
        assert_eq!(d.apply([-1.0, 2.0]), [0.0, 1.0]);
    }


    #[test]
    fn drift_robust_fit_ignores_outlier_anchors() {
        let mut pred = Vec::new();
        let mut target = Vec::new();
        for i in 0..10 {
            let p = 0.05 + 0.09 * i as f32;
            let q = 0.05 + 0.09 * i as f32;
            pred.push([p, q]);
            target.push([0.9 * p + 0.08, 0.85 * q + 0.12]);
        }
        // Two gross misclicks: one in each axis and one combined.
        pred.push([0.20, 0.70]);
        target.push([0.95, 0.05]);
        pred.push([0.80, 0.30]);
        target.push([0.10, 0.95]);
        let robust = DriftCorrection::fit_robust(&pred, &target).expect("robust fit");
        assert!((robust.x[0] - 0.9).abs() < 0.03, "x gain {:?}", robust.x);
        assert!((robust.x[1] - 0.08).abs() < 0.03, "x off {:?}", robust.x);
        assert!((robust.y[0] - 0.85).abs() < 0.03, "y gain {:?}", robust.y);
        assert!((robust.y[1] - 0.12).abs() < 0.03, "y off {:?}", robust.y);
        let robust_err = (robust.x[0] - 0.9).abs() + (robust.y[0] - 0.85).abs();
        if let Ok(plain) = DriftCorrection::fit(&pred, &target) {
            let plain_err = (plain.x[0] - 0.9).abs() + (plain.y[0] - 0.85).abs();
            assert!(robust_err < plain_err, "robust {robust_err} plain {plain_err}");
        }
        let too_few = DriftCorrection::fit_robust(&pred[..4], &target[..4]);
        assert!(matches!(too_few, Err(DriftError::TooFewSamples { .. })));
    }

    #[test]
    fn drift_correction_rejects_bad_samples() {
        let pred = drift_grid();
        let target = pred;
        assert!(matches!(
            DriftCorrection::fit(&pred[..4], &target[..4]),
            Err(DriftError::TooFewSamples { got: 4, need: 5 })
        ));
        // All samples on one point: no spread.
        let flat = [[0.5, 0.5]; 6];
        assert!(matches!(
            DriftCorrection::fit(&flat, &flat),
            Err(DriftError::Degenerate(_))
        ));
        // A vertical-only set leaves the horizontal gain unidentifiable.
        let vpred = [[0.5, 0.1], [0.5, 0.3], [0.5, 0.5], [0.5, 0.7], [0.5, 0.9]];
        assert!(matches!(
            DriftCorrection::fit(&vpred, &vpred),
            Err(DriftError::Degenerate("horizontal"))
        ));
        // Target moving opposite to prediction -> negative gain rejected.
        let flipped: Vec<[f32; 2]> = pred.iter().map(|p| [1.0 - p[0], p[1]]).collect();
        assert!(matches!(
            DriftCorrection::fit(&pred, &flipped),
            Err(DriftError::GainOutOfRange { axis: "horizontal", .. })
        ));
        // Non-finite pairs are ignored; a single NaN row still leaves 5 good samples.
        let mut pred_nan = pred.to_vec();
        pred_nan.push([f32::NAN, 0.5]);
        let mut target_nan = target.to_vec();
        target_nan.push([0.5, 0.5]);
        assert!(DriftCorrection::fit(&pred_nan, &target_nan).is_ok());
    }

    #[test]
    fn gaze_mapping_applies_drift_after_the_base_calibration() {
        let mut samples = Vec::new();
        for i in 0..12u8 {
            let gx = (i as f32 - 5.5) * 0.04;
            let gy = (i as f32 % 3.0 - 1.0) * 0.04;
            samples.push(CalibrationSample {
                gaze_raw_rad: [gx, gy],
                head_euler_deg: [0.0; 3],
                blend_gaze: [0.0; 5],
                target_uv: [0.5 + gx, 0.5 - gy],
                confidence: 1.0,
            });
        }
        let calib = GazeCalibration::fit(&samples).expect("calib");
        let base = calib.predict([0.0, 0.0], [0.0; 3], [0.0; 5]);
        let drift = DriftCorrection {
            x: [1.0, 0.1],
            y: [1.0, -0.05],
        };
        let mapping = GazeMapping::with_drift(calib.clone(), drift);
        let mapped = mapping.predict([0.0, 0.0], [0.0; 3], [0.0; 5]);
        assert!((mapped[0] - (base[0] + 0.1)).abs() < 1e-5);
        assert!((mapped[1] - (base[1] - 0.05)).abs() < 1e-5);
        // Identity mapping matches the raw calibration prediction.
        let plain = GazeMapping::new(calib);
        assert_eq!(plain.predict([0.0, 0.0], [0.0; 3], [0.0; 5]), base);
    }
}
