# OpenDST — 100% 原生 Rust 重写《饥荒联机版》

> **许可证：** `LicenseRef-Freeware-Non-Commercial` / All Rights Reserved（全仓禁 MIT、禁商用）
> **当前里程碑：** **全路线图 Phase 1 + Phase 2 + Phase 3（Stage 0–18，`v0.4-n5` → `v3.4-a100-deep-perf-and-final-signoff`）全部验收通关** — 100% 纯原生 Rust 主线 + **143/143 Steam FSB5 原生 Vorbis 音频真解码** + **18 全角色/烹饪锅/箱子/大地图/Boss 血条/LAN 服务器浏览器** + **全实体多图层真实骨骼（4,768 图层实机同框）** + **海洋月岛群岛世界生成与自动轮转回档** + **453/453 单测 0 警告 & 零上下文盲审 R2 `APPROVED`**；完整总账见 **[docs/ROADMAP.md](docs/ROADMAP.md)** 与 **[docs/V34_PHASE3_PARITY_REPORT.md](docs/V34_PHASE3_PARITY_REPORT.md)**
> **里程碑标签：** `v0.4-n5` .. `v2.5-a100-full-soak-and-polish`、`v3.0-native-fsb5-vorbis-audio` .. `v3.4-a100-deep-perf-and-final-signoff`（独立副仓 `v2.4-real-workshop-mod-sidecar`）

## 项目目标与工程边界

- **纯原生 Rust 主线**：权威世界状态、规则、物理、存档演进、网络同步与客户端交互全部由 Rust 编译；安装、构建、启动与完整运行期间，主程序**不依赖 Lua、LuaJIT、任何脚本虚拟机或创意工坊适配器**。
- **原版玩法硬要求**：按阶段逐项重建原版《饥荒联机版》玩法与游戏逻辑，严禁通过简化规则换取性能数字；未实测子系统一律在 [docs/ROADMAP.md](docs/ROADMAP.md) 如实标注为 `未测`。
- **创意工坊物理隔离**：工坊 Mod 兼容由独立仓库、独立进程与独立周期推进（Stage 7 / 决策 2A），主线不含任何兼容字段、回调、开关或扫描逻辑。
- **正版依托与净室合规**：玩家须拥有本机正版 Steam DST；仓库内 **0** Klei 版权资产，绝不绕过 Klei 官服鉴权或付费皮肤校验。

## 9-Crate 工作区结构

1. `crates/opendst-vfs` — 本机正版 Steam DST 只读资产 VFS 与本地存档探测（零工坊扫描、零运行时 `scripts.zip` 加载）
2. `crates/opendst-formats` — 纯 Rust KTEX / Atlas XML / BILD v6 / ANIM v4 / `VRSN` 存档编解码器
3. `crates/opendst-world` — 代际 `EntityId`、SoA 世界状态列、`FlatSpatialGrid` / `SpatialGrid2D`、`ServerMap` / `Pathfinder`、`NetVarStore` 与世界几何工具
4. `crates/opendst-sim` — 权威模拟层、共享 Rayon 线程预算、冲突裁决、生存/玩法规则与跨平台确定性 128 位权威状态摘要
5. `crates/opendst-persistence` — 原子落盘（临时文件 + `sync_all` + 原子重命名）、`ODSS` / `ODSV` schema 版本演进与 CRC32 校验恢复
6. `crates/opendst-net` — 16B `ODST` + CRC32 原生 UDP 协议帧、AOI 增量与实时玩家 HUD/指令同步
7. `crates/opendst-server` — 跨平台零 GPU / 零桌面无头专服二进制（Windows 与 `x86_64-unknown-linux-musl` 静态 ELF）
8. `crates/opendst-client` — `wgpu v24` + Vulkan 2.5D 真实资产表现与可玩客户端（`--host-play` / `--connect`）
9. `crates/opendst-bench` — 生产路径压测与确定性回放 CLI

## 里程碑进度速览（详见 [docs/ROADMAP.md](docs/ROADMAP.md)）

