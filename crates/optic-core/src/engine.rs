//! Mutual-exclusion modality sessions and the 30-frame ROI tracking relay.

use crate::pixel::Affine2x3;
use optic_protocol::Modality;

pub const CYCLE_FRAMES: u32 = 30;
pub const GUARD_STRIDE_FRAMES: u32 = 20; // 60 fps / 20 = 3 Hz (333 ms)
pub const FACE_REDETECT_CONFIDENCE: f32 = 0.65;
pub const HAND_LOST_CONFIDENCE: f32 = 0.5;
pub const FACE_ROI_EXPAND: f32 = 1.15;
pub const HAND_ROI_EXPAND: f32 = 1.3;
/// After this many consecutive failed detections, idle HeadEye/Hand frames skip two of every
/// three full-frame detections (10 Hz instead of 30 Hz) to save CPU until a face/hand returns.
pub const IDLE_BACKOFF_AFTER_MISSES: u32 = 10;
pub const IDLE_BACKOFF_STRIDE: u32 = 3;

/// Rotated ROI in source-image pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Roi {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub angle_rad: f32,
}

impl Roi {
    pub fn new(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self {
            cx,
            cy,
            w,
            h,
            angle_rad: 0.0,
        }
    }

    pub fn expand(&self, factor: f32) -> Self {
        Self {
            w: self.w * factor,
            h: self.h * factor,
            ..*self
        }
    }

