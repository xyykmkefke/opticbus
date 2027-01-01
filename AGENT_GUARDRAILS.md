# OpticBus Agent Guardrails

Hard rules for every agent working in this repository. The locked architecture decisions from
the handoff report are not up for re-discussion; the corrections below were verified against
upstream metadata and `rustc 1.100.1` and override the report where they conflict.

## 1. Forbidden dependencies

Never add to any `Cargo.toml` or `Cargo.lock`:

`tokio`, `async-std`, `nokhwa`, `escapi`, `opencv`, `image`, `serde`, `serde_json`, `serde_derive`,
`bincode`, `reqwest`, `hyper`, `tungstenite`, `criterion`, `ort/directml`,
`ort/download-binaries`.

Notes:

- `criterion` hard-depends on `serde`, so it can never coexist with the dependency gate. Benchmarks
  use a plain `[[bench]] harness = false` binary with `std::time::Instant`.
- The gate checks the **normal** dependency graph (`cargo tree -e normal --prefix none`), so a
  dev-only crate cannot trip it; anything reachable from normal dependencies still fails.
- `Cargo.lock` is feature-independent: an optional dependency still lands in the lock file.

## 2. Forbidden APIs

- Any `ws2_32.dll` / `wsock32.dll` / `winhttp.dll` / `wininet.dll` import or call.
- `LockWorkStation`, `SendInput`.
- `SystemTime::now()` — all timestamps come from `QueryPerformanceCounter` /
  `QueryPerformanceFrequency` (or `std::time::Instant`, which is QPC-backed on Windows).
- `std::net` in any crate.

`tests/audit_static.rs` enforces all of the above plus a PE import-table scan of
`target/release/optic-host.exe` (import + delay-import directories).

## 3. Frozen protocol rules (`crates/optic-protocol`)

- `#![no_std]`, zero dependencies.
- Every `repr(C)` struct has a `const` size assertion; `tests/layout.rs` pins offsets.
- Cross-process fields use `u8` for booleans, never `bool`.
- The mailbox header is atomic: `magic: AtomicU32`, packed `status: AtomicU32`
  (`version | modality << 16 | flags << 24`), `write_index: AtomicU32`.
- Publication order: zero mapping → fill slots → `write_index = 0` → `magic.store(OPTIC_MAGIC, Release)`.
- Any layout change bumps `PROTOCOL_VERSION` and the shm/pipe names.

## 4. Coordinate conventions

Origin at the bound display centre, millimetres:

- `+X` user right, `+Y` up, `+Z` toward the user.
- Camera frames are **never mirrored**. `X = -(u_mid - W/2) * Z / fx` is positive when the user
  moves to their right.
- Built-in webcam offset: `[0, screen_height/2 - bezel_inset, 0]` (the camera sits *below* the
  top edge of the panel, not above it).
- Gaze angles: `+X` user right, `+Y` up, radians.
- Head euler: `[yaw, pitch, roll]` degrees; yaw `+` = turn right, pitch `+` = look up,
  roll `+` = tilt toward the subject's right shoulder.
- Hand `is_right_hand` is corrected for non-mirrored frames (MediaPipe assumes a mirrored selfie
  view and must be swapped).

## 5. Model / runtime facts (verified 2026-12-29)

