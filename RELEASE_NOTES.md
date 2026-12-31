# OpticBus v1.1.9 发布说明

2026-12-31 · Windows x86_64 本地视觉传感器总线中间件（零网络符号、纯 CPU）。本版聚焦**注视精度与漂移治理**：新增会话级 5 点漂移校正（stretch-translate，不改写已存标定）、标定参考姿态记录与姿态偏移状态标志、15 点密集标定与实时距离/头姿引导；同时完成头姿归一化/特征与外观模型的离线评估（均不采纳，数据留档）。

## 本轮变化（相对 v1.1.8）

| 主题 | 内容 |
| --- | --- |
| 会话漂移校正（A） | `optic-core::geometry` 新增 `DriftCorrection`（逐轴伸缩 + 平移 4 参数）与 `GazeMapping`（基础标定未限幅预测 → 漂移校正 → 限幅）；拟合需 ≥5 置信有限样本、每轴预测跨度 ≥0.25、增益 [0.5, 2.5]；仅存宿主内存，不改写已存标定，新标定 / 清除标定 / 清除漂移 / 切设备键自动复位 |
| 协议扩展 | `ControlOp::CommitGazeDrift = 9`、`ClearGazeDrift = 10`（冻结结构体布局不变，`PROTOCOL_VERSION` 仍为 1）；状态标志 `GAZE_DRIFT_ACTIVE = 1<<4`、`GAZE_POSE_OFFSET = 1<<5`（实时头姿 / 眼距与标定参考偏差 > yaw 3° / pitch 2.5° / roll 4° / 眼距 12%）；`optic-client` 增加 `commit_gaze_drift` / `clear_gaze_drift` |
| 标定存储 v3 | 每条记录附带 16 B 元数据（参考头姿 + 眼距 mm），由提交样本的参考姿态求均值；兼容读取 v2 文件（无元数据）；非有限元数据 / 负眼距视为损坏 |
| 采集升级（B） | `optic-gaze-calibrate`：`Flow` 参数化网格与每点样本数；默认 9 点（54 样本）不变，新增 `--dense`（15 点 5×3 = 90 样本）、`--drift`（5 点角点+中心 = 30 样本，走 `CommitGazeDrift`）、`--drift-clear`（无界面清除）；`MAX_SAMPLES` 64 → 128；窗口实时显示距离引导（人脸宽度 px 目标 240–310、眼距 mm）、头姿偏差（±8°）与 `gaze_drift_active` / `gaze_pose_offset` 警告；轨迹追加 `face_px / eye_z / flags` |
| 实景 A/B | 9 点新标定 + `--drift` + `--verify`：**9/9 区域、14.0% / 19.8%**（漂移生效时标志 `gaze_calibrated + gaze_drift_active + gaze_pose_offset`，e2e 2.86 ms）。15 点 `--dense` 单独 verify 仅 **4/9、22.3%**（底排水平信号弱 + 采集期头姿漂移），同会话再 `--drift` → `--verify` 恢复到 **9/9、8.5% / 23.9%**——漂移校正能救回对齐较差的标定；`--dense` 保留为可选实验模式，默认仍为 9 点 |
| 头姿归一化 / 特征离线（C） | 现有 4 组标定 × 6 组验证矩阵 `eval_gaze.py --adopt-check`：二次/交互项、纯注视、注视+眼睑、注视+眼睑+眉、分轴特征集、显式 yaw/pitch 头姿项、k=0 全部被采纳规则否决（基线 `base8` 唯一 0 配对变差）；k 扫描 0–1 显示 k=0.5 位于同姿态平坦最优区；3D 旋转归一化 / roll 补偿 / 头姿线性项在日志级离线对照中也未稳定胜出。保留 `base8`（`OGCL` v6、k=0.5、λ=1e-3） |
| 外观模型离线（D） | MobileGaze MobileOne S0（4.97 MB ONNX）在 2×108 帧标注数据上测 1.0–2.5 裁剪比例：目标均值误差 **32–50%**、区域命中 **0–3/9**（几何法 8–14%、8–9/9），单次推理 **6.4–6.5 ms**，会话 +13.8 MB 工作集（30 次推理后 +36.7 MB）——精度/延迟/内存三项均不达标，否决；L2CS-Net 现有 ONNX 权重 95.5 MB fp16（ResNet-50）无法放入 45 MB 预算，亦否决 |
| 测试 / 脚本 | 测试 166 → **174**（几何漂移 3、存储元数据/兼容 2、会话漂移/参考姿态 2、协议 op/标志 1、标定网格 1）；宿主 `--selftest` 增加漂移提交/清除往返；`calib_v119.ps1` 实景驱动（drift / verify / drift-verify / dense / drift-clear） |
| 文档 | `CHANGELOG.md`、`README.md`、`VERIFICATION.md` 第 14 章、`OPTIMIZATION.md` P0-8、`AGENT_GUARDRAILS.md`、`models/README.md`、工作区调研报告第 12 节 |

