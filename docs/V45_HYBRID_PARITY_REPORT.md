# OpenDST Phase 4 (`v4.0` – `v4.5`, Stages M4.0–M4.5) OpenMW 范式混合引擎验收与性能总报告

> **许可证**：`LicenseRef-Freeware-Non-Commercial` / All Rights Reserved（全仓禁商用、0 MIT）
> **报告日期**：2026-12-27
> **架构范式**：OpenMW 范式混合引擎（纯 Rust 240Hz 底座 + 隔离 `crates/opendst-lua` LuaJIT 2.1 GC64 + 只读挂载本机正版 Steam `scripts.zip` 与社区工坊 Mod）
> **主线提交**：`main` 代码合并节点 `28d92b4`（合并 `f6283c5`，归档纯 Rust 里程碑永久封存于 `archive/v3.4-pure-rust` @ `72badd3`）
> **零上下文独立盲审结论**：**M4.0–M4.5 全 6 阶段 100% `VERDICT: APPROVED`（0 P0 / 0 P1 / 0 P2）**；M4.3–M4.5 均由跨厂原生 Codex (`codex::gpt-6.3-astra`) 逐轮盲审清零签放

---

## 1. Phase 4 全阶段里程碑验收总账（`v4.0` → `v4.5`）

| 阶段 | Git Tag | 核心代码提交 | 独立盲审签放（0 P0/P1/P2） | 核心交付成果 |
| :--- | :--- | :---: | :--- | :--- |
| **M4.0** | `v4.0-hybrid-foundation` | `1cee17b` (`5b6cefb`) | R4 `4a61bc01` `APPROVED` | 永久归档 `v3.4`；复活 `opendst-lua`（LuaJIT 2.1 GC64），未修改正版 `worldgen_main.lua` 生成 425×425 Forest (16k+) 与 Caves (10k+)；纯 Rust `.fev`（59/59 文件 / 6,093 事件）与 `anim_dynamic.zip`（18/18 角色）；30Hz→240Hz+ 无锁三缓冲插值 (`392.81 FPS`) 与 2D 动态光照；`n0_isolation_audit.py --policy v4-hybrid` 5/5 PASS |
| **M4.1** | `v4.1-headless-official-sim` | `5fe443e` (`2640a38`) | R5 `f8ed7197` `APPROVED` | 补齐 42/42 原生 `entity:Add*()` 组件与 1,079/1,179（100% 原生 C++ 类方法）绑定；`TheSim:FindEntities` 下沉 `FlatSpatialGrid` O(1) 空间哈希；未修改正版 `sim_main.lua` 双端跑穿整日（Win `14,402 ticks` `22,172` 实体 1:1、A100 Linux `musl` `14,400 ticks` `158.4s` / `3.03×` 实时 `19,552` 实体 1:1），Wilson 造斧、烹饪锅煮肉丸、存档冷重载全绿 |
| **M4.2** | `v4.2-live-240hz-hybrid-client` | `f8d39d1` (`1123335`) | R3 `50222430` `APPROVED` | 30Hz LuaJIT 权威模拟实时驱动 240Hz+ Vulkan (`wgpu v24`) 与 `.fev`→FSB5 Vorbis 音频；RTX 4060 `--verify-hybrid-240hz` 实测 **`486.10 FPS`**（`1% Low 475.87 FPS`、`p99=2.10ms`、218 独立亚帧 `alpha`、2,558–2,712 实时骨骼四边面 0 兜底、`audio_rms=0.1303`、昼夜调色 `0.535 > 0.426 > 0.303`） |
| **M4.3** | `v4.3-official-ui-widgets-and-input` | `d267eca` (`a067f84`) | 跨厂 Codex R6 `codex_700c9d947c832363` `APPROVED` | 原生保留模式 `TheFrontEnd` UI Widget 图、统一客户端输入路由器与 GPU UI 合批/BMFont CJK/硬件 Scissor 裁剪；零报错激活未修改正版 `PlayerHud` + `Controls` + `CraftingMenu` + `StatusDisplays` + `InventoryBar`（88 条实机绘制指令）；实加载 `fonts/fallback_full_packed.zip`（44,201 CJK 字形），实测真实 `scripts/input.lua -> frontend.lua` 中文提交 `"你好DS!"`、威尔逊 `150->75` HP 驱动 `status_meter` 像素变化与紧贴 1px 四边零泄漏裁剪 |
| **M4.4** | `v4.4-community-workshop-mods` | `352b2b9` (`826d7d5`) | 跨厂 Codex R13 `codex_1ed6b46fad507456` `APPROVED` | 工坊 VFS 覆盖挂载、隔离 `modinfo.lua` 求值、Lua 5.1 隐式 `arg` 词法注入、准备态 `modworldgenmain.lua`、`VmBudget` 粘性取消与跨 Mod 所有权链式事务回滚；`OPENDST_REQUIRE_STEAM_MODS=1` 实机跑通 5 大热门真实订阅 Steam 工坊 Mod（`Epic Healthbar` 实机 `deerclops` 触发 `epichealth_proxy`、`Show Me (New)`、`Combined Status`、`Geometric Placement`、`Too Many Items Plus`），`workshop_mod_e2e` **8/8 PASS**、`ents=19,389 == rust_ents=19,389`、`total_errors=0` |
| **M4.5** | `v4.5-multiplayer-240hz-a100-bench` | `28d92b4` (`f6283c5`) | 跨厂 Codex R9 `codex_eb5960dc93daaf34` `APPROVED` | 实装多客户端 TCP 实时同步与地表↔洞穴 2PC 原子跨分片迁移（含租约防幽灵、不可丢弃物品护栏、丢 ACK 对账恢复、AOI 边界隔离）；完成 Win RTX 4060 与云端 A100 Linux `musl` 静态 ELF 双端实机压测（`FindEntities` O(1) vs O(N) **319.39× / 366.28×** 零误差加速、双分片 2PC 往返全绿、云端 A100 2 天 `28,800` ticks 长稳浸泡 **`3.07×`** 实时零漂移、临时资产即焚清零） |

