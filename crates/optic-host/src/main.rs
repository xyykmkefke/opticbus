//! optic-host: single-instance tray host, Media Foundation capture and IPC services.
//!
//! Modes:
//!   optic-host                 run the tray host
//!   optic-host --selftest      exercise shm + pipe + publish/read without a camera
//!   optic-host --frames N      capture N frames from device 0, crop them, publish telemetry

use optic_core::engine::Roi;
use optic_core::pixel::{crop_affine_nv12, Nv12Frame, TensorBuffer, TensorSpec};
use optic_host::camera_mf::{enumerate_devices, CameraSession, FrameFormat, MfGuard};
use optic_host::ipc_pipe::{serve_pipe, HostState, PipeClient};
use optic_host::ipc_shm::SharedMailbox;
use optic_protocol::{
    control_status, ControlOp, ControlRequest, ControlResponse, FaceTelemetry, HandTelemetry,
    Modality, VisionTelemetry, HOST_MUTEX_NAME, OPTIC_MAGIC, PIPE_NAME, SHM_NAME,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    if v.last() != Some(&0) {
        v.push(0);
    }
    v
}

struct SingleInstance {
    handle: HANDLE,
}

impl SingleInstance {
    fn acquire(name: &str) -> Option<Self> {
        let w = wide(name);
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(w.as_ptr())) }.ok()?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }
        Some(Self { handle })
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

