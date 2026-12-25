# OpenDST v0.2 全五阶段验收报告（真实实测硬证据）

> **验证日期：** 2026-12-25  
> **测试环境：** Windows · 20 逻辑核 CPU · NVIDIA GeForce RTX 4060 (Vulkan) · Rust `1.100.1` (`x86_64-pc-windows-gnu` + 自研 `zig_cc`/`lld_linker`)  
> **正版参考：** 本机 Steam `dontstarve_dedicated_server_nullrenderer_x64.exe`（完全隔离临时集群，零污染生产存档/Mod）

---

## 一、五阶段总览与核心指标

### Phase 1：纯 Rust 多线程 SoA/ECS 模拟核 + 官方 DST 专服同口径多档交替对打
- 报告文件：`docs/bench_100x_report.json`（每档均为 `Official -> OpenDST × 3` 交替实测中位数）
- 官方 DST 探针通过 `GLOBAL.SpawnPrefab` 生成真实官方实体，每 tick 强制执行 `orig_Update(1/30)` + `brain.bt:Update()` + `sg:Update()` + `locomotor:OnUpdate(1/30)` + `LongUpdate(1/30)`，与 OpenDST 双层动静分离 `FlatSpatialGrid` + `step_parallel(1/30)`（含移动实体圆圆物理推斥与边界滑移）同场对打：

| 活跃实体规模 | 官方 DST 专服中位耗时 | 官方 Lua 堆内存 | OpenDST Rust 中位耗时 | 实测加速比 |
| :--- | :--- | :--- | :--- | :--- |
| `N = 2,000` (400 活脑) | `7.533 ms` (`132.8 TPS`) | `365 ~ 383 MB` | **`0.0399 ms` (`25,033.8 TPS`)** | **`~188.6×`**（优化前实测 `97.64×` / 单轮 `108.8×`） |
| `N = 3,000` (600 活脑) | `12.200 ms` (`82.0 TPS`) | `350 ~ 430 MB` | **`0.0661 ms` (`15,126.9 TPS`)** | **`~184.5×`**（优化前实测 `99.57×` / 单轮 `138.2×`） |
| **`N = 6,000` (1,200 活脑 · Gate 4)** | **`23.867 ms` (`41.9 TPS`)** | **`500 ~ 504 MB`** | **`0.1453 ms` (`6,881.0 TPS`)** | **`164.23×` PASS**（Round 2 峰值 `169.6×`） |
| `N = 10,000` (2,000 活脑) | *未测* | *未测* | **`0.3204 ms` (`3,120.8 TPS`)** | vs 裸 C++ `FindEntities` `8.950 ms` = **`27.9×`** |
| `N = 15,000` (3,000 活脑) | `51.600 ms` (`19.38 TPS` 掉帧) | **`780 ~ 809 MB`** | *优化前 `1.268 ms`（`788.9 TPS`）* | *优化前实测 `40.71×`* |
| `N = 50,000` (10,000 活脑) | *未测（单线程卡顿不可用）* | *估计 >2 GB* | **`1.327 ms` (`753.5 TPS`)** | — |
| `N = 100,000` (20,000 活脑) | *未测（OOM 级风险）* | *OOM 级* | **`2.429 ms` (`411.6 TPS`)** | — |

> **关键优化与门禁说明**：`tools/verify_opendst.py` Gate 4 始终保持严格无弱化断言 `speedup_x >= 100.0`（`docs/bench_100x_report.json` 中 `meets_100x_single_scale: true`）。核心突破来自**双层动静分离 `FlatSpatialGrid`**（静止实体驻留 `static_layer` 直至 `mark_static_dirty`，动态实体每 tick 重建 `dynamic_layer`，配合 `world_tag_union` / `cell_tag_union` O(1) 位图剪枝、缓存 `entity_cells`、`* INV_CELL_SIZE_F64` 无除法映射与可复用草稿池），以及 Pass 3 仅评估动态槽位与精简 `ActionDelta`。

### Phase 2：可玩生存闭环 + 纯 Rust `ODSTSNAP` 无损快照 + Vulkan 生存 HUD
- `headless_600_tick_survival_loop` 单测 **PASS**（采集草/树枝/燧石 → 合成斧头 → 砍倒常青树 → 捡木头 → 造篝火躲避查理 → 击杀蜘蛛 → 拾取怪物肉）。
- `ODSTSNAP` v1（`20,000` 实体，`3.37 MB`）：序列化 **`7.80 ms`**，反序列化 **`9.87 ms`**。
- `opendst-viewer` 接入 `--play`, `--new-world`, `--seed`, `F5/F9` 存读档、`C` 烹饪锅、生存三维/温度/昼夜/快捷栏/查理警告 HUD 及 `启动OpenDST.bat`。

