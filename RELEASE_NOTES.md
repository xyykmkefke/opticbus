# OpticBus v1.1.12 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版聚焦**采集可信度、可观测性与接入面**：眨眼门控对客户端可见（`LID_CLOSED`）、自适应眨眼基线、在线锚点质量闭环与点击示例、SLA 采集原因计数、命名管道与定时器加固、无脸降频、C ABI（`opticbus.dll` + 头文件）、多显示器主屏探测与旧标定键兼容。

## 本轮变化（相对 v1.1.11）

| 主题 | 内容 |
| --- | --- |
| 眨眼状态可见 | 门控帧发布时置 `status_flags::LID_CLOSED`；客户端可区分闭眼门控与虹膜失败 |
| 自适应眨眼基线 | `BlinkBaseline` 90 帧滚动 80 分位；闭眼阈值 `clamp(0.625*base,0.17,0.25)`、半闭阈值 `clamp(0.84375*base,0.24,0.34)`；样本不足回退 0.20/0.27；`OPTIC_BLINK_FIXED=1` 强制固定阈值 |
| 在线锚点质量 | 拒绝 >100 ms 旧帧；满 8 个锚点后每 4 个新锚点写 `drift.bin`；记录拟合 RMS 残差；`QueryGazeStats = 12`；`--status [--json]` 显示 `gaze.anchors/residual_uv`；客户端 `ClickAnchorGate`（250 ms 停留、0.04 UV 稳定、点击距离 ≤0.15 UV、帧龄 ≤150 ms）；演示 `--anchors` 全局左键转锚点 |
| SLA 诊断 | `capture` 行：valid / gated / invalid / detect / landmark / iris_fail / gaps>50 ms；启动只读提示 USB 选择性暂停（不修改电源方案） |
| 资源与调度 | 高分辨率等待定时器替代进程级 `timeBeginPeriod(1)`；无脸连续 10 次检测失败后检测降为 1/3 频率（约 10 Hz）；`OPTIC_ORT_SHRINK=1` 实验开关；`OPTIC_ORT_INTRA=2` 可省约 0.3 MB / 2 线程 |
| 安全加固 | 命名管道 `PIPE_REJECT_REMOTE_CLIENTS` + 首实例 `FILE_FLAG_FIRST_PIPE_INSTANCE` |
| C ABI | 新 crate `optic-ffi` 生成 `opticbus.dll`，头文件 `include/opticbus.h`：遥测读取（原始/摘要）、租约、锚点、`QueryGazeStats` |
| 多显示器 | 主显示器接口路径改用 `MonitorFromPoint` + `GetMonitorInfoW`；`primary_monitor_rect` / `virtual_screen_rect`；旧“摄像头名 + 0”标定键回退加载；清除后新标定用监视器哈希键 |
| 离线评估 | 二次项特征 `base8 + wx²,wy²,wx·wy` 在 verify_lm6 跨会话 11.5%→9.2%、最差 24.8%→12.8%、verify_lm4 23.9%→16.9% / 3/9→9/9；需 OGCL v7 与重标，未改模型格式，列为下一候选 |
| 测试 / 文档 | 测试 182 → **192**；clippy 0；`check.sh` 全绿；CHANGELOG / VERIFICATION 第 17 章 / OPTIMIZATION P0-11 / AGENT_GUARDRAILS 第 11 节 / README / 调研报告第 15 节 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（AVP 默认关闭、30 唯一帧/秒）、ORT CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 + 自适应眨眼门控 / blendshapes / palm / hand）、调度加固、几何与滤波、标定 + 漂移 + 在线锚点、Seqlock 共享内存、命名管道租约（ops 1..=12）、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` / `--camera-formats` |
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

- **测试**：`cargo test --workspace` **192 项通过**（client 11、core 76 + PnP 1、ffi 2、gaze-calibrate 8、host lib 75 + bin 4、demo 5、protocol layout 4、audit 6）；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿（宿主 selftest 含锚点往返）。
- **环境说明**：实景测试时房间昏暗，摄像头自动曝光把帧率降到 7.5 fps、画面平均亮度 28.9–29.8，120 帧 0 有效；用已安装的 v1.1.11 二进制同条件复测也是 7.5 fps / 0 有效，确认不是本版回归。因此本轮无法在实景中验证眨眼门控、点击锚点与有脸延迟，改用离线轨迹回放、单元测试与 selftest 覆盖。
- **v1.1.12 暗帧 `--sla 120`**：工作集 41.6 MB / 私有 26.4 MB / 19–20 线程；crop 均值 109–112 / p99 366–407 µs；e2e 均值 737–765 / p99 3160–3278 µs；PASS。`capture` 行：valid 0 / gated 0 / invalid 120 / detect 46 / landmark 0 / iris_fail 0 / gaps>50ms 119（旧版同条件 detect 120，降频生效）。USB 选择性暂停提示正常打印。
- **ORT 暗帧 A/B**：默认 41.6 / 26.4 MB / 20 线程；`OPTIC_ORT_INTRA=2` 41.3 / 26.1 MB / 18 线程；`=3` 41.6 / 26.3 / 19；`OPTIC_ORT_SHRINK=1` 41.8 / 26.5 / 20（无收益）；`OPTIC_ORT_ARENA=off` 37.0 / 22.6 MB，detect-only e2e p99 7.4 ms。默认仍为 shared arena + 4 intra。
- **眨眼离线回放**：`check_blinkv5.log` 276 样本，固定与自适应均 131/131 门控（自适应多 1 帧误门控）；开度放大 1.15× 模拟高开度用户时，固定漏检 32/131，自适应漏检 5/131。
- **注视特征离线**：`base8 + wx²,wy²,wx·wy` 在 `calib_lm11 -> verify_lm6`：LOTO 样本 14.9%→13.8%、跨会话 11.5%→9.2%、最差 24.8%→12.8%、区域 9/9；`verify_lm4` 跨会话 23.9%→16.9%、区域 3/9→9/9；需 OGCL v7 与重新标定，本轮未采用。
- **状态 JSON**：`--status --json` 实测包含 `"gaze":{"anchors":0,"residual_uv":null}`。

## 已知限制

- 眨眼自适应阈值在单用户/单摄像头数据上校准，跨用户/眼镜仍需实景复核；本轮因画面昏暗未做新实景眨眼测试。
- 在线锚点的真实 GUI 点击流未实测（`ClickAnchorGate` 单元测试、`QueryGazeStats`/锚点新鲜度管道测试、`--anchors` 示例已提供）。
- C ABI 仅覆盖遥测读取、租约与锚点/统计；未生成语言绑定；`opticbus.dll` 依赖 `optic-host`/Windows。
- 多显示器只实现主显示器识别与虚拟桌面矩形；标定/注视 UV 仍归一化到主显示器，副屏点击会被拒绝。
- `OPTIC_ORT_SHRINK=1` 暗帧无收益；`OPTIC_ORT_ARENA=off` 可降到 37 MB 但 e2e p99 升到约 7.4 ms；`OPTIC_ORT_INTRA=2` 省 0.3 MB / 2 线程但未在有脸场景复测延迟。
- 二次项特征需要 OGCL v7 格式与重新标定，尚未实现；垂直精度仍是物理短板。
- 摄像头暗光自动降到 7.5 fps（硬件/驱动行为，非本软件）；USB 选择性暂停仍为启用（仅提示，未改系统设置）。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.12.zip` 并在旁边写入 `OpticBus-v1.1.12.zip.sha256`
（`<sha256>  OpticBus-v1.1.12.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.12.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.12.zip`。
