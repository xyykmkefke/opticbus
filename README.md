# OpticBus

> Windows 本地硬件视觉传感器总线中间件 · 纯计算静态库 `optic-core` + 单实例系统托盘宿主 `optic-host.exe` + 无锁客户端 SDK

## 目录

- [立项信息](#立项信息)
- [交付物](#交付物)
- [核心设计](#核心设计)
- [快速开始](#快速开始)
- [验收记录](#验收记录)
- [性能基准](#性能基准)
- [已知限制](#已知限制)
- [迭代记录](#迭代记录)
- [目录](#目录)
- [许可证](#许可证)

## 立项信息

| 项目 | 内容 |
| --- | --- |
| 项目名 | OpticBus |
| 版本 | v1.3.0（发布标签 `v1.3.0`；基线 `v1.0.0`） |
| 仓库位置 | 工作区根目录下的 `opticbus/`（Cargo workspace 根）；计划/总结/交接/验收/复查文档与 `screenshots/` 在工作区根 |
| 远端 | `origin` → `https://github.com/xyykmkefke/opticbus.git`（public） |
| 状态 | M1 纯算力内核、M2 宿主 IPC 与采集、M4 客户端 SDK 与视差演示、ORT 推理全链路已完成并实测（模型与 `onnxruntime.dll` 1.22.x 需自备，不入库）；HeadEye 默认 FaceMesh 192 + 经典虹膜 + ORT 极简 DLL（3.21 MB）+ `.ort` 模型 + 共享 CPU arena，相机默认关闭 Media Foundation AVP 后 v1.1.11 实景 e2e 均值 2.44 ms / p99 3.74 ms，**工作集 42.2–42.3 MB / 私有 26.5–26.6 MB（低于 45 MB 预算）**；注视支持 5 点会话漂移校正（`--drift`，`drift.bin` 跨重启 30 分钟）、15 点 `--dense`、托盘一键标定菜单与姿态偏移提示；v1.1.11 新增眨眼/闭眼门控、`--camera-formats`、在线点击流漂移锚点 `SubmitGazeAnchor`；v1.1.12 新增 `LID_CLOSED` 状态位、自适应眨眼基线、锚点新鲜度/残差/`QueryGazeStats`、`ClickAnchorGate` 与演示 `--anchors`、SLA 采集计数、C ABI（`opticbus.dll`）、多显示器主屏探测与旧标定键回退；v1.1.13 修复移除 1 ms 定时器导致的采集掉帧回归（亮光有脸 `--sla 120` 30.0 fps、e2e 均值 2.47 ms / p99 3.92 ms、工作集 42.4–42.5 MB / 26.6–26.7 MB / 20 线程）；v1.1.14 将演示点击锚点停留半径调到 0.08 UV 并加 `READY/WAIT` 指示（实景 24 锚点、漂移拟合生效 RMS 0.1318–0.1330 UV），3600 帧浸泡 3598/3600 有效、30.0 fps、e2e 2.68 ms / p99 4.71 ms、峰值 42.9 MB / 27.1 MB；v1.2.0 纯离线批次：OGCL v7 二次特征（160 B，v6 136 B 兼容读取 + `OGST` v4 兼容 v3/v2）、`drift.bin` 端到端持久化测试/自检、离线回放浸泡与 ORT A/B（有人脸 6000 帧 31.2/23.6 MB/7 线程、e2e 2.23 ms/p99 3.96 ms；默认配置最优）、演示 `HOLD/READY` 就绪提示、多显示器纯坐标映射与测试；v1.3.0：OGCL v8 垂直-眼睑交互特征（统一 14 槽/11 有效列，184 B；v7 160 B / v6 136 B 兼容 + `OGST` v5 兼容 v4/v3/v2）、8 组矩阵 LOTO 4/4 改善与跨会话 0/8 变差（区域 66/72）、29 会话广覆盖均值改善但最差 +13.4pp、`eval_gaze.py --features v8` 镜像；发布后实景复核（临时 LOCALAPPDATA，用户标定未动）：OGCL v8 新标定 9 点 `--verify` 9/9、均值 13.3%/最大 21.9%，真实点击流 8/12 锚点写出/刷新 `drift.bin`（46 B OGDR v1）且重启恢复 `gaze_drift_active`，`--sla 120` PASS（114/120 有效、30.0 fps、e2e 2.75 ms / p99 4.64 ms）；测试 **202** |
| 交付形态 | Rust workspace（`optic-protocol` / `optic-core` / `optic-host` / `optic-client` / `optic-parallax-demo`）；纯本地运行，零网络符号 |
| 平台 | Windows x86_64（`windows` 0.58）；`optic-protocol` / `optic-core` / 静态门禁可跨平台检查 |
| 许可证 | MIT（见 `LICENSE`） |
| 工作区文档 | 仓库内：`AGENT_KICKOFF.md`（第一轮计划与各轮状态）、`AGENT_GUARDRAILS.md`（红线与坐标系）、`VERIFICATION.md`（实测证据）、`OPTIMIZATION.md`（优化方案）；工作区根（仓库外）：`OpticBus-15小时自主工作计划.md` / `OpticBus-下一个15小时自主工作计划.md` / `OpticBus-第三个15小时自主工作计划.md` 及对应 `工作总结`、`OpticBus-交接全案-v1.1.5.md`、`OpticBus-构建验收报告.md`、`OpticBus-复查评估.md`、`OpticBus-硬预算攻关调研报告.md`、`screenshots/` |

## 交付物

### Rust workspace

| 路径 | 说明 |
| --- | --- |
| `crates/optic-protocol` | `#![no_std]` 零依赖冻结 ABI：`TelemetryMailbox`（原子头 + 4 槽 Seqlock）、`VisionTelemetry`、`FaceTelemetry`、`HandTelemetry`、管道控制请求/响应、SDDL 常量；`const` 尺寸断言 + 布局测试锁定偏移 |
| `crates/optic-core` | 纯算力内核：`pixel.rs` NV12/YUY2 → NCHW/NHWC 单遍仿射裁剪（16.16 定点坐标 + 8 位定点双线性 + BT.601；NV12 与 YUY2 的 NCHW/NHWC 路径都有运行时分派的 AVX2 8 像素内核，与标量逐位一致，YUY2 内核支持到 2.666× 下采样；`FrameRef` 统一两种像素格式供管线调用）、`models.rs` 模型资产表与布局探测、`vision.rs` 五个模型输出的纯函数解码器（含 `blendshape_gaze`：eyeLook* 通道合成的注视代理，`blendshape_calib_features`：+ blink/squint/brow 共 5 维标定特征；v1.1.11 `eye_openness` / `eye_aspect_ratio` / `blink_gated` 眨眼门控；v1.1.12 `BlinkBaseline` / `blink_gated_adaptive` 自适应基线）、`ort_backend.rs`（`ort-backend` feature：ORT 会话组 + 布局探测 + 4 intra 线程）、`filter.rs` 多通道一欧元滤波、`geometry.rs` IPD 反投影 / 6-DoF PnP 头姿（MediaPipe canonical face 16 点 + LM 迭代）/ 视线角 / 14 槽（11 有效列）列归一化岭回归校准（世界注视 = 眼内角 + 0.5×头姿，184 B `OGCL` v8 记录含 wy·blink / wy·squint / wy·brow 交互项，基础 7 特征限幅后重算派生项；兼容读取 160 B v7 二次记录与 136 B v6 线性记录）+ 会话漂移校正 `DriftCorrection`（逐轴伸缩+平移 4 参数，v1.1.11 起 `fit_robust` Theil-Sen 抗离群拟合）与 `GazeMapping`（基础标定未限幅预测 → 漂移 → 限幅）、`engine.rs` 互斥模态状态机、30 帧 ROI 接力与无脸检测降频（连续 10 次失败后 1/3 频率）、`benches/pixel_pipeline.rs` 与 `benches/geometry_pipeline.rs` 无 criterion 基准 |
| `crates/optic-host` | 单实例宿主：`lease.rs` 优先级租约仲裁、`ipc_shm.rs` 命名共享内存 Seqlock、`ipc_pipe.rs` 消息模式命名管道 + `GetNamedPipeClientProcessId` 身份 + 句柄等待式崩溃回收、`camera_mf.rs` Media Foundation 枚举/协商/曝光封顶/取帧（NV12 优先，YUY2 回退也走通全链路；AVP 默认关闭、失败回退开启，`OPTIC_MF_AVP` / `OPTIC_MF_SUBTYPE` / `OPTIC_MF_DISABLE_CONVERTERS` 可强制，`--camera-formats` 枚举原生格式；帧缓冲带 32 B 行尾余量）、`sched.rs` 调度加固（1 ms 定时器 + 每线程高分辨率等待定时器 `sleep_precise`）、`power.rs` USB 选择性暂停只读探测、`power.rs` 合盖与 S0ix 状态机、`power_notify.rs` 电源广播隐藏窗口、`calibration_store.rs` 校准落盘（`OGST` v5，184 B OGCL 槽位，兼容读取 v4（160 B 槽位，v7/v6）、v3（meta + v6）与 v2（无 meta + v6））、`gaze_calib.rs` 标定会话与 7 个管道 op（4 标定 + 2 漂移 + `SubmitGazeAnchor` 在线锚点，≥8 个锚点稳健拟合并持久化）+ `drift.bin` 持久化（46 B、30 分钟 TTL、标定指纹绑定）、`sla.rs` 延迟报告与门禁、`tray.rs` 托盘图标与右键菜单（重新标定 / 漂移校正 / 清除漂移校正 / 显示状态 / 退出）、`pipeline.rs` 推理管线（YuNet → Face Landmarker → 几何/滤波/标定 → blendshapes；v1.1.11 眨眼门控置 `gaze_confidence=0`、`raw=(0,0)`、`uv=(0.5,0.5)` 并复位滤波，保留头姿与 blendshape；v1.1.12 自适应基线并把门控帧并入 `LID_CLOSED`；palm → hand landmarker；多脸与 `intruder_alert`）、`main.rs`（`--selftest` / `--status [--json]`（含 `gaze.anchors/residual_uv`） / `--frames N` / `--sla N`（含 `capture` 计数行） / `--check-models` / `--probe-models` / `--camera-formats` / `--nv12` / `--yuy2` / 常驻托盘）；`--status --json` 手写单行 JSON，不依赖 serde） |
| `crates/optic-client` | RAII 租约守卫（Drop 自动释放、被抢占后心跳返回 false）、无锁遥测读取器、标定/漂移/锚点便捷方法（`submit_gaze_anchor` / `query_gaze_stats` / `commit_gaze_drift` / `clear_gaze_drift`）、`ClickAnchorGate`、无 RAII 的 `acquire_lease_id` / `heartbeat_lease` / `release_lease`；`crates/optic-ffi` 生成 C ABI `opticbus.dll` + `include/opticbus.h`；`examples/minimal_client.rs` 是最小接入示例（acquire → 读遥测 → 心跳 → 释放） |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗 + 端到端延迟读数；`--region` 用 `gaze_screen_uv` 高亮 3×3 屏幕区域（6 帧驻留滞回，防边界抖动）；`--anchors` 全局左键点击锚点（0.08 UV 停留 / 0.15 UV 点击距离 / 150 ms 帧龄 + 左上角 `WAIT/HOLD/READY click` 小字；副屏点击拒绝）；`--selftest` 无头校验视差方向、抖动统计与区域映射/滞回 |
| `apps/optic-gaze-calibrate` | 全屏 9 点（3×3）注视标定窗：头姿稳定性门限（≤1.5°/450 ms）后才采样、每点 6 帧 → 54 样本 → 11 有效特征 v8 拟合（14 槽布局）；`--dense` 15 点（5×3，90 样本，实验性）；`--drift` 5 点（角点+中心，30 样本）会话漂移校正；`--drift-clear` 无界面清除漂移；v1.1.11 起采样/验证要求 `gaze_confidence >= 0.5`、闭眼不显示准星，trace 行追加 `gconf / blink / ear / ear2`；实时距离引导（人脸宽度 px 目标 240–310、眼距 mm）、头姿偏差（±8°）与 `gaze_drift_active` / `gaze_pose_offset` 提示；`--verify` 只测不写标定并输出平均/最大误差百分比与 3×3 区域命中（`region hits h/9`，每个目标的 `VERIFY` 行带 `region=w->g hit=0/1`）；`--check` 仅显示实时十字准星；`--selftest` 跑状态机并验证网格/区域命中统计 |
| `tests/audit_static.rs` | 静态门禁：`cargo tree -e normal` 正常依赖图黑名单、清单依赖、源码禁用 API、PE 导入表与延迟导入扫描（对真实 `optic-host.exe` 生效） |
| `models/README.md` | 离线模型资产清单（权重与 `onnxruntime.dll` 不入库，见 `.gitignore`） |
| `scripts/check.sh` | 一键检查：全量测试、像素基准、release 宿主构建与 PE 门禁、宿主/演示/标定 `--selftest` |
| `scripts/soak.ps1` | 浸泡测试：跑 `optic-host --sla N` 并按间隔采样工作集/私有内存/线程数写 CSV，结束时打印漂移与 SLA verdict（`-Frames -IntervalSec -Modality -Csv -RequirePass`，会打开真实相机） |
| `scripts/package.ps1` | 发布打包：release 构建 → 全量测试 + PE 审计门禁 + 宿主自检 → 组装 `dist/OpticBus-v<ver>/`（exe + onnxruntime.dll + 6 个 .onnx + 6 个 .ort + 脚本 + 文档）→ zip + SHA-256（`-OutDir -Version -SkipBuild -SkipTests -NoZip`） |
| `scripts/eval_gaze.py` | 离线注视模型评估（Python + numpy + onnxruntime）：从标定/验证 dump 复算宿主同款特征（虹膜角 + 16 点 PnP 头姿 + blendshape + 14 槽 OGCL v8 岭回归（11 有效列：7 基础 + wy·blink/wy·squint/wy·brow），基础列限幅后重算派生项；`--features v6|v7|v8`），输出留一目标 CV、跨轮误差、候选特征集 / k / λ 扫描，每行带 3×3 区域命中 `region hits h/9`；`--matrix-calib ... --matrix-verify ...` 打印跨会话矩阵（误差 + 区域命中），`--adopt-check` 按采纳规则逐个候选给出判定；用于模型回归评估 |
| `scripts/install.ps1` / `uninstall.ps1` | 安装到 `%LOCALAPPDATA%\OpticBus\app`（exe + ORT DLL + 6 个 .onnx + 6 个 .ort）、开始菜单快捷方式、可选 `-Autostart`；卸载保留标定（`-All` 全删） |
| `.github/workflows/ci.yml` | Linux 任务跑协议/内核/审计门禁、ORT feature 编译、像素与几何基准、`eval_gaze.py` 语法检查与 `--selftest`（venv + numpy）；Windows 任务跑全量测试、release 构建、PE 门禁、宿主 `--selftest`/`--status`、演示与标定 `--selftest`、`install.ps1` 冒烟（桩资产 + 临时目录） |

### 工作区文档

| 文件 | 说明 |
| --- | --- |
| `AGENT_KICKOFF.md` | 第一轮 15 小时自主工作计划、里程碑状态与剩余动作（各轮计划归档在工作区根 `OpticBus-*15小时自主工作计划.md`） |
| `AGENT_GUARDRAILS.md` | 禁用依赖/API、协议冻结规则、坐标系约定、已核实的模型与运行时事实 |
| `VERIFICATION.md` | 测试、基准、真实摄像头采集与演示自检的实测输出 |
| `OPTIMIZATION.md` | 基于实测基线的性能与功能优化方案 |
| `RELEASE_NOTES.md` | 当前版本（v1.3.0）发布说明：交付内容、离线验证数据、已知限制、校验方法 |

## 核心设计

| 决策维度 | 最终锁定方案 |
| --- | --- |
| 运行形态 | 纯计算静态库 `optic-core` + 单实例系统托盘宿主 `optic-host.exe` |
| 模态并发 | 严格互斥模态槽（`Idle` / `Guard` / `HeadEye` / `Hand`），切换先 Drop 旧会话再建新会话 |
| 推理后端 | ONNX Runtime 纯 CPU（AVX2 + 绑核 + 调度加固），`ort 2.0.0-rc.10` → 需 `onnxruntime.dll` 1.22.x（v1.1.8 默认极简构建 3.21 MB，只加载 `.ort`；stock NuGet DLL 仍兼容 `.onnx`）；HeadEye 默认 `face_mesh_192`（468 点）+ 经典 CV 虹膜（`OPTIC_FACE_MODEL=v2` 回退 478 点模型）；环境共享 CPU arena（`OPTIC_ORT_ARENA=per\|off` 可调） |
| 视线与防窥 | 主操作者复用 Face Landmarker 虹膜 + 岭回归校准 + 会话漂移校正（stretch-translate，仅内存）；标定 v3 记录参考头姿/眼距，偏差触发 `gaze_pose_offset`；背景防窥用 YuNet 5 锚点 |
| 跨进程通信 | 命名共享内存 4 槽 Seqlock（`Local\OpticBus_Telemetry_v1`）+ 消息模式命名管道租约仲裁（`\\.\pipe\OpticBus_Control_v1`） |
| 安全边界 | DACL `D:(A;;GA;;;OW)(A;;GA;;;SY)` + 强制标签 `S:(ML;;NWNR;;;ME)`；管道客户端身份取自 `GetNamedPipeClientProcessId` |
| 像素与网络红线 | 零像素外泄、零网络符号；`tests/audit_static.rs` 扫描 release 二进制 PE 导入表 |

### 数据流（架构图）

```mermaid
flowchart LR
    CAM["UVC 相机<br/>MF 1280x720 NV12 / YUY2"] --> CROP["optic-core::pixel<br/>AVX2 仿射裁剪 + BT.601"]
    CROP --> ORT["optic-core::ort_backend<br/>ORT 1.22 纯 CPU · 4 intra<br/>YuNet / FaceMesh 192 + 虹膜 CV / blendshapes / palm / hand"]
    ORT --> DEC["optic-core::vision<br/>纯函数解码器"]
    DEC --> GEO["optic-core::geometry<br/>IPD 反投影 · 6-DoF PnP 头姿 · 视线角<br/>OGCL v8（14 槽/11 有效列）岭回归校准"]
    GEO --> FIL["optic-core::filter<br/>一欧元滤波"]
    FIL --> ENG["optic-core::engine<br/>互斥模态状态机 · 30 帧 ROI 接力"]
    ENG --> PUB["optic-host::ipc_shm<br/>4 槽 Seqlock 遥测<br/>Local OpticBus_Telemetry_v1"]
    PUB --> READER["optic-client::TelemetryReader<br/>无锁读取 latest / by_timestamp"]
    APPS["optic-parallax-demo · optic-gaze-calibrate<br/>或你的应用"] --> READER
    APPS -- "AcquireLease / Heartbeat / ReleaseLease<br/>QueryStatus / 标定与漂移 6 op" --> PIPE["命名管道<br/>pipe OpticBus_Control_v1"]
    PIPE --> LEASE["optic-host::lease<br/>优先级租约仲裁 Guard < HeadEye < Hand<br/>+ 句柄等待式崩溃回收"]
    LEASE --> ENG
    STORE["calibration_store<br/>OGST + CRC32<br/>LOCALAPPDATA OpticBus calibration.bin"] <--> GEO
```

### 客户端 SDK（`crates/optic-client`）

```rust
use optic_client::{OpticClient, TelemetryReader};
use optic_protocol::Modality;

let client = OpticClient::connect()?;                  // 控制管道，内部重试 ~500 ms
let status = client.query_status()?;                   // 当前 active modality / lease id
let mut lease = client.acquire(Modality::HeadEye)?;    // RAII：Drop 自动 ReleaseLease
let reader = TelemetryReader::open()?;                 // 共享内存
if let Some(t) = reader.latest() {                     // 无锁 Seqlock 读最新帧
    println!("{} {:?}", t.timestamp_us, t.faces[0].gaze_screen_uv);
}
if !lease.heartbeat()? { /* 被抢占或过期 */ }
lease.release();                                       // 也可等 Drop
```

完整可运行示例见 `crates/optic-client/examples/minimal_client.rs`（`cargo run -p optic-client --example minimal_client`）。

| API | 作用 |
| --- | --- |
| `OpticClient::connect()` / `connect_to(pipe)` | 连接 `\\.\pipe\OpticBus_Control_v1`（或测试管道） |
| `query_status()` | `QueryStatus` → `ControlResponse { status, active_modality, lease_id }` |
| `acquire(Modality)` → `LeaseGuard` | 申请租约：`OK` / `Yielded`（高优先级在持）/ `Busy`（同优先级他人持） |
| `LeaseGuard::heartbeat()` | 续约；宿主 2 s 无心跳回收，被抢占/过期返回 `false` |
| `LeaseGuard::release()` / `Drop` | 显式释放或离开作用域自动释放 |
| `LeaseGuard::start_gaze_calibration()` / `submit_gaze_sample(index, target_uv, ts)` / `commit_gaze_calibration()` / `clear_gaze_calibration()` | 标定四步（仅当前租约持有者被接受；`ts = 0` 配对最新帧） |
| `LeaseGuard::submit_gaze_anchor(target_uv, frame_timestamp_us)` | 在线漂移锚点（`SubmitGazeAnchor` op 11，`ts = 0` 取最新帧，要求 `gaze_confidence >= 0.5`；满 8 个锚点后稳健拟合并写 `drift.bin`） |
| `LeaseGuard::commit_gaze_drift()` / `clear_gaze_drift()` | 会话漂移校正：对当前会话已提交样本拟合逐轴伸缩+平移（≥5 样本、跨度 ≥0.25、增益 0.5–2.5），不改写已存标定；清除后回恒等映射 |
| `TelemetryReader::open()` / `open_name(name)` | 打开共享内存 `Local\OpticBus_Telemetry_v1` |
| `latest()` / `by_timestamp(ts)` / `status()` | 读最新帧 / 读 4 槽窗口内指定时间戳的帧 / `(protocol_version, modality, status_flags)` |
| `wait_for_frame(timeout)` | 阻塞等待直到出现比上一次返回更新的帧（超时返回 `None`，2 ms 轮询） |

遥测字段（`VisionTelemetry`，7360 B）：`timestamp_us`、`e2e_latency_us`、`face_count`、`hand_count`、
`intruder_alert`、`faces[4]`（`valid`、`confidence`、`eye_center_raw_mm` / `eye_center_filtered_mm`、
`head_euler_deg`、`gaze_raw_rad`、`gaze_screen_uv`、`gaze_confidence`、`blendshapes[52]`）、
`hands[2]`（`valid`、`is_right_hand`、`confidence`、`joints_3d[21]`）、`raw_face_landmarks[478][3]`。
状态字 `TelemetryMailbox::status` 打包 `(protocol_version: u16, modality: u8, flags: u8)`，flags 为
`MODALITY_YIELDED | LID_CLOSED | CAMERA_RECOVERING | GAZE_CALIBRATED`。

### 相对交接报告的修正（均已实测）

- 协议字符串常量修正为合法 Rust 转义；邮箱头改为原子（`magic` / 打包 `status` / `write_index`）；跨进程布尔字段用 `u8`；新增 `QueryStatus` 与 `frame_timestamp_us`。
- 根 `Cargo.toml` 兼作 `opticbus-audit` 包，使根目录 `tests/` 真正参与编译。
- `windows` features 补齐 `Win32_Media_DirectShow`、`Win32_System_SystemServices`、`Win32_System_LibraryLoader`、`Win32_Storage_FileSystem` 等。
- 弃用 `criterion`（硬依赖 `serde`，与 lock 门禁冲突），基准改为 `harness = false` 独立二进制。
- 校准持久化改为二进制 `OGST` 容器 + CRC32；模型固定 10 特征（含 blink/squint/brow 与 PnP 头姿），≥5 个可信样本即可拟合，特征按标定范围限幅。
- 内置摄像头偏移改为 `[0, H/2 - inset, 0]`（位于屏幕顶边下方）。

## 快速开始

```bash
# 1. 全量测试（192 项）
cargo test --workspace

# 2. 像素管线基准（release）
cargo bench -p optic-core

# 3. 构建宿主并自检；--status 查询正在运行的宿主（模态/租约/fps/遥测/标志位）
cargo build --release -p optic-host
target/release/optic-host.exe --selftest
target/release/optic-host.exe --status
target/release/optic-host.exe --status --json      # 单行 JSON：{"running":true,"modality":"HeadEye",...,"fps":59.8,"telemetry":{...}}

# 3b. 安装到 %LOCALAPPDATA%\OpticBus\app（exe + onnxruntime.dll + 6 个 .onnx + 6 个 .ort + 开始菜单快捷方式）
powershell -ExecutionPolicy Bypass -File scripts\install.ps1            # 加 -Autostart 注册开机自启
powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1          # 卸载（-All 连标定一起删）

# 4. 模型资产与推理探测（模型不入库，见 models/README.md）
target/release/optic-host.exe --check-models
target/release/optic-host.exe --probe-models 60
# 调度加固（默认 high）：OPTIC_SCHED=off|normal|high，OPTIC_SCHED_LOG=1 打印生效项，
# OPTIC_SCHED_STEPS=prio,threadprio,mmcss,cpus 只跑其中几步（用于 A/B）
# OPTIC_ORT_ARENA 默认 shared（环境共享 arena，同请求增长）；per=每会话独立 arena；off=关闭 arena（最低内存，p99 变差）
# OPTIC_FACE_MODEL=v2 回退到 478 点 face_landmarker_v2.onnx（默认 face_mesh_192.onnx）

# 5. 真实摄像头采集 N 帧（NV12 720p60 + 曝光封顶 + 裁剪 + ONNX 推理）；--modality head|guard|hand
target/release/optic-host.exe --frames 120
target/release/optic-host.exe --frames 30 --modality guard

# 5b. SLA 报告：crop / e2e / interval 分位 + 门禁判定（失败退出码 1）
target/release/optic-host.exe --sla 120
target/release/optic-host.exe --sla 60 --modality hand

# 5c. 离线回放一帧 NV12 / YUY2（无需相机）：--nv12|--yuy2 PATH W H [N] [--modality hand|guard]
target/release/optic-host.exe --nv12 frame.nv12 1280 720 60
target/release/optic-host.exe --yuy2 frame.yuy2 1280 720 60

# 6. 演示窗（需宿主运行）或无头自检；--region 是 3×3 注视区域模式（需先完成标定）
target/debug/optic-parallax-demo.exe --selftest
target/debug/optic-parallax-demo.exe
target/debug/optic-parallax-demo.exe --region

# 6b. 注视标定（需宿主运行）：9 点标定 / 15 点密集 / 5 点漂移校正 / 清除漂移 / 精度验证 / 实时准星
target/debug/optic-gaze-calibrate.exe --selftest
target/debug/optic-gaze-calibrate.exe
target/debug/optic-gaze-calibrate.exe --dense
target/debug/optic-gaze-calibrate.exe --drift
target/debug/optic-gaze-calibrate.exe --drift-clear
target/debug/optic-gaze-calibrate.exe --verify
target/debug/optic-gaze-calibrate.exe --check
# 诊断：OPTIC_CALIB_LOG=<path> 逐帧轨迹，OPTIC_CALIB_LANDMARKS=<path> 每次采样的 478 关键点

# 7. 最小客户端示例（需宿主运行）：租约 → 读遥测 → 释放
cargo run -p optic-client --example minimal_client

# 8. 一键检查
bash scripts/check.sh
```

发布包 `dist/OpticBus-v1.3.0.zip`（30 个文件，22,780,581 B，sha256 `b048c9f12867b48b40431a58c526f0242a7df9f0f5f782aae9c8ae5934a0aca8`）包含 `optic-host.exe`、`optic-gaze-calibrate.exe`、`optic-parallax-demo.exe`、`opticbus.dll`、`include/opticbus.h`、极简 `onnxruntime.dll`、6 个 `.onnx` + 6 个 `.ort`、脚本与文档；`scripts/install.ps1` 同时支持仓库根目录与解压后的 zip 目录（`-SourceDir` 可显式指定），托盘标定菜单依赖与宿主同级的 `optic-gaze-calibrate.exe`。

模型资产（不入库）：按 `models/README.md` 把 6 个 ONNX 文件放入 `models/`（`face_mesh_192.onnx` 为 HeadEye 默认地标，`face_landmarker_v2.onnx` 为可选回退）、把 `onnxruntime.dll` 1.22.x 放到 `optic-host.exe` 同目录，然后用 `optic-host --check-models` 核对（注意 Windows 11 自带的 `System32\onnxruntime.dll` 是 1.17，不匹配 `ort 2.0.0-rc.10`）。`OPTIC_FACE_MODEL=v2` 可切回 478 点地标模型。v1.1.8 的极简 DLL 只能加载 ORT 格式模型：用 ORT 1.22.1 的 `convert_onnx_models_to_ort --optimization_style Fixed --target_platform amd64` 把 6 个模型转成 `models/*.ort`（运行时优先用 `.ort`，缺失回退 `.onnx`），`--check-models` 会显示实际解析到的文件名；模型缺失时宿主仍可启动：遥测照常发布，只是 `faces[0].valid = 0`。

## 验收记录

- `cargo test --workspace`：**202 项通过**（protocol 4、core 80 + PnP 真实关键点回归 1、ffi 2、host lib 79 + bin 4、client 11、demo 7、gaze-calibrate 8、audit 6）；`cargo test -p optic-core --features ort-backend` 额外跑 ORT 后端测试（core 69 项）。`cargo clippy --workspace --all-targets -- -D warnings` 0 警告。
- 注视标定实测（1280×720 笔记本摄像头、戴眼镜、`--verify` 9 点，四轮有效）：平均误差 **13.7% / 19.9% / 16.6% / 9.9%** 屏幕（最大 22.8% / 30.6% / 32.4% / 23.1%），最终 k=0.5 世界注视模型 **9.9%**；模型为 8 特征世界注视（眼内角 + 0.5×头姿，blink/squint/brow 通道，`OGCL` v6），离线留一目标 CV 9.8–15.8%。垂直是物理短板（虹膜垂直信号被眼睑跟随压扁，轮间幅度差 20–30%），结论是“屏幕区域级”可用，未达指针级，详见 VERIFICATION 5d。
- 真实 Windows API 覆盖：`CreateFileMappingW` / `MapViewOfFile` 2 万帧并发无撕裂、消息模式命名管道双客户端抢占、`GetNamedPipeClientProcessId` 身份校验、`MFStartup` + `MFEnumDeviceSources`、真实子进程退出后租约自动回收。
- 真实模型推理（极简 ORT 1.22.1 DLL + `.ort`，`--probe-models 60`）：YuNet 512×288 1.40 ms、FaceMesh 192 1.48 ms、blendshape 0.71 ms、palm 192×192 4.31 ms、hand landmarker 224×224 1.31 ms；HeadEye 关键点帧约 2.4 ms（**4 ms 目标已达成**）。离线回放（`exp_auto.nv12` 600 帧 ×2，默认共享 arena）e2e 均值 2.59–2.67 ms / p99 4.67–5.07 ms，峰值 30.9 MB WS / 23.4 MB 私有（stock DLL + `.onnx`：2.46–2.47 ms / 4.3–4.5 ms，50.1–50.4 / 44.2–45.2 MB）。
- 真实摄像头：`USB2.0 HD UVC WebCam`，协商 `1280x720 @60fps NV12`；默认设备自动曝光（手动 `-6` 时画面平均亮度 Y=20，自动曝光 Y=80 且仍 60.3 fps）；人脸入镜 `--frames 180` 180/180 帧有效遥测；`--sla 120`（含关键点帧）crop 206.9 µs / e2e 7203 µs 均值（p99 11215 µs）/ 60.3 fps，verdict PASS。
- 托盘宿主：空闲工作集 12.8 MB / 私有 3.5 MB；加载 HeadEye 三会话 + 相机时 70.3 MB / 58.8 MB / 34 线程；`OpticBusTrayWindow` 存在，`WM_COMMAND` 退出命令使宿主干净退出。
- PE 门禁：`target/release/optic-host.exe` 导入表无 `WS2_32.DLL` / `WINHTTP.DLL` / `WININET.DLL` / `WSOCK32.DLL`。
- **v1.3.0 纯离线批次（2027-01-01，无需用户在场）**：OGCL v8 垂直-眼睑交互特征实现（统一 14 槽/11 有效列，184 B；v7 160 B 与 v6 136 B 兼容读取/保持指纹，`OGST` v5 兼容 v4/v3/v2）；离线精确语义验证 8 组矩阵 LOTO 4/4 改善、跨会话 0/8 变差（最差 -0.06pp、均值 -1.91pp），区域命中 66/72（base8 59/72）、LOTO 34/36（base8 32/36），`--adopt-check` 判定 ADOPT；`calib_lm11 -> verify_lm6` 9.8%→8.9%（9/9）、`verify_lm4` 23.3%（3/9）→22.7%（5/9）、`calib_lm8 -> verify_lm4` 23.0%（3/9）→12.6%（8/9）；29 个 9 点录制会话广覆盖 LOTO 均值 15.75%→15.39%（命中 228→231/261）、812 对跨会话均值 30.14%→29.28%（命中 3499→3655/7308，p95 delta +6.31pp，最差 +13.4pp；v7 均值 29.04%、最差 +15.4pp）。交互项权重跨会话波动仍大、最差跨会话仍可能退化；既有 v6/v7 标定继续可用。测试 **202**、clippy 0、`check.sh` 全绿。详见 `VERIFICATION.md` 第 21 章。
- **v1.3.0 发布后实景复核（2027-01-01，用户在场，临时 `LOCALAPPDATA`，正式标定未改动）**：在临时配置中新做 9 点 OGCL v8 标定（222 B、`OGST` v5、14 特征，sha256 `e3807c3b...`）并 `--verify` **9/9 区域、均值 13.3% / 最大 21.9%**（54 样本，日志 `~/.capy/work/live_v8_verify_trace.log`）；`optic-parallax-demo --anchors` 真实点击流累计 8 个锚点时写出 `drift.bin`（46 B、`OGDR` v1，残差 0.1104），11 个时只更新内存残差（0.1046，文件不变），12 个时重写文件（残差 0.1264），重启宿主并获取租约后 `gaze_drift_active` 从 `drift.bin` 恢复；安装版 `optic-host --sla 120` PASS（114/120 有效、30.0 fps、crop 138.8/508 µs、e2e 2749.3/4644 µs、gated 23/invalid 6/detect 19/landmark 101/iris_fail 18/gaps>50ms 0，日志 `~/.capy/work/sla_v130_live.log`）。本机仅一个物理显示器，双屏仍未验证。详见 `VERIFICATION.md` 第 22 章。
- **v1.2.0 纯离线收口批次（2027-01-01，无需用户在场）**：OGCL v7 二次世界注视特征实现（160 B，11 特征，v6 136 B 兼容读取/保持指纹，`OGST` v4 兼容 v3/v2）；离线验证 `calib_lm11 -> verify_lm6` 9.8%→**7.7%**（最差 24.8%→12.6%，9/9）、`verify_lm4` 23.3%（3/9）→**16.1%**（9/9），但完整 8 组矩阵仍混合（4/8 变差，最差 +8.3%），保留 v6 既有标定可用；`drift.bin` 新增无相机 e2e 单测（8 锚点写盘、每 4 个重写、重启/TTL/指纹/清除）且宿主 `--selftest` 12 锚点重载验证；离线回放浸泡 6000 帧（有人脸）mean 2232 / p99 3955 µs、31.2 MB WS / 23.6 MB 私有 / 7 线程、无泄漏；ORT A/B 4000 帧：默认 31.2/23.7 MB/7 线程 2238/4018 µs，`SHRINK=1` 无收益，`INTRA=2` 30.8/23.2 MB/5 线程 2406/4472 µs，`ARENA=off` 28.8/23.5 MB/7 线程 2749/8073 µs，保持默认；演示增加 `HOLD xx%` 就绪提示、`dwell_progress` 与门控 selftest，副屏点击拒绝；多显示器纯映射与合成矩形测试；测试 **199**、clippy 0、`check.sh` 全绿。详见 `VERIFICATION.md` 第 20 章。随后一次 v1.2.0 实景 `--sla 120` 冒烟 PASS：120/120 有效、30.0 fps、crop 均值 100.2 / p99 416 µs、e2e 均值 2529.3 / p99 3939 µs、gated 41/detect 4/landmark 116/iris_fail 0/gaps>50ms 0，既有 v6 标定未改动（日志 `~/.capy/work/sla_v120_live.log`）。
- **v1.1.14 点击锚点实景修复 + 3600 帧浸泡（2027-01-01，用户在场）**：实景诊断发现 `ClickAnchorGate` 的 0.04 UV 停留半径对真实注视抖动过严（10–12 s 重置 111–129 次，ready 帧仅 1.3–5.8%；录制 trace 上 0.04→0.08 UV ready 13.9%→43.4%）；演示 `--anchors` 改用 **0.08 UV** 停留半径（250 ms 停留、0.15 UV 点击距离、150 ms 帧龄不变）并增加 `WAIT`/绿色 `READY click` 指示。实景（临时 LOCALAPPDATA 新 9 点标定 `COMMIT ok`，真实标定未改动；`OPTIC_BLINK_FIXED=1` 隔离门控）真实桌面点击累计接受 **24 个锚点**，漂移拟合生效（`gaze_drift_active`，RMS 残差 **0.1318–0.1330 UV**），`--status --json` 输出 anchors/residual；`drift.bin` 实时写盘因成功拟合未凑满 4 次未触发，持久化由宿主 selftest/单测覆盖。**3600 帧亮光浸泡通过**：3598/3600 有效（99.94%）、30.0 fps、crop 106.6 / p99 436 µs、e2e **2,677.9 / p99 4,706 µs**、内存峰值 **42.9 MB / 27.1 MB / 20 线程**。测试 192→**193**（demo 新增 0.08 半径单测）、clippy 0、`check.sh` 全绿。观察：默认自适应眨眼在部分演示会话中门控偏高（82–100%）；后续 526 帧 ear/blink 轨迹复核显示 ear 中位 0.192、自适应 415/526 与固定阈值 414/526（79%）几乎一致，属真实低睁眼开度而非自适应 bug，未改自适应代码。详见 `VERIFICATION.md` 第 19 章。
- **v1.1.13 采集帧率修复（2027-01-01）**：恢复 `timeBeginPeriod(1)`（保留每线程高分辨率等待定时器 `sleep_precise`），修复 v1.1.12 移除 1 ms 定时器后 Media Foundation 采集在亮光有脸场景掉到 14.5 fps 的回归（同条件暂存 v1.1.11 为 30.0 fps）。修复后亮光有脸 `--sla 120`：120/120 有效、interval 均值 33,304.3 µs（**30.0 fps**）、crop 95.3 / p99 378 µs、e2e 均值 **2,470.6** / p99 **3,918** µs、gated 5/120、detect 4 / landmark 116 / iris_fail 1 / gaps>50ms 0，PASS；采样工作集 **42.4–42.5 MB** / 私有 **26.6–26.7 MB** / 20 线程。实景 `--check` 轨迹确认门控帧 `flags=0x2a`（`LID_CLOSED`）、`gconf=0`、`raw=(0,0)`、`uv=(0.5,0.5)`，睁眼帧 `flags=0x28`、`gconf=1`，睁眼段大部分不门控、闭眼段明显门控；真实 C 消费者用 msys64 `gcc` 编译链接 `opticbus.dll` 成功（`abi=1`、`sizeof(OpticTelemetrySummary)=80`、字段偏移一致）。测试 192、clippy 0、`check.sh` 全绿。仍未实景验证：真实 GUI 点击流（`--anchors`，v1.1.14 已补测）、双物理显示器、`OPTIC_ORT_SHRINK=1` 有脸场景。详见 `VERIFICATION.md` 第 18 章。
- **v1.1.12 可信度可见 + 自适应眨眼 + 锚点质量 + C ABI（2026-12-31）**：`LID_CLOSED` 在门控帧置位；自适应眨眼基线（90 帧 80 分位，阈值按基线缩放）；锚点 100 ms 新鲜度、RMS 残差、`QueryGazeStats=12`、每 4 个新锚点写 `drift.bin`，`ClickAnchorGate`（250 ms 停留/0.04 UV/0.15 UV 点击距离/150 ms 帧龄）与演示 `--anchors`；SLA `capture` 计数行与 USB 选择性暂停只读提示；命名管道 `PIPE_REJECT_REMOTE_CLIENTS` + 首实例 `FILE_FLAG_FIRST_PIPE_INSTANCE`；每线程高分辨率等待定时器替代 `timeBeginPeriod(1)`；无脸检测降频（暗帧 120 帧检测 120→46）；C ABI `opticbus.dll` + `include/opticbus.h`；主显示器 `MonitorFromPoint`/`GetMonitorInfoW` 与旧标定键回退。实景 `--sla 120` 时房间昏暗（画面平均亮度 28.9–29.8、7.5 fps、0/120 有效；已安装 v1.1.11 同条件同样 7.5 fps / 0 有效，非本版回归）：工作集 41.6 MB / 私有 26.4 MB / 19–20 线程，crop 109–112 / p99 366–407 µs，e2e 737–765 / p99 3160–3278 µs，PASS；ORT A/B：默认 41.6/26.4 MB/20 线程，`OPTIC_ORT_INTRA=2` 41.3/26.1 MB/18 线程，`=3` 41.6/26.3/19，`OPTIC_ORT_SHRINK=1` 41.8/26.5/20（无收益），`OPTIC_ORT_ARENA=off` 37.0/22.6 MB；`--status --json` 输出 `gaze.anchors/residual_uv`。离线：眨眼自适应回放 131/131（多 1 帧误门控），1.15× 开度下固定漏检 32/131、自适应 5/131；二次特征 `wx²,wy²,wx·wy` 在 verify_lm6 跨会话 11.5%→9.2%、最差 24.8%→12.8%，verify_lm4 23.9%→16.9% / 3/9→9/9，但需 OGCL v7 与重标，未采用。有脸实景项（自适应眨眼/点击锚点/有脸延迟）因画面昏暗未复验（v1.1.13 已复验自适应眨眼与有脸延迟/内存，点击锚点仍未实景）。详见 `VERIFICATION.md` 第 17 章。
- **v1.1.11 眨眼门控 + 原生格式枚举 + 在线漂移锚点（用户在场，2026-12-31）**：`--camera-formats` 枚举 35 个原生格式，最高 30 fps（1280x720 MJPG/NV12 @30、YUY2 1280x720 @8），无原生 60 fps。眨眼门控：`eye_openness` / `eye_aspect_ratio` + `blink_gated`（阈值 0.20 / 0.27 / 0.22 / 0.55），`--check` 276 帧中 131 帧门控（`gconf=0`、`valid=1`、`raw=(0,0)`、`uv=(0.5,0.5)`、头姿保留），睁开段 `gconf=1`；另一份 trace 闭眼段 101/101 门控、睁开段 1/174 误门控；标定/验证/锚点统一要求 `gaze_confidence >= 0.5`。在线锚点 `SubmitGazeAnchor`（op 11，客户端 `submit_gaze_anchor`）满 8 个用 Theil-Sen 稳健拟合写 `drift.bin`；离线模拟（9 锚点 + 2 误点）误差 10.6–10.8% / 7–9 区域。`OPTIC_MF_DISABLE_CONVERTERS=1` 可用但无收益；ORT arena A/B：`off` 降到 38.0–38.5 MB WS / 22.6–22.9 MB 私有但 e2e p99 ~8 ms，默认保持 shared（42.2–42.3 / 26.5–26.6 MB）。最终二进制 `--sla 120`：120/120 有效、crop 92.8 / p99 366 µs、e2e 均值 **2438.4** / p50 2305 / p99 **3742** / max 6517 µs、30.0 fps、PASS；3600 帧浸泡：3582/3600 有效（99.50%）、464 检测帧 / 3136 关键点帧，crop 均值 119.2 / p99 449 / max 936 µs，e2e 均值 **2544.9** / p50 2359 / p99 **4129** / max 7411 µs，interval 均值 33332.0 µs（30.0 fps），verdict PASS；内存峰值 **42.8 MB 工作集 / 28.2 MB 私有 / 20 线程**（漂移 42.4→42.6 / 26.8→27.0），125.3 s 完成, PASS。离线虹膜替代方案（椭圆/Starburst 径向边缘、MediaPipe Iris 71 点 ONNX 2.65 MB/5.30 ms 帧）均差于暗区质心，否决；BlazeGaze 仅 Keras/TF.js 权重且缺 TF 环境，未评估。详见 `VERIFICATION.md` 第 16 章。
- **v1.1.10 工作集达标 + 漂移闭环（用户在场，2026-12-31）**：相机默认关闭 Media Foundation AVP（失败自动回退开启，`OPTIC_MF_AVP=1` 强制旧行为）：`--sla 120` 工作集从 50.6–50.7 MB 降到 **42.2–42.3 MB（< 45 MB 预算）**、私有 26.5–26.6 MB、线程 19、模块 67→58（少 D3D10Warp/d3d11/msvproc/dxgi 等 9 个、13.25 MB 映像），e2e 均值 **2849.4** / p50 2733 / p99 **4741** µs PASS，120/120 有效。逐帧亮度差证实 AVP 开启的 60 fps 是视频处理器把 30 fps 每帧复制一份（180 帧中 90 帧与前一帧逐字节相同），AVP 关闭的 30 fps 每帧都是新的（0/179 重复）——真实信息率不变、CPU 约减半。漂移校正写入 `drift.bin`（46 B，30 分钟 TTL，标定指纹绑定），宿主重启后 `--status --json` 仍报 `gaze_calibrated + gaze_drift_active`（轨迹 flags `0x18,0x38`）；托盘 `CMD_DRIFT` 拉起标定程序、`CMD_DRIFT_CLEAR` 删除 `drift.bin`。离线 14 种虹膜中心估计器对比：现有暗区质心最好或并列（LOTO 9.9–13.8%），不改代码。3 分钟浸泡 10800 帧：400.9 s、10768/10800 有效（99.70%）、crop 均值 89.2 / p99 348 µs、e2e 均值 **2377.6** / p50 2241 / p99 **3938** / max 21022 µs PASS、**内存峰值 44.2 MB 工作集 / 28.5 MB 私有 / 20 线程**（工作集与私有均 < 45 MB，余量 0.8 MB）；最终二进制 `--sla 120` 复测 e2e 均值 **2404.2** / p99 **3751** µs PASS。详见 `VERIFICATION.md` 第 15 章。
- **v1.1.9 注视精度与漂移治理（用户在场，2026-12-31）**：9 点新标定（54 样本）→ `--drift` 5 点（30 样本，`DRIFT COMMIT ok`，标志 `gaze_calibrated + gaze_drift_active + gaze_pose_offset`，e2e 2.86 ms）→ 同会话 `--verify` **9/9 区域、均值 14.0% / 最大 19.8%**；`--dense` 15 点新标定（90 样本）单独 `--verify` 仅 **4/9、22.3%**，同会话再 `--drift` → `--verify` 恢复 **9/9、8.5% / 23.9%**（`--dense` 保留为可选实验模式，默认仍 9 点）。离线：头姿归一化/特征候选全部未过采纳规则（保留 `base8`）；MobileGaze MobileOne S0 外观模型 32–50% / 0–3 区域、6.4 ms、会话 +14 MB 否决；L2CS-Net 95.5 MB fp16 超内存预算否决。后续同会话回归：`--sla 120` e2e 均值 2560 / p99 4501 µs PASS；3 分钟浸泡 10800/10800 有效、e2e 2551 / 4327 µs PASS、内存峰值 52.6 MB 工作集 / 35.2 MB 私有；两次闭眼/遮眼实景测试中经典虹膜仍返回暗区中心，未触发降级路径（该路径由单元测试覆盖）；休息后重标（raw y 跨度 0.201 rad）9 点标定 + `--drift` 同会话 `--verify` **9/9、均值 7.4% / 最大 14.5%**（追平历史最好），当前存储标定即该轮。详见 `VERIFICATION.md` 第 14 章。
- **v1.1.8 实景（用户在场，2026-12-31，极简 ORT DLL + `.ort` + 共享 arena）**：`--frames 180` 180/180 有效；`--sla 120` **e2e 均值 2858 µs / p50 2755 / p99 4929 µs** PASS（`OPTIC_ORT_ARENA=per` 对照 2693 / 2586 / 4560）；**3 分钟浸泡 10800 帧 / 10799 有效（99.99%）/ 60.0 fps、crop 100.5 µs、e2e 均值 2690 µs / p50 2612 / p99 4549 / max 9612 µs PASS、内存峰值 51.3 MB 工作集 / 32.9 MB 私有（稳定 51.0→51.2 / 32.5→32.7，29 线程；v1.1.7：68.3 / 54.6 MB）**——私有内存低于 45 MB 预算，工作集仍高约 6 MB。`OPTIC_ORT_ARENA=off` 浸泡峰值 54.4 / 36.2 MB、e2e 2959 µs / p99 8184 µs（工作集未再降、p99 变差，不作默认）。同轮 `--verify` 用旧标定 6/9（22.2%），stock DLL + `.onnx` 对照同条件 7/9（16.6%）——是坐姿/标定漂移，非 ORT 极简构建回归（离线回放遥测逐位一致）。详见 `VERIFICATION.md` 第 13 章。
- **v1.1.7 实景（用户在场，2026-12-31，FaceMesh 192 + 经典虹膜默认）**：`--frames 180` 180/180 有效；`--sla 120` **e2e 均值 3.12 ms / p50 2.97 / p99 7.40 ms** PASS（v1.1.6 v2：7.89 / 7.77 / 12.06 ms）；新标定 54 样本 `COMMIT ok`，同轮 `--verify` **region hits 9/9、平均 7.4% / 最大 12.8%**（此前最好 8/9、10.8% / 18.4%）；**3 分钟浸泡 10800 帧 / 10798 有效（99.98%）/ 60.0 fps、crop 114.4 µs、e2e 均值 3.07 ms / p99 5.30 ms PASS、内存峰值 68.3 MB 工作集 / 54.6 MB 私有（v1.1.6：75.2 / 64.7 MB）**。详见 `VERIFICATION.md` 第 12 章。
- **v1.1.6 实景复验（用户在场，2026-12-31）**：`--frames 180` 180/180 有效；`--sla 120` e2e 均值 7.89 ms / p99 12.06 ms PASS；`--sla 60 --modality guard` PASS；手部实景左右手均正确（左手 `right 0 score 0.282` 42/180 有效、右手 `right 1 score 0.948` 131/180 有效）；**3 分钟浸泡 10800 帧 / 10800 有效 / 60.0 fps、crop 178.7 µs、e2e 均值 6.18 ms / p99 10.17 ms（PASS，上一轮 p99 15.6 ms FAIL）、内存 74.7 → 75.1 MB 持平**；新标定 54 样本 `COMMIT ok`，同轮 `--verify` **region hits 8/9、平均 13.4% / 25.6%**；第二轮标定同轮 verify 7/9、13.2% / 27.1%，离线矩阵显示 r1 标定跨会话更稳（两轮 verify 均 8/9，r2 对 r1 verify 仅 4/9），活动标定保持 r1；运行中宿主 `--status --json` 正常。详见 `VERIFICATION.md` 第 11 章。

## 性能基准

`cargo bench -p optic-core`（release，600 次迭代，60 次预热）：

| 路径 | 均值 | p50 | p99 |
| --- | --- | --- | --- |
| NV12 720p → FaceLandmarker 256×256 NHWC RGB | 148 µs | 149 µs | 158 µs |
| NV12 720p → YuNet 512×288 NCHW BGR | 295 µs | 299 µs | 366 µs |
| NV12 720p → Palm 192×192 NHWC RGB | 81 µs | 79 µs | 117 µs |
| NV12 720p → Hand 224×224 NHWC RGB | 117 µs | 116 µs | 174 µs |
| YUY2 720p → FaceLandmarker 256×256 NHWC RGB | 170 µs | 168 µs | 234 µs |
| YUY2 720p → YuNet 512×288 NCHW BGR | 337 µs | 334 µs | 408 µs |
| YUY2 720p → Palm 192×192 NHWC RGB | 96 µs | 95 µs | 109 µs |
| YUY2 720p → Hand 224×224 NHWC RGB | 133 µs | 129 µs | 380 µs |
| YUY2 720p → FaceLandmarker（紧切片，标量回退） | 501 µs | 503 µs | 542 µs |
| YUY2 720p → YuNet 512×288（紧切片，标量回退） | 1096 µs | 1104 µs | 1188 µs |
| NV12 720p → 1280×720 NCHW RGB（整帧，未用于生产） | 1866 µs | 1884 µs | 1969 µs |
| NV12 720p → FaceLandmarker（紧切片，标量回退） | 475 µs | 477 µs | 516 µs |

YUY2 内核（`crop_affine_yuy2_avx2`）比标量回退快 2.8–3.3×，与 NV12 内核相差约 15% 以内；下采样上限 2.666×
（色度窗口只覆盖到 `cx+5` 对，再大就回退标量），本机 1280×720 相机的 YuNet 全帧裁剪（2.5×）在 AVX2 路径内。

`cargo bench -p optic-core --bench geometry_pipeline`（纯计算几何链路，600 次迭代，60 次预热）：

| 阶段 | 均值 | p50 | p99 |
| --- | --- | --- | --- |
| PnP 头姿（`solve_head_pose`，16 点） | 1.3 µs | 1.3 µs | 1.6 µs |
| `head_euler_deg`（PnP + 2D 回退） | 1.9 µs | 1.9 µs | 2.0 µs |
| `gaze_angles` / `world_gaze_rad` | 0.05 / 0.03 µs | 0.1 / 0.0 µs | 0.1 / 0.1 µs |
| `GazeCalibration::predict`（11 特征） | 0.04 µs | 0.0 µs | 0.1 µs |
| 一欧元滤波（单通道 / 3 通道眼心 / 2 通道 uv） | 0.03 / 0.05 / 0.05 µs | 0.0–0.1 µs | 0.1 µs |
| `RoiTracker::next_action` / `Engine::set_modality` | 0.03 µs | 0.0 µs | 0.1 µs |
| **每帧几何阶段合计** | **2.0 µs** | **2.0 µs** | **2.1 µs** |
| 最坏情况：地标与模型不一致（PnP 被拒，走2D回退） | 5.2 µs | 5.2 µs | 5.5 µs |

每帧几何阶段 p99 2.1 µs，远低于 20 µs 预算（基准内断言）；除头姿外各步都在 0.1 µs 以下。
（LM 收敛阈值 1e-9 → 1e-5 后：最坏情况 9.1 → 5.2 µs，5 组真实地标夹具的迭代数 8.4 → 6.2、角度差不变，见 OPTIMIZATION P0-4。）

## 已知限制

- 模型与运行时**不入库**：`models/*.onnx` 与 `onnxruntime.dll` 1.22.x 需按 `models/README.md` 自备（缺失时宿主仍能跑，只发布空遥测）。
- 推理性能：HeadEye 默认 FaceMesh 192（1.48 ms）+ 经典虹膜（~0.05 ms）+ blendshape（0.71 ms）+ 裁剪 → 关键点帧约 **2.4 ms**，实景 `--sla 120` e2e 均值 2.86 ms / 浸泡 2.69 ms（**4 ms 目标已达成**）；回退的 478 点模型 `OPTIC_FACE_MODEL=v2` 仍约 6.2 ms。经典虹膜依赖暗区对比度，眨眼/极暗时只保留头姿与 blendshape、不输出视线。Hand 检测帧 4.3 ms、关键点帧 1.3 ms（< 8 ms）；Guard（YuNet）1.40 ms。
- 内存：HeadEye 三会话 + 相机时默认配置（AVP 关闭）实景 `--sla 120` 工作集 **42.2–42.3 MB** / 私有 **26.5–26.6 MB** / 19 线程，**工作集与私有内存均低于 45 MB 预算**；`OPTIC_MF_AVP=1` 时回到约 50.6 / 32.0 MB（视频处理器加载 D3D10Warp 等 9 个模块）。Windows 相机隐私 / FrameServer 栈（Windows.Media.dll 6.92 MB 等）仍会加载，AVP 无法移除。
- 采集帧率：本机传感器 1280×720 原生 **30 个唯一帧/秒**；默认 AVP 关闭时 `--sla` interval 如实报告 30.0 fps（每帧都是新画面）。`OPTIC_MF_AVP=1` 的 60 fps 时间戳由视频处理器复制帧得到（每两帧一帧与前一帧逐字节相同），真实信息率不变。`OPTIC_MF_SUBTYPE=nv12|yuy2|mjpg` 可强制子类型诊断（MJPG 无 AVP 时不可用）。
- 手部链路（palm → hand landmarker）实景双向验证：右手 `right 1 conf 0.537 score 0.949`；左手 `right 0 conf 0.992 score 0.016`、180/180 帧有效，21 点骨架与画面吻合。手快速移动或离开画面时检出会间歇，阈值保持 0.5。
- 推理时延在桌面 CPU 占用 90–100% 时会明显上升（演示窗状态行实测关键点帧 e2e 13–23 ms）。v1.1.6 的调度加固（关 EcoQoS、ABOVE_NORMAL、MMCSS Games、1 ms 定时器、绑到最高 EfficiencyClass 的 P 核；`OPTIC_SCHED` 可关）在 12 进程 CPU 负载下把离线回放 p50 降 19–21% / p99 降 15–22%（11.13 / 16.22 ms，v1.1.5 为 13.73 / 20.92），空闲时 p99 降 9–17%；v1.1.6 实景 3 分钟浸泡 e2e p99 10.17 ms PASS（上一轮 15.6 ms FAIL），但 14 ms p99 预算在重负载下仍不保证成立。
- 眨眼门控默认使用自适应基线（90 帧 80 分位；闭眼阈值 `clamp(0.625*base, 0.17, 0.25)`、半闭阈值 `clamp(0.84375*base, 0.24, 0.34)`，样本不足回退固定 0.20 / 0.27），但基线仍来自单用户/单摄像头数据，换人/眼镜/距离需按 `--check` trace 复核；`OPTIC_BLINK_FIXED=1` 可回退固定阈值。
- 在线锚点已加 100 ms 新鲜度、残差与 `QueryGazeStats`；v1.1.14 用临时新标定 + `OPTIC_BLINK_FIXED=1` 完成真实 GUI 点击流实景：演示 `--anchors` 配合 `READY click` 累计接受 24 个锚点、漂移拟合生效（RMS 0.1318–0.1330 UV）；v1.3.0 在临时 `LOCALAPPDATA` 中完成真实 GUI 点击流写盘与重启恢复实景：8 个锚点写出 46 B `drift.bin`（残差 0.1104），11 个仅更新内存残差（0.1046，文件不变），12 个重写文件（残差 0.1264），重启宿主并获取租约后 `gaze_drift_active` 从 `drift.bin` 恢复，正式标定未改动。v1.2.0 的无相机 e2e 单测（8 锚点写盘/每 4 个重写/重启/TTL/指纹/清除）与宿主 selftest 12 锚点重载验证继续覆盖边界。默认自适应眨眼在低睁眼开度时门控偏高（526 帧轨迹：自适应 415/526 vs 固定 414/526，属真实眯眼/向下看，非自适应 bug）。C ABI 已由真实 C 消费者编译链接 `opticbus.dll` 验证（v1.1.13，`abi=1`、摘要 80 B、偏移一致）；多显示器 v1.2.0 新增纯坐标映射与合成矩形单测（`point_in_monitor` / `primary_uv_from_point` / `virtual_screen_rect_from_monitors` / `monitor_index_at`），本机单屏，双物理屏仍未验证，演示副屏点击会被拒绝。
- v1.3.0 新标定默认 OGCL v8（14 槽/11 有效列，184 B；v7/v6 兼容读取）；离线 8 组矩阵通过旧采纳规则，但 29 会话广覆盖中交互项系数波动大、最差跨会话仍退化 +13.4pp（v7 为 +15.4pp）；发布后在临时配置中新标定 9 点 `--verify` 为 9/9、均值 13.3% / 最大 21.9%（已实景复核一轮，但跨会话广覆盖退化风险仍在）；既有 v6/v7 标定继续可用，建议用户在场时重新标定并 `--verify` 后再长期依赖；垂直精度仍是物理短板。v1.2.0 离线回放（有人脸）结论仍成立：`OPTIC_ORT_SHRINK=1` 无收益、`INTRA=2` 省 0.4–0.5 MB/2 线程但 p99 变差、`ARENA=off` p99 8073 µs，保持默认共享 arena + 4 intra。
- v1.1.13 已在亮光有脸场景复验：`--sla 120` 30.0 fps、120/120 有效、e2e 2,470.6 / p99 3,918 µs、工作集 42.4–42.5 MB / 私有 26.6–26.7 MB / 20 线程；`--check` 轨迹确认 `LID_CLOSED` 与自适应眨眼在真实人脸上生效（睁眼段大部分不门控，闭眼段明显门控）。v1.1.12 的暗光测试（7.5 fps、0/120 有效）曾掩盖 1 ms 定时器移除导致的采集回归，v1.1.13 已恢复并保留高分辨率等待定时器。在线漂移锚点已完成真实 GUI 点击流实景（v1.1.14 24 锚点漂移拟合生效；v1.3.0 8/12 锚点写出并刷新 `drift.bin`、重启恢复 `gaze_drift_active`）。本机摄像头无原生 60 fps 模式，`--sla` 的 30 fps 即真实信息率；`OPTIC_ORT_ARENA=off` 可把工作集降到约 38.5 MB，但 e2e p99 约 8 ms（默认 shared 更快）。USB 选择性暂停在当前电源方案中为开启（AC/DC 0x1），未改动；长浸泡若遇采集卡顿可优先排查该项。
- 托盘图标、右键菜单与退出路径已在真实桌面验证；v1.1.10 菜单新增 `重新标定（9 点）` / `漂移校正（5 点）` / `清除漂移校正`（启动同级 `optic-gaze-calibrate.exe`，已用 `WM_COMMAND` 实景验证拉起与清除），图标外观与鼠标点击未由人工目视确认。
- 9 点屏幕标定已由真人实景走过多轮（标定 + `--verify`，戴眼镜）：平均误差 13.7% / 19.9% / 16.6% / 9.9%，第三轮新标定同轮 `--verify` 为 **10.8% / 最大 18.4% / 区域命中 8/9**（旧标定跨会话 23.9% / 6/9），详见 VERIFICATION 5d 与 §9；精度受传感器限制（普通 720p 摄像头 + 眼镜），是“屏幕区域级”而非指针级。标定键为 `device_key(摄像头名, 主显示器接口路径哈希)`，显示器探测在本机代理会话里返回 None（键退化为摄像头名）。**v1.1.9 起跨会话/坐姿漂移由 5 点会话漂移校正缓解**（不改写已存标定；v1.1.10 起写入 `drift.bin` 跨重启保留 30 分钟，标定指纹不匹配或过期自动忽略，`OPTIC_DRIFT_PERSIST=0` 可退回纯内存；实测把 4/9 的 `--dense` 标定救回 9/9、8.5%），姿态/眼距偏差通过 `gaze_pose_offset` 状态标志提示；`--dense` 15 点实测不如 9 点（底排水平信号弱 + 采集期头姿漂移），仅作可选模式；外观端到端模型（MobileGaze / L2CS-Net）已离线评估，精度、延迟、内存均不达标，未采用。
- 演示窗已通过真实桌面截图验证：透明分层窗口、3 层卡片绘制与实时帧计数；接入 ORT 后层偏移随头部移动（`layer0 (-16.7,-17.5) → (7.7,21.1) px`）。
- 崩溃回收监视线程改为按租约 PID 持有进程句柄并阻塞等待，进程退出即唤醒回收（实测 8 µs–1.07 ms）。

## 迭代记录

| 版本 | 日期 | 内容 |
| --- | --- | --- |
| v1.3.0 | 2027-01-01 | OGCL v8 垂直-眼睑交互特征（统一 14 槽/11 有效列，184 B；v7 160 B / v6 136 B 兼容 + `OGST` v5 兼容 v4/v3/v2）+ `eval_gaze.py --features v8` 与精确语义离线验证（8 组矩阵 LOTO 4/4 改善、跨会话 0/8 变差、区域 66/72，ADOPT；29 会话广覆盖均值改善但最差 +13.4pp）+ v7/v6/v8 兼容/交互/限幅/fuzz/容器升级测试；测试 199→**202**；发布后实景复核（临时配置）：v8 新标定 `--verify` 9/9、13.3%/21.9%，点击流 8/12 锚点写出/刷新 `drift.bin` 并重启恢复，`--sla 120` PASS（114/120、30.0 fps、e2e 2.75 ms/p99 4.64 ms） |
| v1.2.0 | 2027-01-01 | 纯离线收口：OGCL v7 二次世界注视特征（160 B，v6 136 B 兼容 + `OGST` v4 兼容 v3/v2）+ `eval_gaze.py` v7 镜像与离线验证（lm11→verify_lm6 9.8%→7.7%、verify_lm4 23.3%→16.1%，8 组矩阵仍混合）+ `drift.bin` 无相机 e2e 持久化单测/宿主 12 锚点重载 selftest + 离线回放浸泡 6000 帧（2232/3955 µs，31.2/23.6 MB/7 线程）+ ORT A/B（默认最优，SHRINK 无收益、INTRA=2 省 0.4–0.5 MB/2 线程、ARENA=off p99 8073 µs）+ 演示 `HOLD/READY` 就绪与门控 selftest + 多显示器纯映射/合成测试；测试 193→**199** |
| v1.1.14 | 2027-01-01 | 点击锚点实景修复 + 浸泡：演示 `ClickAnchorGate` 停留半径 0.04→**0.08 UV**（250 ms 停留/0.15 UV 点击距离/150 ms 帧龄不变）并加 `WAIT`/绿色 `READY click` 指示；实景 0.04 UV ready 仅 1.3–5.8%，改后真实桌面点击接受 **24 个锚点**、漂移拟合生效（`gaze_drift_active`，RMS 0.1318–0.1330 UV）、`--status --json` 输出 anchors/residual（`drift.bin` 实时写盘未触发，selftest 覆盖）；**3600 帧亮光浸泡通过**：3598/3600 有效、30.0 fps、crop 106.6 / p99 436 µs、e2e **2,677.9 / 4,706 µs**、峰值 **42.9 / 27.1 MB / 20 线程**；新增 demo 单测，测试 192→**193**；观察：默认自适应眨眼部分会话门控偏高（82–100%），后续 526 帧 trace 复核自适应 415/526 vs 固定 414/526（ear 中位 0.192），属真实低睁眼开度非自适应 bug |
| v1.1.13 | 2027-01-01 | 采集帧率修复：恢复 `timeBeginPeriod(1)`（Drop 时 `timeEndPeriod(1)`）并保留每线程高分辨率等待定时器 `sleep_precise`，修复 v1.1.12 移除 1 ms 定时器导致 Media Foundation 采集在亮光有脸场景从 30.0 fps 掉到 14.5 fps 的回归；亮光有脸 `--sla 120` 120/120 有效、**30.0 fps**、crop 95.3 / p99 378 µs、e2e **2,470.6 / 3,918 µs** PASS、gated 5/120、工作集 **42.4–42.5 MB** / 私有 **26.6–26.7 MB** / 20 线程；实景 `--check` 确认门控帧 `flags=0x2a`（`LID_CLOSED`）与睁眼帧 `flags=0x28`；真实 C 消费者编译链接 `opticbus.dll` 通过（`abi=1`、摘要 80 B）；测试 192、clippy 0、`check.sh` 全绿；仍未实景验证：真实 GUI 点击流、双物理显示器、`OPTIC_ORT_SHRINK=1` 有脸场景 |
| v1.1.12 | 2026-12-31 | 采集可信度 + 可观测性 + 接入面：`LID_CLOSED` 门控状态位 + 自适应眨眼基线（90 帧 80 分位，闭眼/半闭阈值按基线缩放，`OPTIC_BLINK_FIXED=1` 可回退）+ 锚点 100 ms 新鲜度/残差/`QueryGazeStats=12`/每 4 个新锚点写盘 + `ClickAnchorGate` 与演示 `--anchors`（v1.1.14 演示停留半径调为 0.08 UV 并加 READY 指示）+ SLA `capture` 计数行与 USB 选择性暂停只读提示 + 命名管道 `PIPE_REJECT_REMOTE_CLIENTS`/首实例 `FILE_FLAG_FIRST_PIPE_INSTANCE` + 每线程高分辨率等待定时器替代 `timeBeginPeriod(1)`（v1.1.13 已恢复 1 ms 定时器修复采集回归）+ 无脸检测降频（暗帧 120 帧检测 120→46）+ `OPTIC_ORT_SHRINK`/`OPTIC_ORT_INTRA=2` A/B + C ABI `opticbus.dll`/`include/opticbus.h` + 主显示器 `MonitorFromPoint`/`GetMonitorInfoW` 与旧标定键回退；实景测试时画面昏暗（亮度 28.9–29.8、7.5 fps、0/120 有效，旧 v1.1.11 同条件一致），有脸项以离线轨迹/单元/selftest 覆盖；离线二次特征 `wx²,wy²,wx·wy` 显著改善 verify_lm6/lm4 但需 OGCL v7 未采用；测试 182→192 |
| v1.1.11 | 2026-12-31 | 采集可信度 + 在线漂移锚点：眨眼/闭眼门控（`eye_openness` / `eye_aspect_ratio` / `blink_gated`，门控帧 `gaze_confidence=0`、`raw=(0,0)`、`uv=(0.5,0.5)`、保留头姿与 blendshape；标定/验证/锚点要求 `gaze_confidence >= 0.5`）+ `--camera-formats` 原生格式枚举（35 个，最高 30 fps，无原生 60 fps）+ `OPTIC_MF_DISABLE_CONVERTERS` 诊断开关 + 在线点击流漂移锚点 `SubmitGazeAnchor`（op 11，客户端 `submit_gaze_anchor`，≥8 个用 Theil-Sen 稳健拟合并写 `drift.bin`）+ ORT arena A/B（`off` 38.5 MB 但 p99 ~8 ms，默认 shared）+ 离线否决椭圆/Starburst 与 MediaPipe Iris（2.65 MB / 5.30 ms）、BlazeGaze 缺环境未评估；实景 `--sla 120` 120/120 有效、e2e **2438.4 / 3742 µs** PASS、内存 42.2–42.3 / 26.5–26.6 MB；`--check` 眨眼门控 131/276 帧（闭眼 101/101、睁眼误门控 1/174）；3600 帧浸泡 3582/3600 有效、e2e **2544.9 / 4129 µs** PASS、内存峰值 **42.8 / 28.2 MB** / 20 线程；测试 178→182 |
| v1.1.10 | 2026-12-31 | 工作集达标 + 漂移闭环：漂移校正持久化 `drift.bin`（46 B、30 分钟 TTL、标定指纹绑定、`OPTIC_DRIFT_PERSIST` 可关）+ 托盘 `重新标定（9 点）` / `漂移校正（5 点）` / `清除漂移校正` 菜单 + 相机默认关闭 Media Foundation AVP（`OPTIC_MF_AVP` 可强制，失败自动回退，`OPTIC_MF_SUBTYPE` 诊断）；实景 `--sla 120` **工作集 42.2–42.3 MB / 私有 26.5–26.6 MB**（< 45 MB，AVP 开为 50.6 / 32.0）、e2e **2849 / 4741 µs** PASS；逐帧验证发现 AVP 开 60 fps 是 30 fps 每帧复制（90/179 重复），AVP 关 30 fps 无重复；漂移重启保持 + 托盘拉起/清除实测；14 种虹膜估计器离线对比保留暗区质心；测试 174→178 |
| v1.1.9 | 2026-12-31 | 注视漂移治理：5 点会话漂移校正（stretch-translate，`CommitGazeDrift`/`ClearGazeDrift` 协议 op + `gaze_drift_active`/`gaze_pose_offset` 标志，仅内存不改标定）+ 标定存储 v3（参考头姿/眼距元数据，兼容 v2）+ `--dense` 15 点 / `--drift` / `--drift-clear` + 实时距离/头姿引导；实景：9 点标定 + 漂移校正后 `--verify` **9/9、14.0%**；`--dense` 单独 4/9、22.3%，漂移校正后 **9/9、8.5%**；离线 C/D：头姿归一化/特征候选全否决、MobileGaze 32–50%/6.4 ms 否决、L2CS-Net 95.5 MB 超预算否决；测试 166→174 |
| v1.1.8 | 2026-12-31 | ORT 1.22.1 极简构建 `onnxruntime.dll`（3.21 MB，原 11.84 MB，−73%）+ 6 个 `.ort` 预优化模型（运行时优先 `.ort`、回退 `.onnx`）+ 默认共享环境 CPU arena（`OPTIC_ORT_ARENA=per\|off`）；实景 `--sla 120` **e2e 均值 2858 µs / p99 4929 µs**、3 分钟浸泡 **2690 / 4549 µs**、10799/10800 有效、**内存峰值 51.3 MB 工作集 / 32.9 MB 私有**（v1.1.7 68.3 / 54.6；私有已 < 45 MB，工作集仍差约 6 MB）；离线回放遥测与 stock DLL 一致；测试 164→166 |
| v1.1.7 | 2026-12-31 | HeadEye 默认地标换 `face_mesh_192.onnx`（468 点，探测 1.54 ms）+ 经典 CV 虹膜（暗区质心），`OPTIC_FACE_MODEL=v2` 可回退；眨眼/低对比优雅降级（保头姿与 blendshape、不报视线）；实景 `--sla 120` **e2e 均值 3.12 ms / p99 7.40 ms**（v1.1.6 7.89 / 12.06）、3 分钟浸泡 10798/10800 有效、**e2e 3.07 / 5.30 ms**、内存峰值 68.3 / 54.6 MB；新标定 + `--verify` **9/9 区域、7.4% / 12.8%**（此前最好 8/9、10.8% / 18.4%）；测试 164 |
| v1.1.6 | 2026-12-31 | 离线硬预算攻关 + 实景复验：`ort` rc.10 + ONNX Runtime 1.22.25（YuNet 1.97→1.65 ms、Face Landmarker 5.32→5.14 ms、palm 5.13→5.06、hand 1.64→1.55）；新增 `optic-host::sched` 调度加固（EcoQoS off / ABOVE_NORMAL / HIGHEST / MMCSS Games / 1 ms 定时器 / P 核 CPU 集，`OPTIC_SCHED` 可关）→ 12 进程负载回放 p50 13.73→11.13 ms、p99 20.92→16.22 ms，空闲 p50 7.36→7.07、p99 12.21→11.13；`with_prepacking(false)`；回放遥测与 v1.1.5 一致（`eye_filtered_mm` 仅 ±0.1 mm 计时抖动）；测试 159→161；内存不变（仍 > 45 MB）；实景项未重跑；**实景（用户在场）**：3 分钟浸泡 10800 帧全有效、60.0 fps、e2e 均值 6.18 ms / **p99 10.17 ms PASS**（上一轮 15.6 ms FAIL）、内存持平；`--sla 120` PASS（7.89 / 12.06 ms）；新标定 54 样本 `COMMIT ok`，同轮 `--verify` **8/9 区域、13.4% / 25.6%**（第二轮 7/9、13.2%；离线矩阵 r1 标定两轮 verify 均 8/9，保持 r1）；Guard PASS；手部左右手均正确 |
| v1.1.5 | 2026-12-31 | 第三轮实景验证（用户在场）：3 分钟浸泡 10800 帧 / 10794 有效 / 60.0 fps、crop PASS、e2e p99 15.6 ms FAIL（负载敏感）、内存持平；新标定后同轮 `--verify` **region hits 8/9、10.8% / 18.4%**（旧标定 6/9 / 23.9%，跨会话漂移）；运行中宿主 `--status --json` 实测 |
| v1.1.4 | 2026-12-31 | `soak.ps1 -Replay` 离线浸泡模式（不开相机，CSV + 漂移基线 2 s，实测 800 帧 ws 53.5 → 53.6 MB）；`unwrap/expect` 非测试代码审计（28 处全部为分配失败/固定切片/互斥锁毒化/前置判空）；模型探测刷新（YuNet 1.78–2.20 ms、Face Landmarker 4.65 ms、blendshapes 0.67 ms、palm 4.74 ms、hand 1.38 ms）；Linux CI 增加 `RUSTDOCFLAGS=-D warnings cargo doc` |
| v1.1.3 | 2026-12-31 | `eval_gaze.py --selftest`（仅 numpy：区域映射、岭回归拟合/预测与限幅、区域命中）并进 Linux CI（venv + numpy）；README 目录树与 AGENT_KICKOFF 第三轮状态更新 |
| v1.1.2 | 2026-12-31 | `eval_gaze.py --adopt-check`（矩阵上逐候选采纳判定，全部 reject）；空闲托盘宿主实测 `--status --json`（`{"running":true,...}`，退出码 0，托盘退出码 0）；`gaze_calib` / `pipeline` 4 项新测试（155 → 159） |
| v1.1.1 | 2026-12-31 | PnP LM 收敛阈值 1e-9 → 1e-5（每帧几何阶段 2.34 → 2.0 µs，最坏 9.1 → 5.2 µs，回放输出逐位不变）；`eval_gaze.py` 跨会话矩阵模式（误差 + 区域命中）；CI 校验 `--status --json` 与 `region_hits=9/9`；4000 帧离线回放浸泡（工作集 53.4 → 53.6 MB） |
| v1.1.0 | 2026-12-31 | 第三轮发布（汇总 v0.1.30–v0.1.34）：YUY2 相机端到端、clippy 0 并进 CI、解码/滤波/管道 NaN 加固与 12 项边界测试、几何管线基准（2.34 µs/帧）、`--status --json`、`--verify` 3×3 区域命中统计、`eval_gaze.py` 区域列、`wait_for_frame` |
| v0.1.34 | 2026-12-31 | `--status --json`；`--verify` 区域命中统计（`region hits h/9`）；`eval_gaze.py` 区域列（实测 calib11→verify6 9/9）；`TelemetryReader::wait_for_frame` |
| v0.1.33 | 2026-12-31 | `geometry_pipeline` 基准（每帧几何阶段 2.34 µs 均值 / 2.4 µs p99，预算 20 µs）；修正 PnP LM 收敛判据空分支 |
| v0.1.32 | 2026-12-31 | 解码器/一欧元滤波 NaN 加固；管道随停止标志断开；12 项边界与随机化测试（137 → 149） |
| v0.1.31 | 2026-12-31 | clippy 28 → 0 并进 CI（Linux 三包 + Windows 全 workspace） |
| v0.1.30 | 2026-12-31 | YUY2 相机端到端：`FrameRef` 统一两种像素格式、管线/托盘循环不再丢弃 YUY2 帧、`--yuy2` 离线回放、`FRAME_SLACK` 32 |
| v0.1.14 | 2026-12-30 | 左手实景验证（`right 0 conf 0.992 score 0.016`，180/180 帧）；左右手双向确认 |
| v0.1.13 | 2026-12-30 | 相机默认自动曝光（手动 -6 时 Y=20，自动 Y=80 且 60 fps）；实景 HeadEye 180/180 帧有效、`--sla 120`（含关键点帧）PASS；实景右手 `right 1 score 0.949` |
| v0.1.12 | 2026-12-30 | 修正左右手（非镜像帧不翻转，真实左手分数 0.021 → `is_right_hand 0`）；真实手部帧离线验证（palm → hand landmarker，21 点叠加吻合） |
| v0.1.11 | 2026-12-30 | 多脸与 Guard 防窥语义（`faces[0..4]`、`intruder_alert`）；模型目录优先取 exe 同级 `models/`；`--frames`/`--sla` 支持 `--modality` |
| v0.1.10 | 2026-12-30 | 崩溃回收改为按 PID 句柄阻塞等待（退出即唤醒，实测 8 µs–1.07 ms）；演示窗接入真实关键点后截图验证层偏移随头部移动（-16.7,-17.5 → 7.7,21.1 px） |
| v0.1.9 | 2026-12-30 | ORT 运行时接入：`optic-core::vision` 解码器、NHWC AVX2 裁剪、`optic-host::pipeline` 全链路（YuNet → Face Landmarker → 几何/滤波/标定 → blendshapes，palm → hand landmarker）、`--probe-models` / `--nv12` 模式；实测 HeadEye 5.8 ms（超 4 ms）、Hand 6.4 ms、e2e 2.0 ms（仅检测帧） |
| v0.1.8 | 2026-12-30 | 模型资产表拆到 `optic-core::models`；`optic-host --check-models` 探测 5 个模型文件与 `onnxruntime.dll` 版本 |
| v0.1.7 | 2026-12-30 | 读回 `MF_MT_FRAME_RATE` 实际帧率；`--sla` 增加有效帧率；客户端 `TelemetryReader::by_timestamp`；清理告警 |
| v0.1.6 | 2026-12-30 | 修复演示窗透明层（缺 `WS_EX_LAYERED`）与不持租约导致 `frames 0`；托盘循环 e2e 改为按帧测量 |
| v0.1.5 | 2026-12-30 | `ort-backend` 后端骨架（会话配置、输入布局探测、模态模型组，版本锁死 rc.9）；显示器身份哈希；客户端标定便捷方法 |
| v0.1.4 | 2026-12-30 | 托盘图标与右键菜单（模态提示、状态气泡、退出）；无 shell 时退回无托盘运行 |
| v0.1.3 | 2026-12-30 | `--sla N` 延迟报告与门禁判定；标定管道 4 个 op（配对/拟合/落盘/清除）+ 真实管道 selftest；修复 MF 守卫每帧释放 |
| v0.1.2 | 2026-12-30 | AVX2 8 像素裁剪内核（16 字节窗口 + `vpshufb`），256×256 裁剪 533 → 120 µs；采集缓冲 16 B 行尾余量 |
| v0.1.1 | 2026-12-30 | 接入 S0ix/合盖电源通知（隐藏窗口 + `PowerNotifier`）；修复旋转 ROI 负步长越界隐患并补测试 |
| v0.1.0 | 2026-12-30 | 初始仓库：修正后的冻结协议、纯算力内核与基准、宿主 IPC/采集/租约/崩溃回收/校准存储、客户端 SDK、视差演示、静态门禁与 CI |

## 目录

```text
opticbus/
├── Cargo.toml / Cargo.lock          # workspace + opticbus-audit 根包
├── LICENSE / README.md / CHANGELOG.md / RELEASE_NOTES.md
├── AGENT_KICKOFF.md / AGENT_GUARDRAILS.md
├── VERIFICATION.md / OPTIMIZATION.md
├── .github/workflows/ci.yml
├── .gitignore / .gitattributes / .editorconfig
├── models/README.md                 # 离线权重清单（*.onnx / *.dll 不入库）
├── scripts/
│   ├── check.sh                     # 一键门禁：测试 + 基准 + release 宿主 + PE 门禁 + 三个 selftest
│   ├── install.ps1 / uninstall.ps1
│   ├── soak.ps1                     # 3 分钟实景浸泡（--sla + 内存/线程采样）
│   ├── eval_gaze.py                 # 离线注视模型评估（CV / 跨会话矩阵 / 采纳规则 / --selftest）
│   └── package.ps1                  # 发布打包（zip + sha256）
├── src/lib.rs                       # 根包占位，仅承载 tests/
├── tests/audit_static.rs            # 禁用依赖 / 禁用 API / PE 导入表门禁
├── crates/
│   ├── optic-protocol/              # no_std 冻结协议
│   ├── optic-core/                  # 纯算力内核 + benches/{pixel_pipeline,geometry_pipeline}.rs
│   ├── optic-host/                  # 单实例托盘宿主 + IPC + 采集 + 管线
│   └── optic-client/                # 租约守卫 + 遥测读取器 + examples/minimal_client.rs
└── apps/
    ├── optic-parallax-demo/
    └── optic-gaze-calibrate/
```

## 许可证

MIT，见 `LICENSE`。