    /// Inverse affine mapping destination tensor indices to source pixel indices.
    pub fn inverse_affine(&self, dst_w: usize, dst_h: usize) -> Affine2x3 {
        let (s, c) = self.angle_rad.sin_cos();
        let sx = self.w / dst_w.max(1) as f32;
        let sy = self.h / dst_h.max(1) as f32;
        let cx = (dst_w as f32 - 1.0) * 0.5;
        let cy = (dst_h as f32 - 1.0) * 0.5;
        Affine2x3 {
            m: [
                c * sx,
                -s * sy,
                self.cx - c * cx * sx + s * cy * sy,
                s * sx,
                c * sy,
                self.cy - s * cx * sx - c * cy * sy,
            ],
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum TrackAction {
    /// Run the detector on the full frame.
    Detect,
    /// Run the landmarker on the cropped ROI.
    Landmark { roi: Roi },
    /// Nothing to run this frame (idle or guard cadence gap).
    Skip,
}

#[derive(Clone, Debug)]
pub struct RoiTracker {
    modality: Modality,
    frame_index: u32,
    last_roi: Option<Roi>,
    last_confidence: f32,
    misses: u32,
}

impl RoiTracker {
    pub fn new(modality: Modality) -> Self {
        Self {
            modality,
            frame_index: 0,
            last_roi: None,
            last_confidence: 0.0,
            misses: 0,
        }
    }

    pub fn modality(&self) -> Modality {
        self.modality
    }

    pub fn reset(&mut self, modality: Modality) {
        self.modality = modality;
        self.frame_index = 0;
        self.last_roi = None;
        self.last_confidence = 0.0;
        self.misses = 0;
    }

    fn cycle_len(&self) -> u32 {
        match self.modality {
            Modality::Idle => 1,
            Modality::Guard => GUARD_STRIDE_FRAMES,
            Modality::HeadEye | Modality::Hand => CYCLE_FRAMES,
        }
    }

    fn redetect_threshold(&self) -> f32 {
        match self.modality {
            Modality::Hand => HAND_LOST_CONFIDENCE,
            _ => FACE_REDETECT_CONFIDENCE,
        }
    }

    fn roi_expand(&self) -> f32 {
        match self.modality {
            Modality::Hand => HAND_ROI_EXPAND,
            _ => FACE_ROI_EXPAND,
        }
    }

    /// Advance one captured frame and return what the pipeline should run.
    pub fn next_action(&mut self) -> TrackAction {
        let i = self.frame_index;
        self.frame_index = (self.frame_index + 1) % self.cycle_len();
        match self.modality {
            Modality::Idle => TrackAction::Skip,
            Modality::Guard => {
                if i == 0 {
                    TrackAction::Detect
                } else {
                    TrackAction::Skip
                }
            }
            Modality::HeadEye | Modality::Hand => {
                if self.last_roi.is_none()
                    && self.misses >= IDLE_BACKOFF_AFTER_MISSES
                    && !i.is_multiple_of(IDLE_BACKOFF_STRIDE)
                {
                    return TrackAction::Skip;
                }
                let need_detect = i == 0
                    || self.last_roi.is_none()
                    || self.last_confidence < self.redetect_threshold();
                match (need_detect, self.last_roi) {
                    (false, Some(roi)) => TrackAction::Landmark {
                        roi: roi.expand(self.roi_expand()),
                    },
                    _ => TrackAction::Detect,
                }
            }
        }
    }

    pub fn on_detect(&mut self, roi: Option<Roi>, confidence: f32) {
        self.last_roi = roi;
        self.last_confidence = confidence;
        if roi.is_some() {
            self.misses = 0;
        } else {
            self.misses = self.misses.saturating_add(1);
        }
    }

    pub fn on_landmark(&mut self, roi: Roi, confidence: f32) {
        self.last_roi = Some(roi);
        self.last_confidence = confidence;
        self.misses = 0;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    BackendUnavailable(Modality),
    /// The backend loaded but failed to build or run a session.
    BackendFailure(String),
}

impl core::fmt::Display for EngineError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            EngineError::BackendUnavailable(m) => write!(f, "backend unavailable for {m:?}"),
            EngineError::BackendFailure(why) => write!(f, "backend failure: {why}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// Backend that owns inference sessions. The engine guarantees `drop_session` for the old
/// modality runs before `create_session` for the new one, so two sessions never coexist.
pub trait InferenceBackend {
    type Session;

    fn create_session(&mut self, modality: Modality) -> Result<Self::Session, EngineError>;
    fn drop_session(&mut self, modality: Modality, session: Self::Session);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    SessionCreated(Modality),
    SessionDropped(Modality),
    ModalityChanged(Modality),
}

pub struct Engine<B: InferenceBackend> {
    backend: B,
    active: Modality,
    session: Option<(Modality, B::Session)>,
    tracker: RoiTracker,
    events: Vec<EngineEvent>,
}

impl<B: InferenceBackend> Engine<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            active: Modality::Idle,
            session: None,
            tracker: RoiTracker::new(Modality::Idle),
            events: Vec::new(),
        }
    }

    pub fn active_modality(&self) -> Modality {
        self.active
    }

    pub fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// The loaded session of the active modality, if any.
    pub fn session(&self) -> Option<&B::Session> {
        self.session.as_ref().map(|(_, s)| s)
    }

    pub fn session_mut(&mut self) -> Option<&mut B::Session> {
        self.session.as_mut().map(|(_, s)| s)
    }

    pub fn events(&self) -> &[EngineEvent] {
        &self.events
    }

    pub fn tracker_mut(&mut self) -> &mut RoiTracker {
        &mut self.tracker
    }

    pub fn frame_action(&mut self) -> TrackAction {
        self.tracker.next_action()
    }

    /// Switch the active modality: drop the old session first, then create the new one.
    pub fn set_modality(&mut self, target: Modality) -> Result<(), EngineError> {
        if target == self.active && (target == Modality::Idle || self.session.is_some()) {
            return Ok(());
        }

        if let Some((old, session)) = self.session.take() {
            self.backend.drop_session(old, session);
            self.events.push(EngineEvent::SessionDropped(old));
        }

        if target != Modality::Idle {
            match self.backend.create_session(target) {
                Ok(session) => {
                    self.session = Some((target, session));
                    self.events.push(EngineEvent::SessionCreated(target));
                }
                Err(err) => {
                    self.active = Modality::Idle;
                    self.tracker.reset(Modality::Idle);
                    self.events.push(EngineEvent::ModalityChanged(Modality::Idle));
                    return Err(err);
                }
            }
        }

        self.active = target;
        self.tracker.reset(target);
        self.events.push(EngineEvent::ModalityChanged(target));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct MockBackend {
        log: Rc<RefCell<Vec<String>>>,
        fail_on: Option<Modality>,
    }

    impl InferenceBackend for MockBackend {
        type Session = u32;

        fn create_session(&mut self, modality: Modality) -> Result<u32, EngineError> {
            if self.fail_on == Some(modality) {
                return Err(EngineError::BackendUnavailable(modality));
            }
            self.log.borrow_mut().push(format!("create:{modality:?}"));
            Ok(modality as u32)
        }

        fn drop_session(&mut self, modality: Modality, _session: u32) {
            self.log.borrow_mut().push(format!("drop:{modality:?}"));
        }
    }

    #[test]
    fn switching_modalities_drops_old_session_before_creating_new_one() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut engine = Engine::new(MockBackend {
            log: Rc::clone(&log),
            fail_on: None,
        });

        engine.set_modality(Modality::HeadEye).unwrap();
        assert!(engine.has_session());
        engine.set_modality(Modality::Hand).unwrap();
        engine.set_modality(Modality::HeadEye).unwrap();
        engine.set_modality(Modality::Idle).unwrap();
        assert!(!engine.has_session());

        assert_eq!(
            *log.borrow(),
            vec![
                "create:HeadEye",
                "drop:HeadEye",
                "create:Hand",
                "drop:Hand",
                "create:HeadEye",
                "drop:HeadEye",
            ]
        );
        assert_eq!(
            engine.events(),
            &[
                EngineEvent::SessionCreated(Modality::HeadEye),
                EngineEvent::ModalityChanged(Modality::HeadEye),
                EngineEvent::SessionDropped(Modality::HeadEye),
                EngineEvent::SessionCreated(Modality::Hand),
                EngineEvent::ModalityChanged(Modality::Hand),
                EngineEvent::SessionDropped(Modality::Hand),
                EngineEvent::SessionCreated(Modality::HeadEye),
                EngineEvent::ModalityChanged(Modality::HeadEye),
                EngineEvent::SessionDropped(Modality::HeadEye),
                EngineEvent::ModalityChanged(Modality::Idle),
            ]
        );
    }

    #[test]
    fn same_modality_is_a_no_op() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut engine = Engine::new(MockBackend {
            log: Rc::clone(&log),
            fail_on: None,
        });
        engine.set_modality(Modality::HeadEye).unwrap();
        let events_before = engine.events().len();
        engine.set_modality(Modality::HeadEye).unwrap();
        assert_eq!(engine.events().len(), events_before);
        assert_eq!(log.borrow().len(), 1);
    }

    #[test]
    fn failed_create_leaves_engine_idle_without_session() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut engine = Engine::new(MockBackend {
            log: Rc::clone(&log),
            fail_on: Some(Modality::Hand),
        });
        engine.set_modality(Modality::HeadEye).unwrap();
        assert_eq!(
            engine.set_modality(Modality::Hand),
            Err(EngineError::BackendUnavailable(Modality::Hand))
        );
        assert_eq!(engine.active_modality(), Modality::Idle);
        assert!(!engine.has_session());
        assert_eq!(
            *log.borrow(),
            vec!["create:HeadEye", "drop:HeadEye"]
        );
    }

