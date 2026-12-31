//! Named-pipe control channel: lease arbitration and status queries.
//!
//! The server trusts the client identity from `GetNamedPipeClientProcessId`, never from
//! `ControlRequest::client_pid`.

use crate::gaze_calib::{GazeCalibrationSession, ANCHOR_MAX_FRAME_AGE_US};
use crate::ipc_shm::{build_sd, wide, SharedMailbox, ShmError};
use crate::lease::{AcquireOutcome, LeaseTable};
use core::mem::size_of;
use core::ptr;
use optic_protocol::{
    control_status, ControlOp, ControlRequest, ControlResponse, Modality, IPC_SDDL_FULL,
    OPTIC_MAGIC,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::{Error as WinError, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, BOOL, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_SHARE_MODE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

#[derive(Copy, Clone)]
struct SendHandle(HANDLE);
// SAFETY: a connected pipe instance handle is owned exclusively by the worker thread it is moved to.
unsafe impl Send for SendHandle {}

pub const REQ_SIZE: usize = size_of::<ControlRequest>();
pub const RESP_SIZE: usize = size_of::<ControlResponse>();
const PIPE_BUFFER: u32 = 4096;

#[derive(Debug)]
pub enum PipeError {
    Create(WinError),
    Connect(WinError),
    Io(WinError),
    Security(ShmError),
}

impl core::fmt::Display for PipeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PipeError::Create(e) => write!(f, "CreateNamedPipeW/CreateFileW failed: {e}"),
            PipeError::Connect(e) => write!(f, "ConnectNamedPipe failed: {e}"),
            PipeError::Io(e) => write!(f, "pipe I/O failed: {e}"),
            PipeError::Security(e) => write!(f, "pipe security setup failed: {e}"),
        }
    }
}

impl std::error::Error for PipeError {}

pub struct HostState {
    leases: Mutex<LeaseTable>,
    calibration: Mutex<GazeCalibrationSession>,
    mailbox: SharedMailbox,
    start: Instant,
}

impl HostState {
    pub fn new(mailbox: SharedMailbox, heartbeat_timeout_us: u64) -> Self {
        Self {
            leases: Mutex::new(LeaseTable::new(heartbeat_timeout_us)),
            calibration: Mutex::new(GazeCalibrationSession::new()),
            mailbox,
            start: Instant::now(),
        }
    }

    /// Choose the calibration store file and the device key it is read/written under.
    pub fn configure_calibration(&self, path: Option<std::path::PathBuf>, key: u64) {
        self.calibration.lock().unwrap().configure(path, key);
    }

    /// Switch the device key (after the camera is opened) and reload any saved calibration.
    pub fn set_calibration_key(&self, key: u64) {
        self.calibration.lock().unwrap().set_key(key);
    }

    /// Switch to the monitor-aware key with a legacy camera-name-only fallback.
    pub fn set_calibration_key_with_fallback(&self, key: u64, legacy_key: u64) {
        self.calibration
            .lock()
            .unwrap()
            .set_key_with_fallback(key, legacy_key);
    }

    pub fn active_calibration(&self) -> Option<optic_core::geometry::GazeCalibration> {
        self.calibration.lock().unwrap().active().cloned()
    }

    /// Base calibration + active session drift correction (what the pipeline maps gaze with).
    pub fn active_mapping(&self) -> Option<optic_core::geometry::GazeMapping> {
        self.calibration.lock().unwrap().mapping()
    }

    pub fn active_drift(&self) -> optic_core::geometry::DriftCorrection {
        self.calibration.lock().unwrap().active_drift()
    }

    pub fn active_meta(&self) -> Option<crate::calibration_store::CalibrationMeta> {
        self.calibration.lock().unwrap().active_meta()
    }

    /// Status flags describing the gaze state for one telemetry frame:
    /// `GAZE_CALIBRATED` (calibration loaded), `GAZE_DRIFT_ACTIVE` (drift correction applied)
    /// and `GAZE_POSE_OFFSET` (live head pose or eye distance moved away from the calibrated
    /// reference posture).
    pub fn gaze_flags(&self, frame: Option<&optic_protocol::VisionTelemetry>) -> u8 {
        use crate::gaze_calib::{
            POSE_OFFSET_DISTANCE_REL, POSE_OFFSET_PITCH_DEG, POSE_OFFSET_ROLL_DEG,
            POSE_OFFSET_YAW_DEG,
        };
        use optic_protocol::status_flags;
        let session = self.calibration.lock().unwrap();
        let mut flags = 0u8;
        if session.active().is_some() {
            flags |= status_flags::GAZE_CALIBRATED;
        }
        if !session.active_drift().is_identity() {
            flags |= status_flags::GAZE_DRIFT_ACTIVE;
        }
        if let (Some(meta), Some(f)) = (session.active_meta(), frame) {
            let face = &f.faces[0];
            if face.valid == 1 {
                let d = meta.head_euler_deg;
                let mut offset = (face.head_euler_deg[0] - d[0]).abs() > POSE_OFFSET_YAW_DEG
                    || (face.head_euler_deg[1] - d[1]).abs() > POSE_OFFSET_PITCH_DEG
                    || (face.head_euler_deg[2] - d[2]).abs() > POSE_OFFSET_ROLL_DEG;
                let z = face.eye_center_raw_mm[2];
                if meta.eye_distance_mm > 0.0
                    && z.is_finite()
                    && z > 0.0
                    && (z - meta.eye_distance_mm).abs() / meta.eye_distance_mm
                        > POSE_OFFSET_DISTANCE_REL
                {
                    offset = true;
                }
                if offset {
                    flags |= status_flags::GAZE_POSE_OFFSET;
                }
            }
        }
        flags
    }

