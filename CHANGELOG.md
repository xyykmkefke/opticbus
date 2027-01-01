# Changelog

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 风格；版本号对应 Git 标签。

## v1.3.0 — 2027-01-01

- **OGCL v8 垂直-眼睑交互特征（离线实现与验证）**：统一 14 槽布局 `[1, wx, wy, wx², wy², wx·wy, look_x, look_y, blink, squint, brow, wy·blink, wy·squint, wy·brow]`（184 B；`CALIB_BYTES_V7=160`、`CALIB_BYTES_V6=136`）。新拟合启用 11 个有效列（偏置 + 7 个基础特征 + 3 个垂直-眼睑交互项），二次槽保留但置零以便 v7 记录直接映射；7 个基础特征仍按标定范围限幅，交互项由限幅后的世界注视与 blendshape 导出。
- `GazeCalibration::fit` 默认产出 v8；`from_bytes` 兼容 v7（160 B，权重映射到统一布局前 11 槽、交互槽为 0）与 v6（136 B，线性权重映射到 8 个槽）；已加载 v6/v7 的 `to_bytes` 保持原字节与漂移指纹；新增 `CALIB_FORMAT_VERSION_V7`、`CALIB_BYTES_V7`、`format_version()` 返回 8/7/6、`n_features()` 返回 14/11/8；新增 v7 兼容、v8 交互拟合/限幅/往返/fuzz 测试。
- **`OGST` v5**：184 B 槽位；兼容读取 v4（160 B 槽位，v7/v6 记录零填充并保留内层头/指纹）、v3（meta + v6）与 v2（无 meta + v6）；旧记录升级保存不改变内层 OGCL 头与指纹。
- **`scripts/eval_gaze.py`**：同步 v8 有效特征顺序与「基础列限幅→交互项重算」语义，新增 `--features v8`、v8 selftest 与候选标签；`--adopt-check` 判定 v8 通过旧采纳规则（4/4 LOTO 改善、0/8 跨会话变差）。
- **离线验证（精确宿主语义，k=0.5，λ=1e-3）**：8 组跨会话矩阵 v8 LOTO 4/4 改善、跨会话 0/8 变差（最差 -0.06pp、均值 -1.91pp），区域命中 66/72（base8 59/72）、LOTO 34/36（base8 32/36）；`calib_lm11 -> verify_lm6` 9.8%→8.9%（9/9），`calib_lm11 -> verify_lm4` 23.3%→22.7%（3/9→5/9），`calib_lm8 -> verify_lm4` 23.0%→12.6%（3/9→8/9）。29 个 9 点录制会话广覆盖：LOTO 均值 15.75%→15.39%（命中 228→231/261），812 对全有序跨会话均值 30.14%→29.28%（命中 3499→3655/7308，p95 delta +6.31pp，最差 +13.4pp；v7 均值 29.04%、最差 +15.4pp）。交互项权重跨会话波动仍大，最差跨会话仍可能退化；既有 v6/v7 标定保持可用，新标定建议用户在场时重新标定并 `--verify`。发布后已补实景复核（见下）。
- 测试 199 → **202**（core +2、host lib +1），clippy 0，`check.sh` 全绿；`eval_gaze.py --selftest`、宿主/演示/标定 release `--selftest` 通过。
- **发布后实景复核（2027-01-01，用户在场，临时 `LOCALAPPDATA`，正式 `calibration.bin` 未改动）**：
  - OGCL v8 新标定 9 点（222 B、`OGST` v5、14 特征，sha256 `e3807c3b...`）后 `--verify` **9/9 区域、均值 13.3% / 最大 21.9%**（54 样本，`~/.capy/work/live_v8_verify_trace.log`）。
  - 真实 GUI 点击流（演示 `--anchors`）：8 个锚点写出 46 B `drift.bin`（`OGDR` v1，残差 0.1104，sha256 `610a4cfc...`）；11 个锚点仅更新内存残差（0.1046，文件不变）；12 个锚点重写文件（残差 0.1264，sha256 `ebdb4dac...`，漂移 x=(1.5396,-0.0293)、y=(1.2616,-0.2091)）。重启宿主并获取 HeadEye 租约后 `gaze_drift_active` 从 `drift.bin` 恢复。
  - 安装版 `optic-host --sla 120` 实景冒烟 **PASS**：114/120 有效、30.0 fps、crop 均值 138.8 / p99 508 µs、e2e 均值 2749.3 / p99 4644 / max 6652 µs、gated 23 / invalid 6 / detect 19 / landmark 101 / iris_fail 18 / gaps>50ms 0（`~/.capy/work/sla_v130_live.log`）。
  - 本机仅一个物理显示器（`\\.\DISPLAY1`），双物理屏仍未验证；代码/测试/发布包未变，tag `v1.3.0` 保持指向 `a7527ca`。

## v1.2.0 — 2027-01-01

### Added

- **OGCL v7 二次世界注视特征（离线实现与验证）**：`geometry.rs` 新增 11 特征 v7 记录
  `[1, wx, wy, wx², wy², wx·wy, look_x, look_y, blink, squint, brow]`（160 B；7 个基础特征
  仍按标定范围限幅，二次项由限幅后的世界注视导出）。`GazeCalibration::fit` 默认产出 v7；
  `from_bytes` 继续读取 v6 的 136 B 记录并按 v6 特征顺序映射（二次权重为 0），`to_bytes`
  对已加载的 v6 记录保持 v6 字节与漂移指纹不变；新增 `format_version()`、`CALIB_BYTES_V6`
  与 v6 往返/单字节变异/二次拟合测试。标定容器升级为 `OGST` v4（160 B 槽位；旧 v6 记录
  零填充到槽位并保留 v6 头/指纹），兼容读取 v3（meta + v6）与 v2（无 meta + v6）文件。
  `scripts/eval_gaze.py` 同步 v7 特征顺序与「基础列限幅→二次项重算」语义，新增
  `--features v6|v7`、v7 selftest 与 v7 候选标签。
- **drift.bin 端到端持久化测试**：新增
  `online_anchor_persistence_e2e_write_cadence_restart_ttl_mismatch_and_clear`（无相机）：
  8 个锚点首次写盘、9–11 个锚点不重写、第 12 个（每 4 个新锚点）重写；新会话模拟重启恢复
  漂移；TTL 边界与过期忽略；同一设备键下更换标定后指纹不匹配忽略；清除删除内存与文件。
  宿主 `--selftest` 改为发送 12 个在线锚点并重新加载标定库，验证 `drift.bin` 跨重载恢复
  后再清除。
- **演示点击就绪体验（低周边视觉负担）**：`ClickAnchorGate::dwell_progress` 提供 0..1 停留
  进度；演示窗左上角小字从两态扩展为 `WAIT` / `HOLD xx%` / 绿色 `READY click`，不新增
  窗口或动画；`--selftest` 与单测覆盖进度、接受、远点击拒绝、过期帧拒绝；副屏点击通过
  主屏 UV 映射拒绝。
- **多显示器纯坐标映射准备**：`display.rs` 新增 `point_in_monitor`、
  `primary_uv_from_point`、`virtual_screen_rect_from_monitors`、`monitor_index_at`，并用
  合成矩形测试负原点主屏、副屏拒绝、多屏虚拟桌面包围盒与显示器索引（无第二物理屏）。

### Verified

- **离线回放浸泡（无相机）**：`exp_auto.nv12` 1280×720 6000 帧（有人脸，`face_valid=1`）
  14.2 s；`process: mean 2232 / p50 2178 / p99 3955 / max 6058 µs`；内存峰值 **31.2 MB
  工作集 / 23.6 MB 私有 / 7 线程**，2 s 后漂移 31.0→31.2 MB / 23.4→23.6 MB（无泄漏迹象）；
  CSV `~/.capy/work/soak_replay_v120_default.csv`。
- **ORT 资源 A/B（离线回放 4000 帧，均有人脸）**：默认 31.2/23.7 MB/7 线程、均值 2238 /
  p99 4018 µs；`OPTIC_ORT_SHRINK=1` 31.2/23.7 MB/7 线程、2255 / 3973 µs（无收益）；
  `OPTIC_ORT_INTRA=2` 30.8/23.2 MB/5 线程、2406 / 4472 µs；`OPTIC_ORT_ARENA=off`
  28.8/23.5 MB/7 线程（漂移 26.3→26.8 / 18.8→19.4 MB）、2749 / 8073 µs（p99 翻倍）。
  保持默认共享 arena + 4 intra；有脸离线回放补齐了 `OPTIC_ORT_SHRINK=1` 有脸场景观察。
- **OGCL v7 离线验证（现有录制数据）**：`calib_lm11 -> verify_lm6` 跨会话目标均值误差
  base8 9.8%（最差 24.8%）→ v7 **7.7%**（最差 12.6%），区域均 9/9；`calib_lm11 ->
  verify_lm4` 23.3%（3/9）→ **16.1%**（9/9）；LOTO 14.2% → 14.3%。完整 8 组矩阵上 v7
  仍在 4/8 组变差（最差 +8.3%，仅 1/4 标定 LOTO 变好），未满足旧采纳规则；因此保留 v6
  既有标定可用，新标定采用 v7 前建议先重新标定并在实景复核。v6 136 B 与 `OGST` v3/v2
  兼容由单测覆盖。
- **测试 / 门禁**：`cargo test --workspace` **199 通过**（core 78 + PnP 1、host lib 78 +
  bin 4、demo 7、其余同前）；`cargo clippy --workspace --all-targets -- -D warnings` 0；
  `eval_gaze.py --selftest` 通过；`scripts/check.sh` 全绿；宿主/演示/标定 release
  `--selftest` 通过；打包与安装冒烟见 `RELEASE_NOTES.md`。

### Not exercised

- 本轮全部为离线任务：未开摄像头、未做真实 GUI 点击/重新标定，用户现有
  `%LOCALAPPDATA%\OpticBus\calibration.bin` 未改动；v7 新标定的实景精度需用户在场时
  重新标定后复核；第二物理显示器仍未验证；`drift.bin` 实时点击流触发写盘仍以离线
  e2e/selftest 覆盖。

## v1.1.14 — 2027-01-01

### Fixed

- **演示点击锚点停留半径与 READY 指示**：实景诊断发现 `ClickAnchorGate` 的 0.04 UV 停留半径
  对真实注视抖动过严（10–12 s 内稳定窗口重置 111–129 次，ready 帧仅 1.3–5.8%；录制的
  `--check` 轨迹上 0.04 UV ready 13.9%，0.08 UV 43.4%），导致演示 `--anchors` 连续点击
  基本无法通过门控。`optic-parallax-demo` 将停留半径调到 **0.08 UV**（250 ms 停留、
  0.15 UV 点击距离、150 ms 帧龄不变），并在窗口左上角显示 `WAIT` / 绿色 `READY click`
  指示；新增单测验证 0.06 UV 抖动在 0.08 半径下通过、在 0.04 半径下被拒。

### Verified

- **3600 帧亮光浸泡（通过）**：125.4 s，3598/3600 有效（99.94%），30.0 fps（interval 均值
  33,332.1 µs），crop 106.6 / p99 436 µs，e2e 均值 2,677.9 / p99 4,706 µs，gated 1361 /
  invalid 2 / detect 127 / landmark 3473 / iris_fail 14 / gaps>50ms 1，PASS；内存峰值
  42.9 MB 工作集 / 27.1 MB 私有 / 20 线程，工作集 42.6→41.0 MB，无泄漏迹象。
- **真实 GUI 点击流（通过到漂移拟合）**：在临时 LOCALAPPDATA 中重新完成 9 点标定
  （`COMMIT ok`，真实标定未改动）；固定眨眼阈值 `OPTIC_BLINK_FIXED=1` 下，演示
  `--anchors` 使用 `READY click` 指示完成真实桌面点击，累计接受 **24 个锚点**，漂移拟合
  生效（`gaze_drift_active`，RMS 残差 **0.1318–0.1330 UV**），`--status --json` 输出
  `gaze.anchors=24` 与 `residual_uv`；修复前 0.04 UV 半径两轮点击仅接受 0–1 个。
  `drift.bin` 实时写盘因拟合成功次数未凑满 4 次未触发，持久化路径由宿主 `--selftest`
  与单元测试覆盖（临时目录内完成 9 锚点拟合、写盘、清除）。
- **观察（后续已复核）**：默认自适应眨眼在部分演示会话中出现 82–100% 门控（早先固定阈值
  对照 0–1%），但 `--check` 会话为 0/160 门控（ear 中位 0.319 / blink 0.152）。随后用
  526 帧实时 ear/blink 轨迹复核：ear p10/p50/p90 = 0.162/0.192/0.321、baseline 0.317–0.338
  （closed 0.211 / partial 0.285），自适应门控 415/526（79%），同一批帧套用固定阈值也门控
  **414/526（79%）**；高门控来自真实低睁眼开度（眯眼/向下看），不是自适应阈值 bug，未改
  自适应代码。点击实景测试仍用 `OPTIC_BLINK_FIXED=1` 隔离门控。
- `cargo test --workspace` **193 通过**（demo 5→6）；clippy `-D warnings` 0；
  `bash scripts/check.sh` 全绿。

## v1.1.13 — 2027-01-01

### Fixed

- **恢复 1 ms 定时器分辨率，修复采集掉帧回归**：v1.1.12 移除进程级 `timeBeginPeriod(1)`
  后，Media Foundation 采集在当前参考摄像头（亮光、有人脸）下从 **30.0 fps 掉到 14.5 fps**
  （interval 均值 68,953.9 µs / p50 64,108 µs）；同一条件下暂存的 v1.1.11 二进制仍是
  30.0 fps（interval 33,332.5 µs）。`sched.rs` 的 `SchedGuard` 恢复在宿主生命周期内调用
  `timeBeginPeriod(1)`（Drop 时 `timeEndPeriod(1)`），同时保留每线程高分辨率等待定时器
  `sleep_precise`（`timer_1ms` 与 `high_res_timer` 两个字段都保留在 `SchedReport`，
  摘要行同时打印 `timer_1ms=... timer_highres=...`）。修复后同条件 `--sla 120` 回到
  **30.0 fps**（interval 33,304.3 µs），120/120 有效、PASS。

### Verified

- 亮光有脸实景 `--sla 120`（修复后）：120/120 有效，crop 均值 95.3 / p99 378 µs，
  e2e 均值 2,470.6 / p99 3,918 µs，30.0 fps，gated 5 / detect 4 / landmark 116 / iris_fail 1 /
  gaps>50ms 0，PASS；采样工作集 42.4–42.5 MB / 私有 26.6–26.7 MB / 20 线程。第二次直接运行
  e2e 2,548.3 / p99 3,968 µs、30.0 fps、gated 19/120，PASS。
- 实景 `--check` 轨迹（v1.1.12/1.1.13 同一管线，274 个有效样本）：门控帧
  `flags=0x2a`（`LID_CLOSED|GAZE_CALIBRATED|GAZE_POSE_OFFSET`）、`gconf=0`、`raw=(0,0)`、
  `uv=(0.5,0.5)`；睁眼帧 `flags=0x28`、`gconf=1`；睁眼段大部分不门控（0–7 s 各桶
  3/24、0/33、4/32、9/31），闭眼段明显门控（8–11 s 19/32、19/33；14–18 s 30/32、22/26），
  确认 `LID_CLOSED` 与自适应眨眼在真实人脸上生效。
- C ABI 真实 C 消费者验证：用 msys64 ucrt64 `gcc` 编译并链接 `target/release/opticbus.dll`
  成功，运行输出 `abi=1`、`sizeof(OpticTelemetrySummary)=80`（`timestamp_us` 偏移 8、
  `face_count` 20、`face_confidence` 24、`status_flags` 72）；无宿主运行时
  `optic_reader_open` / `optic_client_open` 返回 null（符合预期）。
- `cargo test --workspace` **192 通过**；`cargo clippy --workspace --all-targets -- -D warnings`
  0；`bash scripts/check.sh` 全绿；打包 `dist/OpticBus-v1.1.13.zip` 并安装冒烟。
- **仍未实景验证**：真实 GUI 点击流（演示 `--anchors` 需人工点击桌面）、双物理显示器
  （本机单屏）、`OPTIC_ORT_SHRINK=1` 有脸场景；二次项注视特征仍需 OGCL v7 与重标，未采用。

## v1.1.12 — 2026-12-31

### Added

- **眨眼门控客户端可见**：宿主发布遥测时把门控帧并入 `status_flags::LID_CLOSED`（此前该位只定义
  未置位）；客户端现在可以区分“闭眼门控”（`valid=1`、`gaze_confidence=0`、`lid_closed`）与
  “虹膜检测失败/低置信度”。`combine_frame_flags` 只增删该位，不影响标定/漂移/姿态标志。
- **自适应眨眼基线**：`optic-core::vision` 新增 `BlinkBaseline`（90 帧滚动窗口、80 分位、
  ≥15 个非眨眼样本启用）与 `blink_closed_threshold` / `blink_partial_threshold` /
  `blink_gated_adaptive`：闭眼阈值 `clamp(0.625*baseline, 0.17, 0.25)`，半闭阈值
  `clamp(0.84375*baseline, 0.24, 0.34)`，基线由 `blink < 0.22` 的帧更新；样本不足时回退固定
  阈值（0.20 / 0.27）。`OPTIC_BLINK_FIXED=1` 可强制旧行为；模态切换/重开时清空基线。
