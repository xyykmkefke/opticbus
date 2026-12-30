# OpticBus v1.0.0 发布说明

2026-12-30 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720@60）、ONNX Runtime CPU 推理（YuNet / Face Landmarker / blendshapes / palm / hand）、几何与滤波、注视标定、4 槽 Seqlock 共享内存、消息模式命名管道租约仲裁、崩溃回收、电源通知、`--selftest` / `--status` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` |
| `onnxruntime.dll` | 1.20.24（匹配 `ort 2.0.0-rc.9`），放在 exe 同目录 |
| `models/` | 5 个 ONNX 模型（见 `models/README.md`；权重不入库，需按说明自备） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2 8 像素内核，与标量逐位一致）、五个模型解码器、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准、一欧元滤波、互斥模态状态机 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器；`examples/minimal_client.rs` 最小示例 |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格（6 帧驻留滞回） |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--verify` 精度验证 / `--check` 实时准星 |
| `scripts/` | `check.sh` 一键门禁、`install.ps1` / `uninstall.ps1`、`soak.ps1` 浸泡测试、`eval_gaze.py` 离线模型评估、`package.ps1` 发布打包 |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或直接解压 zip 后运行 `scripts\install.ps1`（zip 内已含 exe、dll、模型）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` 136 项通过（含 `--features ort-backend` 137 项）；`scripts/check.sh` 全绿；
  静态门禁扫描 release 二进制 PE 导入表（零网络符号）。
- **像素管线**（`cargo bench -p optic-core`，720p 单帧，600 次迭代均值）：
  NV12 → Face 148 µs / YuNet 295 µs / Palm 81 µs / Hand 117 µs；
  YUY2 → Face 170 µs / YuNet 337 µs / Palm 96 µs / Hand 133 µs（比标量回退快 2.8–3.3×）。
- **推理**（`--probe-models 60`，4 intra 线程）：YuNet 1.68 ms、Face Landmarker 4.38 ms、blendshapes 0.63 ms、
  palm 4.19 ms、hand landmarker 1.27 ms。HeadEye 关键点帧约 5.2 ms（**超出 4 ms 目标**；int8 量化实测慢
  2.5–6 倍已否决），Hand 4.2 / 1.3 ms（< 8 ms），Guard 1.7 ms。
- **延迟**（`--sla 60` 空闲机器）：crop 179.8 µs、e2e 5.56 ms 均值 / 10.26 ms p99、60/60 有效帧 → PASS。
  桌面负载下同一二进制 e2e 10.01 ms 均值 / 15.26 ms p99 → 门禁 FAIL（预算只在空闲机器成立）。
- **内存**：HeadEye 73.1 MB 工作集 / 62.4 MB 私有（24 线程）、Guard 56.0 / 39.0 MB、宿主空闲 12.8 / 3.5 MB；
  3 分钟浸泡 10800 帧（10772 有效，60.0 fps）工作集 73.6 → 73.7 MB，无泄漏。
- **注视标定**（9 点、戴眼镜、`--verify` 四轮有效）：平均误差 13.7% / 19.9% / 16.6% / **9.9%** 屏幕，
  最终 k=0.5 世界注视模型 9.9%（最大 23.1%）；离线跨轮预测 9.8% / 24.8%（`scripts/eval_gaze.py`）。
  结论：**屏幕区域级可用**（3×3 网格），未达指针级；剩余误差集中在左列。

## 已知限制

- HeadEye 4 ms 目标未达（~5.2 ms）：地标模型是瓶颈，量化与线程扫描都无解，需更小模型或 iGPU EP
  （DirectML 在禁用清单内）。
- 45 MB 内存草图预算在 ONNX Runtime CPU 下不可达（仅模型峰值就 47 MB 私有）。
- 延迟预算只在机器空闲时成立；桌面满载时 e2e 翻倍。
- 托盘图标外观与右键菜单未由人工目视确认（图标/菜单路径已在真实桌面验证）。
- 本轮新构建的 3 分钟实景浸泡复测（`scripts/soak.ps1`）待用户在场时执行。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.0.0.zip` 并在旁边写入 `OpticBus-v1.0.0.zip.sha256`
（`<sha256>  OpticBus-v1.0.0.zip`）；重新校验：`certutil -hashfile OpticBus-v1.0.0.zip SHA256`。