    pub fn now_us(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    pub fn active_modality(&self) -> Modality {
        self.leases.lock().unwrap().active_modality()
    }

    /// Rejection response for a pipe message that could not be decoded into a valid request.
    pub fn invalid_response(&self) -> ControlResponse {
        ControlResponse {
            magic: OPTIC_MAGIC,
            status: control_status::INVALID_REQUEST,
            active_modality: self.active_modality(),
            _pad: [0; 2],
            lease_id: 0,
            frame_timestamp_us: 0,
        }
    }

    /// Apply a request from a client whose PID was obtained from the pipe handle.
    pub fn handle(&self, pid: u32, req: &ControlRequest) -> ControlResponse {
        let now = self.now_us();
        let mut table = self.leases.lock().unwrap();

        if req.magic != OPTIC_MAGIC {
            return ControlResponse {
                magic: OPTIC_MAGIC,
                status: control_status::INVALID_REQUEST,
                active_modality: table.active_modality(),
                _pad: [0; 2],
                lease_id: 0,
                frame_timestamp_us: 0,
            };
        }

        let (status, lease_id, frame_ts) = match req.op {
            ControlOp::AcquireLease => match table.acquire(pid, req.modality, now) {
                AcquireOutcome::Granted {
                    lease_id,
                    preempted: _,
                } => (control_status::OK, lease_id, 0),
                AcquireOutcome::Yielded {
                    active_lease_id, ..
                } => (control_status::YIELDED_TO_HIGHER_PRIORITY, active_lease_id, 0),
                AcquireOutcome::Busy {
                    active_lease_id, ..
                } => (control_status::BUSY, active_lease_id, 0),
            },
            ControlOp::ReleaseLease => {
                if table.release(pid, req.lease_id) {
                    (control_status::OK, req.lease_id, 0)
                } else {
                    (control_status::INVALID_REQUEST, 0, 0)
                }
            }
            ControlOp::Heartbeat => {
                if table.heartbeat(pid, req.lease_id, now) {
                    (control_status::OK, req.lease_id, 0)
                } else {
                    (control_status::INVALID_REQUEST, 0, 0)
                }
            }
            ControlOp::QueryStatus => (
                control_status::OK,
                if table.active_lease_id() == 0 {
                    req.lease_id
                } else {
                    table.active_lease_id()
                },
                0,
            ),
            // Calibration ops are only accepted from the current lease holder: the gaze model is
            // fitted from the same camera stream the lease guards.
            ControlOp::StartGazeCalibration => {
                if table.owns_active(pid, req.lease_id) {
                    self.calibration.lock().unwrap().start();
                    (control_status::OK, req.lease_id, 0)
                } else {
                    (control_status::INVALID_REQUEST, 0, 0)
                }
            }
            ControlOp::SubmitGazeSample => {
                if !table.owns_active(pid, req.lease_id) {
                    (control_status::INVALID_REQUEST, 0, 0)
                } else {
                    let frame = if req.frame_timestamp_us == 0 {
                        self.mailbox.read_latest()
                    } else {
                        self.mailbox.read_by_timestamp(req.frame_timestamp_us)
                    };
                    match frame {
                        Some(f) => {
                            let mut calib = self.calibration.lock().unwrap();
                            match calib.submit(req.sample_index, &f, req.target_uv) {
                                Ok(()) => (control_status::OK, req.lease_id, f.timestamp_us),
                                Err(_) => (control_status::INVALID_REQUEST, 0, 0),
                            }
                        }
                        None => (control_status::INVALID_REQUEST, 0, 0),
                    }
                }
            }
            ControlOp::CommitGazeCalibration => {
                if !table.owns_active(pid, req.lease_id) {
                    (control_status::INVALID_REQUEST, 0, 0)
                } else {
                    match self.calibration.lock().unwrap().commit() {
                        Ok(_) => (control_status::OK, req.lease_id, 0),
                        Err(_) => (control_status::INVALID_REQUEST, 0, 0),
                    }
                }
            }
            ControlOp::ClearGazeCalibration => {
                if table.owns_active(pid, req.lease_id) {
                    self.calibration.lock().unwrap().clear();
                    (control_status::OK, req.lease_id, 0)
                } else {
                    (control_status::INVALID_REQUEST, 0, 0)
                }
            }
            ControlOp::CommitGazeDrift => {
                if !table.owns_active(pid, req.lease_id) {
                    (control_status::INVALID_REQUEST, 0, 0)
                } else {
                    match self.calibration.lock().unwrap().commit_drift() {
                        Ok(_) => (control_status::OK, req.lease_id, 0),
                        Err(e) => {
                            eprintln!("gaze drift commit rejected: {e}");
                            (control_status::INVALID_REQUEST, 0, 0)
                        }
                    }
                }
            }
            ControlOp::ClearGazeDrift => {
                if table.owns_active(pid, req.lease_id) {
                    self.calibration.lock().unwrap().clear_drift();
                    (control_status::OK, req.lease_id, 0)
                } else {
                    (control_status::INVALID_REQUEST, 0, 0)
                }
            }
            ControlOp::SubmitGazeAnchor => {
                if !table.owns_active(pid, req.lease_id) {
                    (control_status::INVALID_REQUEST, 0, 0)
                } else {
                    let latest = self.mailbox.read_latest();
                    let frame = if req.frame_timestamp_us == 0 {
                        latest
                    } else {
                        self.mailbox.read_by_timestamp(req.frame_timestamp_us)
                    };
                    match frame {
                        Some(f) => {
                            let newest_ts = latest.map(|l| l.timestamp_us).unwrap_or(f.timestamp_us);
                            if newest_ts.saturating_sub(f.timestamp_us) > ANCHOR_MAX_FRAME_AGE_US {
                                (control_status::INVALID_REQUEST, 0, 0)
                            } else {
                                let mut calib = self.calibration.lock().unwrap();
                                match calib.submit_anchor(&f, req.target_uv) {
                                    Ok(_) => (control_status::OK, req.lease_id, f.timestamp_us),
                                    Err(_) => (control_status::INVALID_REQUEST, 0, 0),
                                }
                            }
                        }
                        None => (control_status::INVALID_REQUEST, 0, 0),
                    }
                }
            }
            ControlOp::QueryGazeStats => {
                let (anchors, rms) = self.calibration.lock().unwrap().anchor_stats();
                let residual = rms
                    .map(|r| (r.max(0.0) as f64 * 1_000_000.0).round() as u64)
                    .unwrap_or(0);
                (control_status::OK, anchors as u64, residual)
            }
        };

        let active = table.active_modality();
        let active_lease = table.active_lease_id();
        drop(table);
        let latest = self.mailbox.read_latest();
        let flags = self.gaze_flags(latest.as_ref());
        self.mailbox.set_status(active, flags);

        ControlResponse {
            magic: OPTIC_MAGIC,
            status,
            active_modality: active,
            _pad: [0; 2],
            lease_id: match req.op {
                ControlOp::QueryGazeStats => lease_id,
                _ => {
                    if lease_id != 0 {
                        lease_id
                    } else {
                        active_lease
                    }
                }
            },
            frame_timestamp_us: frame_ts,
        }
    }

    /// Publish one telemetry frame (host side, single writer).
    pub fn publish(&self, telemetry: &optic_protocol::VisionTelemetry, modality: Modality, flags: u8) {
        self.mailbox.publish(telemetry, modality, flags);
    }

    pub fn leased_pids(&self) -> Vec<u32> {
        self.leases
            .lock()
            .unwrap()
            .leases()
            .iter()
            .map(|l| l.pid)
            .collect()
    }

    pub fn expire_leases(&self) -> usize {
        let now = self.now_us();
        let mut table = self.leases.lock().unwrap();
        let expired = table.expire(now);
        let active = table.active_modality();
        drop(table);
        self.mailbox.set_status(active, 0);
        expired.len()
    }

    pub fn on_process_exit(&self, pid: u32) -> usize {
        let mut table = self.leases.lock().unwrap();
        let removed = table.on_process_exit(pid);
        let active = table.active_modality();
        drop(table);
        self.mailbox.set_status(active, 0);
        removed.len()
    }
}

fn create_pipe_instance(pipe_name: &str, first_instance: bool) -> Result<HANDLE, PipeError> {
    let w = wide(pipe_name);
    let sd = build_sd(IPC_SDDL_FULL).map_err(PipeError::Security)?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: BOOL(0),
    };
    // FILE_FLAG_FIRST_PIPE_INSTANCE is only valid on the first instance and makes a pre-created
    // squatter pipe fail fast; later instances (one per concurrent client) omit it.
    let open_mode = if first_instance {
        PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        PIPE_ACCESS_DUPLEX
    };
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(w.as_ptr()),
            open_mode,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER,
            PIPE_BUFFER,
            0,
            Some(&sa),
        )
    };
    unsafe {
        LocalFree(HLOCAL(sd.0));
    }
    if handle == INVALID_HANDLE_VALUE || handle.0.is_null() {
        return Err(PipeError::Create(WinError::from_win32()));
    }
    Ok(handle)
}

