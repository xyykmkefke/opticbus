# OpticBus 自主工作计划 — 15 小时（第三轮）

起点：`main` = `875d83f`，标签 `v1.0.0`，CI 两平台全绿，136 个测试。第二轮把"规格补齐 + 工程硬化 + 产品面"
做完了；这一轮针对第一/二轮留下的**真实缺口**和"可验证的工程余量"，全部可离线完成，需要相机的项目标 `[live]`。

状态标记：`[ ]` 待做 · `[~]` 进行中 · `[x]` 完成 · `[!]` 受阻/放弃（记录原因）。

## 轨道 1 — YUY2 相机端到端（第二轮留下的真缺口，最高优先级）

第二轮做了 YUY2 的 AVX2 裁剪内核，但宿主实际**丢弃** YUY2 帧：`main.rs` 两个循环都只在
`captured.format == FrameFormat::Nv12` 时喂管线（`camera_mf` 协商顺序 NV12 → YUY2 → MJPG，MJPG 由 MF 解码成
NV12，只有 YUY2-only 的 UVC 相机会走到 YUY2）。结果：这类相机上宿主只发布空遥测，内核也没被宿主用到。

- [x] 1.1 `optic-core::pixel`：`FrameRef<'a> { Nv12(Nv12Frame<'a>), Yuy2(Yuy2Frame<'a>) }` + `crop_affine()` / `width()` / `height()`。
- [x] 1.2 `optic-host::pipeline` 全链路改 `&FrameRef`；`camera_mf::FRAME_SLACK` 16 → 32（YUY2 AVX2 需要 24 B 尾余量）。
- [x] 1.3 `main.rs`：`captured_frame()` 统一 NV12/YUY2 喂管线（`--frames`/`--sla`/托盘循环）；新增 `--yuy2 PATH W H [N] [--modality]` 离线回放（缓冲带 32 B 余量走 AVX2）。
- [x] 1.4 验证：`exp_auto.nv12` → `exp_auto.yuy2` 回放对比（两种格式 face valid=1、gaze 差 0.004 rad、euler 差 0.1°、bs_max 0.732 vs 0.731，差异来自 4:2:0/4:2:2 垂直色度网格）；`--modality guard` 置 `intruder_alert=1`；新增跨格式逐位测试（列向色度恒定时 8 组全等）；`cargo test --workspace` 137 项通过；README/CHANGELOG v0.1.30 已更新。

## 轨道 2 — clippy 清零 + 进 CI

`cargo clippy --workspace --all-targets` 当前 28 条警告（`is_multiple_of`、`clamp`、needless range loop、
too_many_arguments、`repeat().take()`、identical if blocks、`next` 命名、unneeded `Ok(?`、同型转换）。

- [x] 2.1 修掉全部 28 条警告（`next` → `next_action`、`clamp`、`too_many_arguments`/`needless_range_loop` 标注、`is_multiple_of`、去掉多余 `Ok(?)`、`vec![0xA5; n]`、迭代器、合并重复 `if`）。
- [x] 2.2 CI：Linux job 加 `cargo clippy -p optic-protocol -p optic-core -p opticbus-audit --all-targets -- -D warnings`（host 仅 Windows 可编译），Windows job 加全 workspace clippy。
- [x] 2.3 `cargo clippy --workspace --all-targets -- -D warnings` 退出 0、137 测试通过；CHANGELOG v0.1.31。

## 轨道 3 — 几何 / 解码 / 滤波 / 引擎 / 客户端的边界与随机化测试

