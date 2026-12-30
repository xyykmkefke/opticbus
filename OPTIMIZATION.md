# OpticBus Optimization Plan

Baselines below are measured on this machine (see `VERIFICATION.md`). Targets are the M1/M4 gates
from the handoff report.

## 1. Measured baseline vs budget

| Stage | Current | Budget (HeadEye < 4 ms) | Action |
| --- | --- | --- | --- |
| NV12 -> 256x256 NCHW RGB crop | 120 us mean / 120 us p50 (AVX2) | <= 400 us | done: P0-1 AVX2 kernel (target 150-200 us) |
| Face Landmarker inference | not measured (no model/ORT) | ~2.5-3.0 ms | P0-2 session config + layout probing implemented in `ort_backend.rs` (feature `ort-backend`); measurement blocked on assets |
| Blendshape MLP | not measured | <= 0.2 ms | P0-2 same session config |
| Geometry + 1e filter + calibration | < 20 us (unit scale) | <= 100 us | none |
| Seqlock publish (7.3 KB) | < 10 us | <= 50 us | none |
| e2e (dequeue -> publish) | not measured with models | < 10 ms mean, P99 < 14 ms | P0-3 drain reader + timestamp at dequeue |

Hand path: Palm 71 us + Hand 95 us crop (AVX2), inference budget ~6-7 ms of the 8 ms gate.

## 2. P0 — performance work (ordered by expected gain)

### P0-1. AVX2 crop kernel (pixel.rs) — DONE (533 us -> 120 us, 4.4x)
Shipped as `crop_affine_nv12_avx2` with runtime `is_x86_feature_detected!("avx2")` dispatch and the
scalar loop as fallback. Final design differs from the first sketch because both gather-based
variants measured badly on this CPU:
- v1 scalar loads + stack-array packing into `_mm256_setr_epi32`: 416 us (store-forwarding stalls
  on byte/u16 arrays).
- v2 `_mm256_i32gather_epi32` (4 gathers per 8 pixels): 470 us (vpgatherdd is ~60+ cycles here).
- v3 (shipped) 16-byte window loads + `vpshufb`: per chunk of 8 destination pixels, build a byte
  shuffle mask from `x0 - base` (`d * 0x0101 + 0x0100` for luma, `d * 0x02020202 + 0x03020100` for
  chroma), load two 16-byte windows per source row (one per 128-bit half), select the four bilinear
  taps with `vpshufb`, then the same `i32` bilinear and `f32` BT.601 in the scalar order. NCHW
  planes are written with three `_mm256_storeu_ps`. Bit-for-bit identical to scalar.
- Preconditions checked in the dispatcher: `m[0] >= 0` (monotone x), `m[0] <= 4.0` (every chunk fits
  a 16-byte window), 15 bytes luma / 14 bytes chroma tail slack past the last sampled row
  (`camera_mf::read_frame` now keeps `FRAME_SLACK = 16` bytes), `spec.width >= 8`, NCHW layout.
  Rows whose fixed-point `u` offsets exceed +-2^30 also fall back to scalar.
- Measured: Face 256x256 120 us (was 533), YuNet 320x240 144 us, Palm 192x192 71 us, Hand 224x224
  95 us, full 720p frame 1658 us; real UVC 60 fps stream 127.5-133.3 us mean over 120 frames.

### P0-2. ORT session configuration (when assets land) — code landed, runtime unverified
- `ort_backend.rs` (`--features ort-backend`, default off) builds sessions with
  `with_intra_threads(2)`, `with_inter_threads(1)`, `with_memory_pattern(false)`,
  `with_parallel_execution(false)`, `GraphOptimizationLevel::Level3`.
- Input layout is probed from `session.inputs[0]` (`ValueType::Tensor { dimensions }`):
  `[1,3,H,W]` -> NCHW, `[1,H,W,3]` -> NHWC; unsupported dims (dynamic, non-3-channel) are rejected
  as `EngineError::BackendFailure` instead of silently mis-feeding the model. Colour order and
  range come from the asset table (`ModelInput::Image { order, unit_range }`).
