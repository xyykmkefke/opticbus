# OpticBus Optimization Plan

Baselines below are measured on this machine (see `VERIFICATION.md`). Targets are the M1/M4 gates
from the handoff report.

## 1. Measured baseline vs budget

| Stage | Current | Budget (HeadEye < 4 ms) | Action |
| --- | --- | --- | --- |
| NV12 -> 256x256 NCHW RGB crop | 120 us mean / 120 us p50 (AVX2) | <= 400 us | done: P0-1 AVX2 kernel (target 150-200 us) |
| Face Landmarker inference | not measured (no model/ORT) | ~2.5-3.0 ms | P0-2 session config + layout probing implemented in `ort_backend.rs` (feature `ort-backend`); measurement blocked on assets |
| Blendshape MLP | not measured | <= 0.2 ms | P0-2 same session config |
| Geometry + 1e filter + calibration | 2.0 us mean / 2.1 us p99 (geometry_pipeline bench), worst case 5.2 us | <= 100 us | done: P0-4 PnP LM convergence threshold |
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
  planes are written with three `_mm256_storeu_ps` (NHWC: the three 8-lane vectors are interleaved
  into 24 contiguous floats). Bit-for-bit identical to scalar for both layouts.
- Preconditions checked in the dispatcher: `m[0] >= 0` (monotone x), `m[0] <= 4.0` (every chunk fits
  a 16-byte window), 15 bytes luma / 14 bytes chroma tail slack past the last sampled row
  (`camera_mf::read_frame` now keeps `FRAME_SLACK = 16` bytes), `spec.width >= 8`.
  Rows whose fixed-point `u` offsets exceed +-2^30 also fall back to scalar.
- Measured: Face 256x256 NHWC 117 us (NCHW 120, was 533), YuNet 512x288 261 us, Palm 192x192 71 us,
  Hand 224x224 100 us, full 720p frame 1537 us; real UVC 60 fps stream 127.5-133.3 us mean over 120
  frames (256x256 ROI) and 213-304 us on frames that crop the full frame for YuNet.

### P0-1b. YUY2 AVX2 crop kernel — DONE (scalar 266-1096 us -> 96-337 us, 2.8-3.3x)
Shipped as `crop_affine_yuy2_avx2` (v0.1.24), same structure as the NV12 kernel for packed
`[Y0, U, Y1, V]` frames (the fallback format UVC cameras negotiate when they do not offer NV12).
- Luma: one 16-byte window per 128-bit half, mask `dx * 0x0202 + 0x0200` reads bytes `2d, 2d+2`; a
  second window four pixels right (`mask - 0x0808`, blended on `dx > 3`) extends the step from
  2.0 to 2.666 so the full-frame YuNet crop (1280x720 -> 512x288, `m[0] = 2.5`) stays on AVX2
  (YuNet row went 1092 us scalar -> 337 us).
- Chroma: two windows per half — `cx * 4` with `dc * 0x04040404 + 0x07050301`, and `(cx + 2) * 4`
  with `mask - 0x08080808` blended on `dc > 2`. Window B holds pairs `cx+2..cx+5` and a lane needs
  its own pair and the next one, so `dc <= 4` is the hard bound; that caps `m[0]` at 2.666 fixed
  point 174_762. The randomized parity test caught a `m[0] = 2.93` case where `dc = 5` wrapped the
  mask byte modulo 16 and read the wrong pair — this is why the cap is not 3.0.
- Edge clamping needs no guard: `min`/`max` clamping is monotone, so a chunk's source span never
  grows past `3 * m[0]` pixels (the same argument holds for the NV12 kernel, confirmed by the new
  randomized NV12 test up to `m[0] = 4.0`).
- Measured (`cargo bench -p optic-core`, v0.1.24 run): Face 170 us (scalar 501), YuNet 337 us
  (scalar 1096), Palm 96 us (scalar 266), Hand 133 us (scalar 377); within ~15% of NV12
  (148 / 295 / 81 / 117 us). Tests: `yuy2_avx2_matches_scalar_bit_for_bit` (7 affines x 5 specs,
  direct kernel calls) and `yuy2_avx2_matches_scalar_randomized` (4 seeds x 260 cases), both
  asserting raw `f32` bit equality against `crop_affine_yuy2_scalar`.

### P0-2. ORT session configuration — DONE, measured with the real models (ORT 1.20.24, refreshed on ORT 1.22.25 in v1.1.6)
- `ort_backend.rs` (`--features ort-backend`; the host enables it, so `optic-host` always builds
  with it) builds sessions with `with_intra_threads(4)` (`OPTIC_ORT_INTRA` overrides),
  `with_inter_threads(1)`, `with_memory_pattern(false)`, `with_parallel_execution(false)`,
  `with_intra_op_spinning(true)`, `GraphOptimizationLevel::Level3`.
- Thread sweep on the i9-14900HX (`--probe-models 40`, Face Landmarker / palm / hand):
  intra=1: 7.51 / 9.55 / 3.67 ms; intra=2: 5.33 / 6.25 / 2.16 ms; intra=3: 4.98 / 5.60 / 1.73 ms;
  intra=4: 4.58 / 4.46 / 1.45 ms; intra=6: 4.43 / 3.86 / 1.21 ms; intra=8: 5.26 / 3.80 / 1.15 ms.
  intra-op spinning made < 0.2 ms difference. 4 threads is the knee (6 threads buys ~0.15 ms on the
  landmarker at the cost of two more pool threads).
- Final single-frame latency (`--probe-models 60`, idle machine, 4 intra threads):
  YuNet 512x288 **1.91 ms** (p99 2.40), Face Landmarker 256x256 **4.84 ms** (p99 5.50),
  blendshapes **0.75 ms** (p99 1.40), palm 192x192 **4.73 ms** (p99 5.35), hand landmarker 224x224
  **1.66 ms** (p99 2.31).
  - Guard (YuNet): 1.9 ms, inside the ~4 ms guard slice.
  - HeadEye: detect frame 1.9 ms; landmark frame 4.84 + 0.75 + 0.2 crop = **~5.8 ms**, i.e. the
    **4 ms M1 target is missed by ~1.8 ms** on this CPU. The landmarker alone (4.84 ms) is over the
    gate; the blendshape MLP and the crop together are only 0.95 ms. Closing the gap needs a
    different landmarker (the lite/fp16 conversion), ORT's MLAS NCHWc layout (already on at Level3),
    or moving the landmarker to the iGPU EP — none of which is in the dependency budget yet.
  - Hand: detect frame (palm) 4.7 ms, landmark frame (hand landmarker) 1.7 ms; even both in one
    frame would be 6.4 ms, inside the 8 ms gate.