- [x] 3.1 `geometry.rs`：`calibration_from_bytes_fuzz_and_single_byte_mutations_never_panic`（9 种长度 × 8 组随机字节，接受数 0；有效记录每个单字节变异全部拒绝；固定 CRC 的 NaN 权重 → `non-finite weight`，倒置范围 → `inverted range`）；`calibration_fit_survives_non_finite_and_degenerate_samples`（NaN 样本剔除后仍拟合、常量特征/全零目标走有限拟合或干净报错）；`head_pose_and_gaze_reject_or_survive_degenerate_landmarks`（全零/NaN/×1e4 极端坐标/NaN 瞳孔间距 → 有限输出或 None）。
- [x] 3.2 `vision.rs`：`decoders_reject_or_sanitize_malformed_outputs` + 生产加固（YuNet/关键点/Blendshape/手掌/手部关键点五个解码器对空输出、过短张量、NaN/Inf 一律跳过或归零，NaN 不再进入遥测）。
- [x] 3.3 `filter.rs`：`non_finite_samples_do_not_poison_the_filter`、`extreme_steps_stay_finite_and_reset_restarts_cleanly`；`filter` 对非有限输入返回上一滤波值（无历史 0.0）不污染状态。
- [x] 3.4 `engine.rs`：`rapid_modality_switches_never_leave_two_sessions`（9 步切换：5 create / 5 drop，任意时刻至多一个会话）、`roi_relay_expires_after_thirty_frames_and_forces_redetect`、`switching_modality_mid_track_resets_the_frame_counter`。
- [x] 3.5 `optic-client`：`connecting_to_a_missing_pipe_fails_cleanly`、`calls_after_the_host_stops_fail_without_panicking`（`handle_client` 现在在停止标志置位后退出并断开，客户端后续调用返回错误）、`double_release_and_stale_lease_ids_are_rejected`；`cargo test --workspace` 149 项，clippy 0，`scripts/check.sh` 全绿；CHANGELOG v0.1.32。

## 轨道 4 — 纯计算路径的离线基准

- [x] 4.1 `crates/optic-core/benches/geometry_pipeline.rs`（`harness = false`，无 criterion）：PnP 头姿 1.3 µs、`head_euler_deg` 1.9 µs、视线角/世界注视/校准 `predict`/一欧元滤波/`RoiTracker`/`Engine::set_modality` 均 ≤ 0.05 µs，每帧合计 2.34 µs 均值 / 2.4 µs p99（基准内断言 < 20 µs，PASS）；最坏情况（地标与模型不一致 → PnP 被拒走2D回退）9.1 µs。顺带修正 LM 收敛判据（`rel < 1e-9` 原本是空分支，会跑到迭代上限）。
- [x] 4.2 数字记入 VERIFICATION §2b 与 README 性能基准；CI 的 `cargo bench -p optic-core` 会同时跑两个基准（含预算断言）。

## 轨道 5 — 产品面小件

- [x] 5.1 `optic-host --status --json`：单行 JSON（手写 `status_json` / `json_escape` / `json_f64`，无 serde），字段 `running/modality/lease_id/pipe_status/mailbox_modality/protocol/flags/fps/telemetry{faces,face_valid,face_conf,gaze_uv,e2e_ms,hands,intruder,frame_ts_us}`；未运行 `{"running":false}`、管道错误带 `error`；3 项单元测试（单行与转义、NaN → 0.0）。
- [x] 5.2 `optic-gaze-calibrate --verify` 区域级命中统计：`region_of`（行主序 3×3，非有限值归 0）、`summarize_verify` → 每目标 `VERIFY ... region=w->g hit=0/1 n=6` 行 + `VERIFY summary points=9 region_hits=h/9 mean_err=.. max_err=..` + 完成消息 `region hits h/9 (3x3)`；2 项新测试（区域映射含边界/越界/NaN，汇总含 6/9 命中、完美 9/9、空集），`--selftest` 增加 `region_hits=9/9`。
- [x] 5.3 `scripts/eval_gaze.py` 增加 `region_of` / `target_region_hits` / `per_target_hits`：LOTO、跨轮、候选特征集、k 扫描、λ 扫描每行都带 `region hits h/9`，跨轮每目标行带 `region w->g hit/miss`。已有实测（calib_lm11 → verify_lm6）：LOTO 9/9、跨轮 9/9（平均 9.8% / 最差 24.8% 屏幕）——“屏幕区域级可用”的量化证据。
- [x] 5.4 `TelemetryReader::wait_for_frame(timeout)`（返回比上一次更新的帧，2 ms 轮询，超时 `None`）+ `wait_for_frame_returns_new_frames_and_times_out`（无帧超时、首帧、旧时间戳不算新帧、另一线程发布唤醒）。

## 轨道 6 — 文档与发布

