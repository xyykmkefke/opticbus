# OpticBus v1.3.0 发布说明

2027-01-01 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版为纯离线/无需用户在场批次：OGCL v8 垂直-眼睑交互特征、`OGST` v5 标定容器与 v7/v6 兼容、`eval_gaze.py` v8 镜像与 29 会话广覆盖验证。**未开摄像头、未重新标定、未做真实 GUI 点击或修改用户 `calibration.bin`**（用户已暂停在场验证部分）。v1.2.0 发布后曾完成一次实景 `--sla 120` 冒烟（120/120 有效、30.0 fps、e2e 均值 2529.3 / p99 3939 µs、PASS，既有 v6 标定未改动），本版没有新的实景测试。

## 本版变更（相对 v1.2.0）

| 主题 | 内容 |
| --- | --- |
| OGCL v8 | 统一 14 槽布局 `[1, wx, wy, wx², wy², wx·wy, look_x, look_y, blink, squint, brow, wy·blink, wy·squint, wy·brow]`，184 B；新拟合启用 11 个有效列（偏置 + 7 个基础特征 + 3 个垂直-眼睑交互项），二次槽保留但置零以直接映射 v7；7 个基础特征限幅、交互项由限幅后的世界注视与 blendshape 导出；`fit` 默认 v8 |
| 兼容读取 | `from_bytes` 兼容 v7（160 B，权重映射到统一布局前 11 槽、交互槽为 0）与 v6（136 B，8 个线性权重映射到对应槽位）；已加载 v6/v7 的 `to_bytes` 保持原字节/漂移指纹；`format_version()` 返回 8/7/6，`n_features()` 返回 14/11/8；新增 `CALIB_BYTES_V7` 与 `CALIB_FORMAT_VERSION_V7` |
| 标定容器 | `OGST` v5：184 B 槽位；兼容读取 v4（160 B 槽位，v7/v6 记录零填充并保留内层头/指纹）、v3（meta + v6）与 v2（无 meta + v6） |
| 离线评估 | `eval_gaze.py` 同步 v8 有效特征顺序与「基础列限幅→交互项重算」语义，新增 `--features v8`、v8 selftest 与 v8 候选标签；`--adopt-check` 判定 v8 通过旧采纳规则 |
| 测试 | 199 → **202**（core +2、host lib +1；v7 兼容、v8 交互拟合/限幅/往返/fuzz、`OGST` v4/v5 升级测试） |

## 离线验证结果

精确宿主语义（k=0.5，λ=1e-3，`scripts/eval_gaze.py` 与离线脚本一致）：

- **8 组跨会话矩阵**（`calib_lm7/8/9/11` × `verify_lm4/6`）：v8 LOTO **4/4** 改善、跨会话 **0/8** 变差（最差 delta **-0.06pp**，均值 **-1.91pp**）；区域命中 **66/72**（base8 59/72），LOTO **34/36**（base8 32/36）。`--adopt-check` 判定 **ADOPT**（better 4/4 runs、cross worse 0/8 pairs、worst delta -0.1%）。
- **关键跨会话对**：`calib_lm11 -> verify_lm6` 9.8%→**8.9%**（最差 24.8%，9/9）；`calib_lm11 -> verify_lm4` 23.3%（3/9）→**22.7%**（5/9）；`calib_lm8 -> verify_lm4` 23.0%（3/9）→**12.6%**（8/9）。
- **29 个 9 点录制会话广覆盖**：会话内 LOTO 均值 15.75%→**15.39%**（区域命中 228→**231**/261）；812 对全有序跨会话均值 30.14%→**29.28%**（区域命中 3499→**3655**/7308，p95 delta +6.31pp，最差 **+13.4pp**；v7 均值 29.04%、最差 +15.4pp）。
- **风险提示**：交互项系数在不同标定会话间波动较大，广覆盖中仍有会话对退化（最差 +13.4pp）；v8 未做实景复核，既有 v6/v7 标定继续可用，新标定建议用户在场时重新标定并 `--verify` 后再长期依赖。

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 采集（AVP 默认关闭、1 ms 定时器 + 每线程高分辨率等待定时器）、ORT CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 + 自适应眨眼门控 / blendshapes / palm / hand）、几何/滤波/标定（OGCL v8 默认 + v7/v6 兼容）、`OGST` v5 标定库、漂移 + 在线锚点、Seqlock 共享内存、命名管道租约（ops 1..=12）、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` / `--camera-formats` |
| `opticbus.dll` + `include/opticbus.h` | C ABI v1：`optic_reader_*` / `optic_client_*`（含 `submit_anchor` / `query_gaze_stats`） |
| `onnxruntime.dll` | 极简 ORT 1.22.1（3,211,264 B，只加载 `.ort`） |
| `models/` | 6 个 ONNX + 6 个 `.ort`（权重不入库，按 `models/README.md` 自备） |
| `crates/optic-core` | AVX2 裁剪、模型解码、经典虹膜、自适应眨眼、PnP 头姿、OGCL v8 岭回归（14 槽/11 有效列，v7/v6 兼容）、`DriftCorrection`、一欧元滤波、无脸降频、基准 |
| `crates/optic-client` | RAII 租约 + 无锁读取器、`submit_gaze_anchor`、`query_gaze_stats`、`ClickAnchorGate`（含 `dwell_progress`）、`acquire_lease_id` / `heartbeat_lease` / `release_lease` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域；`--anchors` 全局左键点击锚点（主屏 UV + 0.08 UV 停留/0.15 UV 点击距离 + `WAIT/HOLD/READY click` 小字） |
| `apps/optic-gaze-calibrate` | 9 点 / `--dense` / `--drift` / `--drift-clear` / `--verify` / `--check`；v8 拟合 + v7/v6 兼容读取 |
| `scripts/` | `check.sh`、`install.ps1`、`uninstall.ps1`、`soak.ps1`、`eval_gaze.py`（v6/v7/v8）、`package.ps1`（含 FFI 产物） |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`。

## 已知限制

- 本版未开摄像头：OGCL v8 新标定的实景精度、真实点击流触发 `drift.bin` 实时写盘、双物理显示器仍需用户在场时复核；用户现有 `calibration.bin`（v3/v6）保持可读且未改动。
- 广覆盖跨会话验证仍有退化（最差 +13.4pp），交互项系数波动大；v8 仅在离线矩阵与录制数据上通过采纳规则，不宣称全局优于 v7，也不宣称实景已验证。
- 多显示器仅有纯映射与合成矩形测试（本机单屏）；离线回放内存/线程（31 MB / 7 线程）不含 Media Foundation 采集栈。
- 默认自适应眨眼在低睁眼开度时门控偏高（526 帧轨迹复核为真实眯眼/向下看，自适应 415/526 vs 固定 414/526），`OPTIC_BLINK_FIXED=1` 可回退。
- USB 选择性暂停仍为启用（仅提示，未改系统设置）。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.3.0.zip`（30 个文件，22,780,581 B，sha256 `b048c9f12867b48b40431a58c526f0242a7df9f0f5f782aae9c8ae5934a0aca8`）并在旁边写入 `OpticBus-v1.3.0.zip.sha256`；重新校验：`certutil -hashfile OpticBus-v1.3.0.zip SHA256` 或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.3.0.zip`。已安装到 `%LOCALAPPDATA%\OpticBus\app` 并通过安装后 `--selftest` / `--check-models`。最终文件数/大小/SHA-256 记录在仓库 `README.md` 验收记录与 `.sha256` 文件。
