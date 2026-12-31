# OpticBus v1.1.11 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版聚焦**采集可信度与在线漂移治理**：新增眨眼/闭眼门控（闭眼不再输出伪注视，也不会被采进标定样本）、`--camera-formats` 原生格式枚举（实测相机最高 30 fps，无原生 60 fps）、点击流在线漂移锚点（协议 op 11 + 稳健 Theil-Sen 拟合）、`OPTIC_MF_DISABLE_CONVERTERS` 诊断开关；同时完成椭圆/Starburst 与 MediaPipe Iris 71 点 ONNX 离线评估（均否决）及 ORT arena 内存 A/B。

## 本轮变化（相对 v1.1.10）

| 主题 | 内容 |
| --- | --- |
| 眨眼/闭眼门控 | `eye_openness`（旋转不变眼裂开度）+ `eye_aspect_ratio`（标准 EAR）+ blendshape `eyeBlink` 联合门控；阈值 `EAR<0.20`、`EAR<0.27 && blink>=0.22`、`blink>=0.55`；命中时 `gaze_confidence=0`、`raw=(0,0)`、`uv=(0.5,0.5)`、滤波器复位，头姿与 blendshapes 保留；虹膜检测前 `EAR<0.20` 跳过经典虹膜并用眼角中心填充 blendshape 输入 |
| 标定/验证加固 | 宿主 `SubmitGazeSample` / `SubmitGazeAnchor` 与标定程序采样/稳定性/验证均要求 `gaze_confidence >= CALIB_MIN_CONFIDENCE`（不再回退人脸置信度），闭眼/降级帧不会被采进标定；轨迹新增 `gconf / blink / ear / ear2` |
| 原生格式枚举 | `optic-host --camera-formats` 通过 `GetNativeMediaType` 列出 subtype/尺寸/帧率/范围；本机 35 个格式最高 30 fps（1280×720 MJPG/NV12 30 fps，YUY2 1280×720 仅 8 fps） |
| 采集属性开关 | `OPTIC_MF_DISABLE_CONVERTERS=1` 在 AVP 关时可正常打开（v1.1.8 在 AVP 开时失败），但内存/延迟无收益（42.3–42.4 MB、e2e 2503.8/4071 µs vs 默认 2504.8/4036 µs），保留为诊断开关 |
| 在线漂移锚点 | `ControlOp::SubmitGazeAnchor = 11`（复用 `target_uv`/`frame_timestamp_us`，布局不变，未知 op 12/255 拒绝）；客户端 `submit_gaze_anchor`；宿主累计最多 64 锚点，达到 8 个用 `DriftCorrection::fit_robust`（Theil-Sen 中位斜率/截距 + 内点最小二乘）刷新并写入 `drift.bin`；宿主 `--selftest` 增加 8 锚点真实管道往返 |
| 眨眼实景 | `--check` 276 帧中门控 131 帧（`gconf=0`），全部 `valid=1`、`raw=(0,0)`、`uv=(0.5,0.5)`、头姿非零；门控区间 534–783 / 3842–6028 / 7846–10845 / 15182–17693 ms，睁眼段 `gconf=1`；另一条轨迹复核闭眼段 101/101 命中、睁眼段 174 帧仅 1 帧误触 |
| 椭圆/Starburst 离线 | 新增 3 种径向边缘 + 椭圆拟合估计器：LOTO r1 28.1–28.6% / 47.7–48.9% 3/9、r2 14.9–15.9% / 32.4–33.1% 7/9、跨会话 24.4–27.0% / 38.5–42.1% 3/9，均劣于暗区质心（13.8% / 9.9%）；否决 |
| MediaPipe Iris 离线 | `iris_landmark_barracuda.onnx`（2,645,189 B，64×64 RGB，71+5 点）：LOTO r1 27.9% / 58.4% 4/9、r2 14.5% / 29.0% 8/9、跨会话 29.7% / 48.0% 3/9、30.3% / 55.6% 3/9；单眼 2.648 ms（p99 3.217 ms），双眼约 **5.30 ms/帧**（超 4 ms HeadEye 预算），模型 2.65 MB + 额外 ORT 会话超 0.8 MB 余量；否决 |
| BlazeGaze 调研 | WebEyeTrack 仅提供 Keras 3（912 KB）与 TF.js 权重（624 KB），无 ONNX；本机无 TensorFlow/Keras/tf2onnx；需要 3D 头姿管线与设备端 few-shot 个人化；本轮未评估，记录为后续候选 |
| ORT arena A/B | 默认共享 arena 42.2–42.4 MB / 26.5–26.7 MB、e2e 2504.8/4036 µs；`off` **38.0–38.5 MB / 22.6–22.9 MB**、e2e 3221.8/8027 µs（PASS 但更慢）；`per` 45.6–45.7 MB / 37.1 MB、e2e 2483.4/3826 µs；默认仍为共享 arena，`off` 可作低内存选项 |
| 测试 / 脚本 | 测试 178 → **182**（眨眼门控、稳健漂移、在线锚点、converter 开关解析各 1）；宿主 `--selftest` 增加锚点刷新/清除；`soak.ps1` 不变 |
| 文档 | `CHANGELOG.md`、`README.md`、`VERIFICATION.md` 第 16 章、`OPTIMIZATION.md` P0-10、`AGENT_GUARDRAILS.md`、`models/README.md`、工作区调研报告第 14 节 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720，AVP 默认关闭、真实 30 唯一帧/秒，`--camera-formats` 枚举原生格式）、ONNX Runtime CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 + 眨眼门控 / blendshapes / palm / hand）、调度加固、几何与滤波、注视标定 + 会话漂移校正（`drift.bin` 持久化 + 在线锚点）、4 槽 Seqlock 共享内存、命名管道租约仲裁（含 `SubmitGazeAnchor = 11`）、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` / `--camera-formats` |
| `onnxruntime.dll` | 极简构建 ORT 1.22.1（3,211,264 B，只加载 `.ort`），放在 exe 同目录；stock NuGet 1.22.1 仍可用但只能配 `.onnx` |
| `models/` | 6 个 ONNX 模型 + 对应 6 个 `.ort`：`face_mesh_192`（默认地标）、`face_landmarker_v2`（可选回退）、YuNet、blendshapes、palm、hand（权重不入库，需按 `models/README.md` 自备/转换） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2）、五个模型解码器 + mesh192 解码 + 经典虹膜 + `eye_openness`/`eye_aspect_ratio`/`blink_gated`、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准 + `DriftCorrection`（含 `fit_robust`）/`GazeMapping`、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器；标定与漂移便捷方法 + `submit_gaze_anchor`；`examples/minimal_client.rs` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格 |
| `apps/optic-gaze-calibrate` | 全屏 9 点 / `--dense` 15 点 / `--drift` 5 点 / `--drift-clear` / `--verify` / `--check`；闭眼/降级帧不采样、不显示准星；轨迹含 `gconf / blink / ear / ear2` |
| `scripts/` | `check.sh`、`install.ps1` / `uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1` |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`（zip 内已含 `optic-host.exe`、`optic-gaze-calibrate.exe`、
`optic-parallax-demo.exe`、极简 dll、6 个 `.onnx` + 6 个 `.ort`、脚本与文档）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **182 项通过**（client 9、core 74 + PnP 1、gaze-calibrate 8、host lib 72 + bin 3、demo 5、protocol layout 4、audit 6）；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿（宿主 `--selftest` 含 `drift.bin` 与在线锚点断言）。
- **原生格式**（`--camera-formats`）：35 个原生格式，最高 30 fps（1280×720 MJPG/NV12 30 fps，640×480 等 30/15 fps，YUY2 1280×720 仅 8 fps）。
- **最终 `--sla 120`**：120/120 有效，工作集 42.2–42.3 MB / 私有 26.5–26.6 MB / 20 线程，crop 92.8 / p99 366 µs，e2e 均值 **2438.4** / p50 2305 / p99 **3742** / max 6517 µs，interval 33314.0 µs（30.0 fps），PASS。
- **眨眼实景**：276 帧中门控 131 帧（`gconf=0`），全部 `valid=1`、`raw=(0,0)`、`uv=(0.5,0.5)`、头姿非零；门控区间 534–783 / 3842–6028 / 7846–10845 / 15182–17693 ms；睁眼段 `gconf=1`。阈值复核：闭眼段 101/101 命中、睁眼段 174 帧仅 1 帧误触。
- **`OPTIC_MF_DISABLE_CONVERTERS=1`**：工作集 42.3–42.4 MB / 私有 26.6–26.7 MB，e2e 2503.8 / p99 4071 µs，30.0 fps，PASS（无收益，保留诊断）。
- **ORT arena A/B**：默认共享 42.2–42.4 MB / 26.5–26.7 MB、e2e 2504.8/4036 µs；`off` 38.0–38.5 MB / 22.6–22.9 MB、e2e 3221.8/8027 µs；`per` 45.6–45.7 MB / 37.1 MB、e2e 2483.4/3826 µs。
- **在线锚点离线仿真**：基线 11.3% / 6/9；加合成漂移 12.0% / 6/9；9 锚点 + 2 误点击 3 次稳健拟合 10.6–10.8% / 7–9 命中；留一目标 11.9%。
- **离线评估否决**：椭圆/Starburst（LOTO r1 28.1–28.6% 3/9、r2 14.9–15.9% 7/9）与 MediaPipe Iris 71 点 ONNX（r1 27.9% 4/9、r2 14.5% 8/9；双眼 5.30 ms/帧；模型 2.65 MB）均不如现有暗区质心且超预算。
- **3600 帧浸泡（最终二进制）**：3582/3600 有效（99.50%）、464 检测帧 / 3136 关键点帧，crop 均值 119.2 / p99 449 / max 936 µs，e2e 均值 **2544.9** / p50 2359 / p99 **4129** / max 7411 µs，interval 均值 33332.0 µs（30.0 fps），verdict PASS；内存峰值 **42.8 MB 工作集 / 28.2 MB 私有 / 20 线程**（漂移 42.4→42.6 / 26.8→27.0），125.3 s 完成
- **USB selective suspend**：当前 AC/DC 均为启用（0x1）；未自动改系统设置，建议需要时手动关闭。FrameServer 注册表开关未改动。