- Input layout is probed from `session.inputs[0]` (`ValueType::Tensor { dimensions }`):
  `[1,3,H,W]` -> NCHW, `[1,H,W,3]` -> NHWC; a dynamic batch dim counts as 1; dynamic spatial dims
  fall back to the asset table's canonical spec (YuNet `[1,3,-1,-1]` -> 512x288, because the stride
  8/16/32 heads need both dims divisible by 32); anything else is rejected as
  `EngineError::BackendFailure`. Colour order and range come from the asset table
  (`ModelInput::Image { order, unit_range }`); the four non-YuNet models are NHWC RGB `[0,1]`.
- Modality groups: Guard = YuNet; HeadEye = YuNet + Face Landmarker + blendshape MLP (the MLP input
  is a vector, `ModelInput::Vector`, no image spec); Hand = palm + hand landmarker. `Engine` drops
  the old group before creating the new one. The pipeline lives in `optic-host::pipeline`.
- `models/` is resolved next to the exe first (`optic_core::models::default_model_dir`), then the
  working directory, so a shortcut started elsewhere still finds the weights.
- DONE (v0.1.19): one process-global ORT thread pool (`ort::init().with_global_thread_pool`, intra
  = `OPTIC_ORT_INTRA`, inter = 1, spin on; sessions then run with `DisablePerSessionThreads`) plus
  `session.use_env_allocators=1`. HeadEye threads 32 -> 24; latencies YuNet 1.91 -> 1.68, Face
  Landmarker 4.84 -> 4.38, blendshapes 0.75 -> 0.63, palm 4.73 -> 4.19, hand 1.66 -> 1.27 ms;
  HeadEye landmark frame ~5.8 -> ~5.2 ms; `--sla 60` e2e 7.2 -> 5.56 ms mean, p99 11.2 -> 10.26 ms.
- Still open: a lite landmarker (the ~5 ms landmarker is the whole HeadEye gap); the blendshape
  MLPMixer has ~32 M MACs so a hand-written kernel would be slower than the ~0.8 ms ORT session.
  Pinning to P-cores was revisited in v1.1.6 (P0-5): the earlier `ProcessorAffinity = 0xFFFF`
  test was wrong because the CPU sets report the P-cores as efficiency class **1** (logical
  processors 0-15, SMT pairs) and the E-cores as class 0, so the first pin attempt landed on the
  E-cores.
- Version pin (v1.1.6): `ort = "=2.0.0-rc.10"` and `ort-sys = "=2.0.0-rc.10"` (caret resolves to
  rc.15 / ORT 1.31; ort and ort-sys must match). Runtime needs `onnxruntime.dll` 1.22.x next to
  the exe (measured: 1.22.25 from NuGet `microsoft.ml.onnxruntime.1.22.1`).

### P0-2b. int8 quantization of the Face Landmarker — TRIED AND REJECTED (v0.1.24)
- Goal: close the 4 ms HeadEye gap by swapping fp32 weights for int8.
  Measured on ORT 1.32 CPU (4 threads, dummy 256x256x3 NHWC input, 40 runs):
  fp32 **3.73 ms** mean; `quantize_dynamic` QInt8 **23.41 ms**, QUInt8 **9.22 ms**; static QDQ
  (per-channel, MinMax calibration) QUInt8 **10.45 ms**, QInt8 **13.10 ms**. The graph is a mix of
  ops without int8 kernels (QDQ inserts dequant/quant around each), so quantization is 2.5-6x slower
  than fp32 here. fp16 was not tried (no CPU SIMD benefit, extra casts). Closing the 4 ms gap needs
  a smaller landmarker model or a GPU EP (DirectML is on the forbidden list).

### P0-3. Capture / e2e latency hygiene
- Timestamp at `ReadSample` return (dequeue), publish `e2e_latency_us = publish_ts - dequeue_ts`.
- Drain the reader: loop `ReadSample` while `MF_SOURCE_READERF_STREAMTICK` is absent and a sample
  is immediately available, keeping only the newest frame; this prevents 1-3 frame backlog.
- `MF_LOW_LATENCY = 1` is already set; `MF_MT_FRAME_RATE` is now read back from the current media
  type (`camera_mf::current_format`) instead of echoing the requested candidate — this device
  reports 60 fps; `--sla` prints the effective fps from the mean interval (60.6 fps measured).
- Exposure: the manual `-6` (1/64 s) cap left this sensor at mean luma Y=20 in a lit room while
  device auto exposure reaches Y=80 at the same 60.3 fps (and manual `-2` / `0` reach Y=99 / 173
  with the frame rate still ~60 fps). The default is now auto exposure; `OPTIC_EXPOSURE_LOG2=<n>`
  forces a manual cap. With auto exposure a tracked face gives 180/180 valid telemetry frames
  (vs 110/120 at `-6`) and `--sla 120` passes with landmark frames included (e2e 7.2 ms mean,
  p99 11.2 ms).

- Contention: with the desktop at 90-100% CPU (browser + background apps) the landmark-frame e2e
  rises from ~6 ms to 13-23 ms (observed in the demo status line) and `--probe-models` latencies
  grow 2-3x. v1.1.6 adds scheduling hardening (P0-5): under a 12-process CPU load the replay p50
  drops 21% and p99 15% versus v1.1.5, but the budget is still stated for an otherwise idle
  machine.

### P0-4. PnP Levenberg-Marquardt convergence threshold — DONE (v0.1.33 + v1.1.1)
`benches/geometry_pipeline.rs` (round 3) showed the geometry stage is dominated by
`solve_head_pose`: everything else is <= 0.05 us. Two findings:
- The LM loop's convergence branch (`if rel < 1e-9 { // converged }`) had an empty body, so it kept
  iterating to the 40-iteration cap / until no step was accepted.
- With the relative cost-improvement threshold at 1e-9 the 5 recorded landmark fixtures took on
  average 8.4 iterations / 77 residual evaluations; a structurally inconsistent landmark set (a
  partial or noisy face) stalls for 27 iterations / 220 residual evaluations before the RMS gate
  rejects it (~9 us, then the 2D fallback runs).

Measured on the fixtures in `crates/optic-core/tests/pnp_fixtures.rs` for candidate thresholds
(angles vs the independent reference, 0.052 deg max at every threshold):

| rel threshold | mean iterations | mean residual evals | max angle diff | rejected set |
| --- | --- | --- | --- | --- |
| 1e-9 (old) | 8.4 | 76.8 | 0.052 deg | 27 iters / 220 evals |
| 1e-6 | 8.0 | 69.6 | 0.052 deg | 26 iters / 202 evals |
| 1e-5 (shipped) | 6.2 | 51.6 | 0.052 deg | 26 iters / 202 evals |
| 1e-4 | 5.4 | 44.4 | 0.051 deg | 19 iters / 145 evals |

