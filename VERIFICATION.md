# OpticBus Verification Report

All results below were produced on a Windows x86_64 laptop (i9-14900HX, rustc 1.100.1)
on 2026-12-30. Nothing here is copied from a design document.

## 1. Test suite

Command: `cargo test --workspace`

| Crate / target | Tests | Result |
| --- | --- | --- |
| `optic-protocol` (layout) | 3 | pass |
| `optic-core` (pixel, filter, geometry, engine) | 33 | pass |
| `optic-host` (lease, ipc_shm, ipc_pipe, power, camera_mf, calibration_store, power_notify) | 28 | pass |
| `optic-client` (RAII lease, preemption, telemetry reader) | 4 | pass |
| `optic-parallax-demo` (parallax math) | 3 | pass |
| `opticbus-audit` (static gates + PE import scan) | 6 | pass |
| **Total** | **77** | **pass** |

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
```

- Native NV12 1280x720 @ 60 fps was negotiated (no MJPG decode path needed on this device).
- `IAMCameraControl` accepted manual exposure at -6 (2^-6 s = 15.625 ms), matching the cap.
- Crop of a 360x360 ROI into the 256x256 Face Landmarker tensor while streaming: 127.5-133.3 us
  mean over three 120-frame runs (was 395.9 us before the AVX2 kernel).

## 4. Demo headless check

Command: `target/debug/optic-parallax-demo.exe --selftest`

```
parallax selftest ok: offsets right=[-30.0, 0.0] up=[-0.0, 20.0] jitter=0.0443px reader=no host
```

Foreground layer shifts left when the head moves right and down when the head moves up, as required.

## 5. Not verified (and why)

| Item | Status | Reason |
| --- | --- | --- |
| ONNX inference latency (`< 4 ms` HeadEye, `< 8 ms` Hand) | not measured | `models/` is empty and no `onnxruntime.dll` is present; `ort` is not wired into `optic-core` yet |
| 5-point gaze calibration on real landmarks | unit-tested only | needs the Face Landmarker model to produce 478 landmarks |
| Total RSS `< 45 MB` | not measured | requires ORT sessions |
| Tray icon and layered demo window rendering | compile-verified only | not launched interactively in this session |
| Crash-reclaim `< 2 ms` end-to-end | watcher wired into `main.rs`, tested with a real child process | poll interval is 20 ms, so detection is bounded by the poll, not yet sub-2 ms |
| S0ix / lid-switch notifications | registered on a hidden window in `main.rs`; message classification tested | actual lid switch / sleep not toggled in this session |

## 6. Deviations from the handoff report (all verified)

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
