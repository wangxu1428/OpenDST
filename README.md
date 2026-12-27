# OpenDST — OpenMW 范式混合架构《饥荒联机版》240Hz 引擎（纯 Rust 底座 + 隔离 LuaJIT 兼容正版脚本与工坊 Mod）

> **许可证**　`LicenseRef-Freeware-Non-Commercial` / All Rights Reserved（全仓禁 MIT、禁商用）

**当前主线 `main` · Phase 4（`v4.0` → `v4.5` 已全部竣工结项）** 采用 OpenMW 范式。全 6 阶段（`v4.0` → **`v4.5-multiplayer-240hz-a100-bench`**）均已 0 警告验收、跨厂零上下文盲审 `APPROVED` 并封板：覆盖正版 `worldgen_main.lua` / `sim_main.lua` 权威模拟、240Hz+ Vulkan 亚帧插值与 `.fev`→FSB5 Vorbis 真音频、正版 `PlayerHud` + CJK + GPU Scissor UI、5 大热门 Steam 工坊 Mod 全载兼容、多客户端 TCP 同步与地表↔洞穴 2PC 原子跨分片迁移，以及双端 `FindEntities` 319×–366× 空间加速与云端 A100 2 天长稳浸泡。详见 [Phase 4 终审总报告](docs/V45_HYBRID_PARITY_REPORT.md)。

**已归档 · Phase 1–3** 纯 Rust 里程碑（Stage 0–18，`v0.4-n5` → `v3.4-a100-deep-perf-and-final-signoff`）已完整验收，136k LOC，453/453 单测通过，永久封存于远端分支 `archive/v3.4-pure-rust`（`72badd3`）。详见 [路线图与验收总账](docs/ROADMAP.md) 和 [Phase 3 总审报告](docs/V34_PHASE3_PARITY_REPORT.md)。

## 里程碑进度速览

### Phase 4 混合引擎（`v4.0` → `v4.5`，当前主线）

- [x] **Stage M4.0 (`v4.0-hybrid-foundation`)** — 归档 `v3.4`，恢复 `opendst-lua`（LuaJIT 2.1 GC64）。全仓 500/500 单测通过，0 警告，v4 隔离审计 5/5 PASS，R4 盲审 `APPROVED`。
  - 未修改的正版 `worldgen_main.lua` 生成 Forest（16k+ 实体）和 Caves（10k+ 实体）。解析 59/59 个 `.fev` 文件中的 6,093 个音效事件，`anim_dynamic.zip` 加载 18/18 个角色。
  - 30Hz → 240Hz+ 无锁三缓冲插值管线在 RTX 4060 上实测 `392.81 FPS`，完成 2D 动态光照与黑夜查理暗影通道。
- [x] **Stage M4.1 (`v4.1-headless-official-sim`)** — 无头运行正版 `sim_main.lua`，R5 盲审 `APPROVED`。
  - 实现 42/42 个 `entity:Add*()` 组件。核心绑定覆盖 1,079/1,179（91.52%），其中原生 C++ 类方法覆盖 100%，其余方法由 Lua 脚本动态挂载。`TheSim:FindEntities` 使用 `FlatSpatialGrid` 的 O(1) 空间哈希定位候选网格，再按距离与标签筛选。
  - **Windows Release** 全仓单测与 E2E 共 `529/529` 通过，0 警告。未修改的正版 `scripts.zip` 跑满 `14,402 ticks`，经历白天、黄昏、黑夜并达到 `cycles=1`。Lua 与 Rust 的 `22,172` 个实体 1:1 对齐。Wilson 造斧、用烹饪锅制作肉丸、存档后在全新 VM 中冷重载均通过。
  - **云端 A100 Linux `musl` 静态 ELF** 用同一套未修改的正版脚本执行 `--hybrid-ticks 14400`，耗时 158.4 秒（`3.03×` 实时）。Lua 与 Rust 的 `19,552` 个实体 1:1 对齐，Wilson 造斧和烹饪肉丸均通过。
