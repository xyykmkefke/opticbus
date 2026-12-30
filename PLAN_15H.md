# OpticBus 自主工作计划 — 15 小时（第二轮）

目标：在已完成的 v1.0 功能面上，把剩下的“规格未达标项”和“工程硬化项”尽量往前推。
所有任务都可离线完成（不依赖用户在场）；需要实景确认的项目标为 `[live]`，等用户说开始再做。
状态标记：`[ ]` 待做 · `[~]` 进行中 · `[x]` 完成 · `[!]` 受阻/放弃（记录原因）。

## 轨道 1 — HeadEye 4 ms：地标模型量化（最高优先级）

当前：Face Landmarker fp32 4.38 ms + blendshape 0.63 ms + 裁剪 0.2 ms ≈ 5.2 ms（目标 < 4 ms）。
线程 4/6/8 都试过，地标模型恒为 4.4 ms → 算力问题，只能换数值格式或换模型。

- [x] 1.1 `onnxruntime.quantization.quantize_dynamic` 量化 `face_landmarker_v2.onnx` → int8（QInt8 / QUInt8 两种，MatMul/Conv/Gemm），产出到 `~/.capy/work/`，不动仓库里的模型。
- [x] 1.2 延迟：`optic-host --probe-models 60` 对比 fp32 / int8（把 int8 临时替换 `models/face_landmarker_v2.onnx` 测，测完恢复）。
- [!] 1.3 精度（离线）：
  - `--nv12 exp_auto.nv12 1280 720` 重放同一帧，比较 fp32 与 int8 的 `euler_deg` / `gaze_rad` / `uv` / `blendshape_max`（阈值：角度差 < 1°、gaze 差 < 0.02 rad）；
  - `cargo test -p optic-core` 的 PnP 真实关键点回归（5 组 fixture，容差 0.5°）——若 fixture 用的是 dump 的关键点则不经过模型，另用 run-11 的 478 关键点做 blendshape/几何一致性检查；
  - 多帧重放（`--nv12 ... 20`）逐帧比较。
- [x] 1.4 决策：**负面结果，关闭该方向**。ORT 1.32 CPU 上 fp32 3.73 ms（Python）/ 4.38 ms（宿主）；动态 int8 QInt8 23.4 ms、QUInt8 9.2 ms；静态 QDQ QUInt8 10.45 ms、QInt8 13.1 ms——都慢 2.5–6 倍（图里大量算子没有 int8 内核，QDQ 转换开销占主导）。已写入 OPTIMIZATION.md。
- [!] 1.5 附带：fp16 未做——CPU 上 fp16 无 SIMD 收益且会插入 cast，量化两条路已经证伪，不再投入。

## 轨道 2 — YUY2 AVX2 裁剪内核（规格补齐，纯离线）

当前只有 NV12 的 AVX2 内核；YUY2（Y0 U Y1 V）走标量回退（本机相机协商 NV12，但部分 UVC 相机只出 YUY2）。

- [x] 2.1 `pixel.rs`：`crop_affine_yuy2_avx2`，与 NV12 内核同结构（16 字节窗口 + `vpshufb` + i32 双线性 + BT.601），NCHW/NHWC 两种布局。亮度双窗口把下采样上限提到 2.666（覆盖 YuNet 2.5× 全帧裁剪）；色度双窗口硬上限 `dc <= 4`，所以 `m[0] <= 2.666`（定点 174_762），其余回退标量。
- [x] 2.2 与标量逐位一致的随机化测试：`yuy2_avx2_matches_scalar_bit_for_bit`（7 仿射 × 5 规格，直接调用内核）+ `yuy2_avx2_matches_scalar_randomized`（4 种子 × 260 组随机帧/仿射/规格，含镜像、放大、2.666 下采样、边界钳制与标量回退）；顺带补 `nv12_avx2_matches_scalar_randomized`（4 × 260 组，下采样到 4.0×）。随机测试在 `m[0] = 2.93` 抓到色度掩码回绕，据此收紧上限。
- [x] 2.3 `benches/pixel_pipeline.rs` 增加 YUY2 AVX2 4 行 + 紧切片标量 4 行基准；实测 Face 170 vs 501 µs、YuNet 337 vs 1096 µs、Palm 96 vs 266 µs、Hand 133 vs 377 µs（2.8–3.3×），NV12 同裁剪 148 / 295 / 81 / 117 µs；已记入 README / VERIFICATION / OPTIMIZATION / CHANGELOG v0.1.24。

## 轨道 3 — 鲁棒性测试（纯离线）