- **在线锚点质量闭环**：
  - 宿主拒绝超过 100 ms 的旧帧（`ANCHOR_MAX_FRAME_AGE_US`），`SubmitGazeAnchor` 显式时间戳
    必须落在最新帧 100 ms 窗口内；
  - 漂移拟合后记录 RMS 残差，`drift.bin` 仅在满 8 个锚点及之后每 4 个新锚点落盘
    （`ANCHOR_SAVE_EVERY=4`），避免每次点击都写盘；
  - 新协议 op `QueryGazeStats = 12`（响应 `lease_id` = 锚点数，`frame_timestamp_us` = 残差
    微 UV，0 表示未拟合），`--status [--json]` 输出 `gaze.anchors` / `gaze.residual_uv`；
  - `optic-client` 新增 `query_gaze_stats` 与 `ClickAnchorGate`（250 ms 停留、0.04 UV 稳定
    半径、点击与注视距离 ≤0.15 UV、帧龄 ≤150 ms，停留/新鲜度校验）；`optic-parallax-demo`
    新增 `--anchors`：轮询全局左键，把屏幕点击映射为主显示器 UV 并提交在线锚点。
    **（v1.1.14 修正：演示停留半径调到 0.08 UV 并增加 READY/WAIT 指示，见上。）**
- **SLA 采集诊断**：`SlaReport` 新增 `SlaCounts`（valid / gated / invalid / detect / landmark /
  iris_fail / gaps>50 ms），`--sla` 输出 `capture` 行；`--frames`/托盘宿主同样可观察无效帧来源。
  启动时只读探测当前电源方案 USB 选择性暂停值（AC/DC）并打印提示，不修改系统设置。
- **C ABI（`crates/optic-ffi` + `include/opticbus.h`）**：导出 `opticbus.dll`，提供遥测
  读取（原始 7360 B `VisionTelemetry` 或扁平 `OpticTelemetrySummary`）、控制管道连接、租约
  获取/心跳/释放、在线锚点提交与 `QueryGazeStats`；`optic-client` 增加无 RAII 的
  `acquire_lease_id` / `heartbeat_lease` / `release_lease`。
- **多显示器基础**：`display::primary_monitor_id` 改用 `MonitorFromPoint` +
  `GetMonitorInfoW`（`MONITORINFOEXW`）+ `EnumDisplayDevicesW` 获取主显示器接口路径，
  新增 `primary_monitor_rect` 与 `virtual_screen_rect`；演示点击锚点按主显示器矩形映射 UV。
  监视器哈希改变时宿主用旧“摄像头名 + 0”键回退加载已有标定，清除后新标定使用新键。
- **无脸降频**：`RoiTracker` 连续 10 次检测失败后，HeadEye/Hand 每 3 帧只做 1 次全帧检测
  （约 10 Hz，其余 `Skip`），检测到目标立即恢复；暗帧 120 帧实测检测次数 120 → 46。

### Changed

- **高分辨率等待定时器**：`sched.rs` 不再调用系统级 `timeBeginPeriod(1)`，改用每线程
  `CreateWaitableTimerExW(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)` 的 `sleep_precise`（不可用
  时回退 `thread::sleep`）；状态轮询、管道重试、客户端等帧循环改用该函数。`SchedReport`
  字段 `timer_1ms` 改为 `high_res_timer`。**（v1.1.13 修正：移除 `timeBeginPeriod(1)` 会使
  Media Foundation 采集掉到 14.5 fps；v1.1.13 恢复 1 ms 定时器并保留高分辨率等待定时器。）**
- **命名管道加固**：`CreateNamedPipeW` 增加 `PIPE_REJECT_REMOTE_CLIENTS`；首个实例加
  `FILE_FLAG_FIRST_PIPE_INSTANCE`（后续并发实例不加），防止同名管道抢占。
- **ORT 调优开关**：新增 `OPTIC_ORT_SHRINK=1`（`memory.enable_memory_arena_shrinkage=cpu`，
  实验性）；`OPTIC_ORT_INTRA` 可调；`OPTIC_ORT_ARENA=off` 仍是低内存档位。
- 协议布局测试覆盖 ops 1..=12（13/255 拒绝）；`--status --json` 增加 `gaze` 对象。
- `package.ps1` / `install.ps1` 同时构建/安装 `opticbus.dll` 与 `include/opticbus.h`。

### Tests

- `cargo test --workspace` **192 通过**（client 11、core 76 + PnP 1、ffi 2、gaze-calibrate 8、
  host lib 75 + bin 4、demo 5、protocol layout 4、audit 6）；clippy `-D warnings` 0；
  `scripts/check.sh` 全绿。
- 新增覆盖：自适应眨眼基线/阈值、`ClickAnchorGate`、`QueryGazeStats`、锚点新鲜度与落盘
  节奏、`LID_CLOSED` 合并、旧标定键回退、无脸降频、主显示器矩形/虚拟桌面、C ABI 空句柄。

### 实景 / 离线验证

- 实景 `--sla 120`（测试时房间昏暗，摄像头自动曝光降到 7.5 fps，帧平均亮度 28.9–29.8，
  0/120 有效；旧 v1.1.11 二进制同条件同样 7.5 fps / 0 有效，确认非本版回归）：
  工作集 41.6 MB / 私有 26.4 MB / 19–20 线程，crop 109–112 / p99 366–407 µs，e2e 737–765 /
  p99 3160–3278 µs，PASS；USB 选择性暂停提示正常打印；`capture` 行显示 valid 0 / invalid 120 /
  detect 46 / landmark 0 / gaps>50ms 119。新 `--status --json` 实测输出
  `"gaze":{"anchors":0,"residual_uv":null}`。
- ORT 暗帧 A/B：默认 41.6 / 26.4 MB / 20 线程；`OPTIC_ORT_INTRA=2` **41.3 / 26.1 MB / 18 线程**；
  `=3` 41.6 / 26.3 / 19；`OPTIC_ORT_SHRINK=1` 41.8 / 26.5 / 20（无收益）；`OPTIC_ORT_ARENA=off`
  **37.0 / 22.6 MB**、detect-only e2e p99 7.4 ms。默认仍为 shared arena + 4 intra。
- 眨眼自适应离线回放：`check_blinkv5.log` 276 样本，固定与自适应均 131/131 门控（自适应多
  1 帧误门控）；把开度整体放大 1.15× 模拟高开度用户时，固定漏检 32/131，自适应漏检 5/131。
- 离线注视特征评估：`base8 + wx²,wy²,wx·wy` 在 `calib_lm11 -> verify_lm6` 上 LOTO 样本
  14.9%→13.8%、跨会话 11.5%→9.2%、最差目标 24.8%→12.8%、区域 9/9；`verify_lm4` 跨会话
  23.9%→16.9%、区域 3/9→9/9；但需要 11 特征 OGCL v7 与重新标定，本轮未改模型格式，列为下一候选。
- **未能在本轮实景验证**：眨眼门控/点击锚点/有脸延迟（测试时摄像头画面昏暗、无人脸，见
  VERIFICATION 第 17 章）；以离线轨迹回放、单元测试、宿主/标定 selftest 覆盖。

## v1.1.11 — 2026-12-31

### Added

- **眨眼/闭眼门控**：`optic-core::vision` 新增 `eye_openness`（16 点眼轮廓的旋转不变
  眼裂开度比）与 `eye_aspect_ratio`（标准 EAR），`blink_gated` 采用实测阈值
  （`BLINK_EAR_CLOSED = 0.20`、`BLINK_EAR_PARTIAL = 0.27`、`BLINK_SCORE_PARTIAL = 0.22`、
  `BLINK_SCORE_CLOSED = 0.55`）。`pipeline.rs` 在虹膜检测前计算开度，`< 0.20` 时跳过经典虹膜
  并用眼角中心填充 blendshape 输入；blendshape 算出后若门控命中则丢弃 gaze/eye_raw（`gaze_confidence = 0`、
  `gaze_raw_rad = (0,0)`、`gaze_screen_uv = (0.5,0.5)`、滤波器复位），头姿与 blendshapes 保留。
  **标定/验证/锚点现在要求 `gaze_confidence >= CALIB_MIN_CONFIDENCE`**（不再回退到人脸置信度），
  闭眼帧不会被采进标定样本；`optic-gaze-calibrate` 轨迹新增 `gconf / blink / ear / ear2`。
- **原生格式枚举 `--camera-formats`**：`camera_mf::enumerate_formats` 通过
  `IMFSourceReader::GetNativeMediaType` 列出摄像头原生 subtype / 尺寸 / 帧率 / 帧率范围；
  实测本机 35 个原生格式最高 **30 fps**（1280×720 MJPG/NV12 30 fps，640×480 等 30/15 fps，
  YUY2 1280×720 仅 8 fps），不存在原生 60 fps 模式。
- **`OPTIC_MF_DISABLE_CONVERTERS=1`**：AVP 关闭时设置 `MF_READWRITE_DISABLE_CONVERTERS`，
  实测可正常打开（v1.1.8 在 AVP 开启时失败），但内存/延迟无收益（42.3–42.4 MB、e2e 2503.8/4071 µs
  vs 默认 2504.8/4036 µs），作为诊断开关保留，不作默认。
- **点击流在线漂移锚点**：协议新增 `ControlOp::SubmitGazeAnchor = 11`（复用 `target_uv` /
  `frame_timestamp_us`，冻结结构体布局不变，未知 op 12/255 拒绝）；`optic-client` 增加
  `submit_gaze_anchor`（`OpticClient` / `LeaseGuard`）；`GazeCalibrationSession::submit_anchor`
  累计最多 64 个锚点，达到 8 个后用 `DriftCorrection::fit_robust`（Theil-Sen 中位斜率/截距 +
  内点最小二乘，容忍误点击）刷新并持久化漂移；宿主 `--selftest` 增加 8 锚点真实管道往返。
- **虹膜估计离线扩展**：`iris_vertical_eval.py` 新增 3 种椭圆/Starburst 径向边缘拟合估计器；
  `iris_landmark_eval.py` 评估 MediaPipe Iris 71 点 ONNX（64×64 眼块输入）；结果均劣于现有
  暗区质心，未改生产代码（详见 VERIFICATION 第 16 章）。

### Changed

- 标定样本与验证样本要求真实注视置信度（闭眼/降级帧不计入）；标定程序 UI 在门控时不再显示
  中心准星，验证采样会等待下一帧有效注视。
- 测试 178 → **182**：新增 `eye_openness_and_blink_gate`、`drift_robust_fit_ignores_outlier_anchors`、
  `online_anchor_updates_drift_robustly_and_persists`、`mf_disable_converters_env_parsing`；
  宿主 `--selftest` 增加在线锚点刷新与清除断言。

### Verification (offline + live, user present, 2026-12-31)

- **原生格式枚举**（`--camera-formats`）：35 个原生格式，最高 30 fps（无原生 60 fps）。
- **最终 `--sla 120`**：120/120 有效，工作集 42.2–42.3 MB / 私有 26.5–26.6 MB / 20 线程，
  crop 均值 92.8 / p99 366 µs，e2e 均值 **2438.4** / p50 2305 / p99 **3742** / max 6517 µs，
  interval 33314.0 µs（30.0 fps），verdict PASS。
- **眨眼门控实景**（`--check` 轨迹，276 帧）：门控命中 **131 帧**（`gconf = 0`），全部
  `valid = 1`、`raw = (0,0)`、`uv = (0.5,0.5)`、头姿非零；门控区间 534–783 ms、3842–6028 ms、
  7846–10845 ms、15182–17693 ms，睁眼段 `gconf = 1`。阈值在另一条轨迹上复核：闭眼段 101/101
  命中、睁眼段 174 帧仅 1 帧误触。
- **`OPTIC_MF_DISABLE_CONVERTERS=1`**：工作集 42.3–42.4 MB / 私有 26.6–26.7 MB，e2e 2503.8 /
  p99 4071 µs，30.0 fps，PASS（与默认无差异）。
- **ORT arena A/B**（AVP 关）：默认共享 arena 42.2–42.4 MB / 26.5–26.7 MB、e2e 2504.8/4036 µs；
  `OPTIC_ORT_ARENA=off` **38.0–38.5 MB / 22.6–22.9 MB**、e2e 3221.8/8027 µs（PASS 但更慢）；
  `=per` 45.6–45.7 MB / 37.1 MB、e2e 2483.4/3826 µs。默认仍为共享 arena；`off` 作为低内存
  选项（38.5 MB，p99 8 ms）。
- **在线锚点离线仿真**（`verify_redo1.log`）：基线 11.3% / 6/9；加合成漂移 12.0% / 6/9；
  9 锚点 + 2 误点击的 3 次稳健拟合 10.6–10.8% / 7–9 命中；留一目标 11.9%。
- **椭圆/Starburst 离线**：LOTO r1 28.1–28.6% / 47.7–48.9% 3/9、r2 14.9–15.9% / 32.4–33.1%
  7/9、跨会话 24.4–27.0% / 38.5–42.1% 3/9，均劣于暗区质心（13.8% / 9.9%）；否决。
- **MediaPipe Iris 71 点 ONNX 离线**（`iris_landmark_barracuda.onnx`，2,645,189 B）：LOTO r1
  27.9% / 58.4% 4/9、r2 14.5% / 29.0% 8/9、跨会话 29.7% / 48.0% 3/9、30.3% / 55.6% 3/9；
  单眼延迟 2.648 ms 均值 / p99 3.217 ms（双眼约 5.30 ms/帧，超 4 ms HeadEye 预算），模型 2.65 MB
  且需额外 ORT 会话，超出 0.8 MB 余量；否决。
- **BlazeGaze 调研**：WebEyeTrack 仅提供 Keras 3（`blazegaze_mpiifacegaze.keras` 912 KB）与
  TF.js 权重（624 KB），无 ONNX；本机无 TensorFlow/Keras/tf2onnx；且需要 3D 头姿管线与设备端
  few-shot 个人化；本轮未能离线评估，记录为后续候选。
- **USB selective suspend**：当前电源计划 AC/DC 均为启用（0x1），可能是浸泡偶发采集停顿的原因；
  未自动修改系统电源设置，建议需要时手动关闭。FrameServer 全局注册表开关未改动。
- **浸泡（3600 帧，默认 AVP 关，最终二进制）**：3582/3600 有效（99.50%）、464 检测帧 / 3136 关键点帧，crop 均值 119.2 / p99 449 / max 936 µs，e2e 均值 **2544.9** / p50 2359 / p99 **4129** / max 7411 µs，interval 均值 33332.0 µs（30.0 fps），verdict PASS；内存峰值 **42.8 MB 工作集 / 28.2 MB 私有 / 20 线程**（漂移 42.4→42.6 / 26.8→27.0），125.3 s 完成
- **离线**：`cargo test --workspace` **182 通过**（client 9、core 74 + PnP 1、gaze-calibrate 8、
  host lib 72 + bin 3、demo 5、protocol layout 4、audit 6）；clippy `-D warnings` 0；
  `bash scripts/check.sh` 全绿。

## v1.1.10 — 2026-12-31

### Added

- **漂移校正跨重启持久化**：`gaze_calib` 新增 `drift.bin`（与 `calibration.bin` 同目录），
  46 B 记录（magic `OGDR`、version u16=1、设备 key u64、标定指纹 u32、drift x/y 各 2 个 f32、
  保存时间 u64、CRC32）；TTL 1800 s（30 分钟），标定指纹不匹配 / 过期 / 非有限 / 增益越界
  （[0.5, 2.5]）自动忽略；`reload()` 恢复未过期漂移，`commit()` / `clear()` / `clear_drift()`
  删除文件，`commit_drift()` 写入文件；`OPTIC_DRIFT_PERSIST=0|off|false|disable` 关闭持久化
  （纯内存旧行为）。`calib_fingerprint` 对 `OGCL` 载荷（不含自身 CRC）取 CRC32，避免整段哈希
  恒为 0x2144df1c；时间戳用 Win32 `GetSystemTimeAsFileTime`（保持静态审计零禁用符号）。
- **托盘标定菜单**：右键菜单新增 `重新标定（9 点）`（启动 `optic-gaze-calibrate.exe`）、
  `漂移校正（5 点）`（`--drift`）、`清除漂移校正`（`--drift-clear`），分隔线后保留
  `显示状态` / `退出 OpticBus`；`calibrate_exe_path()` 定位宿主同级标定程序，
  `launch_calibrate` 启动子进程，`calibrate_args_for` 映射命令号（单元测试覆盖）。
- **相机采集路径**：`OPTIC_MF_AVP` 控制 Media Foundation 高级视频处理（AVP），默认**关闭**
  并在打开失败时自动回退开启；`OPTIC_MF_SUBTYPE=nv12|yuy2|mjpg` 可只尝试指定设备子类型
  （诊断 / 强制原生格式）；新增 `mf_avp_env_parsing` 与 `mf_subtype_env_filtering` 测试。
  宿主 `--selftest` 增加 `drift.bin` 在 `CommitGazeDrift` 后存在、`ClearGazeDrift` 后删除的断言；
  标定程序漂移成功提示改为 "Drift correction saved (kept up to 30 min across restarts)"。

### Changed

