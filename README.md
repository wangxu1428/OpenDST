# OpenDST — 100% 原生 Rust 重写《饥荒联机版》

> **许可证：** `LicenseRef-Freeware-Non-Commercial` / All Rights Reserved（全仓禁 MIT、禁商用）
> **当前里程碑：** **全路线图 Stage 0–7 (`v0.4-n5` → `v1.0-vanilla-parity-release` → `v1.1-workshop-sidecar`) 全部验收通关** — 100% 纯原生 Rust 主线 + 15/15 子系统诚实总审 + 独立物理隔离副仓 `T1–T6` 6/6 实机压测全绿；完整打勾总账见 **[docs/ROADMAP.md](docs/ROADMAP.md)**
> **历史归档：** `archive/v0.2-prototype`、`archive/v0.3-m1-lua`、`v0.4-n5`、`v0.5-slice`、`v0.6-combat-ai-tech`、`v0.7-worldgen-seasons`、`v0.8-bosses-raids-multiplayer`、`v0.9-caves-shards-scale`、`v1.0-vanilla-parity-release`、`v1.1-workshop-sidecar`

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

## 快速启动与常用命令

```powershell
# 一键本地开房试玩当前已验收版本（实时 UDP 回路 + Vulkan 窗口）
.\target\release\opendst-client.exe --host-play

# 全工作区 Release 编译与测试（Windows GNU + Zig 0.17.1）
.\tools\cargo_run.ps1 test --workspace --release

# 交叉编译静态无头 Linux x86_64 musl ELF（零共享库依赖）
.\tools\cargo_run.ps1 build -p opendst-server -p opendst-bench --release --target x86_64-unknown-linux-musl

# 运行五门禁零 Lua / 零工坊隔离审计
python tools/n0_isolation_audit.py --repo . --run-cargo-tree --win-bins target/release/opendst-server.exe,target/release/opendst-client.exe,target/release/opendst-bench.exe --linux-bin target/x86_64-unknown-linux-musl/release/opendst-server,target/x86_64-unknown-linux-musl/release/opendst-bench --win-server target/release/opendst-server.exe

# 运行 v1.0 6 角色/炼金与魔法科技台/小地图与实机动画/15 子系统总审验证
python tools/v10_e2e_verify.py --repo . --round 2
```