| Item | Fact |
| --- | --- |
| `ort 2.0.0-rc.10` | binds ONNX Runtime **1.22**; v1.1.8 ships a minimal ORT 1.22.1 build (3.21 MB, loads `.ort` only); stock NuGet 1.22.1 (1.22.25, 11.84 MB) also works with `.onnx`. Runtime prefers `<stem>.ort`, falls back to `<stem>.onnx` (`models::model_path`) |
| `.ort` models | converted with ORT 1.22.1 `convert_onnx_models_to_ort --optimization_style Fixed --target_platform amd64 --enable_type_reduction`; the `amd64` target is mandatory (NCHWc fusion) |
| CPU arena | default shared environment arena (`OPTIC_ORT_ARENA` = shared default / per / off); shared cuts live peak from 54.5 WS / 44.3 private to 51.3 / 32.9 MB at ~+0.1 ms replay mean |
| `face_detection_yunet_2026may.onnx` | opencv_zoo, dynamic H/W (both must be divisible by 32; host feeds 512x288), BGR `[0,255]`, 12 outputs stride 8/16/32, faces 10–300 px |
| Face landmarker | default `face_mesh_192.onnx` (468 pts, `[1,3,192,192]` NCHW RGB, logit score) **plus** the classical iris detector in `optic-core::vision`; `OPTIC_FACE_MODEL=v2` falls back to `face_landmarker_v2.onnx` (478 pts, `[1,256,256,3]` NHWC RGB, iris included) |
| Blendshapes | separate MLP (`[1,146,2]` → 52); the 146-point subset includes the 10 iris slots, filled by the synthetic iris ring under mesh192 |
| Palm / hand | `[1,192,192,3]` and `[1,224,224,3]` NHWC RGB in common conversions; world landmarks in metres |
| `windows 0.58` | `IAMCameraControl` needs `Win32_Media_DirectShow`; `GUID_LIDSWITCH_STATE_CHANGE` needs `Win32_System_SystemServices` |
| Appearance gaze models | evaluated offline in v1.1.9 and rejected: MobileGaze MobileOne S0 ONNX (4.97 MB) scored 31.8-50.8% target-mean error / 0-3 of 9 regions on two labelled 108-frame captures at 6.3-6.5 ms per 448x448 crop and +13.8-36.7 MB WS; L2CS-Net ONNX is 95.5 MB fp16 (ResNet-50), above the whole 45 MB budget. Do not add appearance models to `models/` without new offline evidence under the adoption rule |

## 6. Security rules for IPC

- Named pipe client identity comes from `GetNamedPipeClientProcessId`, never from
  `ControlRequest.client_pid`.
- Shared memory and pipe get DACL `IPC_SDDL` **and** mandatory label `IPC_LABEL_SDDL`
  (`S:(ML;;NWNR;;;ME)`) applied with `LABEL_SECURITY_INFORMATION`; the DACL alone does not stop
  same-user low-integrity processes.
- Raw pixels never leave `optic-host`; only `VisionTelemetry` is shared.

## 7. Calibration

- Calibration model (v1.3.0): OGCL v8 unified 14-slot layout `[1, wx, wy, wx², wy², wx·wy,
  look_x, look_y, blink, squint, brow, wy·blink, wy·squint, wy·brow]` where `world =
  eye-in-head gaze + 0.5 * head yaw/pitch` (physical composition, never fitted head
  coefficients); fitted once there are >= 5 confident samples (column-normalised ridge,
  lambda = 1e-3). New fits use the 11 active columns (bias + 7 base features + 3 vertical-eyelid
  interactions); the quadratic slots stay zero so legacy v7 records map into the same layout.
  The 7 base features `[wx, wy, look_x, look_y, blink, squint, brow]` are clamped to their
  calibrated ranges, then all derived terms are recomputed from the clamped base (mirrored by
  `eval_gaze.py`). Legacy OGCL v7 (160 B, quadratic weights in slots 0..10) and v6 (136 B, 8
  linear weights mapped via `[0,1,2,6,7,8,9,10]`) records still load with zero slots for unused
  features, and `to_bytes()` reserializes their original bytes so the drift fingerprint is
  preserved. `format_version()` returns 8/7/6; `n_features()` returns 14/11/8.
- Persist new fits as the 184-byte `OGCL` v8 binary record (magic + version + feature count + 14
  weight rows + residual + 7 base-feature ranges + CRC32); v7 is the fixed 160-byte legacy record
  and v6 the fixed 136-byte legacy record. Bump the version whenever the feature definition
  changes (v6 = `HEAD_GAZE_GAIN = 0.5`, v7 = quadratic world-gaze terms, v8 = vertical-eyelid
  interactions).
- Store container `OGST` v5: header (magic + version + count) + per entry `key (8 B) + meta (16 B:
  reference head euler [yaw,pitch,roll] + eye_distance_mm) + OGCL slot (184 B)` + CRC32; a loaded
  v7/v6 calibration is written as its original record zero-padded to the slot and keeps its own
  header/fingerprint. v4 (160-byte slot, v7/v6), v3 (meta + 136-byte v6) and v2 (no meta +
  136-byte v6) files still load; non-finite meta or negative distance is rejected as corrupt.
  The reference posture is the mean of the confident submitted samples' reference poses.