    #[test]
    fn head_eye_detects_on_frame_zero_then_tracks_for_29_frames() {
        let mut tracker = RoiTracker::new(Modality::HeadEye);
        let roi = Roi::new(640.0, 360.0, 200.0, 200.0);

        assert_eq!(tracker.next_action(), TrackAction::Detect);
        tracker.on_detect(Some(roi), 0.9);

        for i in 1..CYCLE_FRAMES {
            match tracker.next_action() {
                TrackAction::Landmark { roi: got } => {
                    assert!((got.w - 200.0 * FACE_ROI_EXPAND).abs() < 1e-3, "frame {i}");
                }
                other => panic!("frame {i}: expected landmark, got {other:?}"),
            }
        }
        assert_eq!(tracker.next_action(), TrackAction::Detect);
    }

    #[test]
    fn low_confidence_forces_redetect() {
        let mut tracker = RoiTracker::new(Modality::HeadEye);
        let roi = Roi::new(640.0, 360.0, 200.0, 200.0);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
        tracker.on_detect(Some(roi), 0.9);
        assert!(matches!(tracker.next_action(), TrackAction::Landmark { .. }));
        tracker.on_landmark(roi, 0.5);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
    }

    #[test]
    fn hand_expands_roi_by_1_3_and_redetects_when_lost() {
        let mut tracker = RoiTracker::new(Modality::Hand);
        let roi = Roi::new(500.0, 400.0, 100.0, 80.0);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
        tracker.on_detect(Some(roi), 0.95);
        match tracker.next_action() {
            TrackAction::Landmark { roi: got } => {
                assert!((got.w - 130.0).abs() < 1e-3);
                assert!((got.h - 104.0).abs() < 1e-3);
            }
            other => panic!("expected landmark, got {other:?}"),
        }
        tracker.on_landmark(roi, 0.2);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
    }

    #[test]
    fn guard_runs_at_three_hertz_and_idle_skips() {
        let mut guard = RoiTracker::new(Modality::Guard);
        assert_eq!(guard.next_action(), TrackAction::Detect);
        for _ in 1..GUARD_STRIDE_FRAMES {
            assert_eq!(guard.next_action(), TrackAction::Skip);
        }
        assert_eq!(guard.next_action(), TrackAction::Detect);

        let mut idle = RoiTracker::new(Modality::Idle);
        for _ in 0..10 {
            assert_eq!(idle.next_action(), TrackAction::Skip);
        }
    }

    #[test]
    fn roi_inverse_affine_centres_and_scales() {
        let roi = Roi::new(640.0, 360.0, 200.0, 100.0);
        let inv = roi.inverse_affine(20, 10);
        let (u, v) = inv.map(9.5, 4.5);
        assert!((u - 640.0).abs() < 1e-3 && (v - 360.0).abs() < 1e-3, "({u},{v})");
        let (u0, v0) = inv.map(0.0, 0.0);
        assert!((u0 - 545.0).abs() < 1e-3, "u0={u0}");
        assert!((v0 - 315.0).abs() < 1e-3, "v0={v0}");
    }

