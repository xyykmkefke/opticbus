# Model assets (offline, not committed)

Runtime loads these by relative path from `models/` (the working directory of `optic-host.exe`)
and `onnxruntime.dll` from the exe directory or `PATH`. None of these files are committed
(`models/*.onnx`, `models/*.ort` and `models/*.dll` are gitignored). For every model the runtime
first looks for a pre-converted ORT-format `<stem>.ort` and falls back to `<stem>.onnx`
(`optic_core::models::model_path`); the minimal ONNX Runtime build can only load `.ort` models,
the stock NuGet build loads either. Verified facts about each asset, confirmed against the real
files with `optic-host --probe-models` (ONNX models 2026-12-30/31; `onnxruntime.dll` 1.22.1
with `ort 2.0.0-rc.10` on 2026-12-31):

| File expected by the host | Upstream source | Verified I/O | Licence |
| --- | --- | --- | --- |
| `face_detection_yunet_2026may.onnx` | `opencv/opencv_zoo` `models/face_detection_yunet/` (fetch via `media.githubusercontent.com/media/...`, the file is LFS) | `[1,3,H,W]` dynamic, **BGR `[0,255]`**, 12 outputs `cls_s/obj_s/bbox_s/kps_s` for strides 8/16/32 (sigmoid already in the graph). **H and W must both be divisible by 32** — the host feeds 512x288 (16:9); 320x240 fails inside the graph. 229,738 B | MIT |
| `face_mesh_192.onnx` (**default** HeadEye landmarker) | `yakhyo/mediapipe-face-mesh-onnx` (`face_mesh_Nx3x192x192.onnx` release weight) | input `input` `[-1,3,192,192]` **NCHW** RGB `[0,1]`; outputs `landmarks` `[1,468,3]` = 468 x (x,y,z) in 192-crop pixels (no iris), `score` `[1,1]` presence **logit**. 2,466,068 B. The ten iris slots are filled at runtime by the classical iris detector (see below) | Apache-2.0 |
| `face_landmarker_v2.onnx` (optional fallback, `OPTIC_FACE_MODEL=v2`) | `t9749/mediapipe-face-landmarker-onnx` (`face_landmarks_detector.onnx`, via `hf-mirror.com`) | input `input_12` `[-1,256,256,3]` **NHWC** RGB `[0,1]`; outputs `Identity` `[1,1,1,1434]` = 478 x (x,y,z) in crop pixels, `Identity_1` `[1]` presence logit, `Identity_2` `[1]` aux scalar. 4,921,016 B | Apache-2.0 |
| `face_blendshapes.onnx` | `t9749/mediapipe-face-landmarker-onnx` (`face_blendshapes.onnx`) | input `serving_default_input_points:0` `[1,146,2]` (image-pixel x,y of the 146 indices in `blendshape_subset.json`, embedded as `BLENDSHAPE_SUBSET`) -> `StatefulPartitionedCall:0` `[52]`. 1,883,829 B | Apache-2.0 |
| `palm_detection.onnx` | `opencv/palm_detection_mediapipe` (`palm_detection_mediapipe_2023feb.onnx`, via `hf-mirror.com`) | input `input_1` `[1,192,192,3]` NHWC RGB `[0,1]`; outputs `Identity` `[1,2016,18]` (4 box + 14 keypoint deltas), `Identity_1` `[1,2016,1]` logits; 2016 anchors = 24x24x2 + 12x12x6. 3,905,734 B | Apache-2.0 |
| `hand_landmarker.onnx` | `opencv/handpose_estimation_mediapipe` (`handpose_estimation_mediapipe_2023feb.onnx`, via `hf-mirror.com`) | input `input_1` `[1,224,224,3]` NHWC RGB `[0,1]`; outputs `Identity` `[1,63]` landmarks in 224 px, `Identity_1` `[1]` presence, `Identity_2` `[1]` handedness, `Identity_3` `[1,63]` world landmarks (metres). 4,099,621 B | Apache-2.0 |
| `*.ort` (one per `.onnx`) | converted from the `.onnx` above with ORT 1.22.1 `python -m onnxruntime.tools.convert_onnx_models_to_ort . --output_dir <out> --optimization_style Fixed --target_platform amd64 --enable_type_reduction` | ORT format, same I/O and names; ~0.3–5.2 MB each. `--target_platform amd64` is mandatory: without it NCHWc layout fusion is skipped and Conv-heavy models run 3–7x slower. Outputs match the stock `.onnx` path (`gaze_rad [-0.150, 0.017]`, `euler [5.6, -5.1, -5.8]`, `blendshape_max 0.575` on the recorded replay frame) | same as source model |
| `onnxruntime.dll` | (a) NuGet `microsoft.ml.onnxruntime` **1.22.1** -> `runtimes/win-x64/native/onnxruntime.dll` (file version **1.22.25**, 11.84 MB); or (b) minimal build of ORT **1.22.1** source (3.21 MB, see recipe below; loads `.ort` only) | required by `ort 2.0.0-rc.10` (`load-dynamic`); place next to `optic-host.exe`. v1.1.8 ships (b): same latency/telemetry, replay peak WS 34.1→30.9 MB (shared arena) and live peak WS 68.3→51.3 MB / private 54.6→32.9 MB | MIT |

