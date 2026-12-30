//! optic-host: single-instance tray host, Media Foundation capture and IPC services.
//!
//! Modes:
//!   optic-host                 run the tray host
//!   optic-host --selftest      exercise shm + pipe + publish/read without a camera
//!   optic-host --frames N      capture N frames from device 0, crop them, publish telemetry
//!   optic-host --sla N         same loop, then print the p50/p99 SLA report and gate verdict
//!   optic-host --check-models  list the ONNX files and onnxruntime.dll the ORT backend needs
//!
//! Tray mode shows an icon whose tooltip tracks the active modality; right-click gives a menu
//! with "显示状态" (balloon) and "退出 OpticBus" (sets the stop flag).

use optic_core::engine::Roi;
use optic_core::pixel::{crop_affine_nv12, Nv12Frame, TensorBuffer, TensorSpec};
use optic_host::camera_mf::{enumerate_devices, CameraSession, CapturedFrame, FrameFormat, MfGuard};
use optic_host::ipc_pipe::{serve_pipe, HostState, PipeClient};
use optic_host::ipc_shm::SharedMailbox;
use optic_host::sla::SlaReport;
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

fn nv12_frame<'a>(captured: &'a CapturedFrame<'a>, fmt: &optic_host::camera_mf::CameraFormat) -> Nv12Frame<'a> {
    let y_plane = fmt.width * fmt.height;
    Nv12Frame {
        y: captured.data,
        uv: &captured.data[y_plane..],
        width: fmt.width,
        height: fmt.height,
        y_stride: fmt.width,
        uv_stride: fmt.width,
    }
}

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

fn modality_label(modality: Modality) -> &'static str {
    match modality {
        Modality::Idle => "空闲",
        Modality::HeadEye => "HeadEye",
        Modality::Hand => "Hand",
        Modality::Guard => "Guard",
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
    state.configure_calibration(
        optic_host::calibration_store::CalibrationStore::default_path(),
        optic_host::calibration_store::device_key("", 0),
    );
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

/// `(major, minor, build, revision)` from a PE's fixed file info, when available.
fn file_version(path: &std::path::Path) -> Option<(u16, u16, u16, u16)> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    let w = wide(&path.to_string_lossy());
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), Some(&mut handle));
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(w.as_ptr()), 0, size, buf.as_mut_ptr() as *mut _).is_err() {
            return None;
        }
        let mut info: *mut core::ffi::c_void = core::ptr::null_mut();
        let mut len = 0u32;
        let root = wide("\\");
        if !VerQueryValueW(
            buf.as_ptr() as *const _,
            PCWSTR(root.as_ptr()),
            &mut info,
            &mut len,
        )
        .as_bool()
            || info.is_null()
            || len < 16
        {
            return None;
        }
        let p = info as *const u32;
        let ms = *p.add(2);
        let ls = *p.add(3);
        Some((
            (ms >> 16) as u16,
            (ms & 0xFFFF) as u16,
            (ls >> 16) as u16,
            (ls & 0xFFFF) as u16,
        ))
    }
}

