# OpticBus v1.1.13 发布说明

2027-01-01 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版是 **v1.1.12 的采集帧率修复版**：恢复 Media Foundation 采集所需的 1 ms 定时器分辨率，同时保留每线程高分辨率等待定时器。其余能力（`LID_CLOSED`、自适应眨眼基线、在线锚点质量闭环、SLA 采集计数、C ABI、多显示器主屏探测与旧标定键回退）与 v1.1.12 相同。

## 本版修复（相对 v1.1.12）

| 主题 | 内容 |
| --- | --- |
| 采集帧率回归 | v1.1.12 移除进程级 `timeBeginPeriod(1)` 后，亮光有脸 `--sla 120` 只有 **14.5 fps**（interval 均值 68,953.9 µs / p50 64,108 µs）；同条件暂存 v1.1.11 二进制为 **30.0 fps**（33,332.5 µs）。`sched.rs` 恢复 `timeBeginPeriod(1)`（Drop 时 `timeEndPeriod(1)`），并保留每线程 `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` 的 `sleep_precise`。修复后同条件 **30.0 fps**（33,304.3 µs），PASS |
| 调度报告 | `SchedReport` 同时保留 `timer_1ms` 与 `high_res_timer`；摘要行打印 `timer_1ms=... timer_highres=...` |
| 实景补验 | 亮光有脸 `--sla 120` 120/120 有效、gated 5/120、detect 4 / landmark 116、crop 95.3 / p99 378 µs、e2e 2,470.6 / p99 3,918 µs、30.0 fps、PASS；工作集 42.4–42.5 MB / 私有 26.6–26.7 MB / 20 线程 |
| 眨眼实景 | `--check` 274 个有效样本：门控帧 `flags=0x2a`（`LID_CLOSED`）、`gconf=0`、`raw=(0,0)`、`uv=(0.5,0.5)`；睁眼帧 `flags=0x28`、`gconf=1`；睁眼段大部分不门控，闭眼段明显门控 |
| C ABI 实编 | msys64 ucrt64 `gcc` 编译并链接 `opticbus.dll` 成功；`optic_abi_version()=1`、`sizeof(OpticTelemetrySummary)=80`（字段偏移与 Rust `repr(C)` 一致）；无宿主时 reader/client 返回 null |
| 测试 / 文档 | `cargo test --workspace` **192 通过**；clippy `-D warnings` 0；`check.sh` 全绿；CHANGELOG / VERIFICATION 第 18 章 / OPTIMIZATION P0-12 / AGENT_GUARDRAILS 第 12 节 / README / 调研报告第 16 节 |

## 随附的 v1.1.12 能力（相对 v1.1.11）

