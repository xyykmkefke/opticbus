# OpticBus Verification Report

All results below were produced on a Windows x86_64 laptop (i9-14900HX, rustc 1.100.1)
on 2026-12-30. Nothing here is copied from a design document.

## 1. Test suite

Command: `cargo test --workspace`

| Crate / target | Tests | Result |
| --- | --- | --- |
| `optic-protocol` (layout) | 3 | pass |
| `optic-core` (pixel, filter, geometry, engine, models; +1 `ort_backend` with `--features ort-backend`) | 35 | pass |
| `optic-host` (lease, ipc_shm, ipc_pipe, power, camera_mf, calibration_store, power_notify, gaze_calib, sla, tray, display) | 40 | pass |
| `optic-client` (RAII lease, preemption, telemetry reader, calibration helpers) | 5 | pass |
| `optic-parallax-demo` (parallax math) | 3 | pass |
| `opticbus-audit` (static gates + PE import scan) | 6 | pass |
| **Total** | **92** | **pass** |

Highlights of what is covered by real OS calls rather than mocks:

- `ipc_shm`: `CreateFileMappingW` + `MapViewOfFile` with `IPC_SDDL_FULL`, a 20,000-frame concurrent
  writer/reader test asserting no torn fields, four-slot rotation.
- `ipc_pipe`: real named pipe (`PIPE_TYPE_MESSAGE`), `GetNamedPipeClientProcessId` identity, two
  clients where `Hand` preempts `HeadEye`, lease release on guard drop.
- `camera_mf`: `MFStartup` + `MFEnumDeviceSources` smoke test.
- `audit_static`: PE import-table parser self-test plus a scan of the real
  `target/release/optic-host.exe` (no `WS2_32.DLL` / `WINHTTP.DLL` / `WININET.DLL` / `WSOCK32.DLL`).

## 2. Pixel pipeline benchmark

Command: `cargo bench -p optic-core` (release, 600 iterations, 60 warm-up)

| Path | mean | p50 | p99 |
| --- | --- | --- | --- |
| NV12 720p -> FaceLandmarker 256x256 NCHW RGB | 120 us | 120 us | 130 us |
| NV12 720p -> YuNet 320x240 NCHW BGR | 144 us | 139 us | 241 us |
| NV12 720p -> Palm 192x192 NCHW RGB | 71 us | 71 us | 76 us |
| NV12 720p -> Hand 224x224 NCHW RGB | 95 us | 92 us | 233 us |
| NV12 720p -> 1280x720 NCHW RGB (full frame, not used) | 1658 us | 1660 us | 1713 us |
| NV12 720p -> FaceLandmarker, tight slice (scalar fallback) | 432 us | 432 us | 539 us |

Iteration history: naive f32 scalar 1920 us -> row-hoisted 1467 us -> branchless clamps 1225 us ->
16.16 fixed-point coordinates + 8-bit fixed-point bilinear weights 533 us -> AVX2 8-pixel kernel
with 16-byte window loads + `vpshufb` byte-select 120 us (4.4x over scalar, 16x over naive).

AVX2 kernel design (`crop_affine_nv12_avx2`): per chunk of 8 destination pixels it builds a byte
shuffle mask from the per-lane source offsets (`x0 - base`), loads two 16-byte windows per source
row (one per 128-bit half), and selects the four bilinear taps with `vpshufb`; the bilinear stays in
`i32` and BT.601 in `f32` in exactly the scalar order, so the AVX2 and scalar paths are
**bit-for-bit identical** (regression test `avx2_matches_scalar_bit_for_bit` compares raw `f32` bits
over rotation, non-mirrored downscale and identity affines, including 5 tail columns). Two rejected
variants: scalar-load + stack-array packing 416 us (store-forwarding stalls) and `vpgatherdd`
470 us (gather is ~60+ cycles on this Raptor Lake part). Dispatch requires `m[0] >= 0`,
`m[0] <= 4.0` (16-byte window), 15/14 bytes of plane tail slack (MF capture buffers now carry 16
bytes of slack) and `spec.width >= 8`; anything else uses the scalar kernel.

Budget check: 0.12 ms crop leaves ~3.9 ms for Face Landmarker inference inside the 4.0 ms M1 gate.
The inference half is **not verified** because the ONNX weights and `onnxruntime.dll` are not in
`models/` yet.

