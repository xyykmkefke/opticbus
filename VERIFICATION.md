# OpticBus Verification Report

All results below were produced on a Windows x86_64 laptop (i9-14900HX, rustc 1.100.1)
on 2026-12-30, with the v1.3.0 offline update recorded on 2027-01-01. Nothing here is copied from a design document.

## 1. Test suite

Command: `cargo test --workspace`

| Crate / target | Tests | Result |
| --- | --- | --- |
| `optic-protocol` (layout) | 4 | pass |
| `optic-core` (pixel, filter, geometry, engine, models, vision; workspace build) | 80 | pass |
| `optic-core` integration: PnP head pose vs. 5 real 1280x720 landmark recordings | 1 | pass |
| `optic-host` lib (lease, ipc_shm, ipc_pipe, power, camera_mf, calibration_store, power_notify, gaze_calib, sla, tray, display, pipeline, sched) | 79 | pass |
| `optic-host` bin (`--status --json` formatting and escaping) | 4 | pass |
| `optic-client` (RAII lease, preemption, telemetry reader, calibration helpers, error paths, `wait_for_frame`) | 11 | pass |
| `optic-parallax-demo` (parallax math + gaze region mapping/hysteresis) | 7 | pass |
| `optic-gaze-calibrate` (calibration flow state machine, verify region statistics) | 8 | pass |
| `optic-ffi` (C ABI layout) | 2 | pass |
| `opticbus-audit` (static gates + PE import scan) | 6 | pass |
| **Total** | **202** | **pass** |

Highlights of what is covered by real OS calls rather than mocks:

- `ipc_shm`: `CreateFileMappingW` + `MapViewOfFile` with `IPC_SDDL_FULL`, a 20,000-frame concurrent
  writer/reader test asserting no torn fields, four-slot rotation.
- `ipc_pipe`: real named pipe (`PIPE_TYPE_MESSAGE`), `GetNamedPipeClientProcessId` identity, two
  clients where `Hand` preempts `HeadEye`, lease release on guard drop. Robustness (v0.1.25): raw
  byte clients send truncated (5 B), zero-length, oversized, all-zero, unknown-op and bad-modality
  messages over the real pipe and the server answers `INVALID_REQUEST` (or hangs up) without
  panicking, after which a normal client still acquires and releases; 6 concurrent clients churn
  80 acquire/heartbeat/query/release rounds each and leave the table Idle and empty.
- `calibration_store`: every prefix truncation and extension of a valid file is rejected, bad
  magic/version/CRC/count are classified, corrupt inner `OGCL` fields surface as `Calib`, duplicate
  keys collapse to the last entry, and `save` leaves no `.bin.tmp` behind.
- `camera_mf`: `MFStartup` + `MFEnumDeviceSources` smoke test.
- `audit_static`: PE import-table parser self-test plus a scan of the real
  `target/release/optic-host.exe` (no `WS2_32.DLL` / `WINHTTP.DLL` / `WININET.DLL` / `WSOCK32.DLL`).
- Round 3 (v0.1.32): calibration byte fuzz (9 lengths x 8 random buffers, zero accepted) and every
  single-byte mutation of a valid `OGCL` record rejected, with fixed-CRC NaN weight and inverted
  range classified; malformed decoder tensors (NaN score / box / keypoints, NaN presence, NaN
  blendshapes, NaN palm regressors, NaN hand landmarks); non-finite and extreme filter inputs;
  modality switch sequence (5 create / 5 drop, never two sessions at once); ROI relay expiry after
  30 frames; `handle_client` hang-up after the host stop flag; missing pipe, host stop and
  stale/double lease ids in `optic-client`; `wait_for_frame` timeout and wake-up; `--status --json`
  formatting; verify 3x3 region statistics.

## 2. Pixel pipeline benchmark

Command: `cargo bench -p optic-core` (release, 600 iterations, 60 warm-up)

| Path | mean | p50 | p99 |
| --- | --- | --- | --- |
| NV12 720p -> FaceLandmarker 256x256 NHWC RGB | 148 us | 149 us | 158 us |
| NV12 720p -> YuNet 512x288 NCHW BGR | 295 us | 299 us | 366 us |
| NV12 720p -> Palm 192x192 NHWC RGB | 81 us | 79 us | 117 us |
| NV12 720p -> Hand 224x224 NHWC RGB | 117 us | 116 us | 174 us |
| YUY2 720p -> FaceLandmarker 256x256 NHWC RGB | 170 us | 168 us | 234 us |
| YUY2 720p -> YuNet 512x288 NCHW BGR | 337 us | 334 us | 408 us |
| YUY2 720p -> Palm 192x192 NHWC RGB | 96 us | 95 us | 109 us |
| YUY2 720p -> Hand 224x224 NHWC RGB | 133 us | 129 us | 380 us |
| YUY2 720p -> FaceLandmarker, tight slice (scalar fallback) | 501 us | 503 us | 542 us |
| YUY2 720p -> YuNet 512x288, tight slice (scalar fallback) | 1096 us | 1104 us | 1188 us |
| YUY2 720p -> Palm 192x192, tight slice (scalar fallback) | 266 us | 265 us | 360 us |
| YUY2 720p -> Hand 224x224, tight slice (scalar fallback) | 377 us | 375 us | 464 us |
| NV12 720p -> 1280x720 NCHW RGB (full frame, not used) | 1866 us | 1884 us | 1969 us |
| NV12 720p -> FaceLandmarker, tight slice (scalar fallback) | 475 us | 477 us | 516 us |

(Run-to-run noise on this laptop is ±10%; the earlier table recorded 117/261/71/100 us for the
NV12 rows, the same kernel on a quieter machine moment.)

## 2b. Geometry pipeline benchmark (round 3)

Command: `cargo bench -p optic-core --bench geometry_pipeline` (release, 600 iterations,
60 warm-up; `harness = false`, no criterion). The synthetic face is the 16 `POSE_MODEL_MM` points
projected through the 1280x720 camera at yaw 3 deg / pitch 8 deg / roll 1.5 deg and 600 mm, so
the PnP solve converges (asserted in the bench); the calibration is fitted from 54 synthetic
samples. The bench asserts the combined per-frame stage stays under the 20 us budget.

| Stage | mean | p50 | p99 |
| --- | --- | --- | --- |
| PnP head pose (`solve_head_pose`, 16 pts) | 1.3 us (1.1-1.3) | 1.3 us | 1.6 us |
| `head_euler_deg` (PnP + 2D fallback) | 1.9 us (1.5-1.9) | 1.9 us | 2.0 us |
| `gaze_angles` (iris offsets -> rad) | 0.05 us | 0.1 us | 0.1 us |
| `world_gaze_rad` (head compensation) | 0.03 us | 0.0 us | 0.1 us |
| `GazeCalibration::predict` (8 features) | 0.04 us | 0.0 us | 0.1 us |
| `OneEuroFilter::filter` (1 channel) | 0.03 us | 0.0 us | 0.1 us |
| `OneEuroBank::<3>::update` (eye centre mm) | 0.05 us | 0.1 us | 0.1 us |
| `OneEuroBank::<2>::update` (screen uv) | 0.05 us | 0.0 us | 0.1 us |
| `RoiTracker::next_action` (30-frame cycle) | 0.03 us | 0.0 us | 0.1 us |
| `Engine::set_modality` (drop + create) | 0.03 us | 0.0 us | 0.1 us |
| **Combined per-frame geometry stage** | **2.0 us** (1.7-2.3) | **2.0 us** | **2.1 us** |
| Worst case: `head_euler_deg` with inconsistent landmarks (PnP rejected, 2D fallback) | 5.2 us (4.0-5.2) | 5.2 us | 5.5 us |

Findings from the bench:

- Everything except the head pose is well under 0.1 us; the geometry stage is 2.0 us mean /
  2.1 us p99 against the 20 us budget, i.e. ~0.006% of a 33 ms frame.
- The worst case is a face whose landmarks are inconsistent with `POSE_MODEL_MM` (partial or
  noisy landmark set): Levenberg-Marquardt stalls until the iteration cap, the solve is rejected
  and `head_euler_deg` falls back to the 2D heuristic. Before the LM fix this cost 9.1 us (27
  iterations / 220 residual evaluations on the probe set); with the convergence threshold at
  1e-5 it costs 5.2 us (3.96 us on a quieter run). Still inside the 20 us budget.
- The LM loop now actually breaks when the relative cost improvement drops below 1e-5 (the
  original `if rel < 1e-9 { // converged }` had an empty body and kept iterating to the cap;
  1e-5 cuts the 5 recorded fixtures from 8.4 to 6.2 iterations / 77 to 52 residual evaluations
  with the same 0.052 deg max difference vs the reference, and the replay output is unchanged).
  See `OPTIMIZATION.md` P0-4.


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
The inference half is now measured (section 5c): the Face Landmarker alone takes 4.84 ms on this
machine, so HeadEye lands at ~5.6 ms and the 4 ms M1 target is **not met** (documented in
`OPTIMIZATION.md`).

The AVX2 kernel now also writes NHWC destinations (the three 8-lane r/g/b vectors are interleaved
into 24 contiguous floats); the parity test covers NHWC RGB `[0,1]` and NHWC BGR `[0,255]` specs in
addition to the NCHW ones, still bit-for-bit equal to the scalar loop.

### YUY2 AVX2 kernel (`crop_affine_yuy2_avx2`)

Packed YUY2 (`[Y0, U, Y1, V]`, the format UVC cameras fall back to when they do not offer NV12)
now has the same 8-pixel kernel: luma reads bytes `2d, 2d+2` of a 16-byte window per 128-bit half;
chroma reads the `(Cb, Cr)` pair of column `d` and of `d+1` (bytes `4d+1, 4d+3, 4d+5, 4d+7`) and
blends a second window shifted by two pairs for `d > 2`. Because a packed pair is four bytes, a
downscale step larger than 2.666 source pixels pushes the second tap of the last lane in a chunk
past the shifted window (its mask byte wraps modulo 16 and silently reads the wrong pair) — the
dispatcher therefore caps `m[0]` at 174_762 fixed point (2.666) and the frame needs 24 bytes of
slack past the last sampled row. The randomized parity test caught exactly this case at
`m[0] = 2.93`; clamping at the frame edges is safe because `min`/`max` are monotone, so a chunk's
source span never grows.

Measured (`cargo bench -p optic-core`, same run as the table above): YUY2 AVX2 is 2.8–3.3x faster
than the YUY2 scalar fallback (Face 170 vs 501 us, YuNet 337 vs 1096 us, Palm 96 vs 266 us,
Hand 133 vs 377 us) and within ~15% of the NV12 kernel on the same crops. Parity tests:
`yuy2_avx2_matches_scalar_bit_for_bit` (7 affines x 5 specs, direct kernel call) and
`yuy2_avx2_matches_scalar_randomized` (4 seeds x 260 random frames/affines/specs, includes
mirrors, upscales, 2.666 downscales, edge clamping and the scalar fallback); the NV12 kernel is
covered the same way by `nv12_avx2_matches_scalar_randomized` (downscales up to 4.0).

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
pipeline: 120 detect / 0 landmark frames, valid face on 0/120
captured 120 frames: crop mean 304.2 us p50 291 us p99 583 us
selftest ok: lease acquire/publish/read/release
calibration selftest ok: 5 samples paired, committed, persisted and cleared
```

- The capture loop now runs the real ONNX pipeline (YuNet detect on the full frame each time no
  face is tracked; Face Landmarker + blendshapes when a face is tracked). With nobody in front of
  the camera every frame is a detect frame, so `valid face on 0/120` is the expected output. The
  command above was run before the auto-exposure default and before the multi-face change; the
  current output shape is `pipeline (HeadEye): ... detect / ... landmark frames, valid telemetry on
  N/M`.
- With the face in view (same binary, `--frames 120`):

```
pipeline: 19 detect / 101 landmark frames, valid face on 110/120
last face: conf 0.536 eye_raw_mm [-121.2, -39.2, 916.4] eye_filtered_mm [-114.8, -34.7, 897.2]
           euler_deg [-0.6, -7.6, 5.4] gaze_rad [-0.053, 0.031] uv [0.474, 0.484] blendshape_max 0.387
captured 120 frames: crop mean 213.4 us p50 153 us p99 775 us
```

  Eye distance ~0.9 m, slightly to the subject's left, near-zero head rotation and gaze, blendshape
  max 0.39 — all physically plausible for the captured scene (dark room, glasses, phone in hand).

Telemetry semantics implemented in the pipeline (documented on the protocol fields):

- `faces[0]` is the primary operator. HeadEye fills it from the Face Landmarker; Guard fills
  `faces[0..4]` with every YuNet detection (best score first, `valid=1`, `confidence=score`,
  geometric fields zero) and sets `intruder_alert = 1` when at least one face is present. Between
  Guard detections (3 Hz) the last result is repeated.
- In HeadEye, extra faces from the same YuNet detection go to `faces[1..4]` and are carried across
  landmark frames; `face_count = 1 + extras`. If the operator's landmarks are lost the frame falls
  back to the detector-only faces.
- `--frames` / `--sla` accept `--modality head|guard|hand`; `--check-models` / ORT resolve `models/`
  next to the exe first and fall back to the working directory.

- Native NV12 1280x720 @ 60 fps was negotiated (no MJPG decode path needed on this device); the
  printed fps is now read back from `MF_MT_FRAME_RATE` on the current media type, so a device that
  silently downgrades to 30 would report 30.
- Exposure: `IAMCameraControl` reports range -8..0 step 1, default -6 (1/64 s). At a manual `-6`
  cap the frame averages luma Y=20 (p95 34) in this room; device auto exposure
  (`ExposureCap::Auto`, now the default) reaches Y=80 (p95 158) at the same 60.3 fps, and a manual
  `-4` / `-2` / `0` gives Y=40 / 99 / 173. The default was switched to auto exposure; force a cap
  with `OPTIC_EXPOSURE_LOG2=<n>`.
- Live HeadEye with auto exposure and the operator in view: `--frames 180` ->
  `6 detect / 174 landmark frames, valid telemetry on 180/180`, `conf 1.000`,
  `eye_filtered_mm [-0.6, 19.5, 323.7]`, `euler_deg [19.2, -14.0, 10.4]`, `gaze_rad [0.009, -0.080]`
  (was 110/120 at the manual -6 cap). `--sla 120` on the same setup: crop 206.9 us mean, e2e
  7203.0 us mean / p99 11215 us / max 13262 us, 60.3 fps, verdict PASS — landmark frames included.
- Live Hand with auto exposure and the operator's right hand in view: `--frames 180 --modality hand`
  -> `178 detect / 2 landmark frames, valid telemetry on 2/180` (another run 97/180),
  `last hand: right 1 conf 0.537 handedness_score 0.949`.
- Live Hand with the operator's left hand in view (palm to camera, fingers spread, wrist just
  below the frame edge): `6 detect / 174 landmark frames, valid telemetry on 180/180`,
  `last hand: right 0 conf 0.992 handedness_score 0.016`; the offline replay of the same frame
  gives `right 0 conf 0.993 handedness_score 0.026` and the 21-point overlay sits on the fingers.
  Both hands are therefore confirmed in both directions (right 0.949 -> 1, left 0.016 -> 0).
- Crop of a 360x360 ROI into the 256x256 Face Landmarker tensor while streaming: 127.5-133.3 us
  mean over three 120-frame runs (was 395.9 us before the AVX2 kernel).
- `--sla 120` report on the same stream:

```
SLA report: 120 frames
  crop      mean   290.2 us  p50    284 us  p99    414 us  max    517 us   [PASS <= 400 us mean]
  e2e       mean  2037.3 us  p50   2002 us  p99   2865 us  max   3939 us   [PASS mean < 10000 us, p99 < 14000 us]
  interval  mean 16527.2 us  p50   4522 us  p99  45356 us  max  46213 us   [60.5 fps effective]
  verdict: PASS (capture -> crop -> inference -> publish)
```

- e2e here is dequeue -> crop -> YuNet -> publish (nobody in view, so every frame is a detect
  frame). On a landmark frame the pipeline adds Face Landmarker + blendshapes: measured offline on
  a real captured frame (section 5c) at 6.4-6.7 ms mean, still inside the 10 ms mean / 14 ms p99
  budget.
- Host memory while capturing with the HeadEye session group loaded: working set 70.3 MB, private
  bytes 58.8 MB, 34 threads (Media Foundation + ORT intra-op pool + pipe server + crash watcher +
  tray + power notifier). Without the camera, HeadEye sessions alone: 55.3 MB / 56.4 MB / 13
  threads; Guard (YuNet only): 36.8 MB / 29.6 MB / 7 threads. Idle tray host (no lease) is
  12.8 MB working set / 3.5 MB private / 10 threads. The 45 MB sketch budget is exceeded by the
  ORT runtime and its per-session arenas (see `OPTIMIZATION.md` P2).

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
- After the ORT wiring (host + demo launched again, status line captured twice ~4 s apart with
  the operator in front of the camera):
  `OpticParallax e2e 13311 us frames 1124 layer0 (-16.7,-17.5) px` then
  `OpticParallax e2e 22596 us frames 1360 layer0 (7.7,21.1) px`. The layer offset now moves with
  the operator's head position from real Face Landmarker output (`eye_center_filtered_mm`), and the
  frame counter advances at ~59 fps (1124 -> 1360 in ~4 s).
- Caveat: during that capture the desktop was at 90-100% CPU (browser + background apps), so the
  status line's per-frame e2e was 13-23 ms (landmark frames) — above the 14 ms p99 budget. The same
  pipeline measured 6.4 ms p50 / 15 ms max on an idle machine (section 5c) and 2.04 ms mean in
  `--sla 120` (detect frames). The latency budgets hold without heavy CPU contention; under
  contention the inference share grows 2-3x. Recorded as a known limit.

## 5. Not verified (and why)

| Item | Status | Reason |
| --- | --- | --- |
| ONNX inference latency (`< 4 ms` HeadEye, `< 8 ms` Hand) | measured; HeadEye **over** target | `--probe-models 60`: YuNet 1.91 ms, Face Landmarker 4.84 ms, blendshapes 0.75 ms, palm 4.73 ms, hand landmarker 1.66 ms. HeadEye ~5.6 ms > 4 ms; Hand 4.7 ms (detect frame) / 1.7 ms (landmark frame) < 8 ms. See section 5c |
| Hand detection / landmarks on a real hand | verified live for both hands | right hand live: `right 1 conf 0.537 handedness_score 0.949` (2/180 and 97/180 valid frames); left hand live: `right 0 conf 0.992 handedness_score 0.016`, 180/180 valid frames with the 21-point overlay on the fingers; offline bottle frame (left hand): `conf 0.877 handedness_score 0.021`. Detection is intermittent when the hand moves quickly or leaves the frame |
| 5-point gaze calibration on real landmarks | pipe ops verified with synthetic telemetry; real landmarks now produced | `StartGazeCalibration` / `SubmitGazeSample` / `CommitGazeCalibration` / `ClearGazeCalibration` round-trip over the real named pipe in `--selftest`; the host now publishes real `gaze_raw_rad` / `head_euler_deg` that the calibration session can fit, but a full 5-point on-screen calibration was not performed by a person |
| Monitor identity in the calibration key | implemented, unverified on real hardware | `display::primary_monitor_hash()` hashes the primary display's interface path (`EnumDisplayDevicesW` + `EDD_GET_DEVICE_INTERFACE_NAME`); the probe returned `None` in this agent session, so the key stays `device_key(camera_name, 0)` here |
| Total RSS `< 45 MB` | measured, **over** budget | HeadEye sessions + camera: 70.3 MB working set / 58.8 MB private; sessions only 55.3 MB / 56.4 MB (ORT runtime + per-session arenas). See `OPTIMIZATION.md` P2 |
| Crash-reclaim `< 2 ms` end-to-end | verified with a real child process | watcher now holds a `PROCESS_SYNCHRONIZE` handle per leased PID and blocks in `WaitForMultipleObjects`, so exit wakes it immediately; test asserts < 10 ms, measured 8 us / 1.07 ms / 1.06 ms after child exit (1 ms is the test's own poll granularity) |
| Tray icon rendering and click interaction | window + icon registration + exit path verified on this machine | `OpticBusTrayWindow` exists while the host runs, `Shell_NotifyIconW(NIM_ADD)` succeeded, posting `WM_COMMAND` exit shuts the host down; visual appearance and right-click menu were not clicked through by a person |
| Demo window parallax movement on screen | verified by screen capture | with the operator in view the status line moved from `layer0 (-16.7,-17.5) px` to `layer0 (7.7,21.1) px` between two captures (section 4); e2e was 13-23 ms under 90-100% CPU load |
| S0ix / lid-switch notifications | registered on a hidden window in `main.rs`; message classification tested | actual lid switch / sleep not toggled in this session |

## 5b. Model asset probe

The five ONNX files were downloaded into the gitignored `models/` directory and `onnxruntime.dll`
1.20.24 (NuGet `microsoft.ml.onnxruntime.1.20.1`, `runtimes/win-x64/native/`) was placed next to
`target/release/optic-host.exe`. Sources: `face_detection_yunet_2026may.onnx` from
`opencv/opencv_zoo` (via `media.githubusercontent.com`); `face_landmarker_v2.onnx` and
`face_blendshapes.onnx` from `t9749/mediapipe-face-landmarker-onnx` (via `hf-mirror.com`);
`palm_detection.onnx` and `hand_landmarker.onnx` from `opencv/palm_detection_mediapipe` and
`opencv/handpose_estimation_mediapipe` (via `hf-mirror.com`). None of these are committed.

Command: `target/release/optic-host.exe --check-models`

```
model directory: models
  Guard:
    [ok]      face_detection_yunet_2026may.onnx       229738 bytes
  HeadEye:
    [ok]      face_detection_yunet_2026may.onnx       229738 bytes
    [ok]      face_landmarker_v2.onnx                4921016 bytes
    [ok]      face_blendshapes.onnx                  1883829 bytes
  Hand:
    [ok]      palm_detection.onnx                    3905734 bytes
    [ok]      hand_landmarker.onnx                   4099621 bytes
  onnxruntime.dll: next to optic-host.exe — version 1.20.24 (matches ort 2.0.0-rc.9)