- [x] 6.1 `AGENT_GUARDRAILS.md` 第 8 节（Round-3 rules）：YUY2 为一等采集格式（`FrameRef`、`FRAME_SLACK` ≥ 32 B）、YUY2 AVX2 下采样上限 2.666×、非有限值不过模块边界、管道原始字节解码规则（`RawRequest` + `decode_request` + 停止标志断开）、模型/特征集采纳规则（≥ 2 轮一致改善且跨轮不劣化 + 区域命中）、`--verify` 必须报区域、几何预算断言、`--status --json` 手写规则。
- [x] 6.2 `VERIFICATION.md`：§1 测试表更新为 155 项 + 第三轮覆盖要点；§2b 几何基准；§5f 增加区域命中小节（LOTO/同轮/跨轮矩阵）；新增 §8「Round 3 (v1.1.0)」（clippy 0、YUY2 端到端回放对照、加固、几何基准、区域命中率、产品面、未实景项）。
- [x] 6.3 `CHANGELOG` v1.1.0（汇总 v0.1.30–v0.1.34）、`RELEASE_NOTES.md` v1.1.0、README 迭代记录 v0.1.30–v1.1.0；`scripts/package.ps1` 全量出包：19 个文件 / 26.3 MB → `dist/OpticBus-v1.1.0.zip` 12.9 MB，sha256 `6647ab28e33d33960eeadc50cd7fddfe7c136a121eb685aa106e4b45a3cb166d`（`Get-FileHash` 复核一致），标签 `v1.1.0`。

## 轨道 7 — `[live]`（等用户在场）

- [x] 7.1 新构建 3 分钟浸泡复测（`scripts/soak.ps1 -Frames 10800`）：185.7 s、10800 帧 / 10794 帧有效遥测（99.9%）、60.0 fps、497 detect / 10303 landmark；crop 221.1 µs PASS；e2e 均值 7.49 ms PASS、p99 15.6 ms 超 14 ms → 门禁 FAIL（负载敏感，与第二轮一致）；内存 15–165 s 73.5–74.0 MB 持平，180 s 采样点 75.7 MB（+1.7 MB 阶跃，与第二轮峰值 75.1 MB 同量级）；见 VERIFICATION §9.1。
- [x] 7.2 `--verify` 复测（带区域命中）：旧标定（run 11）6/9、23.9% / 47.9%（跨会话漂移，离线复核 23.7% / 4/9 一致）；新标定（54 样本，COMMIT ok）后同轮 `--verify` **region hits 8/9**、平均 **10.8%** / 最大 **18.4%**（仅左中 t3 v=0.325 擦边 1/3 边界），离线复核 11.4% / 8/9 一致；新标定已落盘生效；见 VERIFICATION §9.2–9.3。
- [x] 7.3 YUY2 实景：本机相机协商 NV12（`negotiated 1280x720 @60fps (NV12)`），无 YUY2-only 相机；用 `--yuy2` 回放同一帧代替（见轨道 1 与 VERIFICATION §8.2）。

## 轨道 8 — 第三轮追加（轨道 1–6 完成后继续，仍不碰相机）

