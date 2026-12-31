# OpticBus v1.1.6 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。在 v1.1.5 基础上做了一轮**离线硬预算攻关**：升级 ONNX Runtime 1.20.24 → 1.22.25（`ort 2.0.0-rc.10`），新增 Windows 调度加固 `optic-host::sched`，实测桌面负载下 e2e p99 明显收敛；随后在用户在场时完成实景复验：3 分钟浸泡 10800 帧全部有效、e2e p99 **10.17 ms PASS**（v1.1.5 为 15.6 ms FAIL），新标定 + 同轮 `--verify` 区域命中 8/9。

## 本轮变化（相对 v1.1.5）

| 主题 | 内容 |
| --- | --- |
| 调度加固 | 新增 `crates/optic-host/src/sched.rs`，`main()` 第一行调用：关 EcoQoS（`SetProcessInformation(ProcessPowerThrottling)`）、`ABOVE_NORMAL_PRIORITY_CLASS`、主线程 `THREAD_PRIORITY_HIGHEST` + MMCSS `Games`/`AVRT_PRIORITY_HIGH`、`timeBeginPeriod(1)`、进程与线程 CPU 集绑到混合核的最高 `EfficiencyClass`（本机 i9-14900HX：class 1 = 逻辑 0–15 = 8 个带 SMT 的 P 核，class 0 = 16 个 E 核）。`OPTIC_SCHED=off\|normal\|high`（默认 high）、`OPTIC_SCHED_STEPS` 分步 A/B、`OPTIC_SCHED_LOG=1` 打印生效项；`SchedGuard` 在 drop 时还原 MMCSS 与定时器 |
| 运行时升级 | `ort`/`ort-sys` `=2.0.0-rc.9` → `=2.0.0-rc.10`（ONNX Runtime 1.22.x，需 `onnxruntime.dll` 1.22.x，实测 1.22.25）。适配 rc.10 API：`TensorRef::from_array_view`（零拷贝输入）、`ort::inputs!` 直接返回 vec、`Session::run(&mut self)`（管线用 `run_image_on(&mut self.engine, ..)` 拆分借用）、`try_extract_tensor`、`ValueType::Tensor { shape, .. }`；会话加 `with_prepacking(false)` |
| 探测刷新 | `--check-models` 现在匹配 `ort 2.0.0-rc.10`（1.22.x）；`--probe-models 60` 交错三次中位数：YuNet 1.97 → **1.65 ms**、Face Landmarker 5.32 → **5.14 ms**、blendshape 0.81 → 0.86 ms、palm 5.13 → **5.06 ms**、hand 1.64 → **1.55 ms** |
| 延迟（离线回放） | `--nv12 exp_auto.nv12 1280 720 200` 交错 A/B：空闲 p50 7.36 → **7.07 ms**、p99 12.21 → **11.13 ms**；12 进程 CPU 负载下 p50 13.73 → **11.13 ms**（−19%）、p99 20.92 → **16.22 ms**（−22%）。第二组独立复测同向（空闲 p99 10.56 → 8.72；负载 p50 14.07 → 11.11、p99 20.56 → 17.51） |
| 实景复验 | 3 分钟浸泡 10800 帧 100% 有效、60.0 fps、e2e 均值 6.18 ms / p99 10.17 ms **PASS**（v1.1.5：p99 15.6 ms FAIL）、内存持平；`--sla 120` PASS；新标定 54 样本 `COMMIT ok`，同轮 `--verify` 8/9 区域、13.4% / 25.6%；Guard PASS；手部左右手均正确 |
| 输出一致性 | 回放遥测与 v1.1.5 在所有原始字段一致（`conf 1.000`、`eye_raw_mm [36.3, 27.3, 384.2]`、`euler [5.4, -7.9, -5.5]`、`gaze [-0.036, -0.066]`、`uv [0.482, 0.532]`、`blendshape_max 0.722`）；仅 `eye_filtered_mm` 差 0.1 mm，同一二进制两次运行也会因回放喂墙钟时间戳而抖动 |
| 内存 | 200 帧 HeadEye 回放峰值：工作集 58.2 → 59.9 MB、私有 60.5 → 59.4 MB（噪声内）；45 MB 预算不变（仍不可达） |
| 测试 / 门禁 | 159 → **161** 项（新增 `sched` 模式解析与报告格式 2 项）；clippy 0；`scripts/check.sh` 全绿；release 二进制 PE 导入表仍无网络符号 |
| 文档 | `OPTIMIZATION.md` 新增 P0-5（调度加固 + ORT 1.22，含分步 A/B 与表）；`VERIFICATION.md` 新增第 10 章；`models/README.md`、`AGENT_GUARDRAILS.md`、`README.md` 更新运行时版本；工作区 `OpticBus-硬预算攻关调研报告.md` 追加实验结论 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720@60）、ONNX Runtime CPU 推理（YuNet / Face Landmarker / blendshapes / palm / hand）、调度加固、几何与滤波、注视标定、4 槽 Seqlock 共享内存、消息模式命名管道租约仲裁、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` |
| `onnxruntime.dll` | 1.22.25（匹配 `ort 2.0.0-rc.10`，NuGet `microsoft.ml.onnxruntime` 1.22.1），放在 exe 同目录 |
| `models/` | 5 个 ONNX 模型（见 `models/README.md`；权重不入库，需按说明自备） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2 8 像素内核，与标量逐位一致）、五个模型解码器（NaN/Inf 加固）、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器（`latest` / `by_timestamp` / `wait_for_frame`）；`examples/minimal_client.rs` 最小示例 |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格（6 帧驻留滞回） |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--verify` 精度验证（带 3×3 区域命中）/ `--check` 实时准星 |
| `scripts/` | `check.sh` 一键门禁、`install.ps1` / `uninstall.ps1`、`soak.ps1` 浸泡测试（实景 `--sla` 或 `-Replay <nv12>` 离线模式）、`eval_gaze.py` 离线模型评估、`package.ps1` 发布打包 |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或直接解压 zip 后运行 `scripts\install.ps1`（zip 内已含 exe、dll、模型）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **161 项通过**（`cargo test -p optic-core` 单独跑 160 项，缺 1 项
  `ort_backend` 测试——workspace 里由 `optic-host` 的 `ort-backend` 特性统一打开）；`cargo clippy --workspace
  --all-targets -- -D warnings` 退出 0；`scripts/check.sh` 全绿。