```

Command: `target/release/optic-host.exe --probe-models 60`

```
Guard:
  face_detection_yunet_2026may.onnx input `input` dims [1, 3, -1, -1]
    outputs ["cls_8", "cls_16", "cls_32", "obj_8", "obj_16", "obj_32", "bbox_8", "bbox_16", "bbox_32", "kps_8", "kps_16", "kps_32"]
    spec Nchw 512x288 Bgr unit_range=false
    latency mean 1.91 ms  p50 1.89 ms  p99 2.40 ms  (60 runs)
HeadEye:
  face_detection_yunet_2026may.onnx   (same as Guard)                1.81 ms mean
  face_landmarker_v2.onnx input `input_12` dims [-1, 256, 256, 3]
    outputs ["Identity", "Identity_1", "Identity_2"]
    spec Nhwc 256x256 Rgb unit_range=true
    output `Identity` dims [1, 1, 1, 1434] (478 x xyz), `Identity_1` [1] (presence logit), `Identity_2` [1]
    latency mean 4.84 ms  p50 4.88 ms  p99 5.50 ms  (60 runs)
  face_blendshapes.onnx input `serving_default_input_points:0` dims [1, 146, 2]
    output `StatefulPartitionedCall:0` dims [52]
    latency mean 0.75 ms  p50 0.72 ms  p99 1.40 ms  (60 runs)
Hand:
  palm_detection.onnx input `input_1` dims [1, 192, 192, 3]
    outputs `Identity` [1, 2016, 18] (4 box + 14 keypoint deltas), `Identity_1` [1, 2016, 1] (logits)
    latency mean 4.73 ms  p50 4.74 ms  p99 5.35 ms  (60 runs)
  hand_landmarker.onnx input `input_1` dims [1, 224, 224, 3]
    outputs `Identity` [1, 63], `Identity_1` [1] (presence), `Identity_2` [1] (handedness), `Identity_3` [1, 63] (world landmarks)
    latency mean 1.66 ms  p50 1.59 ms  p99 2.31 ms  (60 runs)
```

Model facts confirmed by the probe (they drove the decoders in `optic-core::vision`):

- YuNet 2026may has dynamic H/W `[1,3,-1,-1]` and its stride 8/16/32 heads require both dims to be
  divisible by 32; 320x240 fails inside the graph (`BroadcastIterator ... 14 by 15`), 512x288 works
  and is exactly 16:9. The graph already applies sigmoid to `cls`/`obj` (6 `Sigmoid` nodes).
- Face Landmarker, blendshapes, palm and hand landmarker are all NHWC RGB `[0,1]` (the asset table
  in `models.rs` and `TensorSpec` now match that).
- Blendshape MLP input is `[1,146,2]` image-pixel coordinates of the 146 indices listed in
  `blendshape_subset.json` (embedded as `BLENDSHAPE_SUBSET`).
- Hand landmarker output order matches opencv_zoo's `mp_handpose.py`: landmarks, confidence,
  handedness, world landmarks.

## 5c. Vision pipeline (ORT runtime, real models)

End-to-end offline replay of a captured camera frame (`OPTIC_DUMP_NV12` from `--frames`), brightened
2.6x because the room was dark (the raw frame has presence 0.233, below the 0.5 gate):

```
target/release/optic-host.exe --nv12 frame_bright.nv12 1280 720 60
iter 0: action detect crop 1938 us faces 1 hands 0 face_valid 1 hand_valid 0
iter 59: action landmark crop 540 us faces 1 hands 0 face_valid 1 hand_valid 0
process: mean 6703 us p50 6360 us p99 15039 us max 15039 us over 60 frames
face: conf 1.000 eye_raw_mm [-114.9, -44.7, 872.6] eye_filtered_mm [-114.7, -44.1, 870.6]
      euler_deg [5.1, -6.5, 8.6] gaze_rad [-0.027, -0.040] uv [0.487, 0.520] blendshape_max 0.627
```

- `iter 0` runs detect + landmark + blendshapes on the same frame (the 15 ms max is first-run ORT
  allocation); steady-state landmark frames are 6.4 ms (crop 0.2 + landmarker 4.8 + blendshapes
  0.75 + geometry).
- The 478 `raw_face_landmarks` (dumped with `OPTIC_DUMP_LANDMARKS`) were overlaid on the frame:
  the mesh covers eyebrows, eyes, nose, lips and jaw, and the iris landmarks 468-477 fall inside
  both eyes. Mesh bbox 668-798 x 426-564 px, matching the YuNet box (672-780 x 407-551 px).
- `--nv12 ... --modality hand` on the same frame: palm detector runs (4.7 ms) and returns 0 hands.
- Hand path on a real captured frame (operator's left hand holding a bottle, brightened 2.6x so
  the palm detector passes its 0.5 score gate; raw mean luma Y=21.5 gives 0 hands):

```
target/release/optic-host.exe --nv12 hand_frame_bright.nv12 1280 720 3 --modality hand
iter 0: action detect crop 870 us faces 0 hands 1 face_valid 0 hand_valid 1 alert 0
iter 2: action landmark crop 810 us faces 0 hands 1 face_valid 0 hand_valid 1 alert 0
hand: right 0 conf 0.877 handedness_score 0.021 wrist_rel_mm [0.0, 0.0, 0.0] (joints in metres)
      wrist_px [775.0, 567.3] middle_mcp_px [734.1, 410.3] tip_px [593.7, 467.5]
```

  The 21 landmarks overlaid on the frame trace the hand skeleton exactly (wrist bottom-right,
  fingers wrapping the bottle). The handedness score 0.021 ("Left") matches the anatomical hand
  (the operator's left hand appears on the right side of a non-mirrored frame), so
  `is_right_hand` is 0 — the earlier mirror-flip assumption was removed (v0.1.12).
- Multi-face / intruder semantics (same frame, offline): Guard prints `faces 1 alert 1` and repeats
  it on skip frames; HeadEye prints `faces 1` with the operator landmark telemetry; Hand prints
  `faces 0 hands 0`. Live runs: `--frames 30 --modality guard` -> `2 detect / 0 landmark frames`
  (3 Hz cadence at 60 fps), crop mean 35 us; `--sla 60 --modality hand` -> crop 253.1 us, e2e
  4547.7 us (p99 5939 us), PASS.
- The tracker behaves as designed: frame 0 detect, then landmark frames with the ROI refreshed from
  the landmark mesh; a lost face (presence < 0.5) forces a re-detect on the next frame.

Live camera path (section 3): 110/120 valid faces with a person in view, `--sla 120` PASS on detect
frames (e2e 2.04 ms mean).

## 5d. Gaze calibration (real camera, 9-point, glasses worn)

Protocol: `optic-gaze-calibrate` fullscreen 3x3 grid, 6 frames per target (54 samples), each target
sampled only after the PnP head yaw/pitch stayed within 1.5 deg peak-to-peak for 450 ms.

| Stage | Result |
| --- | --- |
| Fit (7 features `[1, gx, gy, blend_x, blend_y, yaw, pitch]`, column-normalised ridge) | `COMMIT ok`, RMS 0.121 (earlier runs: 0.33 with the un-normalised ridge, 0.256 with head terms unclamped) |
| Offline leave-one-target-out CV on the 54 calibration samples | 7 features: mean 13.7% / worst target 24.7%; 10 features (+blink, squint, brow): **12.1% / 19.4%** (vertical abs error 11.4% → 9.6%); leave-one-sample-out 11.3% → 9.7% |
| `--verify` (same 9 targets, calibration NOT rewritten) | mean error **13.7%** of screen, max **22.8%** |
| Horizontal errors (u) | +0.03 .. +0.12 (left column 0.19-0.22 vs 0.1, centre 0.56 vs 0.5, right 0.89-0.93 vs 0.9) |
| Vertical errors (v) | -0.13 .. -0.19 on middle/bottom rows (0.33-0.46 vs 0.5, 0.71-0.77 vs 0.9) |

Feature measurements on the same recordings (offline, onnxruntime on the dumped 478 landmarks):

- horizontal: PnP yaw corr 0.94, iris gx 0.88, blendshape `bx` 0.79; clean separation left/centre/right.
- vertical: blendshape `by` corr -0.81, eyeBlink +0.90, iris gy -0.79, PnP pitch -0.67.
- iris vertical offset moves only ~1 px between the top and bottom rows: the eyelids follow the iris,
  so "eye contour normalisation" cancels the signal (measured, rejected).
- vertical amplitude differs run to run (calibration gy span 0.137 rad vs verify 0.082 rad), which is
  why the linear gain learned in calibration under-predicts the bottom row.

Second live round (run 8, 10-feature model with fitted yaw/pitch terms):

| Stage | Result |
| --- | --- |
| Calibration run 8 (54 samples, `COMMIT ok`) | head yaw span only 1.2 deg, pitch 1.8 deg (stability gate keeps the head still) |
| `--verify` with the 10-feature model | **mean 19.9%, max 30.6%** - worse than run 7 (13.7% / 22.8%) |
| Offline LOTO CV run 8 | 7 features 20.3%, 10 features 19.4% (run 7: 13.7% / 12.1%) |
| Head pose between runs | calibration yaw +2.19 deg / pitch +2.87 deg / roll -1.13 deg; verify yaw -0.39 deg / pitch +3.07 deg / roll -3.03 deg |
| Iris shift caused by the 2.6 deg head yaw change | +0.034 rad in gx (t0..t8), matching the +0.09..+0.21 u error |
| Cross-run check with only `gx, gy` (fit calib8 -> predict verify3) | raw gaze: mean 14.5% (u error +0.05..+0.16); world gaze `gx + k*yaw`: **k=0.8 -> 9.1%, k=1.0 -> 9.8%, k=1.2 -> 11.4%** (u error within +-0.05) |
| LOTO CV without fitted head terms (blink/squint/brow kept) | run 7: 12.8% / target-mean 11.3% / worst 20.7%; run 8: 19.0% / 17.6% / 34.9% |

Cause: the 10-feature model fitted free yaw/pitch coefficients, but the stability gate keeps the
head within ~1.5 deg while sampling, so those coefficients were unidentifiable (pitch weight
13.8/rad) and amplified the 2.6 deg head-pose drift between sessions.

Fix (v0.1.17): world gaze = eye-in-head angle + head orientation (`geometry::world_gaze_rad`),
8 features `[1, world_x, world_y, look_x, look_y, blink, squint, brow]`, `OGCL` v5 (136 B).

Third live round (run 9, world gaze with coefficient 1):

| Stage | Result |
| --- | --- |
| Calibration run 9 (54 samples, `COMMIT ok`) | head yaw span 1.3 deg, pitch 2.0 deg; offline LOTO CV 9.8% / target-mean 8.0% / worst target 22.3% (best calibration of the three rounds) |
| `--verify` with the world-gaze model (k = 1) | **mean 16.6%, max 32.4%**; horizontal -0.03..-0.10 (the +0.09..+0.21 drift of run 8 is gone); vertical still dominant: top row +0.13..+0.32, middle +0.10..+0.22, bottom -0.07..+0.07 |
| Head pose between runs | calibration yaw ~0.0 deg (span -0.7..+0.6), verify yaw -1.4 deg (span -2.0..-0.8); pitch 3.2 -> 2.2 deg |
| Offline cross-run sweep over the head-gaze gain k (8 features, blendshapes included) | k=0: 7.9% (max 21.5%); k=0.3: 8.4% (17.9%); k=0.5: 9.5% (17.8%); k=0.7: 11.2% (20.6%); k=0.85: 12.4% (22.7%); k=1.0: 13.6% (24.7%) |

The full physical coefficient (k = 1) helped run 8 (14.5% -> 9.8%) but overcorrected run 9 (7.9% ->
13.6%): PnP yaw carries 1-2 deg run-to-run noise, so only half of it is applied (`HEAD_GAZE_GAIN =
0.5`, v0.1.18; live `--verify` for k = 0.5 not yet re-measured).

Fourth live round (run 10, k = 0.5 model, invalid session):

| Stage | Result |
| --- | --- |
| Calibration run 10 | `COMMIT ok` (54 samples) but no gaze signal: iris x stayed in -0.03..-0.07 rad for every target (right-left column difference -0.048 rad vs 0.26-0.31 rad in good runs), head yaw +4..+15 deg and roll -3..-11 deg the whole time |
| Offline least-squares residual | 0.384 (good runs: 0.079 and 0.121); vertical drop bottom-top +0.043 rad (good: -0.04..-0.08) |
| `--verify` | mean 49.6%, max 89.7% - expected for a map fitted to noise |
| Follow-up | the bad calibration was deleted from `%LOCALAPPDATA%\OpticBus\calibration.bin`; `GazeCalibration::fit` now rejects such sessions (`Degenerate` / `PoorFit`, v0.1.22) and the calibration window shows the reason |

Fifth live round (run 11, k = 0.5 model, valid session):

| Stage | Result |
| --- | --- |
| Calibration run 11 (54 samples, `COMMIT ok`) | residual 0.096, right-left world-gaze separation +0.383 rad, bottom-top drop -0.054 rad (all well inside the v0.1.22 gate); offline LOTO CV 15.8% / target-mean 14.7% / worst 24.0% |
| `--verify` | **mean 9.9%, max 23.1%** - best of the four valid rounds (13.7% / 19.9% / 16.6% / 9.9%) and in line with the offline k = 0.5 prediction (~9.5%) |
| Per-target errors (u, v) | t0 +0.194/+0.005, t1 +0.018/-0.053, t2 -0.072/+0.054, t3 +0.073/-0.048, t4 +0.032/-0.031, t5 -0.022/-0.038, t6 +0.196/-0.122, t7 +0.130/+0.004, t8 +0.010/+0.014 |

Verdict: usable as a coarse "which part of the screen" attention signal (horizontal ~1/8 screen,
vertical ~1/5 screen); not pointer-grade. Mean error across the four valid live rounds is 13.7% / 19.9% /
16.6% / 9.9% - the run-to-run spread is dominated by the vertical signal amplitude and the PnP head-pose
noise, not by the model. Accuracy work stops here; the remaining levers are sensor-grade (IR camera)
or an appearance-based gaze network, neither of which fits the current asset budget.

## 5e. Three-minute soak (HeadEye, 10800 frames)

Command: `optic-host.exe --sla 10800` with a 5 s sampler on the process (`soak_head.csv`).

| Metric | Result |
| --- | --- |
| Frames / telemetry | 10800 frames, 10772 valid telemetry (99.7%), 858 detect + 9942 landmark frames |
| Frame rate | 60.0 fps effective over 185.7 s, no camera drop, no crash |
| Memory | 73.6 MB WS / 63.9 MB private at 5 s -> 73.7 / 63.7 MB at 180 s (peak 75.1 / 65.1); flat, no leak |
| Threads | 22-29 (shared ORT pool + camera/MF threads) |
| Latency under desktop load | crop mean 410.7 us (p99 1208), e2e mean 10.01 ms / p99 15.26 ms, interval p50 14.6 ms -> **SLA verdict FAIL** (gate: crop <= 400 us, e2e < 10 ms mean / < 14 ms p99) |
| Same host, idle 60-frame run | crop mean 179.8 us, e2e mean 5.56 ms / p99 10.26 ms -> PASS |

The gate is a load-sensitive budget: on an idle machine HeadEye e2e is 5.6 ms mean, while with the
desktop busy (browser + Capy UI + the sampler) the same binary measures 10.0 ms mean and trips the
gate. Recorded as-is; the soak's purpose was leak/stability evidence, which is clean.

Harness (`scripts/soak.ps1`, v0.1.25):

```
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1 -Frames 1800 -IntervalSec 2 -Modality head
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1 -Csv D:\tmp\soak.csv -RequirePass
```

Parameters: `-Exe` (default `target\release\optic-host.exe`), `-Frames` (default 10800 = ~3 min at
60 fps), `-IntervalSec` (default 5), `-Modality head|guard|hand`, `-WorkDir`, `-Csv` (default
`%TEMP%\optic_soak.csv`, columns `t_s,ws_mb,priv_mb,threads`), `-KeepHost` (do not stop a running
host first) and `-RequirePass` (exit code 2 when the host prints `verdict: FAIL`). The script prints
elapsed time, exit code, max working set / private bytes / threads, the first-to-last memory drift
and the host's SLA report tail. It opens the real camera, so close other camera apps first.
Mechanics were verified against a stub binary (4 samples, drift line, verdict parse, exit code);
the script has not yet been run against the camera in this round (`[live]` item 8.3).

## 5f. Offline gaze-model evaluation (runs 7 / 8 / 9 / 11)

Tool: `scripts/eval_gaze.py` (Python 3.12 + numpy + onnxruntime). It recomputes the host's
calibration features from a landmark dump (`OPTIC_CALIB_LANDMARKS`) by mirroring the Rust math:
iris-offset gaze (`backproject_eyes` + `gaze_angles`), the 16-point PnP head pose
(`solve_head_pose` / `head_euler_deg` + 2D fallback), blendshape features through
`models/face_blendshapes.onnx`, `world = raw + k * radians(head)` with `k = 0.5`, and the
8-feature column-normalised ridge with feature clamping and output clamp.

Faithfulness check on the four calibration dumps: the Python `raw` matches the host's own
`SAMPLE` trace lines to <= 0.004 deg and `head` to <= 0.10 deg (f32 vs f64 rounding). Fitting
run 11's dump and predicting its verify dump gives 9.8% target-mean / 24.8% worst against the
live `--verify` readout of 9.9% / 23.1%.

```
python scripts/eval_gaze.py --calib calib_lm11.txt calib_trace11.log --verify verify_lm6.txt --candidates
```

| Run | LOTO sample / target-mean / worst (k=0.5, lambda=1e-3) | Cross-run: fit calib -> verify |
| --- | --- | --- |
| 7 | 12.5% / 11.1% / 20.0% | - |
| 8 | 19.2% / 17.7% / 35.1% | - |
| 9 | 10.1% / 8.4% / 22.0% | 11.7% / 10.3% / 19.7% (`verify_lm4`) |
| 11 | 14.9% / 14.2% / 21.1% | 11.5% / 9.8% / 24.8% (`verify_lm6`) |

Candidate experiments (decision rule from the round-2 plan, workspace `OpticBus-下一个15小时自主工作计划.md`: adopt only if consistently better on
>= 2 runs and never worse). The cross-session column fits each of the four calibration dumps and
predicts both verify dumps (8 pairs: calib 7/8/9/11 -> verify 4/6).

| Candidate | LOTO target-mean runs 7/8/9/11 (mean) | Cross-session: mean / worst-of-worst | Verdict |
| --- | --- | --- | --- |
| base8 (current) | 11.1 / 17.7 / 8.4 / 14.2 (12.8) | 13.6 / 40.5 | baseline |
| + world_x^2, world_y^2 | 10.8 / 15.4 / 7.4 / 14.8 (12.1) | 14.0 / 41.1 | better LOTO on 3 runs, worse cross-session and run 11 -> reject |
| + world_x^2, world_y^2, world_x*world_y | 12.6 / 17.0 / 8.6 / 13.2 (12.9) | 13.7 / 41.6 | mixed -> reject |
| per-axis (u: wx, look_x; v: wy, look_y, squint, brow) | 9.4 / 14.7 / 8.6 / 13.7 (11.6) | 13.3 / 34.2 | better on only 3/8 pairs (e.g. calib7->verify6 9.8 -> 15.5) -> reject |
| gaze + lids (5 features) | 12.1 / 18.7 / 9.1 / 15.8 (13.9) | - | worse on every run -> reject |
| + yaw, pitch | 9.9 / 18.0 / 7.6 / 14.5 (12.5) | calib9->verify4 10.3 -> 17.7 | head terms do not generalise -> reject |
| k = 0 (no head compensation) | 11.3 / 17.6 / 8.8 / 14.1 (12.9) | 12.4 / 36.4 | better on 6/8 pairs by ~1% absolute, LOTO unchanged -> not worth an OGCL bump + live round |
| lambda = 1e-2 | 12.7 / 19.4 / 10.1 / 13.8 (14.0) | 12.4 / 32.4 | LOTO worse on 3 runs -> reject |

Conclusion: no candidate meets the rule, so the model stays `base8` (OGCL v6, k = 0.5,
lambda = 1e-3). The spread between candidates (~ +-2% absolute) is within the session-to-session
noise of a 54-sample calibration, and the residual error sits on the left column (t0 / t6), not
in the feature set.

### Region hits (round 3)

`scripts/eval_gaze.py` now prints 3x3 region hits (`region hits h/9`) next to the percentage
errors: a target hits when the mean prediction lands in the target's own cell of the 3x3 grid
(row-major, same rule as `optic-gaze-calibrate::region_of`).

| Run | LOTO region hits (9 targets) | In-session cross-run | Region hits | Mean / worst error |
| --- | --- | --- | --- | --- |
| 7 | 9/9 | - | - | - |
| 8 | 5/9 | - | - | - |
| 9 | 9/9 | calib9 -> verify4 | 9/9 | 10.3% / 19.7% |
| 11 | 9/9 | calib11 -> verify6 | 9/9 | 9.8% / 24.8% |

Cross-session matrix (fit the calibration of one run, predict the verify dump of another):

| fit \ verify | verify4 (run 9 session) | verify6 (run 11 session) |
| --- | --- | --- |
| calib7 | 9/9 | 9/9 |
| calib8 | 3/9 | 9/9 |
| calib9 | 9/9 | 8/9 |
| calib11 | 3/9 | 9/9 |

Within the session that produced the calibration every target lands in its own region
(calib9 -> verify4, calib11 -> verify6), and 6 of the 8 cross-session pairs hit at least 8/9.
The two failing pairs (fit run 8 or run 11, test on run 4's verify dump) collapse to 3/9 with a
23% mean error: a calibration taken in a different session (pose / glasses position) can shift by
about one region. That is the quantified "screen-region-grade, not pointer-grade" statement.

Round-3 live pair (2026-12-31, `lm_calib_r3.txt` -> `lm_verify_r3b.txt`, same session): LOTO
target-mean 8.5% / worst 16.2% / region 9/9; cross-run target-mean 11.4% / worst 22.2% / region
8/9, matching the live `--verify` readout of 10.8% / 18.4% / 8/9 (section 8.12).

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

## 8. Round 3 (v1.1.0, 2026-12-31)

Round-3 changes (v0.1.30 - v0.1.34) and how they were verified. Everything here was measured on
the same laptop without the live camera; the `[live]` items wait for the user (round-3 plan track 7, workspace `OpticBus-第三个15小时自主工作计划.md`).

### 8.1 Lint and tests

- `cargo clippy --workspace --all-targets -- -D warnings` -> exit 0 (28 warnings at the start of
  the round, v0.1.31). Both CI jobs run clippy (Linux: protocol/core/audit; Windows: workspace).
- `cargo test --workspace` -> 159 tests (137 at v1.0.0), all green.
- `bash scripts/check.sh` -> all checks passed (tests, pixel bench, release host + PE gate,
  host/demo/gaze-calibrate selftests).

### 8.2 YUY2 camera path end to end

Before v0.1.30 the host only fed the pipeline when `captured.format == FrameFormat::Nv12`, so a
YUY2-only UVC camera published empty telemetry even though the YUY2 AVX2 kernels already existed.
Now `optic_core::pixel::FrameRef` unifies both packings, `optic-host::pipeline` takes `&FrameRef`,
the tray/capture loop accepts both formats, `--yuy2 PATH W H [N]` replays a raw YUY2 file and
`camera_mf::FRAME_SLACK` is 32 bytes (the YUY2 AVX2 kernel needs 24 bytes of row tail slack;
16 bytes silently fell back to scalar).

Replay of the same 1280x720 frame (`exp_auto.nv12` / `exp_auto.yuy2`, 3 iterations, release host):

| Command | conf | eye_raw_mm | euler_deg | gaze_rad | uv | blendshape_max |
| --- | --- | --- | --- | --- | --- | --- |
| `--nv12 exp_auto.nv12 1280 720 3` | 1.000 | [35.8, 28.3, 378.2] | [5.1, -7.7, -5.5] | [-0.038, -0.067] | [0.476, 0.524] | 0.745 |
| `--yuy2 exp_auto.yuy2 1280 720 3` | 1.000 | [35.7, 28.4, 377.2] | [5.2, -7.5, -5.5] | [-0.042, -0.061] | [0.474, 0.520] | 0.742 |

- `--yuy2 ... --modality guard` -> `faces 1 ... alert 1` (intruder flag set), 1.2 ms mean.
- `--yuy2 ... --modality hand` -> runs the palm path (no hand in frame: `hand_valid 0`).
- The small differences come from the 4:2:0 (NV12) vs 4:2:2 (YUY2) vertical chroma grid; the YUY2
  AVX2 kernel is bit-identical to the scalar path for vertically constant chroma
  (`nv12_and_yuy2_crops_match_for_vertically_constant_chroma`, 8 combinations).
- A live YUY2-only camera was not available (this laptop negotiates NV12); the replay substitutes.

### 8.3 Decoder / filter / pipe hardening (v0.1.32)

- `vision.rs`: YuNet skips non-finite score / box / keypoints; the face landmarker returns `None`
  on non-finite points or presence and maps non-finite aux to 0; blendshapes map non-finite to
  0.0; palm skips non-finite score or regressors; the hand landmarker returns `None` on
  non-finite landmarks / world / confidence / handedness.
- `filter.rs`: `OneEuroFilter::filter` returns the last filtered value (0.0 before any history)
  for a non-finite sample without touching the filter state.
- `ipc_pipe.rs`: `handle_client` takes the host stop flag and hangs up once it is set; a
  stopping host stops answering requests.
- 12 new boundary and randomized tests (137 -> 149, see section 1).

### 8.4 Geometry pipeline benchmark (v0.1.33)

See section 2b: the combined per-frame geometry stage is 2.34 us mean / 2.4 us p99 against the
20 us budget asserted inside `benches/geometry_pipeline.rs`; the worst case (landmarks
inconsistent with the pose model, PnP rejected, 2D fallback) is 9.1 us. The bench also exposed
that the Levenberg-Marquardt loop never exited on convergence (`if rel < 1e-9 { // converged }`
had an empty body); it now breaks.

