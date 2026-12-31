# OpticBus v1.1.5 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。第三轮发布，汇总 v0.1.30–v0.1.34 与 v1.1.1–v1.1.5。

## 本轮变化（相对 v1.0.0）

| 主题 | 内容 |
| --- | --- |
| YUY2 端到端 | 宿主此前只在 NV12 时喂管线，YUY2-only UVC 相机会发布空遥测。现在 `optic_core::pixel::FrameRef` 统一 NV12/YUY2，管线、托盘循环、`--frames`/`--sla` 都接受两种格式；新增 `--yuy2 PATH W H [N] [--modality]` 离线回放；`FRAME_SLACK` 16 → 32 B（YUY2 AVX2 需要 24 B 行尾余量） |
| 工程门禁 | `cargo clippy --workspace --all-targets -- -D warnings` 0 警告（原 28），Linux 与 Windows CI 都跑 |
| 健壮性 | 五个模型解码器拒绝或清洗 NaN/Inf；一欧元滤波不被非有限输入污染；管道服务端在宿主停止后断开已连接客户端；标定 `from_bytes` 对非有限权重/倒置范围（即使 CRC 正确）报错 |
| 测试 | 137 → 159 项：标定字节 fuzz 与逐字节变异、退化地标、畸形张量、极端滤波输入、模态切换序列、ROI 接力过期、管道/租约错误路径、`wait_for_frame`、JSON 格式、区域统计、标定会话生命周期、相机模型偏移 |
| 几何基准 | `crates/optic-core/benches/geometry_pipeline.rs`（无 criterion）：每帧几何阶段 2.0 µs 均值 / 2.1 µs p99（预算 20 µs，基准内断言）；PnP 主导（1.3 µs）；修正 LM 收敛判据空分支并把相对改善阈值定到 1e-5（最坏情况 9.1 → 5.2 µs，夹具角度差不变） |
| 产品面 | `optic-host --status --json` 单行 JSON（手写，无 serde；空闲托盘宿主实测 `running:true`）；`optic-gaze-calibrate --verify` 增加 3×3 区域命中统计（`region hits h/9`）；`scripts/eval_gaze.py` 各评估行追加区域命中并提供 `--matrix-calib/--matrix-verify` 跨会话矩阵与 `--adopt-check` 采纳规则判定；`TelemetryReader::wait_for_frame(timeout)` |
| CI | Windows 任务校验 `--status --json`（无宿主时 `{"running":false}` + 退出码 1）与标定 selftest 的 `region_hits=9/9`；Linux 基准步骤同时跑像素与几何基准（含预算断言） |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720@60）、ONNX Runtime CPU 推理（YuNet / Face Landmarker / blendshapes / palm / hand）、几何与滤波、注视标定、4 槽 Seqlock 共享内存、消息模式命名管道租约仲裁、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` |
| `onnxruntime.dll` | 1.20.24（匹配 `ort 2.0.0-rc.9`），放在 exe 同目录 |
| `models/` | 5 个 ONNX 模型（见 `models/README.md`；权重不入库，需按说明自备） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2 8 像素内核，与标量逐位一致）、五个模型解码器（NaN/Inf 加固）、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器（`latest` / `by_timestamp` / `wait_for_frame`）；`examples/minimal_client.rs` 最小示例 |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格（6 帧驻留滞回） |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--verify` 精度验证（带 3×3 区域命中）/ `--check` 实时准星 |
| `scripts/` | `check.sh` 一键门禁、`install.ps1` / `uninstall.ps1`、`soak.ps1` 浸泡测试（实景 `--sla` 或 `-Replay <nv12>` 离线模式）、`eval_gaze.py` 离线模型评估（区域命中列 / 跨会话矩阵 / 采纳规则 / `--selftest`）、`package.ps1` 发布打包 |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或直接解压 zip 后运行 `scripts\install.ps1`（zip 内已含 exe、dll、模型）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` 159 项通过（`cargo test -p optic-core` 单独跑为 158 项，缺 1 项
  `ort_backend` 测试——workspace 里由 `optic-host` 的 `ort-backend` 特性统一打开）；`cargo clippy --workspace
  --all-targets -- -D warnings` 退出 0；`scripts/check.sh` 全绿；静态门禁扫描 release 二进制 PE 导入表（零网络符号）。
- **像素管线**（`cargo bench -p optic-core`，720p 单帧，600 次迭代均值）：
  NV12 → Face 148 µs / YuNet 295 µs / Palm 81 µs / Hand 117 µs；
  YUY2 → Face 170 µs / YuNet 337 µs / Palm 96 µs / Hand 133 µs（比标量回退快 2.8–3.3×）。
- **几何管线**（`cargo bench -p optic-core --bench geometry_pipeline`，600 次迭代）：PnP 头姿 1.3 µs、
  `head_euler_deg` 1.9 µs、视线角 / 世界注视 / 校准 `predict` / 一欧元滤波 / `RoiTracker` / `Engine::set_modality`
  均 ≤ 0.05 µs；每帧合计 **2.0 µs 均值 / 2.1 µs p99**（预算 20 µs，基准内断言）；最坏情况（地标与模型不一致，
  PnP 被拒走 2D 回退）5.2 µs（LM 阈值 1e-5 之前为 9.1 µs）。
- **离线回放浸泡**（`--nv12 exp_auto.nv12 1280 720 4000`，release + 真实模型）：22.7 s、5.7 ms/帧、
  p99 8.3 ms、工作集 53.4 → 53.6 MB、私有 54.8 → 55.0 MB，4000/4000 帧有效（conf 1.000）；可用
  `scripts\soak.ps1 -Replay <nv12>` 复现（800 帧：ws 53.5 → 53.6 MB、私有 53.9 → 53.9 MB）。
- **YUY2 回放对照**（同一 1280×720 帧 `exp_auto.nv12` / `exp_auto.yuy2`，release 宿主，3 次迭代）：
  NV12 conf 1.000、euler [5.1, -7.7, -5.5]、gaze [-0.038, -0.067]、uv [0.476, 0.524]、blendshape_max 0.745；
  YUY2 conf 1.000、euler [5.2, -7.5, -5.5]、gaze [-0.042, -0.061]、uv [0.474, 0.520]、blendshape_max 0.742
  （差异来自 4:2:0 与 4:2:2 的垂直色度网格）。`--modality guard` 置 `intruder_alert=1`，`--modality hand` 正常跑完。
- **推理**（`--probe-models 20`，4 intra 线程，v1.1.3 release 复测）：YuNet 1.78 / 2.20 ms（Guard / HeadEye）、
  Face Landmarker 4.65 ms、blendshapes 0.67 ms、palm 4.74 ms、hand landmarker 1.38 ms（v1.0.0 实测为
  1.68 / 4.38 / 0.63 / 4.19 / 1.27 ms，差异在轮间噪声内）。HeadEye 关键点帧约 5.2 ms（**超出 4 ms 目标**；
  int8 量化实测慢 2.5–6 倍已否决），Hand 4.2 / 1.3 ms（< 8 ms），Guard 1.7 ms。
- **延迟**（`--sla 60` 空闲机器，v1.0.0 实测）：crop 179.8 µs、e2e 5.56 ms 均值 / 10.26 ms p99、60/60 有效帧 → PASS。
  桌面负载下同一二进制 e2e 10.01 ms 均值 / 15.26 ms p99 → 门禁 FAIL（预算只在空闲机器成立）。
- **3 分钟实景浸泡**（`scripts/soak.ps1 -Frames 10800`，v1.1.4 release 宿主，第三轮）：185.7 s、10800 帧、
  **10794 帧有效遥测（99.9%）**、60.0 fps、无崩溃；crop 221.1 µs 均值 PASS；e2e 均值 **7.49 ms** PASS、
  p99 **15.6 ms** 超 14 ms → 门禁 FAIL（负载敏感）；内存 15–165 s 73.5–74.0 MB 持平，180 s 采样点 75.7 MB
  （+1.7 MB 阶跃，与第二轮峰值 75.1 MB 同量级）。
- **内存**（v1.0.0 实测）：HeadEye 73.1 MB 工作集 / 62.4 MB 私有（24 线程）、Guard 56.0 / 39.0 MB、宿主空闲 12.8 / 3.5 MB。
- **注视标定**（9 点、戴眼镜、`--verify` 五轮有效）：平均误差 13.7% / 19.9% / 16.6% / **9.9%** /
  **10.8%**（第三轮新标定，最大 18.4%）屏幕。**3×3 区域命中**：第三轮同轮 `--verify` **8/9**
  （仅左中 t3 v=0.325 擦边 1/3 边界；离线复核 11.4% / 8/9，LOTO 8.5% / 9/9）；用之前存的 run 11 标定去测
  今天的会话是 6/9、23.9% / 47.9%（离线复核 23.7% / 4/9 一致）——换会话/姿态可使结果偏移约一个区域。
  离线 8 对跨轮矩阵中 6 组 ≥ 8/9，两组降到 3/9。结论：**屏幕区域级可用**（同轮标定 8–9/9 命中），未达指针级。
  采纳规则自动化（`--adopt-check`）在 8 对矩阵上复核：所有候选特征集 reject，模型保持 base8 / OGCL v6 / k=0.5 / λ=1e-3。

## 已知限制

- HeadEye 4 ms 目标未达（~5.2 ms）：地标模型是瓶颈，量化与线程扫描都无解，需更小模型或 iGPU EP
  （DirectML 在禁用清单内）。
- 45 MB 内存草图预算在 ONNX Runtime CPU 下不可达（仅模型峰值就 47 MB 私有）。
- 延迟预算只在机器空闲时成立；桌面满载时 e2e 翻倍。
- 标定跨会话会漂移：第三轮同轮 `--verify` 区域 8/9、平均 10.8%，换用之前存的 run 11 标定降到 6/9、23.9%（离线 8 对跨轮矩阵中 6 组 ≥ 8/9，两组 3/9，见上）。
- 本机相机协商 NV12，YUY2 实景未测（用 `--yuy2` 回放同一帧代替）。
- 托盘图标外观与右键菜单未由人工目视确认（图标/菜单路径已在真实桌面验证）。
- 第三轮 `[live]` 项（3 分钟浸泡、带区域命中的 `--verify`、运行中宿主 `--status --json`）已完成，见上；
  YUY2-only 实景相机本机不可得（`--yuy2` 回放代替）。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.5.zip` 并在旁边写入 `OpticBus-v1.1.5.zip.sha256`
（`<sha256>  OpticBus-v1.1.5.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.5.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.5.zip`。
