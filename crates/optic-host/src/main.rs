//! optic-host: single-instance tray host, Media Foundation capture and IPC services.
//!
//! Modes:
//!   optic-host                 run the tray host
//!   optic-host --selftest      exercise shm + pipe + publish/read without a camera
//!   optic-host --frames N [--modality head|guard|hand]  capture N frames from device 0, run the pipeline
//!   optic-host --sla N [--modality head|guard|hand]     same loop, then print the p50/p99 SLA report
//!   optic-host --check-models  list the ONNX files and onnxruntime.dll the ORT backend needs
//!   optic-host --probe-models [N]  load every model through ORT and time N single-frame runs
//!   optic-host --nv12 PATH W H [N] run the pipeline on a raw NV12 file (no camera)
//!   optic-host --yuy2 PATH W H [N] same on a packed YUY2 file (no camera)
//!   optic-host --status        query the running host (pipe QueryStatus + shared mailbox)
//!   optic-host --status --json same, as one line of JSON for scripts
//!
//! Tray mode shows an icon whose tooltip tracks the active modality; right-click gives a menu
//! with "显示状态" (balloon) and "退出 OpticBus" (sets the stop flag).

use optic_core::pixel::{FrameRef, Nv12Frame, Yuy2Frame};
use optic_host::camera_mf::{
    enumerate_devices, enumerate_formats, CameraSession, CapturedFrame, FrameFormat, MfGuard,
};
use optic_host::ipc_pipe::{serve_pipe, HostState, PipeClient};
use optic_host::ipc_shm::SharedMailbox;
use optic_host::pipeline::{camera_model, empty_telemetry as zero_telemetry, VisionPipeline};
use optic_host::sla::{SlaCounts, SlaReport, LONG_GAP_US};
use optic_protocol::{
    control_status, ControlOp, ControlRequest, ControlResponse, FaceTelemetry, Modality,
    VisionTelemetry, HOST_MUTEX_NAME, OPTIC_MAGIC, PIPE_NAME, SHM_NAME,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;

/// Combine the calibration/drift status flags with the per-frame blink-gate bit. `LID_CLOSED`
/// lets clients tell a blink-gated frame (valid face, no gaze) from an iris failure.
fn combine_frame_flags(base: u8, lid_closed: bool) -> u8 {
    if lid_closed {
        base | optic_protocol::status_flags::LID_CLOSED
    } else {
        base & !optic_protocol::status_flags::LID_CLOSED
    }
}

fn frame_flags(state: &HostState, frame: &VisionTelemetry, lid_closed: bool) -> u8 {
    combine_frame_flags(state.gaze_flags(Some(frame)), lid_closed)
}

fn captured_frame<'a>(
    captured: &'a CapturedFrame<'a>,
    fmt: &optic_host::camera_mf::CameraFormat,
) -> Option<FrameRef<'a>> {
    match captured.format {
        FrameFormat::Nv12 => {
            let y_plane = fmt.width * fmt.height;
            if captured.data.len() < y_plane + y_plane / 2 {
                return None;
            }
            Some(FrameRef::Nv12(Nv12Frame {
                y: captured.data,
                uv: &captured.data[y_plane..],
                width: fmt.width,
                height: fmt.height,
                y_stride: fmt.width,
                uv_stride: fmt.width,
            }))
        }
        FrameFormat::Yuy2 => {
            let stride = fmt.width * 2;
            if captured.data.len() < stride * fmt.height {
                return None;
            }
            Some(FrameRef::Yuy2(Yuy2Frame {
                data: captured.data,
                width: fmt.width,
                height: fmt.height,
                stride,
            }))
        }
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
    zero_telemetry(0)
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

fn run_probe_models(iterations: usize) -> Result<(), String> {
    use optic_core::engine::InferenceBackend;
    use optic_core::ort_backend::{OrtBackend, OrtConfig};
    use optic_core::pixel::TensorLayout;
    let mut backend = OrtBackend::new(OrtConfig::default());
    for modality in [Modality::Guard, Modality::HeadEye, Modality::Hand] {
        println!("{modality:?}:");
        let mut models = match backend.create_session(modality) {
            Ok(m) => m,
            Err(e) => {
                println!("  unavailable: {e}");
                continue;
            }
        };
        for model in &mut models {
            println!(
                "  {} input `{}` dims {:?} outputs {:?}",
                model.file, model.input_name, model.input_dims, model.output_names
            );
            let (shape, len) = match model.input_spec {
                Some(spec) => {
                    println!(
                        "    spec {:?} {}x{} {:?} unit_range={}",
                        spec.layout, spec.width, spec.height, spec.order, spec.unit_range
                    );
                    let shape = match spec.layout {
                        TensorLayout::Nchw => vec![1, 3, spec.height as i64, spec.width as i64],
                        TensorLayout::Nhwc => vec![1, spec.height as i64, spec.width as i64, 3],
                    };
                    (shape, spec.len())
                }
                None => {
                    let dims: Vec<i64> = model
                        .input_dims
                        .iter()
                        .map(|d| if *d > 0 { *d } else { 1 })
                        .collect();
                    let len: usize = dims.iter().map(|d| *d as usize).product();
                    (dims, len)
                }
            };
            let input = vec![0.5f32; len];
            for _ in 0..3 {
                model
                    .run(&shape, &input)
                    .map_err(|e| format!("{}: {e}", model.file))?;
            }
            let mut samples = Vec::with_capacity(iterations);
            for i in 0..iterations {
                let t = Instant::now();
                let out = model
                    .run(&shape, &input)
                    .map_err(|e| format!("{}: {e}", model.file))?;
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
                if i == 0 {
                    for o in &out {
                        println!(
                            "    output `{}` dims {:?} ({} floats)",
                            o.name,
                            o.dims,
                            o.data.len()
                        );
                    }
                }
            }
            samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = samples.len();
            let mean = samples.iter().sum::<f64>() / n as f64;
            println!(
                "    latency mean {:.2} ms  p50 {:.2} ms  p99 {:.2} ms  ({} runs)",
                mean,
                samples[n / 2],
                samples[(n * 99) / 100],
                n
            );
        }
    }
    Ok(())
}

fn run_check_models() -> Result<(), String> {
    let dir = optic_core::models::default_model_dir();
    println!("model directory: {}", dir.display());
    for modality in [Modality::Guard, Modality::HeadEye, Modality::Hand] {
        println!("  {:?}:", modality);
        for entry in optic_core::models::model_table(modality) {
            let path = optic_core::models::model_path(&dir, entry.file);
            let shown = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(entry.file);
            match std::fs::metadata(&path) {
                Ok(m) => println!("    [ok]      {:40} {:>10} bytes", shown, m.len()),
                Err(_) => println!("    [missing] {}", entry.file),
            }
        }
    }
    let mesh_default = optic_core::models::face_model_is_mesh192();
    let mesh_mode = if mesh_default {
        "active"
    } else {
        "optional fallback, OPTIC_FACE_MODEL=mesh192"
    };
    let legacy_mode = if mesh_default {
        "optional fallback, OPTIC_FACE_MODEL=v2"
    } else {
        "active"
    };
    for (file, mode) in [
        (optic_core::models::FACE_MESH_192, mesh_mode),
        (optic_core::models::FACE_LANDMARKER, legacy_mode),
    ] {
        let path = optic_core::models::model_path(&dir, file);
        let shown = path.file_name().and_then(|n| n.to_str()).unwrap_or(file);
        match std::fs::metadata(&path) {
            Ok(meta) => println!("  {:40} {:>10} bytes ({mode})", shown, meta.len()),
            Err(_) => println!("  {} missing ({mode})", file),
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
                let ok = maj == 1 && min == 22;
                println!(
                    "  {dll}: {where_} — version {maj}.{min}.{build} ({})",
                    if ok {
                        "matches ort 2.0.0-rc.10"
                    } else {
                        "ort 2.0.0-rc.10 needs 1.22.x"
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
    let base_pts = [
        (-0.25f32, 0.2f32, -4.0f32, [0.15f32, 0.2f32]),
        (0.25, 0.2, -2.0, [0.85, 0.2]),
        (0.0, 0.0, 0.0, [0.5, 0.5]),
        (-0.25, -0.2, 2.0, [0.15, 0.8]),
        (0.25, -0.2, 4.0, [0.85, 0.8]),
    ];
    for (i, (gx, gy, yaw, target)) in base_pts.iter().enumerate() {
        let (gx, gy, yaw) = (*gx, *gy, *yaw);
        let i = i as u8;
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
        req.target_uv = [target[0] + yaw * 0.002, target[1]];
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
    if state.active_meta().is_none() {
        return Err("calibration commit did not record the reference posture".into());
    }
    // Session drift correction: 5 stretched targets over the active calibration.
    let started_drift: ControlResponse = client
        .call(&request(
            ControlOp::StartGazeCalibration,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("drift start: {e}"))?;
    if started_drift.status != control_status::OK {
        return Err("drift session start rejected".into());
    }
    let drift_pts = [
        (-0.2f32, 0.2f32, [0.1f32, 0.1f32]),
        (0.2, 0.2, [0.9, 0.1]),
        (0.0, 0.0, [0.5, 0.5]),
        (-0.2, -0.2, [0.1, 0.9]),
        (0.2, -0.2, [0.9, 0.9]),
    ];
    for (i, (gx, gy, target)) in drift_pts.iter().enumerate() {
        let mut frame = empty_telemetry();
        frame.timestamp_us = 3_000_000 + i as u64 * 16_666;
        frame.face_count = 1;
        frame.faces[0].valid = 1;
        frame.faces[0].confidence = 1.0;
        frame.faces[0].gaze_confidence = 1.0;
        frame.faces[0].gaze_raw_rad = [*gx, *gy];
        state.publish(&frame, Modality::HeadEye, 0);
        let mut req = request(
            ControlOp::SubmitGazeSample,
            Modality::HeadEye,
            acquired2.lease_id,
        );
        req.sample_index = i as u8;
        req.target_uv = *target;
        req.frame_timestamp_us = frame.timestamp_us;
        let resp: ControlResponse = client.call(&req).map_err(|e| format!("drift submit: {e}"))?;
        if resp.status != control_status::OK {
            return Err(format!("drift sample {i} rejected: status {}", resp.status));
        }
    }
    let committed_drift: ControlResponse = client
        .call(&request(
            ControlOp::CommitGazeDrift,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("drift commit: {e}"))?;
    if committed_drift.status != control_status::OK || state.active_drift().is_identity() {
        return Err(format!("drift commit rejected: status {}", committed_drift.status));
    }
    if state.active_calibration().is_none() {
        return Err("drift commit dropped the base calibration".into());
    }
    let drift_file = calib_dir.join("drift.bin");
    if !drift_file.is_file() {
        return Err("drift commit did not persist the session drift".into());
    }
    let cleared_drift: ControlResponse = client
        .call(&request(
            ControlOp::ClearGazeDrift,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("drift clear: {e}"))?;
    if cleared_drift.status != control_status::OK || !state.active_drift().is_identity() {
        return Err(format!("drift clear rejected: status {}", cleared_drift.status));
    }
    if drift_file.exists() {
        return Err("drift clear left the persisted drift behind".into());
    }
    // Online click anchors: 8 confident frames refresh the drift without a calibration session;
    // 4 more hit the save cadence so the newest drift is what drift.bin holds.
    let calib = state
        .active_calibration()
        .ok_or("anchor test: calibration disappeared")?;
    let anchor_pts = [
        (-0.25f32, -0.2f32),
        (0.0, -0.2),
        (0.25, -0.2),
        (-0.25, 0.0),
        (0.0, 0.0),
        (0.25, 0.0),
        (-0.25, 0.2),
        (0.0, 0.2),
        (0.25, 0.2),
    ];
    for i in 0..12usize {
        let (gx, gy) = anchor_pts[i % anchor_pts.len()];
        let mut frame = empty_telemetry();
        frame.timestamp_us = 4_000_000 + i as u64 * 16_666;
        frame.face_count = 1;
        frame.faces[0].valid = 1;
        frame.faces[0].confidence = 1.0;
        frame.faces[0].gaze_confidence = 1.0;
        frame.faces[0].gaze_raw_rad = [gx, gy];
        state.publish(&frame, Modality::HeadEye, 0);
        let p = calib.predict_unclamped([gx, gy], [0.0; 3], [0.0; 5]);
        let mut req = request(
            ControlOp::SubmitGazeAnchor,
            Modality::HeadEye,
            acquired2.lease_id,
        );
        req.target_uv = [(0.9 * p[0] + 0.05).clamp(0.0, 1.0), (1.1 * p[1] - 0.05).clamp(0.0, 1.0)];
        req.frame_timestamp_us = frame.timestamp_us;
        let resp: ControlResponse = client.call(&req).map_err(|e| format!("anchor: {e}"))?;
        if resp.status != control_status::OK || resp.frame_timestamp_us != frame.timestamp_us {
            return Err(format!("gaze anchor {i} rejected: status {}", resp.status));
        }
    }
    if state.active_drift().is_identity() || !drift_file.is_file() {
        return Err("online anchors did not refresh and persist the drift".into());
    }
    // Reloading the store/key (same path a restarted host uses) must restore drift.bin.
    let persisted_drift = state.active_drift();
    state.configure_calibration(
        Some(calib_path.clone()),
        optic_host::calibration_store::device_key("selftest", 0),
    );
    if state.active_drift() != persisted_drift || state.active_drift().is_identity() {
        return Err("persisted drift did not survive a calibration reload".into());
    }
    let cleared_anchor_drift: ControlResponse = client
        .call(&request(
            ControlOp::ClearGazeDrift,
            Modality::HeadEye,
            acquired2.lease_id,
        ))
        .map_err(|e| format!("anchor drift clear: {e}"))?;
    if cleared_anchor_drift.status != control_status::OK
        || !state.active_drift().is_identity()
        || drift_file.exists()
    {
        return Err("anchor drift clear failed".into());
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
    println!(
        "calibration selftest ok: 5 samples paired, committed, persisted, drift-corrected, anchored and cleared"
    );
    Ok(())
}

fn run_camera_formats(device_index: usize) -> Result<(), String> {
    let _mf = MfGuard::start().map_err(|e| format!("mf start: {e}"))?;
    let devices = enumerate_devices().map_err(|e| format!("enumerate: {e}"))?;
    println!("video devices: {}", devices.len());
    for d in &devices {
        println!("  [{}] {}", d.index, d.name);
    }
    if devices.is_empty() {
        return Err("no video capture device found".into());
    }
    let index = device_index.min(devices.len() - 1);
    println!("native formats for device {index}:");
    let formats = enumerate_formats(index).map_err(|e| format!("enumerate formats: {e}"))?;
    for f in &formats {
        println!("  {}", f.describe());
    }
    println!("total native formats: {}", formats.len());
    Ok(())
}

fn run_capture(frames: usize, sla: bool, modality: Modality) -> Result<(), String> {
    let _mf = MfGuard::start().map_err(|e| format!("mf start: {e}"))?;
    let devices = enumerate_devices().map_err(|e| format!("enumerate: {e}"))?;
    println!("video devices: {}", devices.len());
    for d in &devices {
        println!("  [{}] {}", d.index, d.name);
    }
    if let Some((ac, dc)) = optic_host::power::usb_selective_suspend() {
        if ac != 0 || dc != 0 {
            println!(
                "note: USB selective suspend is enabled (AC={ac}, DC={dc}); if capture stalls appear, disable it in Power Options"
            );
        }
    }
    let (state, _stop) = start_services()?;
    let client = PipeClient::connect(PIPE_NAME.trim_end_matches('\0'))
        .map_err(|e| format!("pipe connect: {e}"))?;
    let acquired = client
        .call(&request(ControlOp::AcquireLease, modality, 0))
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

    let mut pipeline = VisionPipeline::new(camera_model(fmt.width, fmt.height));
    if !pipeline.set_modality(modality) {
        return Err(format!(
            "models unavailable: {}",
            pipeline.last_error.as_deref().unwrap_or("unknown")
        ));
    }
    let mut crop_us = Vec::with_capacity(frames);
    let mut e2e_us = Vec::with_capacity(frames);
    let mut interval_us = Vec::with_capacity(frames);
    let started = Instant::now();
    let mut last_dequeue: Option<Instant> = None;
    let mut detects = 0usize;
    let mut landmarks = 0usize;
    let mut valid_frames = 0usize;
    let mut gated_frames = 0usize;
    let mut invalid_frames = 0usize;
    let mut iris_fail_frames = 0usize;
    let mut long_gaps = 0usize;
    let mut last_face: Option<FaceTelemetry> = None;
    let mut last_hand: Option<optic_protocol::HandTelemetry> = None;

    let mut seen = 0usize;
    while seen < frames {
        let Some(captured) = session.read_frame().map_err(|e| format!("read: {e}"))? else {
            continue;
        };
        let dequeue = Instant::now();
        if let Some(prev) = last_dequeue {
            let gap = dequeue.duration_since(prev).as_micros() as u64;
            if gap > LONG_GAP_US {
                long_gaps += 1;
            }
            interval_us.push(gap);
        }
        last_dequeue = Some(dequeue);

        let ts_us = started.elapsed().as_micros() as u64;
        let mut frame = zero_telemetry(ts_us);
        if let Some(pix) = captured_frame(&captured, &fmt) {
            let mapping = state.active_mapping();
            frame = pipeline.process(&pix, modality, ts_us, mapping.as_ref());
            crop_us.push(pipeline.last_crop_us);
            match pipeline.last_action {
                "detect" => detects += 1,
                "landmark" => landmarks += 1,
                _ => {}
            }
            if frame.faces[0].valid != 0 || frame.hands[0].valid != 0 {
                valid_frames += 1;
            } else {
                invalid_frames += 1;
            }
            if pipeline.last_lid_closed {
                gated_frames += 1;
            }
            if pipeline.last_iris_failed {
                iris_fail_frames += 1;
            }
            if frame.faces[0].valid != 0 {
                last_face = Some(frame.faces[0]);
            }
            if frame.hands[0].valid != 0 {
                last_hand = Some(frame.hands[0]);
            }
        } else {
            crop_us.push(0);
        }
        frame.e2e_latency_us = dequeue.elapsed().as_micros() as u32;
        let flags = frame_flags(&state, &frame, pipeline.last_lid_closed);
        state.publish(&frame, modality, flags);
        e2e_us.push(dequeue.elapsed().as_micros() as u64);
        if seen + 1 == frames {
            if let Ok(path) = std::env::var("OPTIC_DUMP_NV12") {
                let _ = std::fs::write(path, &captured.data[..fmt.width * fmt.height * 3 / 2]);
            }
        }
        seen += 1;
    }

    let _ = client.call(&request(
        ControlOp::ReleaseLease,
        modality,
        acquired.lease_id,
    ));
    println!(
        "pipeline ({modality:?}): {detects} detect / {landmarks} landmark frames, valid telemetry on {valid_frames}/{seen}"
    );
    if let Some(face) = last_face {
        let bs_max = face
            .blendshapes
            .iter()
            .cloned()
            .fold(0.0f32, f32::max);
        println!(
            "last face: conf {:.3} eye_raw_mm [{:.1}, {:.1}, {:.1}] eye_filtered_mm [{:.1}, {:.1}, {:.1}]",
            face.confidence,
            face.eye_center_raw_mm[0],
            face.eye_center_raw_mm[1],
            face.eye_center_raw_mm[2],
            face.eye_center_filtered_mm[0],
            face.eye_center_filtered_mm[1],
            face.eye_center_filtered_mm[2]
        );
        println!(
            "           euler_deg [{:.1}, {:.1}, {:.1}] gaze_rad [{:.3}, {:.3}] uv [{:.3}, {:.3}] blendshape_max {:.3}",
            face.head_euler_deg[0],
            face.head_euler_deg[1],
            face.head_euler_deg[2],
            face.gaze_raw_rad[0],
            face.gaze_raw_rad[1],
            face.gaze_screen_uv[0],
            face.gaze_screen_uv[1],
            bs_max
        );
    }
    if let Some(hand) = last_hand {
        println!(
            "last hand: right {} conf {:.3} handedness_score {:.3} wrist_rel_mm [{:.1}, {:.1}, {:.1}]",
            hand.is_right_hand,
            hand.confidence,
            pipeline.last_hand_handedness(),
            hand.joints_3d[0][0] * 1000.0,
            hand.joints_3d[0][1] * 1000.0,
            hand.joints_3d[0][2] * 1000.0
        );
    }
    if sla {
        let counts = SlaCounts {
            valid: valid_frames,
            gated: gated_frames,
            invalid: invalid_frames,
            detect: detects,
            landmark: landmarks,
            iris_fail: iris_fail_frames,
            long_gaps,
        };
        let report = SlaReport::new_with_counts(&crop_us, &e2e_us, &interval_us, counts);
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

/// `--modality hand|guard|head` (default `head`).
fn parse_modality(args: &[String]) -> Modality {
    match args.iter().position(|a| a == "--modality").and_then(|p| args.get(p + 1)) {
        Some(m) if m == "hand" => Modality::Hand,
        Some(m) if m == "guard" => Modality::Guard,
        _ => Modality::HeadEye,
    }
}

/// `--status`: query the running host over the control pipe and the shared mailbox.
///
/// Exit code 0 when a host answered, 1 when no host is running or the pipe/shm failed.
fn run_status(json: bool) -> i32 {
    use optic_protocol::status_flags;
    let pipe_name = PIPE_NAME.trim_end_matches('\0');
    let client = match PipeClient::connect(pipe_name) {
        Ok(c) => c,
        Err(_) => {
            if json {
                println!("{}", status_json_unavailable(None));
            } else {
                println!("optic-host: not running (no control pipe {pipe_name})");
            }
            return 1;
        }
    };
    let req = ControlRequest {
        magic: OPTIC_MAGIC,
        op: ControlOp::QueryStatus,
        modality: Modality::Idle,
        sample_index: 0,
        _pad: 0,
        client_pid: 0,
        lease_id: 0,
        target_uv: [0.0; 2],
        frame_timestamp_us: 0,
    };
    let resp = match client.call(&req) {
        Ok(r) => r,
        Err(e) => {
            if json {
                println!(
                    "{}",
                    status_json_unavailable(Some(&format!("pipe error: {e}")))
                );
            } else {
                println!("optic-host: pipe error: {e}");
            }
            return 1;
        }
    };
    let stats_req = ControlRequest {
        magic: OPTIC_MAGIC,
        op: ControlOp::QueryGazeStats,
        modality: Modality::Idle,
        sample_index: 0,
        _pad: 0,
        client_pid: 0,
        lease_id: 0,
        target_uv: [0.0; 2],
        frame_timestamp_us: 0,
    };
    let gaze_stats = client
        .call(&stats_req)
        .ok()
        .filter(|r| r.status == control_status::OK)
        .map(|r| {
            (
                r.lease_id as usize,
                if r.frame_timestamp_us == 0 {
                    None
                } else {
                    Some(r.frame_timestamp_us as f32 / 1_000_000.0)
                },
            )
        });
    let shm_name = SHM_NAME.trim_end_matches('\0');
    let mailbox = SharedMailbox::open(shm_name).ok().filter(|m| m.is_initialized());
    let (version, mb_modality, flags) = mailbox
        .as_ref()
        .map(|m| m.status())
        .unwrap_or((0, 0, 0));
    let mb_modality = Modality::from_u8(mb_modality).unwrap_or(Modality::Idle);
    let flag_names: Vec<&str> = [
        (status_flags::MODALITY_YIELDED, "yielded"),
        (status_flags::LID_CLOSED, "lid_closed"),
        (status_flags::CAMERA_RECOVERING, "camera_recovering"),
        (status_flags::GAZE_CALIBRATED, "gaze_calibrated"),
        (status_flags::GAZE_DRIFT_ACTIVE, "gaze_drift_active"),
        (status_flags::GAZE_POSE_OFFSET, "gaze_pose_offset"),
    ]
    .iter()
    .filter(|(bit, _)| flags & bit != 0)
    .map(|(_, name)| *name)
    .collect();

    // Frame rate: poll the newest telemetry timestamp for half a second and divide the number of
    // distinct frames by the span of their host timestamps.
    let mut latest = mailbox.as_ref().and_then(|m| m.read_latest());
    let mut fps = 0.0f64;
    if let Some(m) = mailbox.as_ref() {
        let t0 = Instant::now();
        let mut last_ts = latest.map(|t| t.timestamp_us).unwrap_or(0);
        let mut first_ts = last_ts;
        let mut frames = 0u32;
        while t0.elapsed() < Duration::from_millis(500) {
            if let Some(t) = m.read_latest() {
                if t.timestamp_us != last_ts {
                    if frames == 0 {
                        first_ts = last_ts;
                    }
                    frames += 1;
                    last_ts = t.timestamp_us;
                }
                latest = Some(t);
            }
            optic_host::sched::sleep_precise(Duration::from_millis(2));
        }
        let span = last_ts.saturating_sub(first_ts) as f64 / 1e6;
        if frames > 0 && span > 0.0 {
            fps = frames as f64 / span;
        }
    }

    if json {
        println!(
            "{}",
            status_json(
                modality_name(resp.active_modality),
                resp.lease_id,
                resp.status,
                modality_name(mb_modality),
                version,
                &flag_names,
                fps,
                gaze_stats,
                latest.as_ref(),
            )
        );
        return 0;
    }
    let lease = if resp.lease_id == 0 {
        "none".to_string()
    } else {
        format!("#{}", resp.lease_id)
    };
    println!(
        "optic-host: running | modality {} | lease {lease} | pipe status {} | mailbox modality {} protocol v{version} flags [{}]",
        modality_name(resp.active_modality),
        resp.status,
        modality_name(mb_modality),
        flag_names.join(","),
    );
    match gaze_stats {
        Some((anchors, residual)) => println!(
            "  gaze: {anchors} online anchors, last fit residual {}",
            residual
                .map(|r| format!("{:.4} uv", r))
                .unwrap_or_else(|| "n/a".to_string())
        ),
        None => println!("  gaze: stats unavailable"),
    }
    match latest {
        Some(t) => {
            let face = t.faces[0];
            println!(
                "  telemetry: {fps:.1} fps | faces {} (primary valid {}, conf {:.2}, gaze uv ({:.3},{:.3}), e2e {:.1} ms) | hands {} | intruder {} | frame ts {} us",
                t.face_count,
                face.valid,
                face.confidence,
                face.gaze_screen_uv[0],
                face.gaze_screen_uv[1],
                t.e2e_latency_us as f32 / 1000.0,
                t.hand_count,
                t.intruder_alert,
                t.timestamp_us,
            );
            if fps < 1.0 {
                println!("  note: telemetry is not advancing (camera idle, no lease holder, or models missing)");
            }
        }
        None => println!("  telemetry: no frame published yet (camera idle or models missing)"),
    }
    0
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn json_f64(v: f64, prec: usize) -> String {
    if v.is_finite() {
        format!("{v:.prec$}")
    } else {
        "0.0".to_string()
    }
}

fn status_json_unavailable(error: Option<&str>) -> String {
    match error {
        Some(e) => format!("{{\"running\":false,\"error\":\"{}\"}}", json_escape(e)),
        None => "{\"running\":false}".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn status_json(
    modality: &str,
    lease_id: u64,
    pipe_status: u8,
    mailbox_modality: &str,
    protocol: u16,
    flags: &[&str],
    fps: f64,
    gaze_stats: Option<(usize, Option<f32>)>,
    telemetry: Option<&VisionTelemetry>,
) -> String {
    let mut out = String::from("{\"running\":true");
    out.push_str(&format!(",\"modality\":\"{}\"", json_escape(modality)));
    out.push_str(&format!(",\"lease_id\":{lease_id}"));
    out.push_str(&format!(",\"pipe_status\":{pipe_status}"));
    out.push_str(&format!(
        ",\"mailbox_modality\":\"{}\"",
        json_escape(mailbox_modality)
    ));
    out.push_str(&format!(",\"protocol\":{protocol}"));
    out.push_str(",\"flags\":[");
    for (i, f) in flags.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(&json_escape(f));
        out.push('"');
    }
    out.push(']');
    out.push_str(&format!(",\"fps\":{}", json_f64(fps, 2)));
    out.push_str(",\"gaze\":");
    match gaze_stats {
        Some((anchors, residual)) => {
            out.push_str(&format!("{{\"anchors\":{anchors},\"residual_uv\":"));
            match residual {
                Some(r) if r.is_finite() => out.push_str(&json_f64(r as f64, 4)),
                _ => out.push_str("null"),
            }
            out.push('}');
        }
        None => out.push_str("null"),
    }
    match telemetry {
        Some(t) => {
            let face = t.faces[0];
            out.push_str(&format!(
                ",\"telemetry\":{{\"faces\":{},\"face_valid\":{},\"face_conf\":{},\"gaze_uv\":[{},{}],\"e2e_ms\":{},\"hands\":{},\"intruder\":{},\"frame_ts_us\":{}}}",
                t.face_count,
                face.valid,
                json_f64(face.confidence as f64, 3),
                json_f64(face.gaze_screen_uv[0] as f64, 3),
                json_f64(face.gaze_screen_uv[1] as f64, 3),
                json_f64(t.e2e_latency_us as f64 / 1000.0, 3),
                t.hand_count,
                t.intruder_alert,
                t.timestamp_us,
            ));
        }
        None => out.push_str(",\"telemetry\":null"),
    }
    out.push('}');
    out
}

fn modality_name(m: Modality) -> &'static str {
    match m {
        Modality::Idle => "Idle",
        Modality::Guard => "Guard",
        Modality::HeadEye => "HeadEye",
        Modality::Hand => "Hand",
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ReplayFormat {
    Nv12,
    Yuy2,
}

/// Run the pipeline on a raw frame file `N` times (offline, no camera or services).
///
/// The replay buffers carry the same tail slack as the Media Foundation capture buffers
/// (`FRAME_SLACK`), so the AVX2 crop kernels are the ones under test.
fn run_replay(
    path: &str,
    width: usize,
    height: usize,
    iterations: usize,
    modality: Modality,
    format: ReplayFormat,
) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
    let mut plane_a = Vec::new();
    let mut plane_b = Vec::new();
    let frame = match format {
        ReplayFormat::Nv12 => {
            let y_len = width * height;
            let uv_len = y_len / 2;
            if data.len() < y_len + uv_len {
                return Err(format!("{path}: need {} bytes, got {}", y_len + uv_len, data.len()));
            }
            plane_a.extend_from_slice(&data[..y_len]);
            plane_a.resize(y_len + 16, 0);
            plane_b.extend_from_slice(&data[y_len..y_len + uv_len]);
            plane_b.resize(uv_len + 16, 0);
            FrameRef::Nv12(Nv12Frame {
                y: &plane_a,
                uv: &plane_b,
                width,
                height,
                y_stride: width,
                uv_stride: width,
            })
        }
        ReplayFormat::Yuy2 => {
            let need = width * 2 * height;
            if data.len() < need {
                return Err(format!("{path}: need {} bytes, got {}", need, data.len()));
            }
            plane_a.extend_from_slice(&data[..need]);
            plane_a.resize(need + 32, 0);
            FrameRef::Yuy2(Yuy2Frame {
                data: &plane_a,
                width,
                height,
                stride: width * 2,
            })
        }
    };
    let mut pipeline = VisionPipeline::new(camera_model(width, height));
    if !pipeline.set_modality(modality) {
        return Err(format!(
            "models unavailable: {}",
            pipeline.last_error.as_deref().unwrap_or("unknown")
        ));
    }
    let started = Instant::now();
    let mut last = zero_telemetry(0);
    let mut timings = Vec::with_capacity(iterations);
    for i in 0..iterations {
        let ts = started.elapsed().as_micros() as u64;
        let t0 = Instant::now();
        last = pipeline.process(&frame, modality, ts, None);
        timings.push(t0.elapsed().as_micros() as u64);
        if i == 0 || i + 1 == iterations {
            println!(
                "iter {i}: action {} crop {} us faces {} hands {} face_valid {} hand_valid {} alert {}",
                pipeline.last_action,
                pipeline.last_crop_us,
                last.face_count,
                last.hand_count,
                last.faces[0].valid,
                last.hands[0].valid,
                last.intruder_alert
            );
        }
    }
    timings.sort_unstable();
    let mean = timings.iter().sum::<u64>() as f64 / timings.len() as f64;
    println!(
        "process: mean {:.0} us p50 {} us p99 {} us max {} us over {} frames",
        mean,
        timings[timings.len() / 2],
        timings[(timings.len() * 99) / 100],
        timings[timings.len() - 1],
        timings.len()
    );
    let face = last.faces[0];
    if face.valid != 0 {
        let bs_max = face.blendshapes.iter().cloned().fold(0.0f32, f32::max);
        println!(
            "face: conf {:.3} eye_raw_mm [{:.1}, {:.1}, {:.1}] eye_filtered_mm [{:.1}, {:.1}, {:.1}]",
            face.confidence,
            face.eye_center_raw_mm[0],
            face.eye_center_raw_mm[1],
            face.eye_center_raw_mm[2],
            face.eye_center_filtered_mm[0],
            face.eye_center_filtered_mm[1],
            face.eye_center_filtered_mm[2]
        );
        println!(
            "      euler_deg [{:.1}, {:.1}, {:.1}] gaze_rad [{:.3}, {:.3}] uv [{:.3}, {:.3}] blendshape_max {:.3}",
            face.head_euler_deg[0],
            face.head_euler_deg[1],
            face.head_euler_deg[2],
            face.gaze_raw_rad[0],
            face.gaze_raw_rad[1],
            face.gaze_screen_uv[0],
            face.gaze_screen_uv[1],
            bs_max
        );
        if let Ok(out) = std::env::var("OPTIC_DUMP_LANDMARKS") {
            let mut text = String::new();
            for lm in &last.raw_face_landmarks {
                text.push_str(&format!("{:.2} {:.2} {:.2}\n", lm[0], lm[1], lm[2]));
            }
            let _ = std::fs::write(out, text);
        }
    }
    let hand = last.hands[0];
    if hand.valid != 0 {
        println!(
            "hand: right {} conf {:.3} handedness_score {:.3} wrist_rel_mm [{:.1}, {:.1}, {:.1}] (joints in metres)",
            hand.is_right_hand,
            hand.confidence,
            pipeline.last_hand_handedness(),
            hand.joints_3d[0][0] * 1000.0,
            hand.joints_3d[0][1] * 1000.0,
            hand.joints_3d[0][2] * 1000.0
        );
        let lm = pipeline.last_hand_landmarks();
        println!(
            "      wrist_px [{:.1}, {:.1}] middle_mcp_px [{:.1}, {:.1}] tip_px [{:.1}, {:.1}]",
            lm[0][0], lm[0][1], lm[9][0], lm[9][1], lm[12][0], lm[12][1]
        );
        for (name, idx) in [("wrist", 0usize), ("thumb_tip", 4), ("index_mcp", 5), ("middle_mcp", 9), ("pinky_mcp", 17)] {
            let j = hand.joints_3d[idx];
            println!("      world {name:10} [{:+.3}, {:+.3}, {:+.3}] m", j[0], j[1], j[2]);
        }
        if let Ok(out) = std::env::var("OPTIC_DUMP_HAND") {
            let mut text = String::new();
            for p in &lm {
                text.push_str(&format!("{:.2} {:.2} {:.2}\n", p[0], p[1], p[2]));
            }
            let _ = std::fs::write(out, text);
        }
    }
    Ok(())
}

fn main() {
    let _sched = optic_host::sched::apply_current_thread();
    let args: Vec<String> = std::env::args().collect();
    for (flag, format) in [("--nv12", ReplayFormat::Nv12), ("--yuy2", ReplayFormat::Yuy2)] {
        if let Some(pos) = args.iter().position(|a| a == flag) {
            let path = args.get(pos + 1).cloned().unwrap_or_default();
            let width = args.get(pos + 2).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1280);
            let height = args.get(pos + 3).and_then(|v| v.parse::<usize>().ok()).unwrap_or(720);
            let iterations = args.get(pos + 4).and_then(|v| v.parse::<usize>().ok()).unwrap_or(5);
            let modality = parse_modality(&args);
            match run_replay(&path, width, height, iterations, modality, format) {
                Ok(()) => std::process::exit(0),
                Err(e) => {
                    eprintln!("{flag} run failed: {e}");
                    std::process::exit(1);
                }
            }
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--camera-formats") {
        let index = args
            .get(pos + 1)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        match run_camera_formats(index) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("camera formats failed: {e}");
                std::process::exit(1);
            }
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--probe-models") {
        let n = args
            .get(pos + 1)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(50);
        match run_probe_models(n) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("probe failed: {e}");
                std::process::exit(1);
            }
        }
    }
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
    if args.iter().any(|a| a == "--status") {
        std::process::exit(run_status(args.iter().any(|a| a == "--json")));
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
        let modality = parse_modality(&args);
        match run_capture(n, sla, modality) {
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
    let mut pipeline: Option<VisionPipeline> = None;
    let mut model_error_logged = false;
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
            pipeline = None;
            mf = None;
            optic_host::sched::sleep_precise(Duration::from_millis(20));
            continue;
        }
        if session.is_none() {
            if mf.is_none() {
                mf = MfGuard::start().ok();
            }
            match CameraSession::open(0) {
                Ok(s) => {
                    if let Some(dev) = enumerate_devices().ok().and_then(|d| d.into_iter().next()) {
                        state.set_calibration_key_with_fallback(
                            optic_host::calibration_store::device_key(
                                &dev.name,
                                optic_host::display::primary_monitor_hash(),
                            ),
                            optic_host::calibration_store::device_key(&dev.name, 0),
                        );
                    }
                    let fmt = s.format();
                    pipeline = Some(VisionPipeline::new(camera_model(fmt.width, fmt.height)));
                    session = Some(s);
                }
                Err(_) => {
                    optic_host::sched::sleep_precise(Duration::from_millis(200));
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
                let ts_us = started.elapsed().as_micros() as u64;
                let mut frame = zero_telemetry(ts_us);
                if let Some(pix) = captured_frame(&captured, &fmt) {
                    if let Some(p) = pipeline.as_mut() {
                        if p.set_modality(modality) {
                            model_error_logged = false;
                            let mapping = state.active_mapping();
                            frame = p.process(&pix, modality, ts_us, mapping.as_ref());
                        } else if !model_error_logged {
                            model_error_logged = true;
                            eprintln!(
                                "inference unavailable: {}",
                                p.last_error.as_deref().unwrap_or("unknown")
                            );
                        }
                    }
                }
                frame.e2e_latency_us = dequeue.elapsed().as_micros() as u32;
                let lid_closed = pipeline.as_ref().is_some_and(|p| p.last_lid_closed);
                let flags = frame_flags(&state, &frame, lid_closed);
                state.publish(&frame, modality, flags);
            }
            Ok(None) => {}
            Err(_) => {
                session = None;
                pipeline = None;
                optic_host::sched::sleep_precise(Duration::from_millis(200));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_telemetry() -> VisionTelemetry {
        let mut t = zero_telemetry(123_456);
        t.face_count = 1;
        t.hand_count = 2;
        t.intruder_alert = 0;
        t.e2e_latency_us = 5_630;
        t.faces[0].valid = 1;
        t.faces[0].confidence = 0.98;
        t.faces[0].gaze_screen_uv = [0.478, 0.526];
        t
    }

    #[test]
    fn frame_flags_add_and_clear_lid_closed_without_touching_other_bits() {
        use optic_protocol::status_flags::{GAZE_CALIBRATED, LID_CLOSED};
        let base = GAZE_CALIBRATED;
        assert_eq!(combine_frame_flags(base, false), GAZE_CALIBRATED);
        assert_eq!(combine_frame_flags(base, true), GAZE_CALIBRATED | LID_CLOSED);
        assert_eq!(combine_frame_flags(base | LID_CLOSED, false), GAZE_CALIBRATED);
    }

    #[test]
    fn status_json_is_single_line_and_escapes_strings() {
        let t = sample_telemetry();
        let line = status_json(
            "HeadEye",
            7,
            0,
            "HeadEye",
            1,
            &["gaze_calibrated"],
            59.83,
            Some((12, Some(0.0123))),
            Some(&t),
        );
        assert!(!line.contains('\n') && !line.contains('\r'));
        assert_eq!(
            line,
            "{\"running\":true,\"modality\":\"HeadEye\",\"lease_id\":7,\"pipe_status\":0,\"mailbox_modality\":\"HeadEye\",\"protocol\":1,\"flags\":[\"gaze_calibrated\"],\"fps\":59.83,\"gaze\":{\"anchors\":12,\"residual_uv\":0.0123},\"telemetry\":{\"faces\":1,\"face_valid\":1,\"face_conf\":0.980,\"gaze_uv\":[0.478,0.526],\"e2e_ms\":5.630,\"hands\":2,\"intruder\":0,\"frame_ts_us\":123456}}"
        );
        let idle = status_json("Idle", 0, 0, "Idle", 1, &[], 0.0, None, None);
        assert!(idle.ends_with(",\"telemetry\":null}"), "{idle}");
        assert!(idle.contains("\"flags\":[]"));
        assert!(idle.contains("\"gaze\":null"));
        let nan = status_json("Idle", 0, 0, "Idle", 1, &[], f64::NAN, Some((0, None)), None);
        assert!(nan.contains("\"fps\":0.0"), "{nan}");
        assert!(!nan.contains("NaN"));
    }

    #[test]
    fn status_json_unavailable_reports_absence_or_error() {
        assert_eq!(status_json_unavailable(None), "{\"running\":false}");
        assert_eq!(
            status_json_unavailable(Some("pipe error: \"broken\"\nline")),
            "{\"running\":false,\"error\":\"pipe error: \\\"broken\\\"\\nline\"}"
        );
    }

    #[test]
    fn json_escape_covers_control_characters() {
        assert_eq!(json_escape("a\\b\"c\nd\te"), "a\\\\b\\\"c\\nd\\te");
        assert_eq!(json_escape("\u{1}"), "\\u0001");
    }
}