- **Session drift correction (v1.1.9).** `GazeMapping` = base calibration `predict_unclamped` ->
  `DriftCorrection::apply` -> clamp [0,1]. `DriftCorrection` is per-axis stretch + offset
  (`x' = gain * x + offset`, 4 parameters), fitted by least squares only with >= 5 finite confident
  samples, >= 0.25 predicted span on each axis, gain in [0.5, 2.5] (`DriftError` otherwise). It
  never rewrites the stored calibration and resets to identity on calibration commit/clear, drift
  clear, or device-key change. Since v1.1.10 the drift is also persisted in a separate 46-byte
  `drift.bin` next to `calibration.bin`: magic `OGDR`, version u16 = 1, device key u64, calibration
  fingerprint u32 (CRC32 of the `OGCL` payload **without** its trailing CRC; hashing the full record
  always gives 0x2144df1c), drift x/y (2 f32 each), saved unix seconds u64, CRC32 u32; TTL 1800 s,
  stale / fingerprint-mismatched / non-finite / gain-out-of-range records are ignored, `commit` /
  `clear` / `clear_drift` delete the file, `commit_drift` writes it, and
  `OPTIC_DRIFT_PERSIST=0|off|false|disable` restores memory-only behavior. Use
  `GetSystemTimeAsFileTime` for timestamps (the static audit bans the literal
  `SystemTime::now` token even in comments). Control ops `CommitGazeDrift = 9` and
  `ClearGazeDrift = 10` were appended without changing the frozen request/response layouts
  (`PROTOCOL_VERSION` stays 1); status flags `GAZE_DRIFT_ACTIVE = 1<<4` and
  `GAZE_POSE_OFFSET = 1<<5` (pose/distance thresholds 3 deg yaw / 2.5 deg pitch / 4 deg roll /
  12% eye distance) fit the existing status byte.
- **Calibration capture grids.** Default `optic-gaze-calibrate` stays 9-point 3x3 x6 = 54 samples;
  `--dense` is a 15-point 5x3 x6 = 90-sample experimental mode (within `MAX_SAMPLES = 128`), and
  `--drift` is the 5-point corners+centre x6 = 30-sample drift session. Live guidance shows face
  width px target 240-310, eye distance mm and a +-8 deg head guide; the 40 ms trace appends
  `face_px / eye_z / flags` (existing SAMPLE/COMMIT/VERIFY line formats stay parseable).

## 8. Round-3 rules (verified 2026-12-31)

- **YUY2 is a first-class capture format.** The host pipeline takes `FrameRef` (`Nv12` | `Yuy2`)
  and the capture loop must never drop a frame based on `captured.format == FrameFormat::Nv12`.
  `camera_mf::FRAME_SLACK` stays >= 32 bytes: the YUY2 AVX2 kernel reads 16-byte windows past the
  last row of a row pair (24 B tail) and silently falls back to scalar (2.8-3.3x slower) with 16 B.
- **YUY2 AVX2 downscale cap is 2.666x** (`du <= 174_762` in 16.16 fixed point): the kernel's
  chroma window covers pairs up to `cx+5`; larger ratios take the scalar fallback by design. Do
  not widen the kernel without a bit-exactness test against the scalar path.
- **Non-finite values never cross a module boundary.** Every decoder in `vision.rs` rejects or
  sanitizes NaN/Inf (YuNet score/box/keypoints, landmarker points/presence, blendshapes -> 0.0,
  palm score/regressors, hand landmarks/confidence/handedness); `OneEuroFilter::filter` returns
  the last filtered value (0.0 before any history) for a non-finite sample; calibration
  `from_bytes` rejects non-finite weights and inverted ranges even with a valid CRC.
- **Pipe wire bytes are decoded, not reinterpreted.** `handle_client` reads into a byte buffer and
  goes through `RawRequest` (primitive fields only) + `decode_request` (`ControlOp::from_u8`,
  `Modality::from_u8`, magic check) before building a `ControlRequest`; never `ptr::read` a
  `ControlRequest` straight from the pipe. `handle_client` also checks the host `stop` flag every
  iteration and hangs up, so a stopping host stops answering instead of serving forever.
