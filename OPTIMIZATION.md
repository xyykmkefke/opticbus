# OpticBus Optimization Plan

Baselines below are measured on this machine (see `VERIFICATION.md`). Targets are the M1/M4 gates
from the handoff report.

## 1. Measured baseline vs budget

| Stage | Current | Budget (HeadEye < 4 ms) | Action |
| --- | --- | --- | --- |
| NV12 -> 256x256 NCHW RGB crop | 533 us mean / 496 us p50 | <= 400 us | P0-1 AVX2 kernel (target 150-200 us) |
| Face Landmarker inference | not measured (no model/ORT) | ~2.5-3.0 ms | P0-2 ORT session config + single-thread pinning |
| Blendshape MLP | not measured | <= 0.2 ms | P0-2 same session config |
| Geometry + 1e filter + calibration | < 20 us (unit scale) | <= 100 us | none |
| Seqlock publish (7.3 KB) | < 10 us | <= 50 us | none |
| e2e (dequeue -> publish) | not measured with models | < 10 ms mean, P99 < 14 ms | P0-3 drain reader + timestamp at dequeue |

Hand path: Palm 286 us + Hand 389 us crop, inference budget ~6-7 ms of the 8 ms gate.

## 2. P0 — performance work (ordered by expected gain)

### P0-1. AVX2 crop kernel (pixel.rs)
Current scalar loop is fixed-point integer bilinear + f32 BT.601 conversion; ~8.1 ns/pixel.
Design:
- Add `#[target_feature(enable = "avx2")]` variants for `crop_affine_nv12`, dispatched once via
  `is_x86_feature_detected!("avx2")`, with the current scalar loop kept as fallback.
- Process 8 destination pixels per iteration: compute 8 fixed-point `u` values with one
  `_mm256_mullo_epi32` step, derive `x0/x1/fx`, gather the two Y rows with `_mm256_i32gather_epi32`
  (or scalar loads into `_mm256_set_epi32` — gather on Alder Lake is ~12 cycles, scalar loads may
  win), do the bilinear in `i32`, convert 8 lanes to `f32`, run BT.601 with `_mm256_fmadd_ps`,
  clamp with `_mm256_min_ps/_mm256_max_ps`, and write the three NCHW planes with `_mm256_storeu_ps`.
- Store NCHW planes directly (three contiguous 8-float stores) — this is the layout both model
  tables expect.
Expected: 533 us -> 150-200 us (2.5-3.5x), leaving ~3.5 ms of the HeadEye gate to inference.

### P0-2. ORT session configuration (when assets land)
- `SessionBuilder`: `intra_op_num_threads = 2`, `inter_op_num_threads = 1`,
  `enable_cpu_mem_arena = false`, `enable_mem_pattern = false`, `graph_optimization_level =
  Level3`, `execution_mode = Sequential`.
- Pin the worker thread to a P-core (`SetThreadAffinityMask`) to avoid E-core migration jitter;
  measure p99, not just mean.
- Probe `session.inputs[0]` dimensions at load and select `TensorLayout::{Nchw, Nhwc}` and
  `ColorOrder` from the real model instead of hard-coding the report table.
- Load both Face Landmarker graphs (478-pt + blendshape MLP) into one session group; drop the
  whole group on modality switch (already enforced by `engine.rs`).

### P0-3. Capture / e2e latency hygiene
- Timestamp at `ReadSample` return (dequeue), publish `e2e_latency_us = publish_ts - dequeue_ts`.
- Drain the reader: loop `ReadSample` while `MF_SOURCE_READERF_STREAMTICK` is absent and a sample
  is immediately available, keeping only the newest frame; this prevents 1-3 frame backlog.
- `MF_LOW_LATENCY = 1` is already set; verify `MF_MT_FRAME_RATE` actually landed at 60 fps on
  devices that silently downgrade to 30.
- Exposure cap at -6 is already active on the test camera.

## 3. P1 — correctness/robustness work (cheap, verifiable now)

| Item | State | Notes |
| --- | --- | --- |
| Crash-reclaim watcher (`OpenProcess(PROCESS_SYNCHRONIZE)` + `WaitForSingleObject(0)`) | implemented this round | poll 20 ms; tested with a real child process |
| Calibration store (`%LOCALAPPDATA%\OpticBus\calibration.bin`, `OGST` container + CRC32) | implemented this round | keyed by FNV-1a(camera id) ^ EDID hash; tested round-trip |
| Power notifications (`RegisterSuspendResumeNotification`, `GUID_LIDSWITCH_STATE_CHANGE`) | implemented this round | hidden message window in `main.rs`, `classify_power_broadcast` tested |
| Tray icon + single-instance exit path | plan | `Shell_NotifyIconW` in a message-loop thread |
| Calibration pipe ops (`StartGazeCalibration`..`ClearGazeCalibration`) | plan | needs landmark stream from ORT |
| `--sla` report mode in `optic-host` | plan | prints p50/p99 e2e and crop stats over N frames |

## 4. P2 — memory and audit

- RSS: keep ORT arena off; idle host should stay under 8 MB because MF starts lazily on first
  lease (currently `MfGuard` is created at process start in tray mode — move it behind the first
  lease).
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
