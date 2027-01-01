# OpticBus Autonomous Work Plan — 15 Hours

> Round plans are archived at the workspace root (outside the repo): `OpticBus-15小时自主工作计划.md`
> (round 1, this document), `OpticBus-下一个15小时自主工作计划.md` (round 2),
> `OpticBus-第三个15小时自主工作计划.md` (round 3).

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
| A. Baseline + M1 core | done | 117 tests green; AVX2 crop 117 us mean for 256x256 NHWC (533 us scalar), bit-for-bit equal to scalar; HeadEye ~5.8 ms with real models (misses the 4 ms target, see E); PnP head pose matches reference < 0.5 deg |
| B. Host IPC core | done | real shm + named pipe tests, 20k-frame torn-read test, preemption over the pipe, `read_by_timestamp` slot lookup |
| C. Host camera + power | done | real UVC capture 1280x720@60 NV12, device auto exposure (manual -6 left the frame at Y=20; auto reaches Y=80 at 60.3 fps, `OPTIC_EXPOSURE_LOG2` forces a cap), 16 B frame slack for the AVX2 windows; `PowerNotifier` registers S0ix + lid notifications in `main.rs` |
| D. Host orchestration | done | `--selftest` (lease + calibration round-trip over the real pipe), `--frames N`, `--sla N` report with gate verdicts, crash-watch thread, tray icon + menu (`tray.rs`), lazy `MfGuard` |
| E. ORT integration | done with real models (ORT 1.20.24) | `optic-core::vision` decoders (YuNet, Face Landmarker, blendshapes, palm, hand) + `optic-host::pipeline` wired into the tray loop, `--frames`, `--sla`, `--nv12`, `--probe-models`; measured YuNet 1.91 ms / Face Landmarker 4.84 ms / blendshapes 0.75 ms / palm 4.73 ms / hand 1.66 ms; HeadEye ~5.8 ms (over the 4 ms target), Hand 4.7 / 1.7 ms (under 8 ms); real face frames publish valid telemetry (110/120), mesh overlay verified |
| F. Calibration store | done (synthetic telemetry; real gaze angles now published) | `gaze_calib.rs` session + 4 pipe ops (pair by timestamp, index slots, ridge fit, `OGST` persistence, clear); keyed by camera name (EDID hash deferred); host publishes real `gaze_raw_rad` / `head_euler_deg` for the fit |
| G. Client SDK + demo | done | RAII lease + telemetry reader + calibration helpers tested; demo verified on a real desktop by screen capture (layered transparency, 3-layer card, live `frames`/`e2e` from the host); host now publishes real `eye_center_filtered_mm` when a face is in view |
| H. Audit hardening | done | PE import scan on the real release binary; source + manifest + lock gates; SLA gate verdicts in `--sla` |
| I. Docs | done | `AGENT_GUARDRAILS.md`, `VERIFICATION.md`, `OPTIMIZATION.md`, `models/README.md`, `CHANGELOG.md` up to v0.1.29, `README.md` with the mermaid data-flow diagram + client SDK API table; round-2 plan `OpticBus-下一个15小时自主工作计划.md` (workspace root) |

## Second round (2026-12-30)

| Track | State | Evidence |
| --- | --- | --- |
| 1. HeadEye 4 ms via quantization | closed (negative) | int8 is 2.5-6x slower than fp32 on ORT CPU; see OPTIMIZATION.md |
| 2. YUY2 AVX2 crop kernel | done (v0.1.24) | 2.8-3.3x over scalar, within ~15% of NV12; randomized bit-exact tests caught a chroma-window wrap and capped the step at 2.666x |
| 3. Robustness tests + soak script | done (v0.1.25) | fixed an invalid-enum UB on malformed pipe messages; 12 new host tests (57 total); `scripts/soak.ps1` committed |
| 4. Offline gaze-model evaluation | done (v0.1.26) | `scripts/eval_gaze.py` mirrors the Rust math (raw <= 0.004 deg vs trace); no candidate feature set passed the adoption rule, model unchanged |
| 5. Product surface | done (v0.1.27) | `optic-host --status`, `optic-parallax-demo --region` (3x3 grid, 6-frame dwell hysteresis), `examples/minimal_client.rs` |
| 6. CI + packaging | done (v0.1.28) | CI: `--status`, demo/calibrate selftests, install smoke; `scripts/package.ps1` builds `dist/OpticBus-v<ver>.zip` + sha256 |
| 7. Docs | done (v0.1.29) | README architecture diagram + SDK API table, `models/README.md` int8 note, docs synced |
| 8. `[live]` re-tests | pending user | new-build 3-minute soak (8.3); no model change so 8.1/8.2 are closed |