- **默认关闭 AVP：工作集首次低于 45 MB**。同一台机器 `--sla 120` 对照：AVP 开
  50.6–50.7 MB 工作集 / 32.0–32.1 MB 私有 / 23–25 线程 / 67 模块 / e2e 3154.2 / 5029 µs；
  AVP 关 **42.2–42.3 MB 工作集 / 26.5–26.6 MB 私有 / 19 线程 / 58 模块** / e2e 3087.6 / 4947 µs。
  关闭后少加载 9 个模块（D3D10Warp 5.97 MB、d3d11 2.49 MB、msvproc 1.62 MB、dxgi 1.32 MB、
  uxtheme 0.70 MB、directxdatabasehelper 0.39 MB、powrprof 0.39 MB、dxcore 0.30 MB、UMPDC
  0.09 MB，合计 13.25 MB 映像）。实测发现：AVP 开启时读回的 60 fps 是视频处理器把传感器
  30 fps **每帧复制一份**得到的（180 帧中 90 帧与前一帧逐字节相同，时间戳均匀 16.67 ms）；
  AVP 关闭时 30 fps 每帧都是新的（逐帧亮度差 ~3.6，无重复帧）。NV12 / YUY2 / 手动曝光
  均不改变该结论（MJPG 无 AVP 时解码不可用，协商 @30 且 0 有效帧）。因此默认关闭 AVP：
  真实信息率不变（30 个唯一帧/秒），工作集 42 MB、CPU 约减半、e2e 更好；
  `OPTIC_MF_AVP=1|on|true` 可强制旧行为（60 fps 时间戳 + 重复帧），`OPTIC_MF_AVP=0|off|false`
  强制关闭（关闭失败不回退）。`--sla` 的 interval 行如实报告 30.0 fps。
- **经典虹膜中心估计离线评估**：在 2×108 帧标注标定数据上比较 14 种估计器（暗区质心基线、
  行带 0.35–0.65 / 0.40–0.70 / 0.42–0.58 / 0.44–0.56 / 0.40–0.60 / 0.38–0.62、暗像素比例
  8/16/20、列 35–65、Daugman 梯度环带 2.5–6.5 / 2–5 / 3–7 / 4–9、x-暗/y-梯度混合、
  grad_hy_42_58），以 ≥1.0 s 稳定帧（每轮 32 帧）评估：基线 `dark` 最好或并列
  （LOTO r1 13.8%/27.6% 7/9、LOTO r2 9.9%/13.9% 9/9、r1→r2 16.2%/27.5% 8/9、r2→r1
  30.5%/42.2% 3/9），梯度类显著更差（15–78%）；不做稳定过滤（每轮 90 帧）时所有估计器退化
  到 15–45%（标签含早期未稳定帧噪声）。结论：保留现有经典暗区质心，不改代码。
- 测试 174 → **178**：新增 `gaze_calib` 漂移持久化往返/过期/指纹不匹配（1）、`tray` 标定命令
  映射（1）、`camera_mf` AVP 环境解析（1）与子类型过滤（1）；宿主 `--selftest` 增加漂移文件
  存在/删除断言；`soak.ps1` 注释说明 30 fps 下 10800 帧约 6 分钟。

### Verification (offline + live, user present, 2026-12-31)

- **AVP A/B（`--sla 120`，同一台相机/房间）**：AVP 开 50.6–50.7 MB 工作集 / 32.0–32.1 MB 私有 /
  23–25 线程 / 67 模块，e2e 均值 3154.2 / p50 2953 / p99 5029 / max 14115 µs，interval 均值
  16510 µs（60.6 fps 时间戳，含重复帧）；AVP 关 42.2–42.3 MB / 26.5–26.6 MB / 19 线程 / 58 模块，
  e2e 均值 3087.6 / p50 2951 / p99 4947 / max 7834 µs，interval 均值 33321 µs（30.0 fps）。
  切换默认关闭后复测：120/120 有效，crop 均值 114.9 / p99 415 µs，e2e 均值 **2849.4** /
  p50 2733 / p99 **4741** / max 6075 µs，interval 33306 µs（30.0 fps），verdict PASS。
- **重复帧验证**（180 帧逐帧亮度差）：AVP 开时间戳 p10/p50/p90 均为 16667 µs，90/179 帧与
  前一帧逐字节相同（差值 <0.05），其余 89 帧差值 ≥5；AVP 关 30 fps（间隔 p50 32011 µs），
  0/179 帧重复（差值 ~3.6）。确认传感器原生 30 个唯一帧/秒，AVP 只是复制帧凑 60 fps。
- **子类型/曝光探测**（`--sla 60`）：AVP 关 + NV12 30.1 fps、YUY2 30.0 fps、MJPG 协商 @30 且
  0 有效帧（无 AVP 解码不可用）；手动曝光 `-6` 下 AVP 关 NV12/YUY2 仍 30.0 fps、AVP 开 NV12
  60.7 fps；排除曝光与格式因素。
- **漂移持久化 + 托盘实景**（用户在场）：提交 `--drift` 后 `drift.bin` 出现（46 B）；
  重启宿主后 `--status --json` 报 `gaze_calibrated + gaze_drift_active`，轨迹 flags `0x18,0x38`；
  托盘窗口存在；`CMD_DRIFT` 成功拉起 `optic-gaze-calibrate.exe` 窗口；`CMD_DRIFT_CLEAR`
  后 `drift.bin` 由存在变不存在；测试后无残留进程。测试结束已清除漂移（当前 `drift.bin` 不存在）。
- **浸泡（10800 帧）**：浸泡（`soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass`）：400.9 s，**10768/10800 有效（99.70%）**，interval 均值 36685.8 / p50 32058 / p99 80019 / max 101879 µs（27.3 fps effective，30 唯一帧/秒 + 偶发采集停顿），crop 均值 89.2 / p99 348 µs，e2e 均值 **2377.6** / p50 2241 / p99 **3938** / max 21022 µs，verdict PASS；内存峰值 **44.2 MB 工作集 / 28.5 MB 私有 / 20 线程**（漂移 42.7→43.0 / 27.0→27.2 MB）——工作集与私有内存均低于 45 MB 预算，工作集余量 0.8 MB。
- 最终二进制复测 `--sla 120`：120/120 有效，crop 均值 96.0 / p99 347 µs，e2e 均值 **2404.2** / p50 2259 / p99 **3751** / max 7273 µs，interval 33679.9 µs（29.7 fps），verdict PASS。
- **打包 / 安装修复**：`scripts/package.ps1` 同时构建并打包 `optic-gaze-calibrate.exe` 与 `optic-parallax-demo.exe`（托盘标定菜单需要同级标定程序；zip 28 个文件、21.6 MB）；`scripts/install.ps1` 支持从解压后的 zip 目录安装（回退查找同级 exe）并安装标定/演示程序；从解压 zip 实测 `install ok`（安装目录含 3 个 exe）。
- **离线**：`cargo test --workspace` **178 通过**（client 9、core 72 + PnP 1、gaze-calibrate 8、
  host lib 70 + bin 3、demo 5、protocol layout 4、audit 6）；clippy `-D warnings` 0；
  `bash scripts/check.sh` 全绿。

## v1.1.9 — 2026-12-31

### Added

- **会话漂移校正（stretch-translate）**：`optic-core::geometry` 新增 `DriftCorrection`（逐轴
  伸缩 + 平移，4 参数）与 `GazeMapping`（基础标定未限幅预测 → 漂移校正 → 限幅到 [0,1]）。
  拟合要求 ≥5 个置信有限样本、每轴预测跨度 ≥0.25、增益在 [0.5, 2.5]，否则返回
  `DriftError::{TooFewSamples,Degenerate,GainOutOfRange,NoCalibration}`。漂移只存在宿主内存中，
  **不改写已存标定**，新标定 / 清除标定 / 清除漂移 / 切换设备键时复位。
- **控制协议**：`ControlOp::CommitGazeDrift = 9`、`ControlOp::ClearGazeDrift = 10`（冻结结构体
  布局不变，`PROTOCOL_VERSION` 仍为 1）；状态标志 `GAZE_DRIFT_ACTIVE = 1<<4`、
  `GAZE_POSE_OFFSET = 1<<5`（实时头姿/眼距与标定参考姿态偏差超阈值：yaw 3° / pitch 2.5° /
  roll 4° / 眼距 12%）。`optic-client` 增加 `commit_gaze_drift` / `clear_gaze_drift`
  （`OpticClient` 与 `LeaseGuard`）。
- **标定存储 v3**：每条记录在 `OGCL` 前附带 16 B 元数据（标定参考头姿 `[yaw,pitch,roll]` +
  眼距 mm，提交时由置信样本的参考姿态求均值）；仍能读取 v2 文件（无元数据，标定保留）；非有限
  元数据 / 负眼距视为损坏。
- **标定采集升级（`optic-gaze-calibrate`）**：`Flow` 参数化目标网格与每点样本数；
  默认 9 点（3×3 ×6 = 54 样本）不变，新增 `--dense`（15 点 5×3 ×6 = 90 样本）、
  `--drift`（5 点角点+中心 ×6 = 30 样本，提交后走 `CommitGazeDrift`）、`--drift-clear`
  （无界面清除会话漂移）；`MAX_SAMPLES` 64 → 128。窗口实时显示距离引导（人脸宽度 px 目标
  240–310、眼距 mm）、头姿偏差（±8° 引导）以及 `gaze_drift_active` / `gaze_pose_offset` 警告；
  40 ms 轨迹追加 `face_px / eye_z / flags`。
- 测试 166 → **174**：`geometry` 漂移拟合/拒绝/映射 3 项、`calibration_store` 元数据往返与 v2
  兼容 2 项、`gaze_calib` 参考姿态与漂移提交/复位 2 项、协议 op/标志解码 1 项、`gaze-calibrate`
  网格与自定义目标 1 项；宿主 `--selftest` 增加漂移提交/清除往返。

### Verification (offline + live, user present, 2026-12-31)

- **实景漂移校正 A/B（用户在场）**：
  - 9 点新标定（54 样本 `COMMIT ok`）后 `--drift` 5 点（30 样本 `DRIFT COMMIT ok`，状态标志
    `gaze_calibrated + gaze_drift_active + gaze_pose_offset`，e2e 2.86 ms）→ 同会话 `--verify`
    **9/9 区域、均值 14.0% / 最大 19.8%**。
  - 15 点 `--dense` 新标定（90 样本 `COMMIT ok`）单独 `--verify` 仅 **4/9、22.3% / 34.9%**
    （底排水平信号弱 + 较长采集期间头姿漂移）；随后同会话 `--drift` → `--verify` 恢复到
    **9/9、均值 8.5% / 最大 23.9%**。说明 5 点漂移校正能救回对齐较差的标定；`--dense` 作为可选
    实验模式保留，默认仍为 9 点。
- **头姿归一化 / 特征离线实验（C）**：用现有标定/验证 dump（4 组标定 × 6 组验证）运行
  `eval_gaze.py --adopt-check`：二次/交互项、纯注视、注视+眼睑、注视+眼睑+眉、分轴特征集、
  显式 yaw/pitch 头姿项、k=0（无头姿补偿）全部被采纳规则否决（基线 `base8` 是唯一 0 配对变差的
  候选）；k 扫描 0–1 与 λ 扫描 1e-6–1 显示 k=0.5 位于同姿态平坦最优区，跨姿态漂移改由 A 直接
  校正；3D 旋转归一化 / roll 补偿 / 头姿线性项在日志级离线对照中也未稳定胜出。保留 `base8`
  （`OGCL` v6、k=0.5、λ=1e-3）。
- **外观模型离线评估（D）**：唯一体积可考虑的 MobileGaze MobileOne S0（4.97 MB ONNX，输入
  448×448 RGB）在 2×108 帧标注标定数据上测试 1.0 / 1.3 / 1.6 / 2.0 / 2.5 裁剪比例：目标均值误差
  **32–50%**、区域命中 **0–3/9**（几何法 8–14%、8–9/9），单次推理 **6.4–6.5 ms**，会话创建
  +13.8 MB 工作集（30 次推理后 +36.7 MB）——精度、延迟、内存三项均不达标，否决；L2CS-Net 现有
  ONNX 权重为 95.5 MB fp16（ResNet-50），无法放入 45 MB 预算，亦否决。

## v1.1.8 — 2026-12-31

### Changed

- **ORT 1.22.1 极简构建 `onnxruntime.dll`（3,211,264 B，原 stock 12,416,032 B，−73%）**：源码
  `--minimal_build extended --include_ops_by_config`（只编 6 个模型用到的算子，含
  `com.microsoft` FusedConv/FusedGemm 与 `com.microsoft.nchwc` 布局算子）+ 补回上游 v1.22.1 缺失的
  `cmake/external/onnx_minimal.cmake`（issue #25796）。构建方法记录在 `models/README.md`。
- **ORT 格式模型**：用 ORT 1.22.1 `convert_onnx_models_to_ort --optimization_style Fixed
  --target_platform amd64 --enable_type_reduction` 生成 6 个 `models/*.ort`；`models::model_path`
  优先解析 `<stem>.ort`，缺失回退 `<stem>.onnx`（stock DLL 仍可用）。`--check-models` 显示实际解析
  到的文件名；`--target_platform amd64` 必需，否则漏掉 NCHWc 融合导致 Conv 模型慢 3–7 倍。
- **共享环境 CPU arena（默认）**：`ort_backend` 在环境上注册一个共享 CPU arena（`CreateArenaCfg`
  `arena_extend_strategy=kSameAsRequested` + `CreateCpuMemoryInfo` + `CreateAndRegisterAllocator`），
  三个会话共用；`OPTIC_ORT_ARENA=per|session|separate` 回每会话独立 arena，`off|0|false|disable`
  关闭 arena（最低内存但 p99 变差）。新增解析/路径单元测试 2 项（测试 164 → **166**）。
- `scripts/package.ps1` / `install.ps1` 自动打包/安装 `models/*.ort`；`.gitignore` 忽略
  `models/*.ort`。README 环境变量与 `models/README.md` 同步。

### Verification (offline + live, user present, 2026-12-31)

- 离线回放 `exp_auto.nv12` 600 帧 ×2 交替：极简 DLL + `.ort` + 共享 arena 峰值 **30.9 MB 工作集 /
  23.4 MB 私有**、e2e 均值 2.59–2.67 ms / p99 4.67–5.07 ms；per-session 34.1 / 33.8 MB、
  2.52–2.55 ms / 4.62 ms；arena off 28.2–31.9 / 22.1–25.1 MB、3.07–3.37 ms / 8.8–9.7 ms；
  stock DLL + `.onnx` 对照 50.1–50.4 / 44.2–45.2 MB、2.46–2.47 ms / 4.3–4.5 ms。遥测一致
  （`gaze_rad [-0.150, 0.017]`、`euler [5.6, -5.1, -5.8]`、`blendshape_max 0.575`）。
- `--probe-models 60`：YuNet 1.40 ms、FaceMesh 192 1.48 ms、blendshape 0.71 ms、palm 4.31 ms、
  hand 1.31 ms（与 stock 1.34–1.39 / 1.42–1.45 / 0.71–0.72 / 4.28–4.39 / 1.34–1.39 持平）。
- 实景（用户在场）`--frames 180` 180/180 有效；`--sla 120` e2e 均值 **2858 µs** / p50 2755 /
  p99 **4929 µs** PASS（`OPTIC_ORT_ARENA=per` 对照 2693 / 2586 / 4560）；**3 分钟浸泡** 185.6 s、
  **10799/10800 有效（99.99%）**、60.0 fps、crop 100.5 µs、e2e 均值 **2690 µs** / p50 2612 /
  p99 **4549 µs** / max 9612 µs PASS；**内存峰值 51.3 MB 工作集 / 32.9 MB 私有**（稳定
  51.0→51.2 / 32.5→32.7，29 线程；v1.1.7 为 68.3 / 54.6 MB）。私有内存已低于 45 MB 预算；
  工作集（RSS）仍高约 6 MB。`OPTIC_ORT_ARENA=off` 浸泡峰值 54.4 / 36.2 MB、e2e 2959 µs /
  p99 8184 µs（不作默认）。
- 同轮 `--verify`（旧标定）6/9、22.2%；stock DLL + `.onnx` 同条件对照 7/9、16.6%，属坐姿/标定
  漂移，非极简构建回归（离线回放逐位一致）。故意眨眼降级实景测试仍未做。
- 采集侧尝试：`MF_READWRITE_DISABLE_CONVERTERS=1` 导致开相机 `0x80070057`，已回退；
  `MF_SOURCE_READER_DISABLE_DXVA=1` 内存/延迟无收益，已回退。

## v1.1.7 — 2026-12-31

### Changed

- **HeadEye 默认地标模型换成 `face_mesh_192.onnx`（468 点，192×192 NCHW RGB）+ 经典 CV 虹膜**：
  `optic-core::vision::decode_face_mesh_192`、`iris_centre_from_luma`（16 点眼轮廓裁剪 96×96
  双线性亮度网格，12 分位暗区质心 + 对比度门限）、`fill_synthetic_iris`（按 478 模型顺序写
  中心 + 右/上/左/下四点环，供几何与 blendshape MLP 使用）。`OPTIC_FACE_MODEL=v2` 可回退到
  `face_landmarker_v2.onnx`（478 点）。`models.rs` 新增 `FACE_MESH_192` 常量、`head_eye_table(mesh192)`
  与默认选择；`pixel.rs` 新增 `TensorSpec::face_mesh_192()` 与 `FrameRef::luma_at`。
- 眨眼 / 低对比时（虹膜检测失败）不再整帧丢弃：保留 468 轮廓的 PnP 头姿与 blendshape（虹膜槽用
  眼角中点回退），只是不输出视线（`gaze_confidence = 0`）。
- `--check-models` 同时列出 `face_mesh_192.onnx`（默认 active）与 `face_landmarker_v2.onnx`
  （optional fallback, `OPTIC_FACE_MODEL=v2`）；`scripts/package.ps1` / `scripts/install.ps1` /
  CI 安装冒烟测试的模型清单加入 `face_mesh_192.onnx`。
- 测试 161 → **164**（`mesh192` 解码、合成暗盘虹膜检测、head/eye 表切换）。

### Verification (live, user present, 2026-12-31)