- [x] **Stage 0 (`v0.4-n5`)**：9-Crate 零 Lua 引擎工程基线 N0–N5（[Full_Handover.md](docs/Full_Handover.md)）
- [x] **Stage 1 (`v0.5-slice`)**：Day-1 实时 UDP 生存可玩纵切 + 22/22 官方数值对齐 + 双轮零上下文盲审（[V05_REPORT.md](docs/V05_REPORT.md)）
- [x] **Stage 2 (`v0.6-combat-ai-tech`)**：数据驱动表（68/68 官方常量）+ 战斗/武器护甲 + 生物 AI/StateGraph + 科学机器 + 烹饪锅 + 双轮零上下文盲审（[V06_REPORT.md](docs/V06_REPORT.md)）
- [x] **Stage 3 (`v0.7-worldgen-seasons`)**：7 群系原生世界生成（76/76 地皮 + 实时迷雾小地图）+ 四季独立温湿（167 项官方常量）+ 容器农耕 + 双轮盲审（[V07_REPORT.md](docs/V07_REPORT.md)）
- [x] **Stage 4 (`v0.8-bosses-raids-multiplayer`)**：周期猎犬潮 + 巨鹿/熊獾 Boss（55/55 官方常量）+ 真多客户端 UDP 合击 + CAS 共享箱子 + 复活 + 双轮盲审（[V08_REPORT.md](docs/V08_REPORT.md)）
- [x] **Stage 5 (`v0.9-caves-shards-scale`)**：双进程 `Master ↔ Caves` WAL 原子迁徙（72 项官方常量）+ `70k dense_zone` 30.28ms 达标 + `9/9` 跨 OS 逐位一致 + 双轮盲审（[V09_REPORT.md](docs/V09_REPORT.md)）
- [x] **Stage 6 (`v1.0-vanilla-parity-release`)**：6 大经典角色（91/91 常量）+ 炼金/灵子科技台 + 15/15 诚实一致性总审 + 干净跨端复建 + 双轮盲审（[V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md)）
- [x] **Stage 7 (`v1.1-workshop-sidecar`)**：物理隔离独立副仓 `opendst-workshop-sidecar` + 30s 实机 `T1–T6` 6/6 故障隔离压测 + R3 盲审 0 发现 + 主线 N0 5/5 零回流（[V11_SIDECAR_SPEC.md](docs/V11_SIDECAR_SPEC.md)）
- [x] **Stage 8 (`v2.0-playable-client-ux`)**：完整屏幕菜单/选人/暂停 + 精确射线建造 + Steam 图标 UI + 157 库 FSB5 音频 + 多图层骨骼纸娃娃 + 18 官版 ColourCube 调色/地皮混合/天气粒子（`v20` 15/15 PASS + R2 `APPROVED`）
- [x] **Stage 9–11 (`v2.1` – `v2.3`)**：18/18 全角色 + 15/15 巨兽 Boss（含 `Toadstool` 52.5k/99.9k）+ 81/81 烹饪锅 + 生态驯牛/农耕/遗迹 + 海洋航海/月岛启蒙/织影者/天体英雄 + 965 配方 / 2,234 Prefab / 3,662 图标 100% Oracle 目录（`v21_v23` 15/15 PASS + R2 `APPROVED`）
- [x] **Stage 12 (`v2.4-real-workshop-mod-sidecar`)**：独立隔离副仓实扫本地 Steam 101 目录解析 84 个真订阅工坊项 + 对 Phase 2 专服 30s `T1–T6` 6/6 PASS + R2 `APPROVED`
- [x] **Stage 13 (`v2.5-a100-full-soak-and-polish`)**：云端 A100 真 30 分钟 `3.294M` ticks 长稳 + `10,000` 种子 Fuzz + 20k/70k/200k/500k CUDA 剖析 + Win↔Linux 跨平台位一致 + 全历史 15/15 门禁通关（[V25_PHASE2_PARITY_REPORT.md](docs/V25_PHASE2_PARITY_REPORT.md)）
- [x] **Stage 14–18 (`v3.0` – `v3.4`)**：143/143 Steam FSB5 原生 Vorbis 真解码（90.8M 帧 PCM，专服 0 音频依赖）+ 18 全角色/4 格烹饪锅/12 格箱子/交互大地图/Boss 血条/LAN 服务器浏览器 + 全实体 6,454 图层多图层真实骨骼 + `FullDstArchipelago` 海洋月岛世界生成 + 自动轮转存盘回档 + 453/453 单测 0w + R2 `APPROVED`（[V34_PHASE3_PARITY_REPORT.md](docs/V34_PHASE3_PARITY_REPORT.md)）

## 快速启动与常用命令

```powershell
# 一键本地开房试玩当前已验收版本（18 角色选人 / LAN 联机大厅 / 实时 UDP 回路 + Vulkan 窗口）
.\target\release\opendst-client.exe --menu

# 启动带局域网广播与自动轮转存盘的海洋月岛专服
.\target\release\opendst-server.exe --serve 0.0.0.0:10999 --scenario archipelago --lan-beacon --server-name "OpenDST LAN" --auto-save-secs 300 --save-dir .\saves

# 全工作区 Release 编译与测试（Windows GNU + Zig 0.17.1，453/453 PASS 0 warnings）
.\tools\cargo_run.ps1 test --workspace --release

# 交叉编译静态无头 Linux x86_64 musl ELF（零共享库依赖、0 音频/Vorbis 依赖、0 warnings）
.\tools\cargo_run.ps1 build -p opendst-server -p opendst-bench --release --target x86_64-unknown-linux-musl

# 运行 Phase 3 12 门禁实机视觉 + 真 Vorbis PCM + 真 LAN 发现验收
python tools/v30_p3_e2e_verify.py --round 1
```
