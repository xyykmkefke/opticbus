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
        let resp = self.pipe.call(&request(ControlOp::AcquireLease, modality, 0))?;
        match resp.status {
            control_status::OK => Ok(LeaseGuard {
                client: self,
                lease_id: resp.lease_id,
                modality,
                released: false,
            }),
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
}

impl TelemetryReader {
    pub fn open() -> Result<Self, ClientError> {
        Self::open_name(SHM_NAME.trim_end_matches('\0'))
    }

    pub fn open_name(name: &str) -> Result<Self, ClientError> {
        Ok(Self {
            mailbox: SharedMailbox::open(name)?,
        })
    }

    pub fn latest(&self) -> Option<VisionTelemetry> {
        self.mailbox.read_latest()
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
    }
}
