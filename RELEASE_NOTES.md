# OpticBus v1.2.0 发布说明

2027-01-01 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版为**纯离线/无需用户在场**的六项收口批次：OGCL v7 二次世界注视特征与离线验证、`drift.bin` 端到端持久化测试/自检、离线回放浸泡 + ORT 资源 A/B、演示点击就绪体验与可测试性、多显示器纯坐标映射与测试、交接文档收口。未开摄像头、未做真实 GUI 点击或重新标定。

## 本版变更（相对 v1.1.14）

| 主题 | 内容 |
| --- | --- |
| OGCL v7 | 11 特征 `[1, wx, wy, wx², wy², wx·wy, look_x, look_y, blink, squint, brow]`，160 B；7 个基础特征限幅、二次项由限幅后的世界注视导出；`fit` 默认 v7，`from_bytes` 兼容 v6（136 B，权重映射到 v7 槽位、二次权重为 0），已加载 v6 的 `to_bytes` 保持原字节/漂移指纹；新增 `format_version()`、`CALIB_BYTES_V6`、v6/v7 往返与 fuzz 测试 |
| 标定容器 | `OGST` v4：160 B 槽位（v6 记录零填充并保留 v6 头/指纹）；仍读取 v3（meta + v6）与 v2（无 meta + v6）文件 |
| 离线评估 | `eval_gaze.py` 同步 v7 特征顺序与「基础列限幅→二次项重算」语义，新增 `--features v6\|v7`、v7 selftest、v7 候选标签 |
| 漂移持久化 | 新增无相机 e2e 单测：8 锚点写盘、9–11 不重写、12（每 4 个新锚点）重写、重启恢复、TTL 边界/过期、标定指纹不匹配、清除；宿主 `--selftest` 发 12 锚点并重载标定库验证恢复 |
| 演示点击体验 | `ClickAnchorGate::dwell_progress`；左上角小字 `WAIT` / `HOLD xx%` / 绿色 `READY click`（无新增窗口/动画）；selftest 与单测覆盖门控进度/接受/拒绝；副屏点击经主屏 UV 映射拒绝 |
| 多显示器 | `display.rs` 新增 `point_in_monitor` / `primary_uv_from_point` / `virtual_screen_rect_from_monitors` / `monitor_index_at`，合成矩形测试负原点主屏、副屏拒绝、虚拟桌面包围盒与索引 |
| 测试 | 193 → **199**（core +2、host lib +3、demo +1；client 既有门控测试补进度断言） |

## 离线验证结果

- **回放浸泡（6000 帧，`exp_auto.nv12` 1280×720，有人脸）**：14.2 s，`process: mean 2232 / p50 2178 / p99 3955 / max 6058 µs`；峰值 **31.2 MB 工作集 / 23.6 MB 私有 / 7 线程**，2 s 后漂移 31.0→31.2 / 23.4→23.6 MB，无泄漏迹象；`replay verdict: DONE`。
- **ORT A/B（4000 帧，有人脸）**：

| 配置 | 峰值 WS / 私有 / 线程 | process 均值 / p99 | 结论 |
| --- | --- | --- | --- |
| 默认（shared arena + 4 intra） | 31.2 / 23.7 MB / 7 | 2238 / 4018 µs | 保持默认 |
| `OPTIC_ORT_SHRINK=1` | 31.2 / 23.7 MB / 7 | 2255 / 3973 µs | 无收益 |
| `OPTIC_ORT_INTRA=2` | 30.8 / 23.2 MB / 5 | 2406 / 4472 µs | 省 0.4–0.5 MB / 2 线程，p99 变差 |
| `OPTIC_ORT_ARENA=off` | 28.8 / 23.5 MB / 7（漂移 26.3→26.8 / 18.8→19.4） | 2749 / 8073 µs | p99 翻倍 |

