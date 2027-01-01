//! Gaze calibration session backing the pipe ops `StartGazeCalibration` ..
//! `ClearGazeCalibration`.
//!
//! Samples are paired with the telemetry frame the client was looking at (by timestamp, or the
//! newest frame when the client passes `0`), fitted with the ridge-regression model in
//! `optic_core::geometry`, and persisted through `CalibrationStore` under
//! `device_key(camera, edid_hash)`.

use crate::calibration_store::{crc32, device_key, CalibrationMeta, CalibrationStore};
use optic_core::geometry::{
    CalibError, CalibrationSample, DriftCorrection, DriftError, GazeCalibration, GazeMapping,
    CALIB_MIN_CONFIDENCE,
};
use optic_core::vision::blendshape_calib_features;
use optic_protocol::VisionTelemetry;
use std::fs;
use std::path::PathBuf;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

/// Head-pose deviation thresholds (degrees) between live telemetry and the calibrated reference
/// that raise `status_flags::GAZE_POSE_OFFSET`. Measured calibration-vs-verify drift was
/// yaw ~3.7 deg, pitch ~2.6 deg (a good same-posture verify stayed under 0.5 deg).
pub const POSE_OFFSET_YAW_DEG: f32 = 3.0;
pub const POSE_OFFSET_PITCH_DEG: f32 = 2.5;
pub const POSE_OFFSET_ROLL_DEG: f32 = 4.0;
/// Relative eye-distance change from the calibrated reference that raises the offset flag.
pub const POSE_OFFSET_DISTANCE_REL: f32 = 0.12;

/// Maximum number of sample slots in one session (`sample_index` is a `u8`, clamped to this).
/// 128 slots fit a dense 15-point calibration (15 x 6 = 90 samples).
pub const MAX_SAMPLES: usize = 128;

/// Session drift correction is persisted next to the calibration store so a host restart does
/// not lose a fresh correction, but only while it is young enough to describe the same sitting.
pub const ANCHOR_MIN_SAMPLES: usize = 8;
pub const ANCHOR_MAX_SAMPLES: usize = 64;
/// Refit every anchor once the minimum is reached, but persist `drift.bin` only at the minimum
/// and then every N new anchors (avoids a disk write on every click while keeping drift fresh).
pub const ANCHOR_SAVE_EVERY: usize = 4;
/// Reject anchors paired with a frame older than this relative to the newest published frame.
pub const ANCHOR_MAX_FRAME_AGE_US: u64 = 100_000;

pub const DRIFT_FILE_NAME: &str = "drift.bin";
pub const DRIFT_TTL_SECS: u64 = 1800;
const DRIFT_MAGIC: [u8; 4] = *b"OGDR";
const DRIFT_VERSION: u16 = 1;
const DRIFT_RECORD_LEN: usize = 4 + 2 + 8 + 4 + 16 + 8 + 4;

/// Unix time in seconds from the Windows system clock (keeps the host free of wall-clock
/// std APIs).
fn unix_now() -> u64 {
    let ft = unsafe { GetSystemTimeAsFileTime() };
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    ticks.saturating_sub(116_444_736_000_000_000) / 10_000_000
}

/// `OPTIC_DRIFT_PERSIST=0|off|false|disable` keeps the drift correction in memory only.
fn drift_persist_enabled() -> bool {
    match std::env::var("OPTIC_DRIFT_PERSIST") {
        Ok(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "disable" | "disabled"
        ),
        Err(_) => true,
    }
}

/// Fingerprint of a calibration record over its payload (excluding the trailing CRC32, whose
/// presence makes the CRC of the full record a constant).
fn calib_fingerprint(calib: &GazeCalibration) -> u32 {
    let bytes = calib.to_bytes();
    crc32(&bytes[..bytes.len() - 4])
}

fn encode_drift(key: u64, calib_hash: u32, drift: DriftCorrection, now: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(DRIFT_RECORD_LEN);
    out.extend_from_slice(&DRIFT_MAGIC);
    out.extend_from_slice(&DRIFT_VERSION.to_le_bytes());
    out.extend_from_slice(&key.to_le_bytes());
    out.extend_from_slice(&calib_hash.to_le_bytes());
    for v in drift.x.iter().chain(drift.y.iter()) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&now.to_le_bytes());
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

fn decode_drift(bytes: &[u8]) -> Option<(u64, u32, DriftCorrection, u64)> {
    if bytes.len() != DRIFT_RECORD_LEN || bytes[0..4] != DRIFT_MAGIC {
        return None;
    }
    let stored_crc = u32::from_le_bytes(bytes[DRIFT_RECORD_LEN - 4..].try_into().ok()?);
    if crc32(&bytes[..DRIFT_RECORD_LEN - 4]) != stored_crc {
        return None;
    }
    if u16::from_le_bytes([bytes[4], bytes[5]]) != DRIFT_VERSION {
        return None;
    }
    let key = u64::from_le_bytes(bytes[6..14].try_into().ok()?);
    let calib_hash = u32::from_le_bytes(bytes[14..18].try_into().ok()?);
    let mut vals = [0.0f32; 4];
    for (i, v) in vals.iter_mut().enumerate() {
        let off = 18 + i * 4;
        *v = f32::from_le_bytes(bytes[off..off + 4].try_into().ok()?);
        if !v.is_finite() {
            return None;
        }
    }
    let drift = DriftCorrection {
        x: [vals[0], vals[1]],
        y: [vals[2], vals[3]],
    };
    if drift.x[0] < 0.5 || drift.x[0] > 2.5 || drift.y[0] < 0.5 || drift.y[0] > 2.5 {
        return None;
    }
    let saved = u64::from_le_bytes(bytes[34..42].try_into().ok()?);
    Some((key, calib_hash, drift, saved))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SubmitError {
    NotStarted,
    BadIndex(u8),
    InvalidFrame,
    InvalidTarget,
    NoCalibration,
}

impl core::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            SubmitError::NotStarted => write!(f, "no calibration session is active"),
            SubmitError::BadIndex(i) => write!(f, "sample index {i} is out of range"),
            SubmitError::InvalidFrame => write!(f, "telemetry frame has no usable face/gaze data"),
            SubmitError::InvalidTarget => write!(f, "target_uv must be finite and inside [0, 1]"),
            SubmitError::NoCalibration => write!(f, "no active calibration for a gaze anchor"),
        }
    }
}

