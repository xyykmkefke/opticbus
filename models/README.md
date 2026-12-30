# Model assets (offline, not committed)

Runtime loads these by relative path from `models/`. None of them are in the repository yet, so
M1's inference half is unverified. Verified facts about each asset (2026-12-29):

| File expected by the host | Upstream source | Verified I/O | Licence |
| --- | --- | --- | --- |
| `face_detection_yunet_2026may.onnx` | `opencv/opencv_zoo` `models/face_detection_yunet/` | dynamic H/W, **BGR `[0,255]`**, `[1,3,H,W]`, detects 10–300 px faces, 5 keypoints | MIT |
| `face_landmarker_v2.onnx` | MediaPipe Face Landmarker 478-pt model (e.g. `yakhyo/mediapipe-face-mesh-onnx`, `t9749/mediapipe-face-landmarker-onnx`) | `[1,256,256,3]` **NHWC** RGB `[0,1]` -> 478x3 + presence | Apache-2.0 |
| `face_blendshapes.onnx` (**extra, required**) | MediaPipe `face_blendshapes.tflite` conversion | `[1,146,2]` landmark subset -> 52 scores | Apache-2.0 |
| `palm_detection.onnx` | MediaPipe palm detector (`opencv_zoo` `palm_detection_mediapipe` or hand bundle conversion) | `[1,192,192,3]` NHWC RGB `[0,1]` -> boxes + 7 keypoints | Apache-2.0 |
| `hand_landmarker.onnx` | MediaPipe hand landmarker (full ~10.9 MB, lite smaller) | `[1,224,224,3]` NHWC RGB `[0,1]` -> 21x3 + presence + handedness + world landmarks (metres) | Apache-2.0 |
| `onnxruntime.dll` | ONNX Runtime **1.20.x** | required by `ort 2.0.0-rc.9` (`load-dynamic`) | MIT |

Notes:

- The Face Landmarker is **two** models (landmark + blendshape MLP); budget two inference calls per
  HeadEye frame.
- Common ONNX conversions are NHWC, while the report's table lists NCHW. The host must probe
  `session.inputs[0]` at load time and set `TensorSpec.layout` accordingly.
- MediaPipe handedness assumes a mirrored selfie input; swap left/right for non-mirrored frames.
- `onnxruntime.dll` version must match the `ort` crate's target (rc.9 -> ORT 1.20). Do not pair it
  with 1.3x.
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
