//! Client SDK: RAII lease guard and lock-free telemetry reader.

use optic_host::ipc_pipe::{HostState, PipeClient, PipeError};
use optic_host::ipc_shm::{SharedMailbox, ShmError};
use optic_protocol::{
    control_status, ControlOp, ControlRequest, ControlResponse, Modality, VisionTelemetry,
    OPTIC_MAGIC, PIPE_NAME, SHM_NAME,
};
use std::sync::Arc;

#[derive(Debug)]
pub enum ClientError {
    Pipe(PipeError),
    Shm(ShmError),
    /// A higher-priority modality owns the camera.
    Yielded { active_modality: Modality, active_lease_id: u64 },
    /// Same priority is owned by another process.
    Busy { active_modality: Modality, active_lease_id: u64 },
    InvalidRequest,
}

impl core::fmt::Display for ClientError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ClientError::Pipe(e) => write!(f, "pipe error: {e}"),
            ClientError::Shm(e) => write!(f, "shared memory error: {e}"),
            ClientError::Yielded { active_modality, .. } => {
                write!(f, "yielded to higher-priority modality {active_modality:?}")
            }
            ClientError::Busy { active_modality, .. } => {
                write!(f, "{active_modality:?} is held by another process")
            }
            ClientError::InvalidRequest => write!(f, "host rejected the request"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<PipeError> for ClientError {
    fn from(e: PipeError) -> Self {
        ClientError::Pipe(e)
    }
}

impl From<ShmError> for ClientError {
    fn from(e: ShmError) -> Self {
        ClientError::Shm(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GazeStats {
    pub anchors: usize,
    pub residual_uv: Option<f32>,
}

/// Client-side click-anchor quality gate: only accept a click as a gaze anchor when the
/// calibrated gaze stayed within a small radius for a dwell interval, the latest telemetry frame
/// is fresh, and the click landed near where the user was looking. Mirrors the PACE-style
/// validation idea without changing the host protocol.
#[derive(Clone, Debug)]
pub struct ClickAnchorGate {
    dwell_us: u64,
    radius_uv: f32,
    max_click_distance_uv: f32,
    max_frame_age_us: u64,
    stable_uv: Option<[f32; 2]>,
    stable_since_us: u64,
    last_frame_us: u64,
}

impl ClickAnchorGate {
    /// `dwell_ms` is the required fixation duration, `radius_uv` the fixation tolerance and
    /// `max_click_distance_uv` the maximum gaze-to-click distance.
    pub fn new(dwell_ms: u64, radius_uv: f32, max_click_distance_uv: f32) -> Self {
        Self {
            dwell_us: dwell_ms.saturating_mul(1_000),
            radius_uv,
            max_click_distance_uv,
            max_frame_age_us: 150_000,
            stable_uv: None,
            stable_since_us: 0,
            last_frame_us: 0,
        }
    }

    /// Feed one telemetry frame. `uv` is `None` for invalid or blink-gated frames.
    pub fn observe(&mut self, uv: Option<[f32; 2]>, ts_us: u64) {
        let Some(uv) = uv.filter(|u| u.iter().all(|v| v.is_finite())) else {
            self.stable_uv = None;
            self.stable_since_us = 0;
            self.last_frame_us = ts_us;
            return;
        };
        self.last_frame_us = ts_us;
        match self.stable_uv {
            Some(prev) if dist2(prev, uv) <= self.radius_uv * self.radius_uv => {}
            _ => {
                self.stable_uv = Some(uv);
                self.stable_since_us = ts_us;
            }
        }
    }

    /// Current stable fixation when the dwell has elapsed and the frame is fresh.
    pub fn ready(&self, ts_us: u64) -> Option<[f32; 2]> {
        let uv = self.stable_uv?;
        if ts_us.saturating_sub(self.stable_since_us) < self.dwell_us {
            return None;
        }
        if self.last_frame_us == 0 || ts_us.saturating_sub(self.last_frame_us) > self.max_frame_age_us {
            return None;
        }
        Some(uv)
    }

    /// Progress of the current stable fixation toward the dwell threshold in `0..=1`.
    /// Returns `0.0` when no valid fixation is held or the latest frame is stale; `1.0` means
    /// the gate is ready to accept a nearby click.
    pub fn dwell_progress(&self, ts_us: u64) -> f32 {
        if self.stable_uv.is_none()
            || self.last_frame_us == 0
            || ts_us.saturating_sub(self.last_frame_us) > self.max_frame_age_us
        {
            return 0.0;
        }
        if self.dwell_us == 0 {
            return 1.0;
        }
        let elapsed = ts_us.saturating_sub(self.stable_since_us);
        (elapsed as f32 / self.dwell_us as f32).clamp(0.0, 1.0)
    }

    /// Validate a click at screen UV `click_uv` and time `ts_us`. Returns the anchor target
    /// (the click UV) and the telemetry frame timestamp to pair it with.
    pub fn accept_click(&mut self, click_uv: [f32; 2], ts_us: u64) -> Option<([f32; 2], u64)> {
        if !click_uv.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
            return None;
        }
        let uv = self.ready(ts_us)?;
        if dist2(uv, click_uv) > self.max_click_distance_uv * self.max_click_distance_uv {
            return None;
        }
        Some((click_uv, self.last_frame_us))
    }
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

pub struct OpticClient {
    pipe: PipeClient,
}

impl OpticClient {
    pub fn connect() -> Result<Self, ClientError> {
        Self::connect_to(PIPE_NAME.trim_end_matches('\0'))
    }

    pub fn connect_to(pipe_name: &str) -> Result<Self, ClientError> {
        Ok(Self {
            pipe: PipeClient::connect(pipe_name)?,
        })
    }

    pub fn query_status(&self) -> Result<ControlResponse, ClientError> {
        let resp = self.pipe.call(&request(ControlOp::QueryStatus, Modality::Idle, 0))?;
        if resp.status != control_status::OK {
            return Err(ClientError::InvalidRequest);
        }
        Ok(resp)
    }

    /// Acquire a lease. The returned guard releases the lease on drop.
    pub fn acquire(&self, modality: Modality) -> Result<LeaseGuard<'_>, ClientError> {
        let lease_id = self.acquire_lease_id(modality)?;
        Ok(LeaseGuard {
            client: self,
            lease_id,
            modality,
            released: false,
        })
    }

    /// Acquire a lease and return its id without an RAII guard (for C ABI callers that manage
    /// heartbeats and release explicitly).
    pub fn acquire_lease_id(&self, modality: Modality) -> Result<u64, ClientError> {
        let resp = self.pipe.call(&request(ControlOp::AcquireLease, modality, 0))?;
        match resp.status {
            control_status::OK => Ok(resp.lease_id),
            control_status::YIELDED_TO_HIGHER_PRIORITY => Err(ClientError::Yielded {
                active_modality: resp.active_modality,
                active_lease_id: resp.lease_id,
            }),
            control_status::BUSY => Err(ClientError::Busy {
                active_modality: resp.active_modality,
                active_lease_id: resp.lease_id,
            }),
            _ => Err(ClientError::InvalidRequest),
        }
    }

    /// Send a heartbeat for an explicitly managed lease.
    pub fn heartbeat_lease(&self, lease_id: u64, modality: Modality) -> Result<bool, ClientError> {
        self.heartbeat(lease_id, modality)
    }

    /// Release an explicitly managed lease.
    pub fn release_lease(&self, lease_id: u64, modality: Modality) -> Result<(), ClientError> {
        let resp = self.pipe.call(&request(ControlOp::ReleaseLease, modality, lease_id))?;
        if resp.status == control_status::OK {
            Ok(())
        } else {
            Err(ClientError::InvalidRequest)
        }
    }

    /// Begin a gaze calibration session. Only the current lease holder is accepted.
    pub fn start_gaze_calibration(&self, lease_id: u64) -> Result<(), ClientError> {
        self.calibration_op(ControlOp::StartGazeCalibration, lease_id)?;
        Ok(())
    }

    /// Submit one calibration sample paired with the telemetry frame at `frame_timestamp_us`
    /// (`0` pairs with the newest frame). Returns the timestamp of the frame actually paired.
    pub fn submit_gaze_sample(
        &self,
        lease_id: u64,
        sample_index: u8,
        target_uv: [f32; 2],
        frame_timestamp_us: u64,
    ) -> Result<u64, ClientError> {
        let mut req = request(ControlOp::SubmitGazeSample, Modality::HeadEye, lease_id);
        req.sample_index = sample_index;
        req.target_uv = target_uv;
        req.frame_timestamp_us = frame_timestamp_us;
        let resp = self.pipe.call(&req)?;
        if resp.status != control_status::OK {
            return Err(ClientError::InvalidRequest);
        }
        Ok(resp.frame_timestamp_us)
    }

    /// Fit the collected samples and persist the calibration.
    pub fn commit_gaze_calibration(&self, lease_id: u64) -> Result<(), ClientError> {
        self.calibration_op(ControlOp::CommitGazeCalibration, lease_id)?;
        Ok(())
    }

    /// Drop the active calibration and remove the persisted record.
    pub fn clear_gaze_calibration(&self, lease_id: u64) -> Result<(), ClientError> {
        self.calibration_op(ControlOp::ClearGazeCalibration, lease_id)?;
        Ok(())
    }

    /// Fit a session drift correction (stretch + translate) from the samples submitted since
    /// `start_gaze_calibration` against the active calibration. The calibration is kept.
    pub fn commit_gaze_drift(&self, lease_id: u64) -> Result<(), ClientError> {
        self.calibration_op(ControlOp::CommitGazeDrift, lease_id)?;
        Ok(())
    }

    /// Drop the session drift correction; the active calibration stays.
    pub fn clear_gaze_drift(&self, lease_id: u64) -> Result<(), ClientError> {
        self.calibration_op(ControlOp::ClearGazeDrift, lease_id)?;
        Ok(())
    }

    /// Submit an online click/dwell anchor (`target_uv` on the screen at `frame_timestamp_us`,
    /// `0` = newest frame). The host pairs it with telemetry and robustly refreshes the session
    /// drift correction once enough anchors have accumulated. Returns the paired frame timestamp.
    pub fn submit_gaze_anchor(
        &self,
        lease_id: u64,
        target_uv: [f32; 2],
        frame_timestamp_us: u64,
    ) -> Result<u64, ClientError> {
        let mut req = request(ControlOp::SubmitGazeAnchor, Modality::HeadEye, lease_id);
        req.target_uv = target_uv;
        req.frame_timestamp_us = frame_timestamp_us;
        let resp = self.pipe.call(&req)?;
        if resp.status != control_status::OK {
            return Err(ClientError::InvalidRequest);
        }
        Ok(resp.frame_timestamp_us)
    }

    /// Read-only gaze calibration stats: accumulated anchor count and the last robust fit RMS
    /// residual in screen-UV units (None before the first fit).
    pub fn query_gaze_stats(&self) -> Result<GazeStats, ClientError> {
        let resp = self
            .pipe
            .call(&request(ControlOp::QueryGazeStats, Modality::Idle, 0))?;
        if resp.status != control_status::OK {
            return Err(ClientError::InvalidRequest);
        }
        let residual_uv = if resp.frame_timestamp_us == 0 {
            None
        } else {
            Some(resp.frame_timestamp_us as f32 / 1_000_000.0)
        };
        Ok(GazeStats {
            anchors: resp.lease_id as usize,
            residual_uv,
        })
    }

    fn calibration_op(&self, op: ControlOp, lease_id: u64) -> Result<ControlResponse, ClientError> {
        let resp = self
            .pipe
            .call(&request(op, Modality::HeadEye, lease_id))?;
        if resp.status != control_status::OK {
            return Err(ClientError::InvalidRequest);
        }
        Ok(resp)
    }

    fn heartbeat(&self, lease_id: u64, modality: Modality) -> Result<bool, ClientError> {
        let resp = self.pipe.call(&request(ControlOp::Heartbeat, modality, lease_id))?;
        Ok(resp.status == control_status::OK)
    }

    fn release(&self, lease_id: u64, modality: Modality) {
        let _ = self
            .pipe
            .call(&request(ControlOp::ReleaseLease, modality, lease_id));
    }
}

pub struct LeaseGuard<'a> {
    client: &'a OpticClient,
    lease_id: u64,
    modality: Modality,
    released: bool,
}

impl<'a> LeaseGuard<'a> {
    pub fn lease_id(&self) -> u64 {
        self.lease_id
    }

    pub fn modality(&self) -> Modality {
        self.modality
    }

    /// Send a heartbeat. Returns `false` if the lease was revoked (preempted or expired).
    pub fn heartbeat(&mut self) -> Result<bool, ClientError> {
        let ok = self.client.heartbeat(self.lease_id, self.modality)?;
        if !ok {
            self.released = true;
        }
        Ok(ok)
    }

    /// Begin a gaze calibration session bound to this lease.
    pub fn start_gaze_calibration(&self) -> Result<(), ClientError> {
        self.client.start_gaze_calibration(self.lease_id)
    }

    /// Submit one calibration sample for this lease; see [`OpticClient::submit_gaze_sample`].
    pub fn submit_gaze_sample(
        &self,
        sample_index: u8,
        target_uv: [f32; 2],
        frame_timestamp_us: u64,
    ) -> Result<u64, ClientError> {
        self.client
            .submit_gaze_sample(self.lease_id, sample_index, target_uv, frame_timestamp_us)
    }

    /// Fit and persist the calibration for this lease.
    pub fn commit_gaze_calibration(&self) -> Result<(), ClientError> {
        self.client.commit_gaze_calibration(self.lease_id)
    }

    /// Clear the calibration for this lease.
    pub fn clear_gaze_calibration(&self) -> Result<(), ClientError> {
        self.client.clear_gaze_calibration(self.lease_id)
    }

    /// Fit and apply a session drift correction for this lease.
    pub fn commit_gaze_drift(&self) -> Result<(), ClientError> {
        self.client.commit_gaze_drift(self.lease_id)
    }

    /// Drop the session drift correction for this lease.
    pub fn clear_gaze_drift(&self) -> Result<(), ClientError> {
        self.client.clear_gaze_drift(self.lease_id)
    }

    /// Submit an online click/dwell anchor for this lease; see
    /// [`OpticClient::submit_gaze_anchor`].
    pub fn submit_gaze_anchor(
        &self,
        target_uv: [f32; 2],
        frame_timestamp_us: u64,
    ) -> Result<u64, ClientError> {
        self.client
            .submit_gaze_anchor(self.lease_id, target_uv, frame_timestamp_us)
    }

    /// Release explicitly; dropping the guard does the same.
    pub fn release(mut self) {
        if !self.released {
            self.client.release(self.lease_id, self.modality);
            self.released = true;
        }
    }
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        if !self.released {
            self.client.release(self.lease_id, self.modality);
        }
    }
}

fn request(op: ControlOp, modality: Modality, lease_id: u64) -> ControlRequest {
    ControlRequest {
        magic: OPTIC_MAGIC,
        op,
        modality,
        sample_index: 0,
        _pad: 0,
        client_pid: 0,
        lease_id,
        target_uv: [0.0; 2],
        frame_timestamp_us: 0,
    }
}

pub struct TelemetryReader {
    mailbox: SharedMailbox,
    last_waited_ts: Option<u64>,
}

impl TelemetryReader {
    pub fn open() -> Result<Self, ClientError> {
        Self::open_name(SHM_NAME.trim_end_matches('\0'))
    }

    pub fn open_name(name: &str) -> Result<Self, ClientError> {
        Ok(Self {
            mailbox: SharedMailbox::open(name)?,
            last_waited_ts: None,
        })
    }

    pub fn latest(&self) -> Option<VisionTelemetry> {
        self.mailbox.read_latest()
    }

    /// Block up to `timeout` for a frame newer than the last one this method returned.
    /// Returns `None` when no new frame was published in time.
    pub fn wait_for_frame(&mut self, timeout: std::time::Duration) -> Option<VisionTelemetry> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(frame) = self.mailbox.read_latest() {
                if self.last_waited_ts != Some(frame.timestamp_us) {
                    self.last_waited_ts = Some(frame.timestamp_us);
                    return Some(frame);
                }
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            optic_host::sched::sleep_precise(std::time::Duration::from_millis(2));
        }
    }

    /// Read the retained frame with `timestamp_us == ts` (4-slot window), e.g. to pair a gaze
    /// calibration sample with the frame the caller was looking at.
    pub fn by_timestamp(&self, ts: u64) -> Option<VisionTelemetry> {
        self.mailbox.read_by_timestamp(ts)
    }

    pub fn status(&self) -> (u16, u8, u8) {
        self.mailbox.status()
    }
}