## 交付内容

| 组件 | 说明 |
| --- | --- |
| `optic-host.exe` | 单实例托盘宿主：Media Foundation 相机（NV12/YUY2 1280×720@60）、ONNX Runtime CPU 推理（YuNet / FaceMesh 192 + 经典虹膜 / blendshapes / palm / hand）、调度加固、几何与滤波、注视标定 + 会话漂移校正、4 槽 Seqlock 共享内存、命名管道租约仲裁（含 `CommitGazeDrift` / `ClearGazeDrift`）、崩溃回收、电源通知、`--selftest` / `--status [--json]` / `--frames` / `--sla` / `--check-models` / `--probe-models` / `--nv12` / `--yuy2` |
| `onnxruntime.dll` | 极简构建 ORT 1.22.1（3,211,264 B，只加载 `.ort`），放在 exe 同目录；stock NuGet 1.22.1（11.84 MB）仍可用但只能配 `.onnx` |
| `models/` | 6 个 ONNX 模型 + 对应 6 个 `.ort`：`face_mesh_192`（默认地标）、`face_landmarker_v2`（可选回退）、YuNet、blendshapes、palm、hand（权重不入库，需按 `models/README.md` 自备/转换） |
| `crates/optic-core` | 纯算力静态库：NV12/YUY2 → NCHW/NHWC 仿射裁剪（AVX2）、五个模型解码器 + mesh192 解码 + 经典虹膜检测、IPD 反投影 / 6-DoF PnP 头姿 / 视线角 / 8 特征岭回归校准 + `DriftCorrection`/`GazeMapping`、一欧元滤波、互斥模态状态机、两个无 criterion 基准 |
| `crates/optic-client` | RAII 租约守卫 + 无锁遥测读取器（`latest` / `by_timestamp` / `wait_for_frame`）；标定与漂移便捷方法（`start_gaze_calibration` / `submit_gaze_sample` / `commit_gaze_calibration` / `clear_gaze_calibration` / `commit_gaze_drift` / `clear_gaze_drift`）；`examples/minimal_client.rs` |
| `apps/optic-parallax-demo` | 透明 3 层视差卡片窗；`--region` 3×3 注视区域网格 |
| `apps/optic-gaze-calibrate` | 全屏 9 点标定 / `--dense` 15 点 / `--drift` 5 点会话漂移校正 / `--drift-clear` / `--verify` 精度验证（3×3 区域命中）/ `--check` 实时准星；实时距离与头姿引导、姿态偏移与漂移状态提示 |
| `scripts/` | `check.sh`、`install.ps1` / `uninstall.ps1`、`soak.ps1`、`eval_gaze.py`、`package.ps1` |

安装：`powershell -ExecutionPolicy Bypass -File scripts\install.ps1`（装到 `%LOCALAPPDATA%\OpticBus\app`，
可选 `-Autostart`），或解压 zip 后运行 `scripts\install.ps1`（zip 内已含 exe、极简 dll、6 个 `.onnx` + 6 个 `.ort`）。

## 实测数据（i9-14900HX 笔记本，Windows 11，rustc 1.100.1）

- **测试**：`cargo test --workspace` **174 项通过**（client 9、core 72 + PnP 1、gaze-calibrate 8、host 66 + bin 3、demo 5、protocol 4、audit 6）；`cargo clippy --workspace --all-targets -- -D warnings` 0；`scripts/check.sh` 全绿（含 host/demo/calibrate 三个 `--selftest`，宿主自检含漂移提交/清除往返）。
- **实景漂移校正（用户在场，2026-12-31）**：
  - 9 点新标定（54 样本 `COMMIT ok`）→ `--drift`（30 样本 `DRIFT COMMIT ok`，标志 `gaze_calibrated + gaze_drift_active + gaze_pose_offset`）→ 同会话 `--verify`：**9/9 区域、均值 14.0% / 最大 19.8%**。
  - `--dense` 15 点新标定（90 样本 `COMMIT ok`）→ `--verify`：**4/9、22.3% / 34.9%**；同会话 `--drift` → `--verify`：**9/9、8.5% / 23.9%**。
  - 状态标志实测：旧标定下 `--status --json` 报 `gaze_calibrated + gaze_pose_offset`；漂移提交后报 `gaze_calibrated + gaze_drift_active + gaze_pose_offset`；e2e 2.86–3.28 ms。