### 8.5 Product surface (v0.1.34)

- `optic-host --status --json`: single-line JSON (hand-written, no serde) with `running`,
  `modality`, `lease_id`, `pipe_status`, `mailbox_modality`, `protocol`, `flags`, `fps` and
  `telemetry { faces, face_valid, face_conf, gaze_uv, e2e_ms, hands, intruder, frame_ts_us }`
  (or `null`); `{"running":false}` with exit code 1 when no host answered.
- `optic-gaze-calibrate --verify`: per-target `region=w->g hit=0/1` lines, a `VERIFY summary`
  line and `region hits h/9 (3x3)` in the finish message; `--selftest` reports `region_hits=9/9`.
- `TelemetryReader::wait_for_frame(timeout)` blocks for a frame newer than the last one returned.
- `scripts/eval_gaze.py --matrix-calib ... --matrix-verify ...` prints the full cross-session
  matrix (target-mean / worst error and region hits per pair) plus the summary used by the
  adoption rule; `--adopt-check` applies the `AGENT_GUARDRAILS` rule to every candidate feature
  set on the matrix. On the recorded dumps:

```
-- cross-session matrix (k=0.5, lambda=0.001; cell = target-mean / worst target, region hits) --
  fit \ verify                      verify_lm4.txt                verify_lm6.txt
  calib_lm7.txt                  11.6% / 20.8% 9/9              9.8% / 17.1% 9/9
  calib_lm8.txt                  23.0% / 40.5% 3/9              8.7% / 23.9% 9/9
  calib_lm9.txt                  10.3% / 19.7% 9/9             12.0% / 34.9% 8/9
  calib_lm11.txt                 23.3% / 31.8% 3/9              9.8% / 24.8% 9/9
  pairs 8: all-9 region hits 5, >= 8/9 hits 6; worst pair calib_lm8.txt -> verify_lm4.txt ( 23.0% mean /  40.5% worst, 3/9 regions)
```

Adoption check on the same matrix (`--adopt-check`, baseline base8, k = 0.5, lambda = 1e-3):

| Candidate | LOTO better on | Cross-session worse on | Worst delta | Region LOTO / cross | Verdict |
| --- | --- | --- | --- | --- | --- |
| base8 (current) | - | - | - | 32/36 / 59/72 | baseline |
| base8 + wx^2, wy^2 | 3/4 runs | 5/8 pairs | +8.3% | 32/36 / 61/72 | reject |
| base8 + wx^2, wy^2, wx*wy | 2/4 runs | 5/8 pairs | +8.5% | 32/36 / 62/72 | reject |
| gaze only (wx, wy) | 0/4 runs | 7/8 pairs | +13.0% | 23/36 / 47/72 | reject |
| gaze + look (4) | 1/4 runs | 8/8 pairs | +10.7% | 31/36 / 49/72 | reject |
| gaze + lids (5) | 0/4 runs | 4/8 pairs | +13.5% | 31/36 / 62/72 | reject |
| base8 + yaw, pitch | 2/4 runs | 8/8 pairs | +7.4% | 31/36 / 52/72 | reject |
| per-axis (u: wx, look_x; v: wy, look_y, squint, brow) | 3/4 runs | 5/8 pairs | +5.6% | 33/36 / 63/72 | reject |
| per-axis (u: wx, look_x, blink; v: wy, look_y, blink) | 0/4 runs | 7/8 pairs | +6.0% | 31/36 / 62/72 | reject |
| nohead (gx, gy, ...), k = 0 | 2/4 runs | 2/8 pairs | +2.0% | 31/36 / 65/72 | reject |

No candidate meets the rule (>= 2 runs better and 0 pairs worse); the model stays base8 / OGCL v6 /
k = 0.5 / lambda = 1e-3. The automation reproduces the round-2 conclusion with the region column
attached.

### 8.7 Headless replay soak (v1.1.1, no camera)

`optic-host --nv12 exp_auto.nv12 1280 720 4000` (release, real models, 4000 iterations) was
sampled every 1.5 s with `Get-Process`:

| Metric | Value |
| --- | --- |
| Wall time | 22.7 s (5.7 ms/frame) |
| `process:` mean / p50 / p99 / max | 5653 / 5527 / 8318 / 11748 us over 4000 frames |
| Working set | 53.4 MB -> 53.6 MB |
| Private bytes | 54.8 MB -> 55.0 MB |
| Frames | 4000/4000 valid (`conf 1.000`), output stable (`euler [5.3, -8.2, -5.6]`, `uv [0.481, 0.531]`) |

No growth beyond +0.2 MB over 4000 frames; this is the offline counterpart of the 3-minute live
soak (track 7).

### 8.8 CI additions (v1.1.1)

- Windows job: `--status --json` without a host must exit 1 and parse as `{"running":false}`;
  the gaze-calibrate selftest output must contain `region_hits=9/9`.
- Linux job: the benchmark step now runs both `pixel_pipeline` and `geometry_pipeline` (the
  geometry budget assertion runs in CI).
- Verified by run 52803701215 on `main` (v1.1.1): both jobs green with the new steps.

### 8.9 Live (no camera) checks (v1.1.2)

The idle tray host does not open the camera, so `--status --json` against a running host was
exercised without a live camera session:

```
start target/release/optic-host.exe   (idle, no lease -> Media Foundation not started)
optic-host.exe --status --json
{"running":true,"modality":"Idle","lease_id":0,"pipe_status":0,"mailbox_modality":"Idle","protocol":1,"flags":[],"fps":0.00,"telemetry":null}
exit code 0; ConvertFrom-Json parsed running=True, telemetry_null=True
optic-host.exe --status
optic-host: running | modality Idle | lease none | pipe status 0 | mailbox modality Idle protocol v1 flags []
  telemetry: no frame published yet (camera idle or models missing)
PostMessageW(OpticBusTrayWindow, WM_COMMAND, 2, 0) -> host exited with code 0 within ~1 s
optic-host processes left: 0
```

Additional unit tests (v1.1.2, 155 -> 159): `gaze_calib` restart keeps the committed calibration
while dropping collected samples, non-finite gaze/head and out-of-range targets are rejected,
`set_key` switches between per-key saved calibrations and `commit` without a store path keeps the
calibration in memory; `pipeline::camera_model` uses the built-in camera offset (85 mm below the
panel top edge) and fx ~ 790 px for 1280x720 at 78 deg HFOV.

### 8.6 Not verified live in this round

All of the items below were executed live with the user present on 2026-12-31; results are in
section 8.12:

- `--status --json` against a running host (idle tray host) - done.
- `--verify` with the region summary (stored calibration and a fresh in-session calibration) - done.
- 3-minute soak of the new build (`scripts/soak.ps1`, 10800 frames) - done.
- A YUY2-only live camera - not available on this laptop (the camera negotiates NV12); the
  `--yuy2` replay of the same frame substitutes.

### 8.10 Python tool self-test in CI (v1.1.3)

`scripts/eval_gaze.py --selftest` runs a numpy-only check (no models, no dumps): `region_of` on the
9 targets plus edge / out-of-range / non-finite inputs, ridge `fit`/`predict` recovering a known
linear map with feature clamping and [0, 1] output clamping, and `target_region_hits` /
`per_target_hits` on synthetic 6/9 and 9/9 cases. The Linux CI job creates a venv, installs numpy
and runs it, so the Python evaluation math is executed in CI instead of only syntax-checked.

### 8.11 Panic audit, model probe refresh, offline soak harness (v1.1.4)

**Panic audit.** Every `unwrap` / `expect` / `panic!` outside `#[cfg(test)]` in `crates/`, `apps/`
and `tests/` was listed and reviewed (28 sites):

- `pixel.rs` `Tensors`: allocation failure (`expect("tensor allocation failed")`) - abort on OOM.
- `calibration_store.rs`: `try_into().unwrap()` on a fixed 8-byte slice - cannot fail.
- `camera_mf.rs`: `sample.unwrap()` directly after `if ... || sample.is_none() { return Ok(None) }`.
- `ipc_pipe.rs`: `Mutex::lock().unwrap()` (poisoning only), `last_err.expect(...)` in a 50-iteration
  retry loop that always records an error before returning.
- `main.rs`: `partial_cmp().unwrap()` on `u64` latency samples (no NaN possible).
- benches, integration tests and the `spawn_test_host` test helper: test-only.

No `unwrap` on external input remains in the production paths.

**Model probe refresh** (`optic-host --probe-models 20`, release host v1.1.3, same models as
v1.0.0; 20 runs each, 4 intra threads):

| Model | mean | p50 | p99 |
| --- | --- | --- | --- |
| `face_detection_yunet_2026may.onnx` (Guard / HeadEye detect) | 1.78 / 2.20 ms | 1.71 / 2.07 ms | 2.09 / 3.10 ms |
| `face_landmarker_v2.onnx` | 4.65 ms | 4.56 ms | 5.51 ms |
| `face_blendshapes.onnx` | 0.67 ms | 0.66 ms | 0.73 ms |
| `palm_detection.onnx` | 4.74 ms | 4.86 ms | 5.61 ms |
| `hand_landmarker.onnx` | 1.38 ms | 1.34 ms | 1.72 ms |

`--check-models` reports all 5 models present and `onnxruntime.dll` 1.20.24 next to the host.
Same picture as v1.0.0 within run-to-run noise; the HeadEye 4 ms gap is unchanged.

**Offline soak harness.** `scripts/soak.ps1 -Replay <nv12> [-Width W -Height H]` runs the replay
pipeline without the camera, samples working set / private bytes / threads every `-IntervalSec`
into a CSV and measures drift from the first sample at or after 2 s (so model start-up is not
counted as a leak). Verified: `-Replay exp_auto.nv12 -Frames 800 -IntervalSec 1 -RequirePass` ->
5.1 s, `process: mean 5528 us p50 5436 us p99 8148 us max 12217 us over 800 frames`, working set
53.5 -> 53.6 MB, private 53.9 -> 53.9 MB, max 7 threads, `replay verdict: DONE`, exit 0.
`RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p optic-protocol -p optic-core -p opticbus-audit`
passes locally and is now a Linux CI step.

## 9. Round-3 live verification (2026-12-31, user present)

Executed on the release build (v1.1.4 host, `optic-gaze-calibrate.exe` release build) with the
laptop camera `USB2.0 HD UVC WebCam`, 1280x720 @60 fps NV12, auto exposure, user seated normally.

### 9.1 Three-minute soak (HeadEye, 10800 frames)

Command: `powershell -File scripts\soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass`
(185.7 s wall, 37 samples).

| Metric | Result |
| --- | --- |
| Frames / telemetry | 10800 frames, **10794 valid telemetry (99.9%)**, 497 detect / 10303 landmark frames |
| Frame rate | 60.0 fps effective over 185.7 s, no camera drop, no crash |
| Crop | mean 221.1 us, p50 181, p99 787, max 2219 -> PASS (<= 400 us mean) |
| e2e | mean **7494.1 us** (PASS mean < 10 ms), p50 6577, **p99 15601 us** (> 14 ms budget), max 27155 -> gate **FAIL** on p99 |
| Interval | mean 16672 us, p50 15747, p99 41091, max 71835 (bursty delivery) |
| Memory | 15 s: 73.5 MB WS / 63.3 MB private; 30-165 s: 73.6-74.0 / 63.3-63.9 (flat); 180 s: 75.7 / 65.5 (one +1.7 MB step in the last 15 s, same order as the round-2 peak 75.1 / 65.1); threads 24-30 |
| Verdict | `verdict: FAIL` (p99), exit 1 -> `-RequirePass` reports FAIL |

Same picture as round 2 (section 5e): the soak's stability evidence is clean (99.9% valid frames,
flat memory for 165 s, no crash); the e2e gate is load-sensitive - on this run the mean passed
(7.49 ms) but the p99 (15.6 ms) exceeded the 14 ms budget with the desktop and the sampling
script active. The offline 4000-frame replay soak (section 8.7) stays flat at 53.4-53.6 MB.

### 9.2 `--verify` with the previously stored calibration (run 11)

First run of the new region readout against the calibration stored earlier (run 11):

```
VERIFY summary points=9 region_hits=6/9 mean_err=0.239 max_err=0.479
```