### Next actions (assets are in place)

1. (done) Five ONNX files in `models/`, `onnxruntime.dll` 1.20.24 beside the exe; `--check-models` all `[ok]`.
2. (done) `optic-core::ort_backend` wired through `optic-host::pipeline`; layout probing, decoders, geometry, telemetry.
3. (done) HeadEye / Hand single-frame latency measured: HeadEye ~5.8 ms (over 4 ms), Hand 4.7 / 1.7 ms (under 8 ms).
4. (done) Demo window re-captured with live parallax: `layer0 (-16.7,-17.5) -> (7.7,21.1) px` from real landmarks; crash-reclaim watcher now wakes on process handles (8 us-1.07 ms).
5. (done) Hand path verified live on the right hand (`right 1 conf 0.537 handedness_score 0.949`) and offline on the left hand (score 0.021 -> `is_right_hand 0`, 21-point overlay matches).
6. (done) Camera exposure default switched to auto: live HeadEye 180/180 valid frames, `--sla 120` PASS with landmark frames (e2e 7.2 ms mean / p99 11.2 ms).
7. (done) Gaze calibration: 9-point fullscreen flow (`apps/optic-gaze-calibrate`), 6-DoF PnP head pose
   (`geometry::solve_head_pose`, 16-point canonical face + LM, < 0.5 deg vs. reference), blendshape gaze
   proxy (`vision::blendshape_gaze`), world gaze = eye-in-head + head orientation, 8-feature
   column-normalised ridge with clamped feature ranges (`OGCL` v5, 136 B; `blendshape_calib_features`
   adds blink/squint/brow). Run 7 (7 features) live verify 13.7%; run 8 (10 features with fitted
   head terms) regressed to 19.9% because the head barely moved during calibration (yaw span 1.2 deg)
   so the head coefficients were unidentifiable; v0.1.17 replaces them with the physical world-gaze
   composition (offline cross-run check: 14.5% → 9.8%). Real run with glasses: fit RMS 0.121, `--verify` mean error **13.7%** of screen,
   max 22.8% (horizontal 3-12%, vertical systematically 13-19% short: iris vertical moves ~1 px between
   top and bottom rows because the eyelids follow the iris). Usable as a coarse screen-region signal, not
   pointer-grade. See `VERIFICATION.md` 5d.
8. Gaze calibration line closed after three live rounds (13.7% / 19.9% / 16.6% mean error; final
   model: 8 features, world gaze = eye-in-head + 0.5 x head pose, blink/squint/brow channels,
   `OGCL` v6 136 B; offline LOTO 9.8% and cross-run 8-10% on run 9). Vertical accuracy is limited by
   the sensor (iris vertical moves ~1 px across the screen), so further gains need IR or an
   appearance network. `--verify` summary filter fixed in 7124983.
9. (done, v0.1.19) Shared ORT global thread pool + `session.use_env_allocators=1`: HeadEye threads
   32 -> 24, landmarker 4.84 -> 4.38 ms, blendshapes 0.75 -> 0.63 ms, HeadEye frame ~5.8 -> ~5.2 ms,
   `--sla 60` e2e 5.56 ms mean / p99 10.26 ms PASS. The 45 MB memory budget is documented as
   unreachable with ONNX Runtime CPU (models-only peak 47.4 MB private, HeadEye 62.4 MB private).