/// Wire image of `ControlRequest` with primitive fields only, so bytes from the pipe never
/// become an invalid `ControlOp`/`Modality` discriminant before they are validated.
#[repr(C)]
#[derive(Copy, Clone)]
struct RawRequest {
    magic: u32,
    op: u8,
    modality: u8,
    sample_index: u8,
    _pad: u8,
    client_pid: u32,
    lease_id: u64,
    target_uv: [f32; 2],
    frame_timestamp_us: u64,
}
const _: () = assert!(size_of::<RawRequest>() == REQ_SIZE);

/// Validate a wire request; `None` means magic, op or modality is out of contract.
fn decode_request(raw: &RawRequest) -> Option<ControlRequest> {
    if raw.magic != OPTIC_MAGIC {
        return None;
    }
    Some(ControlRequest {
        magic: raw.magic,
        op: ControlOp::from_u8(raw.op)?,
        modality: Modality::from_u8(raw.modality)?,
        sample_index: raw.sample_index,
        _pad: 0,
        client_pid: raw.client_pid,
        lease_id: raw.lease_id,
        target_uv: raw.target_uv,
        frame_timestamp_us: raw.frame_timestamp_us,
    })
}

fn handle_client(handle: HANDLE, pid: u32, state: Arc<HostState>, stop: Arc<AtomicBool>) {
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let mut buf = [0u8; REQ_SIZE];
        let mut read = 0u32;
        let ok = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) };
        if ok.is_err() {
            // Broken pipe or ERROR_MORE_DATA (message larger than a request): drop the client.
            break;
        }
        let resp = if read as usize == REQ_SIZE {
            // SAFETY: `buf` is REQ_SIZE bytes and `RawRequest` is a plain-data struct of the
            // same size.
            let raw = unsafe { ptr::read_unaligned(buf.as_ptr() as *const RawRequest) };
            match decode_request(&raw) {
                Some(req) => state.handle(pid, &req),
                None => state.invalid_response(),
            }
        } else {
            // Truncated or zero-length message: answer with a rejection, then hang up.
            let resp = state.invalid_response();
            write_response(handle, &resp);
            break;
        };
        if !write_response(handle, &resp) {
            break;
        }
    }
    unsafe {
        let _ = DisconnectNamedPipe(handle);
        let _ = CloseHandle(handle);
    }
}