## 已知限制

- 眨眼门控阈值来自单用户/单相机实测（闭眼开度 0.20–0.25、blink 0.23–0.38；睁眼 0.28–0.36 / 0.09–0.24）；不同人/眼镜/距离可能需要调整，极端眯眼或低头可能偶发门控。
- 默认仍为 30 个唯一帧/秒（`--camera-formats` 证实相机无原生 60 fps 模式）；`OPTIC_MF_AVP=1` 的 60 fps 是重复帧。
- 在线锚点需要客户端在点击时调用 `submit_gaze_anchor`；本轮完成协议/客户端/宿主/离线仿真，未做真实点击流实景测试。
- BlazeGaze 未评估（无 ONNX、缺 TensorFlow/Keras/tf2onnx、需要 3D 头姿与设备端个人化）；MediaPipe Iris 与椭圆拟合已否决。
- 45 MB 工作集默认 42.2–42.4 MB（余量 ~0.8 MB 浸泡峰值 44.2 MB）；`OPTIC_ORT_ARENA=off` 可降到 38.5 MB 但 e2e p99 升到 8 ms；`OPTIC_MF_AVP=1` 会回到约 50.6 MB。
- 漂移持久化 30 分钟 TTL 且绑定标定指纹；重新标定会清除 `drift.bin`。
- Windows 相机隐私 / FrameServer 栈（Windows.Media.dll 6.92 MB 等）仍加载，AVP 无法移除。
- 重负载下 14 ms p99 预算仍不保证成立；标定跨会话仍会漂移；垂直方向仍是物理短板；外观端到端模型未纳入交付。
- YUY2-only 相机（本机协商 NV12）、合盖 / S0ix、显示器身份哈希未复验。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.11.zip` 并在旁边写入 `OpticBus-v1.1.11.zip.sha256`
（`<sha256>  OpticBus-v1.1.11.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.11.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.11.zip`。