Per-target errors: left column over-predicted (t0 +0.32/+0.36, t3 +0.21/+0.16, t6 +0.22/+0.09),
right column slightly under; the top row was predicted near the screen centre (t0 got
(0.419, 0.457) for (0.10, 0.10)). Offline check with the same two dumps (`calib_lm11.txt` ->
`verify_lm_r3.txt`): target-mean 23.7% / worst 39.6% / region 4/9, i.e. the live 23.9% matches
the offline math. Cause: session drift - this session's raw gaze amplitude was compressed
(x -9.0..+12.2 deg vs -12.0..+18.6 deg in run 11) and the mean head yaw differed by ~1.8 deg, so
a calibration from another session shifts by about one region (same effect as the cross-session
matrix in section 5f).

### 9.3 Fresh calibration + in-session `--verify`

`optic-gaze-calibrate.exe` (calibration mode): 54 samples, `COMMIT ok` (36.6 s, stability gate
active). Immediately afterwards `--verify` in the same session:

```
VERIFY target=0 want=(0.10,0.10) got=(0.170,0.006) err=(+0.070,-0.094) region=0->0 hit=1 n=6
VERIFY target=1 want=(0.50,0.10) got=(0.592,0.061) err=(+0.092,-0.039) region=1->1 hit=1 n=6
VERIFY target=2 want=(0.90,0.10) got=(0.963,0.018) err=(+0.063,-0.082) region=2->2 hit=1 n=6
VERIFY target=3 want=(0.10,0.50) got=(0.159,0.325) err=(+0.059,-0.175) region=3->0 hit=0 n=6
VERIFY target=4 want=(0.50,0.50) got=(0.594,0.370) err=(+0.094,-0.130) region=4->4 hit=1 n=6
VERIFY target=5 want=(0.90,0.50) got=(0.963,0.423) err=(+0.063,-0.077) region=5->5 hit=1 n=6
VERIFY target=6 want=(0.10,0.90) got=(0.207,0.866) err=(+0.107,-0.034) region=6->6 hit=1 n=6
VERIFY target=7 want=(0.50,0.90) got=(0.554,0.898) err=(+0.054,-0.002) region=7->7 hit=1 n=6
VERIFY target=8 want=(0.90,0.90) got=(0.899,0.943) err=(-0.001,+0.043) region=8->8 hit=1 n=6
VERIFY summary points=9 region_hits=8/9 mean_err=0.108 max_err=0.184
```

- **Region hits 8/9**, mean error **10.8%**, max **18.4%** of screen - best worst-case of the live
  rounds (previous best 9.9% mean / 23.1% max in round 2).
- The only miss is t3 (left-middle): got v = 0.325 against the 1/3 region boundary 0.333 (error
  -0.175 vertical); horizontal is within +0.06..+0.11 across all targets.
- Offline check on the same dumps: LOTO target-mean 8.5% / worst 16.2% / region 9/9; cross-run
  (fit calib -> verify) target-mean 11.4% / worst 22.2% / region 8/9 - the live readout and the
  offline model agree.
- The fresh calibration was persisted to `%LOCALAPPDATA%\OpticBus\calibration.bin` under the
  device key and is the active one.

### 9.4 `--status --json` against a running host

Each live run started the tray host (idle, no camera until the lease is taken) and queried it
before the calibrate app connected:

```
optic-host.exe --status --json
{"running":true,"modality":"Idle","lease_id":0,"pipe_status":0,"mailbox_modality":"Idle","protocol":1,"flags":[],"fps":0.00,"telemetry":null}
exit code 0
```

Both processes exited cleanly at the end of each run (calibrate window closed via `WM_CLOSE`,
tray host via `WM_COMMAND 2`; `processes left: 0`).

## 10. Offline hard-budget pass (v1.1.6, 2026-12-31, no camera)

Everything in this section was measured without opening the camera (replay of the recorded NV12
frame `exp_auto.nv12`, `--probe-models`, unit tests). Live camera / calibration / soak items are
still those of section 9 and were not re-run for this version.

### 10.1 Gates

- `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings.
- `cargo test --workspace`: **161 passed** (159 -> 161: two `sched` tests for mode parsing and
  report formatting).
- `bash scripts/check.sh`: all steps pass (tests, both benches, release host + PE network-import
  gate, host/demo/gaze-calibrate selftests).

### 10.2 Runtime upgrade: `ort 2.0.0-rc.9` -> `2.0.0-rc.10`, ONNX Runtime 1.20.24 -> 1.22.25

- `onnxruntime.dll` 1.22.25 (file version) from NuGet `microsoft.ml.onnxruntime` 1.22.1
  (`runtimes/win-x64/native/`, 12,416,032 B) placed next to `target/release/optic-host.exe`.
- `optic-host --check-models`:
  `onnxruntime.dll: next to optic-host.exe — version 1.22.25 (matches ort 2.0.0-rc.10)`;
  the five ONNX files are `[ok]`.
- rc.10 API changes in `optic-core::ort_backend` / `optic-host::pipeline`:
  `TensorRef::from_array_view((shape, input))` (borrowed, no per-frame input copy),
  `ort::inputs!` used directly (it now returns the input vector), `try_extract_tensor`,
  `ValueType::Tensor { shape, .. }`, `Session::run(&mut self)` with
  `run_image_on(&mut self.engine, ..)` so the input buffer and the session borrow disjoint fields.
  `with_prepacking(false)` added to the session builder.
- Replay telemetry on `exp_auto.nv12` (200 frames, HeadEye / Guard / Hand) matches the v1.1.5
  binary on every raw field: `conf 1.000`, `eye_raw_mm [36.3, 27.3, 384.2]`,
  `euler_deg [5.4, -7.9, -5.5]`, `gaze_rad [-0.036, -0.066]`, `uv [0.482, 0.532]`,
  `blendshape_max 0.722`, Guard `faces 1 ... alert 1`, Hand `faces 0 hands 0`. Only
  `eye_filtered_mm` differs by 0.1 mm, and it also differs between two runs of the same binary
  because the replay feeds wall-clock timestamps into the One Euro filter.
- Probe medians (3 interleaved runs of `--probe-models 60`, `OPTIC_SCHED=off`):

  | model | ORT 1.20.24 (rc.9) | ORT 1.22.25 (rc.10) |
  | --- | --- | --- |
  | `face_detection_yunet_2026may.onnx` | 1.97 ms | **1.65 ms** |
  | `face_landmarker_v2.onnx` | 5.32 ms | **5.14 ms** |
  | `face_blendshapes.onnx` | 0.81 ms | 0.86 ms |
  | `palm_detection.onnx` | 5.13 ms | 5.06 ms |
  | `hand_landmarker.onnx` | 1.64 ms | 1.55 ms |

### 10.3 Scheduling hardening (`optic-host::sched`)

- CPU-set dump on the i9-14900HX (`GetSystemCpuSetInformation`, 32 sets): logical 0-15 (8 cores
  with SMT pairs: core index 0,0 2,2 ... 14,14) have `EfficiencyClass = 1`; logical 16-31
  (16 E-cores, no SMT) have `EfficiencyClass = 0`. The module pins to the **highest** class.
  (An earlier build that picked the lowest class ran the replay at ~11 ms vs ~6.5 ms - pinned to
  E-cores.)
- `OPTIC_SCHED_LOG=1` report:
  `sched mode=high ecoqos_off=true process_prio=true thread_prio=true mmcss=true timer_1ms=true cpu=16/32 P-core sets`.
- Replay A/B (`--nv12 exp_auto.nv12 1280 720 200`, interleaved old/new, medians):

  | condition | idle p50 | idle p99 | 12-process load p50 | 12-process load p99 |
  | --- | --- | --- | --- | --- |
  | v1.1.5 binary | 7.36 ms | 12.21 ms | 13.73 ms | 20.92 ms |
  | v1.1.6, `OPTIC_SCHED=off` | 7.37 ms | 11.92 ms | 13.85 ms | 21.09 ms |
  | v1.1.6, default (`high`) | **7.07 ms** | **11.13 ms** | **11.13 ms** | **16.22 ms** |

  A second idle run: old 6.16 / 10.56 ms, new-high 5.94 / 8.72 ms; under the same load old
  14.07 / 20.56 ms, new-high 11.11 / 17.51 ms. The machine was also carrying background load
  during these runs (absolute numbers move by +-20% between moments; the interleaved pairs are the
  evidence). Step bisect (`OPTIC_SCHED_STEPS`) on a noisy run ranked `cpus` and
  `prio,threadprio` best, full set within noise.
- Peak memory during the 200-frame HeadEye replay (3 runs each): v1.1.5 58.2 MB working set /
  60.5 MB private, v1.1.6 59.9 / 59.4 MB - no change within noise.

### 10.4 Live items

Run separately afterwards, with the user present: see section 11. YUY2-only camera, lid / S0ix and
monitor identity checks were still not re-run (same constraints as section 9: the device
negotiates NV12, closing the lid ends the session).

## 11. Round-4 live verification (v1.1.6, 2026-12-31, user present)

v1.1.6 release binaries (`ort 2.0.0-rc.10` + ONNX Runtime 1.22.25, default `OPTIC_SCHED=high`),
real camera `USB2.0 HD UVC WebCam` negotiating 1280x720 @60fps NV12 with auto exposure.

### 11.1 Live camera smoke and SLA

- `--frames 180` (HeadEye): 6 detect / 174 landmark frames, **valid telemetry on 180/180**,
  `conf 1.000`, crop mean 294.8 us (p99 1014 us). `OPTIC_SCHED_LOG=1` reported
  `sched mode=high ecoqos_off=true process_prio=true thread_prio=true mmcss=true timer_1ms=true cpu=16/32 P-core sets`.
- `--sla 120` (HeadEye): 4 detect / 116 landmark, 120/120 valid; crop mean 316.7 us (p99 1507 us);
  e2e mean **7891.1 us**, p50 7772 us, p99 **12055 us**, max 15023 us; 60.3 fps; **verdict PASS**.
- `--sla 60 --modality guard`: 60/60 valid, face conf 0.933; crop mean 22.4 us; e2e mean 142.6 us,
  p99 4414 us; 60.6 fps; **verdict PASS**.
- Hand live (user present, `--frames 180 --modality hand`, run twice):
  - left hand raised: 140 detect / 40 landmark frames, **42/180 valid** telemetry,
    `right 0 conf 0.979 handedness_score 0.282`, crop mean 261.1 us;
  - right hand raised: 54 detect / 126 landmark frames, **131/180 valid** telemetry,
    `right 1 conf 0.995 handedness_score 0.948`, crop mean 212.3 us.
  Both handedness directions correct; `wrist_rel_mm` is `[0, 0, 0]` by construction (the wrist is
  the origin of the wrist-relative joint coordinates).

### 11.2 Three-minute soak (`scripts/soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass`)

```
soak finished in 185.6s exit=0 samples=37
memory: maxWS=75.2MB maxPrivate=64.7MB maxThreads=31
drift:  ws 74.7 -> 75.1 MB, private 63.5 -> 63.3 MB
pipeline (HeadEye): 360 detect / 10440 landmark frames, valid telemetry on 10800/10800
  crop      mean   178.7 us  p50    160 us  p99    511 us  max   1450 us   [PASS <= 400 us mean]
  e2e       mean  6178.9 us  p50   5915 us  p99  10172 us  max  16245 us   [PASS mean < 10000 us, p99 < 14000 us]
  interval  mean 16665.1 us  p50  13319 us  p99  41852 us  max  60994 us   [60.0 fps effective]
  verdict: PASS (capture -> crop -> inference -> publish)
```

- **10800/10800 valid frames (100%)**, 60.0 fps, **e2e p99 10.17 ms < 14 ms -> PASS** (v1.1.5 round:
  p99 15.6 ms FAIL under background load). Memory flat (ws 74.7 -> 75.1 MB, private 63.5 -> 63.3 MB,
  max 75.2 / 64.7 MB, 31 threads).
- Note: an earlier 10800-frame attempt was cut at 50 s because a concurrent 600-frame soak
  invocation killed the running host (soak.ps1 stops any running optic-host in live mode); the
  600-frame run itself passed (e2e 6.16 ms / p99 8.53 ms, 600/600 valid, ws 75.9 MB) and the clean
  10800-frame run is the one reported above.

### 11.3 Fresh calibration + in-session `--verify`

- Tray host started hidden, `--status --json` before each app run:
  `{"running":true,"modality":"Idle","lease_id":0,"pipe_status":0,"mailbox_modality":"Idle","protocol":1,"flags":[],"fps":0.00,"telemetry":null}`,
  exit code 0. Both runs ended with `processes left: 0` (calibrate closed via `WM_CLOSE`, tray host
  via `WM_COMMAND 2`).
- 9-point calibration: 54 samples (6 per target, `conf=1.000`), **`COMMIT ok`**, log 582 lines,
  54 landmark dumps; persisted to `%LOCALAPPDATA%\OpticBus\calibration.bin` (previous v1.1.5
  calibration backed up at `~/.capy/work/calibration_v115.bin`).
- In-session `--verify` (same session, new calibration):

```
VERIFY target=0 want=(0.10,0.10) got=(0.040,0.349) err=(-0.060,+0.249) region=0->3 hit=0 n=6
VERIFY target=1 want=(0.50,0.10) got=(0.514,0.292) err=(+0.014,+0.192) region=1->1 hit=1 n=6
VERIFY target=2 want=(0.90,0.10) got=(0.946,0.194) err=(+0.046,+0.094) region=2->2 hit=1 n=6
VERIFY target=3 want=(0.10,0.50) got=(0.057,0.559) err=(-0.043,+0.059) region=3->3 hit=1 n=6
VERIFY target=4 want=(0.50,0.50) got=(0.495,0.606) err=(-0.005,+0.106) region=4->4 hit=1 n=6
VERIFY target=5 want=(0.90,0.50) got=(0.868,0.629) err=(-0.032,+0.129) region=5->5 hit=1 n=6
VERIFY target=6 want=(0.10,0.90) got=(0.147,0.986) err=(+0.047,+0.086) region=6->6 hit=1 n=6
VERIFY target=7 want=(0.50,0.90) got=(0.523,0.999) err=(+0.023,+0.099) region=7->7 hit=1 n=6
VERIFY target=8 want=(0.90,0.90) got=(0.798,0.996) err=(-0.102,+0.096) region=8->8 hit=1 n=6
VERIFY summary points=9 region_hits=8/9 mean_err=0.134 max_err=0.256
```

- **Region hits 8/9**, mean error **13.4%**, max **25.6%** of screen. The single miss is t0
  (top-left): got v = 0.349 against the 1/3 boundary (vertical error +0.249); vertical remains the
  physical weak axis (eyelid follows the iris). Within the same spread as the earlier live rounds
  (13.7% / 19.9% / 16.6% / 9.9% / 10.8%; region 8/9, 9/9, 8/9). The gaze model and calibration
  math are unchanged in v1.1.6; the active calibration is the fresh v1.1.6 one.

**Second calibration round (same day, user present):**

- Calibration r2: 54 samples, `COMMIT ok` (log 548 lines). In-session `--verify` on r2:

```
VERIFY target=0 want=(0.10,0.10) got=(0.010,0.099) err=(-0.090,-0.001) region=0->0 hit=1 n=6
VERIFY target=1 want=(0.50,0.10) got=(0.369,0.138) err=(-0.131,+0.038) region=1->1 hit=1 n=6
VERIFY target=2 want=(0.90,0.10) got=(0.850,0.148) err=(-0.050,+0.048) region=2->2 hit=1 n=6
VERIFY target=3 want=(0.10,0.50) got=(0.088,0.532) err=(-0.012,+0.032) region=3->3 hit=1 n=6
VERIFY target=4 want=(0.50,0.50) got=(0.458,0.566) err=(-0.042,+0.066) region=4->4 hit=1 n=6
VERIFY target=5 want=(0.90,0.50) got=(0.886,0.529) err=(-0.014,+0.029) region=5->5 hit=1 n=6
VERIFY target=6 want=(0.10,0.90) got=(0.135,0.649) err=(+0.035,-0.251) region=6->3 hit=0 n=6
VERIFY target=7 want=(0.50,0.90) got=(0.494,0.675) err=(-0.006,-0.225) region=7->7 hit=1 n=6
VERIFY target=8 want=(0.90,0.90) got=(0.790,0.652) err=(-0.110,-0.248) region=8->5 hit=0 n=6
VERIFY summary points=9 region_hits=7/9 mean_err=0.132 max_err=0.271
```

  **Region hits 7/9**, mean 13.2%, max 27.1%: the bottom row (v=0.90) collapsed to v~0.65-0.68
  (vertical error -0.22..-0.25), while round 1 had missed only the top-left point.
- Offline cross-session matrix (`scripts/eval_gaze.py --matrix-calib ... --matrix-verify ...`,
  k=0.5, lambda=1e-3; target-mean / worst / region hits):

  | fit \ verify | `lm_verify_v116` (r1) | `lm_verify_v116_r2` (r2) |
  | --- | --- | --- |
  | `lm_calib_v116` (r1) | 14.0% / 26.2% **8/9** | 13.6% / 20.4% **8/9** |
  | `lm_calib_v116_r2` (r2) | 33.1% / 57.6% 4/9 | 13.7% / 29.2% 8/9 |
  | `calib_lm11` (v1.1.5) | 40.1% / 60.2% 2/9 | 18.7% / 27.9% 7/9 |

  The r1 calibration generalises (8/9 on both verify sessions); r2 is as good in-session but
  drifts badly onto the r1 verify session (4/9). **Active calibration restored to r1**
  (`calibration_v116_r1.bin`, sha256 `7f993e10...`; r2 kept as `calibration_v116_r2.bin`,
  v1.1.5 as `calibration_v115.bin`). Same spread as earlier rounds (10.8-13.7% mean, 7-9/9
  regions): vertical gaze remains the limiting axis.

### 11.4 Not done in this round

- YUY2-only camera (device negotiates NV12), lid / S0ix and monitor identity hash (session
  constraints unchanged).

## 12. Round-5: FaceMesh 192 + classical iris — HeadEye under 4 ms (v1.1.7, 2026-12-31, user present)

Default HeadEye landmarker is now `face_mesh_192.onnx` (468 points, 192x192 NCHW RGB) plus a
classical iris detector (`optic-core::vision::iris_centre_from_luma`: 96x96 bilinear luma crop
around the 16 eye-contour landmarks, 12th-percentile dark-region centroid, contrast gate); the ten
iris slots are synthesised as centre + four-point ring for geometry and the blendshape MLP.
`OPTIC_FACE_MODEL=v2` keeps the old 478-point `face_landmarker_v2.onnx` as fallback.

### 12.1 Offline validation (no camera)

- Iris accuracy on 24 eye-open frames (12 + 12, glasses on) and 57 frames of a 5-direction gaze
  sweep: dark-centroid vs 478-model iris centre residual after constant bias mean **1.1-1.3 px**
  (p95 2.9-3.0, max 4.8-6.5), motion range x 12.2 vs 12.4 / 27.8 vs 29.3 px and y 14.7 vs 14.5 /
  14.6 vs 14.7 px, phase-mean correlation 0.99-1.00. On the dark half-closed recording
  (`exp_auto.png`) the error was 6.8 / 4.8 px (still detected, contrast 24-28).
- 9-target capture simulation (108 frames x 2 runs, frames from the last 0.5 s of each hold,
  blink frames dropped): 478 baseline LOTO 10.7% / 8/9, cross-run 18.4% / 5/9; 192+CV LOTO 13.8% /
  7/9, cross-run 16.2% / 8/9 - same accuracy class, noisier raw angles (eye-corner jitter).
- 468-point agreement between the two models on the converged crop: mean 2.65 px, p95 5.9 px.
- Replay `--nv12 exp_auto.nv12 1280 720 200` (`OPTIC_SCHED=off`): v2 mean 6.21 ms / p50 6.07 /
  p99 9.54 ms; mesh192 mean **2.98 ms** / p50 2.82 / p99 5.43 ms (same moment; under a later
  loaded moment 4.92 vs 10.82 ms - ratio ~2.2x). Telemetry: `conf 1.000`, `eye_raw_mm`
  [35.2, 25.8, 397.9], `euler_deg` [5.6, -5.1, -5.8], `blendshape_max` 0.696 (v2: 0.722).
- `--probe-models 60`: `face_mesh_192.onnx` **1.54 ms** mean (p99 1.84) vs `face_landmarker_v2.onnx`
  4.88 ms (p99 5.67); blendshapes 0.73 ms.
- `cargo test --workspace`: **164 passed** (161 -> 164: mesh192 decoder, classical iris synthetic
  disc, head/eye table switch); clippy 0; `scripts/check.sh` all green.

### 12.2 Live verification (user present, 1280x720@60 NV12, default mesh192)

- `--frames 180`: 6 detect / 174 landmark frames, **180/180 valid**, `conf 1.000`, crop 119.4 us.
- `--sla 120`: 120/120 valid; crop 124.3 us; **e2e mean 3117.8 us, p50 2973 us, p99 7400 us, max
  8332 us**; 60.4 fps; PASS (v2 same session earlier: 7.89 ms mean / 12.06 ms p99).
- 9-point calibration: 54 samples, `COMMIT ok`; in-session `--verify`:

```
VERIFY target=0 want=(0.10,0.10) got=(0.084,0.186) err=(-0.016,+0.086) region=0->0 hit=1 n=6
VERIFY target=1 want=(0.50,0.10) got=(0.473,0.064) err=(-0.027,-0.036) region=1->1 hit=1 n=6
VERIFY target=2 want=(0.90,0.10) got=(0.934,0.142) err=(+0.034,+0.042) region=2->2 hit=1 n=6
VERIFY target=3 want=(0.10,0.50) got=(0.135,0.463) err=(+0.035,-0.037) region=3->3 hit=1 n=6
VERIFY target=4 want=(0.50,0.50) got=(0.554,0.465) err=(+0.054,-0.035) region=4->4 hit=1 n=6
VERIFY target=5 want=(0.90,0.50) got=(0.931,0.576) err=(+0.031,+0.076) region=5->5 hit=1 n=6
VERIFY target=6 want=(0.10,0.90) got=(0.166,0.916) err=(+0.066,+0.016) region=6->6 hit=1 n=6
VERIFY target=7 want=(0.50,0.90) got=(0.492,0.985) err=(-0.008,+0.085) region=7->7 hit=1 n=6
VERIFY target=8 want=(0.90,0.90) got=(0.792,0.969) err=(-0.108,+0.069) region=8->8 hit=1 n=6
VERIFY summary points=9 region_hits=9/9 mean_err=0.074 max_err=0.128
```

  **9/9 regions, 7.4% mean / 12.8% max** - best of all rounds (previous best 8/9, 10.8% / 18.4%).
  The active stored calibration is this mesh192 one (`%LOCALAPPDATA%\OpticBus\calibration.bin`);
  the v2 calibration is kept at `~/.capy/work/calibration_v116_r1.bin` (recalibrate when switching
  back to `OPTIC_FACE_MODEL=v2`).
- Three-minute soak (`soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass`):

```
soak finished in 185.6s exit=0 samples=37
memory: maxWS=68.3MB maxPrivate=54.6MB maxThreads=30
drift:  ws 68.3 -> 54.2 MB, private 53.9 -> 53.3 MB
pipeline (HeadEye): 363 detect / 10437 landmark frames, valid telemetry on 10798/10800
  crop      mean   114.4 us  p50     97 us  p99    467 us  max    871 us   [PASS <= 400 us mean]
  e2e       mean  3070.6 us  p50   2965 us  p99   5296 us  max   9243 us   [PASS mean < 10000 us, p99 < 14000 us]
  interval  mean 16664.7 us  p50   4458 us  p99  66102 us  max  75036 us   [60.0 fps effective]
  verdict: PASS (capture -> crop -> inference -> publish)