fn run_check_models() -> Result<(), String> {
    let dir = std::path::PathBuf::from("models");
    println!("model directory: {}", dir.display());
    for modality in [Modality::Guard, Modality::HeadEye, Modality::Hand] {
        println!("  {:?}:", modality);
        for entry in optic_core::models::model_table(modality) {
            let path = dir.join(entry.file);
            match std::fs::metadata(&path) {
                Ok(m) => println!("    [ok]      {:40} {:>10} bytes", entry.file, m.len()),
                Err(_) => println!("    [missing] {}", entry.file),
            }
        }
    }
    let dll = "onnxruntime.dll";
    let next_to_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(dll)));
    let on_path = std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(dll)).find(|p| p.exists()));
    let found = next_to_exe
        .filter(|p| p.exists())
        .map(|p| ("next to optic-host.exe", p))
        .or_else(|| on_path.map(|p| ("on PATH", p)));
    match found {
        Some((where_, path)) => match file_version(&path) {
            Some((maj, min, build, _)) => {
                let ok = maj == 1 && min == 20;
                println!(
                    "  {dll}: {where_} — version {maj}.{min}.{build} ({})",
                    if ok {
                        "matches ort 2.0.0-rc.9"
                    } else {
                        "ort 2.0.0-rc.9 needs 1.20.x"
                    }
                );
            }
            None => println!("  {dll}: {where_} — version unreadable"),
        },
        None => println!("  {dll}: missing (place next to optic-host.exe or on PATH)"),
    }
    Ok(())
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

    // Gaze calibration round-trip over the real pipe: 5 samples -> commit -> active -> clear.
    let calib_dir = std::env::temp_dir().join(format!(
        "opticbus_selftest_calib_{}",
        std::process::id()
    ));
    let calib_path = calib_dir.join("calibration.bin");
    let _ = std::fs::remove_dir_all(&calib_dir);
    state.configure_calibration(
        Some(calib_path.clone()),
        optic_host::calibration_store::device_key("selftest", 0),
    );
    let acquired2: ControlResponse = client
        .call(&request(ControlOp::AcquireLease, Modality::HeadEye, 0))
        .map_err(|e| format!("reacquire: {e}"))?;
    if acquired2.status != control_status::OK {
        return Err("reacquire rejected".into());
    }
    let started: ControlResponse = client
        .call(&request(
            ControlOp::StartGazeCalibration,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("calib start: {e}"))?;
    if started.status != control_status::OK {
        return Err(format!("calibration start rejected: status {}", started.status));
    }
    for i in 0..5u8 {
        let gx = i as f32 * 0.05 - 0.1;
        let gy = (i % 3) as f32 * 0.04 - 0.04;
        let yaw = (i as f32 - 2.0) * 2.0;
        let mut frame = empty_telemetry();
        frame.timestamp_us = 2_000_000 + i as u64 * 16_666;
        frame.face_count = 1;
        frame.faces[0].valid = 1;
        frame.faces[0].confidence = 1.0;
        frame.faces[0].gaze_confidence = 1.0;
        frame.faces[0].gaze_raw_rad = [gx, gy];
        frame.faces[0].head_euler_deg = [yaw, 0.0, 0.0];
        state.publish(&frame, Modality::HeadEye, 0);
        let mut req = request(
            ControlOp::SubmitGazeSample,
            Modality::HeadEye,
            acquired2.lease_id,
        );
        req.sample_index = i;
        req.target_uv = [0.5 + gx + yaw * 0.002, 0.5 + gy];
        req.frame_timestamp_us = frame.timestamp_us;
        let resp: ControlResponse = client.call(&req).map_err(|e| format!("calib submit: {e}"))?;
        if resp.status != control_status::OK || resp.frame_timestamp_us != frame.timestamp_us {
            return Err(format!(
                "calibration sample {i} rejected: status {} paired {}",
                resp.status, resp.frame_timestamp_us
            ));
        }
    }
    let committed: ControlResponse = client
        .call(&request(
            ControlOp::CommitGazeCalibration,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("calib commit: {e}"))?;
    if committed.status != control_status::OK || state.active_calibration().is_none() {
        return Err(format!("calibration commit rejected: status {}", committed.status));
    }
    let cleared: ControlResponse = client
        .call(&request(
            ControlOp::ClearGazeCalibration,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("calib clear: {e}"))?;
    if cleared.status != control_status::OK || state.active_calibration().is_some() {
        return Err(format!("calibration clear rejected: status {}", cleared.status));
    }
    let _ = client.call(&request(
        ControlOp::ReleaseLease,
        Modality::HeadEye,
        acquired2.lease_id,
    ));
    let _ = std::fs::remove_dir_all(&calib_dir);
    println!("calibration selftest ok: 5 samples paired, committed, persisted and cleared");
    Ok(())
}

fn run_capture(frames: usize, sla: bool) -> Result<(), String> {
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
    let mut interval_us = Vec::with_capacity(frames);
    let started = Instant::now();
    let mut last_dequeue: Option<Instant> = None;

    let mut seen = 0usize;
    while seen < frames {
        let Some(captured) = session.read_frame().map_err(|e| format!("read: {e}"))? else {
            continue;
        };
        let dequeue = Instant::now();
        if let Some(prev) = last_dequeue {
            interval_us.push(dequeue.duration_since(prev).as_micros() as u64);
        }
        last_dequeue = Some(dequeue);

        let t0 = Instant::now();
        if captured.format == FrameFormat::Nv12 && captured.data.len() >= fmt.width * fmt.height * 3 / 2 {
            let nv12 = nv12_frame(&captured, &fmt);
            crop_affine_nv12(&nv12, &inv, &spec, tensor.as_mut_slice())
                .map_err(|e| format!("crop: {e}"))?;
        }
        crop_us.push(t0.elapsed().as_micros() as u64);

        let mut frame = empty_telemetry();
        frame.timestamp_us = started.elapsed().as_micros() as u64;
        frame.e2e_latency_us = dequeue.elapsed().as_micros() as u32;
        frame.faces[0].confidence = 0.0;
        state.publish(&frame, Modality::HeadEye, 0);
        e2e_us.push(dequeue.elapsed().as_micros() as u64);
        seen += 1;
    }

    let _ = client.call(&request(
        ControlOp::ReleaseLease,
        Modality::HeadEye,
        acquired.lease_id,
    ));
    if sla {
        let report = SlaReport::new(&crop_us, &e2e_us, &interval_us);
        print!("{}", report.format());
        if !report.gates_ok() {
            return Err("SLA gate failed".into());
        }
    } else {
        crop_us.sort_unstable();
        let mean = crop_us.iter().sum::<u64>() as f64 / crop_us.len() as f64;
        println!(
            "captured {seen} frames: crop mean {:.1} us p50 {} us p99 {} us",
            mean,
            crop_us[crop_us.len() / 2],
            crop_us[(crop_us.len() * 99) / 100]
        );
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--check-models") {
        match run_check_models() {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("model check failed: {e}");
                std::process::exit(1);
            }
        }
    }
    if args.iter().any(|a| a == "--selftest") {
        match run_selftest() {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("selftest failed: {e}");
                std::process::exit(1);
            }
        }
    }
    let capture_mode = args
        .iter()
        .position(|a| a == "--frames")
        .map(|pos| (pos, false))
        .or_else(|| args.iter().position(|a| a == "--sla").map(|pos| (pos, true)));
    if let Some((pos, sla)) = capture_mode {
        let n = args
            .get(pos + 1)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(if sla { 120 } else { 60 });
        match run_capture(n, sla) {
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
    let tray = optic_host::tray::TrayIcon::start(Arc::clone(&stop), "OpticBus — 空闲").ok();
    let mut last_modality = Modality::Idle;

    let mut mf: Option<MfGuard> = None;
    let mut session: Option<CameraSession> = None;
    let mut tensor = TensorBuffer::new(TensorSpec::face_landmarker_256().len());
    let spec = TensorSpec::face_landmarker_256();
    let started = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let modality = state.active_modality();
        if modality != last_modality {
            last_modality = modality;
            if let Some(tray) = tray.as_ref() {
                tray.set_tooltip(&format!("OpticBus — {}", modality_label(modality)));
            }
        }
        let capture_allowed = policy
            .lock()
            .map(|p| p.should_capture())
            .unwrap_or(true);
        if modality == Modality::Idle || !capture_allowed {
            session = None;
            mf = None;
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if session.is_none() {
            if mf.is_none() {
                mf = MfGuard::start().ok();
            }
            match CameraSession::open(0) {
                Ok(s) => {
                    if let Some(dev) = enumerate_devices().ok().and_then(|d| d.into_iter().next()) {
                        state.set_calibration_key(optic_host::calibration_store::device_key(
                            &dev.name,
                            optic_host::display::primary_monitor_hash(),
                        ));
                    }
                    session = Some(s);
                }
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
                let dequeue = Instant::now();
                if captured.format == FrameFormat::Nv12
                    && captured.data.len() >= fmt.width * fmt.height * 3 / 2
                {
                    let nv12 = nv12_frame(&captured, &fmt);
                    let roi = Roi::new(fmt.width as f32 * 0.5, fmt.height as f32 * 0.5, 360.0, 360.0);
                    let inv = roi.inverse_affine(spec.width, spec.height);
                    let _ = crop_affine_nv12(&nv12, &inv, &spec, tensor.as_mut_slice());
                }
                let mut frame = empty_telemetry();
                frame.timestamp_us = started.elapsed().as_micros() as u64;
                frame.e2e_latency_us = dequeue.elapsed().as_micros() as u32;
                state.publish(&frame, modality, 0);
            }
            Ok(None) => {}
            Err(_) => {
                session = None;
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    if let Some(tray) = tray {
        tray.stop();
    }
    if let Some(notifier) = notifier {
        notifier.stop();
    }
}