| 主题 | 内容 |
| --- | --- |
| 眨眼状态可见 | 门控帧发布时置 `status_flags::LID_CLOSED`；客户端可区分闭眼门控与虹膜失败 |
| 自适应眨眼基线 | `BlinkBaseline` 90 帧滚动 80 分位；闭眼阈值 `clamp(0.625*base,0.17,0.25)`、半闭阈值 `clamp(0.84375*base,0.24,0.34)`；样本不足回退 0.20/0.27；`OPTIC_BLINK_FIXED=1` 强制固定阈值 |
| 在线锚点质量 | 拒绝 >100 ms 旧帧；满 8 个锚点后每 4 个新锚点写 `drift.bin`；记录拟合 RMS 残差；`QueryGazeStats = 12`；`--status [--json]` 显示 `gaze.anchors/residual_uv`；客户端 `ClickAnchorGate`（250 ms 停留、0.04 UV 稳定、点击距离 ≤0.15 UV、帧龄 ≤150 ms）；演示 `--anchors` 全局左键转锚点 |
| SLA 诊断 | `capture` 行：valid / gated / invalid / detect / landmark / iris_fail / gaps>50 ms；启动只读提示 USB 选择性暂停（不修改电源方案） |
| 无脸降频 | 连续 10 次检测失败后检测降为 1/3 频率（约 10 Hz）；暗帧 120 帧检测 120→46 |
| 安全加固 | 命名管道 `PIPE_REJECT_REMOTE_CLIENTS` + 首实例 `FILE_FLAG_FIRST_PIPE_INSTANCE` |
| C ABI | 新 crate `optic-ffi` 生成 `opticbus.dll`，头文件 `include/opticbus.h`：遥测读取（原始/摘要）、租约、锚点、`QueryGazeStats` |
| 多显示器 | 主显示器接口路径改用 `MonitorFromPoint` + `GetMonitorInfoW`；`primary_monitor_rect` / `virtual_screen_rect`；旧“摄像头名 + 0”标定键回退加载；清除后新标定用监视器哈希键 |
| 离线评估 | 二次项特征 `base8 + wx²,wy²,wx·wy` 在 verify_lm6 跨会话 11.5%→9.2%、最差 24.8%→12.8%、verify_lm4 23.9%→16.9% / 3/9→9/9；需 OGCL v7 与重标，未改模型格式，列为下一候选 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（AVP 默认关闭、30 唯一帧/秒）、ORT CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 + 自适应眨眼门控 / blendshapes / palm / hand）、调度加固（1 ms 定时器 + 高分辨率等待定时器）、几何与滤波、标定 + 漂移 + 在线锚点、Seqlock 共享内存、命名管道租约（ops 1..=12）、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` / `--camera-formats` |
| `opticbus.dll` + `include/opticbus.h` | C ABI v1：`optic_reader_*` / `optic_client_*`（含 `optic_client_submit_anchor` / `optic_client_query_gaze_stats`） |
| `onnxruntime.dll` | 极简 ORT 1.22.1（3,211,264 B，只加载 `.ort`） |
| `models/` | 6 个 ONNX + 6 个 `.ort`（权重不入库，按 `models/README.md` 自备） |
| `crates/optic-core` | AVX2 裁剪、模型解码、经典虹膜、`eye_openness` / `eye_aspect_ratio` / `BlinkBaseline` / `blink_gated_adaptive`、PnP 头姿、8 特征岭回归、`DriftCorrection`（`fit` / `fit_robust`）、一欧元滤波、无脸降频状态机、基准 |
| `crates/optic-client` | RAII 租约 + 无锁读取器、`submit_gaze_anchor`、`query_gaze_stats`、`ClickAnchorGate`、`acquire_lease_id` / `heartbeat_lease` / `release_lease` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域；`--anchors` 全局左键点击锚点（主屏 UV + 停留/距离门控） |
| `apps/optic-gaze-calibrate` | 9 点 / `--dense` / `--drift` / `--drift-clear` / `--verify` / `--check`；轨迹含 `gconf / blink / ear / ear2` |
| `scripts/` | `check.sh`、`install.ps1`、`uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1`（含 FFI 产物） |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`（zip 内含 3 个 exe、`opticbus.dll`、
`include/opticbus.h`、极简 ORT DLL、6 个 `.onnx` + 6 个 `.ort`、脚本与文档）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **192 项通过**（client 11、core 76 + PnP 1、ffi 2、gaze-calibrate 8、host lib 75 + bin 4、demo 5、protocol layout 4、audit 6）；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿。
- **采集回归 A/B（亮光、有脸）**：v1.1.12 二进制 `--sla 120` interval 均值 68,953.9 / p50 64,108 µs（14.5 fps）；同条件暂存 v1.1.11 二进制 interval 均值 33,332.5 µs（30.0 fps）。v1.1.12 之前的暗光测试中旧版也因自动曝光降到 7.5 fps，掩盖了该回归。
- **v1.1.13 亮光有脸 `--sla 120`**：120/120 有效，interval 均值 33,304.3 / p50 32,016 / p99 48,068 µs（**30.0 fps**），crop 均值 95.3 / p99 378 / max 854 µs，e2e 均值 **2,470.6** / p50 2,325 / p99 **3,918** / max 5,677 µs，gated 5 / detect 4 / landmark 116 / iris_fail 1 / gaps>50ms 0，PASS；采样工作集 **42.4–42.5 MB** / 私有 **26.6–26.7 MB** / 20 线程。第二次直接运行 e2e 2,548.3 / p99 3,968 µs、30.0 fps、gated 19/120，PASS。
- **实景眨眼 `--check` 轨迹**（v1.1.12/1.1.13 同一管线，274 个有效样本）：门控帧 `flags=0x2a`（`LID_CLOSED|GAZE_CALIBRATED|GAZE_POSE_OFFSET`）、`gconf=0`、`raw=(0,0)`、`uv=(0.5,0.5)`；睁眼帧 `flags=0x28`、`gconf=1`。睁眼段 0–7 s 各桶门控 3/24、0/33、4/32、9/31；闭眼段 8–11 s 19/32、19/33，14–18 s 30/32、22/26。门控比例随用户眼状态变化（隐藏窗口采样运行时曾出现 116/120、120/120 的高门控），自适应阈值与 `LID_CLOSED` 行为符合设计。
- **C ABI 真实 C 消费者**：msys64 ucrt64 `gcc` 编译并链接 `target/release/opticbus.dll` 成功；运行输出 `abi=1`、`sizeof(OpticTelemetrySummary)=80`、`off_ts=8 off_face=20 off_conf=24 off_flags=72`；无宿主时 `reader=null client=null`。
- **离线评估（v1.1.12 延续）**：`check_blinkv5` 固定与自适应均 131/131 门控（自适应多 1 帧误门控）；开度放大 1.15× 时固定漏检 32/131、自适应 5/131。二次项注视特征在 verify_lm6 跨会话 11.5%→9.2%、最差 24.8%→12.8%，verify_lm4 23.9%→16.9% / 3/9→9/9，需 OGCL v7 与重标，未采用。
- **状态 JSON**：`--status --json` 包含 `"gaze":{"anchors":0,"residual_uv":null}`。

## 已知限制

- 真实 GUI 点击流（演示 `--anchors`）仍需人工点击桌面验证；`ClickAnchorGate`、锚点新鲜度、`QueryGazeStats` 已由单元/管道测试覆盖。
- 多显示器仅实现主显示器识别与虚拟桌面矩形（本机单屏，未做双屏物理测试）；副屏点击会被拒绝。
- 眨眼自适应阈值在单用户/单摄像头数据上校准，跨用户/眼镜/距离需按 `--check` trace 复核；`OPTIC_BLINK_FIXED=1` 可回退固定阈值。
- `OPTIC_ORT_SHRINK=1` 暗帧无收益；`OPTIC_ORT_ARENA=off` 可降到约 37 MB 但 e2e p99 升到约 7.4 ms；`OPTIC_ORT_INTRA=2` 省 0.3 MB / 2 线程但未在有脸场景复测延迟。
- 二次项特征需要 OGCL v7 格式与重新标定，尚未实现；垂直精度仍是物理短板。
- USB 选择性暂停仍为启用（仅提示，未改系统设置）；长浸泡若遇采集卡顿可优先排查该项。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.13.zip`（30 个文件，22,765,530 B，sha256 `8f8b0cda5e50174ef8773ebdcda2f17a4c7e67c1466604a630aa9dbd46318132`）并在旁边写入 `OpticBus-v1.1.13.zip.sha256`
（`<sha256>  OpticBus-v1.1.13.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.13.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.13.zip`。