### Phase 3：零驻留开销创意工坊 Mod 兼容层（`opendst-modcompat`）
- 报告文件：`docs/workshop_mod_audit.json`
- 本机实测扫描 **93** 个带 `modinfo.lua` 的真实 Steam 创意工坊 Mod：
  - `modinfo.lua` 解析成功：**`92 / 93` (98.9%)**
  - 分级：`ClientOnlySkipped = 47` · `TierA_ZeroTickDataMod = 5` · `TierB_EventHookedGameplayMod = 2` · `TierC_UnsupportedDeepPatch = 38`
  - 真实捕获：**`31` 次 `TUNING` 写入**、**`2` 个 `AddRecipe` 配方**、**`9` 个 `AddPrefabPostInit`**
  - 稳定性：**`0` Rust panic**
  - 50,000 实体挂 Mod 实测运行时开销：`baseline = 3.56 ms` vs `modded = 3.14 ms`（**`0.0%` 额外损耗**）

### Phase 4：Voronoi 7 群系世界生成 + 烹饪锅矩阵 + 四季天气 + Boss AI
- `worldgen.rs`：确定性 XorShift64 + 7 群系 Voronoi + 放射状卵石路 + 海岸海浪 + 传送门/猪村/蛛巢/触手/龙蝇地标。
- `seasons.rs`：16 段昼夜（480s/天）、四季温差曲线（冬 `-20°C` / 夏 `55°C`）、雨天潮湿理智衰减、冻伤/过热扣血、巨鹿与龙蝇触发。
- `cooking.rs`：原版 4 槽烹饪锅优先级矩阵（肉丸/怪物千层饼/饺子/肉汤/龙蝇派/保底湿腻焦糊）+ Mod `AddIngredientValues` 热扩展。
- `boss_ai.rs`：独眼巨鹿冰霜拍击 AOE 拆家 + 降温；龙蝇半血暴怒火焰环 AOE + 升温。

### Phase 5：纯 Rust 权威 UDP 多人同步（`opendst-net`）
- 报告文件：`docs/net_100p_50k_report.json`
- 真实 OS 回环 UDP Socket 压测（**`100` 实时玩家 + `50,000` 全活跃生存实体**，60 tick）：
  - 连接与同步：**`100 / 100`**
  - 服务器平均 Tick：**`4.626 ms`（`216.16 TPS`）**
  - 人均下行带宽：**`34.75 KB/s`**
  - 最大 UDP 数据包：**`1,186 B`**（严格 `<= 1,400 B` MTU 零分片）
  - CRC32 错误：**`0`**

### 综合门禁（`docs/verify_report.json`，2026-12-25 09:56:25）
- **8 / 8 门禁全部 `PASS`**（`overall: PASS`）：73 文件净室/禁 MIT 审计 `0` 问题、64/64 release 单测 `0` 警告、`opendst-viewer.exe`（`22.3 MB`）编译成功、Gate 4 **`164.23×`** 严格达标、93 个真实工坊 Mod 审计 `0` panic / `0.0%` 运行时损耗、100 人 × 5 万实体 UDP **`216.16 TPS`**、8 张 1280×720 渲染截图全绿、RTX 4060 Vulkan 240 帧基准（`CLUSTER_7`，20,794 实体）**`779.75 FPS`（`1.282 ms/frame`，`p1_low = 349.8 FPS`，90 draw calls，372,600 三角形）**。

---

## 二、视觉目检与渲染修复记录
经两轮独立只读 `Visual QA` 子代理目检全部 4 张新玩法截图及 2×2 拼图，发现并根治：
1. 修复 `run_gameplay_screenshots` 跨场景复用 `WgpuRenderer` 导致贴图 ID 撞车引发的 `06`/`07` UV 花屏；
2. 修复 `catalog.rs` 中 `deerclops_build.zip`、`dragonfly_build.zip`、`spider_build.zip` / `ds_spider_basic.zip`、`rabbit_build.zip` / `ds_rabbit_basic.zip` 名称缺失；
3. 升级 `hud.rs` 版本号 `OPENDST V0.2`，下移 `DANGER: CHARLIE` 横幅避开左上角性能面板，扩展快捷栏短名显示；
4. 拉远 `08_procedural_voronoi_biomes.png` 俯瞰相机与远裁面，完整呈现 7 群系 + 放射公路 + 海岸海浪。

---

## 三、诚实边界声明（测了什么 / 没测什么）
- **已实测**：6 Crate release 单测、本机官方 DST 专服 3 档同口径交替对打、93 个真实 Steam 工坊 Mod 隔离审计、100 人 × 5 万实体真实 UDP 回环压测、8 张 RTX 4060 Vulkan 1280×720 实机渲染 + 240 帧基准、独立子代理视觉目检、净室合规与禁 MIT 扫描。
- **尚未实测 / 后续演进**：
  1. 实时桌面交互窗口（`winit` 前台键鼠连招、连续多小时游玩手感）已编译打包进 `启动OpenDST.bat`，尚未人工前台长测；
  2. `opendst-modcompat` 当前实现了 Tier-A/B 数据与事件桥（覆盖 `TUNING`/`AddRecipe2`/`AddPrefabPostInit`/`ListenForEvent`），对 38 个深度改写官方内部 UI/私有 upvalue 的 Tier-C 大型内容 Mod 仍处于安全隔离状态；
  3. 公网 NAT 穿透 / 丢包重传 / 洞穴分片迁移与完整百余种原版 Prefab 玩法细节属于后续迭代范畴。