fn write_response(handle: HANDLE, resp: &ControlResponse) -> bool {
    let bytes =
        unsafe { core::slice::from_raw_parts(resp as *const ControlResponse as *const u8, RESP_SIZE) };
    let mut written = 0u32;
    unsafe { WriteFile(handle, Some(bytes), Some(&mut written), None) }.is_ok()
}

/// Accept loop: one thread per connected client, a fresh instance per connection.
pub fn serve_pipe(
    pipe_name: &str,
    state: Arc<HostState>,
    stop: Arc<AtomicBool>,
) -> Result<(), PipeError> {
    let mut first_instance = true;
    while !stop.load(Ordering::Relaxed) {
        let handle = create_pipe_instance(pipe_name, first_instance)?;
        first_instance = false;
        let connected = unsafe { ConnectNamedPipe(handle, None) };
        if let Err(err) = connected {
            if err.code() != ERROR_PIPE_CONNECTED.into() {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                return Err(PipeError::Connect(err));
            }
        }
        let mut pid = 0u32;
        let _ = unsafe { GetNamedPipeClientProcessId(handle, &mut pid) };
        let state = Arc::clone(&state);
        let stop = Arc::clone(&stop);
        let owned = SendHandle(handle);
        std::thread::spawn(move || {
            let h = owned;
            handle_client(h.0, pid, state, stop);
        });
    }
    Ok(())
}

/// Poll leased PIDs and revoke leases whose process has exited.
///
/// The watcher keeps a `PROCESS_SYNCHRONIZE` handle per leased PID and blocks in
/// `WaitForMultipleObjects`, so a process exit wakes it immediately instead of waiting for a
/// poll tick. The 20 ms timeout only refreshes the watched set (new or released leases) and
/// checks the stop flag.
pub fn spawn_crash_watcher(
    state: Arc<HostState>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForMultipleObjects, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    const MAX_WATCHED: usize = 60;
    std::thread::spawn(move || {
        let mut watched: Vec<(u32, HANDLE)> = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let pids = state.leased_pids();
            watched.retain(|(pid, handle)| {
                if pids.contains(pid) {
                    true
                } else {
                    unsafe {
                        let _ = CloseHandle(*handle);
                    }
                    false
                }
            });
            for pid in &pids {
                if watched.len() >= MAX_WATCHED || watched.iter().any(|(p, _)| p == pid) {
                    continue;
                }
                unsafe {
                    match OpenProcess(PROCESS_SYNCHRONIZE, false, *pid) {
                        Ok(handle) => {
                            if WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 {
                                let _ = CloseHandle(handle);
                                state.on_process_exit(*pid);
                            } else {
                                watched.push((*pid, handle));
                            }
                        }
                        Err(_) => {
                            // Process no longer exists.
                            state.on_process_exit(*pid);
                        }
                    }
                }
            }
            if watched.is_empty() {
                crate::sched::sleep_precise(std::time::Duration::from_millis(5));
                continue;
            }
            let handles: Vec<HANDLE> = watched.iter().map(|(_, h)| *h).collect();
            let wait = unsafe { WaitForMultipleObjects(&handles, false, 20) };
            if wait != WAIT_TIMEOUT {
                let index = wait.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if index < watched.len() {
                    let (pid, handle) = watched.remove(index);
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    state.on_process_exit(pid);
                }
            }
        }
        for (_, handle) in watched {
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    })
}

pub struct PipeClient {
    handle: HANDLE,
}

// The client handle is only used from one thread at a time.
unsafe impl Send for PipeClient {}

impl PipeClient {
    /// Connect to the control pipe, retrying briefly while the host is still starting.
    pub fn connect(pipe_name: &str) -> Result<Self, PipeError> {
        let w = wide(pipe_name);
        let mut last_err = None;
        for attempt in 0..50 {
            match unsafe {
                CreateFileW(
                    PCWSTR(w.as_ptr()),
                    (windows::Win32::Foundation::GENERIC_READ
                        | windows::Win32::Foundation::GENERIC_WRITE)
                        .0,
                    FILE_SHARE_MODE(0),
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            } {
                Ok(handle) => return Ok(Self { handle }),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 49 {
                        crate::sched::sleep_precise(std::time::Duration::from_millis(10));
                    }
                }
            }
        }
        Err(PipeError::Create(last_err.expect("at least one attempt")))
    }

    pub fn call(&self, req: &ControlRequest) -> Result<ControlResponse, PipeError> {
        let bytes = unsafe {
            core::slice::from_raw_parts(req as *const ControlRequest as *const u8, REQ_SIZE)
        };
        let mut written = 0u32;
        unsafe { WriteFile(self.handle, Some(bytes), Some(&mut written), None) }
            .map_err(PipeError::Io)?;
        let mut buf = [0u8; RESP_SIZE];
        let mut read = 0u32;
        unsafe { ReadFile(self.handle, Some(&mut buf), Some(&mut read), None) }
            .map_err(PipeError::Io)?;
        if read as usize != RESP_SIZE {
            return Err(PipeError::Io(WinError::from_win32()));
        }
        Ok(unsafe { ptr::read_unaligned(buf.as_ptr() as *const ControlResponse) })
    }
}