```

  **10798/10800 valid (99.98%)**, 60.0 fps, crop 114.4 us, **e2e mean 3.07 ms / p50 2.97 ms / p99
  5.30 ms** (v1.1.6 soak with v2: 6.18 / 5.92 / 10.17 ms), max 9.24 ms; memory peak **68.3 MB
  working set / 54.6 MB private** (v1.1.6: 75.2 / 64.7 MB) settling at 54.2 / 53.3 MB - ~7-10 MB
  lower thanks to the smaller landmarker session, still above the 45 MB sketch budget.
- Degradation path: if the iris detector fails (blink / low contrast) the frame keeps the PnP head
  pose and blendshapes but reports no gaze; not yet exercised live with a deliberate blink test
  (the 180-frame and soak runs lost only 2 of 10800 frames).
- Not re-run: YUY2-only camera (device negotiates NV12), lid / S0ix, monitor identity hash.

## 13. Round-6: minimal ORT + ORT-format models + shared arena (v1.1.8, 2026-12-31)

Goal: cut the remaining memory gap (45 MB budget) without losing the v1.1.7 latency win.

### 13.1 Build

- ORT 1.22.1 source built with `--minimal_build extended --include_ops_by_config
  required_operators_and_types.config --enable_reduced_operator_type_support --disable_ml_ops
  --skip_tests --skip_submodule_sync --cmake_generator Ninja --config Release --build_shared_lib`.
  Upstream v1.22.1 is missing `cmake/external/onnx_minimal.cmake` (issue #25796); copied the file
  from v1.22.0. CMake deps were pre-fetched into `mirror/` (22 archives, SHA1-verified).
  Result: `onnxruntime.dll` **3,211,264 B** (stock NuGet 1.22.25: 12,416,032 B, -73%).
- A minimal build rejects `.onnx` (`ONNX format model is not supported in this build`). Converted
  the 6 models with ORT 1.22.1 `convert_onnx_models_to_ort --optimization_style Fixed
  --target_platform amd64 --enable_type_reduction`. Without `--target_platform amd64` the NCHWc
  transformer is skipped and Conv models run 3-7x slower (YuNet 4.26 vs 1.34 ms, palm 13.9 vs
  4.3 ms, hand 10.2 vs 1.3 ms); with it the ops config gains `com.microsoft.nchwc`
  Conv/GlobalAveragePool/MaxPool/ReorderInput/ReorderOutput/Upsample.
- `optic-core::models::model_path` resolves `<stem>.ort` first, else `<stem>.onnx`; the minimal
  DLL needs `.ort`, the stock DLL accepts either.
- Arena: default `shared` registers one environment CPU arena (`CreateArenaCfg` max_mem=0,
  `arena_extend_strategy=kSameAsRequested`, defaults for chunk sizes; `CreateCpuMemoryInfo`
  arena/default; `CreateAndRegisterAllocator`) used by all sessions through
  `session.use_env_allocators=1`; `OPTIC_ORT_ARENA=per|session|separate` = per-session arena,
  `off|0|false|disable` = no arena.
- Capture-side experiments (both reverted): `MF_READWRITE_DISABLE_CONVERTERS=1` made
  `MFCreateSourceReaderFromMediaSource` / camera open fail with `0x80070057`; `MF_SOURCE_READER_DISABLE_DXVA=1`
  had no effect on live WS/private (47.5-47.7 / 29.3-29.4 MB) or crop.

### 13.2 Offline (no camera)

Replay `--nv12 exp_auto.nv12 1280 720 600`, 2 interleaved reps per config, same exe:

| Config | peak WS | peak private | e2e mean | p99 |
| --- | --- | --- | --- | --- |
| stock DLL + `.onnx` | 50.1-50.4 MB | 44.2-45.2 MB | 2456-2469 us | 4.3-4.5 ms |
| minimal DLL + `.ort`, per-session arena | 34.1 MB | 33.8 MB | 2515-2549 us | 4.62 ms |
| minimal DLL + `.ort`, **shared arena (default)** | **30.9 MB** | **23.4 MB** | 2587-2671 us | 4.67-5.07 ms |
| minimal DLL + `.ort`, arena off | 28.2-31.9 MB | 22.1-25.1 MB | 3065-3365 us | 8.8-9.7 ms |

Telemetry identical to stock: `eye_raw_mm [35.2, 25.8, 397.9]`, `gaze_rad [-0.150, 0.017]`,
`euler_deg [5.6, -5.1, -5.8]`, `blendshape_max 0.575`. Probe 60: Guard 1.40, HeadEye YuNet 1.39,
FaceMesh 192 1.48, blendshape 0.71, palm 4.31, hand 1.31 ms (stock 1.34 / 1.42 / 0.71 / 4.39 / 1.39).

### 13.3 Live (user present)

- `--frames 180`: 180/180 valid, crop 98.5 us.
- `--sla 120` (shared arena): 120/120 valid, crop 115.2 us, **e2e mean 2858.0 / p50 2755 / p99 4929 /
  max 6140 us**, 60.5 fps, PASS. `OPTIC_ORT_ARENA=per` A/B: 2692.8 / 2586 / 4560 / 7138 us PASS.
- Three-minute soak (shared arena, default):

```
soak finished in 185.6s exit=0 samples=37
memory: maxWS=51.3MB maxPrivate=32.9MB maxThreads=29
drift:  ws 51 -> 51.2 MB, private 32.5 -> 32.7 MB
pipeline (HeadEye): 366 detect / 10434 landmark frames, valid telemetry on 10799/10800
  crop      mean   100.5 us  p50     87 us  p99    421 us  max   1183 us   [PASS <= 400 us mean]
  e2e       mean  2690.2 us  p50   2612 us  p99   4549 us  max   9612 us   [PASS mean < 10000 us, p99 < 14000 us]
  interval  mean 16666.0 us  p50   3688 us  p99  70281 us  max  75392 us   [60.0 fps effective]
  verdict: PASS (capture -> crop -> inference -> publish)