Shipped 1e-5 (same fixture angles, ~33% fewer residual evaluations). Bench after the change
(600 iterations, release): PnP 1.3 us (was 1.4), `head_euler_deg` 1.9 us (was 2.0), combined
per-frame geometry stage 2.0 us mean / 2.1 us p99 (was 2.34 / 2.40), worst case with a rejected
PnP 5.2 us (was 9.1; an earlier post-change run measured 1.72 / 1.90 and 3.96). Replay output on
the recorded NV12 and YUY2 frames is bit-identical to the pre-change run.

### P0-5. Scheduling hardening + ORT 1.22 upgrade — DONE (v1.1.6)

Goal: stop the e2e p99 from doubling under desktop load and pick up any runtime-side gain.
Offline only (no camera): replay of `exp_auto.nv12` (200 frames, 1280x720) and `--probe-models 60`,
interleaved A/B against the v1.1.5 binary (`ort 2.0.0-rc.9` + ORT 1.20.24).

- `optic-host::sched` (`apply_current_thread` is the first line of `main`):
  disable EcoQoS (`SetProcessInformation(ProcessPowerThrottling)`), `ABOVE_NORMAL_PRIORITY_CLASS`,
  `THREAD_PRIORITY_HIGHEST` + MMCSS `Games`/`AVRT_PRIORITY_HIGH`, `timeBeginPeriod(1)`, and
  process + thread CPU-set pinning to the highest `EfficiencyClass` (`GetSystemCpuSetInformation`:
  on the i9-14900HX class 1 = logical 0-15 = 8 P-cores with SMT, class 0 = logical 16-31 = 16
  E-cores). `OPTIC_SCHED=off|normal|high` (default `high`), `OPTIC_SCHED_STEPS` for bisecting,
  `OPTIC_SCHED_LOG=1` prints the report. `SchedGuard` reverts MMCSS and the timer on drop.
  The first version selected the **lowest** class and was 2x slower (pinned to E-cores); the
  ctypes dump of the CPU sets (core index pairs 0,0 2,2 ... 14,14 at class 1) showed class 1 is
  the P-core class on this machine.
- ORT `2.0.0-rc.9` -> `2.0.0-rc.10` (ONNX Runtime 1.22.25). rc.10 API changes handled in
  `ort_backend.rs`: `TensorRef::from_array_view` instead of `Tensor::from_array` (no input copy),
  `ort::inputs!` returns the vec directly, `Session::run` takes `&mut self`, output shape is a
  `Shape` (derefs to `[i64]`), `ValueType::Tensor { shape, .. }`. `with_prepacking(false)` added
  to `build_session` (prepacking off was neutral-to-slightly-better in the probe and does not
  change replay output).
- Probe medians (3 interleaved runs, 60 iterations each, `OPTIC_SCHED=off`):
  YuNet 1.97 -> **1.65 ms**, Face Landmarker 5.32 -> **5.14 ms**, blendshapes 0.81 -> 0.86 ms,
  palm 5.13 -> 5.06 ms, hand 1.64 -> 1.55 ms.
- Replay (interleaved, 6 reps idle / 4 reps under 12 busy Python processes):

  | condition | idle p50 | idle p99 | load-12 p50 | load-12 p99 |
  | --- | --- | --- | --- | --- |
  | v1.1.5 binary (rc.9 + ORT 1.20.24) | 7.36 ms | 12.21 ms | 13.73 ms | 20.92 ms |
  | v1.1.6, `OPTIC_SCHED=off` | 7.37 ms | 11.92 ms | 13.85 ms | 21.09 ms |
  | v1.1.6, default `high` | **7.07 ms** | **11.13 ms** | **11.13 ms** | **16.22 ms** |

  Second idle run (after a rebuild): old 6.16 / 10.56 ms, new-high 5.94 / 8.72 ms; under load
  old 14.07 / 20.56 ms, new-high 11.11 / 17.51 ms. Direction is consistent: ~4% p50 / ~9-17% p99
  idle, ~21% p50 / ~15% p99 under load. A separate bisect (`OPTIC_SCHED_STEPS`) on a noisy moment
  ranked `cpus` alone and `prio,threadprio` best, with the full set within noise of them; all
  steps stay on by default.
- Replay telemetry is identical to v1.1.5 on all raw fields (`conf`, `eye_raw_mm`, `euler_deg`,
  `gaze_rad`, `uv`, `blendshape_max`); `eye_filtered_mm` varies by 0.1 mm between runs of the
  *same* binary because the replay feeds wall-clock timestamps into the One Euro filter.
- Memory unchanged: peak working set during the 200-frame HeadEye replay 58.2 MB (old) vs 59.9 MB
  (new), peak private 60.5 vs 59.4 MB - within noise, so prepacking off / ORT 1.22 do not move
  the 45 MB budget.
- Not changed: FaceMesh 192 landmarker swap (blocked on iris accuracy, see the workspace research
  report), blendshape Rust kernel (32 M MACs), gaze model (stays base8 / OGCL v6 / k=0.5).

### P0-6. FaceMesh 192 + classical iris — HeadEye 4 ms target met (v1.1.7)

Goal: close the HeadEye 4 ms gap (v1.1.6: ~6.2 ms landmark frame) without a GPU EP.
The 192x192 FaceMesh (468 points, 35 MMac vs 113 MMac for the 478-point Face Landmarker) runs in
1.54 ms on this CPU but has no iris output; the iris is recovered with classical CV.

- Iris detector (`optic-core::vision::iris_centre_from_luma`): crop the 16-point eye contour
  (scale 2.3x) from the full-resolution luma plane (NV12 Y / YUY2 even byte) into a 96x96
  bilinear grid, threshold the central 50% x 40% region at its 12th percentile, take the centroid
  of the dark pixels; reject when the dark/mean contrast is < 8 luma (blink / flat). Synthetic
  iris slots (centre + right/top/left/bottom ring, same order as the 478 model) feed geometry and
  the blendshape MLP. On iris failure the frame keeps the PnP head pose and blendshapes and reports
  no gaze.
- Offline iris agreement (24 eye-open frames + 57-frame gaze sweep): dark centroid vs 478-model
  iris centre residual after constant bias 1.1-1.3 px mean, p95 2.9-3.0, max 4.8-6.5; motion range
  x 12.2 vs 12.4 / 27.8 vs 29.3 px, y 14.7 vs 14.5 / 14.6 vs 14.7 px; phase-mean corr 0.99-1.00.
- 9-target capture simulation (2 x 108 frames, stable half of each hold, blink frames dropped):
  v2 LOTO 10.7% / 8/9, cross 18.4% / 5/9; 192+CV LOTO 13.8% / 7/9, cross 16.2% / 8/9.
- Probe: `face_mesh_192.onnx` 1.54 ms vs `face_landmarker_v2.onnx` 4.88 ms; blendshapes 0.73 ms.
  Replay 200 frames (`OPTIC_SCHED=off`): 2.98 ms mean / 2.82 p50 / 5.43 p99 vs 6.21 / 6.07 / 9.54 ms.
