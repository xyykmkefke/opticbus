# OpticBus v1.1.14 发布说明

2027-01-01 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版在 v1.1.13 基础上修复**演示点击锚点的停留门控对真实注视抖动过严**的问题，并补上 `READY/WAIT` 指示；同时完成 v1.1.13 的 3600 帧亮光浸泡与真实 GUI 点击流实景复验。

## 本版修复（相对 v1.1.13）

| 主题 | 内容 |
| --- | --- |
| 演示停留半径 | 实景诊断：0.04 UV 停留半径下真实注视抖动约每 100 ms 重置一次稳定窗口，ready 帧仅 1.3–5.8%（10–12 s 重置 111–129 次）；录制 `--check` 轨迹上 ready 13.9%（0.04）vs 43.4%（0.08）。演示 `--anchors` 改用 **0.08 UV** 停留半径，250 ms 停留、0.15 UV 点击距离、150 ms 帧龄不变 |
| READY 指示 | 演示窗左上角显示 `WAIT` / 绿色 `READY click`，用户只在停留满足时点击 |
| 测试 | 新增单测：0.06 UV 抖动在 0.08 半径下通过、在 0.04 半径下被拒；测试 192 → **193**（demo 5→6） |

## 实景复验（2027-01-01，用户在场）

- **3600 帧亮光浸泡（通过）**：125.4 s，3598/3600 有效（99.94%），30.0 fps（interval 均值 33,332.1 µs），crop 106.6 / p99 436 µs，e2e 均值 **2,677.9** / p99 **4,706** µs，gated 1361 / invalid 2 / detect 127 / landmark 3473 / iris_fail 14 / gaps>50ms 1，PASS；内存峰值 **42.9 MB 工作集 / 27.1 MB 私有 / 20 线程**，工作集 42.6→41.0 MB（无泄漏迹象）。
- **真实 GUI 点击流（通过到漂移拟合）**：在临时 `LOCALAPPDATA` 中完成新 9 点标定（`COMMIT ok`，真实 `calibration.bin` 未改动）；使用 `OPTIC_BLINK_FIXED=1` 隔离门控，演示 `--anchors` 配合 `READY click` 在真实桌面点击，累计接受 **24 个锚点**，漂移拟合生效（`gaze_drift_active`，RMS 残差 **0.1318–0.1330 UV**），`--status --json` 输出 `gaze.anchors=24` 与 `residual_uv`；修复前 0.04 UV 半径两轮点击仅接受 0–1 个。`drift.bin` 实时写盘因成功拟合次数未凑满 4 次未触发；写盘/清除路径由宿主 `--selftest` 与单元测试覆盖。
- **观察（已复核，非自适应 bug）**：默认自适应眨眼在部分演示会话中出现 82–100% 门控（早先固定阈值对照 0–1%），但 `--check` 会话为 0/160 门控（ear 中位 0.319 / blink 0.152）。随后 526 帧实时 ear/blink 轨迹显示 ear 中位仅 0.192、baseline 0.317–0.338，自适应门控 415/526（79%），同一批帧套用固定阈值也门控 414/526（79%）；高门控来自真实低睁眼开度（眯眼/向下看），不是自适应阈值问题，未改自适应代码。点击测试使用固定阈值隔离。
- **测试 / 门禁**：`cargo test --workspace` **193 通过**；clippy `-D warnings` 0；`bash scripts/check.sh` 全绿。

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（AVP 默认关闭、30 唯一帧/秒）、ORT CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 + 自适应眨眼门控 / blendshapes / palm / hand）、调度加固（1 ms 定时器 + 高分辨率等待定时器）、几何与滤波、标定 + 漂移 + 在线锚点、Seqlock 共享内存、命名管道租约（ops 1..=12）、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` / `--camera-formats` |
| `opticbus.dll` + `include/opticbus.h` | C ABI v1：`optic_reader_*` / `optic_client_*`（含 `optic_client_submit_anchor` / `optic_client_query_gaze_stats`） |
| `onnxruntime.dll` | 极简 ORT 1.22.1（3,211,264 B，只加载 `.ort`） |
| `models/` | 6 个 ONNX + 6 个 `.ort`（权重不入库，按 `models/README.md` 自备） |
| `crates/optic-core` | AVX2 裁剪、模型解码、经典虹膜、`eye_openness` / `eye_aspect_ratio` / `BlinkBaseline` / `blink_gated_adaptive`、PnP 头姿、8 特征岭回归、`DriftCorrection`（`fit` / `fit_robust`）、一欧元滤波、无脸降频状态机、基准 |
| `crates/optic-client` | RAII 租约 + 无锁读取器、`submit_gaze_anchor`、`query_gaze_stats`、`ClickAnchorGate`、`acquire_lease_id` / `heartbeat_lease` / `release_lease` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域；`--anchors` 全局左键点击锚点（主屏 UV + 0.08 UV 停留/0.15 UV 点击距离门控 + `READY/WAIT` 指示） |
| `apps/optic-gaze-calibrate` | 9 点 / `--dense` / `--drift` / `--drift-clear` / `--verify` / `--check`；轨迹含 `gconf / blink / ear / ear2` |
| `scripts/` | `check.sh`、`install.ps1`、`uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1`（含 FFI 产物） |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`。

## 已知限制

- 真实 GUI 点击流已能稳定接受锚点并拟合漂移，但 `drift.bin` 实时写盘（每 4 次成功拟合）在本轮
  未凑满，仅由 selftest/单元测试覆盖；拟合 RMS 残差约 0.13 UV，锚点质量受标定/姿态偏移影响。
- 默认自适应眨眼在低睁眼开度（眯眼/向下看）时门控比例高；526 帧轨迹复核显示自适应
  415/526 与固定阈值 414/526 几乎一致，属于真实闭眼/半闭判定，不是自适应阈值 bug；
  `OPTIC_BLINK_FIXED=1` 仍可回退固定阈值。
- 多显示器仅实现主显示器识别与虚拟桌面矩形（本机单屏，未做双物理屏验证）；副屏点击会被拒绝。
- `OPTIC_ORT_SHRINK=1` 有脸场景未复测；`OPTIC_ORT_ARENA=off` 可降到约 37 MB 但 e2e p99 升到约 7.4 ms。
- 二次项注视特征需 OGCL v7 与重新标定，尚未实现；垂直精度仍是物理短板。
- USB 选择性暂停仍为启用（仅提示，未改系统设置）；长浸泡若遇采集卡顿可优先排查该项。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.14.zip`（30 个文件，22,768,009 B，sha256 `657f92c06e6c7336e9d8789637741033e114034d1e2156701fcbda2586c05f60`）并在旁边写入 `OpticBus-v1.1.14.zip.sha256`；
重新校验：`certutil -hashfile OpticBus-v1.1.14.zip SHA256` 或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.14.zip`。