fn empty_telemetry() -> VisionTelemetry {
    VisionTelemetry {
        timestamp_us: 0,
        e2e_latency_us: 0,
        face_count: 0,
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

fn start_services() -> Result<(Arc<HostState>, Arc<AtomicBool>), String> {
    let mailbox = SharedMailbox::create(SHM_NAME).map_err(|e| format!("shm: {e}"))?;
    let state = Arc::new(HostState::new(mailbox, 2_000_000));
    let stop = Arc::new(AtomicBool::new(false));
    let st = Arc::clone(&state);
    let sp = Arc::clone(&stop);
    let pipe_name = PIPE_NAME.trim_end_matches('\0').to_string();
    std::thread::spawn(move || {
        if let Err(e) = serve_pipe(&pipe_name, st, sp) {
            eprintln!("pipe server stopped: {e}");
        }
    });
    let _watcher = optic_host::ipc_pipe::spawn_crash_watcher(Arc::clone(&state), Arc::clone(&stop));
    Ok((state, stop))
}

fn run_selftest() -> Result<(), String> {
    let (state, _stop) = start_services()?;
    let client = PipeClient::connect(PIPE_NAME.trim_end_matches('\0'))
        .map_err(|e| format!("pipe connect: {e}"))?;
    let acquired: ControlResponse = client
        .call(&request(ControlOp::AcquireLease, Modality::HeadEye, 0))
        .map_err(|e| format!("acquire: {e}"))?;
    if acquired.status != control_status::OK {
        return Err(format!("acquire rejected: status {}", acquired.status));
    }

    let mut frame = empty_telemetry();
    frame.timestamp_us = 1_000_000;
    frame.e2e_latency_us = 250;
    frame.face_count = 1;
    frame.faces[0].valid = 1;
    frame.faces[0].eye_center_filtered_mm = [12.5, -3.25, 601.0];
    state.publish(&frame, Modality::HeadEye, 0);

    let reader = SharedMailbox::open(SHM_NAME).map_err(|e| format!("shm open: {e}"))?;
    let got = reader.read_latest().ok_or("no telemetry frame readable")?;
    if got.timestamp_us != frame.timestamp_us || got.face_count != 1 {
        return Err("telemetry mismatch".into());
    }

    let released = client
        .call(&request(
            ControlOp::ReleaseLease,
            Modality::HeadEye,
            acquired.lease_id,
        ))
        .map_err(|e| format!("release: {e}"))?;
    if released.status != control_status::OK || released.active_modality != Modality::Idle {
        return Err("release did not return to Idle".into());
    }
    println!("selftest ok: lease acquire/publish/read/release");
    Ok(())
}

fn run_capture(frames: usize) -> Result<(), String> {
    let _mf = MfGuard::start().map_err(|e| format!("mf start: {e}"))?;
    let devices = enumerate_devices().map_err(|e| format!("enumerate: {e}"))?;
    println!("video devices: {}", devices.len());
    for d in &devices {
        println!("  [{}] {}", d.index, d.name);
    }
    let (state, _stop) = start_services()?;
    let client = PipeClient::connect(PIPE_NAME.trim_end_matches('\0'))
        .map_err(|e| format!("pipe connect: {e}"))?;
    let acquired = client
        .call(&request(ControlOp::AcquireLease, Modality::HeadEye, 0))
        .map_err(|e| format!("acquire: {e}"))?;
    if acquired.status != control_status::OK {
        return Err(format!("acquire rejected: {}", acquired.status));
    }

    let mut session = CameraSession::open(0).map_err(|e| format!("open camera: {e}"))?;
    let fmt = session.format();
    println!(
        "negotiated {}x{} @{}fps ({}) exposure={:?}",
        fmt.width,
        fmt.height,
        fmt.fps,
        fmt.device_subtype,
        session.exposure()
    );

    let spec = TensorSpec::face_landmarker_256();
    let mut tensor = TensorBuffer::new(spec.len());
    let roi = Roi::new(fmt.width as f32 * 0.5, fmt.height as f32 * 0.5, 360.0, 360.0);
    let inv = roi.inverse_affine(spec.width, spec.height);
    let mut crop_us = Vec::with_capacity(frames);
    let mut e2e_us = Vec::with_capacity(frames);
    let started = Instant::now();

    let mut seen = 0usize;
    while seen < frames {
        let Some(captured) = session.read_frame().map_err(|e| format!("read: {e}"))? else {
            continue;
        };
        let t0 = Instant::now();
        if captured.format == FrameFormat::Nv12 && captured.data.len() >= fmt.width * fmt.height * 3 / 2 {
            let y = &captured.data[..fmt.width * fmt.height];
            let uv = &captured.data[fmt.width * fmt.height..];
            let nv12 = Nv12Frame {
                y,
                uv,
                width: fmt.width,
                height: fmt.height,
                y_stride: fmt.width,
                uv_stride: fmt.width,
            };
            crop_affine_nv12(&nv12, &inv, &spec, tensor.as_mut_slice())
                .map_err(|e| format!("crop: {e}"))?;
        }
        let crop_elapsed = t0.elapsed().as_micros() as u64;
        crop_us.push(crop_elapsed);

        let mut frame = empty_telemetry();
        frame.timestamp_us = started.elapsed().as_micros() as u64;
        frame.e2e_latency_us = started.elapsed().as_micros() as u32;
        frame.faces[0].confidence = 0.0;
        e2e_us.push(frame.e2e_latency_us as u64);
        state.publish(&frame, Modality::HeadEye, 0);
        seen += 1;
    }

    let _ = client.call(&request(
        ControlOp::ReleaseLease,
        Modality::HeadEye,
        acquired.lease_id,
    ));
    crop_us.sort_unstable();
    let mean = crop_us.iter().sum::<u64>() as f64 / crop_us.len() as f64;
    println!(
        "captured {seen} frames: crop mean {:.1} us p50 {} us p99 {} us",
        mean,
        crop_us[crop_us.len() / 2],
        crop_us[(crop_us.len() * 99) / 100]
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        match run_selftest() {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("selftest failed: {e}");
                std::process::exit(1);
            }
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--frames") {
        let n = args
            .get(pos + 1)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(60);
        match run_capture(n) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("capture failed: {e}");
                std::process::exit(1);
            }
        }
    }

    let Some(_single) = SingleInstance::acquire(HOST_MUTEX_NAME.trim_end_matches('\0')) else {
        eprintln!("optic-host is already running");
        std::process::exit(0);
    };
    let (state, stop) = match start_services() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to start services: {e}");
            std::process::exit(1);
        }
    };

    let policy = Arc::new(std::sync::Mutex::new(optic_host::power::PowerPolicy::new()));
    let notifier = optic_host::power_notify::PowerNotifier::start(Arc::clone(&policy)).ok();

    let mut mf = MfGuard::start().ok();
    let mut session: Option<CameraSession> = None;
    let mut tensor = TensorBuffer::new(TensorSpec::face_landmarker_256().len());
    let spec = TensorSpec::face_landmarker_256();
    let started = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let modality = state.active_modality();
        let capture_allowed = policy
            .lock()
            .map(|p| p.should_capture())
            .unwrap_or(true);
        if modality == Modality::Idle || !capture_allowed {
            session = None;
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if session.is_none() {
            match CameraSession::open(0) {
                Ok(s) => session = Some(s),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
            }
        }
        let Some(s) = session.as_mut() else {
            continue;
        };
        let fmt = s.format();
        match s.read_frame() {
            Ok(Some(captured)) => {
                if captured.format == FrameFormat::Nv12
                    && captured.data.len() >= fmt.width * fmt.height * 3 / 2
                {
                    let nv12 = Nv12Frame {
                        y: &captured.data[..fmt.width * fmt.height],
                        uv: &captured.data[fmt.width * fmt.height..],
                        width: fmt.width,
                        height: fmt.height,
                        y_stride: fmt.width,
                        uv_stride: fmt.width,
                    };
                    let roi = Roi::new(fmt.width as f32 * 0.5, fmt.height as f32 * 0.5, 360.0, 360.0);
                    let inv = roi.inverse_affine(spec.width, spec.height);
                    let _ = crop_affine_nv12(&nv12, &inv, &spec, tensor.as_mut_slice());
                }
                let mut frame = empty_telemetry();
                frame.timestamp_us = started.elapsed().as_micros() as u64;
                frame.e2e_latency_us = started.elapsed().as_micros() as u32;
                state.publish(&frame, modality, 0);
            }
            Ok(None) => {}
            Err(_) => {
                session = None;
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        let _ = mf.take();
    }
    if let Some(notifier) = notifier {
        notifier.stop();
    }
}