- Live (`--sla 120`): e2e mean 3.12 ms / p50 2.97 / p99 7.40 ms (v2: 7.89 / 7.77 / 12.06 ms).
  Live 9-point `--verify`: **9/9 regions, 7.4% mean / 12.8% max** (v2: 8/9, 13.4% / 25.6%).
  Three-minute soak: 10798/10800 valid, 60.0 fps, e2e 3.07 ms mean / 2.97 p50 / 5.30 p99 (v1.1.6
  6.18 / 5.92 / 10.17 ms), peak memory 68.3 MB WS / 54.6 MB private (v1.1.6 75.2 / 64.7 MB).
- Shipped as the default; `OPTIC_FACE_MODEL=v2` keeps the 478 model. 45 MB memory is still not met
  (54.6 MB private peak) - the next lever there remains an ORT minimal build.

### P0-7. Minimal ONNX Runtime + ORT-format models + shared arena — memory halved (v1.1.8)

Goal: close the 45 MB memory budget after P0-6 (live peak 68.3 MB WS / 54.6 MB private).

- Minimal ORT 1.22.1 build (`--minimal_build extended --include_ops_by_config ... --disable_ml_ops`):
  `onnxruntime.dll` 3,211,264 B vs 12,416,032 B stock (-73%). Needs `onnx_minimal.cmake` from
  v1.22.0 (missing upstream in v1.22.1, issue #25796) and `.ort` models
  (`convert_onnx_models_to_ort --optimization_style Fixed --target_platform amd64
  --enable_type_reduction`); without `--target_platform amd64` NCHWc fusion is skipped and Conv
  models run 3-7x slower. Recipe in `models/README.md`.
- Shared environment CPU arena (default): `CreateArenaCfg(max_mem=0, kSameAsRequested, -1, -1)` +
  `CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault)` + `CreateAndRegisterAllocator` on
  the ORT environment, sessions keep `session.use_env_allocators=1`. One arena for YuNet + mesh192
  + blendshape instead of three. `OPTIC_ORT_ARENA=per|session|separate` / `off`.
- Offline replay 600 frames x2 (same exe, interleaved): stock DLL + `.onnx` 50.1-50.4 MB WS /
  44.2-45.2 MB private, 2456-2469 us mean, p99 4.3-4.5 ms; minimal + `.ort` per-session 34.1 / 33.8
  MB, 2515-2549 us, p99 4.62 ms; minimal + `.ort` shared **30.9 / 23.4 MB**, 2587-2671 us, p99
  4.67-5.07 ms; arena off 28.2-31.9 / 22.1-25.1 MB, 3065-3365 us, p99 8.8-9.7 ms. Telemetry
  identical (`gaze_rad [-0.150, 0.017]`, `euler [5.6, -5.1, -5.8]`, `blendshape_max 0.575`).
- Probe (minimal + `.ort`): Guard 1.40, YuNet 1.39, FaceMesh 192 1.48, blendshape 0.71, palm 4.31,
  hand 1.31 ms - on par with stock.
- Live (user present): `--sla 120` e2e mean 2858 us / p99 4929 us PASS (per-session A/B 2693 /
  4560 us); 3-minute soak 10799/10800 valid, 60.0 fps, e2e mean **2690 us** / p50 2612 / p99
  **4549 us** PASS, peak **51.3 MB WS / 32.9 MB private** (v1.1.7 68.3 / 54.6 MB; drift 51.0->51.2
  / 32.5->32.7). Arena off soak: maxWS 54.4 / private 36.2 MB, e2e 2959 / p99 8184 us - not default.
- 45 MB: private memory now under budget (32.9 MB); working set 51.3 MB is ~6 MB over. Live adds
  ~20 MB WS over replay (camera / Media Foundation DLLs and buffers); capture-side attempts
  (`MF_READWRITE_DISABLE_CONVERTERS` breaks camera open with 0x80070057, `MF_SOURCE_READER_DISABLE_DXVA`
  no change) did not help. Next lever would be replacing the MF conversion/capture path itself.

### P0-8. Gaze accuracy: session drift correction + capture upgrades + offline model checks (v1.1.9)

Goal: make screen-region gaze reliable across sessions/postures after the v1.1.8 verify dropped to
6/9 / 22.2% purely from posture/calibration drift (offline replay was bit-identical).

- **A — session drift correction (shipped, default-on when fitted).** `DriftCorrection` fits a
  per-axis stretch + offset (4 parameters) over the base calibration's unclamped predictions:
  `x' = gx * x + ox`, `y' = gy * y + oy` (least squares, needs >= 5 confident finite samples,
  >= 0.25 predicted span per axis, gain in [0.5, 2.5]; clamped to [0, 1] after the correction).
  `GazeMapping` = base calibration (`predict_unclamped`) -> drift -> clamp. Memory-only in the host
  in v1.1.9 (v1.1.10 adds a 30-min persisted `drift.bin`, see P0-9); reset on commit / clear
  calibration, clear drift, or device-key change; the stored `OGCL` calibration is never rewritten. Protocol `CommitGazeDrift = 9` /
  `ClearGazeDrift = 10` (frozen layouts unchanged), flags `GAZE_DRIFT_ACTIVE = 1<<4`,
  `GAZE_POSE_OFFSET = 1<<5` (live vs stored reference posture: yaw 3 deg / pitch 2.5 deg /
  roll 4 deg / eye distance 12%). `optic-gaze-calibrate --drift` = 5-point corners+centre x6
  samples; `--drift-clear` headless clear.
- **B — calibration capture upgrades.** Store v3 records the reference posture + eye distance
  (16 B meta before each `OGCL` record; v2 files still load). `Flow` parameterised by grid and
  samples/target: `--dense` 15-point 5x3 x6 = 90 samples (MAX_SAMPLES 64 -> 128), default 9-point
  unchanged. Live window shows distance guidance (face width px target 240-310, eye distance mm),
  head pose guidance (+-8 deg) and drift/pose-offset flags; trace appends face_px / eye_z / flags.
- **Offline evidence (C, existing dumps).** `eval_gaze.py --matrix-calib ... --adopt-check` over
  4 calibration x 6 verify dumps: baseline `base8` is the only candidate with zero worse pairs;
  quadratic/interaction terms, gaze-only, gaze+look, gaze+lids, explicit yaw/pitch, per-axis sets
  and k=0 are rejected (worst deltas +4.1%..+23.8%). k sweep 0-1 and lambda sweep 1e-6-1 show no
  consistent winner; log-level 3D rotation / roll / head-term variants also do not dominate
  (lower gain helps drifted runs but loses same-posture hits). At v1.1.9 the decision was to keep
  `base8` (OGCL v6, k=0.5, lambda=1e-3); v1.2.0 implements OGCL v7 (see P0-14) while preserving
  v6 loading. Posture drift is still handled by A instead of a global feature change.
- **Offline evidence (D, appearance models).** MobileGaze MobileOne S0 ONNX (4.97 MB) on two
  labelled 108-frame calibration captures (crop scales 1.0-2.5, YuNet crop, ridge yaw/pitch->uv):
  target-mean error 31.8-50.8%, region hits 0-3/9 (vs geometric 8-14% / 8-9 hits), latency
  6.3-6.5 ms per 448x448 crop, +13.8 MB WS after session (+36.7 MB after 30 runs). L2CS-Net ONNX
  weights are 95.5 MB fp16 (ResNet-50) - above the whole 45 MB budget. Both rejected; nothing
  added to `models/`.
- **Live (user present, 2026-12-31):** fresh 9-point calibration (54 samples) -> `--drift` (30
  samples, `DRIFT COMMIT ok`, flags calibrated + drift_active + pose_offset, e2e 2.86 ms) ->
  `--verify` **9/9, mean 14.0% / max 19.8%**. `--dense` 15-point calibration (90 samples) alone
  verified **4/9, 22.3%** (weak bottom-row horizontal signal + pitch drifting +4.8 -> +7.4 deg
  during the 65 s capture); the same session's 5-point `--drift` then restored **9/9, 8.5% /
  23.9%** - the key proof that A rescues a misaligned calibration. `--dense` stays an optional
  experimental mode; default remains 9-point. Tests 166 -> 174; clippy 0; `check.sh` green.

### P0-9. 45 MB working set: capture path AVP off + drift persistence + tray (v1.1.10)

Goal: close the remaining ~6 MB working-set gap on the live capture path, finish drift
persistence / tray entry points, and check high-res iris estimators offline.

- **Capture path (shipped, default AVP off).** `MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING`
  is no longer set by default; `CameraSession::open` tries AVP off and falls back to on if the
  open fails. `OPTIC_MF_AVP` forces either mode; `OPTIC_MF_SUBTYPE=nv12|yuy2|mjpg` restricts the
  device subtype for diagnostics.
- **Live A/B (`--sla 120`, same camera).** AVP on: 50.6–50.7 MB WS / 32.0–32.1 MB private /
  23–25 threads / 67 modules, e2e 3154.2 / 5029 us, interval 16510 us (60.6 fps timestamps).
  AVP off: **42.2–42.3 MB WS / 26.5–26.6 MB private / 19 threads / 58 modules**, e2e 3087.6 /
  4947 us, interval 33321 us (30.0 fps). Default AVP-off re-run: e2e **2849.4 / 4741 us** PASS,
  crop 114.9 / 415 us, 120/120 valid. Removed 9 modules (D3D10Warp 5.97 MB, d3d11 2.49 MB,
  msvproc 1.62 MB, dxgi 1.32 MB, uxtheme 0.70 MB, directxdatabasehelper 0.39 MB, powrprof
  0.39 MB, dxcore 0.30 MB, UMPDC 0.09 MB; 13.25 MB image total).
- **Why 60 fps was not lost (duplicate-frame finding).** With AVP on, MF's video processor emits
  60 fps timestamps but every second frame is byte-identical to the previous one (180 frames:
  90/179 luma diff < 0.05, rest >= 5; uniform 16667 us timestamps). With AVP off the sensor's
  real 30 fps stream arrives with 0/179 duplicates (luma diff ~3.6). NV12 / YUY2 and manual
  exposure -6 behave the same; MJPG without AVP does not decode (0 valid frames). Unique
  information rate is 30 fps either way, so AVP off halves inference work, lowers e2e and meets
  the 45 MB WS budget; `OPTIC_MF_AVP=1` restores the old 60 Hz timestamp stream at ~50.6 MB.
- **Drift persistence (shipped).** `drift.bin` next to `calibration.bin`: 46 B record (`OGDR`
  v1, key u64, calibration fingerprint u32, x/y gains+offsets f32, unix secs u64, CRC32),
  30-min TTL, fingerprint-bound, gain range [0.5, 2.5], `OPTIC_DRIFT_PERSIST=0` opt-out.
  Live: commit -> 46 B file; host restart -> status flags `gaze_calibrated + gaze_drift_active`
  and trace flags 0x18 / 0x38; tray `CMD_DRIFT_CLEAR` deletes the file.
- **Tray calibrate menu (shipped).** `重新标定（9 点）` / `漂移校正（5 点）` / `清除漂移校正`
  spawn the sibling `optic-gaze-calibrate.exe` with no args / `--drift` / `--drift-clear`.
- **Iris estimator offline evaluation (no code change).** 14 estimators over 2x108 labelled
  frames with >= 1.0 s settle (32 frames/run): baseline dark centroid best or tied (LOTO r1
  13.8% / 27.6% 7/9, LOTO r2 9.9% / 13.9% 9/9, r1->r2 16.2% / 27.5% 8/9, r2->r1 30.5% / 42.2%
  3/9); gradient variants 15–78%; no settle filter (90 frames/run) degrades everything to
  15–45%. Keep the classical dark centroid.
- **Soak (10800 frames, default AVP off):** 400.9 s, **10768/10800 valid (99.70%)**, crop 89.2 /
  348 us, **e2e mean 2377.6 / p99 3938 us PASS**, interval mean 36685.8 us (27.3 fps effective),
  **peak 44.2 MB WS / 28.5 MB private / 20 threads** (drift 42.7 -> 43.0 WS, 27.0 -> 27.2
  private). Final `--sla 120`: e2e **2404.2 / 3751 us** PASS.
- **Result:** working set **42.3–44.2 MB < 45 MB budget** in the default configuration; private
  26.5–28.5 MB; HeadEye / e2e gates PASS at 30 unique fps; Windows.Media.dll (6.92 MB) camera
  privacy / FrameServer stack remains loaded live and is outside AVP's reach. Tests 174 -> 178.

### P0-11. Trust visibility, adaptive blink, anchor quality, hardening (v1.1.12)

Goal: close the v1.1.11 follow-ups without changing the frozen telemetry layout or the 8-feature
calibration format.

- **Blink state visible**: publish `LID_CLOSED` on gated frames; clients separate blink gating
  from iris failure. Unit test `frame_flags_add_and_clear_lid_closed_without_touching_other_bits`.
- **Adaptive blink baseline**: `BlinkBaseline` (90 frames, 80th percentile, >=15 non-blink
  samples), thresholds `clamp(0.625*base,0.17,0.25)` / `clamp(0.84375*base,0.24,0.34)`;
  fixed fallback and `OPTIC_BLINK_FIXED=1`. Offline replay: `check_blinkv5` 131/131 both
  (adaptive +1 FP); 1.15x openness scaling: fixed misses 32/131, adaptive misses 5/131.
- **Online anchor quality**: 100 ms freshness gate, residual RMS + `QueryGazeStats=12`, persist
  at 8 anchors then every 4, `ClickAnchorGate` (dwell/radius/click distance/frame age), demo
  `--anchors` global click -> primary-monitor UV. Pipeline test rejects 200 ms stale frame.
- **SLA observability**: `SlaCounts` + `capture` line; read-only USB selective suspend note.
  Dark live run: 120 frames -> 46 detect (backoff) vs 120 detect on v1.1.11; valid 0 due to dark
  frame (mean luma 28.9-29.8, 7.5 fps), same on old binary.
- **Hardening / resources**: `PIPE_REJECT_REMOTE_CLIENTS` + `FILE_FLAG_FIRST_PIPE_INSTANCE`;
  per-thread high-resolution waitable timer replaces process-wide `timeBeginPeriod(1)`
  (**v1.1.13 correction: removing `timeBeginPeriod(1)` regressed capture to 14.5 fps; the
  1 ms timer is restored in v1.1.13, see P0-12**);
  idle backoff after 10 misses; `OPTIC_ORT_SHRINK=1` (no gain on dark frames: 41.8/26.5 MB);
  `OPTIC_ORT_INTRA=2` 41.3/26.1 MB/18 threads; `OPTIC_ORT_ARENA=off` 37.0/22.6 MB.
- **C ABI + multi-monitor**: `optic-ffi` (`opticbus.dll`, `include/opticbus.h`) covers
  telemetry/lease/anchor/stats; `display.rs` uses `MonitorFromPoint`/`GetMonitorInfoW` and
  adds primary/virtual rects; legacy camera-name calibration key fallback keeps existing
  calibrations loading after the monitor hash becomes available.
- **Offline accuracy candidate**: quadratic world-gaze features (`wx2,wy2,wxwy`) improve
  `calib_lm11 -> verify_lm6` cross-session 11.5% -> 9.2% (worst 24.8% -> 12.8%) and
  `verify_lm4` 23.9% -> 16.9% (3/9 -> 9/9); implemented as OGCL v7 in v1.2.0 (see P0-14),
  with the mixed full-matrix caveat recorded there.
- Tests 182 -> **192**; clippy 0; `check.sh` green.

### P0-13. Live click-anchor dwell radius + READY indicator (v1.1.14)

Goal: make the online click-anchor demo usable with real gaze jitter without weakening the
anchor quality gates (dwell 250 ms, click distance 0.15 UV, frame age 150 ms).

- **Evidence**: live probes staring at the cursor: 0.04 UV dwell reset 111-129 times in 10-12 s,
  ready frames 1.3-5.8%, max dwell 368-560 ms; recorded `check_v1112check.log` open frames ready
  13.9% at 0.04 UV vs 43.4% at 0.08 UV (max dwell 566 -> 1221 ms). Real clicks with 0.04 UV
  accepted 0-1 anchors in two rounds despite fresh calibration (click-to-gaze distance
  0.059-0.070 UV when measured).
- **Fix**: demo uses `CLICK_DWELL_RADIUS_UV = 0.08` (client `ClickAnchorGate` remains
  parameterized); window shows `WAIT` / green `READY click` when `--anchors` is active; new demo
  test checks 0.06 UV jitter passes at 0.08 and fails at 0.04.
- **Live result**: with `OPTIC_BLINK_FIXED=1` and fresh temp calibration, real desktop clicks
  reached 24 anchors; drift fit became active with RMS residual 0.1318-0.1330 UV; `--status
  --json` reported anchors/residual. `drift.bin` live write did not trigger (fewer than 4
  consecutive fits), covered by host selftest.
- **Observation (resolved)**: adaptive blink gated 82-100% in some demo sessions vs 0-1% with
  fixed thresholds in an earlier probe; `--check` had 0/160 gated. A follow-up 526-frame
  ear/blink trace showed ear median 0.192 and baseline 0.317-0.338: adaptive gated 415/526,
  fixed thresholds on the same frames gated 414/526 (79%). High gating tracked genuinely low
  eye openness (squinting/looking down), not an adaptive-threshold bug; no code change.
- **Soak**: 3600 bright frames PASS: 3598/3600 valid, 30.0 fps, crop 106.6 / p99 436 us,
  e2e 2,677.9 / p99 4,706 us, max 42.9 MB WS / 27.1 MB private / 20 threads.
- Tests 192 -> **193** (demo 6); clippy 0; `check.sh` green.

### P0-12. Restore 1 ms timer for Media Foundation capture (v1.1.13)

Goal: fix the capture-rate regression introduced by P0-11's timer change without dropping the
high-resolution waitable timer or the other v1.1.12 features.

- **Root cause**: bright-room A/B after v1.1.12: v1.1.12 `--sla 120` = **14.5 fps** (interval
  mean 68,953.9 us / p50 64,108 us) while staged v1.1.11 = **30.0 fps** (33,332.5 us) under
  the same light and face. The dark-room v1.1.12 tests (7.5 fps on both) masked the regression
  because auto exposure lowered the camera frame rate. Removing `timeBeginPeriod(1)` broke
  Media Foundation capture pacing on the reference UVC camera.
- **Fix**: `SchedGuard` restores `timeBeginPeriod(1)` / `timeEndPeriod(1)`; per-thread
  `sleep_precise` (high-resolution waitable timer) stays; `SchedReport` reports both
  `timer_1ms` and `high_res_timer`; the summary test asserts both.
- **Result**: fixed `--sla 120` = **30.0 fps** (interval 33,304.3 us), 120/120 valid,
  gated 5/120, detect 4 / landmark 116 / iris_fail 1, crop 95.3 / p99 378 us,
  e2e 2,470.6 / p99 3,918 us, PASS; WS 42.4-42.5 MB / private 26.6-26.7 MB / 20 threads.
  Second direct run: 30.0 fps, e2e 2,548.3 / p99 3,968 us, gated 19/120, PASS.
- **Live blink / C ABI closure**: `--check` trace confirms `LID_CLOSED` + adaptive blink on a
  real face; a real C consumer compiled/linked/ran against `opticbus.dll` (`abi=1`, summary
  size 80, offsets match). Live click-anchor stream and dual physical monitors remain
  unexercised.
- Tests stay **192**; clippy 0; `check.sh` green.

### P0-10. Capture trust + online drift anchors + iris estimator extensions (v1.1.11)

Goal: close the remaining correctness gaps found in v1.1.10 (closed eyes still produced a dark
centroid; no native format visibility; drift still manual; iris alternatives untested).

- **Blink/eye-closure gate (shipped).** `eye_openness` (rotation-invariant lid aperture) and
  `eye_aspect_ratio` (classic EAR) in `optic-core::vision`; `blink_gated` uses measured
  thresholds (`EAR < 0.20`, `EAR < 0.27 && blink >= 0.22`, `blink >= 0.55`). Pipeline skips the
  classical iris below 0.20 and drops gaze when gated (`gaze_confidence = 0`, `raw=(0,0)`,
  `uv=(0.5,0.5)`, filters reset; head pose/blendshapes kept). Calibration/verify/anchors now
  require `gaze_confidence >= CALIB_MIN_CONFIDENCE`. Live `--check`: 131/276 frames gated
  (`valid=1`, zero raw, centre uv, head preserved), open segments `gconf=1`; threshold check on
  another trace: closed 101/101, open 1/174.
- **Native format enumeration (shipped).** `--camera-formats` reports 35 native formats on the
  reference camera; max is 30 fps (1280x720 MJPG/NV12 30, YUY2 1280x720 8) - there is no native
  60 fps mode, confirming AVP-on 60 fps is frame duplication.
- **`OPTIC_MF_DISABLE_CONVERTERS=1` (opt-in).** Works with AVP off (42.3-42.4 MB WS, e2e
  2503.8/4071 us, 30.0 fps) but gives no gain over default (42.2-42.3 MB, 2504.8/4036 us); kept
  as a diagnostic.
- **Online click-stream drift anchors (shipped).** `SubmitGazeAnchor = 11` (frozen layouts),
  client `submit_gaze_anchor`, host accumulates up to 64 anchors and after 8 fits
  `DriftCorrection::fit_robust` (Theil-Sen + LS inlier refinement) and persists `drift.bin`.
  Offline simulation on `verify_redo1.log`: base 11.3% / 6 hits; synthetic drift 12.0%; 9 noisy
  anchors + 2 misclicks -> 10.6-10.8% / 7-9 hits; leave-one-out 11.9%.
- **ORT arena A/B (AVP off).** Shared default 42.2-42.4 MB / 26.5-26.7 MB, e2e 2504.8/4036 us;
  `off` **38.0-38.5 MB / 22.6-22.9 MB**, e2e 3221.8/8027 us; `per` 45.6-45.7 MB / 37.1 MB, e2e
  2483.4/3826 us. Shared stays default; `off` is a low-memory option (38.5 MB, p99 8 ms).
- **Iris estimator extensions (rejected).** Ellipse/Starburst radial edge fit: LOTO r1
  28.1-28.6% 3/9, r2 14.9-15.9% 7/9, cross 24.4-27.0% 3/9 - worse than dark centroid. MediaPipe
  Iris 71-point ONNX (2.65 MB, 64x64 eye crop): LOTO r1 27.9% 4/9, r2 14.5% 8/9, cross 29.7%
  3/9; 2.648 ms/eye (~5.30 ms/frame for two eyes) > 4 ms budget and +2.65 MB + extra session >
  0.8 MB headroom. Both rejected; keep dark centroid.
- **BlazeGaze (blocked, future).** Keras 3 (912 KB) / TF.js (624 KB) only, no ONNX; no
  TensorFlow/Keras/tf2onnx in the environment; needs metric head pose + on-device few-shot
  personalization.
- **USB selective suspend** is enabled (0x1 AC/DC) in the current power scheme; left unchanged
  (documented as a possible source of long-soak capture stalls). FrameServer registry toggle not
  touched. Tests 178 -> 182.

### P0-14. Offline closure batch: OGCL v7, drift e2e, replay A/B, demo readiness, multi-monitor (v1.2.0)

Goal: complete six offline/no-user-presence tasks without camera or live calibration tests.

- **OGCL v7 quadratic world-gaze features**: 11 features `[1, wx, wy, wx², wy², wx·wy, look_x,
  look_y, blink, squint, brow]` (160 B); the 7 base features are clamped to their calibrated
  ranges and quadratic terms are derived from the clamped world gaze. `fit` emits v7; `from_bytes`
  reads legacy v6 (136 B, weights mapped with zero quadratic slots, `n_features()=8`), and a
  loaded v6 record reserializes to its original v6 bytes so the drift fingerprint is unchanged.
  `OGST` store v4 uses a 160 B slot (legacy v6 zero-padded) and still reads v3/v2 files.
  `eval_gaze.py` mirrors the feature order and clamping (`--features v6|v7`, v7 selftest).
  Offline: `calib_lm11 -> verify_lm6` 9.8% -> 7.7% target-mean (worst 24.8% -> 12.6%, 9/9),
  `verify_lm4` 23.3% -> 16.1% (3/9 -> 9/9), LOTO 14.2% -> 14.3%. Full 8-pair matrix: v7 better on
  1/4 LOTO runs and worse on 4/8 cross-session pairs (worst +8.3%), so it still fails the old
  adoption rule; v6 calibrations remain valid and live v7 accuracy still needs a fresh
  recalibration + verification.
- **`drift.bin` e2e persistence (no camera)**: new test covers 8-anchor first write, 9-11 no
  rewrite, 12th rewrite (every 4 new anchors), restart reload, TTL boundary/expiry, calibration
  fingerprint mismatch and clear; host `--selftest` sends 12 anchors and reloads the store,
  checking the persisted drift before clearing.
- **Offline replay soak + ORT A/B**: `exp_auto.nv12` 6000 frames with a face (`face_valid=1`):
  14.2 s, mean 2232 / p99 3955 us, peak 31.2 MB WS / 23.6 MB private / 7 threads, drift flat
  (31.0 -> 31.2 / 23.4 -> 23.6 MB). 4000-frame A/B: default 31.2/23.7 MB, 7 threads,
  2238/4018 us; `OPTIC_ORT_SHRINK=1` 31.2/23.7 MB, 2255/3973 us (no gain);
  `OPTIC_ORT_INTRA=2` 30.8/23.2 MB, 5 threads, 2406/4472 us; `OPTIC_ORT_ARENA=off`
  28.8/23.5 MB, 2749/8073 us. Keep default shared arena + 4 intra.
- **Demo click readiness**: `ClickAnchorGate::dwell_progress` (0..1) drives a small top-left
  `WAIT` / `HOLD xx%` / `READY click` hint (no extra window/animation); selftest and unit tests
  cover progress, accept, far-click and stale-frame rejection. Secondary-monitor clicks are
  rejected by `primary_uv_from_point`.
- **Multi-monitor mapping**: pure helpers `point_in_monitor`, `primary_uv_from_point`,
  `virtual_screen_rect_from_monitors`, `monitor_index_at` with synthetic tests for negative
  origins, secondary rejection, virtual desktop bounds and monitor lookup (no physical second
  monitor on this laptop).
- Tests 193 -> **199**; clippy 0; `eval_gaze.py --selftest`, host/demo/calibrate `--selftest`,
  `scripts/check.sh` green.

### P0-15. OGCL v8 vertical-eyelid interactions (v1.3.0)

Goal: validate and, if the guardrail adoption rule passes, implement the next gaze-model
candidate offline without camera or live calibration.

- **Search**: offline replay over 29 recorded 9-target dumps under exact host semantics (clamp 7
  base features, derive terms from clamped base). Candidates `base8 + wy*blink, wy*squint,
  wy*brow` passed the 8-pair matrix rule (LOTO 4/4 better, 0/8 cross pairs worse, worst delta
  -0.06 pp, mean -1.91 pp, region hits 66/72 vs base 59/72, LOTO 34/36 vs 32/36).
- **Format**: OGCL v8 unified 14-slot layout (184 B; 11 active columns: bias + 7 base + 3
  vertical-eyelid interactions; quadratic slots zero for v7 compatibility). `CALIB_BYTES_V7` =
  160, `CALIB_BYTES_V6` = 136; v7/v6 load with zero slots for unused features and keep exact
  original bytes on reserialization. `OGST` v5 uses a 184 B slot and reads v4/v3/v2.
- **Offline results**: `calib_lm11 -> verify_lm6` 9.8% -> 8.9% (9/9), `verify_lm4` 23.3% (3/9)
  -> 22.7% (5/9), `calib_lm8 -> verify_lm4` 23.0% (3/9) -> 12.6% (8/9). Broad 29-session
  check: LOTO mean 15.75% -> 15.39% (hits 228 -> 231/261); 812 ordered cross pairs mean 30.14%
  -> 29.28% (hits 3499 -> 3655/7308, p95 delta +6.31 pp, worst +13.4 pp; v7 mean 29.04%, worst
  +15.4 pp). Interaction weights vary across sessions and some cross-session pairs regress;
  existing v6/v7 calibrations stay valid. Post-release live validation (2027-01-01, temp
  `LOCALAPPDATA`, real calibration untouched): fresh 9-point v8 calibration + `--verify` gave
  9/9 region hits, mean 13.3% / max 21.9%; real GUI click anchors wrote/refreshed `drift.bin`
  (8 anchors write, 11 memory-only, 12 rewrite) and restored `gaze_drift_active` after restart;
  `--sla 120` PASS (114/120 valid, 30.0 fps, e2e 2749.3/4644 us). Cross-session regression risk
  remains; see `VERIFICATION.md` section 22.
- **Gates**: tests 199 -> 202, clippy 0, `eval_gaze.py --selftest`, host/demo/calibrate
  `--selftest`, `scripts/check.sh` green.

## 3. P1 — correctness/robustness work (cheap, verifiable now)

| Item | State | Notes |
| --- | --- | --- |
| Crash-reclaim watcher (`OpenProcess(PROCESS_SYNCHRONIZE)` + `WaitForMultipleObjects`) | implemented | keeps a handle per leased PID and blocks on the handle set, so exit wakes it immediately (20 ms timeout only refreshes the set); measured 8 us / 1.07 ms / 1.06 ms after child exit (1 ms = test poll granularity), test asserts < 10 ms |
| Calibration store (`%LOCALAPPDATA%\OpticBus\calibration.bin`, `OGST` container + CRC32) | implemented this round | keyed by FNV-1a(camera id) ^ EDID hash; tested round-trip |
| Power notifications (`RegisterSuspendResumeNotification`, `GUID_LIDSWITCH_STATE_CHANGE`) | implemented this round | hidden message window in `main.rs`, `classify_power_broadcast` tested |
| Tray icon + single-instance exit path | implemented | `tray.rs`: `Shell_NotifyIconW` on its own message-loop thread, tooltip tracks the active modality, right-click menu with status balloon and exit; falls back to headless when the shell is unavailable |
| Calibration pipe ops (`StartGazeCalibration`..`ClearGazeCalibration`) | implemented | `gaze_calib.rs` session: frame pairing by timestamp (`SharedMailbox::read_by_timestamp`), index-addressed sample slots, ridge fit, `OGST` persistence; only accepted from the active lease holder; verified over the real pipe in `--selftest` |
| `--sla` report mode in `optic-host` | implemented | `sla.rs` + `optic-host --sla N`: crop/e2e/interval mean+p50+p99+max and gate verdicts (crop mean <= 400 us, e2e mean < 10 ms / p99 < 14 ms) |

## 4. P2 — memory and audit

- RSS: MF starts lazily on the first camera open and is dropped when the modality returns to
  `Idle` or the power policy stops capture. Measured idle tray host (no lease, no ORT sessions):
  12.8 MB working set / 3.5 MB private bytes / 10 threads.
- v1.1.6 (ORT 1.22.25, prepacking off): peak working set 59.9 MB / private 59.4 MB during the
  200-frame HeadEye replay (v1.1.5 binary: 58.2 / 60.5 MB) - no measurable change.
- With real models the memory is dominated by ONNX Runtime, not by the host. Measured with the
  shared thread pool (v0.1.19, `--frames 24`, peak): Guard 56.0 MB working set / 39.0 MB private /
  25 threads; HeadEye 73.1 MB / 62.4 MB / 24 threads; Hand 71.2 MB / 64.7 MB / 25 threads;
  `--probe-models 5` (all models, no camera) 47.7 MB / 47.4 MB / 7 threads. Before the shared pool:
  Guard 56.0 / 37.7 / 24, HeadEye 74.3 / 65.2 / 32, Hand 72.2 / 66.3 / 28. The 45 MB sketch budget
  is **not reachable with ONNX Runtime CPU** - the runtime plus its per-session CPU arenas alone
  exceed it (models-only peak 47.4 MB private), and the host itself is ~13 MB idle. The levers
  left are structural: drop ORT for hand-written kernels (the blendshape MLPMixer alone is ~42 M
  MACs, slower in Rust than the 0.63 ms ORT session) or a smaller landmarker.
- Telemetry slot: 7.36 KB/slot x 4 = 29.4 KB total, writes ~430 KB/s at 60 fps. Only
  `faces[0].blendshapes` is used; shrinking `faces[1..4]` would save 2.5 KB/slot if ABI v2 happens.
- Audit (done, v0.1.20): the dependency gate now walks the normal dependency graph
  (`cargo tree -e normal --prefix none`) instead of grepping `Cargo.lock`, so dev-only crates
  cannot trip it; the PE import scan on the release binary stays.

## 5. Verification commands

```
cargo test --workspace
cargo bench -p optic-core
cargo build --release -p optic-host
target/release/optic-host.exe --selftest
target/release/optic-host.exe --check-models
target/release/optic-host.exe --probe-models 60
target/release/optic-host.exe --frames 120
target/release/optic-host.exe --sla 120
target/release/optic-host.exe --nv12 frame.nv12 1280 720 60
target/debug/optic-parallax-demo.exe --selftest
```