- [x] **Stage M4.2 (`v4.2-live-240hz-hybrid-client`)** — 30Hz 正版 `sim_main.lua` 实时驱动 240Hz+ Vulkan 渲染与 `.fev` → FSB5 Vorbis 音频，R3 盲审 `APPROVED`。
  - **Windows RTX 4060 `--verify-hybrid-240hz`**：实测 `486.10 FPS`（`1% Low 475.87 FPS`、`p50=1.25ms`、`p99=2.10ms`，218 个亚帧 `alpha`、233 个独立角色位置）；实绘 `425×425` Forest 与 `2,558–2,712` 实时骨骼四边面（近景 0 兜底精灵），`59` 个 `.fev` / `6,093` 音效事件解析 `730` 次 0 错误（`audio_rms=0.1303`），昼夜光影调色单调递减（`day=0.535 > dusk=0.426 > night=0.303`）。
  - 双端 Release 0 警告全绿（`opendst-client` 125/125、`opendst-formats` 48/48、Linux `musl` 静态无头专服），`n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS**。
- [x] **Stage M4.3 (`v4.3-official-ui-widgets-and-input`)** — 原生 `TheFrontEnd` UI Widget 引擎、统一输入系统与屏幕空间 GPU UI 合批渲染，跨厂 Codex R6 盲审 `APPROVED`。
  - 零报错激活未修改正版 `PlayerHud` + `CraftingMenu` + `StatusDisplays` + `InventoryBar`（`88` 条实机 HUD 绘制指令）；实加载正版 `fonts/fallback_full_packed.zip`（44,201 CJK 字形），RTX 4060 `--verify-ui-e2e` 验证悬停/点击、真实 `scripts/input.lua -> frontend.lua` 中文提交 `"你好DS!"`、实时威尔逊 `150->75` HP `status_meter` 像素变化与紧贴 1px 四边零泄漏 GPU Scissor 裁剪（`gpu_errors=0`、`missing_glyphs=0`、`unresolved_bindings=0`）。
  - 双端 Release 0 警告全绿（`opendst-vfs` 8/8、`opendst-client` 145/145、`ui_widgets` 9/9、`official_ui_e2e` 3/3、Linux `musl` 0w）+ `n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS**。
- [x] **Stage M4.4 (`v4.4-community-workshop-mods`)** — 原生社区创意工坊 Mod 运行时兼容与事务回滚，跨厂 Codex R13 盲审 `APPROVED`。
  - 实装工坊 VFS 覆盖挂载、隔离 `modinfo.lua` 求值、Lua 5.1 隐式 `arg` 词法注入、`modworldgenmain.lua` 准备态世界生成、`VmBudget` 粘性取消与所有权链式事务回滚（Action/RPC/ComponentAction/Prefab/Module/NetVar）。
  - `OPENDST_REQUIRE_STEAM_MODS=1` 实机跑通 5 大 Steam 热门订阅 Mod（`Epic Healthbar` 实机 `deerclops` 触发 `epichealth_proxy`、`Show Me (New)`、`Combined Status`、`Geometric Placement`、`Too Many Items Plus`）：`workshop_mod_e2e` **8/8 PASS**、`ents=19,389 == rust_ents=19,389`、`total_errors=0`、`callback_errors=[]`，`opendst-vfs` 11/11、Linux `musl` 0w、`n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS**。
- [x] **Stage M4.5 (`v4.5-multiplayer-240hz-a100-bench`)** — 多客户端 TCP 实时同步、地表↔洞穴 2PC 原子跨分片迁移、热点加速与云端 A100 压测收官，跨厂 Codex R9 盲审 `APPROVED`（[V45_HYBRID_PARITY_REPORT.md](docs/V45_HYBRID_PARITY_REPORT.md)）。
  - **本地 Windows RTX 4060**：全 10-Crate Release `611/611 PASS`（+3 专项真 Steam E2E = 614，0 警告）；`--hybrid-mp-e2e` 双分片往返全绿（C→F 2PC **`39.60ms`**、`ghost=false`、斧头与三围/AOI 全保真）；`--hybrid-bench-spatial` `16,224` 实体 **0 误差**、O(1) `2.58µs` vs O(N) `822.63µs` = **`319.39×`**（`r=4: 968.74×`）。
  - **云端 A100 Linux `musl` 静态 ELF**（`static-pie linked`, `DT_NEEDED=0`）：`--hybrid-bench-spatial` `19,266` 实体 **0 误差** **`366.28×`**（`r=4: 1,525.68×`）；`--hybrid-mp-e2e` `93.23s`（C→F **`67.57ms`**）全断言通过；2 完整饥荒日 **`28,800` ticks** 长稳浸泡 `313.20s`（**`3.07×` 实时**、`20,878` 实体 1:1 零漂移、`1,462,857` 动画事件、临时资产即焚清零）；`n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS**。