- `--frames 180`：180/180 有效，`conf 1.000`，crop 119.4 µs。
- `--sla 120`：120/120 有效，crop 124.3 µs，**e2e 均值 3117.8 µs / p50 2973 µs / p99 7400 µs**，
  60.4 fps，PASS（同轮 v2 为 7891 / 7772 / 12055 µs）。
- 9 点标定（54 样本 `COMMIT ok`）+ 同轮 `--verify`：**region hits 9/9、平均 7.4% / 最大 12.8%**
  （此前最好 8/9、10.8% / 18.4%；v1.1.6 v2 标定 8/9、13.4% / 25.6%）。活动标定已切换为 mesh192 这份；
  v2 标定备份在 `~/.capy/work/calibration_v116_r1.bin`（切回 v2 需重新标定或恢复备份）。
- **3 分钟浸泡**（10800 帧）：185.6 s、**10798/10800 有效（99.98%）**、60.0 fps；crop 114.4 µs（PASS）；
  **e2e 均值 3070.6 µs / p50 2965 µs / p99 5296 µs**（v1.1.6 为 6178.9 / 5915 / 10172 µs）、max 9243 µs，
  PASS；内存峰值 **68.3 MB 工作集 / 54.6 MB 私有**（v1.1.6 为 75.2 / 64.7 MB），稳定在 54.2 / 53.3 MB。
- 离线：`--probe-models 60` 下 `face_mesh_192.onnx` **1.54 ms**（v2 4.88 ms）；回放 200 帧 HeadEye
  **2.98 ms** 均值（v2 6.21 ms）；24 帧睁眼图 + 57 帧视线扫视中经典虹膜与 478 模型虹膜残差 1.1–1.3 px、
  运动范围与相位相关 0.99–1.00；108×2 帧 9 点仿真 LOTO 13.8% / 7/9、跨轮 16.2% / 8/9（v2 10.7% / 8/9、18.4% / 5/9）。
- 未测：故意眨眼/极暗环境下的降级路径、YUY2-only 相机、合盖 / 显示器身份哈希。

## v1.1.6 — 2026-12-31

### Added

- `optic-host::sched`（`crates/optic-host/src/sched.rs`，`main()` 第一行调用）：Windows 调度加固——
  关 EcoQoS（`SetProcessInformation(ProcessPowerThrottling)`）、进程 `ABOVE_NORMAL_PRIORITY_CLASS`、
  主线程 `THREAD_PRIORITY_HIGHEST` + MMCSS `Games`/`AVRT_PRIORITY_HIGH`、`timeBeginPeriod(1)`、
  进程默认 CPU 集与当前线程绑到混合核的最高 `EfficiencyClass`（`GetSystemCpuSetInformation`；
  本机 i9-14900HX：class 1 = 逻辑 0–15 = 8 个带 SMT 的 P 核，class 0 = 逻辑 16–31 = 16 个 E 核）。
  `OPTIC_SCHED=off|normal|high`（默认 `high`）、`OPTIC_SCHED_STEPS=prio,threadprio,mmcss,cpus`
  分步 A/B、`OPTIC_SCHED_LOG=1` 把生效项打到 stderr；`SchedGuard` drop 时还原 MMCSS 与定时器。
  新增 2 项测试（模式解析、报告格式）。
- `crates/optic-core/src/engine.rs`：`Engine::session_mut`（rc.10 的 `Session::run` 需要 `&mut self`）。

### Changed

- `ort` / `ort-sys` `=2.0.0-rc.9` → `=2.0.0-rc.10`（ONNX Runtime 1.22.x；配套 `onnxruntime.dll`
  1.22.25，来自 NuGet `microsoft.ml.onnxruntime` 1.22.1）。`ort_backend.rs` 适配 rc.10 API：
  `TensorRef::from_array_view((shape, input))` 替代 `Tensor::from_array`（不复制输入）、
  `ort::inputs!` 直接使用返回值、`try_extract_tensor`、`ValueType::Tensor { shape, .. }`、
  `Session::run(&mut self)`；`pipeline.rs` 改用 `run_image_on(&mut self.engine, ..)` 拆分借用。
- `ort_backend.rs` 会话加 `.with_prepacking(false)`。
- `optic-host --check-models`：DLL 版本匹配判断改为 `ort 2.0.0-rc.10` / 1.22.x
  （本机实测 1.22.25 → `matches ort 2.0.0-rc.10`）。
- `Cargo.toml`：`windows` 特性增加 `Win32_Media`、`Win32_System_SystemInformation`（`timeBeginPeriod`、
  `GetSystemCpuSetInformation`）。

### Verification (offline, no camera)

- `cargo clippy --workspace --all-targets -- -D warnings` 0 警告；`cargo test --workspace` **161 项通过**
  （159 → 161）；`bash scripts/check.sh` 全绿。
- 探测（`--probe-models 60`，v1.1.5 与 v1.1.6 交错三次中位数）：YuNet 1.97 → 1.65 ms、Face Landmarker
  5.32 → 5.14 ms、blendshape 0.81 → 0.86 ms、palm 5.13 → 5.06 ms、hand 1.64 → 1.55 ms。
- 回放（`--nv12 exp_auto.nv12 1280 720 200`，交错 A/B，中位数）：空闲 p50 7.36 → **7.07 ms**、
  p99 12.21 → **11.13 ms**；12 进程 CPU 负载下 p50 13.73 → **11.13 ms**、p99 20.92 → **16.22 ms**；
  `OPTIC_SCHED=off` 的新二进制与 v1.1.5 持平（7.37 / 11.92、13.85 / 21.09），说明增益主要来自调度加固。
  第二组独立复测同向（空闲 p99 10.56 → 8.72；负载 p50 14.07 → 11.11、p99 20.56 → 17.51）。
- 回放遥测与 v1.1.5 在所有原始字段一致（`conf`、`eye_raw_mm`、`euler_deg`、`gaze_rad`、`uv`、
  `blendshape_max`；HeadEye / Guard / Hand 三种模态）；`eye_filtered_mm` 的 0.1 mm 差异同一二进制
  两次运行也会出现（回放喂墙钟时间戳给一欧元滤波）。
- 内存：200 帧 HeadEye 回放峰值工作集 58.2 → 59.9 MB、私有 60.5 → 59.4 MB（噪声内，45 MB 预算不变）。
- 文档：`VERIFICATION.md` 第 10 章、`OPTIMIZATION.md` P0-5、`models/README.md`、`AGENT_GUARDRAILS.md`、
  `README.md`、`RELEASE_NOTES.md`；工作区 `OpticBus-硬预算攻关调研报告.md` 追加实验结论。
### Verification (live, user present, 2026-12-31)

- 实景相机（USB2.0 HD UVC WebCam，1280×720@60 NV12 自动曝光，默认 `OPTIC_SCHED=high`）：
  `--frames 180` 180/180 有效（conf 1.000，crop 294.8 µs）；`--sla 120` 120/120 有效、crop 316.7 µs、
  e2e 均值 7.89 ms / p50 7.77 ms / p99 12.06 ms、60.3 fps、**PASS**；`--sla 60 --modality guard`
  60/60 有效、e2e 均值 0.14 ms / p99 4.41 ms、**PASS**；手部实景 `--frames 180 --modality hand` 两次：
  左手 140 检测 / 40 关键点帧、42/180 有效、`right 0 conf 0.979 score 0.282`；右手 54 检测 / 126 关键点帧、
  131/180 有效、`right 1 conf 0.995 score 0.948`，左右手方向均正确。
- **3 分钟实景浸泡**（`soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass`）：185.6 s、10800 帧、
  **10800/10800 有效（100%）**、60.0 fps；crop 均值 178.7 µs（p99 511 µs）PASS；e2e 均值 **6.18 ms** /
  p50 5.92 ms / **p99 10.17 ms**（< 14 ms，**PASS**；v1.1.5 同项 p99 15.6 ms FAIL）、max 16.25 ms；
  内存 max 工作集 75.2 MB / 私有 64.7 MB、漂移 74.7 → 75.1 / 63.5 → 63.3 MB（持平）、31 线程。
- **新标定 + 同轮 `--verify`**（9 点、戴眼镜）：54 样本 `COMMIT ok`，新标定落盘（旧 v1.1.5 标定备份在
  `~/.capy/work/calibration_v115.bin`）；同轮 `--verify` **region hits 8/9、平均 13.4% / 最大 25.6%**
  （唯一失手为左上 t0，垂直偏 +0.249；其余 8 点全部命中，垂直仍是物理短板）。两次运行前后
  `--status --json` 均为 `{"running":true,"modality":"Idle",...}` 退出码 0，进程清理干净（`processes left: 0`）。
- 第二轮标定（同日）：54 样本 `COMMIT ok`，同轮 `--verify` **7/9 区域、13.2% / 27.1%**（底行 v=0.90 塌到 0.65–0.68，垂直偏 −0.22..−0.25）。离线跨会话矩阵（`eval_gaze.py --matrix-calib/--matrix-verify`）：r1 标定对 r1/r2 两轮 verify 都是 **8/9**（14.0% / 13.6%），r2 标定对 r1 verify 掉到 4/9（33.1%），v1.1.5 旧标定对两轮是 2/9 与 7/9。**活动标定已恢复为 r1**（`calibration_v116_r1.bin`，sha256 `7f993e10…`；r2 备份 `calibration_v116_r2.bin`，v1.1.5 备份 `calibration_v115.bin`）。
- 未测（沿用 v1.1.5）：YUY2-only 相机（设备协商 NV12）、合盖 / 显示器身份哈希。

## v1.1.5 — 2026-12-31

### Verification (live, user present)

- **3 分钟实景浸泡**（`scripts/soak.ps1 -Frames 10800`，v1.1.4 release 宿主）：185.7 s、10800 帧、
  10794 帧有效遥测（99.9%）、60.0 fps、无崩溃；crop 均值 221.1 µs（PASS）；e2e 均值 7.49 ms（PASS）、
  p99 15.6 ms（> 14 ms 预算）→ 门禁 FAIL（负载敏感，与第二轮同结论）；内存 15–165 s 73.5–74.0 MB 持平，
  180 s 采样点 75.7 MB（+1.7 MB 阶跃，与第二轮峰值同量级）。
- **`--verify` 区域命中**：用之前存的 run 11 标定 → `region hits 6/9`、23.9% / 47.9%（跨会话漂移；离线
  用同一份标定预测今天的 dump 为 23.7% / 4/9，与实机一致）；重新标定（54 样本、`COMMIT ok`）后同轮
  `--verify` → **`region hits 8/9`、平均 10.8% / 最大 18.4%**（仅左中 t3 v=0.325 擦边 1/3 边界；离线复核
  11.4% / 8/9）。新标定已落盘并生效。
- **`--status --json` 对运行中宿主**：`{"running":true,"modality":"Idle",...,"telemetry":null}`，退出码 0。
- 文档：`VERIFICATION.md` 新增第 9 章（实景验证），§5f 增补第三轮同轮配对（LOTO 8.5% / 9/9，跨轮 11.4% / 8/9）。
- 未测：YUY2-only 实景相机（本机相机协商 NV12，`--yuy2` 回放代替）。

## v1.1.4 — 2026-12-31

### Added

- `scripts/soak.ps1 -Replay <nv12> [-Width W -Height H]`：离线浸泡模式（不打开相机），对同一原始 NV12 帧跑
  `Frames` 次完整管线（裁剪 / 模型 / 几何 / 标定 / 发布），按 `-IntervalSec` 采样工作集/私有字节/线程写入 CSV；
  漂移基线取 2 s 之后的首个采样（模型启动不计为泄漏）；`-RequirePass` 在缺少 `process: ... over N frames`
  摘要时退出码 2。实测 `-Frames 800 -IntervalSec 1`：5.1 s、mean 5528 µs / p50 5436 / p99 8148 / max 12217，
  工作集 53.5 → 53.6 MB、私有 53.9 → 53.9 MB、7 线程、`replay verdict: DONE`、退出码 0。
- Linux CI 增加 `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p optic-protocol -p optic-core -p opticbus-audit`。

### Verification

- 非测试代码 `unwrap/expect/panic!` 审计（28 处）：分配失败、固定 8 字节切片、互斥锁毒化、50 次重试循环的
  `expect`、`u64` 排序、前置 `is_none()` 判空，其余均为基准/测试；生产路径不再有对外部输入的 `unwrap`。
- `--probe-models 20`（v1.1.3 release）：YuNet 1.78 / 2.20 ms（Guard / HeadEye）、Face Landmarker 4.65 ms、
  blendshapes 0.67 ms、palm 4.74 ms、hand 1.38 ms；`--check-models` 5 个模型齐全、`onnxruntime.dll` 1.20.24。
- 见 `VERIFICATION.md` §8.11。

## v1.1.3 — 2026-12-31

### Added

- `scripts/eval_gaze.py --selftest`（仅 numpy，无需模型/dump）：`region_of` 9 目标 + 边界/越界/非有限输入、
  岭回归 `fit`/`predict` 还原已知线性映射 + 特征限幅 + [0,1] 输出限幅、`target_region_hits` /
  `per_target_hits` 的 6/9 与 9/9 用例；Linux CI 建 venv 装 numpy 并运行它（此前只做语法检查）。

### Changed

- 文档：README 目录树与仓库实际结构对齐（脚本、基准、计划文件、发布说明）；`AGENT_KICKOFF.md` 增加第三轮状态
  一节（各文档位置、实测数字、测试数 159）。

### Verification

- `python scripts/eval_gaze.py --selftest` 输出 `eval_gaze selftest ok: ...`；`cargo test --workspace` 159 项通过；
  `cargo clippy --workspace --all-targets -- -D warnings` 退出 0。

## v1.1.2 — 2026-12-31

### Added

- `scripts/eval_gaze.py --adopt-check`：在跨会话矩阵上对每个候选特征集套用 `AGENT_GUARDRAILS` 采纳规则
  （LOTO 至少 2 轮更好且 8 对跨会话无一更差），输出 better/worse 计数、最差增量、区域命中与判定。
  实测全部候选 reject（base8 保持：LOTO 区域 32/36、跨轮 59/72；最接近的 nohead k=0 仍有 2/8 对更差）。
- 4 项测试（155 → 159）：`gaze_calib` 重启保留已提交标定并清空采样、非有限视线/头姿与越界目标被拒、
  `set_key` 按设备键切换已存标定、无存储路径时 `commit` 只留在内存；`pipeline::camera_model` 使用内置相机偏移
  （面板顶边下 85 mm）且 1280×720@78° 时 fx ≈ 790 px。

### Verification

- 空闲托盘宿主（不打开相机）实测 `--status --json`：`{"running":true,"modality":"Idle","lease_id":0,"pipe_status":0,
  "mailbox_modality":"Idle","protocol":1,"flags":[],"fps":0.00,"telemetry":null}`，退出码 0，`ConvertFrom-Json` 解析通过；
  同一宿主经 `WM_COMMAND 2` 退出码 0，无残留进程。见 `VERIFICATION.md` §8.9。
- `cargo test --workspace` 159 项通过；`cargo clippy --workspace --all-targets -- -D warnings` 退出 0。

## v1.1.1 — 2026-12-31

### Changed

- PnP `solve_head_pose` 的 LM 相对代价改善阈值 1e-9 → 1e-5：5 组真实地标夹具的平均迭代数 8.4 → 6.2、
  残差评估 77 → 52，与参考实现的最大角度差保持 0.052°；NV12/YUY2 回放输出逐位不变。
  `geometry_pipeline` 基准：每帧几何阶段 2.34 → 2.0 µs 均值 / 2.1 µs p99，最坏情况（PnP 被拒走 2D 回退）
  9.1 → 5.2 µs。

### Added

- `scripts/eval_gaze.py --matrix-calib ... --matrix-verify ...`：跨会话矩阵（每个标定 × 每个 verify dump 的
  目标均值/最差误差与 3×3 区域命中），并打印采纳规则摘要（全 9 命中 / ≥ 8/9 命中的配对数、最差配对）。
  实测 8 对：全 9 命中 5 对、≥ 8/9 命中 6 对，最差 calib_lm8 → verify_lm4（23.0% / 40.5%，3/9 区域）。
- CI：Windows 任务校验 `--status --json` 无宿主时退出码 1 且解析为 `{"running":false}`、标定 selftest 输出含
  `region_hits=9/9`；Linux 基准步骤同时跑 `pixel_pipeline` 与 `geometry_pipeline`（几何预算断言进 CI）。

### Verification

- `cargo test --workspace` 155 项通过；`cargo clippy --workspace --all-targets -- -D warnings` 退出 0。
- `cargo bench -p optic-core --bench geometry_pipeline`：每帧几何阶段 2.0 µs 均值 / 2.1 µs p99（预算 20 µs，PASS）。
- 离线回放浸泡 `--nv12 ... 4000` 帧（release + 真实模型）：22.7 s、5.7 ms/帧、p99 8.3 ms、工作集
  53.4 → 53.6 MB、私有 54.8 → 55.0 MB，4000/4000 帧有效。见 `VERIFICATION.md` §8.7。

## v1.1.0 — 2026-12-31

第三个 15 小时计划的发布版，汇总 v0.1.30–v0.1.34 的全部内容；发布说明（交付内容、实测数据、已知限制、
校验方法）见 `RELEASE_NOTES.md`，第三轮验证记录见 `VERIFICATION.md` §2b、§5f、§8。

### Highlights

- **YUY2 相机端到端**（v0.1.30）：`FrameRef` 统一 NV12/YUY2，宿主管线与采集循环不再丢弃 YUY2 帧，
  `--yuy2` 离线回放，`FRAME_SLACK` 16 → 32（YUY2 AVX2 行尾余量）。回放对照：同一帧 NV12 / YUY2 的
  置信度均为 1.000，欧拉角差 ≤ 0.2°、屏幕 uv 差 ≤ 0.004。