- **Model / feature-set adoption rule.** A candidate (feature set, k, lambda, model) is adopted
  only if `scripts/eval_gaze.py` shows it consistently better on >= 2 calibration runs and never
  worse on the 8-pair cross-session matrix, and it is reported with 3x3 region hits next to the
  percentage error. Rounds 2-3 closed with no candidate meeting the rule and kept base8 (OGCL v6,
  k = 0.5, lambda = 1e-3). v1.2.0 implemented OGCL v7 per the user's offline batch; its 8-pair
  matrix was mixed (4/8 pairs worse, worst +8.3%, LOTO better on 1/4 runs). v1.3.0 implements
  OGCL v8 (`base8 + wy*blink, wy*squint, wy*brow`): it meets the rule on the 8-pair matrix
  (LOTO 4/4 better, 0/8 cross pairs worse, worst -0.06 pp, mean -1.91 pp, region hits 66/72 vs
  base 59/72), but the 29-session broad check still has session-dependent regressions (worst
  +13.4 pp vs base; v7 +15.4 pp) and interaction weights vary across sessions. Post-release
  live validation (2027-01-01, temp `LOCALAPPDATA`) completed one fresh 9-point v8 calibration +
  `--verify` (9/9, mean 13.3%, max 21.9%), click-anchor `drift.bin` write/restart, and `--sla`
  smoke (section 15 below). Do not claim v7/v8 are globally better or cross-session stable;
  existing v6/v7 calibrations remain valid.
- **Verify reports regions.** `region_of` maps a normalised uv to a row-major 3x3 cell (floor,
  clamped to 0..2; non-finite -> 0); a target hits when the mean prediction lands in the target's
  cell. Every `--verify` run must print per-target `region=w->g hit=0/1` and the `region hits h/9`
  summary.
- **Geometry budget.** `cargo bench -p optic-core --bench geometry_pipeline` asserts the combined
  per-frame geometry stage p99 < 20 us (currently 2.4 us; PnP dominates; worst case with a
  rejected PnP is 9.1 us). The PnP LM loop exits when the relative cost improvement < 1e-9.
- **`--status --json` is hand-written JSON.** Single line, no serde, non-finite floats written as
  `0.0`, strings escaped by `json_escape`; `{"running":false}` (+ `"error"`) with exit code 1 when
  no host answered.

## 9. Round-4 rules (verified 2026-12-31)

- **Capture AVP is off by default (v1.1.10).** `CameraSession::open` tries Media Foundation
  advanced video processing off first and falls back to on only if the open fails;
  `OPTIC_MF_AVP=1|on|true` forces AVP on, `0|off|false|disable` forces it off (no fallback).
  With AVP on this camera's 60 fps timestamps are frame-duplicated 30 fps (every second frame is
  byte-identical; 90/179 identical pairs), and the video processor loads D3D10Warp / d3d11 / dxgi /
  msvproc (~13.25 MB image, WS 50.6 MB). With AVP off the sensor's real 30 unique fps arrives,
  WS drops to ~42.3 MB, private to ~26.5 MB, e2e improves, and CPU roughly halves. Never claim
  60 fps from `MF_MT_FRAME_RATE` alone; check unique frames or the `--sla` interval line.
  `OPTIC_MF_SUBTYPE=nv12|yuy2|mjpg` restricts negotiation to one subtype for diagnostics.
- **Tray calibrate menu (v1.1.10).** `CMD_CALIB = 3` / `CMD_DRIFT = 4` / `CMD_DRIFT_CLEAR = 5`
  spawn the sibling `optic-gaze-calibrate.exe` with `[]` / `["--drift"]` / `["--drift-clear"]`;
  keep `calibrate_args_for` and `calibrate_exe_path` covered by tests, and keep `显示状态` /
  `退出 OpticBus` working.