- [x] 3.1 `ipc_pipe`：畸形/截断/超长消息、未知 op、错误长度头、零长度 payload 的健壮性测试（宿主不得 panic，返回错误响应）。**顺带修了一个真 bug**：管道字节原先直接 `ptr::read` 成 `ControlRequest`，越界的 `op`/`modality` 会构造非法枚举判别值（UB）；现在先读进纯原始字段的 `RawRequest` 再 `decode_request` 校验，非法消息回 `INVALID_REQUEST`，截断/零长度回错误响应后断开，超长（`ERROR_MORE_DATA`）直接断开。3 个测试（单元级恶意字段、真实管道 6 种坏消息后仍能正常租约、6 客户端 × 80 轮并发抖动）。
- [x] 3.2 `lease`：同优先级他人持有为 `Busy` 且不打扰持有者；1000 轮 acquire/release 抖动（id 严格递增、重复释放/过期心跳安全失败）；三客户端 Guard→HeadEye→Hand 抢占链（被抢占不恢复、过期后 Guard 接管）；进程退出与过期独立且幂等（恰好等于超时不回收）。
- [x] 3.3 `calibration_store`：任意前缀截断/追加、坏 magic/版本/CRC/超大 count（`checked_mul`）、内层 OGCL 字段损坏、重复键折叠为最后一条、原子写（无 `.bin.tmp` 残留、覆盖写、残留 tmp 不影响读取、目录/空文件报错）。
- [x] 3.4 `scripts/soak.ps1` 入库（`-Exe -Frames -IntervalSec -Modality -WorkDir -Csv -KeepHost -RequirePass`，CSV 列 `t_s,ws_mb,priv_mb,threads`），用桩程序验证了采样/漂移/verdict/退出码；用法与判读写入 VERIFICATION 5e 与 README 脚本表。真机 3 分钟复测仍等 `[live]` 8.3。

## 轨道 4 — 注视标定模型离线评估（纯离线，模型改动需 `[live]` 确认）

- [x] 4.1 `scripts/eval_gaze.py`：输入标定/验证 dump（`--calib LM [TRACE] --verify LM [TRACE]`），复算宿主同款特征（虹膜角 + 16 点 PnP + blendshape + 8 特征岭回归），输出数据摘要 + trace 交叉校验、留一目标 CV、跨轮误差、`--candidates`（10 个特征集 / k 扫描 / λ 扫描）。忠实度：raw ≤ 0.004°、head ≤ 0.10° vs 宿主 trace；run 11 跨轮 9.8%/24.8% vs 实景 9.9%/23.1%。
- [x] 4.2 评估结论：**不采纳任何候选**。4 轮 LOTO（7/8/9/11）base8 目标均值 11.1/17.7/8.4/14.2；8 组跨轮配对（calib 7/8/9/11 → verify 4/6）base8 均值 13.6%/最差 40.5%。二次项 LOTO 好但跨轮更差（14.0/41.1）；分轴只赢 3/8 组（如 calib7→verify6 9.8→15.5）；+yaw/pitch 跨轮崩（run 9 10.3→17.7）；k=0 赢 6/8 组但仅约 1% 且 LOTO 不变，不值得 OGCL 升版 + 实景复测；λ=1e-2 在 3 轮 LOTO 更差。差异都在 ±2% 噪声内，剩余误差集中在左列 t0/t6。数据写入 VERIFICATION 5f。
- [!] 4.3 不适用（无模型改动，OGCL v6 / k=0.5 / λ=1e-3 保持；`[live]` 8.2 无需执行）。

## 轨道 5 — 产品面小功能（纯离线可测）

- [x] 5.1 `optic-host --status`：`QueryStatus` + 共享内存摘要（模态、租约号、协议版本、标志位、0.5 s 采样 fps、faces/hands/intruder、主脸 valid/conf/gaze uv/e2e、帧时间戳）；无宿主时打印 `not running` 并退出码 1。已实测：无宿主 → 退出 1；托盘宿主空闲 → 打印 Idle/lease none/protocol v1/flags []/no frame published yet。
- [x] 5.2 `optic-parallax-demo --region`：3×3 网格 + `gaze_screen_uv` 高亮，`RegionTracker` 6 帧驻留滞回、丢帧保留当前格；`--selftest` 与单测覆盖映射（角/中心/越界/NaN/∞）与滞回；真实桌面截图确认渲染；README 注明区域级精度预期（平均误差 ~10%，格子 33%）。
- [x] 5.3 `crates/optic-client/examples/minimal_client.rs`：连接 → query_status → acquire(HeadEye) → 读 5 帧遥测 + 心跳 → release；无宿主明确提示；已进 README 快速开始第 7 步。

## 轨道 6 — 打包与 CI（纯离线）

- [x] 6.1 CI（`.github/workflows/ci.yml`）：Linux job 已有 `cargo test -p opticbus-audit`（含 `cargo tree -e normal`），新增 `eval_gaze.py` 语法检查；Windows job 新增 `--status` 无宿主退出码 1 检查、demo + gaze-calibrate `--selftest`、`scripts/install.ps1 -Dest $env:TEMP\optic-install -NoShortcut` 冒烟（桩资产 + 校验安装文件 + 清理）。YAML 解析通过；安装冒烟已本地实跑。
- [x] 6.2 `scripts/package.ps1`：版本取 CHANGELOG 最新标题 → release 构建 → 全量测试 + PE 门禁 + 宿主自检 → 组装 `dist/OpticBus-v<ver>/`（exe、dll、5 模型、5 脚本、5 文档）→ zip + `<zip>.sha256`；实测 18 文件 26.2 MB → 12.9 MB zip，sha256 复核一致；`dist/` 已进 .gitignore。
- [x] 6.3 `git tag v1.0.0` + `RELEASE_NOTES.md`（交付内容、四轮实景、浸泡、性能/内存数字、已知限制、校验方法）+ CHANGELOG v1.0.0 标题；`scripts/package.ps1` 产出 `dist/OpticBus-v1.0.0.zip` 与 `.sha256`。

