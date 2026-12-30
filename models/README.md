# Model assets (offline, not committed)

Runtime loads these by relative path from `models/` (the working directory of `optic-host.exe`)
and `onnxruntime.dll` from the exe directory or `PATH`. None of these files are committed
(`models/*.onnx` and `models/*.dll` are gitignored). Verified facts about each asset, confirmed
against the real files with `optic-host --probe-models` on 2026-12-30:

| File expected by the host | Upstream source | Verified I/O | Licence |
| --- | --- | --- | --- |
| `face_detection_yunet_2026may.onnx` | `opencv/opencv_zoo` `models/face_detection_yunet/` (fetch via `media.githubusercontent.com/media/...`, the file is LFS) | `[1,3,H,W]` dynamic, **BGR `[0,255]`**, 12 outputs `cls_s/obj_s/bbox_s/kps_s` for strides 8/16/32 (sigmoid already in the graph). **H and W must both be divisible by 32** — the host feeds 512x288 (16:9); 320x240 fails inside the graph. 229,738 B | MIT |
| `face_landmarker_v2.onnx` | `t9749/mediapipe-face-landmarker-onnx` (`face_landmarks_detector.onnx`, via `hf-mirror.com`) | input `input_12` `[-1,256,256,3]` **NHWC** RGB `[0,1]`; outputs `Identity` `[1,1,1,1434]` = 478 x (x,y,z) in crop pixels, `Identity_1` `[1]` presence logit, `Identity_2` `[1]` aux scalar. 4,921,016 B | Apache-2.0 |
| `face_blendshapes.onnx` | `t9749/mediapipe-face-landmarker-onnx` (`face_blendshapes.onnx`) | input `serving_default_input_points:0` `[1,146,2]` (image-pixel x,y of the 146 indices in `blendshape_subset.json`, embedded as `BLENDSHAPE_SUBSET`) -> `StatefulPartitionedCall:0` `[52]`. 1,883,829 B | Apache-2.0 |
| `palm_detection.onnx` | `opencv/palm_detection_mediapipe` (`palm_detection_mediapipe_2023feb.onnx`, via `hf-mirror.com`) | input `input_1` `[1,192,192,3]` NHWC RGB `[0,1]`; outputs `Identity` `[1,2016,18]` (4 box + 14 keypoint deltas), `Identity_1` `[1,2016,1]` logits; 2016 anchors = 24x24x2 + 12x12x6. 3,905,734 B | Apache-2.0 |
| `hand_landmarker.onnx` | `opencv/handpose_estimation_mediapipe` (`handpose_estimation_mediapipe_2023feb.onnx`, via `hf-mirror.com`) | input `input_1` `[1,224,224,3]` NHWC RGB `[0,1]`; outputs `Identity` `[1,63]` landmarks in 224 px, `Identity_1` `[1]` presence, `Identity_2` `[1]` handedness, `Identity_3` `[1,63]` world landmarks (metres). 4,099,621 B | Apache-2.0 |
| `onnxruntime.dll` | NuGet `microsoft.ml.onnxruntime` **1.20.1** -> `runtimes/win-x64/native/onnxruntime.dll` (file version **1.20.24**) | required by `ort 2.0.0-rc.9` (`load-dynamic`); place next to `optic-host.exe` | MIT |

Notes:

- HeadEye is **three** models (YuNet detector + Face Landmarker + blendshape MLP): detect frames run
  YuNet, landmark frames run the landmarker and the MLP. Guard runs YuNet only; Hand runs palm and
  hand landmarker.
- The four non-YuNet models are NHWC RGB `[0,1]` (the report's table says NCHW; the ONNX files are
  NHWC). `optic-core::models` probes each model's input and `TensorSpec::face_landmarker_256` /
  `palm_192` / `hand_224` are NHWC; `yunet_512x288` is NCHW BGR.
- Handedness: the opencv_zoo 2023feb conversion (like MediaPipe >= v0.10.5) reports the subject's
  own hand on unmirrored frames — a real unmirrored frame of the operator's left hand scored 0.021
  ("Left"), so `vision::is_right_hand` is simply `score > 0.5` with no mirror swap. Mirroring the
  input would swap the label.
- `onnxruntime.dll` version must match the `ort` crate's target (rc.9 -> ORT 1.20). Do not pair it
  with 1.3x. Measured on this machine: `--probe-models 60` gives YuNet 1.91 ms, Face Landmarker
  4.84 ms, blendshapes 0.75 ms, palm 4.73 ms, hand landmarker 1.66 ms (i9-14900HX, 4 intra-op
  threads).
- The workspace pins **both** `ort = "=2.0.0-rc.9"` and `ort-sys = "=2.0.0-rc.9"`: with a caret
  range `ort` resolves to rc.15 (which wants ORT 1.31), and `ort-sys` rc.10 does not compile
  against `ort` rc.9 on current rustc. The backend lives in `optic-core::ort_backend` behind the
  `ort-backend` feature (`cargo check -p optic-core --features ort-backend` is in CI); it probes
  each model's first input for NCHW/NHWC and rejects unsupported dims loudly.
- Windows 11 ships an inbox `C:\Windows\System32\onnxruntime.dll` at **1.17** (measured on the
  dev machine: `1.17.2609`). `load-dynamic` would pick it up from `PATH` and fail the API-version
  handshake, so put the 1.20.x DLL **next to `optic-host.exe`** (the loader searches the exe
  directory before `PATH`). `optic-host --check-models` lists every expected file and prints the
  version of the DLL it would load.

## Quantized variants (evaluated, not adopted)

On 2026-12-30 `face_landmarker_v2.onnx` was quantized to int8 (dynamic `quantize_dynamic` QInt8 and
QUInt8, and static per-channel QDQ MinMax) to try to fit HeadEye into the 4 ms budget. On ONNX
Runtime 1.32 CPU (4 threads, 256x256x3 NHWC input) fp32 runs in 3.73 ms while dynamic int8 takes
9.2-23.4 ms and static QDQ 10.5-13.1 ms: most operators in this graph have no int8 kernels, so the
quantize/dequantize pairs cost more than they save. The int8 artifacts are not shipped and
`models/` stays fp32; measurements are in `OPTIMIZATION.md` (section "P0-2b").