---

## 2. 双端严格分表实测结果（Windows RTX 4060 vs 云端 A100 Linux `musl`）

> 所有基准与 E2E 指标均来自本机与云端真实执行产物，严格区分硬件平台独立制表，零插值、零硬编码指标。

### 2A. 本地 Windows 桌面环境（20 逻辑核 / 31.8 GiB RAM / NVIDIA GeForce RTX 4060 Vulkan）

| 验证项 | 实测结论 | 可复现硬证据 |
| :--- | :-: | :--- |
| **全工作区 10-Crate Release 测试总扫** | **611/611 PASS (+3 专项真 Steam E2E = 614)** | 全 10 个 Crate Release 单测与集成测试 `611/611` 通过（0 failed, 0 compiler warnings），叠加 `official_ui_e2e`、`workshop_mod_e2e` (8/8)、`mp_shard_e2e` (5/5) + `opendst-server live_tests` (21/21) 全绿 |
| **v4 净室隔离与二进制审计** (`n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree`) | **5/5 PASS** | 审计 11 个 `Cargo.toml` / 313 个锁定包 / 0 MIT / 0 Klei 版权资产入库；Lua 运行时零渗透底层 6 个纯 Rust Crate；Win PE (`opendst-server.exe` `23.78 MiB`, `opendst-client.exe` `40.76 MiB`) + Linux `musl` 静态 ELF (`17.06 MiB`) 导入表与 `--check-boot` 启动冒烟全绿 |
| **M4.2 30Hz 正版模拟 → 240Hz+ Vulkan 渲染与真音频** (`--verify-hybrid-240hz`) | **PASS (`486.10 FPS`)** | `avg_fps=486.10 FPS`, `1% Low=475.87 FPS`, `p50=1.25ms`, `p99=2.10ms`；218 独立亚帧 `alpha`、233 独立威尔逊坐标、`2,558–2,712` 实时骨骼四边面（近景 0 兜底）；59 `.fev` / 6,093 音效事件解析 `730` 次 0 错（`audio_rms=0.1303`）；昼夜光影调色 `day=0.535 > dusk=0.426 > night=0.303` |
| **M4.3 正版 `PlayerHud` + CJK + 输入 + GPU Scissor 实机视觉验收** (`--verify-ui-e2e`) | **PASS (主控亲眼 10/10 核验)** | 实机 1600×900 4 面板截图 `1,796,721 B`（1.71 MiB）：未修改正版 `PlayerHud` + `Controls` + `CraftingMenu` + `StatusDisplays` + `InventoryBar`（`player_hud_verified=true`, `player_hud_draw_cmds=88`）；`fonts/fallback_full_packed.zip`（44,201 CJK 字形）+ `dst_buttonfont` + `dst_opensans50`；`quads=482`, `batches=32`, `glyphs_rasterized=477`, `missing_glyphs=0`, `gpu_errors=0`, `unresolved_bindings=0`, `anim_clip_fallbacks=0`；`button_clicks_fired=2`、中文提交 `"你好DS!"`、威尔逊 `150->75` HP 驱动 `status_meter`（`health_meter_pixel_diff_ratio=0.1534`）、1px 四边零泄漏裁剪（`scissor_outside_max_channel_diff=0`, `scissor_interior_edge_min_diff_ratio=1.0`）、UI 合成吞吐 `418.19 FPS` (`2.39ms`) |
| **M4.4 本地 5 大热门真实订阅 Steam 工坊 Mod 全载 E2E** (`OPENDST_REQUIRE_STEAM_MODS=1`) | **8/8 PASS (`168.35s`)** | 同时加载 `1185229307` Epic Healthbar v105（实机 `deerclops` 触发 `epichealth_proxy`）、`2287303119` Show Me (New) v1.0.0、`376333686` Combined Status v1.9.8、`351325790` Geometric Placement v3.2.0、`1365141672` Too Many Items Plus v1.1.3；`ticks=30`、`ents=19,389 == rust_ents=19,389`、`total_errors=0`、`callback_errors=[]` |
| **M4.5 双分片真多人联机 & 地表↔洞穴 2PC 往返迁移** (`--hybrid-mp-e2e`, `seed=20261226`) | **PASS (`341.09s`)** | Forest `15,030` 实体、Caves `11,478` 实体；双客户端 TCP 同步（`wilson_moved=4.04`, `willow_moved=3.75`, 互见于 `players` 与 `frame.entities`）；**Leg 1 地表→洞穴 2PC**：`tid=1`, `save=1,685 B`, `3,328.44ms`, `src 16,479->16,474`, `dst 11,478->11,484`, `ghost=false`, 斧头与 `150/150/200` 完整保真；洞穴 15 ticks（`caves_wilson_moved=4.37`, `sanity 200.0->199.96`）；**Leg 2 洞穴→地表 2PC**：`tid=2`, `save=1,694 B`, **`39.60ms`**, `placed_at_portal_id=1`, `src 12,072->12,067`, `dst 16,474->16,479`, `ghost=false`, `far_aoi_excluded=true` 且回归互见全绿 |
| **M4.5 `TheSim:FindEntities` O(1) 空间网格 vs O(N) 暴力对比** (`--hybrid-bench-spatial --queries 3000`) | **PASS (`319.39×`, 0 误差)** | 实景 `16,224` 活跃实体、`28,888` 命中、`exact_guid_mismatches=0` (`100.0%` 精确一致)；O(1) `FlatSpatialGrid` 均值 **`2.58µs`** (`p50=1.30µs`, `p95=9.70µs`, `p99=16.30µs`, `total=7.73ms`) vs O(N) 暴力均值 **`822.63µs`** (`p50=735.10µs`, `p95=1,447.40µs`, `p99=1,751.90µs`, `total=2,467.90ms`)；分半径加速：`r=4: 968.74×`、`r=8: 715.93×`、`r=16: 333.18×`、`r=32: 141.02×` |

