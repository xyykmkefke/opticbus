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

/// Approximate `[Yaw, Pitch, Roll]` in degrees from 478 image-pixel landmarks.
///
/// Signs: yaw positive = subject turns to their right; pitch positive = looks up;
/// roll positive = head tilts toward the subject's right shoulder.
/// This is a 2D heuristic placeholder until a PnP solve is wired in.
pub fn head_euler_deg(landmarks: &[[f32; 3]; 478]) -> [f32; 3] {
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

// ================= 5/7-feature ridge-regression screen calibration =================

pub const CALIB_MIN_CONFIDENCE: f32 = 0.5;
pub const CALIB_MIN_SAMPLES_AFFINE: usize = 5;
pub const CALIB_MIN_SAMPLES_WITH_HEAD: usize = 7;
pub const CALIB_RIDGE_LAMBDA: f32 = 1e-3;

const CALIB_MAGIC: [u8; 4] = *b"OGCL";
const CALIB_FORMAT_VERSION: u16 = 1;
pub const CALIB_BYTES: usize = 4 + 2 + 2 + 7 * 2 * 4 + 4 + 4;

#[derive(Copy, Clone, Debug)]
pub struct CalibrationSample {
    pub gaze_raw_rad: [f32; 2],
    pub head_euler_deg: [f32; 3],
    pub target_uv: [f32; 2],
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalibError {
    TooFewSamples { got: usize, need: usize },
    Singular,
    BadFormat(&'static str),
}

impl core::fmt::Display for CalibError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CalibError::TooFewSamples { got, need } => {
                write!(f, "need at least {need} confident samples, got {got}")
            }
            CalibError::Singular => write!(f, "normal equations are singular"),
            CalibError::BadFormat(why) => write!(f, "invalid calibration payload: {why}"),
        }
    }
}

impl std::error::Error for CalibError {}

#[derive(Clone, Debug, PartialEq)]
pub struct GazeCalibration {
    n_features: usize,
    weights: [[f32; 2]; 7],
    rms_residual: f32,
}

fn feature_row(gaze: [f32; 2], head_deg: [f32; 3], p: usize) -> [f32; 7] {
    let [gx, gy] = gaze;
    let yaw = head_deg[0].to_radians();
    let pitch = head_deg[1].to_radians();
    let mut f = [0.0f32; 7];
    f[0] = 1.0;
    f[1] = gx;
    f[2] = gy;
    f[3] = yaw;
    f[4] = pitch;
    if p == 7 {
        f[5] = gx * yaw;
        f[6] = gy * pitch;
    }
    f
}

/// Gauss-Jordan elimination with partial pivoting on `[a | b]`, `p` unknowns, 2 outputs.
fn solve_ridge(mut a: [[f32; 7]; 7], mut b: [[f32; 2]; 7], p: usize) -> Option<[[f32; 2]; 7]> {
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
    let mut out = [[0.0f32; 2]; 7];
    out[..p].copy_from_slice(&b[..p]);
    Some(out)
}

impl GazeCalibration {
    /// Fit `W = (X^T X + lambda I)^-1 X^T Y`.
    ///
    /// With 5–6 confident samples the 5-feature affine model is used (exactly determined,
    /// no interaction terms). With 7+ samples the 7-feature model with head-pose terms is
    /// used, which is what avoids the underdetermined 5-sample / 7-feature case.
    pub fn fit(samples: &[CalibrationSample]) -> Result<Self, CalibError> {
        let good: Vec<&CalibrationSample> = samples
            .iter()
            .filter(|s| {
                s.confidence >= CALIB_MIN_CONFIDENCE
                    && s.gaze_raw_rad.iter().all(|v| v.is_finite())
                    && s.head_euler_deg.iter().all(|v| v.is_finite())
                    && s.target_uv.iter().all(|v| v.is_finite())
            })
            .collect();

        let n = good.len();
        let p = if n >= CALIB_MIN_SAMPLES_WITH_HEAD {
            7
        } else if n >= CALIB_MIN_SAMPLES_AFFINE {
            5
        } else {
            return Err(CalibError::TooFewSamples {
                got: n,
                need: CALIB_MIN_SAMPLES_AFFINE,
            });
        };

        let mut xtx = [[0.0f32; 7]; 7];
        let mut xty = [[0.0f32; 2]; 7];
        for s in &good {
            let f = feature_row(s.gaze_raw_rad, s.head_euler_deg, p);
            for i in 0..p {
                for j in 0..p {
                    xtx[i][j] += f[i] * f[j];
                }
                xty[i][0] += f[i] * s.target_uv[0];
                xty[i][1] += f[i] * s.target_uv[1];
            }
        }
        for i in 0..p {
            xtx[i][i] += CALIB_RIDGE_LAMBDA;
        }

        let weights = solve_ridge(xtx, xty, p).ok_or(CalibError::Singular)?;
        let mut calib = Self {
            n_features: p,
            weights,
            rms_residual: 0.0,
        };

        let mut sum = 0.0f64;
        for s in &good {
            let pred = calib.predict_unclamped(s.gaze_raw_rad, s.head_euler_deg);
            let dx = (pred[0] - s.target_uv[0]) as f64;
            let dy = (pred[1] - s.target_uv[1]) as f64;
            sum += dx * dx + dy * dy;
        }
        calib.rms_residual = (sum / n as f64).sqrt() as f32;
        Ok(calib)
    }