## 项目架构与 v4 净室工程边界

v4 复用 **85%+ 的纯 Rust 240Hz 引擎底座**，包括 VFS、格式编解码、`FlatSpatialGrid` 空间网格、Vulkan（`wgpu v24`）渲染、网络与持久化。隔离的 `crates/opendst-lua` 通过 `mlua 0.10` 接入 LuaJIT 2.1 GC64，运行正版世界生成与模拟脚本。

玩家须在本机安装正版 Steam DST。引擎在运行时通过 VFS 只读挂载 `databundles/scripts.zip` 与 `workshop/content/322330/*` 下的社区工坊 Mod。现有挂载能力与 M4.4 的 Mod 运行时兼容验收分开记录。

1. **版权资产零入库**。禁止提交 Klei 或 Mod 作者的脚本、资源包及提取内容，禁止绕过 Klei 官服鉴权或付费皮肤校验。
2. **全仓 0 MIT、禁商用**。统一使用 `LicenseRef-Freeware-Non-Commercial` / All Rights Reserved。
3. **Lua 运行时严格隔离**。仅限 `opendst-lua` 与入口层，严禁渗透 `opendst-formats`、`opendst-world`、`opendst-sim`、`opendst-persistence`、`opendst-net`、`opendst-vfs`。全阶段（`M4.0` → `M4.5`）`n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` 审计结果均为 **5/5 PASS**。
4. **无头专服零图形与音频依赖**。Linux `x86_64-unknown-linux-musl` 静态专服保持 0 GPU、GUI、音频及 Vorbis 依赖。

## 10-Crate 工作区结构

按根目录 [Cargo.toml](Cargo.toml) 中的成员顺序排列。

| Crate | 职责 |
| --- | --- |
| `crates/opendst-vfs` | 只读挂载本机正版 `scripts.zip`、动态角色资源（`.dyn` / `anim_dynamic.zip`）与工坊 Mod 目录，探测本地存档 |
| `crates/opendst-formats` | 纯 Rust KTEX、Atlas XML、BILD v6、ANIM v4、`VRSN` 编解码，`.fev` 事件映射 59/59、`anim_dynamic.zip` 角色加载 18/18、FSB5 Vorbis 音频库解码 143/143 |
| `crates/opendst-world` | 代际 `EntityId`、SoA 世界状态、`FlatSpatialGrid` O(1) 空间哈希、`ServerMap`、`Pathfinder` 与 `NetVarStore` |
| `crates/opendst-lua` | 隔离的 LuaJIT 2.1 GC64 运行时、沙箱与原生 API 绑定，承载正版 `worldgen_main.lua` 和 `sim_main.lua` |
| `crates/opendst-sim` | 纯 Rust 权威模拟、Rayon 线程预算、冲突裁决、生存规则与跨平台确定性 128 位状态摘要 |
| `crates/opendst-persistence` | 原子落盘、`ODSS` / `ODSV` 存档版本演进与 CRC32 校验恢复 |
| `crates/opendst-net` | 原生 UDP 协议帧、AOI 增量、玩家 HUD 与指令同步、局域网发现 |
| `crates/opendst-server` | `--hybrid-lua-day` 无头运行正版 `scripts.zip`，支持 Windows 与 Linux `musl` 静态专服，零音频和 GUI 依赖 |
| `crates/opendst-client` | Vulkan（`wgpu v24`）、30Hz → 240Hz+ 无锁三缓冲 `RenderSnapshotChannel` 与 2D 动态光照。M4.2 验证入口 `--verify-hybrid-240hz`，交互入口 `--hybrid-live` |
| `crates/opendst-bench` | 生产路径压测与确定性回放 CLI |