```

  **10799/10800 valid (99.99%)**, 60.0 fps, **e2e 2.69 ms mean / p99 4.55 ms**, memory peak
  **51.3 MB WS / 32.9 MB private** (v1.1.7: 68.3 / 54.6 MB). Private memory is now under the 45 MB
  budget; working set (RSS) is still ~6 MB over.
- Arena-off soak (`OPTIC_ORT_ARENA=off`): maxWS 54.4 MB / maxPrivate 36.2 MB (drift 47.9-49.9 /
  29.6-31.8), e2e mean 2959.2 / p50 2472 / p99 8184 / max 10156 us, 10588/10800 valid - not the
  default (p99 worse, soak WS peak not lower).
- Gaze verify on the stored calibration: 6/9 regions, mean 22.2% / max 50.6% (bottom row targets
  predicted y 0.40-0.55). Stock DLL + `.onnx` A/B immediately after: 7/9, 16.6% / 31.5% - the
  degradation is posture/calibration drift, not the minimal build (offline replay is bit-identical).
  The active calibration file (15:19 mesh192) was not modified; v1.1.7's same-calibration verify
  scored 9/9 / 7.4%.
- Not exercised: deliberate blink / low-contrast live test of the iris-failure path.

## 14. Round-7: session drift correction + calibration capture upgrades (v1.1.9, 2026-12-31)

### 14.1 What shipped

- **A — session drift correction.** `optic-core::geometry`: `DriftCorrection { x: [gain, offset], y: [gain, offset] }`
  (identity, `is_identity`, `apply` clamped to [0, 1], least-squares `fit(predicted, target)` per axis),
  `DriftError { TooFewSamples, Degenerate(axis), GainOutOfRange, NoCalibration }`, constants
  `DRIFT_MIN_SAMPLES = 5`, `DRIFT_MIN_SPAN = 0.25`, `DRIFT_MIN_GAIN = 0.5`, `DRIFT_MAX_GAIN = 2.5`, and
  `GazeMapping { calibration, drift }` (`predict` = `calibration.predict_unclamped` → `drift.apply` → clamp).
  `gaze_calib`: per-slot reference posture `[yaw, pitch, roll, eye_distance_mm]`, `commit` records the
  mean reference posture as store metadata, `commit_drift` fits against the active calibration without
  touching the store, `clear_drift` resets to identity; `reload`/`clear`/`commit` reset drift.
  Protocol: `ControlOp::CommitGazeDrift = 9`, `ClearGazeDrift = 10` (frozen layouts unchanged,
  `PROTOCOL_VERSION = 1`), status flags `GAZE_DRIFT_ACTIVE = 1<<4`, `GAZE_POSE_OFFSET = 1<<5`
  (thresholds `POSE_OFFSET_YAW_DEG = 3.0`, `PITCH = 2.5`, `ROLL = 4.0`, `DISTANCE_REL = 0.12`);
  `optic-client` adds `commit_gaze_drift` / `clear_gaze_drift` on `OpticClient` and `LeaseGuard`.
  Host publishes flags via `HostState::gaze_flags(Some(&frame))` in both capture loops and after control ops.
- **B — calibration capture upgrades.** Calibration store v3: each entry is `key (8 B) + meta (16 B:
  head_euler_deg[3] + eye_distance_mm) + OGCL`; v2 files still load without meta; non-finite meta or
  negative distance is `Corrupt`. `optic-gaze-calibrate`: `Flow::with_targets(targets, samples_per_target)`;
  `--dense` = 15-point 5×3 grid ×6 = 90 samples (≤ `MAX_SAMPLES = 128`, was 64); `--drift` = 5-point
  corners+centre ×6 = 30 samples committing via `CommitGazeDrift` (log tag `DRIFT COMMIT`); `--drift-clear`
  headless clear; live guidance overlay (face width px target 240–310, eye distance mm, head euler ±8°
  guide, drift-active and pose-offset warnings); trace lines append `face_px / eye_z / flags`.
- **Protocol test:** `crates/optic-protocol/tests/layout.rs::drift_control_ops_decode_and_gaze_flags_are_distinct`
  checks all 10 ops round-trip, 9/10 values, unknown 0/11/255 rejected, flag bits and status-word packing.

### 14.2 Tests and selftests

- `cargo test --workspace`: **174 passed** (client 9, core 72 + pnp 1, gaze-calibrate 8, host 66 + bin 3,
  demo 5, protocol layout 4, audit 6). New: `geometry` drift fit/reject/mapping (3), `calibration_store`
  meta round-trip + v2 legacy load (2), `gaze_calib` reference posture + drift commit/reset (2),
  protocol op/flags (1), `gaze-calibrate` grid/custom flow (1); `ipc_pipe` malformed-op test updated for
  ops 9/10 (unknown op now 11).
- `cargo clippy --workspace --all-targets -- -D warnings`: 0.
- `bash scripts/check.sh`: all green, including host `--selftest`:
  `selftest ok: lease acquire/publish/read/release` +
  `calibration selftest ok: 5 samples paired, committed, persisted, drift-corrected and cleared`
  (also asserts `active_meta().is_some()`, drift non-identity after `CommitGazeDrift`, calibration kept,
  identity after `ClearGazeDrift`), demo selftest and
  `gaze-calibrate selftest ok: targets=9 samples_per_target=6 total_samples=54 retries_on_miss=1 region_hits=9/9`
  (plus asserts drift 5×6 and dense 15×6 contiguous slot ranges).

### 14.3 Live A/B (user present, 2026-12-31, minimal ORT DLL + `.ort` + shared arena)

The v2 calibration file (158 B, 15:19) was loaded by the new host at start (status flags
`gaze_calibrated` only, v2 read compatibility confirmed live), then replaced by fresh v1.1.9
calibrations during the tests (174 B v3 with meta).

1. **9-point fresh calibration (54 samples `COMMIT ok`, store v3)** → status `gaze_calibrated`
   (then `gaze_pose_offset` when the live head pitch differed >2.5° from the recorded mean).
2. **`--drift` 5-point (30 samples `DRIFT COMMIT ok`)** in the same host session → status flags
   `["gaze_calibrated","gaze_drift_active","gaze_pose_offset"]`, e2e 2.856 ms → **`--verify` 9/9
   regions, mean 14.0% / max 19.8%** (per-target errors: x −0.18..+0.12, y +0.04..+0.20).
3. **`--dense` 15-point fresh calibration (90 samples `COMMIT ok`)** → status `gaze_calibrated` →
   **`--verify` 4/9, mean 22.3% / max 34.9%** (x +0.06..+0.33 shifted right; dense samples show the
   bottom-row horizontal response collapsing: raw x range −0.161..+0.034 vs −0.269..+0.101 top row,
   and head pitch drifting +4.8° → +7.4° over the ~65 s capture).
4. **Same session `--drift` 5-point → `--verify`**: **9/9 regions, mean 8.5% / max 23.9%**
   (per-target errors within ±0.13 except bottom-right −0.21 y). This is the strongest live evidence
   for A: a 30-sample drift fit rescues a poorly aligned dense calibration to 9/9 and 8.5%.

`--dense` is kept as an optional experimental mode; the default remains the 9-point grid. The
headless `--drift-clear` CLI path is covered by the host selftest round-trip (live CLI not exercised).

**Follow-up live regression (same day, after the v1.1.9 release commit):**

- Fresh 9-point calibration (54 samples) → `--drift` (30 samples, flags `gaze_calibrated +
  gaze_drift_active`, no pose offset) → `--verify`: **3/9, mean 26.3% / max 45.5%** this round.
  The calibration samples had a much weaker vertical signal than the earlier run (raw y span
  ~0.12 rad: top row +0.10, middle +0.06, bottom +0.01; the log-only fit residual was 23.6%), so
  the fitted vertical slope is ~8.5/rad and tiny posture differences shift y by 0.2–0.3. This is
  the known vertical physical limit / run-to-run variance, not a code regression; the drift fit
  itself succeeded and the status flags were correct.
- `--sla 120`: 120/120 valid, crop mean 99.9 us / p99 406 us, **e2e mean 2560.3 / p50 2465 /
  p99 4501 / max 6301 us**, 60.5 fps, PASS.
- Three-minute soak (10800 frames): 185.6 s, **10800/10800 valid**, 60.0 fps, crop 96.7 us,
  **e2e mean 2551.1 / p50 2488 / p99 4327 / max 6075 us**, PASS; memory **52.6 MB WS / 35.2 MB
  private / 27 threads** (drift 50.7 → 52.6 WS, 32.3 → 34.0 private) — same ballpark as v1.1.8
  (51.3 / 32.9), no drift-path regression; WS still ~7.6 MB over the 45 MB budget, private under.
- **Recalibration after a rest** (9-point, 54 samples → `--drift` 30 samples → `--verify` in one
  host session): calibration samples had a healthy signal again (raw x span 0.497 rad, raw y span
  0.201 rad; log-only fit residual 15.6%), status flags `gaze_calibrated + gaze_drift_active` (no
  pose offset), and `--verify` scored **9/9 regions, mean 7.4% / max 14.5%** — ties the best
  v1.1.7 result and confirms the earlier 3/9 round was signal variance, not a regression. The
  stored calibration (v3, 174 B) is now this run.
- Blink / eye-cover degradation test (two 18 s `--check` traces, user asked to close/cover eyes
  for ~5 s): 273 and 275 trace frames, all `valid=1 conf=1.000`, `raw` never (0,0), `uv` never
  (0.5,0.5). The classical iris detector still returns a dark-region centre with closed eyes
  (eyelid/lash shadow clears `MIN_CONTRAST = 8`), so ordinary eye closure does **not** enter the
  fallback path (`gaze_confidence = 0`, `raw = (0,0)`, `uv = (0.5,0.5)`, head pose and
  blendshapes kept). That fallback remains covered by the `iris_centre_from_luma` flat-luma unit
  test; triggering it live would need a low-contrast/defocused image with the face still tracked.

### 14.4 Offline C — head-pose normalization / feature evaluation (existing data)

`scripts/eval_gaze.py --matrix-calib lm_calib_{mesh192_r1,r3,v116,v116_r2}.txt --matrix-verify
lm_{verify_mesh192_r1,mesh192_ort2,stock_verify,verify_r3b,verify_v116,verify_v116_r2}.txt --adopt-check`:

- Cross-session matrix (k=0.5, λ=1e-3, 24 pairs): only 2 pairs reach 9/9 regions, 7 reach ≥8/9;
  same-posture pairs score 8.3–14.0% / 8–9 hits while posture-drifted pairs score 13–44% / 3–8 hits.
- Adoption rule (better on ≥2 calib runs, never worse on any cross-session pair): baseline `base8`
  is the only candidate with 0 worse pairs; `base8 + wx2,wy2`, `+ wx2,wy2,wxwy`, gaze-only,
  gaze+look, gaze+lids, `base8 + yaw,pitch`, per-axis u/v sets, and no-head k=0 are all **reject**
  (worst deltas +4.1%..+23.8%).
- `--candidates` on mesh192_r1 → verify_mesh192_r1: k sweep 0.00–1.00 changes cross target-mean
  only 8.1%–8.7% (LOTO 10.7%–11.2%); λ sweep 1e-6–1 gives best target-mean 10.5%–11.6% LOTO at
  λ ≤ 1e-2 but no consistent cross-run winner; k=0.5 sits in the flat same-posture optimum.
- Log-level head-pose experiments (`~/.capy/work/headpose_eval.py`, 6 calib→verify pairs):
  linear gain 0.0–1.0, independent yaw/pitch gains, roll term, full 3D rotation, scaled rotation and
  explicit head-pose features were compared; lower gains help drifted runs (e.g. stock_verify 17.3% →
  12.7% at k=0) but hurt same-posture runs (9/9 → 8/9 at k=0), rotation models are worse on drifted
  data (24–33%), and explicit head features destabilise cross-posture (v116_r2 27.3% / 4 hits).
  No variant dominates; posture drift is better handled by A (session drift correction) than by a
  global feature change. **Decision: keep `base8` (OGCL v6, k=0.5, λ=1e-3).**

### 14.5 Offline D — appearance-model evaluation

Dataset: `~/.capy/work/calib_frames1` and `calib_frames2` (two labelled 9-target × 12-frame
calibration captures, 108 frames each, 1280×720), face crop via bundled YuNet 2026may, ridge fit
`1 + yaw_rad + pitch_rad → uv` with clamping (same calibration math as the host).

| Model | Size | Crop scales tested | LOTO / cross target-mean | Region hits | Latency (448×448, ORT CPU intra 4) | Session memory |
| --- | --- | --- | --- | --- | --- | --- |
| MobileGaze MobileOne S0 ONNX (yakhyo/uniface-weights, opset 20, 90-bin yaw/pitch) | 4.97 MB | 1.0 / 1.3 / 1.6 / 2.0 / 2.5 | 31.8–50.8% (best cross 33.5% s1→s2 at scale 1.0) | 0–3 / 9 | mean 6.31–6.54 ms, p50 6.25–6.46, p99 7.0–8.4 | +13.8 MB WS after session, +36.7 MB after 30 runs (Python ORT 1.32) |
| L2CS-Net ResNet-50 fp16 ONNX (mlboydaisuke/L2CS-Gaze360-OpenVINO) | 95.5 MB | not run | — | — | ResNet-50 class, far above 4 ms | > 45 MB budget alone |

- MobileGaze per-target outputs barely track the targets (yaw mean +17.3° std 4.7° on set 1,
  +19.9° std 3.7° on set 2; pitch std 5.1–5.6°) — the 12.58° Gaze360 MAE of the model is larger than
  the on-screen gaze signal it would need to resolve, and its predictions are dominated by face
  pose/crop framing.
- Compared with the geometric pipeline (8–14% / 8–9 hits same-posture, and 8.5% / 9 hits live after
  drift correction) the appearance model is 3–6× worse in error, adds ~6.4 ms (e2e 2.7 ms → ~9 ms,
  > 2× the 4 ms budget) and +14–37 MB memory (live WS already 51.3 MB vs 45 MB budget).
- **Decision: reject both; no appearance model is shipped or added to the model manifest.**

### 14.6 Not exercised

- Low-contrast / defocused live trigger of the iris-failure fallback (ordinary eye closure keeps
  producing an iris estimate, see the follow-up regression above; the fallback is unit-tested).
- `--drift-clear` via the live CLI (selftest covers the pipe round-trip).

## 15. Round-8: drift persistence, tray calibrate menu, capture path AVP off (v1.1.10, 2026-12-31)

### 15.1 What shipped

- **Drift persistence.** `gaze_calib` now stores the session drift next to the calibration as
  `drift.bin` (`%LOCALAPPDATA%\OpticBus\drift.bin`): 46-byte record, magic `OGDR`, version
  u16 = 1, device key u64, calibration fingerprint u32, drift x/y (2 f32 each), saved unix seconds
  u64, CRC32 u32. TTL is 1800 s; a record whose calibration fingerprint differs, is stale, has
  non-finite values or a gain outside [0.5, 2.5] is ignored. `reload()` restores a valid drift;
  `commit()` / `clear()` / `clear_drift()` delete the file; `commit_drift()` writes it.
  `OPTIC_DRIFT_PERSIST=0|off|false|disable` disables persistence (memory-only behavior).
  `calib_fingerprint` is the CRC32 of the `OGCL` payload without its own trailing CRC (hashing the
  full record would always yield 0x2144df1c); `unix_now()` uses `GetSystemTimeAsFileTime` to stay
  inside the static audit's banned-token list. Selftest asserts `drift.bin` exists after
  `CommitGazeDrift` and is gone after `ClearGazeDrift`; the calibrate app prints
  "Drift correction saved (kept up to 30 min across restarts)".
- **Tray calibrate menu.** `tray.rs` adds `重新标定（9 点）` (`CMD_CALIB = 3`), `漂移校正（5 点）`
  (`CMD_DRIFT = 4`, `--drift`) and `清除漂移校正` (`CMD_DRIFT_CLEAR = 5`, `--drift-clear`) above a
  separator, keeping `显示状态` / `退出 OpticBus`. `calibrate_exe_path()` resolves the sibling
  `optic-gaze-calibrate.exe`, `launch_calibrate` spawns it, `calibrate_args_for` maps command ids
  (covered by `tray_calibrate_commands_map_to_mode_flags`).
- **Capture path AVP off by default.** `CameraSession::open` tries advanced video processing off
  first and falls back to on only if the open fails; `OPTIC_MF_AVP` forces either mode
  (`0|off|false|disable` off, anything else on; unset = auto). `OPTIC_MF_SUBTYPE=nv12|yuy2|mjpg`
  restricts negotiation to one device subtype for diagnostics. New tests `mf_avp_env_parsing`
  and `mf_subtype_env_filtering`.

### 15.2 Tests and selftests

- `cargo test --workspace`: **178 passed** (client 9, core 72 + pnp 1, gaze-calibrate 8, host lib
  70 + bin 3, demo 5, protocol layout 4, audit 6). New: drift persistence round-trip / TTL / stale /
  fingerprint mismatch (1), tray command mapping (1), AVP env parsing (1), subtype filter (1).
- `cargo clippy --workspace --all-targets -- -D warnings`: 0.
- `bash scripts/check.sh`: all green, including the host selftest's `drift.bin` assertions.

### 15.3 Live capture A/B (user present, 2026-12-31)

Same laptop camera `USB2.0 HD UVC WebCam`, 1280x720 NV12, auto exposure, `--sla 120`:

| Setting | Working set | Private | Threads | Modules | e2e mean / p50 / p99 / max (us) | Interval mean (us) | Effective fps |
| --- | --- | --- | --- | --- | --- | --- | --- |
| AVP on (`OPTIC_MF_AVP=1`, old default) | 50.6–50.7 MB | 32.0–32.1 MB | 23–25 | 67 | 3154.2 / 2953 / 5029 / 14115 | 16510.0 | 60.6 |
| AVP off (`OPTIC_MF_AVP=0`) | 42.2–42.3 MB | 26.5–26.6 MB | 19 | 58 | 3087.6 / 2951 / 4947 / 7834 | 33321.2 | 30.0 |
| AVP off, new default | 42.2–42.3 MB | 26.5–26.6 MB | 19 | 58 | **2849.4 / 2733 / 4741 / 6075** | 33306.3 | 30.0 |

- All three runs: 120/120 valid telemetry, crop mean <= 124 us (p99 <= 481 us), verdict PASS.
- Modules no longer loaded with AVP off (9, 13,254,656 B image total ≈ 12.6 MiB): D3D10Warp
  5,967,872; d3d11 2,486,272; msvproc 1,617,920; dxgi 1,318,912; uxtheme 696,320;
  directxdatabasehelper 393,216; powrprof 385,024; dxcore 303,104; UMPDC 86,016.
  Windows.Media.dll (6,922,240 B) and the rest of the camera privacy / FrameServer stack remain
  loaded live and are not affected by AVP.
- **Duplicate-frame evidence** (180 frames, mean absolute luma difference vs previous frame over
  every 4th pixel): AVP on produced uniform 16667 us timestamps (p10/p50/p90 all 16667) while
  **90/179 consecutive pairs were byte-identical** (diff < 0.05) and the other 89 had diff >= 5;
  AVP off produced 30 fps (interval p50 32011 us) with **0/179 duplicates** (diff ~3.6). The
  sensor delivers 30 unique frames/s at 720p; AVP-on 60 fps is frame duplication by the video
  processor. AVP off therefore keeps the same unique information rate, halves inference work,
  lowers e2e latency and meets the 45 MB working-set budget.
- **Subtype / exposure probes** (`--sla 60`): AVP off NV12 30.1 fps, YUY2 30.0 fps (both
  negotiated @60), MJPG negotiated @30 with 0 valid frames (no decoder without AVP); manual
  exposure `OPTIC_EXPOSURE_LOG2=-6` with AVP off NV12/YUY2 still 30.0 fps, AVP on NV12 60.7 fps.
- `OPTIC_MF_AVP=1` remains available to restore the old 60 Hz timestamp stream at ~50.6 MB WS.

### 15.4 Live drift persistence and tray test (user present, 2026-12-31)

- Before: `drift.bin` absent, `calibration.bin` present (174 B).
- `optic-gaze-calibrate --drift` (5-point, 30 samples) committed: `drift.bin` present, 46 B.
- Host restart: `--status --json` reported `flags: ["gaze_calibrated","gaze_drift_active"]`;
  the live trace's flags were `0x18` / `0x38` (calibrated + drift active, with and without pose
  offset). Drift survived the restart as designed.
- Tray: `OpticBusTrayWindow` found; `WM_COMMAND` `CMD_DRIFT` spawned `optic-gaze-calibrate.exe`
  (process count 1, window visible); `CMD_DRIFT_CLEAR` deleted `drift.bin` (present -> absent);
  no processes left behind. The test ended with drift cleared (current `drift.bin` absent).

### 15.5 Three-minute soak (10800 frames, default AVP off)

- `soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass` (default AVP off, final binary): **400.9 s**,
  **10768/10800 valid telemetry (99.70%)**, 404 detect / 10396 landmark frames, interval mean
  36685.8 / p50 32058 / p99 80019 / max 101879 us (**27.3 fps effective**; the sensor's 30 unique
  fps plus occasional capture stalls), crop mean **89.2** / p50 77 / p99 **348** / max 788 us,
  **e2e mean 2377.6 / p50 2241 / p99 3938 / max 21022 us**, verdict **PASS** (sla verdict PASS,
  exit 0). Memory over 80 samples: **max WS 44.2 MB / max private 28.5 MB / max threads 20**
  (drift 42.7 -> 43.0 MB WS, 27.0 -> 27.2 MB private) - both working set and private stay under
  the 45 MB budget (0.8 MB WS headroom).
- Final-binary `--sla 120` recheck: 120/120 valid, crop 96.0 / 347 us, **e2e 2404.2 / 2259 /
  3751 / max 7273 us**, interval 33679.9 us (29.7 fps), verdict PASS.

### 15.6 Offline iris centre estimator evaluation

`~/.capy/work/research/iris_vertical_eval.py` (cache `iris_eval_cache.npz`) compared 14
estimators on two labelled 108-frame calibration captures (1280x720, 9 targets x 12 frames) with
a >= 1.0 s settle filter (32 frames per run): baseline dark centroid, row bands 0.35-0.65 /
0.40-0.70 / 0.42-0.58 / 0.44-0.56 / 0.40-0.60 / 0.38-0.62, dark fractions 8/16/20, column band
35-65, Daugman gradient rings 2.5-6.5 / 2-5 / 3-7 / 4-9, x-dark/y-gradient hybrid and
grad_hy_42_58.

| Estimator | LOTO r1 mean/worst (hits) | LOTO r2 mean/worst (hits) | r1->r2 mean/worst (hits) | r2->r1 mean/worst (hits) |
| --- | --- | --- | --- | --- |
| `dark` (baseline) | **13.8% / 27.6% (7/9)** | **9.9% / 13.9% (9/9)** | **16.2% / 27.5% (8/9)** | 30.5% / 42.2% (3/9) |
| `dark_r25` | 14.0% / 28.0% (7/9) | 9.6% / 14.0% (9/9) | 17.1% / 31.2% (7/9) | 31.4% / 43.5% (2/9) |
| `dark_f16` | 16.9% / 29.2% (6/9) | 9.2% / 13.5% (9/9) | 18.4% / 29.9% (8/9) | **29.2% / 41.6% (2/9)** |
| `grad_hy` | 19.4% / 36.0% (6/9) | 10.8% / 21.5% (9/9) | 16.5% / 29.0% (8/9) | 26.5% / 47.0% (3/9) |
| `grad_r4` | 25.6% / 43.8% (6/9) | 15.8% / 31.2% (6/9) | 39.1% / 78.7% (2/9) | 28.3% / 54.4% (4/9) |
| `grad` / `grad_r2` / `grad_r3` | 35.1–47.3% | 29.9–41.9% | 38.1–77.8% | 33.6–53.1% |

- The baseline dark centroid is best or tied on every LOTO / forward direction; gradient-based
  centres are 2-5x worse and unstable across sessions. Row-band and dark-fraction variants offer
  no consistent win.
- Without the settle filter (all 90 frames per run, `iris_eval2.log`) every estimator degrades to
  15-45% because early frames still carry unstable labels; the ranking does not change.
- **Decision: keep the existing classical dark-centroid iris estimator; no code change.**

### 15.7 Not exercised

- `OPTIC_MF_AVP` open-failure fallback on a camera that refuses AVP off (unit-tested parsing only;
  this camera accepts both modes).
- Tray menu appearance / mouse-click visual confirmation (command paths verified via
  `WM_COMMAND`).
- Drift persistence after a >30 min wall-clock gap (TTL expiry is unit-tested with a synthetic
  timestamp; live test restarted within the TTL).

## 16. Round-9: blink gating, native format enumeration, online drift anchors (v1.1.11, 2026-12-31)

### 16.1 What shipped

- **Blink / eye-closure gate.** `optic-core::vision` adds `eye_openness` (rotation-invariant
  lid aperture ratio over the 16-point eye contour) and `eye_aspect_ratio` (classic EAR over
  the central lid pairs), plus `blink_gated(ear, blink_score)` with empirically calibrated
  thresholds: `BLINK_EAR_CLOSED = 0.20`, `BLINK_EAR_PARTIAL = 0.27`,
  `BLINK_SCORE_PARTIAL = 0.22`, `BLINK_SCORE_CLOSED = 0.55`. In `pipeline.rs` the EAR is
  computed before iris detection; `ear < 0.20` skips the classical iris and fills the blendshape
  input with eye-corner fallbacks. After the blendshape pass, a gated frame drops `eye_raw` /
  `gaze`: `gaze_confidence = 0`, `gaze_raw_rad = (0,0)`, `gaze_screen_uv = (0.5,0.5)`, filters
  reset, while `valid = 1`, head pose and blendshapes are kept. Calibration/verify/anchors now
  require `gaze_confidence >= CALIB_MIN_CONFIDENCE` (host `SubmitGazeSample` /
  `SubmitGazeAnchor` and the calibrator's stability/sample/verify paths), so closed-eye frames
  are never captured as calibration samples. Trace lines append `gconf / blink / ear / ear2`.
- **`--camera-formats`.** `camera_mf::enumerate_formats` walks `GetNativeMediaType` and reports
  subtype, size, frame rate and frame-rate range; `optic-host --camera-formats` prints them.
- **`OPTIC_MF_DISABLE_CONVERTERS=1`.** Sets `MF_READWRITE_DISABLE_CONVERTERS` on the SourceReader
  (works with AVP off; diagnostic, not default).
- **Online click-stream drift anchors.** `ControlOp::SubmitGazeAnchor = 11` reuses
  `target_uv` / `frame_timestamp_us` without changing frozen layouts; `optic-client` adds
  `submit_gaze_anchor`; `GazeCalibrationSession::submit_anchor` keeps up to 64 anchors and
  after 8 anchors fits `DriftCorrection::fit_robust` (Theil-Sen median slope/offset plus
  least-squares inlier refinement) and persists the drift; host selftest exercises 8 anchors
  through the real pipe.
- **Tests 178 -> 182**: `eye_openness_and_blink_gate`, `drift_robust_fit_ignores_outlier_anchors`,
  `online_anchor_updates_drift_robustly_and_persists`, `mf_disable_converters_env_parsing`.

### 16.2 Tests and selftests

- `cargo test --workspace`: **182 passed** (client 9, core 74 + pnp 1, gaze-calibrate 8, host lib
  72 + bin 3, demo 5, protocol layout 4, audit 6).
- `cargo clippy --workspace --all-targets -- -D warnings`: 0.
- `bash scripts/check.sh`: all green, including host selftest
  `calibration selftest ok: 5 samples paired, committed, persisted, drift-corrected, anchored and cleared`.

### 16.3 Live capture / format / arena checks (user present, 2026-12-31)

- **`--camera-formats`**: 35 native formats; max 30 fps (1280x720 MJPG/NV12 @30, 640x480
  MJPG/NV12/YUY2 @30, smaller sizes @30/15, YUY2 1280x720 @8). No native 60 fps mode exists, so
  AVP-on 60 fps is confirmed frame duplication.
- **Final `--sla 120`**: 120/120 valid, WS 42.2-42.3 MB / private 26.5-26.6 MB / 20 threads,
  crop mean 92.8 / p99 366 us, e2e mean **2438.4** / p50 2305 / p99 **3742** / max 6517 us,
  interval 33314.0 us (30.0 fps), verdict PASS.
- **`OPTIC_MF_DISABLE_CONVERTERS=1`**: 120/120 valid, WS 42.3-42.4 MB / private 26.6-26.7 MB,
  crop 88.8 / 357 us, e2e 2503.8 / p99 4071 us, 30.0 fps, PASS - opens fine with AVP off but no
  memory/latency gain.
- **ORT arena A/B** (AVP off): default shared 42.2-42.4 MB / 26.5-26.7 MB, e2e 2504.8 / 4036 us;
  `OPTIC_ORT_ARENA=off` **38.0-38.5 MB / 22.6-22.9 MB**, e2e 3221.8 / 8027 us (PASS, slower);
  `=per` 45.6-45.7 MB / 37.1 MB, e2e 2483.4 / 3826 us. Default stays shared; `off` is documented
  as a low-memory option.
- **USB selective suspend**: current power scheme has AC and DC values 0x1 (enabled); not changed
  automatically. It is a plausible contributor to occasional capture stalls in long soaks.
- **3600-frame soak (final binary, default AVP off)**: 
  `scripts/soak.ps1` 3600 帧（`soak_v1111.log/.csv`，125.3 s，25 采样）：3582/3600 有效（99.50%）、464 检测 / 3136 关键点帧；crop 均值 119.2 / p50 79 / p99 449 / max 936 µs；e2e 均值 **2544.9** / p50 2359 / p99 **4129** / max 7411 µs；interval 均值 33332.0 / p50 32029 / p99 48225 / max 78442 µs（30.0 fps）；**verdict PASS**；内存峰值 **42.8 MB 工作集 / 28.2 MB 私有 / 20 线程**（漂移 42.4 -> 42.6 MB WS，26.8 -> 27.0 MB private）。

### 16.4 Live blink gate verification (user present, 2026-12-31)

`optic-gaze-calibrate --check` with `OPTIC_CALIB_LOG` (276 valid frames). The user was asked to
keep eyes open, close for ~4 s, then reopen:

- 131 frames were gated (`gconf = 0`), all with `valid = 1`, `raw = (0,0)`, `uv = (0.5,0.5)` and
  non-zero head pose; gated runs: 534-783 ms, 3842-6028 ms, 7846-10845 ms, 15182-17693 ms.
- Open segments kept `gconf = 1` with normal gaze; gated frames never appeared in calibration
  sampling because the calibrator now requires `gaze_confidence >= 0.5`.
- Threshold check on an earlier trace: closed segment 101/101 gated, open segment 1/174 false
  gate. Observed ranges: open `ear` 0.28-0.36 / `blink` 0.09-0.24; closed `ear` 0.20-0.25 /
  `blink` 0.23-0.38.

### 16.5 Offline iris estimator extensions (rejected)

- **Ellipse / Starburst radial edge fit** (`iris_vertical_eval.py` new `ellipse`, `ellipse32`,
  `ellipse_g1`): LOTO r1 28.1-28.6% / 47.7-48.9% (3/9), LOTO r2 14.9-15.9% / 32.4-33.1% (7/9),
  r1->r2 24.4-27.0% / 38.5-42.1% (3/9), r2->r1 32.1-32.5% / 63.8-67.6% (3/9) - worse than the
  dark centroid baseline (13.8% / 9.9%). Rejected.
- **MediaPipe Iris 71-landmark ONNX** (`iris_landmark_barracuda.onnx`, 2,645,189 B, input
  [1,3,64,64] RGB in [-1,1], outputs 213 + 15): evaluated on 2x90 frames with a 2.3x eye crop;
  LOTO r1 27.9% / 58.4% (4/9), LOTO r2 14.5% / 29.0% (8/9), r1->r2 29.7% / 48.0% (3/9),
  r2->r1 30.3% / 55.6% (3/9). Per-eye latency mean 2.648 ms / p50 2.623 / p99 3.217 / max 3.442
  (two eyes ~5.30 ms/frame, above the 4 ms HeadEye budget); model is 2.65 MB and needs an extra
  ORT session, exceeding the ~0.8 MB memory headroom. Rejected.
- **BlazeGaze (WebEyeTrack)**: repository ships Keras 3 (`blazegaze_mpiifacegaze.keras`, 912 KB)
  and TF.js weights (624 KB), no ONNX; the environment has no TensorFlow/Keras/tf2onnx; the model
  also needs a metric head-pose pipeline and on-device few-shot personalization. Not evaluated
  in this round; recorded as a future candidate.

### 16.6 Online anchor offline simulation

`~/.capy/work/research/online_anchor_sim.py` on `verify_redo1.log` (9 targets): base 11.3% /
6 hits; after synthetic drift x'=0.92x+0.05, y'=1.12y-0.06 -> 12.0% / 6 hits; three trials with
9 noisy anchors + 2 gross misclicks: 10.6-10.8% / 7-9 hits; leave-one-target-out (8 anchors + 1
outlier): 11.9%. The robust fit recovers the injected drift without letting misclicks drag the
gain out of range.

### 16.7 Not exercised

- Real click-stream anchors from a GUI client (protocol/client/host/selftest + offline simulation
  only; no live clickstream UI test).
- BlazeGaze conversion/evaluation (blocked on TensorFlow/Keras/tf2onnx and personalization).
- USB selective suspend toggle A/B (current setting inspected only; system power setting left
  unchanged).
- FrameServer registry toggle (not recommended; left unchanged).

## 17. Round-10: trust visibility, adaptive blink, anchor quality, hardening (v1.1.12, 2026-12-31)

### 17.1 What shipped

- **Blink gate is visible**: host combines `status_flags::LID_CLOSED` when the pipeline gates a
  frame (`combine_frame_flags`, unit tested), so clients distinguish a blink-gated frame
  (`valid=1`, `gaze_confidence=0`, `lid_closed`) from an iris failure.
- **Adaptive blink baseline**: `BlinkBaseline` (90-frame rolling window, 80th percentile, enabled
  after 15 non-blink samples); closed threshold `clamp(0.625*base, 0.17, 0.25)`, partial
  threshold `clamp(0.84375*base, 0.24, 0.34)`, baseline updated only from frames with
  `blink < 0.22`; fixed 0.20 / 0.27 fallback until enough samples; `OPTIC_BLINK_FIXED=1` forces
  the old fixed thresholds.
- **Online anchor quality**: host rejects anchors paired with a frame older than 100 ms
  relative to the newest published frame; `drift.bin` is written at 8 anchors and then every 4
  new anchors (in-memory drift still refreshes on every anchor); fit RMS residual is recorded and
  exposed through `QueryGazeStats = 12` (response `lease_id` = anchors, `frame_timestamp_us` =
  residual in micro-UV, 0 = none). `--status [--json]` prints `gaze.anchors` / `gaze.residual_uv`.
  Client adds `query_gaze_stats` and `ClickAnchorGate` (250 ms dwell, 0.04 UV fixation radius,
  click-to-gaze <= 0.15 UV, frame age <= 150 ms); demo `--anchors` polls the global left button
  and submits anchors using the primary-monitor rectangle.
- **SLA observability**: `SlaReport` carries `SlaCounts` (valid, gated, invalid, detect,
  landmark, iris_fail, gaps > 50 ms) and `--sla` prints a `capture` line. Startup prints a
  read-only note when USB selective suspend is enabled in the active power scheme.
- **Hardening / resources**: named pipe adds `PIPE_REJECT_REMOTE_CLIENTS` and
  `FILE_FLAG_FIRST_PIPE_INSTANCE` on the first instance; `sched.rs` replaces process-wide
  `timeBeginPeriod(1)` with a per-thread high-resolution waitable timer
  (`CreateWaitableTimerExW(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)`) and `sleep_precise`
  (**regressed Media Foundation capture to 14.5 fps in bright light; corrected in v1.1.13,
  see §18**);
  `OPTIC_ORT_SHRINK=1` enables `memory.enable_memory_arena_shrinkage=cpu`; idle HeadEye/Hand
  detection backs off to 1/3 cadence after 10 consecutive misses.
- **C ABI / multi-monitor**: `crates/optic-ffi` exports `opticbus.dll` with `include/opticbus.h`
  (telemetry raw/summary, lease acquire/heartbeat/release, anchor submit, gaze stats);
  `display.rs` uses `MonitorFromPoint` + `GetMonitorInfoW` and adds
  `primary_monitor_rect` / `virtual_screen_rect`; host tries the legacy camera-name key
  (`device_key(cam, 0)`) when the monitor-aware key has no calibration, so existing
  calibrations survive the monitor hash becoming available.

### 17.2 Tests

- `cargo test --workspace`: **192 passed** (client 11, core 76 + PnP 1, ffi 2, gaze-calibrate 8,
  host lib 75 + bin 4, demo 5, protocol layout 4, audit 6).
- `cargo clippy --workspace --all-targets -- -D warnings`: 0.
- `bash scripts/check.sh`: all green, including host selftest with 8-anchor round trip and
  calibration selftest.

### 17.3 Live checks (camera opened, 2026-12-31 late)

**Environment limitation**: the test room was dark when the live runs happened. The camera's
auto exposure dropped to 7.5 fps and the frame mean luma was 28.9-29.8, with no face in frame.
The installed v1.1.11 binary was run under the same conditions and also reported 7.5 fps and
0/120 valid (120 detect), confirming this is not a v1.1.12 regression. Face-dependent checks
(adaptive blink live, click anchors, face latency) could not be exercised in this round and are
covered by offline replay / unit / selftest evidence instead.

- `--sla 120` (v1.1.12, dark): 120 frames, valid 0, 46 detect / 0 landmark (idle backoff active:
  old v1.1.11 did 120 detect), interval mean 133 ms (7.5 fps, dark auto exposure), crop mean
  109.2-112.4 / p99 366-407 us, e2e mean 737.5-765.3 / p99 3160-3278 us, PASS; memory
  41.6 MB WS / 26.4 MB private / 19-20 threads. The `capture` line printed
  `valid 0 gated 0 invalid 120 detect 46 landmark 0 iris_fail 0 gaps>50ms 119`; the USB note
  printed `USB selective suspend is enabled (AC=1, DC=1)`.
- `--status --json` live: `{"running":true,...,"gaze":{"anchors":0,"residual_uv":null},...}`;
  text status prints `gaze: 0 online anchors, last fit residual n/a`.
- ORT A/B (dark frames, detect-only): default 41.6 / 26.4 MB / 20 threads; `OPTIC_ORT_INTRA=2`
  **41.3 / 26.1 MB / 18 threads**; `=3` 41.6 / 26.3 / 19; `OPTIC_ORT_SHRINK=1` 41.8 / 26.5 /
  20 (no gain); `OPTIC_ORT_ARENA=off` **37.0 / 22.6 MB**, detect-only e2e p99 7.4 ms. Shared
  arena + 4 intra remains default.

### 17.4 Offline evidence for the blocked live items

- **Adaptive blink replay** (`~/.capy/work/research/blink_adaptive_sim.py`):
  - `check_blinkv5.log` (276 samples): fixed 131/131 gated, 0 false positives; adaptive
    131/131 gated, 1 false positive.
  - Scaling the openness by 1.15x to simulate a higher-openness user: fixed misses 32/131,
    adaptive misses 5/131 (1 false positive).
  - `check_blinkv3.log` (pre-gate trace, 278 samples): fixed finds 103 gated frames, adaptive
    105 (matches the earlier offline closed-segment count ~101).
- **Anchor freshness / stats**: `ipc_pipe::tests::gaze_calibration_ops_pair_frames_and_guard_the_lease`
  now rejects a 200 ms-old frame, accepts the newest frame, and verifies `QueryGazeStats`
  reports anchors = 0 before and 1 after without leaking the active lease id.
- **Legacy calibration key**: `gaze_calib::tests::monitor_aware_key_falls_back_to_legacy_camera_key`
  saves a calibration under `device_key(cam, 0)`, configures the monitor-aware key, verifies the
  fallback loads it and that clearing resets to the preferred key.
- **C ABI**: `optic-ffi` tests cover the summary layout/version and null-handle rejection;
  `opticbus.dll` is built in release and packaged.
- **Offline gaze features** (`scripts/eval_gaze.py` on `calib_lm11`):
  - `verify_lm6`: base8 LOTO sample 14.9% / target-mean 14.2% / cross 11.5% (target 9.8%,
    worst 24.8%, 9/9) vs `base8 + wx2,wy2,wxwy` LOTO 13.8% / 13.2% / cross 9.2% (target 7.7%,
    worst 12.8%, 9/9).
  - `verify_lm4`: base8 cross 23.9% (3/9) vs quadratic 16.9% (9/9), worst 31.8% -> 22.0%.
  - `verify_lm5`: both suffer the session drift (base8 63.5% 1/9, quadratic 62.3% 2/9).
  - Decision: promising but requires an 11-feature OGCL v7 format and fresh live calibration;
    not adopted in v1.1.12 (the stored 8-feature calibration stays compatible). Recorded as the
    next accuracy candidate.

### 17.5 Not exercised

- Live adaptive blink gate, live click-anchor stream, and face-present latency/memory (dark
  frame, 7.5 fps; see 17.3). **Resolved for adaptive blink, face-present latency/memory and C
  ABI in §18; live click-anchor stream remains unexercised.**
- C ABI from a real C/C++ consumer (Rust tests + release DLL build only). **Resolved in §18.**
- Multi-monitor with two physical monitors (primary rect / virtual screen functions and
  fallback key are unit-tested; this laptop has one monitor).
- `OPTIC_ORT_SHRINK=1` with a face present (no gain on detect-only frames).

## 18. Round-11: restore 1 ms timer / capture-rate regression fix (v1.1.13, 2027-01-01)

### 18.1 Root cause

After the v1.1.12 release, a bright-room live run with a face present showed a capture-rate
regression: `--sla 120` gave only **14.5 fps** (interval mean 68,953.9 us / p50 64,108 us,
120/120 valid, gated 114/120, crop 90.0 / 344 us, e2e 2662.8 / 7728 us, WS 42.4-42.5 MB /
private 26.7-26.8 MB / 20 threads, PASS). Running the staged v1.1.11 binary
(`dist/OpticBus-v1.1.11/optic-host.exe --sla 120`) under the same bright conditions gave
**30.0 fps** (interval mean 33,332.5 us, crop 94.3 us, e2e 2485.7 / 3849 us, 120/120 valid,
detect 4 / landmark 116). The earlier v1.1.12 dark-room tests (7.5 fps on both old and new)
were misleading because camera auto exposure lowered the frame rate in the dark.

The only scheduling change between v1.1.11 and v1.1.12 was removing process-wide
`timeBeginPeriod(1)` in `sched.rs` (P1-7). Media Foundation capture on this UVC camera needs
the 1 ms system timer resolution to sustain its 30 fps cadence.

### 18.2 Fix

`crates/optic-host/src/sched.rs`:

- `SchedGuard` again calls `timeBeginPeriod(1)` in `apply_current_thread` (only when
  `OPTIC_SCHED` is not `off`) and `timeEndPeriod(1)` in `Drop`.
- The per-thread high-resolution waitable timer (`sleep_precise`,
  `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`) stays in place for short sleeps.
- `SchedReport` keeps both `timer_1ms` and `high_res_timer`; `summary()` prints
  `timer_1ms=... timer_highres=...`; the report summary test asserts both fields.
- Documentation (CHANGELOG, OPTIMIZATION P0-12, AGENT_GUARDRAILS §12) now records that the
  1 ms timer must not be removed without a bright-light A/B check.

### 18.3 Live checks after the fix (bright room, face present, 2027-01-01)

- **Direct `--sla 120` run 1**: 120/120 valid, interval mean **33,304.3** / p50 32,016 /
  p99 48,068 / max 48,176 us (**30.0 fps**), crop mean 95.3 / p50 81 / p99 378 / max 854 us,
  e2e mean **2,470.6** / p50 2,325 / p99 **3,918** / max 5,677 us, capture
  `valid 120 gated 5 invalid 0 detect 4 landmark 116 iris_fail 1 gaps>50ms 0`, PASS.
- **Direct `--sla 120` run 2**: 30.0 fps (interval 33,331.4 / p99 48,239 us), crop 104.7 /
  p99 494 us, e2e 2,548.3 / p99 3,968 us, gated 19/120, iris_fail 0, PASS.
- **Memory / threads sampling** (`run_env_test.ps1 -Tag v1113fix`, 3 samples): working set
  **42.4-42.5 MB**, private **26.6-26.7 MB**, **20 threads**. (The hidden-window helper runs
  showed gated 116/120 and 120/120 while direct runs showed 5/120 and 19/120; gating depends
  on the user's eye state, and `LID_CLOSED` was published in both cases. Memory/thread
  sampling is unaffected.)
- **Adaptive blink / `LID_CLOSED` live trace** (`check_v1112check.log`, 274 valid samples;
  blink and publish code unchanged in v1.1.13): gated frames `flags=0x2a`
  (`LID_CLOSED|GAZE_CALIBRATED|GAZE_POSE_OFFSET`), `gconf=0`, `raw=(0,0)`, `uv=(0.5,0.5)`;
  open frames `flags=0x28`, `gconf=1`. Per 2 s bucket gated counts: 0 s 3/24, 2 s 0/33,
  4 s 4/32, 6 s 9/31, 8 s 19/32, 10 s 19/33, 12 s 2/31, 14 s 30/32, 16 s 22/26. Gated ear
  median 0.227 / blink 0.356; open ear median 0.336 / blink 0.185.
- **C ABI real C consumer**: compiled with `/c/msys64/ucrt64/bin/gcc` using
  `include/opticbus.h` and linked against `target/release/opticbus.dll`; ran with:
  `abi=1`, `sizeof_summary=80 off_ts=8 off_face=20 off_conf=24 off_flags=72`,
  `reader=null`, `client=null` (no host running). The C layout matches the Rust
  `#[repr(C)] OpticTelemetrySummary` offsets.