    #[test]
    fn roi_rotation_maps_dst_axis_to_rotated_source_axis() {
        let roi = Roi {
            cx: 100.0,
            cy: 100.0,
            w: 40.0,
            h: 40.0,
            angle_rad: core::f32::consts::FRAC_PI_2,
        };
        let inv = roi.inverse_affine(5, 5);
        let (u, v) = inv.map(3.0, 2.0);
        assert!((u - 100.0).abs() < 1e-3, "u={u}");
        assert!((v - 108.0).abs() < 1e-3, "v={v}");
    }

    #[test]
    fn rapid_modality_switches_never_leave_two_sessions() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut engine = Engine::new(MockBackend {
            log: Rc::clone(&log),
            fail_on: None,
        });
        let sequence = [
            Modality::HeadEye,
            Modality::Hand,
            Modality::Guard,
            Modality::Idle,
            Modality::Hand,
            Modality::HeadEye,
            Modality::HeadEye,
            Modality::Idle,
            Modality::Idle,
        ];
        for m in sequence {
            engine.set_modality(m).expect("mock never fails");
            assert_eq!(engine.active_modality(), m);
            assert_eq!(engine.has_session(), m != Modality::Idle);
        }
        // Every create is matched by a drop, so no session leaks across switches.
        let log = log.borrow();
        let creates = log.iter().filter(|e| e.starts_with("create:")).count();
        let drops = log.iter().filter(|e| e.starts_with("drop:")).count();
        assert_eq!(creates, 5, "log: {log:?}");
        assert_eq!(drops, 5, "log: {log:?}");
        // No two consecutive creates without a drop in between.
        let mut open = 0i32;
        for e in log.iter() {
            if e.starts_with("create:") {
                open += 1;
                assert_eq!(open, 1, "two sessions alive at once: {log:?}");
            } else {
                open -= 1;
            }
        }
        assert_eq!(open, 0);
    }

    #[test]
    fn roi_relay_expires_after_thirty_frames_and_forces_redetect() {
        let mut tracker = RoiTracker::new(Modality::HeadEye);
        tracker.on_detect(Some(Roi::new(320.0, 180.0, 200.0, 200.0)), 0.9);
        assert_eq!(tracker.next_action(), TrackAction::Detect, "frame 0 detects");
        let mut landmarks = 0;
        for i in 1..30 {
            match tracker.next_action() {
                TrackAction::Landmark { .. } => landmarks += 1,
                other => panic!("frame {i}: expected Landmark, got {other:?}"),
            }
        }
        assert_eq!(landmarks, 29);
        assert_eq!(tracker.next_action(), TrackAction::Detect, "frame 30 re-detects");

        // A failed detection clears the relay: the next frame must detect again.
        tracker.on_detect(None, 0.0);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
    }

    #[test]
    fn idle_backoff_skips_most_detections_after_sustained_misses_and_recovers() {
        let mut tracker = RoiTracker::new(Modality::HeadEye);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
        for _ in 0..IDLE_BACKOFF_AFTER_MISSES - 1 {
            tracker.on_detect(None, 0.0);
            assert_eq!(tracker.next_action(), TrackAction::Detect);
        }
        tracker.on_detect(None, 0.0);
        // Backoff is now active: two of every three frames skip, one still detects.
        let mut detects = 0;
        let mut skips = 0;
        for _ in 0..9 {
            match tracker.next_action() {
                TrackAction::Detect => detects += 1,
                TrackAction::Skip => skips += 1,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!((detects, skips), (3, 6));
        tracker.on_detect(Some(Roi::new(320.0, 180.0, 200.0, 200.0)), 0.9);
        assert!(matches!(tracker.next_action(), TrackAction::Landmark { .. }));
    }

    #[test]
    fn switching_modality_mid_track_resets_the_frame_counter() {
        let mut tracker = RoiTracker::new(Modality::HeadEye);
        tracker.on_detect(Some(Roi::new(320.0, 180.0, 200.0, 200.0)), 0.9);
        for _ in 0..5 {
            let _ = tracker.next_action();
        }
        tracker.reset(Modality::Guard);
        assert_eq!(tracker.next_action(), TrackAction::Detect);
        assert_eq!(tracker.next_action(), TrackAction::Skip);
        tracker.reset(Modality::Idle);
        for _ in 0..10 {
            assert_eq!(tracker.next_action(), TrackAction::Skip);
        }
    }
}