- **像素 / 几何基准**（`cargo bench -p optic-core`）：本版未改动内核，数字同 v1.1.5（NV12 → Face 148 µs /
  YuNet 295 µs / Palm 81 µs / Hand 117 µs；YUY2 170 / 337 / 96 / 133 µs；每帧几何阶段 2.0 µs 均值 / 2.1 µs p99）。
- **推理**（`--probe-models 60`，4 intra 线程，v1.1.5 与 v1.1.6 交错三次中位数）：
  YuNet 1.97 → 1.65 ms、Face Landmarker 5.32 → 5.14 ms、blendshape 0.81 → 0.86 ms、palm 5.13 → 5.06 ms、
  hand landmarker 1.64 → 1.55 ms。HeadEye 关键点帧约 6.2 ms（**仍超 4 ms 目标**），Hand 5.1 / 1.6 ms（< 8 ms），
  Guard 1.65 ms。
- **回放延迟**（`--nv12 exp_auto.nv12 1280 720 200`，交错 A/B，中位数）：

  | 条件 | 空闲 p50 | 空闲 p99 | 12 进程 CPU 负载 p50 | 负载 p99 |
  | --- | --- | --- | --- | --- |
  | v1.1.5 | 7.36 ms | 12.21 ms | 13.73 ms | 20.92 ms |
  | v1.1.6 `OPTIC_SCHED=off` | 7.37 ms | 11.92 ms | 13.85 ms | 21.09 ms |
  | v1.1.6 默认 high | **7.07 ms** | **11.13 ms** | **11.13 ms** | **16.22 ms** |

- **内存**：200 帧 HeadEye 回放峰值 59.9 MB 工作集 / 59.4 MB 私有（v1.1.5：58.2 / 60.5 MB）。
- **实景复验（v1.1.6，用户在场）**：`--frames 180` 180/180 有效；`--sla 120` e2e 均值 7.89 ms / p99 12.06 ms
  PASS；`--sla 60 --modality guard` PASS；**3 分钟浸泡 185.6 s、10800/10800 有效、60.0 fps、crop 178.7 µs、
  e2e 均值 6.18 ms / p50 5.92 ms / p99 10.17 ms（< 14 ms，PASS）、内存 74.7 → 75.1 MB 持平**；新标定 54 样本
  `COMMIT ok`，同轮 `--verify` **region hits 8/9、平均 13.4% / 最大 25.6%**（唯一失手为左上 t0 垂直偏 +0.249）；
  第二轮标定同轮 `--verify` 7/9、13.2% / 27.1%（底行垂直偏移），离线跨会话矩阵显示 r1 标定对两轮 verify 均 8/9、r2 对 r1 verify 仅 4/9，活动标定保持 r1；运行中宿主 `--status --json` 正常；手部实景左右手均正确（左手 `right 0 score 0.282`、右手 `right 1 score 0.948`）；标定模型保持 base8 / OGCL v6 / k=0.5 / λ=1e-3。

## 已知限制

- HeadEye 4 ms 目标未达（~5.1 ms 地标 + 0.9 ms blendshape + 裁剪）：量化更慢已否决；FaceMesh 192 小地标
  （468 点，探测快 2–3 倍）没有虹膜输出，需要另配虹膜方案且未在实景验证；Rust 重写 blendshape（32 M MACs）
  不划算；DirectML/iGPU EP 在禁用清单内。
- 45 MB 内存草图预算在 ONNX Runtime CPU 下不可达（仅模型峰值就 ~47 MB 私有，本版内存无变化）。
- 调度加固改善了负载下的 p50/p99（−19% / −22%），但重负载下 14 ms p99 预算仍不保证成立。
- YUY2-only 相机（设备协商 NV12）、合盖 / 显示器身份哈希未复验。
- 标定跨会话会漂移（v1.1.5 实测同轮 8/9、跨会话 6/9）。
- 托盘图标外观与右键菜单未由人工目视确认。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.6.zip` 并在旁边写入 `OpticBus-v1.1.6.zip.sha256`
（`<sha256>  OpticBus-v1.1.6.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.6.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.6.zip`。