- **Tests / gates**: `cargo test --workspace` **192 passed** (unchanged count: sched summary
  test extended, no new tests), clippy `-D warnings` 0, `bash scripts/check.sh` all green.

### 18.4 Still not exercised

- Real GUI click stream with `optic-parallax-demo --anchors` (requires manual desktop clicks;
  `ClickAnchorGate`, anchor freshness, `QueryGazeStats` are covered by unit/pipe tests).
  **Resolved in §19 for anchor acceptance and drift fit (24 anchors, residual 0.1318-0.1330 UV);
  live drift.bin write was not triggered because fewer than 4 consecutive fits succeeded.**
- Multi-monitor with two physical monitors (this laptop has one; primary/virtual rects and
  fallback key are unit-tested).
- `OPTIC_ORT_SHRINK=1` with a face present.
- Quadratic gaze features (`base8 + wx2,wy2,wxwy`) remain a candidate requiring OGCL v7 and
  fresh calibration.

## 19. Round-12: live click-anchor fix, READY indicator and 3600-frame soak (v1.1.14, 2027-01-01)

### 19.1 Findings from the v1.1.13 wrap-up soak / click test

- **3600-frame bright-room soak (PASS)**: 125.4 s, 3598/3600 valid (99.94%), 30.0 fps
  (interval mean 33,332.1 us, p50 32,034, p99 48,308, max 50,510), crop 106.6 / p99 436 /
  max 1695 us, e2e 2,677.9 / p50 2,541 / p99 4,706 / max 11,650 us, capture valid 3598 /
  gated 1361 / invalid 2 / detect 127 / landmark 3473 / iris_fail 14 / gaps>50ms 1; memory
  max 42.9 MB WS / 27.1 MB private / 20 threads (WS 42.6 -> 41.0 MB, private 26.8 -> 27.1 MB);
  CSV in `~/.capy/work/soak_v1113.csv`.
- **Click-anchor gate radius**: live probes while staring at the cursor showed 0.04 UV dwell
  resets 111-129 times in 10-12 s, ready frames 1.3-5.8% (4/301, 21/361), max dwell 368-560 ms.
  On the recorded `check_v1112check.log` open frames, ready fraction at 0.04 UV was 13.9%
  (max dwell 566 ms) vs 43.4% at 0.08 UV (max dwell 1221 ms). Real clicks with 0.04 UV accepted
  0-1 anchors in two rounds even with a fresh 9-point calibration (click-to-gaze distance
  0.059-0.070 UV when measured; dwell was 0-65 ms at click time).
- **Adaptive blink observation (follow-up resolved)**: default adaptive gating varied widely
  across demo sessions (82-100% in two probes, 4% in another), while `OPTIC_BLINK_FIXED=1`
  gated 0-1% in an earlier probe; a `--check` session had 0/160 gated with ear median 0.319 /
  blink median 0.152. A follow-up live trace on the same day (526 frames, optional
  `OPTIC_BLINK_LOG` instrumentation) showed ear p10/p50/p90 = 0.162/0.192/0.321, baseline
  0.317-0.338 (closed 0.211, partial 0.285), adaptive gated 415/526 (79%); applying the fixed
  thresholds to the same frames would gate **414/526 (79%)** as well. Candidate lower-ratio
  variants gated 413/526. The high-gating episodes therefore tracked genuinely low eye openness
  (squinting/looking down), not an adaptive-threshold bug; no adaptive code change was made.
  The click test used `OPTIC_BLINK_FIXED=1` to isolate the click gate.

### 19.2 Fix shipped (v1.1.14)

- `apps/optic-parallax-demo/src/main.rs`: `CLICK_DWELL_RADIUS_UV = 0.08` (was 0.04) passed to
  `ClickAnchorGate::new(250, CLICK_DWELL_RADIUS_UV, 0.15)`; dwell 250 ms, click distance
  0.15 UV and frame age 150 ms unchanged. Window paints `WAIT` or green `READY click` at the
  top-left when `--anchors` is active.
- New test `click_anchor_gate_accepts_live_jitter_within_dwell_radius` (demo 5 -> 6 tests,
  workspace 192 -> 193): a 0.06 UV jitter after 260 ms is accepted at 0.08 radius and rejected
  at 0.04 radius.

### 19.3 Live verification after the fix (temp LOCALAPPDATA, real calibration untouched)

- Fresh 9-point calibration in the temp profile: `COMMIT ok` (temp `calibration.bin` updated;
  real `%LOCALAPPDATA%\OpticBus\calibration.bin` remained the 2026-12-31 21:33 174 B file).
