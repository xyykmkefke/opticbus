# OpticBus v1.1.10 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版补齐**漂移治理闭环与 45 MB 工作集预算**：漂移校正跨重启持久化（30 分钟 TTL）、托盘直接启动标定/漂移校正/清除、相机默认关闭 Media Foundation 高级视频处理（AVP）使工作集从 50.6 MB 降到 **42.3 MB**；同时用逐帧亮度差证实 AVP 开启的“60 fps”是视频处理器把传感器 30 fps 每帧复制一份，默认关闭后真实信息率不变、e2e 更好、CPU 约减半。

## 本轮变化（相对 v1.1.9）

| 主题 | 内容 |
| --- | --- |
| 打包 / 安装 | `package.ps1` 同时构建并打包 `optic-gaze-calibrate.exe` 与 `optic-parallax-demo.exe`（托盘标定菜单需要同级标定程序）；`install.ps1` 支持从解压 zip 目录安装（回退查找同级 exe）并安装标定/演示程序，从解压 zip 实测 `install ok` |
| 漂移持久化 | `gaze_calib` 新增 `drift.bin`（与 `calibration.bin` 同目录）：46 B 记录（magic `OGDR`、version u16=1、设备 key u64、标定指纹 u32、drift x/y 各 2 个 f32、保存时间 u64、CRC32）；TTL 1800 s；标定指纹不匹配 / 过期 / 非有限 / 增益越界（[0.5, 2.5]）忽略；`reload()` 恢复，`commit()` / `clear()` / `clear_drift()` 删除，`commit_drift()` 写入；`OPTIC_DRIFT_PERSIST=0|off|false|disable` 可关（纯内存旧行为） |
| 托盘菜单 | 右键菜单新增 `重新标定（9 点）`、`漂移校正（5 点）`（`--drift`）、`清除漂移校正`（`--drift-clear`），分隔线后为 `显示状态` / `退出 OpticBus`；`calibrate_exe_path()` 定位宿主同级 `optic-gaze-calibrate.exe`，`launch_calibrate` 启动，`calibrate_args_for` 映射命令号 |
| 相机采集（45 MB 关键） | `OPTIC_MF_AVP` 默认关闭并在打开失败时自动回退开启；关闭后不再加载 D3D10Warp/d3d11/msvproc/dxgi 等 9 个模块（13.25 MB 映像），**工作集 42.2–42.3 MB（< 45 MB 预算）**、私有 26.5–26.6 MB、19 线程；新增 `OPTIC_MF_SUBTYPE=nv12\|yuy2\|mjpg` 诊断过滤 |
| 重复帧发现 | AVP 开：时间戳均匀 16.67 ms（读回 @60fps），但 180 帧中 **90 帧与前一帧逐字节相同**（亮度差 <0.05），其余 89 帧差值 ≥5 —— 视频处理器把 30 fps 传感器每帧复制一份凑 60 fps；AVP 关：30 fps 每帧都是新的（0/179 重复，差值 ~3.6）。NV12 / YUY2 / 手动曝光 `-6` 均不改变；MJPG 无 AVP 解码不可用（@30、0 有效帧） |
| 默认效果 | 真实信息率不变（30 个唯一帧/秒），工作集 42 MB、CPU 约减半、e2e 从 3154/5029 µs 降到 **2849/4741 µs**；`OPTIC_MF_AVP=1|on|true` 可强制旧行为（60 fps 时间戳 + 重复帧），`=0|off|false` 强制关闭（不回退） |
| 虹膜估计离线评估 | 2×108 帧标注数据上比较 14 种估计器（暗区质心基线、行带 0.35–0.65 / 0.40–0.70 / 0.42–0.58 / 0.44–0.56 / 0.40–0.60 / 0.38–0.62、暗像素比例 8/16/20、列 35–65、Daugman 梯度环带 2.5–6.5 / 2–5 / 3–7 / 4–9、x-暗/y-梯度混合、grad_hy_42_58）；≥1.0 s 稳定帧（每轮 32 帧）下基线 `dark` 最好或并列（LOTO r1 13.8%/27.6% 7/9、LOTO r2 9.9%/13.9% 9/9、r1→r2 16.2%/27.5% 8/9、r2→r1 30.5%/42.2% 3/9），梯度类 15–78%；不筛稳定帧（每轮 90 帧）全体退化到 15–45%。保留经典暗区质心，不改代码 |
| 测试 / 脚本 | 测试 174 → **178**（漂移持久化 1、托盘命令映射 1、AVP 环境解析 1、子类型过滤 1）；宿主 `--selftest` 增加 `drift.bin` 提交存在 / 清除删除断言；`soak.ps1` 注释说明 30 fps 下 10800 帧约 6 分钟 |
| 文档 | `CHANGELOG.md`、`README.md`、`VERIFICATION.md` 第 15 章、`OPTIMIZATION.md` P0-9、`AGENT_GUARDRAILS.md`、`models/README.md`、工作区调研报告第 13 节 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720，AVP 默认关闭、真实 30 唯一帧/秒）、ONNX Runtime CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 / blendshapes / palm / hand）、调度加固、几何与滤波、注视标定 + 会话漂移校正（含 `drift.bin` 持久化）、4 槽 Seqlock 共享内存、命名管道租约仲裁（含 `CommitGazeDrift` / `ClearGazeDrift`）、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` |
| `onnxruntime.dll` | 极简构建 ORT 1.22.1（3,211,264 B，只加载 `.ort`），放在 exe 同目录；stock NuGet 1.22.1（11.84 MB）仍可用但只能配 `.onnx` |
| `models/` | 6 个 ONNX 模型 + 对应 6 个 `.ort`：`face_mesh_192`（默认地标）、`face_landmarker_v2`（可选回退）、YuNet、blendshapes、palm、hand（权重不入库，需按 `models/README.md` 自备/转换） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2）、五个模型解码器 + mesh192 解码 + 经典虹膜检测、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准 + `DriftCorrection`/`GazeMapping`、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器（`latest` / `by_timestamp` / `wait_for_frame`）；标定与漂移便捷方法；`examples/minimal_client.rs` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格 |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--dense` 15 点 / `--drift` 5 点会话漂移校正（提示 "kept up to 30 min across restarts"）/ `--drift-clear` / `--verify` 精度验证（3×3 区域命中）/ `--check` 实时准星；实时距离与头姿引导、姿态偏移与漂移状态提示 |
| `scripts/` | `check.sh`、`install.ps1` / `uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1` |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`（zip 内已含 `optic-host.exe`、`optic-gaze-calibrate.exe`、
`optic-parallax-demo.exe`、极简 dll、6 个 `.onnx` + 6 个 `.ort`、脚本与文档，共 28 个文件）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **178 项通过**（client 9、core 72 + PnP 1、gaze-calibrate 8、host lib 70 + bin 3、demo 5、protocol layout 4、audit 6）；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿（含宿主 `--selftest` 的 `drift.bin` 提交存在 / 清除删除断言）。
- **AVP A/B（用户在场，2026-12-31，`--sla 120`）**：
  - AVP 开：工作集 50.6–50.7 MB / 私有 32.0–32.1 MB / 23–25 线程 / 67 模块；e2e 均值 3154.2 / p50 2953 / p99 5029 / max 14115 µs；interval 均值 16510 µs（60.6 fps 时间戳，含重复帧）。
  - AVP 关：工作集 **42.2–42.3 MB** / 私有 **26.5–26.6 MB** / 19 线程 / 58 模块；e2e 均值 3087.6 / p50 2951 / p99 4947 / max 7834 µs；interval 均值 33321 µs（30.0 fps）。
  - 默认关闭后复测：120/120 有效，crop 均值 114.9 / p99 415 µs，e2e 均值 **2849.4** / p50 2733 / p99 **4741** / max 6075 µs，interval 33306 µs（30.0 fps），verdict PASS；最终二进制复测：120/120 有效，crop 96.0 / 347 µs，e2e 均值 **2404.2** / p50 2259 / p99 **3751** / max 7273 µs，interval 33679.9 µs（29.7 fps），PASS。
  - 关闭 AVP 后不再加载 9 个模块：D3D10Warp 5,967,872 B、d3d11 2,486,272 B、msvproc 1,617,920 B、dxgi 1,318,912 B、uxtheme 696,320 B、directxdatabasehelper 393,216 B、powrprof 385,024 B、dxcore 303,104 B、UMPDC 86,016 B（合计 13,254,656 B ≈ 12.6 MiB 映像）。
- **重复帧验证**：AVP 开 180 帧（时间戳间隔 p10/p50/p90 均 16667 µs）中 90/179 帧与前一帧逐字节相同（亮度差 <0.05），其余 89 帧差值 ≥5；AVP 关 180 帧间隔 p50 32011 µs，0/179 帧重复（差值 ~3.6）。
- **子类型 / 曝光探测**（`--sla 60`）：AVP 关 NV12 30.1 fps、YUY2 30.0 fps、MJPG 协商 @30 且 0 有效帧；手动曝光 `-6` 下 AVP 关 NV12/YUY2 仍 30.0 fps、AVP 开 NV12 60.7 fps。
- **漂移持久化 + 托盘（用户在场）**：`--drift` 提交后 `drift.bin` 出现（46 B）；重启宿主后 `--status --json` 报 `gaze_calibrated + gaze_drift_active`，轨迹 flags `0x18,0x38`；托盘窗口存在；`CMD_DRIFT` 成功启动 `optic-gaze-calibrate.exe` 窗口；`CMD_DRIFT_CLEAR` 后 `drift.bin` 被删除；无残留进程（测试结束已清除漂移）。
- **3 分钟浸泡（10800 帧，默认 AVP 关）**：浸泡（`soak.ps1 -Frames 10800 -IntervalSec 5 -RequirePass`）：400.9 s，**10768/10800 有效（99.70%）**，interval 均值 36685.8 / p50 32058 / p99 80019 / max 101879 µs（27.3 fps effective，30 唯一帧/秒 + 偶发采集停顿），crop 均值 89.2 / p99 348 µs，e2e 均值 **2377.6** / p50 2241 / p99 **3938** / max 21022 µs，verdict PASS；内存峰值 **44.2 MB 工作集 / 28.5 MB 私有 / 20 线程**（漂移 42.7→43.0 / 27.0→27.2 MB）——工作集与私有内存均低于 45 MB 预算，工作集余量 0.8 MB。
- **虹膜估计离线**：14 种估计器在稳定帧（32 帧/轮）下基线 `dark` 最好或并列；梯度类 15–78%；不筛稳定帧（90 帧/轮）全体退化到 15–45%；保留现有经典暗区质心。

## 已知限制

- **默认输出为 30 个唯一帧/秒**（AVP 关闭，传感器原生上限）。v1.1.9 及更早版本报告的 60 fps 由 AVP 复制帧得到；如确需 60 Hz 时间戳可设 `OPTIC_MF_AVP=1`（代价：工作集回到约 50.6 MB、CPU 约翻倍、每帧重复一次）。
- 45 MB 工作集预算在默认配置下达成（42.3 MB / 私有 26.5 MB）；`OPTIC_MF_AVP=1` 或 Windows 相机隐私 / FrameServer 栈（Windows.Media.dll 6.92 MB 等）仍会使工作集超过 45 MB。
- 漂移持久化有效期 30 分钟（TTL），且与当前标定指纹绑定：重新标定 / 清除标定 / 清除漂移会删除 `drift.bin`；`OPTIC_DRIFT_PERSIST=0` 可退回纯内存。
- 托盘菜单的三个标定命令会启动标定程序，需用户面向摄像头完成采集；菜单外观未人工目视确认（命令路径由实景脚本验证）。
- `GAZE_POSE_OFFSET` 阈值来自单会话实测（yaw 3° / pitch 2.5° / roll 4° / 眼距 12%），是提醒而非门禁。
- `--dense` 15 点标定实测不比 9 点更准，仅作为可选实验模式，默认仍为 9 点。
- 经典虹膜依赖暗区对比度：普通闭眼仍返回暗区中心（眼睑/睫毛阴影超过对比度阈值），低对比/失焦才会触发降级（保留头姿与 blendshape）；降级路径由单元测试覆盖。
- 极简 `onnxruntime.dll` 只加载 `.ort` 模型，且为本地源码构建产物（配方见 `models/README.md`）；stock NuGet DLL 需保留 `.onnx` 并可用 `OPTIC_FACE_MODEL=v2` 回退 478 点模型。
- 重负载下 14 ms p99 预算仍不保证成立；标定跨会话仍会漂移（由会话漂移校正与姿态偏移提示缓解）；垂直方向仍是物理短板。
- 外观端到端模型已评估（MobileGaze / L2CS-Net）但精度、延迟、内存均不达标，未纳入交付。
- YUY2-only 相机（本机协商 NV12）、合盖 / S0ix、显示器身份哈希未复验。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.10.zip` 并在旁边写入 `OpticBus-v1.1.10.zip.sha256`
（`<sha256>  OpticBus-v1.1.10.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.10.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.10.zip`。
