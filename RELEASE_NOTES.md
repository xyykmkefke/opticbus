# OpticBus v1.1.8 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版换上 **ORT 1.22.1 极简构建 `onnxruntime.dll`（3.21 MB，原 11.84 MB）** + 预优化 `.ort` 模型 + 默认共享环境 CPU arena：实景延迟继续下降，**私有内存峰值从 54.6 MB 降到 32.9 MB（低于 45 MB 预算）**，工作集从 68.3 MB 降到 51.3 MB。

## 本轮变化（相对 v1.1.7）

| 主题 | 内容 |
| --- | --- |
| 极简 ORT | 从 ORT 1.22.1 源码 `--minimal_build extended --include_ops_by_config`（只编 6 个模型用到的算子，含 `com.microsoft` FusedConv/FusedGemm 与 `com.microsoft.nchwc` 布局算子）编出 `onnxruntime.dll` **3,211,264 B**（−73%）；补回上游 v1.22.1 缺失的 `cmake/external/onnx_minimal.cmake`（issue #25796） |
| `.ort` 模型 | 用 ORT 1.22.1 `convert_onnx_models_to_ort --optimization_style Fixed --target_platform amd64 --enable_type_reduction` 生成 6 个 `models/*.ort`；`models::model_path` 优先 `.ort`、缺失回退 `.onnx`（stock NuGet DLL 仍兼容）；`--check-models` 显示实际解析到的文件名。`--target_platform amd64` 必需，否则漏掉 NCHWc 融合，Conv 模型慢 3–7 倍 |
| 共享 arena | `ort_backend` 在 ORT 环境注册一个共享 CPU arena（`CreateArenaCfg` `kSameAsRequested` + `CreateCpuMemoryInfo` + `CreateAndRegisterAllocator`），三个会话共用；`OPTIC_ORT_ARENA=per\|session\|separate` 回每会话独立 arena，`off\|0\|false\|disable` 关闭 arena |
| 实景延迟 | `--sla 120`：e2e 均值 **2.86 ms** / p50 2.76 / p99 **4.93 ms**（v1.1.7：3.12 / 2.97 / 7.40）；3 分钟浸泡 10800 帧：均值 **2.69 ms** / p50 2.61 / p99 **4.55 ms**（v1.1.7：3.07 / 2.97 / 5.30），crop 100.5 µs，60.0 fps，10799/10800 有效（99.99%） |
| 内存 | 浸泡峰值 **51.3 MB 工作集 / 32.9 MB 私有**（稳定 51.0→51.2 / 32.5→32.7，29 线程；v1.1.7：68.3 / 54.6 MB）。**私有内存低于 45 MB 预算**；工作集（RSS）仍高约 6 MB（`OPTIC_ORT_ARENA=off` 短测峰值 47.4 MB，但浸泡 p99 升到 8.18 ms） |
| 离线依据 | 回放 600 帧 ×2 交替：极简 DLL + `.ort` + 共享 arena 峰值 **30.9 / 23.4 MB**、e2e 2.59–2.67 ms / p99 4.67–5.07 ms；stock DLL + `.onnx` 对照 50.1–50.4 / 44.2–45.2 MB、2.46–2.47 ms / 4.3–4.5 ms。遥测逐位一致（`gaze_rad [-0.150, 0.017]`、`euler [5.6, -5.1, -5.8]`、`blendshape_max 0.575`）；`--probe-models` YuNet 1.40 / FaceMesh 192 1.48 / blendshape 0.71 / palm 4.31 / hand 1.31 ms 与 stock 持平 |
| 测试 / 脚本 | 测试 164 → **166**（arena 模式解析、`model_path` 优先 `.ort`）；`package.ps1` / `install.ps1` 自动包含 `models/*.ort`；`.gitignore` 忽略 `models/*.ort` |
| 采集侧尝试 | `MF_READWRITE_DISABLE_CONVERTERS=1` 导致开相机 `0x80070057`（已回退）；`MF_SOURCE_READER_DISABLE_DXVA=1` 无收益（已回退） |
| 文档 | `VERIFICATION.md` 第 13 章、`OPTIMIZATION.md` P0-7、`models/README.md`（极简构建配方 + `.ort`）、`README.md`、`CHANGELOG.md`、工作区调研报告第 11 节 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720@60）、ONNX Runtime CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 / blendshapes / palm / hand）、调度加固、几何与滤波、注视标定、4 槽 Seqlock 共享内存、命名管道租约仲裁、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` |
| `onnxruntime.dll` | **极简构建 ORT 1.22.1（3,211,264 B，只加载 `.ort`）**，放在 exe 同目录；stock NuGet 1.22.1（文件版本 1.22.25，11.84 MB）仍可用但只能配 `.onnx` |
| `models/` | 6 个 ONNX 模型 + 对应 6 个 `.ort`：`face_mesh_192`（默认地标）、`face_landmarker_v2`（可选回退）、YuNet、blendshapes、palm、hand（权重不入库，需按 `models/README.md` 自备/转换） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2）、五个模型解码器 + mesh192 解码 + 经典虹膜检测、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器（`latest` / `by_timestamp` / `wait_for_frame`）；`examples/minimal_client.rs` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格 |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--verify` 精度验证（带 3×3 区域命中）/ `--check` 实时准星 |
| `scripts/` | `check.sh`、`install.ps1` / `uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1` |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`（zip 内已含 exe、极简 dll、6 个 `.onnx` + 6 个 `.ort`）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **166 项通过**；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿。
- **实景延迟**（`--sla 120`，1280×720@60 NV12 自动曝光，默认共享 arena）：crop 115.2 µs；e2e 均值 2858.0 µs / p50 2755 / p99 4929 / max 6140 µs；60.5 fps；PASS。
- **3 分钟浸泡**（10800 帧）：185.6 s、10799/10800 有效、60.0 fps、crop 100.5 µs、e2e 均值 2690.2 / p50 2612 / p99 4549 / max 9612 µs、PASS；内存峰值 **51.3 MB 工作集 / 32.9 MB 私有**，稳定 51.0→51.2 / 32.5→32.7 MB，29 线程。
- **离线回放**（`exp_auto.nv12` 600 帧 ×2）：极简 DLL + `.ort` + 共享 arena 30.9 / 23.4 MB、2.59–2.67 ms / p99 4.67–5.07 ms；per-session 34.1 / 33.8 MB、2.52–2.55 ms / 4.62 ms；arena off 28.2–31.9 / 22.1–25.1 MB、3.07–3.37 ms / 8.8–9.7 ms；stock DLL + `.onnx` 50.1–50.4 / 44.2–45.2 MB、2.46–2.47 ms / 4.3–4.5 ms。
- **模型探测**：YuNet 1.40 ms、FaceMesh 192 1.48 ms、blendshape 0.71 ms、palm 4.31 ms、hand 1.31 ms。
- **注视验证**：旧标定下同轮 `--verify` 6/9、22.2%；stock DLL + `.onnx` 同条件对照 7/9、16.6%——坐姿/标定漂移，非极简构建回归；v1.1.7 新标定同轮成绩 9/9、7.4%（活动标定未改）。

## 已知限制

- 45 MB 工作集（RSS）预算仍差约 6 MB（峰值 51.3 MB；私有内存 32.9 MB 已达标）。剩余大头是相机/MF 管线映射的 DLL 与缓冲（实景比回放多约 20 MB 工作集）；下一步可做的是 Rust 侧解码/采集替代或进一步精简会话。
- 经典虹膜依赖暗区对比度：眨眼或极暗环境下不输出视线（保留头姿与 blendshape）；该降级路径尚未做故意眨眼实景测试。
- 极简 `onnxruntime.dll` 只加载 `.ort` 模型，且为本地源码构建产物（配方见 `models/README.md`）；若用 stock NuGet DLL 需保留 `.onnx` 并可用 `OPTIC_FACE_MODEL=v2` 回退 478 点模型（需重新标定或恢复 v2 标定备份）。
- 重负载下 14 ms p99 预算仍不保证成立（调度加固已显著缓解）。
- 标定跨会话会漂移；垂直方向仍是物理短板。
- YUY2-only 相机（本机协商 NV12）、合盖 / S0ix、显示器身份哈希未复验；托盘图标外观未人工目视确认。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.8.zip` 并在旁边写入 `OpticBus-v1.1.8.zip.sha256`
（`<sha256>  OpticBus-v1.1.8.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.8.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.8.zip`。