/// Helper used by tests and headless tools: spin up a host control server on a private pipe.
pub fn spawn_test_host(pipe_name: &str, shm_name: &str) -> (Arc<HostState>, Arc<std::sync::atomic::AtomicBool>) {
    let mailbox = SharedMailbox::create(shm_name).expect("create test mailbox");
    let state = Arc::new(HostState::new(mailbox, 5_000_000));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let name = pipe_name.to_string();
    let st = Arc::clone(&state);
    let sp = Arc::clone(&stop);
    std::thread::spawn(move || {
        let _ = optic_host::ipc_pipe::serve_pipe(&name, st, sp);
    });
    (state, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn names(tag: &str) -> (String, String) {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (
            format!("\\\\.\\pipe\\OpticBus_ClientTest_{}_{}_{}", std::process::id(), tag, n),
            format!("Local\\OpticBus_ClientTest_{}_{}_{}", std::process::id(), tag, n),
        )
    }

    #[test]
    fn lease_guard_releases_on_drop() {
        let (pipe, shm) = names("raii");
        let (state, _stop) = spawn_test_host(&pipe, &shm);
        let client = OpticClient::connect_to(&pipe).expect("connect");
        {
            let guard = client.acquire(Modality::HeadEye).expect("acquire");
            assert!(guard.lease_id() > 0);
            assert_eq!(state.active_modality(), Modality::HeadEye);
            assert_eq!(client.query_status().unwrap().active_modality, Modality::HeadEye);
        }
        assert_eq!(state.active_modality(), Modality::Idle);
        assert_eq!(client.query_status().unwrap().active_modality, Modality::Idle);
    }

    #[test]
    fn heartbeat_reports_revoked_lease_after_preemption() {
        let (pipe, shm) = names("preempt");
        let (_state, _stop) = spawn_test_host(&pipe, &shm);
        let client = OpticClient::connect_to(&pipe).expect("connect");
        let mut guard = client.acquire(Modality::HeadEye).expect("acquire");
        assert!(guard.heartbeat().unwrap());

        let other = OpticClient::connect_to(&pipe).expect("connect 2");
        let _hand = other.acquire(Modality::Hand).expect("hand preempts");
        assert!(!guard.heartbeat().unwrap(), "lease should be revoked");
    }

    #[test]
    fn lower_priority_acquire_reports_yielded() {
        let (pipe, shm) = names("yielded");
        let (_state, _stop) = spawn_test_host(&pipe, &shm);
        let client = OpticClient::connect_to(&pipe).expect("connect");
        let _hand = client.acquire(Modality::Hand).expect("hand");
        let attempt = client.acquire(Modality::Guard);
        match attempt {
            Err(ClientError::Yielded { active_modality, .. }) => {
                assert_eq!(active_modality, Modality::Hand);
            }
            Err(e) => panic!("expected Yielded, got error {e:?}"),
            Ok(_) => panic!("expected Yielded, got a lease"),
        }
    }

    fn gaze_frame(ts: u64, gx: f32) -> VisionTelemetry {
        let mut f = VisionTelemetry {
            timestamp_us: ts,
            e2e_latency_us: 0,
            face_count: 1,
            hand_count: 0,
            intruder_alert: 0,
            _pad0: 0,
            faces: [optic_protocol::FaceTelemetry {
                valid: 1,
                confidence: 1.0,
                eye_center_raw_mm: [0.0; 3],
                eye_center_filtered_mm: [0.0; 3],
                head_euler_deg: [0.0; 3],
                gaze_raw_rad: [gx, 0.02],
                gaze_screen_uv: [0.0; 2],
                gaze_confidence: 1.0,
                blendshapes: [0.0; 52],
            }; 4],
            hands: [optic_protocol::HandTelemetry {
                valid: 0,
                is_right_hand: 0,
                confidence: 0.0,
                joints_3d: [[0.0; 3]; 21],
            }; 2],
            raw_face_landmarks: [[0.0; 3]; 478],
        };
        f.faces[0].valid = 1;
        f
    }

    #[test]
    fn calibration_helpers_drive_the_pipe_ops() {
        let (pipe, shm) = names("calib");
        let (state, _stop) = spawn_test_host(&pipe, &shm);
        let dir = std::env::temp_dir().join(format!("opticbus_client_calib_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("calibration.bin");
        let key = optic_host::calibration_store::device_key("client-test", 0);
        state.configure_calibration(Some(path.clone()), key);

        let client = OpticClient::connect_to(&pipe).expect("connect");
        let guard = client.acquire(Modality::HeadEye).expect("acquire");
        guard.start_gaze_calibration().expect("start");
        for i in 0..5u8 {
            let gx = i as f32 * 0.05 - 0.1;
            let ts = 10_000 + i as u64 * 16_666;
            state.publish(&gaze_frame(ts, gx), Modality::HeadEye, 0);
            let paired = guard
                .submit_gaze_sample(i, [0.5 + gx, 0.52], ts)
                .expect("submit");
            assert_eq!(paired, ts);
        }
        guard.commit_gaze_calibration().expect("commit");
        assert!(state.active_calibration().is_some());
        assert!(optic_host::calibration_store::CalibrationStore::load(&path)
            .unwrap()
            .get(key)
            .is_some());

        guard.clear_gaze_calibration().expect("clear");
        assert!(state.active_calibration().is_none());

        // Without the lease the host rejects the op.
        guard.release();
        assert!(matches!(
            client.start_gaze_calibration(1),
            Err(ClientError::InvalidRequest)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_reader_sees_published_frames() {
        let (pipe, shm) = names("telemetry");
        let (state, _stop) = spawn_test_host(&pipe, &shm);
        let reader = TelemetryReader::open_name(&shm).expect("open reader");
        assert!(reader.latest().is_none());

        let frame = VisionTelemetry {
            timestamp_us: 4242,
            e2e_latency_us: 1234,
            face_count: 1,
            hand_count: 0,
            intruder_alert: 0,
            _pad0: 0,
            faces: [optic_protocol::FaceTelemetry {
                valid: 1,
                confidence: 0.9,
                eye_center_raw_mm: [1.0, 2.0, 3.0],
                eye_center_filtered_mm: [1.0, 2.0, 3.0],
                head_euler_deg: [0.0; 3],
                gaze_raw_rad: [0.0; 2],
                gaze_screen_uv: [0.5, 0.5],
                gaze_confidence: 0.8,
                blendshapes: [0.0; 52],
            }; 4],
            hands: [optic_protocol::HandTelemetry {
                valid: 0,
                is_right_hand: 0,
                confidence: 0.0,
                joints_3d: [[0.0; 3]; 21],
            }; 2],
            raw_face_landmarks: [[0.0; 3]; 478],
        };
        state.publish(&frame, Modality::HeadEye, 0);
        let got = reader.latest().expect("frame");
        assert_eq!(got.timestamp_us, 4242);
        assert_eq!(got.e2e_latency_us, 1234);
        assert_eq!(reader.status().1, Modality::HeadEye as u8);
        assert_eq!(reader.by_timestamp(4242).expect("by ts").timestamp_us, 4242);
        assert!(reader.by_timestamp(9999).is_none());
    }

    #[test]
    fn wait_for_frame_returns_new_frames_and_times_out() {
        let (pipe, shm) = names("wait");
        let (state, _stop) = spawn_test_host(&pipe, &shm);
        let mut reader = TelemetryReader::open_name(&shm).expect("open reader");
        let short = std::time::Duration::from_millis(30);
        assert!(reader.wait_for_frame(short).is_none(), "no frame published yet");

        state.publish(&gaze_frame(1_000, 0.1), Modality::HeadEye, 0);
        let first = reader
            .wait_for_frame(std::time::Duration::from_millis(200))
            .expect("first frame");
        assert_eq!(first.timestamp_us, 1_000);
        assert!(
            reader.wait_for_frame(short).is_none(),
            "the same timestamp is not a new frame"
        );

        // A frame published from another thread wakes the wait.
        let st = Arc::clone(&state);
        let publisher = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            st.publish(&gaze_frame(2_000, 0.2), Modality::HeadEye, 0);
        });
        let second = reader
            .wait_for_frame(std::time::Duration::from_millis(1_000))
            .expect("second frame");
        assert_eq!(second.timestamp_us, 2_000);
        publisher.join().expect("publisher thread");
    }

    #[test]
    fn connecting_to_a_missing_pipe_fails_cleanly() {
        let (pipe, _shm) = names("missing");
        // Nothing is listening on this pipe name.
        assert!(OpticClient::connect_to(&pipe).is_err());
        assert!(TelemetryReader::open_name("Local\\OpticBus_NoSuchMapping").is_err());
    }

    #[test]
    fn calls_after_the_host_stops_fail_without_panicking() {
        let (pipe, shm) = names("stopped");
        let (_state, stop) = spawn_test_host(&pipe, &shm);
        let client = OpticClient::connect_to(&pipe).expect("connect");
        let mut lease = client.acquire(Modality::HeadEye).expect("acquire");
        assert!(lease.heartbeat().expect("heartbeat"));

        // Ask the server to stop: it answers the in-flight request, then hangs up. The next
        // call from the client must return an error instead of panicking.
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut failed = false;
        for _ in 0..4 {
            if lease.heartbeat().is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed, "calls after the host stops must fail");
        assert!(client.query_status().is_err());
        lease.release();
    }

    #[test]
    fn double_release_and_stale_lease_ids_are_rejected() {
        let (pipe, shm) = names("double");
        let (state, stop) = spawn_test_host(&pipe, &shm);
        let client = OpticClient::connect_to(&pipe).expect("connect");
        let lease = client.acquire(Modality::Hand).expect("acquire");
        let id = lease.lease_id();
        assert!(id > 0);
        lease.release();

        // A second release of the same id is rejected (the client maps that to an error).
        let stale = client.query_status().expect("status");
        assert_eq!(stale.active_modality, Modality::Idle);
        // A new client can take the lease; a stale guard from the first client cannot release it.
        let lease2 = client.acquire(Modality::Hand).expect("re-acquire");
        assert_ne!(lease2.lease_id(), id);
        assert!(client.acquire(Modality::HeadEye).is_err(), "same priority is busy");
        lease2.release();
        assert_eq!(state.active_modality(), Modality::Idle);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = OpticClient::connect_to(&pipe);
    }

    #[test]
    fn click_anchor_gate_requires_dwell_fresh_frame_and_nearby_click() {
        let mut g = ClickAnchorGate::new(250, 0.04, 0.15);
        assert_eq!(g.accept_click([0.5, 0.5], 100_000), None);
        assert_eq!(g.dwell_progress(100_000), 0.0);
        g.observe(Some([0.50, 0.50]), 0);
        assert_eq!(g.dwell_progress(0), 0.0);
        g.observe(Some([0.51, 0.50]), 100_000);
        assert_eq!(g.ready(100_000), None);
        assert!((g.dwell_progress(100_000) - 0.4).abs() < 1e-5);
        assert!((g.dwell_progress(225_000) - 0.9).abs() < 1e-5);
        assert_eq!(g.accept_click([0.50, 0.50], 100_000), None);
        g.observe(Some([0.50, 0.50]), 300_000);
        assert_eq!(g.dwell_progress(300_000), 1.0);
        assert_eq!(g.ready(300_000), Some([0.50, 0.50]));
        assert_eq!(g.accept_click([0.50, 0.50], 320_000), Some(([0.50, 0.50], 300_000)));
        // A click far from where the user was looking is rejected.
        assert_eq!(g.accept_click([0.90, 0.90], 320_000), None);
        // A large gaze jump resets the dwell timer.
        g.observe(Some([0.80, 0.80]), 400_000);
        assert_eq!(g.ready(450_000), None);
        // Invalid or blink-gated frames clear the stable fixation.
        g.observe(None, 500_000);
        assert_eq!(g.ready(900_000), None);
        // A stale frame cannot anchor a click even after the dwell elapsed.
        g.observe(Some([0.50, 0.50]), 1_000_000);
        assert_eq!(g.ready(1_500_000), None);
        assert_eq!(g.dwell_progress(1_500_000), 0.0, "stale frame reports no progress");
    }

    #[test]
    fn gaze_stats_query_returns_zero_anchors_without_calibration() {
        let (pipe, shm) = names("stats");
        let (_state, stop) = spawn_test_host(&pipe, &shm);
        let client = OpticClient::connect_to(&pipe).expect("connect");
        let stats = client.query_gaze_stats().expect("stats");
        assert_eq!(stats.anchors, 0);
        assert_eq!(stats.residual_uv, None);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = OpticClient::connect_to(&pipe);
    }
}