## 轨道 7 — 文档（纯离线）

- [x] 7.1 README：mermaid 数据流架构图（相机 → 裁剪 → ORT → 解码 → 几何/滤波/校准 → Seqlock → 客户端；控制管道 → 租约 → 引擎；calibration_store 双向）；客户端 SDK 章节（可运行示例 + API 表 + `VisionTelemetry` 字段 + 状态字/flags）。
- [x] 7.2 `models/README.md`：int8 变体说明（1.4 为负面结果 → 写明已评估未采纳及实测数字，产物不入库）。
- [x] 7.3 CHANGELOG（v0.1.24–v0.1.30）/ VERIFICATION（5e soak 脚本、5f 离线评估、测试数 135/134）/ AGENT_KICKOFF（第二轮状态表）/ OPTIMIZATION（P0-1b、P0-2b、去重）/ 本文件状态均已同步。

## 轨道 8 — 实景确认（`[live]`，等用户说开始）

- [ ] 8.1 int8 地标模型实景：`--sla 60` + 一次标定/验证，对比 fp32 的 9.9% 基线。
- [ ] 8.2 轨道 4 若改了模型：一次标定 + `--verify`。
- [ ] 8.3 新构建 3 分钟浸泡复测（内存曲线 + 负载下 SLA）。

## 执行顺序与时间预算（累计 ~15 h）

| 时段 | 任务 |
| --- | --- |
| 0.0–2.0 h | 轨道 1（量化实验 + 决策 + 接入或关闭） |
| 2.0–5.0 h | 轨道 2（YUY2 AVX2 内核 + 测试 + 基准） |
| 5.0–7.0 h | 轨道 3（IPC/租约/存储鲁棒性 + soak 脚本入库） |
| 7.0–9.0 h | 轨道 4（评估脚本 + 模型候选实验） |
| 9.0–11.0 h | 轨道 5（--status、demo 区域模式、最小客户端） |
| 11.0–12.5 h | 轨道 6（CI + 打包脚本；标签留到最后） |
| 12.5–14.0 h | 轨道 7（文档与架构图） |
| 14.0–15.0 h | 收尾：全量门禁、CHANGELOG、v1.0.0 标签、状态汇总 |
| 任意空档 | 轨道 8（用户在场时） |

## 状态日志

- 2026-12-30：计划创建；`onnx 1.24.0` 已装好，从轨道 1.1 开始。
- 2026-12-30：轨道 1 关闭（量化负面结果，已提交 `c9cb5fd`）。
- 2026-12-30：轨道 2 完成（v0.1.24）——YUY2 AVX2 内核 + 3 个新测试（全量 122 通过）+ 基准；随机测试抓到一个真实的色度窗口回绕 bug（`m[0] > 2.666` 时 `dc = 5` 越界），上限收到 2.666。下一步轨道 3。
- 2026-12-30：轨道 3 完成（v0.1.25）——`ipc_pipe` 畸形消息 UB 修复 + 12 个鲁棒性测试（host 45 → 57）+ `scripts/soak.ps1` 入库。下一步轨道 4（离线注视模型评估）。
- 2026-12-30：轨道 4 完成（v0.1.26）——`scripts/eval_gaze.py` + 4 轮 LOTO / 8 组跨轮候选评估；无候选满足采纳规则，模型不改。下一步轨道 5（`--status`、demo 区域模式、最小客户端示例）。
- 2026-12-30：轨道 5 完成（v0.1.27）——`--status`、`--region`（6 帧滞回 + 截图确认）、`examples/minimal_client.rs`。下一步轨道 6（CI 增项 + 打包脚本）。
- 2026-12-30：轨道 6 完成（v0.1.28）——CI 增项（Linux 语法检查 / Windows `--status`、demo+标定 selftest、install 冒烟）+ `scripts/package.ps1`（zip 12.9 MB + sha256 已复核）。6.3 的 v1.0.0 标签留到轨道 7 之后。
- 2026-12-30：轨道 7 完成（v0.1.29）——README 架构图 + 客户端 SDK API 表、`models/README.md` int8 说明、`AGENT_KICKOFF.md` 第二轮状态表、`OPTIMIZATION.md` 去重与 P0-2b 章节。
- 2026-12-30：收尾（v1.0.0）——`RELEASE_NOTES.md` + CHANGELOG v1.0.0 + 标签；`cargo test --workspace` 136 项通过、`scripts/check.sh` 全绿、`scripts/package.ps1` 产出 `dist/OpticBus-v1.0.0.zip`（19 文件 26.2 MB → 12.9 MB，sha256 `2f03ab72…7dff`）。剩余：轨道 8.3 新构建 3 分钟浸泡复测（等用户在场）。
