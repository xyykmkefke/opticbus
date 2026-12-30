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
| 版本 | v0.1.1（发布标签 `v0.1.1`；基线 `v0.1.0`） |
| 仓库位置 | 本目录即仓库根目录（Cargo workspace 根） |
| 远端 | `origin` → `https://github.com/xyykmkefke/opticbus.git`（private） |
| 状态 | M1 纯算力内核、M2 宿主 IPC 与采集、M4 客户端 SDK 与视差演示已完成并实测；ORT 推理后端待离线模型资产就位 |
| 交付形态 | Rust workspace（`optic-protocol` / `optic-core` / `optic-host` / `optic-client` / `optic-parallax-demo`）；纯本地运行，零网络符号 |
| 平台 | Windows x86_64（`windows` 0.58）；`optic-protocol` / `optic-core` / 静态门禁可跨平台检查 |
| 许可证 | MIT（见 `LICENSE`） |
| 工作区文档 | `AGENT_KICKOFF.md`（15 小时自主计划）、`AGENT_GUARDRAILS.md`（红线与坐标系）、`VERIFICATION.md`（实测证据）、`OPTIMIZATION.md`（优化方案） |

## 交付物

### Rust workspace

| 路径 | 说明 |
| --- | --- |
| `crates/optic-protocol` | `#![no_std]` 零依赖冻结 ABI：`TelemetryMailbox`（原子头 + 4 槽 Seqlock）、`VisionTelemetry`、`FaceTelemetry`、`HandTelemetry`、管道控制请求/响应、SDDL 常量；`const` 尺寸断言 + 布局测试锁定偏移 |
| `crates/optic-core` | 纯算力内核：`pixel.rs` NV12/YUY2 → NCHW/NHWC 单遍仿射裁剪（16.16 定点坐标 + 8 位定点双线性 + BT.601）、`filter.rs` 多通道一欧元滤波、`geometry.rs` IPD 反投影/头部欧拉角/视线角/5-7 特征岭回归校准 + 72 B `OGCL` 记录、`engine.rs` 互斥模态状态机与 30 帧 ROI 接力、`benches/pixel_pipeline.rs` 无 criterion 基准 |
| `crates/optic-host` | 单实例宿主：`lease.rs` 优先级租约仲裁、`ipc_shm.rs` 命名共享内存 Seqlock、`ipc_pipe.rs` 消息模式命名管道 + `GetNamedPipeClientProcessId` 身份 + 崩溃回收监视线程、`camera_mf.rs` Media Foundation 枚举/协商/曝光封顶/取帧、`power.rs` 合盖与 S0ix 状态机、`calibration_store.rs` 校准落盘、`main.rs`（`--selftest` / `--frames N` / 常驻） |
| `crates/optic-client` | RAII 租约守卫（Drop 自动释放、被抢占后心跳返回 false）、无锁遥测读取器 |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗 + 端到端延迟读数；`--selftest` 无头校验视差方向与抖动统计 |
| `tests/audit_static.rs` | 静态门禁：`Cargo.lock` 黑名单、清单依赖、源码禁用 API、PE 导入表与延迟导入扫描（对真实 `optic-host.exe` 生效） |
| `models/README.md` | 离线模型资产清单（权重与 `onnxruntime.dll` 不入库，见 `.gitignore`） |
| `scripts/check.sh` | 一键检查：全量测试、像素基准、release 宿主构建与 PE 门禁、宿主/演示 `--selftest` |
| `.github/workflows/ci.yml` | Linux 任务跑协议/内核/审计门禁与基准；Windows 任务跑全量测试、release 构建、PE 门禁与宿主自检 |

### 工作区文档

| 文件 | 说明 |
| --- | --- |
| `AGENT_KICKOFF.md` | 15 小时自主工作计划、里程碑状态与剩余动作 |
| `AGENT_GUARDRAILS.md` | 禁用依赖/API、协议冻结规则、坐标系约定、已核实的模型与运行时事实 |
| `VERIFICATION.md` | 测试、基准、真实摄像头采集与演示自检的实测输出 |
| `OPTIMIZATION.md` | 基于实测基线的性能与功能优化方案 |

## 核心设计

| 决策维度 | 最终锁定方案 |
| --- | --- |
| 运行形态 | 纯计算静态库 `optic-core` + 单实例系统托盘宿主 `optic-host.exe` |
| 模态并发 | 严格互斥模态槽（`Idle` / `Guard` / `HeadEye` / `Hand`），切换先 Drop 旧会话再建新会话 |
| 推理后端 | ONNX Runtime 纯 CPU（AVX2 + 绑核），`ort 2.0.0-rc.9` → 需 `onnxruntime.dll` 1.20.x |
| 视线与防窥 | 主操作者复用 Face Landmarker 虹膜 + 岭回归校准；背景防窥用 YuNet 5 锚点 |
| 跨进程通信 | 命名共享内存 4 槽 Seqlock（`Local\OpticBus_Telemetry_v1`）+ 消息模式命名管道租约仲裁（`\\.\pipe\OpticBus_Control_v1`） |
| 安全边界 | DACL `D:(A;;GA;;;OW)(A;;GA;;;SY)` + 强制标签 `S:(ML;;NWNR;;;ME)`；管道客户端身份取自 `GetNamedPipeClientProcessId` |
| 像素与网络红线 | 零像素外泄、零网络符号；`tests/audit_static.rs` 扫描 release 二进制 PE 导入表 |

### 相对交接报告的修正（均已实测）