- With `OPTIC_BLINK_FIXED=1` and the READY indicator, real desktop clicks were accepted:
  anchors 0 -> 1 -> 4 -> 8 -> 13 -> 18 -> 22 -> 24. At 8 anchors the fit was still rejected
  (span < `DRIFT_MIN_SPAN` 0.25); after clicking across the whole desktop (blank areas while
  the small window served as the READY indicator) the fit succeeded:
  `flags=[gaze_calibrated, gaze_drift_active, gaze_pose_offset]`,
  `gaze={"anchors":18,"residual_uv":0.1330}` then `{"anchors":22,"residual_uv":0.1318}`
  (final `anchors=24`, residual 0.1318 UV). `--status` text printed
  `gaze: 22 online anchors, last fit residual 0.1318 uv`.
- `drift.bin` was not created in the temp profile during the live run: successful fits were
  intermittent, so `anchors_since_save` did not reach 4 after the first fit (save at 8 anchors
  only applies when the 8th anchor itself fits). Persistence at 8 spread anchors is covered by
  the host `--selftest` (which asserts the file exists, clears, and removes it) and unit tests.
- Tests: `cargo test --workspace` **193 passed** (demo 6), clippy `-D warnings` 0,
  `bash scripts/check.sh` all green.

### 19.4 Still open

- Live `drift.bin` write trigger (4 successful fits) and drift persistence across host restart.
- Adaptive blink baseline stall/false-gating: investigated with a live 526-frame ear/blink trace;
  adaptive (415/526) and fixed (414/526) gated almost identically because ear median was 0.192,
  so the high-gating episodes were genuine low eye openness; no code change needed.
- Dual physical monitors and `OPTIC_ORT_SHRINK=1` with a face present.
- Quadratic gaze features (OGCL v7 + fresh calibration).






## 20. Round-13: offline closure batch (v1.2.0, 2027-01-01, no camera)

All items in this round ran without opening the camera, without changing the user's
`%LOCALAPPDATA%\OpticBus\calibration.bin`, and without live GUI clicks or recalibration.

### 20.1 OGCL v7 quadratic world-gaze features

- **Format**: 11 features `[1, wx, wy, wx², wy², wx·wy, look_x, look_y, blink, squint, brow]`,
  160 bytes (`CALIB_BYTES`); the 7 base features are clamped to the calibrated range and the
  quadratic terms are derived from the clamped world gaze. `GazeCalibration::fit` emits v7;
  `from_bytes` still reads v6 (136 bytes, `CALIB_BYTES_V6`) by mapping the 8 v6 weights into the
  v7 layout with zero quadratic weights, and `to_bytes` reserializes a loaded v6 record to its
  original 136 bytes (so the `drift.bin` fingerprint is unchanged). New accessor
  `format_version()` reports 6 or 7; `n_features()` reports 8 for v6 and 11 for v7.
- **Store**: `OGST` v4 uses a 160-byte slot; a v6 record is written as 136 bytes + 24 zero padding
  while keeping its v6 header/fingerprint. v3 (meta + v6) and v2 (no meta + v6) files still load.
- **Tests**: `legacy_v6_record_loads_predicts_and_reserializes_without_changing_bytes` (v6
  mapping, clamping, byte-identical reserialization, all single-byte mutations rejected),
  `quadratic_world_gaze_terms_are_fitted_and_round_trip_as_v7`, v7 fuzz/mutation tests, and
  `calibration_store::tests::meta_round_trips_and_legacy_v2_files_still_load` (v2 + v3 fixtures
  and v4 upgrade).
- **`eval_gaze.py`**: mirrors v7 feature order and the base-clamp/derive-quadratic semantics;
  `--features v6|v7` (default v6 preserves historical reports); selftest includes the v7
  derived-feature clamp check.
- **Offline validation (existing recorded dumps, k=0.5, lambda=1e-3)**:
  - `calib_lm11 -> verify_lm6`: base8 cross target-mean 9.8% (worst 24.8%, 9/9) vs v7
    **7.7%** (worst 12.6%, 9/9); LOTO target-mean 14.2% -> 14.3%.
  - `calib_lm11 -> verify_lm4`: base8 23.3% (3/9) vs v7 **16.1%** (9/9).
  - Full 8-pair matrix (`calib_lm7/8/9/11` x `verify_lm4/6`): v7 is better on 1/4 LOTO runs and
    worse on 4/8 cross-session pairs (worst delta +8.3%); the old adoption rule still rejects it.
    Existing v6 calibrations remain valid; new fits emit v7, and live accuracy after a fresh
    calibration still needs verification. (The v7 candidate row on the matrix reports region
    hits 62/72 vs base8 59/72, LOTO 32/36 both.)

### 20.2 drift.bin persistence end-to-end (no camera)

- New test `gaze_calib::tests::online_anchor_persistence_e2e_write_cadence_restart_ttl_mismatch_and_clear`:
  8 anchors write `drift.bin` once; anchors 9-11 update memory without rewriting the file; the
  12th anchor (4th after the minimum, `ANCHOR_SAVE_EVERY=4`) rewrites it with the refreshed
  drift; a new `GazeCalibrationSession` reloads the drift from disk; a record stamped 1800 s old
  is accepted at the boundary and 1801 s old is ignored; a fresh record for an old calibration
  under the same device key is ignored after a different calibration is committed; clear removes
  both memory drift and the file.
- Host `--selftest` now sends 12 online anchors over the real pipe, reloads the calibration
  store/key (`configure_calibration`) and checks the persisted drift is restored before clearing
  it. Release run: `selftest ok: lease acquire/publish/read/release` and
  `calibration selftest ok: 5 samples paired, committed, persisted, drift-corrected, anchored and cleared`.
- Live click-triggered `drift.bin` write is still not observed; the offline e2e/selftest covers
  the code path without claiming live persistence.

### 20.3 Offline replay soak and ORT resource A/B (recorded face frame, no camera)

Frame: `~/.capy/work/exp_auto.nv12` (1280x720, face detected every replay frame:
`faces 1 face_valid 1`), host release binary, `scripts/soak.ps1 -Replay`.

- **6000-frame replay soak (default ORT)**: 14.2 s, exit 0, 14 samples; `process: mean 2232 /
  p50 2178 / p99 3955 / max 6058 us over 6000 frames`; memory peak **31.2 MB WS / 23.6 MB
  private / 7 threads**, drift 31.0 -> 31.2 MB WS / 23.4 -> 23.6 MB private (no leak); replay
  verdict DONE. CSV `~/.capy/work/soak_replay_v120_default.csv`.
- **4000-frame A/B (same frame, interval 1 s)**:

| Config | Peak WS / private / threads | WS drift | process mean / p99 | CSV |
| --- | --- | --- | --- | --- |
| default (shared arena, 4 intra) | 31.2 / 23.7 MB / 7 | 31.0 -> 31.2 / 23.4 -> 23.7 | 2238 / 4018 us | `soak_replay_v120_default4000.csv` |
| `OPTIC_ORT_SHRINK=1` | 31.2 / 23.7 MB / 7 | 30.9 -> 31.2 / 23.3 -> 23.7 | 2255 / 3973 us | `soak_replay_v120_shrink.csv` |
| `OPTIC_ORT_INTRA=2` | 30.8 / 23.2 MB / 5 | 30.6 -> 30.8 / 23.0 -> 23.2 | 2406 / 4472 us | `soak_replay_v120_intra2.csv` |
| `OPTIC_ORT_ARENA=off` | 28.8 / 23.5 MB / 7 | 26.3 -> 26.8 / 18.8 -> 19.4 | 2749 / 8073 us | `soak_replay_v120_arena_off.csv` |

Conclusion: keep default shared arena + 4 intra. `OPTIC_ORT_SHRINK=1` gives no gain with a face
present (previously only dark frames were measured); `INTRA=2` saves 0.4-0.5 MB / 2 threads at
higher p99; `ARENA=off` saves ~2.4 MB WS but doubles p99. Replay memory/thread counts exclude
Media Foundation capture; live soak numbers remain the v1.1.14 reference.

### 20.4 Demo click readiness and testability

- `ClickAnchorGate::dwell_progress(ts_us)` returns 0..1 (0 when no stable fixation or stale
  frame, 1 at/after the dwell); client test asserts 0.4/0.9/1.0 and stale=0.
- Demo top-left hint is `WAIT` / `HOLD xx%` / green `READY click` (single small text line, no
  extra window/animation); `anchor_hint` has a unit test and demo `--selftest` now exercises
  gate progress, accept, far-click rejection and stale-frame rejection. Release selftest:
  `parallax selftest ok: ... click_gate=ready reader=no host`.
- Secondary-monitor clicks are rejected via `primary_uv_from_point` (the demo no longer maps
  arbitrary cursor positions into primary UV).

### 20.5 Multi-monitor mapping helpers

- `display.rs` adds `point_in_monitor`, `primary_uv_from_point`,
  `virtual_screen_rect_from_monitors`, `monitor_index_at`; tests cover primary at [0,0,1920,1080],
  primary with negative left origin, primary above a secondary monitor, exclusive right/bottom
  edges, degenerate rects, mixed-resolution virtual desktop bounds, invalid-rect filtering and
  monitor lookup. No physical second monitor was available; dual physical monitors remain
  unverified.

### 20.6 Tests and gates

- `cargo test --workspace`: **199 passed** (core 78 + PnP 1, host lib 78 + bin 4, demo 7,
  client 11, gaze-calibrate 8, ffi 2, protocol 4, audit 6).
- `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings.
- `python scripts/eval_gaze.py --selftest`: ok (region mapping, ridge fit/predict/clamp, v7
  derived-feature clamp, region hits).
- Release `--selftest` for host, demo, gaze-calibrate: all ok.
- `bash scripts/check.sh`: see final release record (packaging/install/CI recorded in
  `RELEASE_NOTES.md` and the workspace handoff).


## 21. Round-14: OGCL v8 vertical-eyelid interactions (v1.3.0, 2027-01-01, offline batch)

All work in this round was offline: no camera was opened, the user's
`%LOCALAPPDATA%\OpticBus\calibration.bin` was not modified, and no live recalibration or GUI
click stream was run (the user had paused their on-screen part). The post-release live
validation after the user returned is recorded in section 22. v1.2.0's one live smoke before the
pause was recorded separately: `optic-host --sla 120` PASS, 120/120 valid, 30.0 fps, crop mean
100.2 / p99 416 us, e2e mean 2529.3 / p99 3939 us, gated 41 / detect 4 / landmark 116 /
iris_fail 0 / gaps>50ms 0, existing v6 calibration unchanged (`~/.capy/work/sla_v120_live.log`).

### 21.1 Model and format

- **Feature set**: candidate search over recorded 9-target dumps (exact host semantics: clamp
  the 7 base features, then derive terms) selected `base8 + wy*blink, wy*squint, wy*brow`:
  vertical world gaze multiplied by the eyelid/brow blendshapes. On the 8-pair matrix this is
  the only tested pair/triple family meeting the guardrail adoption rule with 0 worse pairs.
- **Unified layout**: OGCL v8 stores 14 weight slots
  `[1, wx, wy, wx², wy², wx·wy, look_x, look_y, blink, squint, brow, wy·blink, wy·squint, wy·brow]`
  (184 bytes, `CALIB_BYTES`). New fits use the 11 active columns (bias + 7 base + 3
  interactions); the quadratic slots stay zero so legacy v7 records map into the same layout.
  The 7 base features are clamped to the calibrated range and all derived terms are recomputed
  from the clamped base.
- **Compatibility**: `from_bytes` reads v8 (184 B), v7 (160 B, weights map to slots 0..10,
  interaction slots zero) and v6 (136 B, linear weights map via `[0,1,2,6,7,8,9,10]`). A loaded
  v6/v7 record's `to_bytes` reproduces its original bytes (drift fingerprint preserved).
  `format_version()` returns 8/7/6; `n_features()` returns 14/11/8. New constants:
  `CALIB_FORMAT_VERSION_V7`, `CALIB_BYTES_V7`.
- **Store**: `OGST` v5 uses a 184-byte slot; v4 (160 B slot, v7/v6 zero-padded), v3 (meta + v6)
  and v2 (no meta + v6) still load. Upgrading a v4 store writes v5 while keeping each inner
  record's original header/fingerprint.
- **Tests**: `legacy_v7_quadratic_record_loads_predicts_and_reserializes_without_changing_bytes`,
  `vertical_eyelid_interaction_terms_are_fitted_and_round_trip_as_v8`,
  `v8_interaction_features_clamp_base_before_deriving`, updated v6/v8 roundtrip/fuzz/mutation
  tests, and `legacy_v4_store_with_v7_records_loads_and_upgrades_to_v5`.

### 21.2 Offline validation (exact host semantics, k=0.5, lambda=1e-3)

- **8-pair matrix** (`calib_lm7/8/9/11` × `verify_lm4/6`): v8 is better on 4/4 LOTO runs
  and worse on 0/8 cross-session pairs; worst delta -0.06 pp, mean delta -1.91 pp. Region hits
  cross 66/72 (base8 59/72), LOTO 34/36 (base8 32/36). `eval_gaze.py --adopt-check` prints
  `ADOPT` (better 4/4, cross worse 0/8, worst delta -0.1%, region LOTO 34/36 cross 66/72).
- **Key cross-session pairs**: `calib_lm11 -> verify_lm6` base 9.8% -> **8.9%** (worst 24.8%,
  9/9); `calib_lm11 -> verify_lm4` 23.3% (3/9) -> **22.7%** (5/9); `calib_lm8 -> verify_lm4`
  23.0% (3/9) -> **12.6%** (8/9). LOTO on the four calibration dumps: [10.4, 13.6, 7.1, 13.4]%
  vs base [11.1, 17.7, 8.4, 14.2]%.
- **29 recorded 9-target sessions (broader check)**: LOTO mean target-mean 15.75% -> **15.39%**
  (region hits 228 -> 231/261); all ordered cross-session pairs (812): mean 30.14% -> **29.28%**
  (median 24.71% -> 23.90%, region hits 3499 -> 3655/7308, p95 delta +6.31 pp, worst delta
  +13.4 pp, 13 pairs > +10 pp, 62 pairs > +5 pp). For comparison v7: mean 29.04%, p95 +6.31 pp,
  worst +15.4 pp, hits 3632/7308.
- **Risk note**: interaction coefficients vary substantially across calibration sessions
  (e.g. `wy*blink` fitted weights range roughly -4.5..+5.0 on u across sessions), and the
  broad check still contains session pairs that regress (worst `lm_verify_v119full -> calib_lm9`
  +13.4 pp vs base). In the offline batch v8 was not live-verified; section 22 records one
  post-release live 9-point calibration + `--verify` (9/9, mean 13.3%, max 21.9%). The broad
  cross-session regression risk remains; existing v6/v7 calibrations remain valid.

### 21.3 Gates

- `cargo test --workspace`: **202 passed** (protocol 4, core 80 + PnP 1, ffi 2, host lib 79 +
  bin 4, client 11, demo 7, gaze-calibrate 8, audit 6).
- `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings.
- `python scripts/eval_gaze.py --selftest`: ok (region mapping, ridge fit/predict/clamp, v7/v8
  derived-feature clamp, region hits).
- `bash scripts/check.sh`: all steps passed (workspace tests, pixel/geometry benches, release
  host/FFI build + PE network-import gate, host/demo/calibrate `--selftest`).
- Release package `dist/OpticBus-v1.3.0.zip`, install, installed `--selftest`/`--check-models`,
  and CI status are recorded in the workspace handoff and README acceptance record.

## 22. Round-15: v1.3.0 post-release live validation (2027-01-01, user present)

All live tests used a temporary profile (`LOCALAPPDATA=C:\Users\ASUS\.capy\work\live_v8_profile`)
so the user's real `%LOCALAPPDATA%\OpticBus\calibration.bin` stayed untouched (174 B, mtime
2026-12-31 21:33:03, sha256 `474f6ee9db68e45c65fa2594a2104952b609ab291d9f9720373e7f88c6b32dcb`).
Installed binaries from `%LOCALAPPDATA%\OpticBus\app` were used; no code, tests, or release zip
changed (tag `v1.3.0` remains on `a7527ca`; live results are recorded in a docs follow-up).
Consolidated evidence: `~/.capy/work/live_v130_validation.log`.

### 22.1 OGCL v8 live calibration and verify

- Fresh 9-point calibration in the temp profile: `calibration.bin` 222 B, `OGST` v5 with inner
  `OGCL` v8 (14 features), sha256 `e3807c3b495b6a82a3c2e76f3b1712d987addd1bb57f100e26824869adfb8e0c`.
- `--verify` result: **9/9 region hits, mean 13.3%, max 21.9%** over 54 samples
  (`~/.capy/work/live_v8_verify_trace.log`, last line
  `VERIFY summary points=9 region_hits=9/9 mean_err=0.133 max_err=0.219`). This is one live
  calibration/session; it confirms the v8 format/path works end to end but does not remove the
  broad 29-session cross-session regression risk noted in section 21.

### 22.2 Real GUI click stream, `drift.bin` write cadence, restart restore

Host `--status --json` snapshots and `drift.bin` observations (temp profile):

| Step | `gaze.anchors` | `residual_uv` | `drift.bin` |
| --- | --- | --- | --- |
| Before clicks | 0 | null | absent |
| 8 accepted anchors | 8 | 0.1104 | 46 B written, mtime 18:24:32, sha256 `610a4cfce0f7701beca83b502abf0dbacc9d272eb742e473bb9ecfb90c8c82ac`; flags include `gaze_drift_active` |
| 11 accepted anchors | 11 | 0.1046 | unchanged (same mtime/hash) — in-memory update only, matching `ANCHOR_SAVE_EVERY=4` |
| 12 accepted anchors | 12 | 0.1264 | 46 B rewritten, mtime 18:26:41, sha256 `ebdb4dacacee1e1ffff22c15b23cca7ad1906265c982e0e50f8286a66881c7d0` |

The final record decodes as `OGDR` v1: key `0xdba396b5ab9b657e`, calibration fingerprint
`0x58c01349`, drift x=(1.5395838, -0.029309612), y=(1.2615933, -0.20908763), saved
`1798799201` (2027-01-01 18:26:41), CRC32 `0x9563a1d2`. The temp calibration stayed at 222 B /
sha256 `e3807c3b...`.

After stopping demo and host and restarting the temp host: idle status before any lease had no
flags (camera/device key not open yet); starting the demo to acquire a HeadEye lease produced
`flags=["gaze_calibrated","gaze_drift_active","gaze_pose_offset"]`, `gaze.anchors=0`,
`residual_uv=null`, `fps=30.26`, `face_valid=1`, `face_conf=1.000`, `gaze_uv=[0.500,0.500]`.
This confirms `drift.bin` was restored within the 30-minute TTL and applied to the live mapping.

### 22.3 v1.3.0 live SLA smoke

Installed `optic-host.exe --sla 120` (temp profile, bright light, face present): negotiated
1280x720 @60fps NV12 auto exposure; 19 detect / 101 landmark frames; valid telemetry 114/120;
crop mean 138.8 / p50 85 / p99 508 / max 812 us (PASS <= 400 mean); e2e mean 2749.3 / p50 2548 /
p99 4644 / max 6652 us (PASS mean < 10000, p99 < 14000); interval mean 33327.0 us (30.0 fps);
capture valid 114 / gated 23 / invalid 6 / detect 19 / landmark 101 / iris_fail 18 / gaps>50ms 0;
verdict PASS. Log: `~/.capy/work/sla_v130_live.log`. A full 3-minute soak was not rerun in this
round; the v1.1.14 3600-frame soak remains the live soak reference.

### 22.4 Dual physical monitors

`System.Windows.Forms.Screen.AllScreens` reports only `\\.\DISPLAY1` (primary, 1707x1067).
No second physical monitor is available on this laptop, so dual-monitor behavior remains
unverified live; the pure coordinate-mapping and synthetic-rectangle tests from v1.2.0 continue
to cover the code path.

### 22.5 Gates and packaging

No source or test files changed in this round. Existing gates remain: 202 tests, clippy 0,
`scripts/check.sh` green, `eval_gaze.py --selftest` green. Release zip `dist/OpticBus-v1.3.0.zip`
(30 files, 22,780,581 B, sha256 `b048c9f12867b48b40431a58c526f0242a7df9f0f5f782aae9c8ae5934a0aca8`)
and its `.sha256` are unchanged; installed binaries unchanged.