10. (done, v0.1.20) Dependency gate now walks the normal dependency graph (`cargo tree -e normal`),
   so dev-only crates cannot trip it.
11. (done, v0.1.21) `scripts/install.ps1` / `scripts/uninstall.ps1`: installs host + ORT DLL + models
   to `%LOCALAPPDATA%\OpticBuspp`, optional `-Autostart` HKCU Run entry, start menu shortcut,
   verified by `--check-models` + `--selftest` from the installed copy.
12. (done, v0.1.22) Calibration quality gate: `fit` rejects sessions whose gaze did not follow the
   grid (`Degenerate` horizontal/vertical separation, `PoorFit` residual > 0.22); the calibrate window
   shows the reason. Run 10 (user not looking at the dots) was rejected offline and its stored
   calibration deleted; the k = 0.5 live `--verify` still needs one valid round.
13. (done, run 11) Valid calibration + verify round for the k = 0.5 model: calibration residual
   0.096, separation +0.383 / -0.054 rad; `--verify` **mean 9.9%, max 23.1%** - best of the four valid
   rounds, matching the offline prediction. The stored v6 calibration from run 11 is the active one.
14. Next: HeadEye 4 ms gap (blocked on the landmarker model; threads 4/6/8 all ~4.4 ms); optional
   YUY2 AVX2 kernel (this camera negotiates NV12, no local benefit).
15. (done) `RegisterSuspendResumeNotification`, `RegisterPowerSettingNotification`
   (`GUID_LIDSWITCH_STATE_CHANGE`) and the `OpenProcess` crash-wait thread are wired into `main.rs`.
16. (done) `optic-parallax-demo` verified on screen against the running host (parallax direction + live `frames`/`e2e`).

## Risks and fallbacks

| Risk | Fallback |
| --- | --- |
| Models / ORT DLL absent | ORT backend is feature-gated and compile-checked; engine tests use a mock backend |
| No camera / camera busy | `camera_mf` exposes enumeration + negotiation as functions; capture loop is exercised only when a device is present |
| GUI session restrictions for the tray/demo | tray and demo compile; headless `--selftest` covers the logic paths |
| crates.io unreachable | protocol/core/client/audit have zero external dependencies; only host/demo need `windows` |

## Round 3 state (v1.1.3, 2026-12-31)

Round 3 is complete except for the `[live]` items that need the user in front of
the camera. Where things live:

- Workspace `OpticBus-第三个15小时自主工作计划.md` (round-3 plan, outside the repo) — round-3 tracks 1–6
  and the follow-up track 8, each with the commands and numbers; track 7 lists the live items
  (3-minute soak, `--verify` with the region summary, a YUY2-only live camera).
- `AGENT_GUARDRAILS.md` section 8 — the round-3 rules (YUY2 as a first-class capture format with a
  2.666x AVX2 downscale cap and 32 B frame slack, non-finite values never crossing a module
  boundary, raw-byte pipe decoding, model-adoption rule, verify region reporting, geometry budget,
  hand-written `--status --json`).
- `VERIFICATION.md` sections 2b, 5f (region hits), and 8 (round 3) — clippy 0, YUY2 replay
  comparison, decoder/filter/pipe hardening, geometry benchmark (2.0 us/frame, budget 20 us),
  region-hit matrix (same-session 9/9, 6/8 cross-session pairs >= 8/9), headless replay soak
  (4000 frames, flat 53.4-53.6 MB), live idle-host `--status --json`.
- `OPTIMIZATION.md` P0-4 — PnP LM convergence threshold sweep and the resulting 9.1 -> 5.2 us
  worst-case improvement.
- Tests: 159 (`cargo test --workspace`), clippy clean, both CI jobs green; release package
  `dist/OpticBus-v1.1.3.zip` with a `.sha256` sidecar.


## Round 13 state (v1.2.0, 2027-01-01, offline batch)