- **Release package ships all three apps (v1.1.10).** `scripts/package.ps1` builds and stages
  `optic-host.exe`, `optic-gaze-calibrate.exe` and `optic-parallax-demo.exe` (the tray calibrate
  menu launches the sibling calibrator); `scripts/install.ps1` resolves exes from
  `target\release` (repo checkout) or next to `scripts\` (extracted zip) and installs all three.
  Never ship a package with only `optic-host.exe` while the tray menu references the calibrator.
- **Classical iris estimator stays (v1.1.10).** A 14-estimator offline comparison (dark centroid
  baseline vs row bands, dark fractions, column bands, Daugman gradient rings and hybrids) on
  2x108 labelled frames with >= 1.0 s settle found the baseline best or tied; gradient variants
  were 15–78% and unstable. Do not swap the dark-centroid estimator without beating it on both
  LOTO runs and cross-session directions.

## 10. Round-5 rules (verified 2026-12-31)

- **Blink gate thresholds are empirical (v1.1.11).** `eye_openness`/`eye_aspect_ratio` and
  `blink_gated` live in `optic-core::vision`; thresholds `BLINK_EAR_CLOSED = 0.20`,
  `BLINK_EAR_PARTIAL = 0.27`, `BLINK_SCORE_PARTIAL = 0.22`, `BLINK_SCORE_CLOSED = 0.55` were
  measured on the reference camera (open `ear` 0.28-0.36 / blink 0.09-0.24; closed 0.20-0.25 /
  0.23-0.38). A gated frame keeps `valid=1`, head pose and blendshapes but sets
  `gaze_confidence=0`, `gaze_raw_rad=(0,0)`, `gaze_screen_uv=(0.5,0.5)` and resets filters.
  Re-tune with a live `--check` trace (`gconf / blink / ear / ear2`) before changing them.
- **Gaze calibration requires real gaze confidence (v1.1.11).** `SubmitGazeSample` and
  `SubmitGazeAnchor` reject frames with `gaze_confidence < CALIB_MIN_CONFIDENCE`; the calibrator's
  stability/sample/verify paths do the same and show no crosshair while gated. Never fall back to
  `face.confidence` for gaze sampling.
- **`SubmitGazeAnchor = 11` (v1.1.11).** Reuses `target_uv` + `frame_timestamp_us` (0 = newest),
  layouts unchanged, unknown ops 12/255 rejected. Host accumulates up to 64 anchors, fits
  `DriftCorrection::fit_robust` after 8 (Theil-Sen + inlier LS) and persists `drift.bin`;
  misclicks must never drag the gain out of [0.5, 2.5].
- **Camera has no native 60 fps mode (v1.1.11).** `--camera-formats` shows 35 native formats on
  the reference camera, max 30 fps; AVP-on 60 fps is frame duplication. Do not promise 60 unique
  fps without a native format check. `OPTIC_MF_DISABLE_CONVERTERS=1` is a diagnostic only (no
  gain with AVP off); ORT `OPTIC_ORT_ARENA=off` drops WS to ~38.5 MB but raises e2e p99 to ~8 ms,
  so shared arena stays default.
- **Rejected iris alternatives (v1.1.11).** Ellipse/Starburst radial edge fit and MediaPipe Iris
  71-point ONNX (2.65 MB, 5.30 ms/frame) both scored worse than the dark centroid; keep the
  classical detector unless a candidate beats it on both LOTO runs and cross-session directions
  and fits the 4 ms / 45 MB budgets.

## 11. Round-6 rules (verified 2026-12-31)

- **LID_CLOSED is now published (v1.1.12).** `combine_frame_flags` adds the bit only for
  blink-gated frames and clears it otherwise; `--status --json` flags include `lid_closed`.
  Keep the gate decision in the pipeline and the flag combine in the publish path.
- **Adaptive blink thresholds (v1.1.12).** `BlinkBaseline` uses 90 frames, 80th percentile,
  >=15 non-blink samples (`blink < 0.22`); closed = `clamp(0.625*base, 0.17, 0.25)`, partial =
  `clamp(0.84375*base, 0.24, 0.34)`; fixed 0.20/0.27 fallback; `OPTIC_BLINK_FIXED=1` forces
  fixed. Offline replay keeps 131/131 on `check_blinkv5` (+1 FP); do not tune from a single
  live trace without replaying the recorded traces.
- **Anchor quality gates (v1.1.12).** `SubmitGazeAnchor` rejects frames older than 100 ms
  relative to the newest frame; `drift.bin` writes at 8 anchors and every 4 new anchors;
  `QueryGazeStats=12` returns anchor count in `lease_id` and residual micro-UV in
  `frame_timestamp_us` (0 = none); `--status --json` exposes `gaze.anchors/residual_uv`.
  Client `ClickAnchorGate` requires 250 ms dwell, 0.04 UV radius, <=0.15 UV click distance and
  <=150 ms frame age. Never weaken these to make a click test pass. **(v1.1.14: the demo uses
  0.08 UV dwell radius because live gaze jitter resets a 0.04 UV window every ~100 ms; dwell,
  click distance and frame age are unchanged; see §13.)**
- **Protocol ops 1..=12 (v1.1.12).** `QueryGazeStats=12` is read-only and does not require a
  lease; unknown ops 13/255 are rejected. Frozen struct sizes stay 40 B request / 24 B response.
- **Pipe and timer hardening (v1.1.12 / corrected v1.1.13).** Named pipe uses
  `PIPE_REJECT_REMOTE_CLIENTS` and `FILE_FLAG_FIRST_PIPE_INSTANCE` only on the first instance
  (later concurrent instances omit it); do not set FIRST_PIPE_INSTANCE on every instance.
  **Keep `timeBeginPeriod(1)` while the host runs**: removing it in v1.1.12 regressed Media
  Foundation capture from 30.0 fps to 14.5 fps in bright light (A/B confirmed); restore it in
  `SchedGuard` with `timeEndPeriod(1)` on drop. Keep the per-thread high-resolution waitable
  timer for short sleeps (`sleep_precise`; a shared waitable timer deadlocks concurrent
  sleepers), but do not remove the 1 ms timer without a bright-light A/B check of 30 fps.
- **Monitor-aware calibration key (v1.1.12).** New key includes the primary monitor interface
  hash; the host tries the legacy `device_key(cam, 0)` when the new key has no record so old
  calibrations still load. Clearing resets to the preferred key. Do not drop the fallback.
- **Idle backoff and ORT knobs (v1.1.12).** HeadEye/Hand detection backs off to 1/3 after 10
  consecutive misses (first miss still detects); `OPTIC_ORT_SHRINK=1` gave no gain on dark
  frames, `OPTIC_ORT_INTRA=2` saves ~0.3 MB / 2 threads, `OPTIC_ORT_ARENA=off` drops to ~37 MB
  but raises e2e p99 (~7.4 ms detect-only). Keep shared arena + 4 intra as default.
- **OGCL v7 implemented offline (v1.2.0).** v7 uses 11 features / 160 B (`CALIB_BYTES_V6` =
  136); it is now a legacy format read by v8 and reserializes unchanged. The full 8-pair offline
  matrix rejected global adoption under the guardrail rule; keep the mixed-result caveat and
  require live recalibration/verification before claiming v7 accuracy gains.
- **OGCL v8 implemented offline (v1.3.0).** `CALIB_FEATURES` is 14 and `CALIB_BYTES` is 184
  (`CALIB_BYTES_V7` = 160, `CALIB_BYTES_V6` = 136); new fits activate the 11 base+interaction
  columns and leave the quadratic slots zero; v7/v6 load/reserialize unchanged; `OGST` v5 uses
  a 184 B slot and reads v4/v3/v2. The 8-pair matrix passes the rule (`--adopt-check` ADOPT),
  but broad 29-session validation shows worst +13.4 pp and interaction-weight variance; keep the
  cross-session caveat and do not claim v8 is globally better. One live v8 calibration +
  `--verify` passed after release (9/9, 13.3%/21.9%, temp profile; section 15).

## 12. Round-7 rules (verified 2027-01-01)

- **1 ms timer is required for capture (v1.1.13).** `SchedGuard` calls `timeBeginPeriod(1)`
  while the host runs and `timeEndPeriod(1)` on drop; `sleep_precise` stays per-thread.
  `SchedReport` reports both `timer_1ms` and `high_res_timer`. Bright-light A/B: without the
  1 ms timer v1.1.12 gave 14.5 fps (interval 68,953.9 us) vs v1.1.11 / v1.1.13 30.0 fps
  (33,304-33,332 us). Do not remove the timer without re-running that A/B.
- **Live blink evidence (v1.1.13).** `--check` trace: gated frames `flags=0x2a` with
  `gconf=0`, `raw=(0,0)`, `uv=(0.5,0.5)`; open frames `flags=0x28`, `gconf=1`. Gating ratio
  varies with user eye state; keep adaptive thresholds and `OPTIC_BLINK_FIXED=1` fallback.
- **C ABI layout verified (v1.1.13).** A real msys64 gcc consumer compiled/linked against
  `opticbus.dll`: `optic_abi_version()=1`, `sizeof(OpticTelemetrySummary)=80`, offsets
  `timestamp_us=8`, `face_count=20`, `face_confidence=24`, `status_flags=72`; keep
  `include/opticbus.h` in sync with the Rust `#[repr(C)]` struct.