    pub fn n_features(&self) -> usize {
        self.n_features
    }

    pub fn rms_residual(&self) -> f32 {
        self.rms_residual
    }

    pub fn weights(&self) -> &[[f32; 2]; 7] {
        &self.weights
    }

    pub fn predict_unclamped(&self, gaze_raw_rad: [f32; 2], head_euler_deg: [f32; 3]) -> [f32; 2] {
        let f = feature_row(gaze_raw_rad, head_euler_deg, self.n_features);
        let mut out = [0.0f32; 2];
        for i in 0..self.n_features {
            out[0] += f[i] * self.weights[i][0];
            out[1] += f[i] * self.weights[i][1];
        }
        out
    }

    /// Screen UV clamped to `[0.0, 1.0]`.
    pub fn predict(&self, gaze_raw_rad: [f32; 2], head_euler_deg: [f32; 3]) -> [f32; 2] {
        let p = self.predict_unclamped(gaze_raw_rad, head_euler_deg);
        [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)]
    }

    pub fn to_bytes(&self) -> [u8; CALIB_BYTES] {
        let mut out = [0u8; CALIB_BYTES];
        out[0..4].copy_from_slice(&CALIB_MAGIC);
        out[4..6].copy_from_slice(&CALIB_FORMAT_VERSION.to_le_bytes());
        out[6..8].copy_from_slice(&(self.n_features as u16).to_le_bytes());
        let mut off = 8;
        for row in &self.weights {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out[off..off + 4].copy_from_slice(&self.rms_residual.to_le_bytes());
        off += 4;
        let crc = crc32(&out[..off]);
        out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CalibError> {
        if bytes.len() < CALIB_BYTES {
            return Err(CalibError::BadFormat("short payload"));
        }
        let bytes = &bytes[..CALIB_BYTES];
        if bytes[0..4] != CALIB_MAGIC {
            return Err(CalibError::BadFormat("magic"));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != CALIB_FORMAT_VERSION {
            return Err(CalibError::BadFormat("version"));
        }
        let n_features = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
        if n_features != 5 && n_features != 7 {
            return Err(CalibError::BadFormat("feature count"));
        }
        let stored_crc = u32::from_le_bytes([bytes[68], bytes[69], bytes[70], bytes[71]]);
        if crc32(&bytes[..68]) != stored_crc {
            return Err(CalibError::BadFormat("checksum"));
        }
        let mut weights = [[0.0f32; 2]; 7];
        let mut off = 8;
        for row in &mut weights {
            for v in row.iter_mut() {
                *v = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
                off += 4;
                if !v.is_finite() {
                    return Err(CalibError::BadFormat("non-finite weight"));
                }
            }
        }
        if n_features == 5 {
            weights[5] = [0.0, 0.0];
            weights[6] = [0.0, 0.0];
        }
        let rms_residual = f32::from_le_bytes([bytes[64], bytes[65], bytes[66], bytes[67]]);
        if !rms_residual.is_finite() {
            return Err(CalibError::BadFormat("non-finite residual"));
        }
        Ok(Self {
            n_features,
            weights,
            rms_residual,
        })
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
        let lm = neutral_landmarks();
        let [yaw, pitch, roll] = head_euler_deg(&lm);
        assert!(yaw.abs() < 0.01, "yaw={yaw}");
        assert!(pitch.abs() < 10.0, "pitch={pitch}");
        assert!(roll.abs() < 0.01, "roll={roll}");

        let mut turned = lm;
        turned[LM_NOSE_TIP][0] = 120.0;
        assert!(head_euler_deg(&turned)[0] > 10.0);

        let mut tilted = lm;
        tilted[LM_LEFT_EYE_INNER][1] = 110.0;
        tilted[LM_LEFT_EYE_OUTER][1] = 110.0;
        assert!(head_euler_deg(&tilted)[2] > 1.0);
    }

    fn linear_ground_truth(gaze: [f32; 2], head: [f32; 3]) -> [f32; 2] {
        let w = [
            [0.5f32, 0.5],
            [1.2, 0.0],
            [0.0, 1.2],
            [0.15, 0.0],
            [0.0, 0.15],
        ];
        let f = feature_row(gaze, head, 5);
        let mut uv = [0.0f32; 2];
        for i in 0..5 {
            uv[0] += f[i] * w[i][0];
            uv[1] += f[i] * w[i][1];
        }
        uv
    }

    #[test]
    fn calibration_recovers_a_linear_map_from_nine_points() {
        let mut samples = Vec::new();
        for &gx in &[-0.25f32, 0.0, 0.25] {
            for &gy in &[-0.25f32, 0.0, 0.25] {
                let gaze = [gx, gy];
                let head = [(gx * 40.0), (gy * 40.0), 0.0];
                samples.push(CalibrationSample {
                    gaze_raw_rad: gaze,
                    head_euler_deg: head,
                    target_uv: linear_ground_truth(gaze, head),
                    confidence: 1.0,
                });
            }
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        assert_eq!(calib.n_features(), 7);
        assert!(calib.rms_residual() < 0.01, "rms={}", calib.rms_residual());

        let probe_gaze = [0.1, -0.12];
        let probe_head = [6.0, -5.0, 0.0];
        let got = calib.predict_unclamped(probe_gaze, probe_head);
        let want = linear_ground_truth(probe_gaze, probe_head);
        assert!((got[0] - want[0]).abs() < 0.02, "got={got:?} want={want:?}");
        assert!((got[1] - want[1]).abs() < 0.02, "got={got:?} want={want:?}");
    }

    #[test]
    fn calibration_feature_count_follows_sample_count() {
        let sample = |gx: f32, gy: f32| CalibrationSample {
            gaze_raw_rad: [gx, gy],
            head_euler_deg: [0.0, 0.0, 0.0],
            target_uv: linear_ground_truth([gx, gy], [0.0, 0.0, 0.0]),
            confidence: 1.0,
        };
        let five: Vec<_> = (0..5).map(|i| sample(i as f32 * 0.05 - 0.1, 0.05)).collect();
        assert_eq!(GazeCalibration::fit(&five).unwrap().n_features(), 5);

        let seven: Vec<_> = (0..7).map(|i| sample(i as f32 * 0.05 - 0.15, 0.05)).collect();
        assert_eq!(GazeCalibration::fit(&seven).unwrap().n_features(), 7);

        let four: Vec<_> = (0..4).map(|i| sample(i as f32 * 0.05, 0.0)).collect();
        assert!(matches!(
            GazeCalibration::fit(&four),
            Err(CalibError::TooFewSamples { got: 4, need: 5 })
        ));
    }

    #[test]
    fn low_confidence_samples_are_ignored() {
        let mut samples: Vec<_> = (0..5)
            .map(|i| CalibrationSample {
                gaze_raw_rad: [i as f32 * 0.05 - 0.1, 0.05],
                head_euler_deg: [0.0; 3],
                target_uv: linear_ground_truth([i as f32 * 0.05 - 0.1, 0.05], [0.0; 3]),
                confidence: 1.0,
            })
            .collect();
        for i in 0..5 {
            samples.push(CalibrationSample {
                gaze_raw_rad: [0.5, 0.5],
                head_euler_deg: [0.0; 3],
                target_uv: [0.0, 0.0],
                confidence: 0.1,
            });
            let _ = i;
        }
        let calib = GazeCalibration::fit(&samples).unwrap();
        assert_eq!(calib.n_features(), 5);
    }

    #[test]
    fn calibration_bytes_round_trip_and_detect_corruption() {
        let samples: Vec<_> = (0..7)
            .map(|i| {
                let gaze = [i as f32 * 0.05 - 0.15, 0.05];
                let head = [0.0, 0.0, 0.0];
                CalibrationSample {
                    gaze_raw_rad: gaze,
                    head_euler_deg: head,
                    target_uv: linear_ground_truth(gaze, head),
                    confidence: 1.0,
                }
            })
            .collect();
        let calib = GazeCalibration::fit(&samples).unwrap();
        let bytes = calib.to_bytes();
        assert_eq!(bytes.len(), CALIB_BYTES);
        let back = GazeCalibration::from_bytes(&bytes).unwrap();
        assert_eq!(back.n_features(), calib.n_features());
        assert_eq!(back.weights, calib.weights);
        assert_eq!(back.rms_residual, calib.rms_residual);

        let mut corrupt = bytes;
        corrupt[20] ^= 0xFF;
        assert!(GazeCalibration::from_bytes(&corrupt).is_err());
        assert!(GazeCalibration::from_bytes(&bytes[..10]).is_err());
    }
}
