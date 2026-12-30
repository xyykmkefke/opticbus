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

- [ ] 5.1 `optic-host --status --json`：单行 JSON（手写，无 serde）供脚本/托盘读取。
- [ ] 5.2 `optic-gaze-calibrate --verify` 增加**区域级命中统计**：9 个目标里预测落进正确 3×3 区域的个数（+ 平均/最大误差），输出到 `VERIFY` 行与完成消息；状态机测试覆盖。
- [ ] 5.3 `scripts/eval_gaze.py` 增加区域命中率（每轮/跨轮的 `region hits x/9`），把"区域级可用"量化。
- [ ] 5.4 `TelemetryReader::wait_for_frame(timeout)` 便捷方法 + 测试（用 `spawn_test_host`）。

## 轨道 6 — 文档与发布

- [ ] 6.1 `AGENT_GUARDRAILS.md` 补第三轮结论（YUY2 2.666 上限、管道原始字节解码规则、模型采纳规则、宿主 YUY2 端到端）。
- [ ] 6.2 `VERIFICATION.md` 第三轮章节（clippy 0、几何基准、YUY2 端到端、区域命中率、测试数）。
- [ ] 6.3 `CHANGELOG`（v0.1.30 → v1.1.0）、`RELEASE_NOTES.md`、`scripts/package.ps1` 出包、标签 `v1.1.0`、本文件状态日志。

## 轨道 7 — `[live]`（等用户在场）

- [ ] 7.1 新构建 3 分钟浸泡复测（`scripts/soak.ps1`）。
- [ ] 7.2 `--verify` 复测（带区域命中统计）。
- [ ] 7.3 YUY2 实景（本机相机协商 NV12，用 `--yuy2` 回放代替；若有 YUY2-only 相机再做实景）。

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
