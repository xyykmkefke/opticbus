# OpticBus v1.1.7 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版把 HeadEye 的地标模型从 478 点 Face Landmarker 换成 192×192 FaceMesh（468 点）+ 经典 CV 虹膜，**HeadEye 4 ms 目标达成**，同时实景注视精度和内存都变好。

## 本轮变化（相对 v1.1.6）

| 主题 | 内容 |
| --- | --- |
| 新默认地标 | `face_mesh_192.onnx`（468 点，192×192 NCHW RGB，探测 1.54 ms vs 原模型 4.88 ms）+ `optic-core::vision::iris_centre_from_luma` 经典虹膜（16 点眼轮廓裁剪 96×96 亮度网格，12 分位暗区质心 + 对比度门限）；`fill_synthetic_iris` 按 478 模型顺序（中心 + 右/上/左/下环）填 10 个虹膜槽供几何与 blendshape 使用。`OPTIC_FACE_MODEL=v2` 回退 478 点模型 |
| 优雅降级 | 虹膜检测失败（眨眼/极暗）时保留 PnP 头姿与 blendshape，只把视线标为不可用（`gaze_confidence=0`），不再整帧丢脸 |
| 实景延迟 | `--sla 120`：e2e 均值 **3.12 ms** / p50 2.97 / p99 **7.40 ms**（v1.1.6：7.89 / 7.77 / 12.06）；3 分钟浸泡 10800 帧：均值 **3.07 ms** / p50 2.97 / p99 **5.30 ms**（v1.1.6：6.18 / 5.92 / 10.17），crop 114.4 µs，60.0 fps，10798/10800 有效（99.98%） |
| 注视精度 | 新标定（54 样本 `COMMIT ok`）+ 同轮 `--verify`：**region hits 9/9、平均 7.4% / 最大 12.8%**（此前最好 8/9、10.8% / 18.4%；v1.1.6 8/9、13.4% / 25.6%） |
| 内存 | 浸泡峰值 **68.3 MB 工作集 / 54.6 MB 私有**（v1.1.6：75.2 / 64.7 MB），稳定在 54.2 / 53.3 MB；45 MB 仍未达（下一步 ORT 最小构建） |
| 离线依据 | 24 帧睁眼图 + 57 帧视线扫视：经典虹膜与 478 模型虹膜残差 1.1–1.3 px、运动范围与相位相关 0.99–1.00；108×2 帧 9 点仿真 LOTO 13.8% / 7/9、跨轮 16.2% / 8/9；回放 200 帧 HeadEye 2.98 ms（v2 6.21 ms） |
| 测试 / 脚本 | 测试 161 → **164**（mesh192 解码、合成暗盘虹膜检测、模型表切换）；`package.ps1` / `install.ps1` / CI 安装冒烟加入 `face_mesh_192.onnx`；`--check-models` 同时显示默认与回退地标模型状态 |
| 文档 | `VERIFICATION.md` 第 12 章、`OPTIMIZATION.md` P0-6、`models/README.md`、`AGENT_GUARDRAILS.md`、`README.md`、工作区调研报告第 10 节 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720@60）、ONNX Runtime CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 / blendshapes / palm / hand）、调度加固、几何与滤波、注视标定、4 槽 Seqlock 共享内存、命名管道租约仲裁、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` |
| `onnxruntime.dll` | 1.22.25（匹配 `ort 2.0.0-rc.10`，NuGet `microsoft.ml.onnxruntime` 1.22.1），放在 exe 同目录 |
| `models/` | 6 个 ONNX 模型：`face_mesh_192.onnx`（默认地标）、`face_landmarker_v2.onnx`（可选回退）、YuNet、blendshapes、palm、hand（权重不入库，需按 `models/README.md` 自备） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2）、五个模型解码器 + mesh192 解码 + 经典虹膜检测、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器（`latest` / `by_timestamp` / `wait_for_frame`）；`examples/minimal_client.rs` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格 |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--verify` 精度验证（带 3×3 区域命中）/ `--check` 实时准星 |
| `scripts/` | `check.sh`、`install.ps1` / `uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1` |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`（zip 内已含 exe、dll、6 个模型）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **164 项通过**；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿。
- **实景延迟**（`--sla 120`，1280×720@60 NV12 自动曝光）：crop 124.3 µs；e2e 均值 3117.8 µs / p50 2973 / p99 7400 / max 8332 µs；60.4 fps；PASS。
- **3 分钟浸泡**（10800 帧）：185.6 s、10798/10800 有效、60.0 fps、crop 114.4 µs、e2e 均值 3070.6 / p50 2965 / p99 5296 / max 9243 µs、PASS；内存峰值 68.3 MB 工作集 / 54.6 MB 私有，稳定 54.2 / 53.3 MB，30 线程。
- **注视标定**：9 点、54 样本 `COMMIT ok`；同轮 `--verify` **9/9 区域、平均 7.4% / 最大 12.8%**；活动标定即这份 mesh192 标定（v2 标定备份在 `~/.capy/work/calibration_v116_r1.bin`，切回 `OPTIC_FACE_MODEL=v2` 需重新标定或恢复）。
- **模型探测**：`face_mesh_192.onnx` 1.54 ms、blendshapes 0.73 ms、YuNet 1.65 ms、palm 5.06 ms、hand 1.55 ms、`face_landmarker_v2.onnx` 4.88 ms（回退时）。
- **离线回放**（`exp_auto.nv12` 200 帧）：mesh192 均值 2.98 ms（v2 6.21 ms）。

## 已知限制

- 45 MB 内存草图预算仍未达（峰值 54.6 MB 私有 / 68.3 MB 工作集）；下一步是 ORT 最小构建（只编所需算子）。
- 经典虹膜依赖暗区对比度：眨眼或极暗环境下不输出视线（保留头姿与 blendshape）；该降级路径尚未做故意眨眼实景测试。
- 切回 `OPTIC_FACE_MODEL=v2` 需要 478 模型文件并重新标定。
- 重负载下 14 ms p99 预算仍不保证成立（调度加固已显著缓解）。
- 标定跨会话会漂移；垂直方向仍是物理短板。
- YUY2-only 相机（本机协商 NV12）、合盖 / S0ix、显示器身份哈希未复验；托盘图标外观未人工目视确认。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.7.zip` 并在旁边写入 `OpticBus-v1.1.7.zip.sha256`
（`<sha256>  OpticBus-v1.1.7.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.7.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.7.zip`。