- [x] 8.1 PnP LM 收敛阈值：探针对比 1e-9 / 1e-6 / 1e-5 / 1e-4 在 5 组真实地标夹具上的迭代数与角度差（均 0.052°）→ 定为 1e-5（迭代 8.4 → 6.2、残差评估 77 → 52）；基准：每帧几何阶段 2.34 → 2.0 µs 均值 / 2.1 µs p99，最坏情况 9.1 → 5.2 µs；NV12/YUY2 回放输出逐位不变；数字进 OPTIMIZATION P0-4 / VERIFICATION §2b。
- [x] 8.2 `scripts/eval_gaze.py --matrix-calib ... --matrix-verify ...`：跨会话矩阵（误差 + 区域命中）+ 采纳规则摘要；实测 8 对：全 9 命中 5 对、≥ 8/9 命中 6 对，最差 calib_lm8 → verify_lm4（23.0% / 40.5%，3/9）。
- [x] 8.3 CI：Windows 校验 `--status --json`（无宿主时 `{"running":false}` + 退出码 1）与标定 selftest 的 `region_hits=9/9`；Linux 基准步骤同时跑像素与几何基准（预算断言进 CI）。
- [x] 8.4 离线回放浸泡（无相机）：`--nv12 exp_auto.nv12 1280 720 4000`（release + 真实模型）22.7 s、5.7 ms/帧、p99 8.3 ms、工作集 53.4 → 53.6 MB、私有 54.8 → 55.0 MB、4000/4000 帧有效。记入 VERIFICATION §8.7。
- [x] 8.5 文档与发布：CHANGELOG v1.1.1、RELEASE_NOTES v1.1.1、README 基准表与迭代记录、重新出包 `dist/OpticBus-v1.1.1.zip`（sha256 `b666e2a70519e71ac1407706cb4281d0c07a4b49249755e45301b6db1ac20800`，`Get-FileHash` 复核）、标签 `v1.1.1`。
- [x] 8.6 `eval_gaze.py --adopt-check`：在 8 对跨会话矩阵上逐候选套用采纳规则（LOTO ≥ 2 轮更好且 0 对更差）——全部 reject；base8 LOTO 区域 32/36、跨轮 59/72；最接近的 nohead k=0 仍有 2/8 对更差（区域 65/72 但规则不通过）。
- [x] 8.7 空闲托盘宿主（不打开相机）实测 `--status --json`：`{"running":true,"modality":"Idle",...}`，退出码 0，`ConvertFrom-Json` 通过；`WM_COMMAND 2` 退出码 0，无残留进程。轨道 7.4 的离线部分完成。
- [x] 8.8 `gaze_calib` / `pipeline` 补 4 项测试（重启保留已提交标定、非有限输入与越界目标、`set_key` 切换、无路径 commit；`camera_model` 偏移与 fx）→ 测试 155 → 159。
- [x] 8.9 文档与发布 v1.1.2：CHANGELOG v1.1.2、RELEASE_NOTES v1.1.2、VERIFICATION §8.5/§8.8/§8.9、README 迭代记录、重新出包 `dist/OpticBus-v1.1.2.zip`（sha256 `3390303abc4c4fd5d2d46595ac42f0706c6db4564e874823599efd4bcf4fbd67`，`Get-FileHash` 复核）、标签 `v1.1.2`。

## 轨道 9 — 第三轮追加 2（v1.1.3）

- [x] 9.1 `scripts/eval_gaze.py --selftest`（仅 numpy：`region_of` 9 目标 + 边界/越界/非有限、岭回归 `fit`/`predict` + 限幅、区域命中 6/9 与 9/9）；Linux CI 建 venv 装 numpy 运行（此前只 `ast.parse`）。
- [x] 9.2 README 目录树与仓库实际结构对齐；`AGENT_KICKOFF.md` 增加第三轮状态（文档位置、实测数字、测试 159）。
- [x] 9.3 文档与发布 v1.1.3：CHANGELOG v1.1.3、RELEASE_NOTES v1.1.3、VERIFICATION §8.10、重新出包 `dist/OpticBus-v1.1.3.zip`（sha256 `c1af925594b3b4d7544a2590c1a00af48659ebb4e61a7ff411692cea68dd05f0`，`Get-FileHash` 复核）、标签 `v1.1.3`。

## 轨道 10 — 第三轮追加 3（v1.1.4）

- [x] 10.1 `scripts/soak.ps1 -Replay <nv12>` 离线浸泡模式（不开相机）：完整管线回放 + CSV 采样 + 2 s 漂移基线 + `-RequirePass`；实测 800 帧 5.1 s、ws 53.5 → 53.6 MB、私有 53.9 → 53.9 MB、`replay verdict: DONE`。
- [x] 10.2 非测试代码 `unwrap/expect/panic!` 审计（28 处，全部有依据；生产路径无对外部输入的 `unwrap`）；`--probe-models 20` 刷新（YuNet 1.78/2.20、Face 4.65、blendshapes 0.67、palm 4.74、hand 1.38 ms）；`--check-models` 5 模型 + ORT 1.20.24。
- [x] 10.3 Linux CI 增加 `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps`（三包，本地已过）。
- [x] 10.4 文档与发布 v1.1.4：CHANGELOG v1.1.4、RELEASE_NOTES v1.1.4、VERIFICATION §8.11、README 迭代记录、重新出包 `dist/OpticBus-v1.1.4.zip`（sha256 `6d04b3f8ec328839c5d1cffa2bb0d03fe0de9e5c52a48d6d0d7d01290c8c985a`，`Get-FileHash` 复核）、标签 `v1.1.4`。

## 执行顺序与时间预算（累计 ~15 h）