## 3. Real camera capture

Commands:

```
target/release/optic-host.exe --frames 60
target/release/optic-host.exe --selftest
```

Observed output:

```
video devices: 1
  [0] USB2.0 HD UVC WebCam
negotiated 1280x720 @60fps (NV12) exposure=Manual { value_log2: -6, max_log2: -6 }
captured 120 frames: crop mean 127.5 us p50 122 us p99 239 us
selftest ok: lease acquire/publish/read/release
calibration selftest ok: 5 samples paired, committed, persisted and cleared
```

- Native NV12 1280x720 @ 60 fps was negotiated (no MJPG decode path needed on this device); the
  printed fps is now read back from `MF_MT_FRAME_RATE` on the current media type, so a device that
  silently downgrades to 30 would report 30.
- `IAMCameraControl` accepted manual exposure at -6 (2^-6 s = 15.625 ms), matching the cap.
- Crop of a 360x360 ROI into the 256x256 Face Landmarker tensor while streaming: 127.5-133.3 us
  mean over three 120-frame runs (was 395.9 us before the AVX2 kernel).
- `--sla 120` report on the same stream:

```
SLA report: 120 frames
  crop      mean   135.2 us  p50    129 us  p99    318 us  max    331 us   [PASS <= 400 us mean]
  e2e       mean   137.9 us  p50    131 us  p99    323 us  max    335 us   [PASS mean < 10000 us, p99 < 14000 us]
  interval  mean 16505.4 us  p50   1181 us  p99  47892 us  max  48556 us   [60.6 fps effective]
  verdict: PASS (capture -> crop -> publish; inference not wired, M1/M4 inference gates unverified)
```

- Host memory while capturing (`--sla 180`, sampled 1.8 s in): working set 32.8 MB, private
  bytes 15.6 MB, 24 threads (Media Foundation pipeline + pipe server + crash watcher + tray +
  power notifier). Idle tray host is 12.8 MB working set / 3.5 MB private / 10 threads.

- Interval statistics show the UVC device delivers frames in bursts of ~3 every ~50 ms (mean
  16.5 ms = 60 fps average, p50 1 ms, p99 47 ms); dequeue -> crop -> publish latency is unaffected
  at 135 us mean. Draining the reader cannot fix this without dropping the burst to 20 fps, so the
  device pattern is documented rather than worked around.

## 4. Demo: headless check and live window

Command: `target/debug/optic-parallax-demo.exe --selftest`

```
parallax selftest ok: offsets right=[-30.0, 0.0] up=[-0.0, 20.0] jitter=0.0443px reader=no host
```

Foreground layer shifts left when the head moves right and down when the head moves up, as required.

Interactive run (host started hidden, demo launched, screen captured after 4 s):

- First capture showed the window with an **opaque magenta background** and `frames 0`: the window
  lacked `WS_EX_LAYERED`, so `SetLayeredWindowAttributes` failed and the colour key was not
  transparent, and the demo held no lease so the host stayed `Idle` and published nothing.
- After the fixes (`WS_EX_LAYERED` added and the attribute call checked; the demo now acquires a
  `HeadEye` lease and heartbeats it every ~0.5 s): the second capture shows the desktop through
  the transparent window, the 3-layer card drawn, and the status line reading
  `OpticParallax e2e 128 us frames 79 layer0 (0.0,0.0) px` — live telemetry from the host at
  ~60 fps. Parallax offset is zero because no face landmarks are produced without ORT.

## 5. Not verified (and why)