- Modality groups: Guard = YuNet; HeadEye = landmarker + blendshape MLP (the MLP input is a
  vector, `ModelInput::Vector`, no image spec); Hand = palm + hand landmarker. `Engine` drops the
  old group before creating the new one.
- Still open: `SetThreadAffinityMask` pinning to a P-core, RSS/arena tuning, and the
  HeadEye < 4 ms / Hand < 8 ms measurement — all need `onnxruntime.dll` 1.20.x and the ONNX files.
- Version pin: `ort = "=2.0.0-rc.9"` and `ort-sys = "=2.0.0-rc.9"` (caret resolves to rc.15 /
  ORT 1.31, and ort-sys rc.10 does not compile with ort rc.9).

### P0-3. Capture / e2e latency hygiene
- Timestamp at `ReadSample` return (dequeue), publish `e2e_latency_us = publish_ts - dequeue_ts`.
- Drain the reader: loop `ReadSample` while `MF_SOURCE_READERF_STREAMTICK` is absent and a sample
  is immediately available, keeping only the newest frame; this prevents 1-3 frame backlog.
- `MF_LOW_LATENCY = 1` is already set; `MF_MT_FRAME_RATE` is now read back from the current media
  type (`camera_mf::current_format`) instead of echoing the requested candidate — this device
  reports 60 fps; `--sla` prints the effective fps from the mean interval (60.6 fps measured).
- Exposure cap at -6 is already active on the test camera.

## 3. P1 — correctness/robustness work (cheap, verifiable now)

| Item | State | Notes |
| --- | --- | --- |
| Crash-reclaim watcher (`OpenProcess(PROCESS_SYNCHRONIZE)` + `WaitForSingleObject(0)`) | implemented this round | poll 20 ms; tested with a real child process |
| Calibration store (`%LOCALAPPDATA%\OpticBus\calibration.bin`, `OGST` container + CRC32) | implemented this round | keyed by FNV-1a(camera id) ^ EDID hash; tested round-trip |
| Power notifications (`RegisterSuspendResumeNotification`, `GUID_LIDSWITCH_STATE_CHANGE`) | implemented this round | hidden message window in `main.rs`, `classify_power_broadcast` tested |
| Tray icon + single-instance exit path | implemented | `tray.rs`: `Shell_NotifyIconW` on its own message-loop thread, tooltip tracks the active modality, right-click menu with status balloon and exit; falls back to headless when the shell is unavailable |
| Calibration pipe ops (`StartGazeCalibration`..`ClearGazeCalibration`) | implemented | `gaze_calib.rs` session: frame pairing by timestamp (`SharedMailbox::read_by_timestamp`), index-addressed sample slots, ridge fit, `OGST` persistence; only accepted from the active lease holder; verified over the real pipe in `--selftest` |
| `--sla` report mode in `optic-host` | implemented | `sla.rs` + `optic-host --sla N`: crop/e2e/interval mean+p50+p99+max and gate verdicts (crop mean <= 400 us, e2e mean < 10 ms / p99 < 14 ms) |

## 4. P2 — memory and audit

- RSS: keep ORT arena off; MF now starts lazily on the first camera open and is dropped when the
  modality returns to `Idle` or the power policy stops capture (the old loop also dropped the
  guard after the first frame while keeping the session alive, which is fixed). Measured idle
  tray host: 12.8 MB working set / 3.5 MB private bytes / 10 threads — the working set is above
  the 8 MB sketch because it includes shared system DLL pages; private bytes are 3.5 MB.
- Telemetry slot: 7.36 KB/slot x 4 = 29.4 KB total, writes ~430 KB/s at 60 fps. Only
  `faces[0].blendshapes` is used; shrinking `faces[1..4]` would save 2.5 KB/slot if ABI v2 happens.
- Audit: add a `cargo tree -e normal` check so dev-only crates cannot trip the lock gate; keep the
  PE import scan on the release binary (already passing).

## 5. Verification commands

```
cargo test --workspace
cargo bench -p optic-core
cargo build --release -p optic-host
target/release/optic-host.exe --selftest
target/release/optic-host.exe --frames 60
target/debug/optic-parallax-demo.exe --selftest
```