impl Drop for PipeClient {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn unique_pipe(tag: &str) -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!(
            "\\\\.\\pipe\\OpticBus_Test_{}_{}_{}",
            std::process::id(),
            tag,
            n
        )
    }

    fn unique_shm(tag: &str) -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!(
            "Local\\OpticBus_PipeTest_{}_{}_{}",
            std::process::id(),
            tag,
            n
        )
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

    fn state(tag: &str) -> Arc<HostState> {
        let mailbox = SharedMailbox::create(&unique_shm(tag)).unwrap();
        Arc::new(HostState::new(mailbox, 1_000_000))
    }

    #[test]
    fn request_handling_covers_priority_and_identity() {
        let st = state("handle");
        let r1 = st.handle(100, &request(ControlOp::AcquireLease, Modality::HeadEye, 0));
        assert_eq!(r1.status, control_status::OK);
        assert_eq!(r1.active_modality, Modality::HeadEye);
        assert!(r1.lease_id > 0);

        let r2 = st.handle(200, &request(ControlOp::AcquireLease, Modality::Guard, 0));
        assert_eq!(r2.status, control_status::YIELDED_TO_HIGHER_PRIORITY);
        assert_eq!(r2.active_modality, Modality::HeadEye);

        let r3 = st.handle(200, &request(ControlOp::AcquireLease, Modality::Hand, 0));
        assert_eq!(r3.status, control_status::OK);
        assert_eq!(r3.active_modality, Modality::Hand);

        // The preempted HeadEye lease is gone.
        let r4 = st.handle(
            100,
            &request(ControlOp::Heartbeat, Modality::HeadEye, r1.lease_id),
        );
        assert_eq!(r4.status, control_status::INVALID_REQUEST);

        // Wrong PID cannot release the Hand lease.
        let r5 = st.handle(
            100,
            &request(ControlOp::ReleaseLease, Modality::Hand, r3.lease_id),
        );
        assert_eq!(r5.status, control_status::INVALID_REQUEST);

        let r6 = st.handle(
            200,
            &request(ControlOp::ReleaseLease, Modality::Hand, r3.lease_id),
        );
        assert_eq!(r6.status, control_status::OK);
        assert_eq!(r6.active_modality, Modality::Idle);

        let bad = ControlRequest {
            magic: 0,
            ..request(ControlOp::QueryStatus, Modality::Idle, 0)
        };
        assert_eq!(st.handle(1, &bad).status, control_status::INVALID_REQUEST);
    }

    fn gaze_frame(ts: u64, gx: f32, gy: f32) -> optic_protocol::VisionTelemetry {
        let mut f = optic_protocol::VisionTelemetry {
            timestamp_us: ts,
            e2e_latency_us: 0,
            face_count: 1,
            hand_count: 0,
            intruder_alert: 0,
            _pad0: 0,
            faces: [optic_protocol::FaceTelemetry {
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
            hands: [optic_protocol::HandTelemetry {
                valid: 0,
                is_right_hand: 0,
                confidence: 0.0,
                joints_3d: [[0.0; 3]; 21],
            }; 2],
            raw_face_landmarks: [[0.0; 3]; 478],
        };
        f.faces[0].valid = 1;
        f.faces[0].confidence = 1.0;
        f.faces[0].gaze_confidence = 1.0;
        f.faces[0].gaze_raw_rad = [gx, gy];
        f
    }

    #[test]
    fn gaze_calibration_ops_pair_frames_and_guard_the_lease() {
        let st = state("calib");
        let path = std::env::temp_dir()
            .join(format!("opticbus_pipe_calib_{}", std::process::id()))
            .join("calibration.bin");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let key = crate::calibration_store::device_key("cam-pipe", 3);
        st.configure_calibration(Some(path.clone()), key);

        let lease = st.handle(100, &request(ControlOp::AcquireLease, Modality::HeadEye, 0));
        assert_eq!(lease.status, control_status::OK);

        // Another process cannot drive the lease holder's calibration session.
        let denied = st.handle(
            200,
            &request(
                ControlOp::StartGazeCalibration,
                Modality::HeadEye,
                lease.lease_id,
            ),
        );
        assert_eq!(denied.status, control_status::INVALID_REQUEST);

        let started = st.handle(
            100,
            &request(
                ControlOp::StartGazeCalibration,
                Modality::HeadEye,
                lease.lease_id,
            ),
        );
        assert_eq!(started.status, control_status::OK);

        // No telemetry frame yet -> the sample cannot be paired.
        let mut sub = request(ControlOp::SubmitGazeSample, Modality::HeadEye, lease.lease_id);
        sub.target_uv = [0.5, 0.5];
        assert_eq!(st.handle(100, &sub).status, control_status::INVALID_REQUEST);

        for i in 0..7u8 {
            let gx = i as f32 * 0.05 - 0.15;
            let ts = 1_000 + i as u64;
            st.publish(&gaze_frame(ts, gx, 0.02), Modality::HeadEye, 0);
            let mut req = request(ControlOp::SubmitGazeSample, Modality::HeadEye, lease.lease_id);
            req.sample_index = i;
            req.target_uv = [0.5 + gx, 0.52];
            req.frame_timestamp_us = ts;
            let resp = st.handle(100, &req);
            assert_eq!(resp.status, control_status::OK, "sample {i}");
            assert_eq!(resp.frame_timestamp_us, ts);
        }

        // A stale timestamp pairs with nothing.
        let mut stale = request(ControlOp::SubmitGazeSample, Modality::HeadEye, lease.lease_id);
        stale.sample_index = 9;
        stale.target_uv = [0.5, 0.5];
        stale.frame_timestamp_us = 42;
        assert_eq!(st.handle(100, &stale).status, control_status::INVALID_REQUEST);

        // Zero timestamp pairs with the newest frame.
        let mut newest = request(ControlOp::SubmitGazeSample, Modality::HeadEye, lease.lease_id);
        newest.sample_index = 8;
        newest.target_uv = [0.5, 0.5];
        let resp = st.handle(100, &newest);
        assert_eq!(resp.status, control_status::OK);
        assert_eq!(resp.frame_timestamp_us, 1_006);

        let committed = st.handle(
            100,
            &request(
                ControlOp::CommitGazeCalibration,
                Modality::HeadEye,
                lease.lease_id,
            ),
        );
        assert_eq!(committed.status, control_status::OK);
        assert!(st.active_calibration().is_some());
        assert!(crate::calibration_store::CalibrationStore::load(&path)
            .unwrap()
            .get(key)
            .is_some());

        // Read-only anchor stats do not leak the active lease id when no anchors exist.
        let stats = st.handle(100, &request(ControlOp::QueryGazeStats, Modality::Idle, 0));
        assert_eq!(stats.status, control_status::OK);
        assert_eq!(stats.lease_id, 0);
        assert_eq!(stats.frame_timestamp_us, 0);

        // Anchor freshness: a retained frame older than 100 ms relative to the newest frame is
        // rejected, while the newest frame is accepted and counted.
        st.publish(&gaze_frame(2_000_000, 0.05, 0.02), Modality::HeadEye, 0);
        st.publish(&gaze_frame(2_200_000, 0.08, 0.02), Modality::HeadEye, 0);
        let mut stale_anchor = request(ControlOp::SubmitGazeAnchor, Modality::HeadEye, lease.lease_id);
        stale_anchor.target_uv = [0.5, 0.5];
        stale_anchor.frame_timestamp_us = 2_000_000;
        assert_eq!(st.handle(100, &stale_anchor).status, control_status::INVALID_REQUEST);
        let mut fresh_anchor = request(ControlOp::SubmitGazeAnchor, Modality::HeadEye, lease.lease_id);
        fresh_anchor.target_uv = [0.5, 0.5];
        let resp = st.handle(100, &fresh_anchor);
        assert_eq!(resp.status, control_status::OK);
        assert_eq!(resp.frame_timestamp_us, 2_200_000);
        let stats = st.handle(100, &request(ControlOp::QueryGazeStats, Modality::Idle, 0));
        assert_eq!(stats.lease_id, 1);

        let cleared = st.handle(
            100,
            &request(
                ControlOp::ClearGazeCalibration,
                Modality::HeadEye,
                lease.lease_id,
            ),
        );
        assert_eq!(cleared.status, control_status::OK);
        assert!(st.active_calibration().is_none());
        assert!(crate::calibration_store::CalibrationStore::load(&path)
            .unwrap()
            .get(key)
            .is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn pipe_round_trip_uses_real_client_pid() {
        let pipe_name = unique_pipe("roundtrip");
        let st = state("pipe_roundtrip");
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let st = Arc::clone(&st);
            let stop = Arc::clone(&stop);
            let name = pipe_name.clone();
            std::thread::spawn(move || {
                let _ = serve_pipe(&name, st, stop);
            })
        };

        let client = PipeClient::connect(&pipe_name).expect("connect to pipe");
        let resp = client
            .call(&request(ControlOp::AcquireLease, Modality::HeadEye, 0))
            .expect("acquire");
        assert_eq!(resp.status, control_status::OK);
        assert_eq!(resp.active_modality, Modality::HeadEye);
        assert!(resp.lease_id > 0);

        let status = client
            .call(&request(ControlOp::QueryStatus, Modality::Idle, 0))
            .expect("query");
        assert_eq!(status.status, control_status::OK);
        assert_eq!(status.active_modality, Modality::HeadEye);
        assert_eq!(status.lease_id, resp.lease_id);

        let release = client
            .call(&request(
                ControlOp::ReleaseLease,
                Modality::HeadEye,
                resp.lease_id,
            ))
            .expect("release");
        assert_eq!(release.status, control_status::OK);
        assert_eq!(release.active_modality, Modality::Idle);

        stop.store(true, Ordering::Relaxed);
        // Unblock the accept loop with one more connection.
        let _ = PipeClient::connect(&pipe_name);
        let _ = server.join();
    }

    #[test]
    fn crash_watcher_revokes_lease_when_process_exits() {
        let st = state("crash");
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = spawn_crash_watcher(Arc::clone(&st), Arc::clone(&stop));

        let mut child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", "Start-Sleep -Milliseconds 600"])
            .spawn()
            .expect("spawn child");
        let pid = child.id();
        let resp = st.handle(pid, &request(ControlOp::AcquireLease, Modality::Hand, 0));
        assert_eq!(resp.status, control_status::OK);
        assert_eq!(st.active_modality(), Modality::Hand);

        let _ = child.wait();
        let exited = std::time::Instant::now();
        let deadline = exited + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < deadline && st.active_modality() != Modality::Idle {
            crate::sched::sleep_precise(std::time::Duration::from_millis(1));
        }
        let reclaim_us = exited.elapsed().as_micros();
        println!("lease reclaimed {reclaim_us} us after child exit");
        assert_eq!(
            st.active_modality(),
            Modality::Idle,
            "lease should be reclaimed after the process exits"
        );
        // The handle wait wakes on exit, so reclamation lands within a couple of scheduler
        // quanta rather than on the old 20 ms poll boundary.
        assert!(
            reclaim_us < 10_000,
            "reclaim took {reclaim_us} us, expected < 10 ms"
        );
        stop.store(true, Ordering::Relaxed);
        let _ = watcher.join();
    }

    #[test]
    fn second_client_can_preempt_over_the_pipe() {
        let pipe_name = unique_pipe("preempt");
        let st = state("pipe_preempt");
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let st = Arc::clone(&st);
            let stop = Arc::clone(&stop);
            let name = pipe_name.clone();
            std::thread::spawn(move || {
                let _ = serve_pipe(&name, st, stop);
            })
        };

        let a = PipeClient::connect(&pipe_name).expect("client a");
        let b = PipeClient::connect(&pipe_name).expect("client b");
        let ra = a
            .call(&request(ControlOp::AcquireLease, Modality::HeadEye, 0))
            .unwrap();
        assert_eq!(ra.status, control_status::OK);
        let rb = b
            .call(&request(ControlOp::AcquireLease, Modality::Hand, 0))
            .unwrap();
        assert_eq!(rb.status, control_status::OK);
        assert_eq!(rb.active_modality, Modality::Hand);

        let rq = a
            .call(&request(ControlOp::QueryStatus, Modality::Idle, 0))
            .unwrap();
        assert_eq!(rq.active_modality, Modality::Hand);
        assert_eq!(rq.lease_id, rb.lease_id);

        stop.store(true, Ordering::Relaxed);
        let _ = PipeClient::connect(&pipe_name);
        let _ = server.join();
    }

    fn raw_bytes(magic: u32, op: u8, modality: u8) -> [u8; REQ_SIZE] {
        let mut b = [0u8; REQ_SIZE];
        b[0..4].copy_from_slice(&magic.to_le_bytes());
        b[4] = op;
        b[5] = modality;
        b
    }

    fn raw_decode(bytes: &[u8; REQ_SIZE]) -> Option<ControlRequest> {
        let raw = unsafe { ptr::read_unaligned(bytes.as_ptr() as *const RawRequest) };
        decode_request(&raw)
    }

    /// Raw pipe client that can send arbitrary byte strings (not just a `ControlRequest`).
    struct RawClient(HANDLE);

    impl RawClient {
        fn connect(pipe_name: &str) -> Self {
            use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
            let w = wide(pipe_name);
            for _ in 0..100 {
                if let Ok(h) = unsafe {
                    CreateFileW(
                        PCWSTR(w.as_ptr()),
                        (GENERIC_READ | GENERIC_WRITE).0,
                        FILE_SHARE_MODE(0),
                        None,
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        None,
                    )
                } {
                    return Self(h);
                }
                crate::sched::sleep_precise(std::time::Duration::from_millis(10));
            }
            panic!("raw pipe connect failed");
        }

        fn send(&self, bytes: &[u8]) -> Result<(), WinError> {
            let mut written = 0u32;
            unsafe { WriteFile(self.0, Some(bytes), Some(&mut written), None) }
        }

        fn recv(&self) -> Result<Vec<u8>, WinError> {
            let mut buf = [0u8; 64];
            let mut read = 0u32;
            unsafe { ReadFile(self.0, Some(&mut buf), Some(&mut read), None) }?;
            Ok(buf[..read as usize].to_vec())
        }
    }

    impl Drop for RawClient {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    #[test]
    fn malformed_wire_requests_decode_to_none_and_never_lease() {
        // Wrong magic, unknown op, out-of-range modality: rejected before any enum is formed.
        for bytes in [
            raw_bytes(0, ControlOp::AcquireLease as u8, Modality::Hand as u8),
            raw_bytes(OPTIC_MAGIC, 0, Modality::Hand as u8),
            raw_bytes(OPTIC_MAGIC, 13, Modality::Hand as u8),
            raw_bytes(OPTIC_MAGIC, 0xFF, Modality::Hand as u8),
            raw_bytes(OPTIC_MAGIC, ControlOp::AcquireLease as u8, 4),
            raw_bytes(OPTIC_MAGIC, ControlOp::AcquireLease as u8, 0xFF),
        ] {
            assert!(
                raw_decode(&bytes).is_none(),
                "bytes {bytes:?} must be rejected"
            );
        }

        let st = state("hostile_fields");
        // Structurally valid Idle acquire with garbage pid/lease fields is a no-op grant.
        let mut bytes = raw_bytes(
            OPTIC_MAGIC,
            ControlOp::AcquireLease as u8,
            Modality::Idle as u8,
        );
        bytes[8..12].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        bytes[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
        let req = raw_decode(&bytes).expect("structurally valid");
        let resp = st.handle(0, &req);
        assert_eq!(resp.status, control_status::OK);
        assert_eq!(resp.lease_id, 0);
        assert_eq!(st.active_modality(), Modality::Idle);

        // Ops that need a lease, with bogus lease ids / NaN targets / huge timestamps.
        for op in [
            ControlOp::ReleaseLease,
            ControlOp::Heartbeat,
            ControlOp::StartGazeCalibration,
            ControlOp::SubmitGazeSample,
            ControlOp::CommitGazeCalibration,
            ControlOp::ClearGazeCalibration,
            ControlOp::CommitGazeDrift,
            ControlOp::ClearGazeDrift,
            ControlOp::SubmitGazeAnchor,
        ] {
            let mut bytes = raw_bytes(OPTIC_MAGIC, op as u8, Modality::HeadEye as u8);
            bytes[6] = 0xFF; // sample_index far past MAX_SAMPLES
            bytes[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
            bytes[24..28].copy_from_slice(&f32::NAN.to_le_bytes());
            bytes[28..32].copy_from_slice(&f32::INFINITY.to_le_bytes());
            bytes[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
            let req = raw_decode(&bytes).expect("structurally valid");
            let resp = st.handle(4242, &req);
            assert_eq!(resp.status, control_status::INVALID_REQUEST, "{op:?}");
            assert_eq!(st.active_modality(), Modality::Idle);
        }
    }

    #[test]
    fn pipe_survives_truncated_oversized_and_garbage_messages() {
        let pipe_name = unique_pipe("malformed");
        let st = state("pipe_malformed");
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let st = Arc::clone(&st);
            let stop = Arc::clone(&stop);
            let name = pipe_name.clone();
            std::thread::spawn(move || {
                let _ = serve_pipe(&name, st, stop);
            })
        };

        // Truncated message: the server answers INVALID_REQUEST, then hangs up.
        let c = RawClient::connect(&pipe_name);
        c.send(&[1, 2, 3, 4, 5]).unwrap();
        let resp = c.recv().expect("truncated message gets a response");
        assert_eq!(resp.len(), RESP_SIZE);
        assert_eq!(resp[4], control_status::INVALID_REQUEST);
        drop(c);

        // Zero-length message: same rejection.
        let c = RawClient::connect(&pipe_name);
        if c.send(&[]).is_ok() {
            if let Ok(resp) = c.recv() {
                assert_eq!(resp.len(), RESP_SIZE);
                assert_eq!(resp[4], control_status::INVALID_REQUEST);
            }
        }
        drop(c);

        // Oversized message: the server drops the client without panicking.
        let c = RawClient::connect(&pipe_name);
        let big = vec![0xABu8; REQ_SIZE + 64];
        let _ = c.send(&big);
        let _ = c.recv();
        drop(c);

        // Garbage magic.
        let c = RawClient::connect(&pipe_name);
        c.send(&[0u8; REQ_SIZE]).unwrap();
        let resp = c.recv().expect("garbage magic gets a response");
        assert_eq!(resp.len(), RESP_SIZE);
        assert_eq!(resp[4], control_status::INVALID_REQUEST);
        drop(c);

        // Valid magic, unknown op.
        let c = RawClient::connect(&pipe_name);
        let bytes = raw_bytes(OPTIC_MAGIC, 0xEE, Modality::Hand as u8);
        c.send(&bytes).unwrap();
        let resp = c.recv().expect("unknown op gets a response");
        assert_eq!(resp.len(), RESP_SIZE);
        assert_eq!(resp[4], control_status::INVALID_REQUEST);
        drop(c);

        // Valid magic and op, modality outside 0..=3.
        let c = RawClient::connect(&pipe_name);
        let bytes = raw_bytes(OPTIC_MAGIC, ControlOp::AcquireLease as u8, 7);
        c.send(&bytes).unwrap();
        let resp = c.recv().expect("bad modality gets a response");
        assert_eq!(resp.len(), RESP_SIZE);
        assert_eq!(resp[4], control_status::INVALID_REQUEST);
        drop(c);

        // The server is still healthy: a legitimate client gets a lease and releases it.
        let good = PipeClient::connect(&pipe_name).expect("legit client");
        let r = good
            .call(&request(ControlOp::AcquireLease, Modality::HeadEye, 0))
            .expect("acquire after hostile traffic");
        assert_eq!(r.status, control_status::OK);
        let rel = good
            .call(&request(
                ControlOp::ReleaseLease,
                Modality::HeadEye,
                r.lease_id,
            ))
            .expect("release");
        assert_eq!(rel.status, control_status::OK);
        drop(good);
        assert_eq!(st.active_modality(), Modality::Idle);

        stop.store(true, Ordering::Relaxed);
        let _ = PipeClient::connect(&pipe_name);
        let _ = server.join();
    }

    #[test]
    fn concurrent_clients_churn_leases_without_corrupting_state() {
        let pipe_name = unique_pipe("churn");
        let st = state("pipe_churn");
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let st = Arc::clone(&st);
            let stop = Arc::clone(&stop);
            let name = pipe_name.clone();
            std::thread::spawn(move || {
                let _ = serve_pipe(&name, st, stop);
            })
        };
        let modalities = [Modality::Guard, Modality::HeadEye, Modality::Hand];
        let workers: Vec<_> = (0..6)
            .map(|i| {
                let name = pipe_name.clone();
                std::thread::spawn(move || {
                    let client = PipeClient::connect(&name).expect("connect");
                    let modality = modalities[i % 3];
                    let mut granted = 0usize;
                    for _ in 0..80 {
                        let r = client
                            .call(&request(ControlOp::AcquireLease, modality, 0))
                            .expect("acquire");
                        assert_eq!(r.magic, OPTIC_MAGIC);
                        if r.status == control_status::OK && r.lease_id != 0 {
                            granted += 1;
                            let hb = client
                                .call(&request(ControlOp::Heartbeat, modality, r.lease_id))
                                .expect("heartbeat");
                            assert!(
                                hb.status == control_status::OK
                                    || hb.status == control_status::INVALID_REQUEST
                            );
                            let q = client
                                .call(&request(ControlOp::QueryStatus, Modality::Idle, 0))
                                .expect("query");
                            assert_eq!(q.magic, OPTIC_MAGIC);
                            let rel = client
                                .call(&request(ControlOp::ReleaseLease, modality, r.lease_id))
                                .expect("release");
                            assert!(
                                rel.status == control_status::OK
                                    || rel.status == control_status::INVALID_REQUEST
                            );
                        } else {
                            assert!(
                                r.status == control_status::BUSY
                                    || r.status == control_status::YIELDED_TO_HIGHER_PRIORITY,
                                "unexpected status {}",
                                r.status
                            );
                        }
                    }
                    granted
                })
            })
            .collect();
        let mut total_granted = 0usize;
        for w in workers {
            total_granted += w.join().expect("worker thread");
        }
        assert!(total_granted >= 6, "at least one grant per client");
        assert_eq!(st.active_modality(), Modality::Idle);
        assert!(st.leased_pids().is_empty());

        stop.store(true, Ordering::Relaxed);
        let _ = PipeClient::connect(&pipe_name);
        let _ = server.join();
    }
}