- **离线评估（C/D）**：头姿归一化与特征候选全部未通过采纳规则（`base8` 保留）；MobileGaze MobileOne S0 32–50% / 0–3 区域、6.4 ms、会话 +14 MB（否决）；L2CS-Net 95.5 MB fp16 超预算（否决）。
- **性能/内存回归**：漂移路径在无漂移时为恒等映射（`GazeMapping` 仅多一次 4 参数乘加）；默认配置仍为极简 ORT 1.22.1 + `.ort` + 共享 arena，v1.1.8 的实景 `--sla 120` 2858 / 4929 µs、3 分钟浸泡 2690 / 4549 µs、51.3 MB 工作集 / 32.9 MB 私有不变。

### 后续实景回归（发布提交后同日复测，用户在场）

- `--sla 120`：120/120 有效，crop 99.9 µs，e2e 均值 **2560.3 µs** / p50 2465 / p99 **4501 µs** / max 6301 µs，60.5 fps，PASS。
- 3 分钟浸泡：185.6 s，**10800/10800 有效**，60.0 fps，crop 96.7 µs，e2e 均值 **2551.1 µs** / p50 2488 / p99 **4327 µs** / max 6075 µs，PASS；内存峰值 **52.6 MB 工作集 / 35.2 MB 私有 / 27 线程**（与 v1.1.8 的 51.3 / 32.9 同一量级，漂移路径无回归；工作集仍超 45 MB 约 7.6 MB，私有内存达标）。
- 闭眼/遮眼降级测试（两次 18 s `--check` 轨迹）：273/275 帧全部 `valid=1 conf=1.000`，经典虹膜在闭眼时仍找到暗区中心（眼睑/睫毛阴影超过对比度阈值），因此普通闭眼不会进入降级路径；降级（`gaze_confidence=0`、保留头姿/blendshape）仍由 `iris_centre_from_luma` 均匀亮度单元测试覆盖。
- 另一轮 9 点标定 + 漂移 + 验证：该轮垂直原始信号较弱（raw y 跨度 ~0.12 rad，拟合残差 23.6%），验证 3/9、26.3% —— 体现垂直方向物理短板与轮间方差，非代码回归（漂移提交与状态标志正常）。
- 休息后重标（9 点标定 + `--drift` + 同会话 `--verify`）：raw x 跨度 0.497 rad、raw y 跨度 0.201 rad（日志级拟合残差 15.6%），标志 `gaze_calibrated + gaze_drift_active`（无姿态偏移），验证 **9/9、均值 7.4% / 最大 14.5%**（追平 v1.1.7 历史最好）；当前存储标定（v3，174 B）即该轮。

## 已知限制

- 漂移校正只存宿主内存（进程重启即失效），设计上用于同一坐姿会话内 10–15 分钟的漂移补偿；重启后请重新 `--drift` 或重做标定。
- `GAZE_POSE_OFFSET` 阈值来自单会话实测（yaw 3° / pitch 2.5° / roll 4° / 眼距 12%），实测中正常头姿抖动（pitch 均值 0.7–4.3°）也可能触发提示；它是提醒而非门禁。
- `--dense` 15 点标定实测不比 9 点更准（底排水平虹膜信号弱 + 采集时间更长放大头姿漂移），仅作为可选实验模式，默认仍为 9 点。
- 45 MB 工作集（RSS）预算仍差约 6 MB（v1.1.8 峰值 51.3 MB；私有内存 32.9 MB 已达标）。
- 经典虹膜依赖暗区对比度：眨眼或极暗环境下不输出视线（保留头姿与 blendshape）；该降级路径尚未做故意眨眼实景测试。
- 极简 `onnxruntime.dll` 只加载 `.ort` 模型，且为本地源码构建产物（配方见 `models/README.md`）；stock NuGet DLL 需保留 `.onnx` 并可用 `OPTIC_FACE_MODEL=v2` 回退 478 点模型。
- 重负载下 14 ms p99 预算仍不保证成立（调度加固已显著缓解）；标定跨会话仍会漂移（由会话漂移校正与姿态偏移提示缓解）；垂直方向仍是物理短板。
- 外观端到端模型已评估（MobileGaze / L2CS-Net）但精度、延迟、内存均不达标，未纳入交付。
- YUY2-only 相机（本机协商 NV12）、合盖 / S0ix、显示器身份哈希未复验；托盘图标外观未人工目视确认。

## 校验

`scripts/package.ps1` 生成 `dist/OpticBus-v1.1.9.zip` 并在旁边写入 `OpticBus-v1.1.9.zip.sha256`
（`<sha256>  OpticBus-v1.1.9.zip`）；重新校验：`certutil -hashfile OpticBus-v1.1.9.zip SHA256`
或 `Get-FileHash -Algorithm SHA256 dist\OpticBus-v1.1.9.zip`。
