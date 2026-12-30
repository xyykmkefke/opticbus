# OpticBus Autonomous Work Plan — 15 Hours

Goal: take OpticBus v1.0 from "documents only" to the largest verifiable slice of M1–M4 that can be
built without the offline model weights, `onnxruntime.dll`, and a physical camera session.
Everything listed as *verified* must pass `cargo test --workspace` on this machine.

## Time budget and deliverables

| Block | Hours | Scope | Deliverables | Acceptance gate |
| --- | --- | --- | --- | --- |
| A. Baseline + M1 core | 0.0–1.5 | protocol, pixel, filter, geometry, engine, benches, audit gate | `optic-protocol`, `optic-core` (pixel/filter/geometry/engine), `tests/audit_static.rs`, `benches/pixel_pipeline.rs` | `cargo test --workspace` green; crop 256×256 < 1 ms; layout asserts pinned |
| B. Host IPC core | 1.5–4.0 | Seqlock shared memory, lease arbitration, crash reclaim, single instance | `optic-host::{ipc_shm, lease, ipc_pipe}` | real `CreateFileMappingW` + named pipe round-trip tests; preemption priority tests; crash-reclaim logic tests |
| C. Host camera + power | 4.0–6.5 | MF enumeration, format negotiation, NV12/YUY2/MJPG, exposure cap, lid/S0ix, reconnect backoff | `optic-host::{camera_mf, power, reconnect}` | compiles against `windows 0.58`; backoff state machine unit-tested; device enumeration smoke test |
| D. Host orchestration | 6.5–8.0 | tray host main loop, engine wiring, telemetry publish | `optic-host/src/main.rs` | release build passes PE gate; `--selftest` mode runs headless |
| E. ORT integration | 8.0–9.5 | session builder, model I/O probing, modality backends | `optic-core::ort_backend` (feature-gated), model manifest | compiles; loader reports missing assets clearly; I/O probe unit-tested with a fake description |
| F. Calibration + M3 | 9.5–11.0 | calibration store (`%LOCALAPPDATA%`), 5/9-point flow, S0ix/lid recovery harness | `optic-host::calibration_store`, state machine tests | save/load round-trip across restart simulated; reconnect < 500 ms logic tested |
| G. Client SDK + demo | 11.0–13.0 | RAII lease client, lock-free reader, OpticParallax window | `optic-client`, `apps/optic-parallax-demo` | client lease RAII tests; demo builds; parallax math unit-tested |
| H. Audit hardening + SLA harness | 13.0–14.0 | PE gate on real binary, source gates, SLA measurement script | `tests/audit_static.rs`, `scripts/sla_report.ps1` | audit green on release build; SLA numbers captured |
| I. Docs + handoff | 14.0–15.0 | guardrails, model manifest, verification report | `AGENT_GUARDRAILS.md`, `models/README.md`, `VERIFICATION.md` | every claim backed by a command output |

## Working rules

- One agent, sequential blocks. Each block ends with `cargo test --workspace` and a short status note.
- Nothing is claimed verified unless a command produced the result on this machine.
- If a block needs assets that are missing (models, `onnxruntime.dll`, camera), the code still
  compiles and the gap is recorded in `VERIFICATION.md` instead of faking a pass.
- Deviations from the handoff report are limited to the verified corrections in
  `AGENT_GUARDRAILS.md`; everything else follows the locked decisions.

## Status after this run (2026-12-30)

| Block | State | Evidence |
| --- | --- | --- |
| A. Baseline + M1 core | done (inference half blocked on assets) | 87 tests green; AVX2 crop 120 us mean / 120 us p50 for 256x256 (533 us scalar), bit-for-bit equal to scalar |
| B. Host IPC core | done | real shm + named pipe tests, 20k-frame torn-read test, preemption over the pipe, `read_by_timestamp` slot lookup |
| C. Host camera + power | done | real UVC capture 1280x720@60 NV12, exposure manual -6, 16 B frame slack for the AVX2 windows; `PowerNotifier` registers S0ix + lid notifications in `main.rs` |
| D. Host orchestration | done | `--selftest` (lease + calibration round-trip over the real pipe), `--frames N`, `--sla N` report with gate verdicts, crash-watch thread, tray icon + menu (`tray.rs`), lazy `MfGuard` |
| E. ORT integration | skeleton landed, runtime unverified | `optic-core::ort_backend` behind `--features ort-backend` (pinned `ort`/`ort-sys` 2.0.0-rc.9 = ORT 1.20.x): session config, input layout probing, per-modality model groups, `run_image`; compiles in CI and its pure helpers are tested; `models/` and `onnxruntime.dll` still absent |
| F. Calibration store | done (synthetic telemetry) | `gaze_calib.rs` session + 4 pipe ops (pair by timestamp, index slots, ridge fit, `OGST` persistence, clear); keyed by camera name (EDID hash deferred); real landmark input needs ORT |
| G. Client SDK + demo | done | RAII lease + telemetry reader + calibration helpers tested; demo verified on a real desktop by screen capture (layered transparency, 3-layer card, live `frames`/`e2e` from the host); parallax shift still needs ORT landmarks |
| H. Audit hardening | done | PE import scan on the real release binary; source + manifest + lock gates; SLA gate verdicts in `--sla` |
| I. Docs | done | `AGENT_GUARDRAILS.md`, `VERIFICATION.md`, `OPTIMIZATION.md`, `models/README.md`, `CHANGELOG.md` up to v0.1.4 |

### Next actions when assets arrive

1. Drop the five ONNX files and `onnxruntime.dll` 1.20.x into `models/` / beside the exe.
2. Add `ort` to `optic-core` behind a `ort-backend` feature, probe each `session.inputs[0]` layout,
   and wire the `InferenceBackend` trait in `engine.rs` to real sessions.
3. Measure HeadEye / Hand single-frame latency and the `< 4 ms` / `< 8 ms` gates.
4. (done) `RegisterSuspendResumeNotification`, `RegisterPowerSettingNotification`
   (`GUID_LIDSWITCH_STATE_CHANGE`) and the `OpenProcess` crash-wait thread are wired into `main.rs`.
5. Launch `optic-parallax-demo` against the running host and verify parallax direction on screen.

## Risks and fallbacks

| Risk | Fallback |
| --- | --- |
| Models / ORT DLL absent | ORT backend is feature-gated and compile-checked; engine tests use a mock backend |
| No camera / camera busy | `camera_mf` exposes enumeration + negotiation as functions; capture loop is exercised only when a device is present |
| GUI session restrictions for the tray/demo | tray and demo compile; headless `--selftest` covers the logic paths |
| crates.io unreachable | protocol/core/client/audit have zero external dependencies; only host/demo need `windows` |