Notes:

- HeadEye is **three** models (YuNet detector + landmarker + blendshape MLP): detect frames run
  YuNet, landmark frames run the landmarker and the MLP. Guard runs YuNet only; Hand runs palm and
  hand landmarker.
- **Default HeadEye landmarker (v1.1.7): `face_mesh_192.onnx` + classical iris.** The 468-point
  mesh has no iris output, so `optic-core::vision::iris_centre_from_luma` estimates each iris as
  the dark-region centroid (12th-percentile threshold) inside the central part of the eye crop
  defined by the 16 eye-contour landmarks, and `fill_synthetic_iris` writes the ten iris slots
  (centre + four-point ring, same order as the 478 model) for the blendshape MLP and geometry.
  On the recorded 1280x720 frame the 200-frame replay runs at ~3.0 ms mean (v2: ~6.2 ms) and the
  live `--sla 120` measured e2e 3.12 ms mean / 7.40 ms p99 (v2: 7.89 / 12.06 ms); the live 9-point
  `--verify` scored 9/9 regions, 7.4% mean / 12.8% max error (v2: 8/9, 13.4% / 25.6%). If the iris
  detector finds no dark disc (blink / very low contrast), the frame keeps its PnP head pose and
  blendshapes but reports no gaze. `OPTIC_FACE_MODEL=v2` switches back to `face_landmarker_v2.onnx`.
- Input layouts: YuNet `yunet_512x288` is NCHW BGR `[0,255]`; `face_mesh_192` is NCHW RGB `[0,1]`;
  `face_landmarker_v2`, `palm_192` and `hand_224` are NHWC RGB `[0,1]`. `optic-core::models` probes
  each model's first input for NCHW/NHWC.
- Handedness: the opencv_zoo 2023feb conversion (like MediaPipe >= v0.10.5) reports the subject's
  own hand on unmirrored frames — a real unmirrored frame of the operator's left hand scored 0.021
  ("Left"), so `vision::is_right_hand` is simply `score > 0.5` with no mirror swap. Mirroring the
  input would swap the label.
- `onnxruntime.dll` version must match the `ort` crate's target (rc.10 -> ORT 1.22). Do not pair it
  with 1.20 or 1.3x. Measured on this machine with ORT 1.22.25 (2026-12-31, `--probe-models 60`,
  i9-14900HX, 4 intra-op threads): YuNet 1.65 ms, Face Landmarker v2 5.14 ms, FaceMesh 192
  1.54 ms, blendshapes 0.86 ms, palm 5.06 ms, hand landmarker 1.55 ms. With ORT 1.20.24 the same
  harness gave YuNet 1.97 / Face Landmarker 5.32 / blendshapes 0.81 / palm 5.13 / hand 1.64 ms.
  With the minimal 1.22.1 build + `.ort` models (2026-12-31): YuNet 1.40, FaceMesh 192 1.48,
  blendshapes 0.71, palm 4.31, hand 1.31 ms.