- **Still unexercised (updated v1.3.0).** Dual physical monitors and `OPTIC_ORT_SHRINK=1` with a
  face present; real GUI click stream is now live-verified (v1.1.14 fit; v1.3.0 `drift.bin`
  write/rewrite/restart in a temp profile). Do not claim dual monitors as live-verified.

## 13. Round-8 rules (verified 2027-01-01)

- **Demo click dwell radius is 0.08 UV (v1.1.14).** `CLICK_DWELL_RADIUS_UV = 0.08` in
  `optic-parallax-demo`; 250 ms dwell, 0.15 UV click distance and 150 ms frame age are
  unchanged. Evidence: live jitter reset 0.04 UV every ~100 ms (ready 1.3-5.8%); recorded
  trace ready 13.9% at 0.04 vs 43.4% at 0.08. The window paints `WAIT` / green `READY click`
  when `--anchors` is active; keep that indicator synchronized with `ClickAnchorGate::ready`.
- **Click anchors and `drift.bin` live-verified (v1.1.14 fit, v1.3.0 persistence).** v1.1.14
  accepted 24 real GUI anchors and activated `gaze_drift_active` (RMS 0.1318-0.1330 UV); v1.3.0
  (2027-01-01, temp `LOCALAPPDATA`) observed 8 anchors writing a 46 B `drift.bin`, 11 anchors
  updating memory only (0.1046) without rewriting, 12 anchors rewriting it (0.1264), and a host
  restart restoring `gaze_drift_active` after the HeadEye lease opened the device key. The real
  user calibration was untouched. Do not claim dual-monitor live verification.