- 协议字符串常量修正为合法 Rust 转义；邮箱头改为原子（`magic` / 打包 `status` / `write_index`）；跨进程布尔字段用 `u8`；新增 `QueryStatus` 与 `frame_timestamp_us`。
- 根 `Cargo.toml` 兼作 `opticbus-audit` 包，使根目录 `tests/` 真正参与编译。
- `windows` features 补齐 `Win32_Media_DirectShow`、`Win32_System_SystemServices`、`Win32_System_LibraryLoader`、`Win32_Storage_FileSystem` 等。
- 弃用 `criterion`（硬依赖 `serde`，与 lock 门禁冲突），基准改为 `harness = false` 独立二进制。
- 校准持久化改为二进制 `OGST` 容器 + CRC32；5–6 点用 5 特征，7 点以上才启用 7 特征。
- 内置摄像头偏移改为 `[0, H/2 - inset, 0]`（位于屏幕顶边下方）。

## 快速开始

```bash
# 1. 全量测试（76 项）
cargo test --workspace

# 2. 像素管线基准（release）
cargo bench -p optic-core

# 3. 构建宿主并自检
cargo build --release -p optic-host
target/release/optic-host.exe --selftest

# 4. 真实摄像头采集 N 帧（NV12 720p60 + 曝光封顶 + 裁剪）
target/release/optic-host.exe --frames 60

# 5. 演示窗（需宿主运行）或无头自检
target/debug/optic-parallax-demo.exe --selftest
target/debug/optic-parallax-demo.exe

# 6. 一键检查
bash scripts/check.sh
```

模型资产（不入库）：按 `models/README.md` 把 5 个 ONNX 文件与 `onnxruntime.dll` 放入 `models/` 后，再接 `ort` 后端。

## 验收记录

- `cargo test --workspace`：**76 项通过**（protocol 3、core 32、host 28、client 4、demo 3、audit 6）。
- 真实 Windows API 覆盖：`CreateFileMappingW` / `MapViewOfFile` 2 万帧并发无撕裂、消息模式命名管道双客户端抢占、`GetNamedPipeClientProcessId` 身份校验、`MFStartup` + `MFEnumDeviceSources`、真实子进程退出后租约自动回收。
- 真实摄像头：`USB2.0 HD UVC WebCam`，协商 `1280x720 @60fps NV12`，`IAMCameraControl` 手动曝光 `-6`（15.625 ms），60 帧裁剪均值 395.9 µs。
- PE 门禁：`target/release/optic-host.exe` 导入表无 `WS2_32.DLL` / `WINHTTP.DLL` / `WININET.DLL` / `WSOCK32.DLL`。
- 详见 `VERIFICATION.md`。

## 性能基准

`cargo bench -p optic-core`（release，600 次迭代，60 次预热）：

| 路径 | 均值 | p50 | p99 |
| --- | --- | --- | --- |
| NV12 720p → FaceLandmarker 256×256 NCHW RGB | 533 µs | 496 µs | 1004 µs |
| NV12 720p → YuNet 320×240 NCHW BGR | 570 µs | 564 µs | 682 µs |
| NV12 720p → Palm 192×192 NCHW RGB | 286 µs | 268 µs | 499 µs |
| NV12 720p → Hand 224×224 NCHW RGB | 389 µs | 374 µs | 573 µs |
| NV12 720p → 1280×720 NCHW RGB（整帧，未用于生产） | 6811 µs | 6844 µs | 7123 µs |

## 已知限制

- `models/` 为空且未提供 `onnxruntime.dll`，ORT 推理后端尚未接入；HeadEye < 4 ms / Hand < 8 ms 的推理半程未实测。
- 宿主常驻模式的托盘图标尚未接入 `main.rs`；S0ix/合盖通知已在隐藏窗口上注册，`power.rs` 状态机与消息分类已测试。
- 校准的 4 个管道 op（`StartGazeCalibration` 等）仍返回 `INVALID_REQUEST`，待真实关键点流接入。
- 演示窗仅完成编译与无头自检，未做交互式目视验证。
- 崩溃回收监视线程轮询间隔 20 ms，尚未达到 < 2 ms 的检测延迟。

## 迭代记录

| 版本 | 日期 | 内容 |
| --- | --- | --- |
| v0.1.1 | 2026-12-30 | 接入 S0ix/合盖电源通知（隐藏窗口 + `PowerNotifier`）；修复旋转 ROI 负步长越界隐患并补测试 |
| v0.1.0 | 2026-12-30 | 初始仓库：修正后的冻结协议、纯算力内核与基准、宿主 IPC/采集/租约/崩溃回收/校准存储、客户端 SDK、视差演示、静态门禁与 CI |

## 目录

```text
opticbus/
├── Cargo.toml / Cargo.lock          # workspace + opticbus-audit 根包
├── LICENSE / README.md / CHANGELOG.md
├── .github/workflows/ci.yml
├── .gitignore / .gitattributes / .editorconfig
├── AGENT_KICKOFF.md / AGENT_GUARDRAILS.md
├── VERIFICATION.md / OPTIMIZATION.md
├── models/README.md                 # 离线权重清单（*.onnx / *.dll 不入库）
├── scripts/check.sh
├── src/lib.rs                       # 根包占位，仅承载 tests/
├── tests/audit_static.rs
├── crates/
│   ├── optic-protocol/
│   ├── optic-core/
│   ├── optic-host/
│   └── optic-client/
└── apps/
    └── optic-parallax-demo/
```

## 许可证

MIT，见 `LICENSE`。