- **clippy 清零并进 CI**（v0.1.31）：`--workspace --all-targets -- -D warnings` 0 警告（原 28）。
- **边界与随机化加固**（v0.1.32）：五个解码器拒绝/清洗 NaN/Inf，一欧元滤波不被非有限输入污染，
  管道服务端随停止标志断开；新增 12 项测试（标定字节 fuzz 与单字节变异、退化地标、畸形张量、
  模态切换序列、ROI 接力过期、管道/租约错误路径）。
- **几何管线基准**（v0.1.33）：`benches/geometry_pipeline.rs`，每帧几何阶段 2.34 µs 均值 / 2.4 µs p99
  （预算 20 µs，基准内断言），PnP 主导；修正 LM 收敛判据空分支；最坏情况 9.1 µs。
- **产品面**（v0.1.34）：`optic-host --status --json`、`optic-gaze-calibrate --verify` 3×3 区域命中统计、
  `scripts/eval_gaze.py` 区域命中列（实测 calib11→verify6：9/9）、`TelemetryReader::wait_for_frame`。

### Verification

- `cargo test --workspace` 155 项通过；`cargo clippy --workspace --all-targets -- -D warnings` 退出 0；
  `bash scripts/check.sh` 全部通过；`cargo bench -p optic-core` 两个基准通过（含几何预算断言）。
- `scripts/package.ps1` 生成 `dist/OpticBus-v1.1.0.zip` 与 `.sha256`。
- 等用户在场的 `[live]` 项（3 分钟浸泡、带区域统计的 `--verify`、运行中宿主的 `--status --json`、
  YUY2-only 实景相机）见工作区 `OpticBus-第三个15小时自主工作计划.md` 轨道 7。

## v0.1.34 — 2026-12-31

### Added

- `optic-host --status --json`：与 `--status` 同一次采样，输出单行 JSON（手写，无 serde）供脚本与托盘读取：
  `{"running":true,"modality":"HeadEye","lease_id":7,"pipe_status":0,"mailbox_modality":"HeadEye","protocol":1,"flags":["gaze_calibrated"],"fps":59.83,"telemetry":{"faces":1,"face_valid":1,"face_conf":0.980,"gaze_uv":[0.478,0.526],"e2e_ms":5.630,"hands":2,"intruder":0,"frame_ts_us":123456}}`；
  未运行 → `{"running":false}`（退出码 1），管道错误 → `{"running":false,"error":"..."}`；非有限浮点写作 0.0。
- `optic-gaze-calibrate --verify` 区域级命中统计：`region_of`（行主序 3×3）与 `summarize_verify`；每个目标的
  `VERIFY` 行带 `region=w->g hit=0/1`，新增 `VERIFY summary points=9 region_hits=h/9 mean_err=.. max_err=..`，
  完成消息为 `Verify: 9 points, region hits h/9 (3x3), mean error X% of screen, max Y%`；`--selftest` 输出 `region_hits=9/9`。
- `scripts/eval_gaze.py` 区域命中率：LOTO、跨轮、候选特征集、k 扫描、λ 扫描每行追加 `region hits h/9`，
  跨轮每目标行追加 `region w->g hit/miss`。已有实测（calib_lm11 → verify_lm6，9 目标）：LOTO 区域 9/9，
  跨轮区域 9/9（样本 11.5% / 目标均值 9.8% / 最差 24.8% 屏幕）。
- `TelemetryReader::wait_for_frame(timeout)`：阻塞等待比上一次返回更新的帧（2 ms 轮询，超时 `None`）。

### Verification

- 新增 6 项测试（149 → 155）：host 二进制 3 项 JSON 格式/转义，gaze-calibrate 2 项区域统计，
  optic-client 1 项 `wait_for_frame`；`cargo test --workspace` 155 项通过，`cargo clippy --workspace --all-targets -- -D warnings`
  退出 0，`bash scripts/check.sh` 全部通过；`optic-host --status --json` 无宿主时输出 `{"running":false}`、退出码 1。

## v0.1.33 — 2026-12-31

### Added

- `crates/optic-core/benches/geometry_pipeline.rs`（`harness = false`，无 criterion）：纯计算几何链路基准
  —— PnP 头姿、`head_euler_deg`、`gaze_angles`、`world_gaze_rad`、`GazeCalibration::predict`、一欧元滤波与通道组、
  `RoiTracker::next_action`、`Engine::set_modality`、合成每帧合计与最坏情况；断言每帧合计 p99 < 20 µs。
  实测：PnP 1.3 µs、每帧合计 2.34 µs 均值 / 2.4 µs p99、最坏情况（PnP 被拒 → 2D 回退）9.1 µs。
  数字记入 `VERIFICATION.md` §2b 与 `README.md` 性能基准。

### Fixed

- `solve_head_pose` 的 LM 收敛判据：`if rel < 1e-9 { // converged }` 原本是空分支，收敛后仍会继续迭代到
  迭代上限；现在真正退出循环。

### Verification

- `cargo bench -p optic-core --bench geometry_pipeline` 退出 0（预算断言 PASS）；`cargo test --workspace` 149 项通过；
  `cargo clippy --workspace --all-targets -- -D warnings` 退出 0。

## v0.1.32 — 2026-12-31

### Fixed

- 模型输出解码对畸形张量（空输出、过短、NaN/Inf）做拒绝或清洗，NaN 不再进入遥测与后续拟合：
  - `decode_yunet`：非有限 score 跳过；非有限框 / 关键点跳过；
  - `decode_face_landmarker`：非有限关键点或 presence → `None`，非有限 aux → 0；
  - `decode_blendshapes`：非有限值归零（此前 `clamp` 会保留 NaN）；
  - `decode_palm`：非有限 score 或 18 维回归量 → 跳过该 anchor；
  - `decode_hand_landmarker`：非有限关键点 / 世界坐标 / 置信度 / 左右手 → `None`。
- `OneEuroFilter::filter`：非有限输入直接返回上一个滤波值（无历史时 0.0），不污染内部状态。
- 管道服务端 `handle_client` 接收停止标志：宿主开始停止后，已连接客户端在下一次循环退出并被断开，停止中的宿主不再继续服务请求。

### Added

- 12 项边界与随机化测试（总数 137 → 149）：
  - geometry：`calibration_from_bytes_fuzz_and_single_byte_mutations_never_panic`（9 种长度 × 8 组随机字节全部拒绝；有效记录每个单字节变异全部拒绝；固定 CRC 的 NaN 权重 → `non-finite weight`；倒置范围 → `inverted range`）、`calibration_fit_survives_non_finite_and_degenerate_samples`、`head_pose_and_gaze_reject_or_survive_degenerate_landmarks`；
  - vision：`decoders_reject_or_sanitize_malformed_outputs`；
  - filter：`non_finite_samples_do_not_poison_the_filter`、`extreme_steps_stay_finite_and_reset_restarts_cleanly`；
  - engine：`rapid_modality_switches_never_leave_two_sessions`、`roi_relay_expires_after_thirty_frames_and_forces_redetect`、`switching_modality_mid_track_resets_the_frame_counter`；
  - optic-client：`connecting_to_a_missing_pipe_fails_cleanly`、`calls_after_the_host_stops_fail_without_panicking`、`double_release_and_stale_lease_ids_are_rejected`。

### Verification

- `cargo test --workspace` 149 项通过；`cargo clippy --workspace --all-targets -- -D warnings` 退出 0；`bash scripts/check.sh` 全部通过。

## v0.1.31 — 2026-12-31

### Changed

- clippy 清零：`cargo clippy --workspace --all-targets -- -D warnings` 无警告（原 28 条）。
  - `RoiTracker::next` → `next_action`（避免与 `Iterator::next` 混淆）；
  - `yuv_to_rgb` 用 `f32::clamp`；`write_rgb` / `nv12_sample` / `yuy2_sample` 标注 `too_many_arguments`；
  - `solve6` / `solve_ridge` 标注 `needless_range_loop`（高斯-约当显式下标更清晰）；
  - 校验函数用 `is_multiple_of(2)`；`ort_backend` 去掉多余的 `Ok(..?)`；
  - 测试里 `repeat().take()` → `vec![0xA5u8; extra]`、下标循环改迭代器；`optic-gaze-calibrate` 合并重复 `if` 分支。
- CI：Linux job 加 `cargo clippy -p optic-protocol -p optic-core -p opticbus-audit --all-targets -- -D warnings`，
  Windows job 加 `cargo clippy --workspace --all-targets -- -D warnings`。

### Verification

- `cargo clippy --workspace --all-targets -- -D warnings` 退出码 0；`cargo test --workspace` 137 项通过。

## v0.1.30 — 2026-12-31

### Fixed

- **YUY2 相机端到端**：宿主此前只在 `captured.format == FrameFormat::Nv12` 时喂管线，YUY2-only 的 UVC 相机
  （`camera_mf` 协商顺序 NV12 → YUY2 → MJPG）会一直发布空遥测，第二轮做的 YUY2 AVX2 内核也没被宿主用到。
  - `optic-core::pixel::FrameRef { Nv12 | Yuy2 }` + `crop_affine()` / `width()` / `height()`，统一两种像素格式。
  - `optic-host::pipeline` 全链路（检测 / 关键点 / 手部 / ROI）改收 `&FrameRef`。
  - `main.rs`：`--frames` / `--sla` / 托盘循环通过 `captured_frame()` 接受 NV12 与 YUY2（长度校验不过才丢帧）；
    `camera_mf::FRAME_SLACK` 16 → 32（YUY2 AVX2 需要 24 B 行尾余量，16 B 会静默回退标量）。
  - 新增离线回放 `--yuy2 PATH W H [N] [--modality head|guard|hand]`（与 `--nv12` 对称，不碰相机）；回放缓冲带
    与采集缓冲相同的尾部余量，两种格式都走 AVX2 内核。

### Added

- 测试 `nv12_and_yuy2_crops_match_for_vertically_constant_chroma`：同一帧的两种打包在列方向色度恒定时逐位一致
  （说明：NV12 是 4:2:0 半高色度、YUY2 是 4:2:2 全高色度，真实帧垂直色度不同时两者按各自网格插值，差异在 0.1° 量级）。

### Verification

- `exp_auto.nv12`（1280×720 含人脸）转成 `exp_auto.yuy2` 后离线回放 6 帧，对比同一帧两种格式的遥测：
  NV12 `conf 1.000 eye_raw [36.2, 27.4, 383.5] euler [5.4, -7.5, -5.5] gaze [-0.037, -0.063] uv [0.478, 0.526] bs_max 0.732`；
  YUY2 `conf 1.000 eye_raw [36.4, 27.1, 384.8] euler [5.3, -7.6, -5.5] gaze [-0.033, -0.062] uv [0.477, 0.524] bs_max 0.731`
  （差异来自 4:2:0 与 4:2:2 的垂直色度网格，属预期）；`--yuy2 ... --modality guard` 检出人脸并置 `intruder_alert=1`；
  `--modality hand` 正常跑完（画面无手，hand_valid 0）。
- `cargo test --workspace` 137 项通过。

## v1.0.0 — 2026-12-30

首个正式版，汇总 v0.1.0–v0.1.29 的全部内容；发布说明（交付内容、实测数据、已知限制、校验方法）见
`RELEASE_NOTES.md`。第二轮 15 小时计划的 8 条轨道中，轨道 1（量化）以负面结果关闭、轨道 2–7 全部落地
（v0.1.24–v0.1.29），轨道 8 的 `[live]` 项（新构建 3 分钟浸泡复测）等用户在场时执行。

## v0.1.29 — 2026-12-30

### Added

- README：mermaid 数据流架构图（相机 → AVX2 裁剪 → ORT → 解码 → 几何/滤波/校准 → Seqlock → 客户端，
  以及控制管道 → 租约仲裁 → 引擎、`calibration_store` 双向）；客户端 SDK 章节（6 行可运行示例 +
  API 表：连接/查询/租约/心跳/释放/标定四步/遥测读取）+ `VisionTelemetry` 字段清单 + 状态字与 flags 说明。
- `models/README.md`：int8 量化变体说明（已评估未采纳：动态 9.2–23.4 ms、静态 QDQ 10.5–13.1 ms vs fp32 3.73 ms，
  产物不入库）。
- `AGENT_KICKOFF.md`：第二轮 15 小时（轨道 1–8）状态表。
- `OPTIMIZATION.md`：整理 P0-1b（YUY2 内核）与 P0-2b（量化负面结果）章节，去掉重复标题。

### Verification

- 文档改动，无代码变化；`cargo test --workspace` 136 项通过，`scripts/check.sh` 全绿。

## v0.1.28 — 2026-12-30

### Added

- `scripts/package.ps1`：发布打包。读 `CHANGELOG.md` 最新版本号（或 `-Version`），`cargo build --release -p optic-host`
  → `cargo test --workspace` + `cargo test -p opticbus-audit`（PE 门禁）+ `optic-host --selftest`（`-SkipTests`
  可跳过）→ 组装 `dist/OpticBus-v<ver>/`：`optic-host.exe`、`onnxruntime.dll`、5 个模型 + `models/README.md`、
  `scripts/{install.ps1,uninstall.ps1,soak.ps1,check.sh,eval_gaze.py}`、`README/CHANGELOG/VERIFICATION/OPTIMIZATION/LICENSE`
  → `Compress-Archive` 生成 zip 并写 `<zip>.sha256`（`<hash>  <name>.zip`）。缺模型或 DLL 时提前报错；
  `-OutDir`、`-NoZip` 可调。纯 ASCII，cargo 不在 PATH 时自动找 `%USERPROFILE%\.cargo\bin\cargo.exe`。
- CI（`.github/workflows/ci.yml`）：
  - Linux 任务新增 `eval_gaze.py` 语法检查（`ast.parse`）；
  - Windows 任务新增 `--status` 无宿主退出码 1 检查、`optic-parallax-demo --selftest` 与
    `optic-gaze-calibrate --selftest`、`scripts/install.ps1 -Dest $env:TEMP\optic-install -NoShortcut`
    冒烟（用桩 DLL/模型文件，校验安装后的文件并清理临时目录）。

### Verification

- `scripts/package.ps1 -SkipTests`：18 个文件 / 26.2 MB → `dist/OpticBus-v0.1.27.zip` 12.9 MB，
  sha256 `82676fd8…a850` 与重新 `Get-FileHash` 一致；zip 条目列表核对（exe、dll、5 模型、5 脚本、5 文档）。
- 安装冒烟在本地真实资产上跑通（`install ok` + 安装后 `--check-models`/`--selftest` 通过）。
- `.github/workflows/ci.yml` 通过 YAML 解析（core 7 步 / windows 11 步）。

## v0.1.27 — 2026-12-30

### Added

- `optic-host --status`：向正在运行的宿主发 `QueryStatus` 并读共享内存，打印一行状态（模态、租约号、
  mailbox 协议版本与标志位 yielded/lid_closed/camera_recovering/gaze_calibrated），再打印遥测摘要
  （0.5 s 采样的 fps、faces/hands/intruder、主脸 valid/conf/gaze uv/e2e、帧时间戳）；宿主未运行时输出
  `optic-host: not running (no control pipe ...)` 并退出码 1。
- `optic-parallax-demo --region`：3×3 注视区域网格模式，用 `gaze_screen_uv` 高亮当前格；`RegionTracker`
  带 6 帧驻留滞回（换格需连续 6 帧映射到同一格，丢帧清空驻留但保留当前格），边界不抖动；无有效人脸时
  显示“no gaze yet; calibrate first”。`--selftest` 增加区域映射（角/中心/越界钳制/NaN）与滞回断言，
  单测 +2（demo 3 → 5）。窗口已在真实桌面截图确认渲染。
- `crates/optic-client/examples/minimal_client.rs`：最小接入示例（连接 → `query_status` → `acquire(HeadEye)`
  → `TelemetryReader::latest()` 读 5 帧并打印 → `heartbeat` → `release`），无宿主时打印明确提示并退出码 1。

### Verification

- `optic-host --status`：无宿主 → `not running` 退出码 1；宿主托盘模式运行中 → 打印 `running | modality Idle |
  lease none | pipe status 0 | mailbox modality Idle protocol v1 flags []` 与 `telemetry: no frame published yet`。
- `optic-parallax-demo --selftest`：`region 0/4/8=0/4/8`；`cargo test -p optic-parallax-demo` 5 项通过；
  `--region` 窗口截图确认 3×3 网格与状态行。
- `cargo run -p optic-client --example minimal_client` 编译通过；无宿主时打印 `no optic-host control pipe ...` 退出码 1。

## v0.1.26 — 2026-12-30

### Added

- `scripts/eval_gaze.py`：离线注视模型评估工具。从 `optic-gaze-calibrate` 的 dump
  （`OPTIC_CALIB_LANDMARKS` 关键点 + 可选 `OPTIC_CALIB_LOG` trace）复算宿主同款特征——虹膜偏移注视角
  （`backproject_eyes` + `gaze_angles`）、16 点 PnP 头姿（`solve_head_pose` / `head_euler_deg` + 2D 回退）、
  `models/face_blendshapes.onnx` 的 blendshape 标定特征、`world = raw + k*radians(head)`、8 特征列归一化
  岭回归（特征限幅 + 输出限幅）——输出留一目标 CV、跨轮误差（标定 dump 拟合 → 验证 dump 预测）、
  特征集候选 / k 扫描 / λ 扫描，并能与 trace 的 `SAMPLE raw/head` 交叉校验。

### Verification