Six offline/no-user-presence tasks completed without opening the camera or touching the user's
calibration: OGCL v7 quadratic world-gaze features (160 B; v6 136 B compatibility + `OGST` v4),
offline evaluation mirror and matrix results (latest lm11 improves, full 8-pair matrix still
mixed), `drift.bin` end-to-end persistence test/selftest (12 anchors + reload), offline replay
soak (6000 frames: 31.2 MB WS / 23.6 MB private / 7 threads, 2232/3955 us) and ORT A/B (default
wins; SHRINK no gain, INTRA=2 saves 0.4-0.5 MB / 2 threads, ARENA=off doubles p99), demo
HOLD/READY readiness + gate selftest, multi-monitor pure mapping + synthetic tests, and handoff
docs. Tests 199, clippy 0, `check.sh` green. See `VERIFICATION.md` section 20,
`OPTIMIZATION.md` P0-14, `AGENT_GUARDRAILS.md` section 14, and workspace
`OpticBus-交接全案-v1.2.0.md`.


## Round 15 state (v1.3.0 post-release live validation, 2027-01-01, user present)

The user returned and approved completing live validation. All live tests used a temporary
profile (`LOCALAPPDATA=C:\Users\ASUS\.capy\work\live_v8_profile`) so the real
`%LOCALAPPDATA%\OpticBus\calibration.bin` stayed untouched (174 B, 2026-12-31 21:33:03).
- Fresh OGCL v8 9-point calibration (222 B, `OGST` v5, 14 features) + `--verify`: **9/9 region
  hits, mean 13.3%, max 21.9%** (54 samples).
- Real GUI click stream (`optic-parallax-demo --anchors`): 8 accepted anchors wrote 46 B
  `drift.bin` (`OGDR` v1, residual 0.1104); 11 anchors updated memory only (0.1046, file
  unchanged); 12 anchors rewrote the file (0.1264, x=(1.5396,-0.0293), y=(1.2616,-0.2091));
  restarting the temp host and acquiring a HeadEye lease restored `gaze_drift_active`.
- Installed `optic-host --sla 120`: **PASS**, 114/120 valid, 30.0 fps, crop 138.8/508 us, e2e
  2749.3/4644 us (max 6652), gated 23 / invalid 6 / detect 19 / landmark 101 / iris_fail 18 /
  gaps>50ms 0.
- Dual physical monitors: only `\\.\DISPLAY1` detected; still unverified. Full 3-minute soak
  not rerun (v1.1.14 soak remains the reference).
- Evidence: `~/.capy/work/live_v130_validation.log`, `live_v8_verify_trace.log`,
  `sla_v130_live.log`; repo docs updated in a docs follow-up without moving tag `v1.3.0`.

## Round 14 state (v1.3.0, 2027-01-01, offline batch)

Offline-only continuation after the user paused their on-screen part. OGCL v8 vertical-eyelid
interactions implemented: unified 14-slot layout (184 B; 11 active columns = bias + 7 base +
`wy*blink, wy*squint, wy*brow`; quadratic slots zero for v7 compatibility), v7 160 B / v6 136 B
load and reserialize unchanged, `OGST` v5 reads v4/v3/v2. `eval_gaze.py` mirrors v8
(`--features v8`) and `--adopt-check` prints ADOPT on the 8-pair matrix (LOTO 4/4 better, 0/8
cross pairs worse, worst -0.06 pp, mean -1.91 pp, region hits 66/72 vs base 59/72). Broad
29-session validation: LOTO mean 15.75% -> 15.39%, 812 cross pairs mean 30.14% -> 29.28%, hits
3499 -> 3655/7308, p95 +6.31 pp, worst +13.4 pp; interaction weights vary and some pairs regress,
so v8 remains offline-only until a fresh user-present calibration + `--verify`. v1.2.0 had one
live `--sla 120` PASS before the pause (120/120 valid, 30.0 fps, e2e 2529.3/3939 us, crop
100.2/416 us; existing v6 calibration unchanged). Tests 202, clippy 0, `check.sh` green. See
`VERIFICATION.md` section 21, `OPTIMIZATION.md` P0-15, `AGENT_GUARDRAILS.md` section 15, and
workspace `OpticBus-交接全案-v1.3.0.md`.