### 2B. 云端 Google Colab A100 Linux 环境（`Linux-6.6.159+-x86_64` / 12 vCPU / `NVIDIA A100-SXM4-40GB` / 静态 `musl` ELF）

| 验证项 | 实测结论 | 可复现硬证据 |
| :--- | :-: | :--- |
| **静态无头专服二进制卫生** (`opendst-server` `x86_64-unknown-linux-musl`) | **PASS (0 动态依赖)** | `17,062,408 B` (`16.27 MiB`)，`static-pie linked`，`HAS_PT_INTERP=False`，`DT_NEEDED=0`，`ldd: statically linked`；0 GPU / 0 GUI / 0 音频 / 0 Vorbis 依赖；`--check-boot` exit 0 |
| **M4.5 `TheSim:FindEntities` O(1) vs O(N) 压测** (`--hybrid-bench-spatial --queries 3000`) | **PASS (`366.28×`, 0 误差)** | 耗时 `52.61s`，实景 `19,266` 活跃实体、`43,536` 命中、`exact_guid_mismatches=0` (`100.0%` 精确一致)；O(1) 均值 **`7.01µs`** (`p50=2.75µs`, `p95=29.81µs`, `p99=56.50µs`, `total=21.03ms`) vs O(N) 均值 **`2,567.86µs`** (`p50=2,285.48µs`, `p95=4,238.98µs`, `p99=4,580.41µs`, `total=7,703.57ms`)；分半径加速：**`r=4: 1,525.68×`**、`r=8: 980.87×`、`r=16: 432.01×`、`r=32: 144.35×` |
| **M4.5 双分片真多人联机 & 地表↔洞穴 2PC 往返迁移** (`--hybrid-mp-e2e`, `seed=20261226`) | **PASS (`93.23s` / 包装 `95.31s`)** | Forest `18,812` 实体、Caves `16,701` 实体；双客户端 TCP 同步（`wilson_moved=4.039`, `willow_moved=3.750`, 互见于 `players` 与 `frame.entities`）；**Leg 1 F→C 2PC**：`tid=1`, `save=1,687 B`, `945.01ms`, `src 20,409->20,404`, `dst 16,701->16,706`, `ghost=false`, 斧头与 `150/150/200` 完整保真；洞穴 15 ticks（`caves_wilson_moved=4.373`, `caves_wilson_received_frames=true`, `sanity 200.0->199.61`）；**Leg 2 C→F 2PC**：`tid=2`, `save=1,678 B`, **`67.57ms`**, `placed_at_portal_id=1`, `src 17,332->17,327`, `dst 20,404->20,409`, `ghost=false`, `far_aoi_excluded=true` 且回归互见全绿 |
| **M4.5 2 完整饥荒日无头长稳浸泡** (`--hybrid-lua-day --hybrid-ticks 28800`, `seed=20261226`) | **PASS (`3.07×` 实时)** | 跑穿 **`28,800` ticks**（`960.00s` 模拟时长，完整穿越 `day/dusk/night`，`autumn`，`cycles=1`），墙钟 **`313.20s`**（均值 **`10.88ms/tick`**，仅占 30Hz 帧预算 `32.6%`）；**`num_ents_lua=20,878 == live_entities_rust=20,878`** 零实体泄漏；`crafted_axe=true`, `cooked_food_prefab="meatballs"`, `player_health=150.0`, `player_hunger=0.0`, `player_sanity=79.85`, `player_temperature=28.46°C`, `find_entities_near_player=58`, `sound_events_emitted=3,403`, `anim_events_dispatched=1,462,857`, `netvar_flushes=8,874` |
| **云端临时正版脚本跑完即焚核验** | **PASS (0 版权残留)** | 实测完成后 `finally:` 自动清空并复核 `/content/opendst_m45/ephemeral_dst`（已消失）与 `/content/opendst_m41`（`HTTP 404`），云端仅保留自研 `opendst-server` 二进制与 3 份纯 JSON 基准报告 |