| 时段 | 任务 |
| --- | --- |
| 0.0–3.5 h | 轨道 1（YUY2 端到端 + 离线回放 + 对比验证） |
| 3.5–5.0 h | 轨道 2（clippy 清零 + CI） |
| 5.0–8.5 h | 轨道 3（几何/解码/滤波/引擎/客户端边界测试） |
| 8.5–9.5 h | 轨道 4（几何管线基准） |
| 9.5–12.0 h | 轨道 5（--status --json、区域命中统计、eval_gaze 区域列、wait_for_frame） |
| 12.0–13.5 h | 轨道 6（文档、CHANGELOG、打包、v1.1.0 标签） |
| 13.5–15.0 h | 缓冲 / 回归修复 / 轨道 7（用户在场时） |

## 状态日志

- 2026-12-31：计划创建；从轨道 1.1 开始。
- 2026-12-31：轨道 1 完成（v0.1.30）——YUY2 相机端到端（`FrameRef` + 管线 + 托盘循环 + `--yuy2` 回放 + `FRAME_SLACK` 32），发现并补上第二轮留下的真缺口。下一步轨道 2（clippy 清零）。
- 2026-12-31：轨道 2 完成（v0.1.31）——clippy 28 → 0 并进 CI（Linux 可编译三包 + Windows 全 workspace）。下一步轨道 3（几何/解码/滤波/引擎/客户端边界测试）。
- 2026-12-31：轨道 3 完成（v0.1.32）——解码器/滤波器 NaN 加固 + 管道停止断开，新增 12 项边界与随机化测试（137 → 149）。下一步轨道 4（几何管线基准）。
- 2026-12-31：轨道 4 完成（v0.1.33）——`geometry_pipeline` 基准：每帧几何阶段 2.34 µs 均值 / 2.4 µs p99（预算 20 µs），PnP 主导；发现并修正 LM 收敛判据空分支；最坏情况 9.1 µs。下一步轨道 5（`--status --json`、区域命中统计、`eval_gaze` 区域列、`wait_for_frame`）。
- 2026-12-31：轨道 5 完成（v0.1.34）——`--status --json`（3 测试）、`--verify` 区域命中统计（2 测试 + selftest）、`eval_gaze.py` 区域列（实测 calib11→verify6：9/9）、`TelemetryReader::wait_for_frame`（1 测试）；测试 149 → 155。下一步轨道 6（文档、CHANGELOG v1.1.0、打包、标签）。
- 2026-12-31：轨道 6 完成（v1.1.0）——文档/守卫/发布说明、`dist/OpticBus-v1.1.0.zip`（sha256 6647ab28…cb166d，`Get-FileHash` 复核）、标签 `v1.1.0` 已推送。剩余仅轨道 7 `[live]`（等用户在场）。
- 2026-12-31：轨道 8 完成（v1.1.1）——PnP LM 阈值 1e-5（几何阶段 2.0 µs / 最坏 5.2 µs，回放不变）、`eval_gaze.py` 矩阵模式、CI 断言、4000 帧离线浸泡、重新出包并打标签 v1.1.1。
- 2026-12-31：轨道 8 追加完成（v1.1.2）——`--adopt-check`（全部 reject）、空闲托盘宿主 `--status --json` 实测、`gaze_calib`/`pipeline` 4 项测试（155 → 159）、重新出包并打标签 v1.1.2。
- 2026-12-31：轨道 9 完成（v1.1.3）——`eval_gaze.py --selftest` 进 Linux CI（venv + numpy）、README 目录树、AGENT_KICKOFF 第三轮状态；重新出包并打标签 v1.1.3。
- 2026-12-31：轨道 10 完成（v1.1.4）——`soak.ps1 -Replay` 离线浸泡、panic 审计、模型探测刷新、rustdoc 门禁进 CI；重新出包并打标签 v1.1.4。
- 2026-12-31：轨道 7 `[live]` 完成（用户在场，v1.1.5）——3 分钟浸泡（10800 帧、10794 有效、60.0 fps、crop PASS、e2e p99 15.6 ms FAIL、内存 73.5–74.0 MB 持平）；旧标定 verify 6/9 / 23.9%（跨会话漂移，离线复核一致）；新标定后同轮 verify **8/9、10.8% / 18.4%**（离线 11.4% / 8/9）；运行中宿主 `--status --json` 实测；YUY2-only 相机本机不可得（回放代替）。重新出包 `dist/OpticBus-v1.1.5.zip`（sha256 `43480a6b34be0f835981a88668a4567493ba7b1298d4bbe5754173b8a83b74ac`，`Get-FileHash` 复核）、标签 `v1.1.5`。