- **Adaptive blink follow-up resolved (v1.1.14).** Default adaptive gating was 82-100% in
  some demo sessions vs 0-1% with `OPTIC_BLINK_FIXED=1` in an earlier probe; a `--check`
  session had 0/160 gated. A later 526-frame ear/blink trace showed ear median 0.192 and
  baseline 0.317-0.338: adaptive gated 415/526, fixed thresholds on the same frames gated
  414/526 (79%). High gating tracked genuinely low eye openness (squinting/looking down),
  not an adaptive-threshold bug; do not "fix" adaptive thresholds from mismatched sessions.
  Use fixed mode only to isolate click-gate tests.
- **Soak baseline (v1.1.14).** 3600 bright frames: 3598/3600 valid, 30.0 fps, e2e
  2,677.9 / p99 4,706 us, peak 42.9 MB WS / 27.1 MB private / 20 threads. Keep this as the
  post-v1.1.13 reference for future capture/scheduler changes.

## 14. Round-9 rules (verified 2027-01-01, offline batch)

- **Offline replay soak reference (v1.2.0).** `soak.ps1 -Replay exp_auto.nv12` 6000 frames with a
  face present (`face_valid=1`, no Media Foundation stack): 14.2 s, process mean 2232 / p99
  3955 us, peak 31.2 MB WS / 23.6 MB private / 7 threads, drift 31.0 -> 31.2 / 23.4 -> 23.6 MB.
  Do not compare these numbers directly to live soak memory/thread counts (which include capture).