## 快速启动与常用命令

### Phase 4 混合引擎

在仓库根目录使用 PowerShell。无头满日命令按 Linux 验收参数推进 14,400 ticks。Windows 满日 E2E 会继续推进到换日，验收时共计 14,402 ticks。

```powershell
# 构建 Windows Release 专服与客户端
.\tools\cargo_run.ps1 build -p opendst-server -p opendst-client --release

# 无头运行本机正版脚本，验证 Wilson 造斧与烹饪肉丸（支持 2 天 28,800 ticks 长稳压测）
.\target\release\opendst-server.exe --hybrid-lua-day --hybrid-ticks 14400

# 双分片真多人联机 & 地表↔洞穴 2PC 原子迁移 E2E
.\target\release\opendst-server.exe --hybrid-mp-e2e --data-root "D:\Steam\steamapps\common\Don't Starve Together\data"

# TheSim:FindEntities O(1) 空间网格 vs O(N) 暴力查询精确对照压测
.\target\release\opendst-server.exe --hybrid-bench-spatial --data-root "D:\Steam\steamapps\common\Don't Starve Together\data" --queries 3000

# 本地 RTX 4060 实机 240Hz 混合渲染与官方 PlayerHud + CJK UI 实机验收
.\target\release\opendst-client.exe --verify-hybrid-240hz
.\target\release\opendst-client.exe --verify-ui-e2e

# 全工作区 Release 测试
.\tools\cargo_run.ps1 test --workspace --release

# 交叉编译 Linux x86_64 musl 静态专服与压测程序
.\tools\cargo_run.ps1 build -p opendst-server -p opendst-bench --release --target x86_64-unknown-linux-musl

# v4 净室审计，传入双端产物以执行二进制检查和启动测试
python tools/n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree `
    --linux-bin .\target\x86_64-unknown-linux-musl\release\opendst-server `
    --win-bins .\target\release\opendst-server.exe .\target\release\opendst-client.exe `
    --win-server .\target\release\opendst-server.exe

# 扫描本机正版脚本，统计 API 绑定覆盖率
python tools/v4_api_coverage.py
```

### Phase 3 菜单与局域网联机

```powershell
# 本地开房试玩（18 角色选人 / LAN 联机大厅 / 实时 UDP 回路 + Vulkan 窗口）
.\target\release\opendst-client.exe --menu

# 启动带局域网广播与自动轮转存盘的海洋月岛专服
.\target\release\opendst-server.exe --serve 0.0.0.0:10999 --scenario archipelago --lan-beacon --server-name "OpenDST LAN" --auto-save-secs 300 --save-dir .\saves

# Phase 3 实机视觉、Vorbis PCM 与 LAN 发现验收
python tools/v30_p3_e2e_verify.py --round 1
```

## Phase 1–3 历史纯 Rust 里程碑（Stage 0–18，`v0.4` → `v3.4`）

以下 13 条均已验收，封存于 `archive/v3.4-pure-rust`。各阶段验收范围详见 [docs/ROADMAP.md](docs/ROADMAP.md)。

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