- 忠实度：4 份标定 dump 上 Python 复算的 `raw` 与宿主 trace 相差 ≤ 0.004°、`head` ≤ 0.10°；第 11 轮
  标定拟合 → 验证 dump 预测得到 9.8% 目标均值 / 24.8% 最差，对应实景 `--verify` 的 9.9% / 23.1%。
- 第 7/8/9/11 轮 LOTO（k=0.5、λ=1e-3）：样本/目标均值/最差 = 12.5/11.1/20.0、19.2/17.7/35.1、
  10.1/8.4/22.0、14.9/14.2/21.1；跨轮 9→4 为 11.7/10.3/19.7，11→6 为 11.5/9.8/24.8。
- 候选实验（二次项 world_x²/world_y²/world_x·world_y、u/v 分轴特征集、gaze+lids、+yaw/pitch、k=0、
  λ=1e-2）在 4 轮 LOTO 与 8 组跨轮配对（calib 7/8/9/11 → verify 4/6）上都不满足"两轮以上一致改善且
  不劣化"：分轴在 8 组里只赢 3 组，二次项 LOTO 好但跨轮更差，k=0 赢 6/8 组但只差约 1% 且 LOTO 不变，
  λ=1e-2 在 3 轮 LOTO 更差。**不采纳任何改动**，模型保持 base8 / k=0.5 / λ=1e-3（OGCL v6 不变）。
  数据记入 VERIFICATION 5f。

## v0.1.25 — 2026-12-30

### Fixed

- `ipc_pipe`：管道消息现在先读进只含原始字段的 `RawRequest` 再校验（`decode_request`），不再把对端字节
  直接当 `ControlRequest` 读——此前一个 `op` 或 `modality` 越界的畸形消息会构造出非法枚举判别值（UB）。
  非法 magic/op/modality 返回 `INVALID_REQUEST` 响应；截断或零长度消息回一条 `INVALID_REQUEST` 后断开；
  超长消息（`ERROR_MORE_DATA`）直接断开客户端。新增 `ControlOp::from_u8`（`optic-protocol`）。
- `calibration_store`：`from_bytes` 用 `checked_mul` 计算条目长度（超大 count 不会溢出），重复键按
  `insert` 语义折叠为最后一条。

### Added

- `scripts/soak.ps1` 入库：跑 `optic-host --sla N`，按 `-IntervalSec` 采样工作集/私有内存/线程数写 CSV
  （`t_s,ws_mb,priv_mb,threads`），结束时打印最大内存、首末漂移、SLA 报告尾部与 verdict；
  `-Modality`、`-KeepHost`、`-RequirePass`（FAIL → 退出码 2）。纯 ASCII，已用桩程序验证采样/漂移/verdict/退出码。
- 鲁棒性测试 12 个（`cargo test -p optic-host` 45 → 57）：
  - `ipc_pipe`：`malformed_wire_requests_decode_to_none_and_never_lease`（错 magic/未知 op/越界 modality、
    恶意字段 u64::MAX/NaN/Inf/sample_index 255 全部被拒且不产生租约）、
    `pipe_survives_truncated_oversized_and_garbage_messages`（真实管道上截断 5 字节、零长度、超长、
    全零、未知 op、越界 modality 各一次，之后正常客户端仍能拿到并释放租约）、
    `concurrent_clients_churn_leases_without_corrupting_state`（6 客户端 × 80 轮抢占/心跳/查询/释放，
    结束后 Idle 且租约表为空）。
  - `lease`：同优先级他人持有为 `Busy` 且不打扰持有者、1000 轮 acquire/release 抖动（租约号严格递增、
    重复释放/过期心跳安全失败）、三客户端竞争（Guard→HeadEye→Hand 抢占链，被抢占租约不恢复，过期后
    Guard 可接管）、进程退出与过期互不干扰且幂等（恰好等于超时不回收，超过 1 µs 才回收）。
  - `calibration_store`：任意前缀截断与追加字节都被拒、坏 magic/版本（0/1/旧/新/u16::MAX）/CRC 翻转/
    超大 count 的错误分类、内层 OGCL magic/版本/特征数字段损坏报 `Calib`、重复键折叠、原子写
    （无 `.bin.tmp` 残留、覆盖写、残留 tmp 不影响读取、目录/空文件报错）。

### Verification

- `cargo test --workspace` 全绿（optic-host 57 个测试）；`scripts/check.sh` 全绿。

## v0.1.24 — 2026-12-30

### Added

- `optic-core::pixel::crop_affine_yuy2_avx2`：YUY2（`[Y0, U, Y1, V]`，UVC 相机在不出 NV12 时的回退格式）
  的 AVX2 8 像素裁剪内核，与 NV12 内核同结构（16 字节窗口 + `vpshufb` + i32 双线性 + f32 BT.601，
  NCHW/NHWC 与 RGB/BGR 都支持），与 `crop_affine_yuy2_scalar` 逐位一致。运行时分派条件：AVX2 可用、
  `spec.width >= 8`、`0 <= m[0] <= 2.666`（定点 174_762）、末行之后 24 字节余量；其余走标量。
  - 亮度用第二个窗口（右移 4 像素，`dx > 3` 混合）把下采样上限从 2.0 提到 2.666，覆盖 1280×720 →
    YuNet 512×288（2.5×）全帧裁剪。
  - 色度用两个窗口（`cx*4` 与 `(cx+2)*4`，`dc > 2` 混合）：窗口 B 只覆盖 `cx+2..cx+5` 对，而每条通道要
    取本对与下一对，`dc <= 4` 是硬上限——随机化测试在 `m[0] = 2.93` 时抓到 `dc = 5` 掩码字节回绕读到
    错误色度对，因此上限取 2.666 而不是 3.0。帧边钳制不需要额外守卫（`min`/`max` 单调，块内源跨度
    不会超过 `3 * m[0]`）。
- `benches/pixel_pipeline.rs`：新增 4 行 YUY2 AVX2 基准与 4 行紧切片标量回退基准。
- 测试：`yuy2_avx2_matches_scalar_bit_for_bit`（7 仿射 × 5 规格，直接调用内核）、
  `yuy2_avx2_matches_scalar_randomized`（4 种子 × 260 组随机帧/仿射/规格，含镜像、放大、2.666 下采样、
  边界钳制与标量回退）、`nv12_avx2_matches_scalar_randomized`（NV12 内核同样 4 × 260 组，下采样到 4.0×）。

### Verification

- `cargo test --workspace`：122 个测试全部通过（原 119 + 3 个新测试）。
- `cargo bench -p optic-core`（release，600 次迭代）：YUY2 AVX2 比标量回退快 2.8–3.3×——
  Face 170 µs（标量 501）、YuNet 337 µs（1096）、Palm 96 µs（266）、Hand 133 µs（377）；
  与 NV12 内核（148 / 295 / 81 / 117 µs）相差约 15% 以内。数据记入 README / VERIFICATION / OPTIMIZATION。

## v0.1.23 — 2026-12-30

### Verification

- 第 11 轮实景标定 + 验证（`HEAD_GAZE_GAIN = 0.5` 模型首次实景确认，用户正常看 9 个点）：
  标定 54 样本 `COMMIT ok`，离线残差 0.096、左右列头姿补偿注视差 +0.383 rad、上下排下降 −0.054 rad
  （三项都远离新门禁阈值）；离线留一目标 CV 样本 15.8% / 目标均值 14.7% / 最差 24.0%。
  `--verify` 实景：**平均误差 9.9%、最大 23.1%**（逐点：t0 +0.194/+0.005、t1 +0.018/−0.053、
  t2 −0.072/+0.054、t3 +0.073/−0.048、t4 +0.032/−0.031、t5 −0.022/−0.038、t6 +0.196/−0.122、
  t7 +0.130/+0.004、t8 +0.010/+0.014）。垂直误差降到 −0.12…+0.05，剩余误差主要是左列水平偏右。
- 这是四轮有效实景里最好的结果（13.7% / 19.9% / 16.6% / **9.9%**），与离线预测（k = 0.5 约 9.5%）吻合。

## v0.1.22 — 2026-12-30

### Added

- 标定拟合质量门禁（`GazeCalibration::fit`）：样本必须真的随目标移动，否则拒绝保存——
  `CalibError::Degenerate("horizontal")`（左右两列的头姿补偿注视差 < `CALIB_MIN_H_SEPARATION_RAD` = 0.08 rad）、
  `Degenerate("vertical")`（底排相对顶排的下降 < `CALIB_MIN_V_DROP_RAD` = 0.02 rad）、
  `PoorFit { rms }`（拟合残差 > `CALIB_MAX_RMS` = 0.22）。标定窗失败时把原因显示出来（例如
  “samples do not move with the horizontal targets - look at each dot”）。

### Verification

- 第 10 轮实景标定（用户未看目标点）：`COMMIT ok` 但数据无信号——54 个样本的虹膜水平角全在 −0.03…−0.07 rad
  （左右列差 −0.048 rad，正常 0.26–0.31 rad），离线最小二乘残差 0.384（正常 0.079–0.121），
  `--verify` 平均误差 49.6% / 最大 89.7%。新门禁会直接拒绝这次标定；该轮写入的坏标定已从
  `%LOCALAPPDATA%\OpticBus\calibration.bin` 删除。另发现个别帧的 `raw_face_landmarks` 全零（blendshape 输出 NaN），
  `fit` 的非有限值过滤已把它剔除。

### Tests

- 119 项通过（新增 `calibration_rejects_sessions_where_the_gaze_did_not_follow_the_grid`、
  `calibration_rejects_a_poor_fit_residual`；`linear_ground_truth` 的垂直符号改为物理方向）。

## v0.1.21 — 2026-12-30

### Added

- `scripts/install.ps1` / `scripts/uninstall.ps1`：把 `optic-host.exe`、`onnxruntime.dll` 与 5 个模型装到
  `%LOCALAPPDATA%\OpticBus\app`，建开始菜单快捷方式，`-Autostart` 可选注册 HKCU Run；安装后自动跑
  `--check-models` 与 `--selftest`。卸载脚本停进程、删 Run 项/快捷方式/安装目录，默认保留
  `calibration.bin`（`-All` 一并删除）。已在本机实测安装到 `%LOCALAPPDATA%\OpticBus\app`，模型目录与
  ORT 1.20.24 探测正常、selftest 通过；先在临时目录验证过卸载再安装。

### Changed

- `OGCL` 格式 v5 → v6（136 B 不变）：`HEAD_GAZE_GAIN` 改了世界注视特征的含义，旧 v5 标定记录按版本不符
  忽略，避免用 k = 1 拟合的权重配 k = 0.5 的特征。

## v0.1.20 — 2026-12-30

### Changed

- 依赖门禁从“扫描 `Cargo.lock` 全文”改为“检查正常依赖图”：`tests/audit_static.rs` 的
  `audit_normal_dependency_tree_has_no_forbidden_crates` 运行 `cargo tree -e normal --prefix none`
  （先 `--offline`，冷缓存时回退联网），黑名单不变；dev-only 依赖（例如测试用的 `serde_json`）
  不会再误触发门禁，而任何进入正常依赖图的禁用 crate 仍会失败。

## v0.1.19 — 2026-12-30

### Changed

- `ort_backend` 改为**共享全局线程池**：`ort::init().with_global_thread_pool(...)` 在进程内提交一次
  （intra = `OPTIC_ORT_INTRA`、inter = 1、spin = true），会话不再各开自己的线程池（ort 自动
  `DisablePerSessionThreads`）；另加 `session.use_env_allocators=1` 让会话复用环境分配器。

### Verification (real camera, `--frames 24` / `--sla 60`, 同一台机器)

| Metric | Before | After |
| --- | --- | --- |
| HeadEye peak threads | 32 | 24 |
| Guard peak threads | 24 | 25 |
| HeadEye peak WS / private | 74.3 / 65.2 MB | 73.1 / 62.4 MB |
| Guard peak WS / private | 56.0 / 37.7 MB | 56.0 / 39.0 MB |
| YuNet / Face Landmarker / blendshapes latency | 1.91 / 4.84 / 0.75 ms | 1.68 / 4.38 / 0.63 ms |
| palm / hand landmarker latency | 4.73 / 1.66 ms | 4.19 / 1.27 ms |
| HeadEye frame latency (landmark frame) | ~5.8 ms | ~5.2 ms |
| `--sla 60` (HeadEye) | e2e 7.2 ms mean / p99 11.2 ms | e2e 5.56 ms mean / p99 10.26 ms, 60/60 valid, PASS |

### Known limits

- The 45 MB memory sketch budget is **not reachable with ONNX Runtime CPU**: loading the models
  alone (`--probe-models 5`, no camera) peaks at 47.7 MB WS / 47.4 MB private, Guard with the live
  camera at 39.0 MB private, HeadEye at 62.4 MB private / 73.1 MB WS. ORT runtime + per-session
  CPU arenas dominate; the host itself is ~13 MB idle. Closing the gap needs dropping ORT (own
  kernels) or a smaller landmarker, both out of the current dependency budget.

## v0.1.18 — 2026-12-30

### Changed

- 头姿补偿系数改为 `HEAD_GAZE_GAIN = 0.5`（`world_gaze_rad = 眼内角 + 0.5 × 头姿`）。物理系数是 1（外加约
  16% 眼球平移视差），但 PnP yaw 本身有 1–2° 的轮间噪声：系数 1 在第 8 轮把 14.5% 降到 9.8%，在第 9 轮却把
  7.9% 抬到 13.6%；0.5 在两轮上分别是 ~11% 和 9.5%，是最小最大误差的折中。

### Verification (real camera, 9-point, glasses, run 9)

- 标定：`COMMIT ok`，54 样本，离线留一目标 CV 样本 9.8% / 目标均值 8.0% / 最差目标 22.3%（本轮标定质量是
  三轮里最好的）。
- 实景 `--verify`（v5 世界注视，k = 1）：**平均误差 16.6%、最大 32.4%**；水平误差 −0.03…−0.10（上一轮的
  +0.09…+0.21 偏移消失），垂直仍是主项：顶排 +0.13…+0.32（预测偏高）、中排 +0.10…+0.22、底排 −0.07…+0.07。
- 离线跨轮（同一批样本，含 blendshape 通道）：k = 0 / 0.3 / 0.5 / 0.7 / 0.85 / 1.0 → 平均误差
  7.9% / 8.4% / 9.5% / 11.2% / 12.4% / 13.6%（最差目标 21.5% / 17.9% / 17.8% / 20.6% / 22.7% / 24.7%）。
- 结论：普通 720p 摄像头戴眼镜，平均误差在 8–17% 之间随轮次波动，垂直是物理短板（虹膜垂直信号被眼睑跟随
  压扁，轮间幅度差 20–30%）；标定这条线到此收尾，k = 0.5 的实景验证留待以后顺手再测。

## v0.1.17 — 2026-12-30

### Fixed

- **标定改用世界注视**：`geometry::world_gaze_rad(gaze, head) = [gx + yaw, gy + pitch]`（眼内角 + 头姿，
  物理合成，无自由系数），特征改为 8 维 `[1, world_x, world_y, look_x, look_y, blink, squint, brow]`；
  `OGCL` v4 → v5（136 B：8 行权重 + RMS + 7 个特征上下限，去掉头姿范围）。
- 根因：v0.1.16 的 10 特征模型把头姿 yaw/pitch 当自由特征拟合，但稳定性门限让标定期间头几乎不动
  （实测 54 个样本 yaw 跨度仅 1.2°、pitch 1.8°），系数不可辨识（pitch 权重达 13.8/rad）；两次运行之间
  头姿差 2.5°（yaw +2.19° → −0.39°）时预测整体偏移 +0.2 uv。

### Verification (real camera, 9-point, glasses)

- v0.1.16 的 10 特征模型实景 `--verify`：**平均误差 19.9%、最大 30.6%**（比 v0.1.15 的 13.7% 更差），
  逐点水平偏移 +0.09…+0.21、垂直 +0.06…+0.22。标定本身 `COMMIT ok`（54 样本），离线留一目标 CV 也差
  （run 8：7 特征 20.3% / 10 特征 19.4%，对比 run 7 的 13.7% / 12.1%）——不是特征数问题。
- 诊断（离线，同一批样本）：run 8 标定期间头 yaw 均值 +2.19°（跨度 1.2°）、pitch +2.87°；验证期间
  yaw −0.39°、roll −3.03°（对比标定时 −1.13°）。头左转 2.58° 使虹膜相对眼眶右移 +0.035 rad（实测
  t0…t8 的 gx 平均 +0.034 rad），而模型把这段位移乘以拟合出的 yaw/pitch 权重。
- 修正验证（只用 `gx, gy` 两特征、不含 blendshape，跨轮 fit calib8 → predict verify3）：
  原始 `gx, gy` 平均误差 14.5%（水平误差 +0.05…+0.16）；世界注视 `gx + k·yaw`（k = 0.8 / 1.0 / 1.2）
  平均误差 **9.1% / 9.8% / 11.4%**，水平误差降到 ±0.05 以内。取 k = 1（物理系数）。
- 留一目标 CV（含 blink/squint/brow、无头姿项）：run 7 样本 12.8% / 目标均值 11.3% / 最差目标 20.7%；
  run 8 样本 19.0% / 目标均值 17.6% / 最差 34.9%。
- 实景 `--verify` 需再标定一轮确认（v5 格式旧标定忽略）。

### Tests

- 117 项通过（`world_gaze_cancels_head_turn_and_prediction_clamps_to_the_calibrated_range` 替换原头姿限幅测试；
  标定测试改为 8 特征 / 136 B）。

## v0.1.16 — 2026-12-30

### Changed

