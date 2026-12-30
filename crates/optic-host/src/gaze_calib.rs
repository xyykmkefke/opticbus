//! Gaze calibration session backing the pipe ops `StartGazeCalibration` ..
//! `ClearGazeCalibration`.
//!
//! Samples are paired with the telemetry frame the client was looking at (by timestamp, or the
//! newest frame when the client passes `0`), fitted with the ridge-regression model in
//! `optic_core::geometry`, and persisted through `CalibrationStore` under
//! `device_key(camera, edid_hash)`.

use crate::calibration_store::{device_key, CalibrationStore};
use optic_core::geometry::{CalibError, CalibrationSample, GazeCalibration};
use optic_core::vision::blendshape_calib_features;
use optic_protocol::VisionTelemetry;
use std::path::PathBuf;

/// Maximum number of sample slots in one session (`sample_index` is a `u8`, clamped to this).
pub const MAX_SAMPLES: usize = 64;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SubmitError {
    NotStarted,
    BadIndex(u8),
    InvalidFrame,
    InvalidTarget,
}

impl core::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            SubmitError::NotStarted => write!(f, "no calibration session is active"),
            SubmitError::BadIndex(i) => write!(f, "sample index {i} is out of range"),
            SubmitError::InvalidFrame => write!(f, "telemetry frame has no usable face/gaze data"),
            SubmitError::InvalidTarget => write!(f, "target_uv must be finite and inside [0, 1]"),
        }
    }
}

impl std::error::Error for SubmitError {}

pub struct GazeCalibrationSession {
    slots: Vec<Option<CalibrationSample>>,
    started: bool,
    active: Option<GazeCalibration>,
    key: u64,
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
            key: device_key("", 0),
            path: CalibrationStore::default_path(),
        }
    }

    /// Point the session at a store file and device key, reloading any saved calibration.
    pub fn configure(&mut self, path: Option<PathBuf>, key: u64) {
        self.path = path;
        self.key = key;
        self.active = self.load_saved();
    }

    /// Switch device key (e.g. after the camera is opened) and reload the saved calibration.
    pub fn set_key(&mut self, key: u64) {
        self.key = key;
        self.active = self.load_saved();
    }

    fn load_saved(&self) -> Option<GazeCalibration> {
        let path = self.path.as_ref()?;
        let store = CalibrationStore::load(path).ok()?;
        store.get(self.key).cloned()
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

    /// Begin a new session: drop collected samples, keep the active calibration.
    pub fn start(&mut self) {
        self.slots.clear();
        self.started = true;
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
        let confidence = if face.gaze_confidence > 0.0 {
            face.gaze_confidence
        } else {
            face.confidence
        };
        let sample = CalibrationSample {
            gaze_raw_rad: face.gaze_raw_rad,
            head_euler_deg: face.head_euler_deg,
            blend_gaze: blendshape_calib_features(&face.blendshapes),
            target_uv,
            confidence,
        };
        if self.slots.len() <= idx {
            self.slots.resize(idx + 1, None);
        }
        self.slots[idx] = Some(sample);
        Ok(())
    }

    /// Fit the collected samples, make the result active and persist it best-effort.
    pub fn commit(&mut self) -> Result<GazeCalibration, CalibError> {
        let samples: Vec<CalibrationSample> = self.slots.iter().flatten().copied().collect();
        let calib = GazeCalibration::fit(&samples)?;
        if let Some(path) = self.path.as_ref() {
            let mut store = CalibrationStore::load(path).unwrap_or_default();
            store.insert(self.key, calib.clone());
            let _ = store.save(path);
        }
        self.active = Some(calib.clone());
        Ok(calib)
    }

    /// Drop the session and the active calibration, and remove the persisted entry.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.started = false;
        self.active = None;
        if let Some(path) = self.path.as_ref() {
            if let Ok(mut store) = CalibrationStore::load(path) {
                if store.remove(self.key) {
                    let _ = store.save(path);
                }
            }
        }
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
        assert_eq!(calib.n_features(), 8);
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
}