impl std::error::Error for SubmitError {}

pub struct GazeCalibrationSession {
    slots: Vec<Option<CalibrationSample>>,
    started: bool,
    active: Option<GazeCalibration>,
    drift: DriftCorrection,
    meta: Option<CalibrationMeta>,
    /// Per-slot reference posture `[yaw, pitch, roll, eye_distance_mm]` captured at submit time.
    refs: Vec<Option<[f32; 4]>>,
    anchors: Vec<([f32; 2], [f32; 2])>,
    anchors_since_save: usize,
    last_anchor_rms: Option<f32>,
    key: u64,
    /// Key used for new saves; `key` may temporarily be a legacy key when an older record loaded.
    preferred_key: u64,
    /// Optional legacy key (camera name only, monitor hash 0) tried when `key` has no record.
    fallback_key: Option<u64>,
    path: Option<PathBuf>,
}

impl Default for GazeCalibrationSession {
    fn default() -> Self {
        Self::new()
    }
}

impl GazeCalibrationSession {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            started: false,
            active: None,
            drift: DriftCorrection::identity(),
            meta: None,
            refs: Vec::new(),
            anchors: Vec::new(),
            anchors_since_save: 0,
            last_anchor_rms: None,
            key: device_key("", 0),
            preferred_key: device_key("", 0),
            fallback_key: None,
            path: CalibrationStore::default_path(),
        }
    }

    /// Point the session at a store file and device key, reloading any saved calibration.
    pub fn configure(&mut self, path: Option<PathBuf>, key: u64) {
        self.path = path;
        self.key = key;
        self.preferred_key = key;
        self.fallback_key = None;
        self.reload();
    }

    /// Switch device key (e.g. after the camera is opened) and reload the saved calibration.
    pub fn set_key(&mut self, key: u64) {
        self.key = key;
        self.preferred_key = key;
        self.fallback_key = None;
        self.reload();
    }

    /// Switch to the monitor-aware key but fall back to the legacy camera-name-only key when it
    /// has no record, so calibrations saved before the monitor path became available still load.
    pub fn set_key_with_fallback(&mut self, key: u64, legacy_key: u64) {
        self.key = key;
        self.preferred_key = key;
        self.fallback_key = Some(legacy_key);
        self.reload();
    }

    fn reload(&mut self) {
        let mut saved = self.load_saved();
        if saved.is_none() {
            if let Some(legacy) = self.fallback_key {
                if legacy != self.key {
                    if let Some(found) = self.load_saved_for(legacy) {
                        self.key = legacy;
                        saved = Some(found);
                    }
                }
            }
        }
        match saved {
            Some((calib, meta)) => {
                self.active = Some(calib);
                self.meta = meta;
            }
            None => {
                self.active = None;
                self.meta = None;
            }
        }
        self.drift = DriftCorrection::identity();
        self.reset_anchors();
        self.load_drift_at(unix_now());
    }

    fn drift_path(&self) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        Some(path.parent()?.join(DRIFT_FILE_NAME))
    }

    /// Persist the active drift for this calibration, stamped with `now` (unix seconds).
    fn save_drift_at(&self, now: u64) {
        if !drift_persist_enabled() {
            return;
        }
        let (Some(path), Some(calib)) = (self.drift_path(), self.active.as_ref()) else {
            return;
        };
        if self.drift.is_identity() {
            self.delete_drift_file();
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let bytes = encode_drift(self.key, calib_fingerprint(calib), self.drift, now);
        let _ = fs::write(&path, &bytes);
    }

    /// Load a fresh drift record that matches the active calibration and device key.
    fn load_drift_at(&mut self, now: u64) {
        if !drift_persist_enabled() {
            return;
        }
        let (Some(path), Some(calib)) = (self.drift_path(), self.active.as_ref()) else {
            return;
        };
        let Ok(bytes) = fs::read(&path) else {
            return;
        };
        let Some((key, calib_hash, drift, saved)) = decode_drift(&bytes) else {
            return;
        };
        if key != self.key || calib_hash != calib_fingerprint(calib) {
            return;
        }
        if now.saturating_sub(saved) > DRIFT_TTL_SECS {
            return;
        }
        self.drift = drift;
    }

    fn reset_anchors(&mut self) {
        self.anchors.clear();
        self.anchors_since_save = 0;
        self.last_anchor_rms = None;
    }

    fn delete_drift_file(&self) {
        if let Some(path) = self.drift_path() {
            let _ = fs::remove_file(path);
        }
    }

    fn load_saved(&self) -> Option<(GazeCalibration, Option<CalibrationMeta>)> {
        self.load_saved_for(self.key)
    }

    fn load_saved_for(&self, key: u64) -> Option<(GazeCalibration, Option<CalibrationMeta>)> {
        let path = self.path.as_ref()?;
        let store = CalibrationStore::load(path).ok()?;
        let calib = store.get(key).cloned()?;
        Some((calib, store.get_meta(key).copied()))
    }

    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn sample_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    pub fn active(&self) -> Option<&GazeCalibration> {
        self.active.as_ref()
    }

    pub fn active_drift(&self) -> DriftCorrection {
        self.drift
    }

    /// Number of online anchors currently accumulated and the RMS residual (UV units) of the
    /// last robust drift fit, if any.
    pub fn anchor_stats(&self) -> (usize, Option<f32>) {
        (self.anchors.len(), self.last_anchor_rms)
    }

    pub fn active_meta(&self) -> Option<CalibrationMeta> {
        self.meta
    }

    /// Base calibration plus the active drift correction, when a calibration is loaded.
    pub fn mapping(&self) -> Option<GazeMapping> {
        self.active
            .as_ref()
            .map(|calib| GazeMapping::with_drift(calib.clone(), self.drift))
    }

    /// Begin a new session: drop collected samples, keep the active calibration.
    pub fn start(&mut self) {
        self.slots.clear();
        self.refs.clear();
        self.reset_anchors();
        self.key = self.preferred_key;
        self.started = true;
    }

    /// Online click/dwell anchor: pair `target_uv` with a confident telemetry frame and
    /// robustly refresh the session drift once enough anchors have accumulated. Returns the new
    /// drift when it changed; `Ok(None)` while fewer than `ANCHOR_MIN_SAMPLES` anchors exist or
    /// the robust fit cannot be trusted yet (the previous drift stays active).
    pub fn submit_anchor(
        &mut self,
        frame: &VisionTelemetry,
        target_uv: [f32; 2],
    ) -> Result<Option<DriftCorrection>, SubmitError> {
        let Some(calib) = self.active.as_ref() else {
            return Err(SubmitError::NoCalibration);
        };
        let face = &frame.faces[0];
        if face.valid != 1
            || face.gaze_confidence < CALIB_MIN_CONFIDENCE
            || !face.gaze_raw_rad.iter().all(|v| v.is_finite())
            || !face.head_euler_deg.iter().all(|v| v.is_finite())
        {
            return Err(SubmitError::InvalidFrame);
        }
        if !target_uv
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err(SubmitError::InvalidTarget);
        }
        let predicted = calib.predict_unclamped(
            face.gaze_raw_rad,
            face.head_euler_deg,
            blendshape_calib_features(&face.blendshapes),
        );
        if self.anchors.len() >= ANCHOR_MAX_SAMPLES {
            self.anchors.remove(0);
        }
        self.anchors.push((predicted, target_uv));
        if self.anchors.len() < ANCHOR_MIN_SAMPLES {
            return Ok(None);
        }
        let predicted: Vec<[f32; 2]> = self.anchors.iter().map(|(p, _)| *p).collect();
        let targets: Vec<[f32; 2]> = self.anchors.iter().map(|(_, t)| *t).collect();
        let Ok(drift) = DriftCorrection::fit_robust(&predicted, &targets) else {
            return Ok(None);
        };
        let mut sq = 0.0f32;
        for (p, t) in predicted.iter().zip(targets.iter()) {
            let mapped = drift.apply(*p);
            let dx = mapped[0] - t[0];
            let dy = mapped[1] - t[1];
            sq += dx * dx + dy * dy;
        }
        self.last_anchor_rms = Some((sq / predicted.len() as f32).sqrt());
        self.drift = drift;
        self.anchors_since_save += 1;
        if self.anchors.len() == ANCHOR_MIN_SAMPLES || self.anchors_since_save >= ANCHOR_SAVE_EVERY {
            self.save_drift_at(unix_now());
            self.anchors_since_save = 0;
        }
        Ok(Some(drift))
    }

    /// Record the sample for `sample_index`, overwriting any previous value at that index.
    pub fn submit(
        &mut self,
        index: u8,
        frame: &VisionTelemetry,
        target_uv: [f32; 2],
    ) -> Result<(), SubmitError> {
        if !self.started {
            return Err(SubmitError::NotStarted);
        }
        let idx = index as usize;
        if idx >= MAX_SAMPLES {
            return Err(SubmitError::BadIndex(index));
        }
        let face = &frame.faces[0];
        if face.valid != 1
            || face.gaze_confidence < CALIB_MIN_CONFIDENCE
            || !face.gaze_raw_rad.iter().all(|v| v.is_finite())
            || !face.head_euler_deg.iter().all(|v| v.is_finite())
        {
            return Err(SubmitError::InvalidFrame);
        }
        if !target_uv
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err(SubmitError::InvalidTarget);
        }
        let confidence = face.gaze_confidence;
        let sample = CalibrationSample {
            gaze_raw_rad: face.gaze_raw_rad,
            head_euler_deg: face.head_euler_deg,
            blend_gaze: blendshape_calib_features(&face.blendshapes),
            target_uv,
            confidence,
        };
        if self.slots.len() <= idx {
            self.slots.resize(idx + 1, None);
            self.refs.resize(idx + 1, None);
        }
        self.slots[idx] = Some(sample);
        let z = face.eye_center_raw_mm[2];
        let z = if z.is_finite() && z > 0.0 && z < 5000.0 {
            z
        } else {
            0.0
        };
        self.refs[idx] = Some([
            face.head_euler_deg[0],
            face.head_euler_deg[1],
            face.head_euler_deg[2],
            z,
        ]);
        Ok(())
    }

    /// Fit the collected samples, make the result active and persist it best-effort.
    pub fn commit(&mut self) -> Result<GazeCalibration, CalibError> {
        let samples: Vec<CalibrationSample> = self.slots.iter().flatten().copied().collect();
        let calib = GazeCalibration::fit(&samples)?;
        let mut head_sum = [0.0f64; 3];
        let mut head_n = 0u32;
        let mut dist_sum = 0.0f64;
        let mut dist_n = 0u32;
        for (slot, reference) in self.slots.iter().zip(self.refs.iter()) {
            let (Some(s), Some(r)) = (slot, reference) else {
                continue;
            };
            if s.confidence < CALIB_MIN_CONFIDENCE {
                continue;
            }
            for k in 0..3 {
                head_sum[k] += r[k] as f64;
            }
            head_n += 1;
            if r[3] > 0.0 {
                dist_sum += r[3] as f64;
                dist_n += 1;
            }
        }
        let meta = if head_n > 0 {
            let n = head_n as f64;
            Some(CalibrationMeta {
                head_euler_deg: [
                    (head_sum[0] / n) as f32,
                    (head_sum[1] / n) as f32,
                    (head_sum[2] / n) as f32,
                ],
                eye_distance_mm: if dist_n > 0 {
                    (dist_sum / dist_n as f64) as f32
                } else {
                    0.0
                },
            })
        } else {
            None
        };
        if let Some(path) = self.path.as_ref() {
            let mut store = CalibrationStore::load(path).unwrap_or_default();
            store.insert(self.key, calib.clone());
            if let Some(m) = meta {
                store.set_meta(self.key, m);
            }
            let _ = store.save(path);
        }
        self.active = Some(calib.clone());
        self.meta = meta;
        self.drift = DriftCorrection::identity();
        self.reset_anchors();
        self.delete_drift_file();
        Ok(calib)
    }

    /// Fit a session drift correction (stretch + translate) from the collected samples against
    /// the active calibration. The base calibration and the stored file are left untouched.
    pub fn commit_drift(&mut self) -> Result<DriftCorrection, DriftError> {
        let Some(calib) = self.active.as_ref() else {
            return Err(DriftError::NoCalibration);
        };
        let good: Vec<&CalibrationSample> = self
            .slots
            .iter()
            .flatten()
            .filter(|s| {
                s.confidence >= CALIB_MIN_CONFIDENCE
                    && s.gaze_raw_rad.iter().all(|v| v.is_finite())
                    && s.head_euler_deg.iter().all(|v| v.is_finite())
                    && s.blend_gaze.iter().all(|v| v.is_finite())
                    && s.target_uv.iter().all(|v| v.is_finite())
            })
            .collect();
        let predicted: Vec<[f32; 2]> = good
            .iter()
            .map(|s| {
                calib.predict_unclamped(s.gaze_raw_rad, s.head_euler_deg, s.blend_gaze)
            })
            .collect();
        let targets: Vec<[f32; 2]> = good.iter().map(|s| s.target_uv).collect();
        let drift = DriftCorrection::fit(&predicted, &targets)?;
        self.drift = drift;
        self.save_drift_at(unix_now());
        Ok(drift)
    }

    /// Drop the session drift correction (the base calibration stays active).
    pub fn clear_drift(&mut self) {
        self.drift = DriftCorrection::identity();
        self.reset_anchors();
        self.delete_drift_file();
    }

    /// Drop the session and the active calibration, and remove the persisted entry.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.refs.clear();
        self.started = false;
        self.active = None;
        self.meta = None;
        self.drift = DriftCorrection::identity();
        self.reset_anchors();
        self.delete_drift_file();
        if let Some(path) = self.path.as_ref() {
            if let Ok(mut store) = CalibrationStore::load(path) {
                let mut changed = store.remove(self.key);
                if self.preferred_key != self.key {
                    changed |= store.remove(self.preferred_key);
                }
                if changed {
                    let _ = store.save(path);
                }
            }
        }
        self.key = self.preferred_key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use optic_protocol::{FaceTelemetry, HandTelemetry, VisionTelemetry};

    fn frame(ts: u64, gaze: [f32; 2], head: [f32; 3], conf: f32, valid: u8) -> VisionTelemetry {
        let mut f = VisionTelemetry {
            timestamp_us: ts,
            e2e_latency_us: 0,
            face_count: 1,
            hand_count: 0,
            intruder_alert: 0,
            _pad0: 0,
            faces: [FaceTelemetry {
                valid: 0,
                confidence: 0.0,
                eye_center_raw_mm: [0.0; 3],
                eye_center_filtered_mm: [0.0; 3],
                head_euler_deg: [0.0; 3],
                gaze_raw_rad: [0.0; 2],
                gaze_screen_uv: [0.0; 2],
                gaze_confidence: 0.0,
                blendshapes: [0.0; 52],
            }; 4],
            hands: [HandTelemetry {
                valid: 0,
                is_right_hand: 0,
                confidence: 0.0,
                joints_3d: [[0.0; 3]; 21],
            }; 2],
            raw_face_landmarks: [[0.0; 3]; 478],
        };
        f.faces[0].valid = valid;
        f.faces[0].confidence = conf;
        f.faces[0].gaze_confidence = conf;
        f.faces[0].gaze_raw_rad = gaze;
        f.faces[0].head_euler_deg = head;
        f
    }

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("opticbus_gaze_{}_{}", std::process::id(), tag))
            .join("calibration.bin")
    }

    #[test]
    fn submit_requires_session_and_valid_inputs() {
        let mut s = GazeCalibrationSession::new();
        let f = frame(10, [0.1, 0.0], [0.0; 3], 1.0, 1);
        assert_eq!(s.submit(0, &f, [0.5, 0.5]), Err(SubmitError::NotStarted));
        s.start();
        assert_eq!(s.submit(0, &f, [0.5, 0.5]), Ok(()));
        assert_eq!(s.submit(1, &frame(11, [0.1, 0.0], [0.0; 3], 1.0, 0), [0.5, 0.5]), Err(SubmitError::InvalidFrame));
        let mut gated = frame(12, [0.1, 0.0], [0.0; 3], 1.0, 1);
        gated.faces[0].gaze_confidence = 0.0;
        assert_eq!(s.submit(1, &gated, [0.5, 0.5]), Err(SubmitError::InvalidFrame));
        assert_eq!(s.submit(1, &f, [1.5, 0.5]), Err(SubmitError::InvalidTarget));
        assert_eq!(s.submit(200, &f, [0.5, 0.5]), Err(SubmitError::BadIndex(200)));
        // Overwriting an index replaces the sample instead of appending.
        s.submit(0, &f, [0.5, 0.5]).unwrap();
        s.submit(0, &f, [0.6, 0.4]).unwrap();
        assert_eq!(s.sample_count(), 1);
    }

    #[test]
    fn commit_fits_and_persists_then_clear_removes() {
        let path = temp_path("commit");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-test", 7);
        let mut s = GazeCalibrationSession::new();
        s.configure(Some(path.clone()), key);
        s.start();
        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let f = frame(100 + i as u64, [gx, 0.02], [0.0, 0.0, 0.0], 1.0, 1);
            s.submit(i, &f, [0.5 + gx, 0.52]).unwrap();
        }
        let calib = s.commit().expect("fit");
        assert_eq!(calib.format_version(), 8);
        assert_eq!(calib.n_features(), 14);
        assert!(s.active().is_some());
        let loaded = CalibrationStore::load(&path).unwrap();
        assert!(loaded.get(key).is_some());

        // A fresh session pointed at the same store reloads the active calibration.
        let mut s2 = GazeCalibrationSession::new();
        s2.configure(Some(path.clone()), key);
        assert!(s2.active().is_some());

        s2.clear();
        assert!(s2.active().is_none());
        assert!(!s2.is_started());
        let loaded = CalibrationStore::load(&path).unwrap();
        assert!(loaded.get(key).is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn start_drops_samples_but_keeps_the_active_calibration() {
        let path = temp_path("restart");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-restart", 1);
        let mut s = GazeCalibrationSession::new();
        s.configure(Some(path.clone()), key);
        s.start();
        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let f = frame(100 + i as u64, [gx, 0.02], [0.0, 0.0, 0.0], 1.0, 1);
            s.submit(i, &f, [0.5 + gx, 0.52]).unwrap();
        }
        assert_eq!(s.sample_count(), 7);
        s.commit().expect("fit");
        assert!(s.active().is_some());

        s.start();
        assert_eq!(s.sample_count(), 0, "a new session starts without samples");
        assert!(s.is_started());
        assert!(s.active().is_some(), "the committed calibration stays active");
        s.submit(0, &frame(1, [0.0, 0.0], [0.0; 3], 1.0, 1), [0.5, 0.5]).unwrap();
        assert_eq!(s.sample_count(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn submit_rejects_non_finite_gaze_and_out_of_range_targets() {
        let mut s = GazeCalibrationSession::new();
        s.start();
        let good = frame(1, [0.1, 0.0], [0.0; 3], 1.0, 1);
        assert_eq!(s.submit(0, &good, [0.5, 0.5]), Ok(()));
        let bad_gaze = frame(2, [f32::NAN, 0.0], [0.0; 3], 1.0, 1);
        assert_eq!(s.submit(1, &bad_gaze, [0.5, 0.5]), Err(SubmitError::InvalidFrame));
        let bad_head = frame(3, [0.0, 0.0], [0.0, f32::INFINITY, 0.0], 1.0, 1);
        assert_eq!(s.submit(1, &bad_head, [0.5, 0.5]), Err(SubmitError::InvalidFrame));
        assert_eq!(s.submit(1, &good, [f32::NAN, 0.5]), Err(SubmitError::InvalidTarget));
        assert_eq!(s.submit(1, &good, [-0.01, 0.5]), Err(SubmitError::InvalidTarget));
        assert_eq!(s.submit(1, &good, [0.5, 1.01]), Err(SubmitError::InvalidTarget));
        assert_eq!(s.submit(1, &good, [0.0, 1.0]), Ok(()), "target edges are valid");
        assert_eq!(s.sample_count(), 2);
    }

    #[test]
    fn set_key_switches_the_active_calibration_and_commit_without_path_stays_in_memory() {
        // No store file: commit keeps the calibration active in memory only.
        let mut mem = GazeCalibrationSession::new();
        mem.configure(None, 42);
        mem.start();
        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let f = frame(100 + i as u64, [gx, 0.02], [0.0, 0.0, 0.0], 1.0, 1);
            mem.submit(i, &f, [0.5 + gx, 0.52]).unwrap();
        }
        mem.commit().expect("fit");
        assert!(mem.active().is_some());
        assert_eq!(mem.key(), 42);

        // Store path: the calibration is keyed; another key hides it, switching back reloads it.
        let path = temp_path("keys");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key_a = device_key("cam-a", 1);
        let key_b = device_key("cam-b", 2);
        assert_ne!(key_a, key_b);
        let mut s = GazeCalibrationSession::new();
        s.configure(Some(path.clone()), key_a);
        s.start();
        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let f = frame(100 + i as u64, [gx, 0.02], [0.0, 0.0, 0.0], 1.0, 1);
            s.submit(i, &f, [0.5 + gx, 0.52]).unwrap();
        }
        s.commit().expect("fit");
        assert!(s.active().is_some());
        s.set_key(key_b);
        assert_eq!(s.key(), key_b);
        assert!(s.active().is_none(), "key B has no saved calibration");
        s.set_key(key_a);
        assert!(s.active().is_some(), "key A reloads its calibration");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn commit_rejects_too_few_samples() {
        let path = temp_path("few");
        let mut s = GazeCalibrationSession::new();
        s.configure(Some(path.clone()), 1);
        s.start();
        let f = frame(1, [0.0, 0.0], [0.0; 3], 1.0, 1);
        s.submit(0, &f, [0.5, 0.5]).unwrap();
        assert!(matches!(s.commit(), Err(CalibError::TooFewSamples { .. })));
        assert!(s.active().is_none());
    }

    fn fit_linear_calib(s: &mut GazeCalibrationSession, path: &std::path::Path, key: u64) {
        s.configure(Some(path.to_path_buf()), key);
        s.start();
        let grid = [
            (-0.3f32, -0.3f32),
            (0.0, -0.3),
            (0.3, -0.3),
            (-0.3, 0.0),
            (0.0, 0.0),
            (0.3, 0.0),
            (-0.3, 0.3),
            (0.0, 0.3),
            (0.3, 0.3),
        ];
        for (i, (gx, gy)) in grid.iter().enumerate() {
            let f = frame(100 + i as u64, [*gx, *gy], [0.0; 3], 1.0, 1);
            s.submit(i as u8, &f, [0.5 + gx, 0.5 - gy]).unwrap();
        }
        s.commit().expect("fit");
    }

    #[test]
    fn commit_records_reference_posture_and_reloads_it() {
        let path = temp_path("meta");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-meta", 3);
        let mut s = GazeCalibrationSession::new();
        s.configure(Some(path.clone()), key);
        s.start();
        let grid = [-0.3f32, -0.15, 0.0, 0.15, 0.3];
        for (i, gx) in grid.iter().enumerate() {
            let mut f = frame(100 + i as u64, [*gx, 0.02], [1.0, 2.0, -3.0], 1.0, 1);
            f.faces[0].eye_center_raw_mm = [10.0, 5.0, 500.0];
            s.submit(i as u8, &f, [0.5 + gx, 0.52]).unwrap();
        }
        s.commit().expect("fit");
        let meta = s.active_meta().expect("meta");
        assert!((meta.head_euler_deg[0] - 1.0).abs() < 1e-4);
        assert!((meta.head_euler_deg[1] - 2.0).abs() < 1e-4);
        assert!((meta.head_euler_deg[2] + 3.0).abs() < 1e-4);
        assert!((meta.eye_distance_mm - 500.0).abs() < 1e-3);

        let mut s2 = GazeCalibrationSession::new();
        s2.configure(Some(path.clone()), key);
        assert_eq!(s2.active_meta(), Some(meta));
        assert!(s2.active_drift().is_identity());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn drift_commit_fits_stretch_translate_and_resets_on_calibration_or_clear() {
        let path = temp_path("drift");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-drift", 4);
        let mut s = GazeCalibrationSession::new();
        fit_linear_calib(&mut s, &path, key);
        assert!(matches!(
            {
                let mut fresh = GazeCalibrationSession::new();
                fresh.configure(None, 1);
                fresh.start();
                fresh.submit(0, &frame(1, [0.1, 0.0], [0.0; 3], 1.0, 1), [0.5, 0.5]).unwrap();
                fresh.commit_drift()
            },
            Err(DriftError::NoCalibration)
        ));

        // Five corner + centre samples: the base calibration predicts p, the user's current
        // posture lands at target = [0.9*p.x + 0.05, 1.3*p.y - 0.15].
        let calib = s.active().unwrap().clone();
        s.start();
        let pts = [(-0.3f32, -0.3f32), (0.3, -0.3), (0.0, 0.0), (-0.3, 0.3), (0.3, 0.3)];
        let mut targets = Vec::new();
        for (i, (gx, gy)) in pts.iter().enumerate() {
            let p = calib.predict_unclamped([*gx, *gy], [0.0; 3], [0.0; 5]);
            let target = [0.9 * p[0] + 0.05, 1.3 * p[1] - 0.15];
            let f = frame(200 + i as u64, [*gx, *gy], [0.0; 3], 1.0, 1);
            s.submit(i as u8, &f, target).unwrap();
            targets.push((f, target));
        }
        let drift = s.commit_drift().expect("drift fit");
        assert!((drift.x[0] - 0.9).abs() < 0.02, "{drift:?}");
        assert!((drift.x[1] - 0.05).abs() < 0.02, "{drift:?}");
        assert!((drift.y[0] - 1.3).abs() < 0.02, "{drift:?}");
        assert!((drift.y[1] + 0.15).abs() < 0.02, "{drift:?}");
        let mapping = s.mapping().expect("mapping");
        for (f, target) in &targets {
            let uv = mapping.predict(f.faces[0].gaze_raw_rad, f.faces[0].head_euler_deg, [0.0; 5]);
            assert!((uv[0] - target[0]).abs() < 0.02 && (uv[1] - target[1]).abs() < 0.02, "{uv:?} vs {target:?}");
        }
        // The stored calibration itself is untouched by a drift commit; the fresh drift is
        // persisted next to it and restored while it is within the TTL.
        let mut reload = GazeCalibrationSession::new();
        reload.configure(Some(path.clone()), key);
        assert_eq!(reload.active().unwrap().weights(), calib.weights());
        assert_eq!(reload.active_drift(), drift);

        s.clear_drift();
        assert!(s.active_drift().is_identity());
        assert!(s.mapping().unwrap().drift.is_identity());

        // A new calibration commit also drops any active drift.
        s.commit_drift().expect("refit from same samples");
        assert!(!s.active_drift().is_identity());
        s.commit().expect("recommit calibration");
        assert!(s.active_drift().is_identity());

        // Too few drift samples is rejected.
        s.start();
        s.submit(0, &frame(1, [0.1, 0.0], [0.0; 3], 1.0, 1), [0.5, 0.5]).unwrap();
        assert!(matches!(
            s.commit_drift(),
            Err(DriftError::TooFewSamples { got: 1, need: 5 })
        ));

        s.commit_drift().ok();
        s.clear();
        assert!(s.active_drift().is_identity());
        assert!(s.active_meta().is_none());
        assert!(!path.parent().unwrap().join(DRIFT_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }


    #[test]
    fn online_anchor_updates_drift_robustly_and_persists() {
        let path = temp_path("anchor");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-anchor", 6);
        let mut s = GazeCalibrationSession::new();
        fit_linear_calib(&mut s, &path, key);
        let calib = s.active().unwrap().clone();
        let pts = [
            (-0.3f32, -0.3f32),
            (0.0, -0.3),
            (0.3, -0.3),
            (-0.3, 0.0),
            (0.0, 0.0),
            (0.3, 0.0),
            (-0.3, 0.3),
            (0.0, 0.3),
            (0.3, 0.3),
        ];
        let mut updated = None;
        for (i, (gx, gy)) in pts.iter().enumerate() {
            let f = frame(300 + i as u64, [*gx, *gy], [0.0; 3], 1.0, 1);
            let p = calib.predict_unclamped([*gx, *gy], [0.0; 3], [0.0; 5]);
            let target = [0.9 * p[0] + 0.05, 1.3 * p[1] - 0.15];
            let got = s.submit_anchor(&f, target).expect("anchor");
            if i + 1 < ANCHOR_MIN_SAMPLES {
                assert!(got.is_none(), "anchor {i} should only accumulate");
            } else {
                updated = got;
            }
        }
        let drift = updated.expect("drift after min anchors");
        assert!((drift.x[0] - 0.9).abs() < 0.05, "{drift:?}");
        assert!((drift.y[0] - 1.3).abs() < 0.05, "{drift:?}");
        assert!(path.parent().unwrap().join(DRIFT_FILE_NAME).exists());
        // A gross misclick must not pull the robust fit out of range.
        let bad = frame(400, [0.3, 0.3], [0.0; 3], 1.0, 1);
        let after = s.submit_anchor(&bad, [0.95, 0.05]).expect("outlier anchor");
        if let Some(d) = after {
            assert!((d.x[0] - 0.9).abs() < 0.08 && (d.y[0] - 1.3).abs() < 0.08, "{d:?}");
        }
        assert_eq!(
            s.submit_anchor(&frame(401, [0.1, 0.0], [0.0; 3], 0.0, 1), [0.5, 0.5]),
            Err(SubmitError::InvalidFrame)
        );
        assert_eq!(
            s.submit_anchor(&frame(402, [0.1, 0.0], [0.0; 3], 1.0, 1), [1.5, 0.5]),
            Err(SubmitError::InvalidTarget)
        );
        let mut no_calib = GazeCalibrationSession::new();
        assert_eq!(
            no_calib.submit_anchor(&frame(403, [0.1, 0.0], [0.0; 3], 1.0, 1), [0.5, 0.5]),
            Err(SubmitError::NoCalibration)
        );
        let (anchors, rms) = s.anchor_stats();
        assert!(anchors >= ANCHOR_MIN_SAMPLES, "anchors {anchors}");
        assert!(rms.is_some_and(|r| r.is_finite() && r >= 0.0), "rms {rms:?}");
        s.clear_drift();
        assert_eq!(s.anchor_stats(), (0, None));
        assert!(s.active_drift().is_identity());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn online_anchor_persistence_e2e_write_cadence_restart_ttl_mismatch_and_clear() {
        let path = temp_path("anchor_persist_e2e");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-ap", 11);
        let mut s = GazeCalibrationSession::new();
        fit_linear_calib(&mut s, &path, key);
        let calib = s.active().unwrap().clone();
        let drift_file = path.parent().unwrap().join(DRIFT_FILE_NAME);
        assert!(!drift_file.exists());

        let pts = [
            (-0.3f32, -0.3f32),
            (0.0, -0.3),
            (0.3, -0.3),
            (-0.3, 0.0),
            (0.0, 0.0),
            (0.3, 0.0),
            (-0.3, 0.3),
            (0.0, 0.3),
            (0.3, 0.3),
        ];
        let anchor = |i: usize| {
            let (gx, gy) = pts[i % pts.len()];
            let f = frame(1000 + i as u64, [gx, gy], [0.0; 3], 1.0, 1);
            let p = calib.predict_unclamped([gx, gy], [0.0; 3], [0.0; 5]);
            let target = [
                (0.9 * p[0] + 0.05).clamp(0.0, 1.0),
                (1.3 * p[1] - 0.15).clamp(0.0, 1.0),
            ];
            (f, target)
        };

        // 8 anchors: the minimum writes drift.bin once; earlier anchors stay in memory only.
        for i in 0..ANCHOR_MIN_SAMPLES {
            let (f, target) = anchor(i);
            let got = s.submit_anchor(&f, target).expect("anchor");
            if i + 1 < ANCHOR_MIN_SAMPLES {
                assert!(got.is_none());
                assert!(!drift_file.exists(), "drift.bin written too early at anchor {i}");
            } else {
                assert!(got.is_some());
                assert!(drift_file.is_file(), "drift.bin missing after {ANCHOR_MIN_SAMPLES} anchors");
            }
        }
        let first_drift = s.active_drift();
        assert!(!first_drift.is_identity());
        let first_bytes = fs::read(&drift_file).unwrap();

        // A fresh session (host restart) restores the drift from drift.bin.
        let mut restarted = GazeCalibrationSession::new();
        restarted.configure(Some(path.clone()), key);
        assert_eq!(restarted.active_drift(), first_drift);
        assert_eq!(restarted.anchor_stats(), (0, None));

        // Saving is throttled: anchors 9..11 update in memory but do not rewrite drift.bin.
        for i in ANCHOR_MIN_SAMPLES..ANCHOR_MIN_SAMPLES + ANCHOR_SAVE_EVERY - 1 {
            let (f, target) = anchor(i);
            assert!(s.submit_anchor(&f, target).expect("anchor").is_some());
            assert_eq!(
                fs::read(&drift_file).unwrap(),
                first_bytes,
                "anchor {i} rewrote drift.bin before the save cadence"
            );
        }
        // The 4th new anchor after the minimum rewrites the file with the refreshed drift.
        let (f, target) = anchor(ANCHOR_MIN_SAMPLES + ANCHOR_SAVE_EVERY - 1);
        assert!(s.submit_anchor(&f, target).expect("anchor").is_some());
        let second_drift = s.active_drift();
        let second_bytes = fs::read(&drift_file).unwrap();
        assert_ne!(second_bytes, first_bytes, "4th new anchor must refresh drift.bin");
        assert_eq!(decode_drift(&second_bytes).unwrap().2, second_drift);

        // TTL: a record stamped 1801 s ago is ignored; the exact boundary is still fresh.
        let stale = encode_drift(key, calib_fingerprint(&calib), second_drift, 1_000);
        fs::write(&drift_file, &stale).unwrap();
        let mut stale_session = GazeCalibrationSession::new();
        stale_session.configure(Some(path.clone()), key);
        assert!(stale_session.active_drift().is_identity());
        let mut boundary = GazeCalibrationSession::new();
        boundary.configure(Some(path.clone()), key);
        boundary.load_drift_at(1_000 + DRIFT_TTL_SECS);
        assert_eq!(boundary.active_drift(), second_drift);
        boundary.drift = DriftCorrection::identity();
        boundary.load_drift_at(1_000 + DRIFT_TTL_SECS + 1);
        assert!(boundary.active_drift().is_identity());

        // Calibration fingerprint mismatch: a fresh drift record for the old calibration is
        // ignored after a different calibration is committed under the same key.
        fs::write(
            &drift_file,
            encode_drift(key, calib_fingerprint(&calib), second_drift, unix_now()),
        )
        .unwrap();
        let mut re = GazeCalibrationSession::new();
        re.configure(Some(path.clone()), key);
        re.start();
        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let f = frame(2000 + i as u64, [gx, 0.02], [0.0; 3], 1.0, 1);
            re.submit(i, &f, [0.55 + gx, 0.55]).unwrap();
        }
        re.commit().expect("second calibration");
        assert_ne!(calib_fingerprint(re.active().unwrap()), calib_fingerprint(&calib));
        let mut mismatch = GazeCalibrationSession::new();
        mismatch.configure(Some(path.clone()), key);
        assert!(mismatch.active_drift().is_identity());

        // Clear removes both the in-memory drift and drift.bin.
        mismatch.drift = second_drift;
        mismatch.save_drift_at(unix_now());
        assert!(drift_file.is_file());
        let mut cleared = GazeCalibrationSession::new();
        cleared.configure(Some(path.clone()), key);
        assert_eq!(cleared.active_drift(), second_drift);
        cleared.clear_drift();
        assert!(cleared.active_drift().is_identity());
        assert!(!drift_file.exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn monitor_aware_key_falls_back_to_legacy_camera_key() {
        let path = temp_path("legacy_key");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let legacy = device_key("cam-legacy", 0);
        let mut old = GazeCalibrationSession::new();
        fit_linear_calib(&mut old, &path, legacy);
        assert!(old.active().is_some());
        let new_key = device_key("cam-legacy", 0x1234);
        let mut s = GazeCalibrationSession::new();
        s.configure(Some(path.clone()), new_key);
        assert!(s.active().is_none(), "new monitor key has no record yet");
        s.set_key_with_fallback(new_key, legacy);
        assert!(s.active().is_some(), "legacy camera-key record must still load");
        assert_eq!(s.key(), legacy);
        // Clearing resets to the monitor-aware preferred key for the next calibration.
        s.clear();
        assert!(s.active().is_none());
        assert_eq!(s.key(), new_key);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn drift_persists_across_reload_within_ttl_and_is_ignored_when_stale_or_mismatched() {
        let path = temp_path("drift_persist");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = device_key("cam-dp", 5);
        let mut s = GazeCalibrationSession::new();
        fit_linear_calib(&mut s, &path, key);
        let calib = s.active().unwrap().clone();
        let drift = DriftCorrection {
            x: [0.9, 0.05],
            y: [1.3, -0.15],
        };
        s.drift = drift;
        s.save_drift_at(unix_now());
        let drift_file = path.parent().unwrap().join(DRIFT_FILE_NAME);
        assert!(drift_file.is_file());

        // A fresh session within the TTL restores the drift.
        let mut a = GazeCalibrationSession::new();
        a.configure(Some(path.clone()), key);
        assert_eq!(a.active_drift(), drift);
        // Expired records are ignored; the TTL boundary itself is still fresh.
        let old = encode_drift(key, calib_fingerprint(&calib), drift, 1_000);
        fs::write(&drift_file, &old).unwrap();
        a.drift = DriftCorrection::identity();
        a.load_drift_at(1_000 + DRIFT_TTL_SECS + 1);
        assert!(a.active_drift().is_identity());
        a.load_drift_at(1_000 + DRIFT_TTL_SECS);
        assert_eq!(a.active_drift(), drift);
        // Restore a current record for the remaining checks.
        s.save_drift_at(unix_now());

        // A different device key ignores the record.
        let mut other_key = GazeCalibrationSession::new();
        other_key.configure(Some(path.clone()), key ^ 1);
        assert!(other_key.active_drift().is_identity());

        // A different calibration under the same key ignores a record fitted for the old one.
        let mut other_calib = GazeCalibrationSession::new();
        other_calib.configure(Some(path.clone()), key);
        other_calib.clear_drift();
        other_calib.start();
        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let f = frame(500 + i as u64, [gx, 0.02], [0.0; 3], 1.0, 1);
            other_calib.submit(i, &f, [0.5 + gx, 0.55]).unwrap();
        }
        other_calib.commit().expect("second calibration");
        let bytes = encode_drift(key, calib_fingerprint(&calib), drift, unix_now());
        fs::write(&drift_file, &bytes).unwrap();
        let mut c = GazeCalibrationSession::new();
        c.configure(Some(path.clone()), key);
        assert!(c.active_drift().is_identity());

        // Saving and clearing the drift of the current calibration adds and removes the file.
        c.drift = drift;
        c.save_drift_at(unix_now());
        assert!(drift_file.is_file());
        let mut d = GazeCalibrationSession::new();
        d.configure(Some(path.clone()), key);
        assert_eq!(d.active_drift(), drift);
        d.clear_drift();
        assert!(!drift_file.exists());

        // Corrupted or truncated records are ignored.
        for bad in [vec![0u8; DRIFT_RECORD_LEN], b"garbage".to_vec(), vec![0u8; DRIFT_RECORD_LEN - 1]] {
            fs::write(&drift_file, &bad).unwrap();
            let mut e = GazeCalibrationSession::new();
            e.configure(Some(path.clone()), key);
            assert!(e.active_drift().is_identity(), "corrupt drift record must be ignored");
        }
        // A record with out-of-range gains is ignored too.
        let bad_gain = encode_drift(
            key,
            calib_fingerprint(c.active().unwrap()),
            DriftCorrection {
                x: [9.0, 0.0],
                y: [1.0, 0.0],
            },
            unix_now(),
        );
        fs::write(&drift_file, &bad_gain).unwrap();
        let mut f = GazeCalibrationSession::new();
        f.configure(Some(path.clone()), key);
        assert!(f.active_drift().is_identity());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