- 标定特征 7 → 10：`[1, 虹膜gx, 虹膜gy, look_x, look_y, blink, squint, brow, yaw, pitch]`。
  `vision::blendshape_calib_features` 在 `blendshape_gaze` 之外再合成 `blink = (eyeBlinkL+eyeBlinkR)/2`、
  `squint = (eyeSquintL+eyeSquintR)/2`、`brow = (browInnerUp+browOuterUpL+browOuterUpR)/3`。
  动机：垂直注视的虹膜信号被眼睑跟随压扁，而眼睑开合（blink/squint）与抬眉是独立的垂直通道。
- `CalibrationSample.blend_gaze` `[f32; 2]` → `[f32; 5]`；`OGCL` 记录 v3 → v4（168 B：10 行权重 +
  RMS + 7 个原始特征上下限 + 头姿 yaw/pitch 上下限），所有原始特征按标定范围限幅；
  `gaze_calib::submit` / `pipeline` 改取 5 维 blend 特征。旧 v3 记录按版本不符忽略，需重新标定。

### Verification (offline)

- 在 9 点标定存档（54 样本、真实关键点 + onnxruntime 跑 blendshape 模型）上做留一目标交叉验证
  （每个目标整组留出、按同一列归一化岭回归拟合、预测后再限幅）：
  - 7 特征：样本平均误差 13.7%、目标均值误差 11.5%、最差目标 24.7%、|dv| 11.4%
  - 10 特征（+blink/squint/brow）：样本 12.1%、目标均值 9.8%、最差目标 19.4%、|dv| 9.6%
  - 留一样本交叉验证：11.3% → 9.7%（|dv| 9.5% → 7.8%）
  - 仅加 blink 或仅加 blink+squint 基本无改善（14.3% / 13.6%）；眼睑开合（EAR）类关键点特征
    不如 blendshape 的 blink 通道（13.8–14.2%），未采用。
- 实景 `--verify` 需在重新标定后再跑一轮确认（v4 格式旧标定不可用）。
- 实景结果（见 v0.1.17）：10 特征 + 头姿项实测 19.9%，比 7 特征的 13.7% 更差，头姿项不可辨识是根因。

### Tests

- 117 项通过（新增 `calib_features_combine_look_lids_and_brows`；标定测试改为 10 特征 / 168 B）。

## v0.1.15 — 2026-12-30

### Added

- `apps/optic-gaze-calibrate`（新 workspace 成员）：全屏 9 点（3×3）注视标定窗。每点先 1.3 s 稳定期，然后必须头姿（PnP yaw/pitch）在 450 ms 内峰峰值 ≤1.5° 才采样，每 80 ms 提交一帧、每点 6 帧、共 54 个样本（`MAX_SAMPLES` 32 → 64）；2.5 s 未稳定则兜底采样，单点无样本只重试一次，不会卡死。`--verify` 只记录标定后的 `gaze_screen_uv` 与目标偏差并输出平均/最大误差百分比（不写标定），`--check` 只显示实时十字准星，`--selftest` 跑状态机；`OPTIC_CALIB_LOG` / `OPTIC_CALIB_LANDMARKS` 导出逐帧轨迹与 478 关键点。
- `optic-core::vision::blendshape_gaze`：用 blendshape 的 eyeLookIn/Out/Up/Down 通道合成 `[水平, 垂直]` 眼内注视代理，作为标定特征（戴眼镜时虹膜关键点抖动大，blendshape 回归更稳；离线验证其垂直通道与目标相关 0.81，虹膜垂直只有 0.25）。
- `optic-core::geometry::solve_head_pose` / `POSE_MODEL_MM`：6-DoF PnP 头姿（MediaPipe canonical_face_model 的 16 个 3D 点 + Levenberg-Marquardt，纯 Rust），`head_euler_deg` 改为优先 PnP、不可信时回退原 2D 启发式。真实 1280×720 关键点回归测试（`tests/pnp_fixtures.rs`）与独立 Python 实现差 < 0.5°。
- `optic-host::pipeline`：`gaze_screen_uv` 增加 One Euro 滤波（`OneEuroParams::GAZE_UV`，此前定义但未接入）。

### Changed

- 标定模型改为固定 7 特征 `[1, 虹膜gx, 虹膜gy, blendshape_x, blendshape_y, yaw, pitch]`（原来按样本数在 5/7 特征间切换）；`OGCL` 记录格式 v3（120 B：权重 + RMS + 4 个特征的标定范围 + 头姿 yaw/pitch 范围），预测时所有特征先按标定范围限幅，防止外推；`CalibrationStore` 版本 1 → 2（旧文件按损坏忽略）。
- 岭回归改为**列归一化**后再加 λ（偏置列量级 5、注视列 0.05，原来未归一化的 `λI` 会把小方差列压掉，5 点拟合残差 0.33、权重失控）。
- `gaze_calib::submit` 从帧里取 `blendshape_gaze(&face.blendshapes)` 存入样本；`CalibrationSample` 增加 `blend_gaze`。
- 协议 `FaceTelemetry` 文档：`head_euler_deg` 为 PnP 解、`gaze_screen_uv` 为滤波后且未标定时为占位公式（布局不变）。

### Verification

- 9 点标定（戴眼镜、真实相机）：54 样本、`COMMIT ok`，拟合 RMS 0.121（前几轮 0.33 / 0.256 / 0.257，对应岭回归 bug 与采样中途转头）。
- `--verify` 9 点实测：**平均误差 13.7% 屏幕、最大 22.8%**；水平 3–12%（左 −0.10…−0.16、中 0.00、右 +0.14…+0.19 rad 分得很开），垂直系统性偏短 13–19%（顶排 0.09/0.10、中排 0.33–0.46、底排 0.71–0.77，目标 0.1/0.5/0.9）。
- 离线对比（同一批 30 帧真实关键点 + onnxruntime 跑 blendshape 模型）：垂直特征与目标相关系数 blendshape `by` −0.81 / eyeBlink +0.90 / 虹膜 gy −0.79 / PnP pitch −0.67；水平 PnP yaw +0.94 / 虹膜 gx +0.88 / blendshape bx +0.79。

### Known limits

- 普通 RGB 摄像头（1280×720，单眼约 55 px）下，虹膜垂直偏移从顶排到底排只动约 1 px（眼睑跟随虹膜），垂直注视本质上欠定；当前精度是“屏幕区域级”（水平 1/8 屏、垂直 1/5 屏），不是鼠标指针级。下一步可加 eyeBlink/eyeSquint 作为垂直独立通道（需重新标定）。

### Tests

- 116 项通过：protocol 3、core 48 + PnP 真实关键点回归 1、host 45、client 5、demo 3、gaze-calibrate 5、audit 6。

## v0.1.14 — 2026-12-30

### Verification

- 自动曝光 + 左手入镜，真实相机 `--frames 180 --modality hand`：`6 detect / 174 landmark frames, valid telemetry on 180/180`，`last hand: right 0 conf 0.992 handedness_score 0.016`——左手判为左手。离线回放同一帧 `right 0 conf 0.993 handedness_score 0.026`，21 点骨架叠加在画面上与手指吻合（手腕在画面下缘之外，仍检出）。
- 左右手实景双向确认：右手 `right 1 score 0.949`，左手 `right 0 score 0.016/0.026`。

## v0.1.13 — 2026-12-30

### Changed

- `optic-host::camera_mf`：默认曝光改为设备自动曝光（`ExposureCap::Auto`，`CameraControl_Flags_Auto`），不再硬锁 `-6`（1/64 s）。实测同一房间同一 60 fps：手动 `-6` 时画面平均亮度 Y=20（p95=34），自动曝光 Y=80（p95=158）且有效帧率仍 60.3 fps；`OPTIC_EXPOSURE_LOG2=<n>` 可强制手动上限（复现实验用）。
- `optic-host --frames`：除 `last face` 外新增 `last hand` 摘要（`is_right_hand`、置信度、原始 handedness 分数、腕相对位置）。

### Verification

- 自动曝光 + 人脸入镜，真实相机 `--frames 180`（HeadEye）：`6 detect / 174 landmark frames, valid telemetry on 180/180`（手动 `-6` 时同一场景为 110/120），`conf 1.000`、`eye_filtered_mm [-0.6, 19.5, 323.7]`。
- 自动曝光 + 人脸入镜，真实相机 `--sla 120`：crop 均值 206.9 µs、e2e 均值 7203.0 µs（p99 11215 µs，max 13262 µs）、60.3 fps，verdict PASS——关键点帧（Face Landmarker + blendshapes）的真实端到端在预算内。
- 自动曝光 + 右手入镜，真实相机 `--frames 180 --modality hand`：`178 detect / 2 landmark frames, valid telemetry on 2/180`（另一次 97/180），`last hand: right 1 conf 0.537 handedness_score 0.949`——右手判为右手；左手离线帧分数 0.021 判为左手，两个方向都验证了 handedness 约定。

### Tests

- 107 项通过：protocol 3、core 45、host 45、client 5、demo 3、audit 6。

## v0.1.12 — 2026-12-30

### Fixed

- `optic-core::vision::is_right_hand`：左右手不再翻转。原实现按旧版 MediaPipe 文档（镜像自拍假设）对非镜像帧取反，导致真实左手被判为右手；在真实相机帧（操作者左手握瓶，画面右侧、拇指朝画面中心）上模型原始 handedness 分数 0.021（"Left"），与解剖学一致，与 opencv_zoo 示例（不翻转直接打印）及 MediaPipe v0.10.5 之后的约定（非镜像输入即本人左右手）一致。现 `score > 0.5` 即右手，`HandTelemetry.is_right_hand` 正确输出 0（左手）。
- `optic-host`：`--nv12` 手部诊断输出补充原始 handedness 分数、手腕/中指 MCP/指尖像素坐标与 5 个世界坐标关节（`OPTIC_DUMP_HAND` 可导出 21 点）。

### Verification

- 真实相机帧（操作者左手握瓶，提亮 2.6× 后 `--nv12 ... --modality hand`）：palm 检测 → hand landmarker 一次通过，`conf 0.877`、`handedness_score 0.021`、`is_right_hand 0`；21 点叠加图与画面手部骨骼吻合（手腕 (775,567)、中指 MCP (734,410)、指尖 (594,468)）。原始暗帧（平均亮度 Y=21.5）palm 检出 0，与 0.5 阈值一致。

### Tests

- 107 项通过：protocol 3、core 45、host 45、client 5、demo 3、audit 6。

## v0.1.11 — 2026-12-30

### Added

- `optic-host::pipeline`：多脸与防窥语义。Guard 模态每次检测（3 Hz）把 YuNet 检出的全部人脸按置信度写入 `faces[0..4]`（`valid=1` + `confidence`，最多 4 张），`face_count` 为数量，`intruder_alert = 1` 当且仅当至少检出一张脸；检测间隔帧重复上次结果。HeadEye 模态 `faces[0]` 仍为主操作者（关键点遥测），检测帧上其余人脸进入 `faces[1..4]` 并在后续关键点帧保持，`face_count = 1 + 额外人数`；主操作者关键点丢失时退化为检测结果（`faces[0]` 带置信度、`face_count` 为检出数）。`faces_from_detections` 纯函数 + 单测。
- `optic-core::models::default_model_dir()`：模型目录优先取 `optic-host.exe` 同级的 `models/`，不存在时回退到当前工作目录的 `models/`；`OrtConfig::default()` 与 `--check-models` 都改用它，从任意工作目录启动宿主都能找到模型。
- `optic-host`：`--frames` / `--sla` 新增 `--modality head|guard|hand`（默认 `head`），三种模态都能单独测 SLA。
- `optic-protocol`：`face_count` / `intruder_alert` 文档注释写明多脸与 Guard 语义（布局不变，ABI 仍冻结）。

### Verification

- 离线回放同一帧：Guard `faces 1 alert 1`（skip 帧保持），HeadEye `faces 1`（主操作者，conf 1.000），Hand `faces 0 hands 0`。
- 真实相机 `--frames 30 --modality guard`：`pipeline (Guard): 2 detect / 0 landmark frames`（60 fps 下 3 Hz 节奏），crop 均值 35 µs。
- 真实相机 `--sla 60 --modality hand`：palm 每帧检测，crop 253 µs / e2e 4547.7 µs（p99 5939 µs），verdict PASS。
- `--sla 120`（HeadEye）：crop 309.7 µs / e2e 2078.4 µs，verdict PASS。

### Tests

- 107 项通过：protocol 3、core 45（含 vision 8、models 3；不带 `ort-backend` 时 44）、host 45、client 5、demo 3、audit 6。

## v0.1.10 — 2026-12-30

### Changed

- `optic-host::ipc_pipe::spawn_crash_watcher`：从 20 ms 轮询改为按租约 PID 持有 `PROCESS_SYNCHRONIZE` 句柄并阻塞在 `WaitForMultipleObjects`（20 ms 超时只用于刷新被监视集合与检查 stop 标志），进程退出立即唤醒回收租约；测试改为在子进程退出后计时并断言 < 10 ms，实测 8 µs / 1.07 ms / 1.06 ms（1 ms 为测试自身轮询粒度）。

### Verification

- 演示窗接入真实推理后重新截图验证：状态行 `OpticParallax e2e 13311 us frames 1124 layer0 (-16.7,-17.5) px` → `OpticParallax e2e 22596 us frames 1360 layer0 (7.7,21.1) px`，层偏移随操作者头部位置移动（真实 `eye_center_filtered_mm`），帧计数约 59 fps。
- 该次截图时桌面 CPU 占用 90–100%（浏览器与后台进程），关键点帧 e2e 升到 13–23 ms，超过 14 ms p99 预算；空闲机器上同一管线为 6.4 ms p50 / 15 ms max，`--sla 120`（检测帧）2.04 ms 均值。已把 CPU 争用列为已知限制。

### Tests

- 105 项通过（protocol 3、core 44、host 44、client 5、demo 3、audit 6）。

## v0.1.9 — 2026-12-30

### Added

- `optic-core::vision`：模型输出解码器（纯函数，不依赖 ORT）。YuNet 12 路输出（stride 8/16/32 的 `cls`/`obj`/`bbox`/`kps`，`sqrt(cls*obj)` 置信度 + NMS）→ `FaceDetection`；Face Landmarker `Identity` 1434 浮点 → 478×(x,y,z) 裁剪像素 + `Identity_1` presence；blendshape MLP（`blendshape_subset.json` 的 146 个索引 → 52 分）；palm detector（2016 锚点网格与 opencv_zoo 参考逐项一致，2016×18 回归 + 2016×1 logit → 框 + 7 关键点，sigmoid + NMS）；hand landmarker（21×(x,y,z) 224 px 坐标、presence、handedness、21 世界坐标；非镜像帧翻转左右手；`wrist_relative` 输出腕相对米制关节）。8 项单测。
- `optic-core::models`：`ModelEntry::fallback` 支持动态维度（YuNet `[1,3,-1,-1]` 回退到 512×288，Face Landmarker `[-1,256,256,3]` 动态 batch 按 1）；`ModelOutput` 移入 `models` 模块（`ort_backend` 重新导出）；HeadEye 模型组改为 `[YuNet, Face Landmarker, Blendshapes]`（检测帧也要跑 YuNet）。
- `optic-core::pixel`：AVX2 裁剪内核支持 NHWC 输出（8 像素 r/g/b 三向量交织写 24 个连续 float，与标量逐位一致，回归测试新增 NHWC 用例）；`TensorSpec::face_landmarker_256` / `palm_192` / `hand_224` 改为 NHWC（与真实 ONNX 输入一致）；新增 `TensorSpec::yunet_512x288`（16:9 且 H/W 均被 32 整除——真实 YuNet 的 stride 8/16/32 头需要）。
- `optic-core::engine`：`Engine::session()` 访问器。
- `optic-host::pipeline`：`VisionPipeline`——按模态切换 `Engine<OrtBackend>` 会话、四路模型输入缓冲、NV12 裁剪、模型解码、ROI 追踪（YuNet 框 → 1.5× 人脸裁剪；palm 关键点旋转对齐 + `[0,-0.4]` 平移 + 3× 放大；landmark 网格 bbox 回写 ROI）、One Euro 眼位滤波、标定预测（未标定时 `0.5 ± gaze/2` 线性映射）、blendshapes、`VisionTelemetry` 组装；`empty_telemetry` 移入 pipeline。4 项单测。
- `optic-host`：托盘常驻循环与 `--frames` / `--sla` 接入真实推理（模型缺失时退回空遥测并只报一次错）；新增 `--nv12 PATH W H [N] [--modality hand|guard]` 离线回放模式（无需相机，打印动作/裁剪/处理时延与面部、手部摘要；`OPTIC_DUMP_LANDMARKS` 导出 478 点）；`--probe-models [N]` 逐模型打印输入维度/布局/输出维度与单帧时延；ORT 会话默认 4 intra-op 线程（`OPTIC_ORT_INTRA` 可覆盖）并开启 intra-op 自旋；`--sla` 判定文本改为 `capture -> crop -> inference -> publish`。

### Verification