---

## 3. 诚实工程边界与后续可选打磨方向

1. **零绕过官服与合规边界**：严格遵守净室红线，不接入也不绕过 Klei 官方账号鉴权、在线大厅或付费皮肤校验；联机基于 OpenDST 自研局域网 / 自建分片集群协议运行，全部原版与工坊资源均从玩家本机正版 Steam 安装目录只读挂载。
2. **多人联机桌面交互入口**：M4.5 已在 `opendst-server` 与 `opendst-lua` 完整打通双客户端 TCP 同步与 Forest↔Caves 2PC 原子跨分片迁徙；后续如需面向终端玩家的一键图形化多人联机大厅直连 `--hybrid-live` 多分片集群，可在客户端前端继续深化 UI 对接。
3. **长尾创意工坊 Mod 兼容覆盖**：当前已零报错跑通 5 款机制复杂、覆盖 UI / Prefab / PostInit / WorldGen / Action / RPC / NetVar 的头部真实订阅 Steam Mod；对于依赖未公开 Klei C++ 私有扩展或自定义非标准着色器的极少数长尾 Mod，可随实测案例按需增量补齐绑定。
4. **发布红线**：当前全量源码与标签（`v4.0`–`v4.5`）均仅推送至私有研发仓 `private`；任何面向公开门户或社区的封印成品发布，均须按封印四门禁规范经老大单独拍板后再执行。