- **ORT knobs on a face-present replay (v1.2.0).** 4000-frame A/B: default 31.2/23.7 MB, 7 threads,
  2238/4018 us; `OPTIC_ORT_SHRINK=1` no gain; `OPTIC_ORT_INTRA=2` 30.8/23.2 MB, 5 threads,
  2406/4472 us; `OPTIC_ORT_ARENA=off` 28.8/23.5 MB, 2749/8073 us (p99 doubles). Keep shared arena
  + 4 intra as default.
- **`drift.bin` persistence e2e (v1.2.0).** Offline unit test covers 8-anchor first write, 9-11
  no rewrite, 12th rewrite (every 4 new anchors), restart reload, TTL boundary/expiry, calibration
  fingerprint mismatch, and clear; host `--selftest` sends 12 anchors and reloads the store before
  clearing. Live click-triggered write is still not observed; do not claim it without seeing the
  file live.
- **Demo click readiness (v1.2.0).** `ClickAnchorGate::dwell_progress` drives a small top-left
  `WAIT` / `HOLD xx%` / `READY click` hint; no extra window/animation. Secondary-monitor clicks
  are rejected by `primary_uv_from_point`. Selftest and unit tests cover progress/accept/far/stale.
- **Multi-monitor mapping helpers (v1.2.0).** Pure functions in `display.rs` (`point_in_monitor`,
  `primary_uv_from_point`, `virtual_screen_rect_from_monitors`, `monitor_index_at`) are covered by
  synthetic-rect tests (negative origins, secondary rejection, virtual desktop bounds). This laptop
  still has one physical monitor; dual physical monitors remain unverified.




## 15. Round-10 rules (verified 2027-01-01, offline batch)

- **OGCL v8 format (v1.3.0).** Unified 14-slot layout (184 B; 11 active columns: bias + 7 base +
  `wy*blink, wy*squint, wy*brow`), base features clamped before deriving interactions; v7 160 B
  and v6 136 B load/reserialize byte-identically with zero slots for unused features; `OGST` v5
  reads v4/v3/v2 and keeps inner record headers/fingerprints when upgrading. `eval_gaze.py`
  mirrors the active feature set (`--features v8`) and `--adopt-check` prints ADOPT on the
  8-pair matrix. Broad 29-session check: LOTO mean 15.75% -> 15.39%, 812 cross pairs mean 30.14%
  -> 29.28%, hits 3499 -> 3655/7308, p95 +6.31 pp, worst +13.4 pp; interaction weights vary
  across sessions. Existing v6/v7 calibrations remain valid. Post-release live validation
  (2027-01-01, user present, temp `LOCALAPPDATA`): fresh 9-point v8 calibration + `--verify`
  gave 9/9 region hits, mean 13.3% / max 21.9%; real GUI click anchors wrote `drift.bin` at 8
  anchors, kept it unchanged at 11, rewrote it at 12, and restored `gaze_drift_active` after a
  host restart; `--sla 120` PASS (114/120 valid, 30.0 fps, e2e 2749.3/4644 us). The user's real
  `calibration.bin` (174 B) was not modified. Dual physical monitors remain unavailable (only
  `\\.\DISPLAY1` detected). Logs: `~/.capy/work/live_v130_validation.log`,
  `~/.capy/work/live_v8_verify_trace.log`, `~/.capy/work/sla_v130_live.log`.
- **v1.2.0 live smoke (2027-01-01, before the user paused on-screen work).** One `optic-host
  --sla 120` run passed: 120/120 valid, 30.0 fps, crop mean 100.2 / p99 416 us, e2e mean 2529.3
  / p99 3939 us, gated 41 / detect 4 / landmark 116 / iris_fail 0 / gaps>50ms 0; existing v6
  calibration unchanged. Log: `~/.capy/work/sla_v120_live.log`.
- **User resumed and live validation completed (2027-01-01).** The user returned, approved live
  v8 calibration/verify, click/drift, and SLA smoke; all live tests used a temporary
  `LOCALAPPDATA` so the user's real `calibration.bin` stayed untouched. Dual physical monitors
  remain untestable on this single-screen laptop. Do not rerun live camera/calibration tests
  without telling the user first.
- **Tests and gates (v1.3.0).** `cargo test --workspace` 202 passed, clippy `-D warnings` 0,
  `eval_gaze.py --selftest`, host/demo/calibrate `--selftest` and `scripts/check.sh` green.