- **OGCL v7 离线验证**：`calib_lm11 -> verify_lm6` 跨会话目标均值 9.8%（最差 24.8%）→ **7.7%**（最差 12.6%），区域 9/9；`calib_lm11 -> verify_lm4` 23.3%（3/9）→ **16.1%**（9/9）；LOTO 14.2% → 14.3%。完整 8 组矩阵上 v7 在 4/8 组变差（最差 +8.3%，仅 1/4 标定 LOTO 改善），未满足旧采纳规则；既有 v6 标定继续可用，新标定使用 v7 前建议重新标定并实景复核。
- **门禁**：`cargo test --workspace` **199 通过**；clippy `-D warnings` 0；`eval_gaze.py --selftest` 通过；宿主/演示/标定 release `--selftest` 通过；`scripts/check.sh` 全绿。

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 采集（AVP 默认关闭、1 ms 定时器 + 每线程高分辨率等待定时器）、ORT CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 + 自适应眨眼门控 / blendshapes / palm / hand）、几何/滤波/标定（OGCL v7 默认 + v6 兼容）、`OGST` v4 标定库、漂移 + 在线锚点、Seqlock 共享内存、命名管道租约（ops 1..=12）、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` / `--camera-formats` |
| `opticbus.dll` + `include/opticbus.h` | C ABI v1：`optic_reader_*` / `optic_client_*`（含 `submit_anchor` / `query_gaze_stats`） |
| `onnxruntime.dll` | 极简 ORT 1.22.1（3,211,264 B，只加载 `.ort`） |
| `models/` | 6 个 ONNX + 6 个 `.ort`（权重不入库，按 `models/README.md` 自备） |
| `crates/optic-core` | AVX2 裁剪、模型解码、经典虹膜、自适应眨眼、PnP 头姿、11 特征 OGCL v7 岭回归（v6 兼容）、`DriftCorrection`、一欧元滤波、无脸降频、基准 |
| `crates/optic-client` | RAII 租约 + 无锁读取器、`submit_gaze_anchor`、`query_gaze_stats`、`ClickAnchorGate`（含 `dwell_progress`）、`acquire_lease_id` / `heartbeat_lease` / `release_lease` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域；`--anchors` 全局左键点击锚点（主屏 UV + 0.08 UV 停留/0.15 UV 点击距离 + `WAIT/HOLD/READY click` 小字） |
| `apps/optic-gaze-calibrate` | 9 点 / `--dense` / `--drift` / `--drift-clear` / `--verify` / `--check`；v7 拟合 + v6 兼容读取 |
| `scripts/` | `check.sh`、`install.ps1`、`uninstall.ps1`、`soak.ps1`、`eval_gaze.py`（v6/v7）、`package.ps1`（含 FFI 产物） |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`。

## 已知限制

- 本轮未开摄像头：OGCL v7 新标定的实景精度、真实点击流触发 `drift.bin` 实时写盘需用户在场时复核；用户现有 `calibration.bin`（v3/v6）保持可读且未改动。离线 8 组矩阵对 v7 仍混合（lm11 改善、lm8→lm6 变差），建议重新标定后再决定是否长期使用 v7。
- 多显示器仅有纯映射与合成矩形测试（本机单屏），第二物理显示器未验证；副屏点击会被拒绝。
- 离线回放内存/线程（31 MB / 7 线程）不含 Media Foundation 采集栈，实景仍以 v1.1.14 浸泡的 42.9 MB / 27.1 MB / 20 线程为准。
- 默认自适应眨眼在低睁眼开度时门控偏高，526 帧轨迹复核为真实眯眼/向下看（自适应 415/526 vs 固定 414/526），`OPTIC_BLINK_FIXED=1` 可回退。
- USB 选择性暂停仍为启用（仅提示，未改系统设置）。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.2.0.zip`（30 个文件，22,776,215 B，sha256 `48008e4b761a51592ff98b8f29e1c20ab4e328b9fffc91177470dc3f7d7f6431`）并在旁边写入 `OpticBus-v1.2.0.zip.sha256`；重新校验：`certutil -hashfile OpticBus-v1.2.0.zip SHA256` 或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.2.0.zip`。已安装到 `%LOCALAPPDATA%\OpticBus\app` 并通过安装后 `--selftest` / `--check-models`。
