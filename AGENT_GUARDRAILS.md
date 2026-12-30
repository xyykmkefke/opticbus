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
| `ort 2.0.0-rc.9` | binds ONNX Runtime **1.20**; ship `onnxruntime.dll` 1.20.x |
| `face_detection_yunet_2026may.onnx` | opencv_zoo, dynamic H/W (both must be divisible by 32; host feeds 512x288), BGR `[0,255]`, 12 outputs stride 8/16/32, faces 10–300 px |
| Face Landmarker | 478-pt model (`[1,256,256,3]` NHWC RGB) **plus** a separate blendshape MLP (`[1,146,2]` → 52) |
| Palm / hand | `[1,192,192,3]` and `[1,224,224,3]` NHWC RGB in common conversions; world landmarks in metres |
| `windows 0.58` | `IAMCameraControl` needs `Win32_Media_DirectShow`; `GUID_LIDSWITCH_STATE_CHANGE` needs `Win32_System_SystemServices` |

## 6. Security rules for IPC

- Named pipe client identity comes from `GetNamedPipeClientProcessId`, never from
  `ControlRequest.client_pid`.
- Shared memory and pipe get DACL `IPC_SDDL` **and** mandatory label `IPC_LABEL_SDDL`
  (`S:(ML;;NWNR;;;ME)`) applied with `LABEL_SECURITY_INFORMATION`; the DACL alone does not stop
  same-user low-integrity processes.
- Raw pixels never leave `optic-host`; only `VisionTelemetry` is shared.

## 7. Calibration

- Fixed 8-feature affine model `[1, world_x, world_y, look_x, look_y, blink, squint, brow]` where
  `world = eye-in-head gaze + head yaw/pitch` (physical composition, never fitted head coefficients);
  fitted once there are ≥ 5 confident samples (column-normalised ridge, λ = 1e-3); every feature is
  clamped to its calibrated range before prediction.
- Persist as the fixed 136-byte `OGCL` v6 binary record (magic + version + feature count + weights +
  residual + feature ranges + CRC32); bump the version whenever the feature definition changes
  (v6 = `HEAD_GAZE_GAIN = 0.5`).
  not JSON.