| Item | Status | Reason |
| --- | --- | --- |
| ONNX inference latency (`< 4 ms` HeadEye, `< 8 ms` Hand) | not measured | `models/` has no weights; the only `onnxruntime.dll` on this machine is the Windows inbox 1.17 (`C:\Windows\System32`), which `ort 2.0.0-rc.9` (needs 1.20.x) cannot use. `optic-host --check-models` reports all five files missing and the DLL version mismatch; `optic-core::ort_backend` compiles behind `--features ort-backend` and its pure helpers are tested, but no session has been created |
| 5-point gaze calibration on real landmarks | pipe ops verified with synthetic telemetry | `StartGazeCalibration` / `SubmitGazeSample` / `CommitGazeCalibration` / `ClearGazeCalibration` round-trip over the real named pipe (5 samples -> fit -> `OGST` store -> clear) in `--selftest`; real landmark input still needs ORT |
| Monitor identity in the calibration key | implemented, unverified on real hardware | `display::primary_monitor_hash()` hashes the primary display's interface path (`EnumDisplayDevicesW` + `EDD_GET_DEVICE_INTERFACE_NAME`); the probe returned `None` in this agent session, so the key stays `device_key(camera_name, 0)` here |
| Total RSS `< 45 MB` | not measured | requires ORT sessions |
| Tray icon and layered demo window rendering | compile-verified only | not launched interactively in this session |
| Crash-reclaim `< 2 ms` end-to-end | watcher wired into `main.rs`, tested with a real child process | poll interval is 20 ms, so detection is bounded by the poll, not yet sub-2 ms |
| Tray icon rendering and click interaction | window + icon registration + exit path verified on this machine | `OpticBusTrayWindow` exists while the host runs, `Shell_NotifyIconW(NIM_ADD)` succeeded, posting `WM_COMMAND` exit shuts the host down; visual appearance and right-click menu were not clicked through by a person |
| Demo window parallax movement on screen | window, layering and live frame counter verified by screen capture | offsets stay at 0 until ORT produces face landmarks, so the parallax shift itself is still covered only by the headless math test |
| S0ix / lid-switch notifications | registered on a hidden window in `main.rs`; message classification tested | actual lid switch / sleep not toggled in this session |

## 5b. Model asset probe

Command: `target/release/optic-host.exe --check-models`

```
model directory: models
  Guard:
    [missing] face_detection_yunet_2026may.onnx
  HeadEye:
    [missing] face_landmarker_v2.onnx
    [missing] face_blendshapes.onnx
  Hand:
    [missing] palm_detection.onnx
    [missing] hand_landmarker.onnx
  onnxruntime.dll: on PATH — version 1.17.2609 (ort 2.0.0-rc.9 needs 1.20.x)
```

## 6. Tray host

Commands:

```
target/release/optic-host.exe          (started hidden, 4 s idle)
# window probe: EnumWindows -> OpticBusTrayWindow, OpticBusPowerWindow
# PostMessageW(tray, WM_COMMAND, 2, 0) -> host exits with code 0
```

Observed:

- Idle tray host: working set 12.8 MB, private bytes 3.5 MB, 10 threads; Media Foundation is not
  started until the first lease opens the camera (lazy `MfGuard`).
- `OpticBusTrayWindow` and `OpticBusPowerWindow` both exist for the host PID; `FindWindowW` cannot
  see them from a different window station, so the probe enumerates windows by PID instead.
- The tray menu's "退出 OpticBus" command sets the stop flag and posts `WM_CLOSE`; the host process
  exits within ~1 s and removes the icon on `WM_DESTROY`.

## 7. Deviations from the handoff report (all verified)

1. String constants in `optic-protocol` fixed (`\\` escapes); `TelemetryMailbox` header made atomic
   (`magic`, packed `status`, `write_index`); `bool` -> `u8`; `QueryStatus` op added; `ControlRequest`
   40 bytes / `ControlResponse` 24 bytes with `frame_timestamp_us`.
2. Root `Cargo.toml` is also the `opticbus-audit` package so `tests/audit_static.rs` is actually
   compiled by Cargo.
3. `windows` features extended with `Win32_Media_DirectShow`, `Win32_System_SystemServices`,
   `Win32_System_LibraryLoader`, `Win32_Storage_FileSystem`, `Win32_System_Com_StructuredStorage`,
   `Win32_System_Variant`.
4. `criterion` dropped (it pulls `serde`, which the lock-file gate forbids); benchmarks are plain
   `harness = false` binaries.
5. Calibration persistence is a 72-byte binary record (`OGCL` magic + CRC32), not JSON.
6. Calibration model is 5-feature for 5-6 samples and 7-feature only for 7+ samples.
7. Built-in camera offset is `[0, H/2 - inset, 0]` (below the top edge of the panel).
8. `IPC_SDDL_FULL` combines the DACL and the mandatory label `S:(ML;;NWNR;;;ME)` at object creation;
   applying the label after creation to a pipe handle failed with access denied.