- `--check-models`：5 个 ONNX 全部 `[ok]`，`target/release/onnxruntime.dll` 1.20.24 匹配 `ort 2.0.0-rc.9`。
- `--probe-models 60`（i9-14900HX，4 intra 线程，ORT 1.20.24）：YuNet 512×288 1.91 ms（p99 2.40）、Face Landmarker 256×256 4.84 ms（p99 5.50）、blendshape 0.75 ms、palm 192×192 4.73 ms（p99 5.35）、hand landmarker 224×224 1.66 ms（p99 2.31）。HeadEye 单帧 ≈ 5.6 ms（**超 4 ms 目标**），Hand 检测帧 4.7 ms / 关键点帧 1.7 ms（< 8 ms）。
- 真实相机 `--sla 120`：crop 均值 290 µs、e2e 均值 2.04 ms（p99 2.87 ms）、60.5 fps 有效，verdict PASS。
- 真实相机 `--frames 120`（人脸入镜时）：valid face 110/120，`eye_raw_mm [-121.2, -39.2, 916.4]`、`eye_filtered_mm [-114.8, -34.7, 897.2]`、`euler_deg [-0.6, -7.6, 5.4]`、`gaze_rad [-0.053, 0.031]`、`blendshape_max 0.387`。
- 离线回放（同一相机帧提亮后 `--nv12`）：检测 → 关键点 → 几何 → blendshape 全链路通过，478 点叠加图与画面人脸吻合（虹膜 468–477 落在双眼内）；`process` 均值 6.70 ms / p50 6.36 ms。
- 采集期内存（HeadEye 三会话 + 相机）：工作集 70.3 MB / 私有 58.8 MB / 34 线程；仅会话离线 55.3 MB / 56.4 MB。超出 45 MB 草图预算，原因与可选方向记录在 `OPTIMIZATION.md`。

### Tests

- 105 项通过：protocol 3、core 44（含 vision 8；不带 `ort-backend` 时 43）、host 44、client 5、demo 3、audit 6。

## v0.1.8 — 2026-12-30

### Added

- `optic-core::models`：把模型资产表（文件名、按模态的加载顺序、颜色顺序/范围、`tensor_spec_from_dims` 布局探测）从 `ort_backend` 拆出来，默认编译即可用；`ort_backend`（`ort-backend` feature）改为引用它。
- `optic-host --check-models`：逐模态列出 5 个 ONNX 文件的存在与大小，并在 exe 同目录或 `PATH` 找到 `onnxruntime.dll` 时用 `GetFileVersionInfoW` 读出版本并判断是否匹配 `ort 2.0.0-rc.9`（1.20.x）。本机实测：`models/` 全缺；`C:\Windows\System32\onnxruntime.dll` 是 Windows 自带的 **1.17.2609**，与 rc.9 不匹配，需把 1.20.x 的 DLL 放到 `optic-host.exe` 同目录。

### Tests

- 92 项通过：protocol 3、core 35（启用 `ort-backend` 时 36）、host 40、client 5、demo 3、audit 6。

## v0.1.7 — 2026-12-30

### Added

- `optic-host`：`camera_mf::current_format` 从当前媒体类型读回 `MF_MT_FRAME_RATE`（并按分子/分母换算），协商结果不再回显请求的候选帧率——设备静默降到 30 fps 时会如实报告 30。
- `optic-host`：`--sla` 报告的 interval 行增加有效帧率（由平均间隔换算，`[60.6 fps effective]`）。
- `optic-client`：`TelemetryReader::by_timestamp(ts)`，在 4 槽窗口内按时间戳取帧（配合标定样本配对）。

### Changed

- 清理告警：`power_notify` 测试里未使用的 `POWERBROADCAST_SETTING` 导入、演示窗未使用的 `mut`、托盘 `NOTIFYICONDATAW` 初始化改为结构体更新语法、基准的合成色度缓冲改为 `vec![128; n]`。

### Verification

- `--sla 120`（真实 UVC）：`negotiated 1280x720 @60fps`（读回值），crop 均值 135.2 µs / e2e 均值 137.9 µs / 有效帧率 60.6 fps，verdict PASS。
- 采集中的宿主内存：工作集 32.8 MB / 私有 15.6 MB / 24 线程；空闲托盘宿主 12.8 MB / 3.5 MB / 10 线程。

## v0.1.6 — 2026-12-30

### Fixed

- `optic-parallax-demo`：窗口缺少 `WS_EX_LAYERED`，`SetLayeredWindowAttributes` 实际失败，洋红色色键显示为不透明背景；现补上扩展样式并检查调用结果（失败即报错退出）。
- `optic-parallax-demo`：演示窗原先不持有租约，宿主停在 `Idle` 从不发布帧（界面恒为 `frames 0`）；现在启动时获取 `HeadEye` 租约、每 ~0.5 s 心跳一次、退出时随 `AppState` 释放，界面实时显示宿主发布的 `e2e` 与帧计数。
- `optic-host`：托盘常驻循环的 `e2e_latency_us` 改为按帧测量（出队 → 裁剪 → 发布），不再是自进程启动以来的累计时间。

### Verification

- 真实桌面截图验证：透明窗口（桌面透过色键可见）、3 层卡片绘制、状态行 `OpticParallax e2e 128 us frames 79 layer0 (0.0,0.0) px`。

## v0.1.5 — 2026-12-30

### Added

- `optic-core`：`ort_backend.rs`（`ort-backend` feature，默认关闭）——`OrtBackend` 实现 `InferenceBackend`，按模态加载模型组（Guard = YuNet；HeadEye = Face Landmarker + blendshape MLP；Hand = palm + hand landmarker），会话配置为 2 intra-op / 1 inter-op 线程、关闭 memory pattern、顺序执行、`GraphOptimizationLevel::Level3`；从 `session.inputs[0]` 的 `ValueType::Tensor.dimensions` 探测 NCHW/NHWC 并生成 `TensorSpec`，不支持的维度直接返回 `EngineError::BackendFailure`；`LoadedModel::run_image` 校验输入长度后运行并把输出拷成自有 `f32` 缓冲。`EngineError` 新增 `BackendFailure(String)`。
- `optic-host`：`display.rs`——`primary_monitor_id()` / `primary_monitor_hash()`（`EnumDisplayDevicesW` + `EDD_GET_DEVICE_INTERFACE_NAME`，FNV-1a），托盘循环打开相机时用 `device_key(摄像头名, 监视器哈希)` 更新标定键。
- `optic-client`：标定便捷方法——`OpticClient::{start_gaze_calibration, submit_gaze_sample, commit_gaze_calibration, clear_gaze_calibration}` 与 `LeaseGuard` 上的同名封装；`submit_gaze_sample` 返回宿主实际配对的帧时间戳。
- 依赖版本锁定：`ort = "=2.0.0-rc.9"` 且 `ort-sys = "=2.0.0-rc.9"`（caret 会解析到 rc.15 / 要求 ORT 1.31；ort-sys rc.10 与 ort rc.9 在当前 rustc 下无法编译）。CI Linux 任务新增 `cargo check -p optic-core --features ort-backend`。
- 测试：`ort_backend` 3 项（NCHW/NHWC 探测与拒绝、模型表、缺资产返回 `BackendUnavailable`）、`display` 2 项（FNV-1a、探测确定性）、`optic-client` 标定辅助方法走真实管道的完整往返。

### Tests

- 90 项通过：protocol 3、core 33（启用 `ort-backend` 时 36）、host 40、client 5、demo 3、audit 6。

### Verification

- `cargo check -p optic-core --features ort-backend` 通过（`ort 2.0.0-rc.9` + `ort-sys 2.0.0-rc.9`，无 ONNX Runtime 运行时）；`cargo test -p optic-core --features ort-backend` 36 项通过。
- 运行时推理仍不可验证：`models/` 无权重且无 `onnxruntime.dll`。

## v0.1.4 — 2026-12-30

### Added

- `optic-host`：`tray.rs` 托盘图标——独立消息循环线程创建隐藏窗口并 `Shell_NotifyIconW(NIM_ADD)` 注册图标（默认应用图标），悬停提示随活动模态更新（空闲 / HeadEye / Hand / Guard），右键菜单含「显示状态」（气泡提示）与「退出 OpticBus」（置停止标志并投递 `WM_CLOSE`），`WM_DESTROY` 时 `NIM_DELETE`；无交互式 shell（CI / session 0）时 `TrayIcon::start` 返回错误，宿主自动退回无托盘运行。
- `optic-host`：`main.rs` 托盘循环接入托盘图标与模态提示更新；退出时先停托盘再停电源通知。
- 测试：托盘提示 UTF-16 截断不拆代理对、托盘线程启停（无 shell 时校验错误信息）。

### Tests

- 87 项通过：protocol 3、core 33、host 38、client 4、demo 3、audit 6。

### Verification

- 真实桌面运行托盘宿主：进程内存在 `OpticBusTrayWindow` 与 `OpticBusPowerWindow`；向托盘窗口投递 `WM_COMMAND` 退出命令后宿主在 1 s 内以退出码 0 结束。
- 空闲托盘宿主内存：工作集 12.8 MB / 私有 3.5 MB / 10 线程（Media Foundation 延迟到首次租约打开相机时才启动）。

## v0.1.3 — 2026-12-30

### Added

- `optic-host`：`--sla N` 报告模式（`sla.rs`）——采集 N 帧后输出 crop / e2e / interval 的 mean、p50、p99、max 与门禁判定（crop 均值 ≤ 400 µs、e2e 均值 < 10 ms 且 p99 < 14 ms），并显式标注推理未接入；门禁失败时退出码为 1。`--frames N` 的 e2e 改为按帧测量（出队 → 裁剪 → 发布），不再是从循环开始累计的时间。
- `optic-host`：标定管道 op 落地（`gaze_calib.rs`）——`StartGazeCalibration` / `SubmitGazeSample` / `CommitGazeCalibration` / `ClearGazeCalibration` 仅接受当前租约持有者调用；样本按 `sample_index` 覆盖写入，按 `frame_timestamp_us` 与遥测帧配对（`SharedMailbox::read_by_timestamp` 扫描 4 槽，0 表示最新帧），`Commit` 用 5/7 特征岭回归拟合并写入 `OGST` 存储（`device_key(camera_name, edid_hash)`），`Clear` 清除内存与磁盘条目；响应携带实际配对的帧时间戳。
- `optic-host`：`LeaseTable::owns_active(pid, lease_id)`；`HostState::configure_calibration` / `set_calibration_key` / `active_calibration`；托盘循环打开相机时按设备名更新标定键。
- `optic-host --selftest` 增加真实管道上的标定往返：5 个样本 → 配对 → 拟合 → 持久化 → 清除。
- 测试：`gaze_calib` 3 项（会话校验、拟合+持久化+清除、样本不足拒绝）、`ipc_pipe` 标定 op 往返与越权拒绝、`ipc_shm::read_by_timestamp` 轮转槽读取、`sla` 3 项（分位、门禁、报告格式）。

### Fixed

- `optic-host`：托盘循环原先每帧末尾 `mf.take()` 会在第一帧后关闭 Media Foundation（并 `CoUninitialize`）而会话仍在使用；现在 `MfGuard` 只在首次打开相机时创建，在模态回到 `Idle` 或电源策略停止采集时释放。

### Tests

- 85 项通过：protocol 3、core 33、host 36、client 4、demo 3、audit 6。

### Verification

- `optic-host --sla 120`（真实 UVC 1280x720 @60fps NV12）：crop 均值 132.4 µs / p99 296 µs，e2e 均值 135.1 µs / p99 301 µs，verdict PASS。
- `optic-host --selftest`：`selftest ok: lease acquire/publish/read/release` + `calibration selftest ok: 5 samples paired, committed, persisted and cleared`。

## v0.1.2 — 2026-12-30

### Added

- `optic-core`：`pixel.rs` 新增 AVX2 NV12 裁剪内核 `crop_affine_nv12_avx2`（运行时 `is_x86_feature_detected!("avx2")` 分派，标量路径保留为回退）。每轮处理 8 个目标像素：由每通道源偏移构造字节重排掩码（亮度 `d*0x0101+0x0100`，色度 `d*0x02020202+0x03020100`），每个源行加载两个 16 字节窗口并用 `vpshufb` 选取双线性采样点，整数双线性与 `f32` BT.601 与标量路径完全同序，结果逐位一致；NCHW 三平面用 `_mm256_storeu_ps` 写出。分派条件：`m[0] >= 0`、`m[0] <= 4.0`、NCHW、目标宽度 ≥ 8、亮度 15 B / 色度 14 B 的行尾余量（不满足时走标量）。
- `optic-host`：`camera_mf::read_frame` 在帧缓冲尾部保留 `FRAME_SLACK = 16` 字节余量，`main.rs` 统一用 `nv12_frame` 构造 `Nv12Frame`（亮度切片覆盖整个缓冲、色度切片从 Y 平面末尾开始），使真实采集路径命中 AVX2 快路径。
- 测试：`avx2_matches_scalar_bit_for_bit`（旋转 / 非镜像缩放 / 恒等仿射 × RGB/BGR × 含 5 列尾部，逐位比较 AVX2 与标量输出）。
- 基准：新增紧切片标量回退用例。

### Changed

- 性能：256×256 裁剪 533 µs → 120 µs（4.4×），YuNet 320×240 570 → 144 µs，Palm 192×192 286 → 71 µs，Hand 224×224 389 → 95 µs，全帧 720p 6811 → 1658 µs；真实 UVC 60 fps 流 120 帧裁剪均值 127.5–133.3 µs（原 395.9 µs）。被否决的两个方案记录在 `OPTIMIZATION.md`：标量加载+栈数组打包 416 µs（store-forwarding 停顿），`vpgatherdd` 470 µs（该 CPU gather 延迟过高）。

### Tests

- 77 项通过：protocol 3、core 33、host 28、client 4、demo 3、audit 6。

## v0.1.1 — 2026-12-30

### Added

- `power_notify`：隐藏消息窗口注册 S0ix 挂起/恢复（`RegisterSuspendResumeNotification`）与合盖开关（`RegisterPowerSettingNotification` + `GUID_LIDSWITCH_STATE_CHANGE`）通知，接入 `main.rs` 的 `PowerPolicy`；纯函数 `classify_power_broadcast` 将 `WM_POWERBROADCAST` 映射为 `PowerEvent`。
- 测试：电源广播分类（挂起/恢复/合盖/开盖）、通知线程启停、旋转 ROI 负步长边界。

### Fixed

- `pixel.rs`：旋转/翻转仿射（`m0 < 0`）时 16.16 定点坐标可能下溢为负并被转成巨大下标，导致越界读取；`crop_affine_nv12` / `crop_affine_yuy2` 现在对两端同时钳制，并新增 `negative_step_clamps_to_frame_edges` 回归测试。

### Tests

- 76 项通过：protocol 3、core 32、host 28、client 4、demo 3、audit 6。

## v0.1.0 — 2026-12-30

### Added

- `optic-protocol`：`#![no_std]` 零依赖冻结 ABI——原子头 `TelemetryMailbox`（`magic` / 打包 `status` / `write_index` + 4 槽 Seqlock）、`VisionTelemetry`、`FaceTelemetry`、`HandTelemetry`、`ControlRequest`/`ControlResponse`（含 `QueryStatus` 与 `frame_timestamp_us`）、SDDL 常量；7 项 `const` 尺寸断言与布局测试。
- `optic-core`：`pixel.rs` NV12/YUY2 → NCHW/NHWC 单遍仿射裁剪（16.16 定点坐标 + 8 位定点双线性 + BT.601）；`filter.rs` 多通道一欧元滤波；`geometry.rs` IPD 反投影、头部欧拉角、视线角、5/7 特征岭回归校准与 72 B `OGCL` 记录；`engine.rs` 互斥模态状态机与 30 帧 ROI 接力；无 criterion 像素基准。
- `optic-host`：`lease.rs` 优先级租约仲裁；`ipc_shm.rs` 命名共享内存 Seqlock（DACL + 强制标签合并描述符）；`ipc_pipe.rs` 消息模式命名管道服务端/客户端、`GetNamedPipeClientProcessId` 身份、崩溃回收监视线程；`camera_mf.rs` MF 枚举/格式协商/曝光封顶/取帧；`power.rs` 合盖与 S0ix 状态机；`calibration_store.rs` `OGST` 容器 + CRC32；`main.rs` 单实例互斥、`--selftest`、`--frames N`。
- `optic-client`：RAII 租约守卫（Drop 自动释放、被抢占后心跳返回 false）与无锁遥测读取器。
- `apps/optic-parallax-demo`：3 层视差偏移模型（向右歪头前景左移、向上歪头前景下移）、抖动 RMS 统计、透明窗与 `--selftest`。
- `tests/audit_static.rs`：lock/清单/源码禁用项扫描 + PE 导入表与延迟导入解析（含解析器自测）。
- 工程文件：`README.md`、`CHANGELOG.md`、`LICENSE`、`.github/workflows/ci.yml`、`scripts/check.sh`、`.gitignore`、`.gitattributes`、`.editorconfig`。

### Changed

- 相对交接报告修正：协议字符串转义、邮箱头原子化、跨进程布尔字段改 `u8`、`windows` features 补齐 6 项、弃用 `criterion`、校准改二进制、5 点用 5 特征、内置摄像头偏移改为屏幕顶边下方。

### Tests

- 73 项通过：protocol 3、core 31、host 26、client 4、demo 3、audit 6。
- 真实系统调用覆盖：共享内存 2 万帧并发无撕裂、命名管道双客户端抢占、真实子进程退出后租约回收、`MFStartup` + 设备枚举。

### Verification

- 真实摄像头 `USB2.0 HD UVC WebCam`：`1280x720 @60fps NV12`，曝光手动 `-6`（15.625 ms），60 帧裁剪均值 395.9 µs。
- 像素基准：256×256 裁剪 533 µs 均值 / 496 µs p50；YuNet 320×240 570 µs；Palm 286 µs；Hand 389 µs。
- PE 门禁：`optic-host.exe` 无网络 DLL 导入。
- 详见 `VERIFICATION.md`。

### Known limitations

- 离线模型权重与 `onnxruntime.dll` 未就位，ORT 推理后端未接入；推理延迟门禁未实测。
- 托盘图标、S0ix/合盖通知注册、校准管道 op 尚未接入 `main.rs`。