- **Minimal `onnxruntime.dll` recipe (v1.1.8, 3,211,264 B vs 12,416,032 B stock).** Extract ORT
  1.22.1 source, put the missing `cmake/external/onnx_minimal.cmake` from ORT v1.22.0 into
  `cmake/external/` (upstream removed it in v1.22.1, issue #25796), convert the 6 models with
  `--target_platform amd64 --enable_type_reduction` to get `required_operators_and_types.config`
  (ops: Conv/MaxPool/Resize/Add/Concat/Div/Gemm/Mul/Neg/Pad/Reciprocal/ReduceMean/ReduceSum/
  Reshape/Slice/Sqrt/Squeeze/Sub/Transpose/Sigmoid/PRelu/GlobalAveragePool + `com.microsoft`
  FusedConv/FusedGemm + `com.microsoft.nchwc` Conv/GlobalAveragePool/MaxPool/ReorderInput/
  ReorderOutput/Upsample, float only), pre-fetch the CMake deps into `mirror/`, then run
  `build.bat --config Release --build_shared_lib --parallel 12 --minimal_build extended
  --include_ops_by_config <config> --enable_reduced_operator_type_support --disable_ml_ops
  --skip_tests --skip_submodule_sync --cmake_generator Ninja --build_dir <dir> --update --build`.
  A minimal build cannot load `.onnx` (`ONNX format model is not supported in this build`).
- The workspace pins **both** `ort = "=2.0.0-rc.10"` and `ort-sys = "=2.0.0-rc.10"`: with a caret
  range `ort` resolves to rc.15 (which wants ORT 1.31), and the two crates must stay on the same
  version or the `ortsys!` macro does not compile. rc.10 changed three APIs used by the backend:
  `Tensor::from_array` now takes owned data, so the backend passes the input through
  `TensorRef::from_array_view` (no per-frame copy), `ort::inputs!` returns the input vector
  directly, and `Session::run` takes `&mut self` (the pipeline runs models through
  `run_image_on(&mut self.engine, ..)`). The backend lives in `optic-core::ort_backend` behind
  the `ort-backend` feature (`cargo check -p optic-core --features ort-backend` is in CI); it
  probes each model's first input for NCHW/NHWC and rejects unsupported dims loudly.
- Windows 11 ships an inbox `C:\Windows\System32\onnxruntime.dll` at **1.17** (measured on the
  dev machine: `1.17.2609`). `load-dynamic` would pick it up from `PATH` and fail the API-version
  handshake, so put the 1.22.x DLL **next to `optic-host.exe`** (the loader searches the exe
  directory before `PATH`). `optic-host --check-models` lists every expected file and prints the
  version of the DLL it would load.

## Quantized variants (evaluated, not adopted)

On 2026-12-30 `face_landmarker_v2.onnx` was quantized to int8 (dynamic `quantize_dynamic` QInt8 and
QUInt8, and static per-channel QDQ MinMax) to try to fit HeadEye into the 4 ms budget. On ONNX
Runtime 1.32 CPU (4 threads, 256x256x3 NHWC input) fp32 runs in 3.73 ms while dynamic int8 takes
9.2-23.4 ms and static QDQ 10.5-13.1 ms: most operators in this graph have no int8 kernels, so the
quantize/dequantize pairs cost more than they save. The int8 artifacts are not shipped and
`models/` stays fp32; measurements are in `OPTIMIZATION.md` (section "P0-2b").

## Appearance gaze models (evaluated, not adopted)

On 2026-12-31 two end-to-end appearance gaze models were evaluated offline on the labelled
calibration captures (`calib_frames1/2`, 9 targets x 12 frames each, 1280x720, face crop via the
bundled YuNet, ridge `1 + yaw + pitch -> uv` with clamping):

- **MobileGaze MobileOne S0 ONNX** (yakhyo/uniface-weights `gaze_mobileone_s0.onnx`, 4.97 MB,
  opset 20, input `[1,3,448,448]` RGB /255 mean-std, 90-bin yaw+pitch logits decoded as
  `sum(softmax * idx) * 4 - 180` degrees): crop scales 1.0-2.5 gave target-mean error 31.8-50.8%
  and 0-3 of 9 regions (geometric pipeline: 8-14%, 8-9 hits), 6.3-6.5 ms per crop on ORT CPU
  (4 intra threads) and +13.8 MB working set after session creation (+36.7 MB after 30 runs).
- **L2CS-Net**: available ONNX is 95.5 MB fp16 (ResNet-50), above the whole 45 MB memory budget
  and far above the 4 ms HeadEye budget; not run.

Both are rejected: accuracy is 3-6x worse than the geometric pipeline, and latency/memory would
break the hard budgets. No appearance model is shipped and nothing is added to the manifest;
details in `VERIFICATION.md` chapter 14 and `OPTIMIZATION.md` P0-8.

## Classical iris centre estimator (evaluated, not adopted)

On 2026-12-31 `~/.capy/work/research/iris_vertical_eval.py` compared 14 classical iris-centre
estimators on two labelled 108-frame calibration captures (1280x720, 9 targets x 12 frames) with
a >= 1.0 s settle filter (32 frames per run): dark centroid baseline, row bands 0.35-0.65 /
0.40-0.70 / 0.42-0.58 / 0.44-0.56 / 0.40-0.60 / 0.38-0.62, dark fractions 8/16/20, column band
35-65, Daugman gradient rings 2.5-6.5 / 2-5 / 3-7 / 4-9, x-dark/y-gradient hybrid and
grad_hy_42_58. The baseline dark centroid was best or tied on every LOTO / forward direction
(LOTO r1 13.8% / 27.6% 7/9, LOTO r2 9.9% / 13.9% 9/9, r1->r2 16.2% / 27.5% 8/9, r2->r1
30.5% / 42.2% 3/9); gradient-based centres were 15-78% and unstable across sessions. Without the
settle filter (all 90 frames per run) every estimator degraded to 15-45% because early frames
still carry unstable labels. **Decision: keep the existing classical dark-centroid estimator;
no model or code change.**

### Ellipse/Starburst and MediaPipe Iris (v1.1.11, evaluated, rejected)

On 2026-12-31 two further candidates were evaluated on the same two labelled 108-frame captures
with the >= 1.0 s settle filter:

- **Ellipse / Starburst radial edge fit** (`iris_vertical_eval.py` variants `ellipse`,
  `ellipse32`, `ellipse_g1`): LOTO r1 28.1-28.6% / 47.7-48.9% (3/9), LOTO r2 14.9-15.9% /
  32.4-33.1% (7/9), r1->r2 24.4-27.0% / 38.5-42.1% (3/9), r2->r1 32.1-32.5% / 63.8-67.6% (3/9).
  Worse than the dark centroid baseline (13.8% / 9.9%).
- **MediaPipe Iris 71-landmark ONNX** (`iris_landmark_barracuda.onnx` from
  `keijiro/IrisBarracuda`, 2,645,189 B, input `[1,3,64,64]` RGB in [-1,1], outputs 213 + 15,
  `~/.capy/work/research/iris_landmark_eval.py`): 2x90 frames with a 2.3x eye crop. LOTO r1
  27.9% / 58.4% (4/9), LOTO r2 14.5% / 29.0% (8/9), r1->r2 29.7% / 48.0% (3/9), r2->r1 30.3% /
  55.6% (3/9). Per-eye latency mean 2.648 ms / p50 2.623 / p99 3.217 / max 3.442 (two eyes
  ~5.30 ms/frame, above the 4 ms HeadEye budget); model is 2.65 MB plus an extra ORT session,
  exceeding the ~0.8 MB memory headroom.
- **BlazeGaze (WebEyeTrack)**: only Keras 3 (`blazegaze_mpiifacegaze.keras`, 912 KB) and
  TF.js weights (624 KB) are published, no ONNX; the environment has no TensorFlow/Keras/tf2onnx;
  it also requires a metric head-pose pipeline and on-device few-shot personalization. Not
  evaluated; recorded as a future candidate.

**Decision: keep the dark-centroid estimator; no new model or dependency is added.** The ONNX
file stays outside the repository under `~/.capy/work/gaze_models/` and is not part of the
manifest. Details in `VERIFICATION.md` chapter 16.
