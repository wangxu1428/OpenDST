# OpenDST v0.2 冻结跨 Crate 接口契约（SPEC_CONTRACT v0.2）

> 所有并发 `sol` 工人必须严格遵守本契约中的模块路径、公开结构体与函数签名；严禁私自破坏已有 `opendst-vfs` / `opendst-formats` 公共 API。

## 1. `opendst-vfs`（既有接口保持兼容 + Phase 3 扩展）
- 保留：`DstInstallation`, `VirtualFs`, `SaveClusterInfo`, `discover_local_saves`, `latest_save`, `cluster_latest`
- Phase 3 新增：
  - `pub struct WorkshopModDir { pub workshop_id: String, pub path: PathBuf }`
  - `pub fn discover_workshop_mods(install: &DstInstallation) -> Vec<WorkshopModDir>`
  - `VirtualFs::mount_mod_root(&mut self, mod_path: &Path) -> Result<(), VfsError>`

## 2. `opendst-formats`（既有接口保持兼容 + Phase 2 扩展）
- 保留：`ktex`, `atlas`, `anim`, `save`
- Phase 2 新增 `pub mod snapshot`：
  - `OpenDstSnapshot`（`magic = "ODSTSNAP"`, `version = 1`），支持 `to_bytes()` / `from_bytes()`

## 3. `opendst-sim`（v0.2 核心多线程 ECS 模拟层）
- `pub mod spatial`：
  - 保留 `morton_encode_2d`, `SpatialGrid2D`
  - 新增 `FlatSpatialGrid`（`Sync + Send`，`[-2048, 2048]`，`cell_size = 4.0`，2-pass counting sort CSR，无锁 `&self` `query_radius` 与 `find_nearest`）
- `pub mod tuning`：
  - `OfficialTuning`（`core: CoreTuning`, `raw_numbers: FxHashMap<String, f64>`, `world_tiles: FxHashMap<String, u16>`）
  - `OfficialTuning::extract_from_vfs(&VirtualFs) -> Result<Self, SimError>`
  - `OfficialTuning::default_cleanroom() -> Self`
- `pub mod ecs`：
  - `PrefabId(u16)`, `PrefabRegistry`, `SgState`, `WorkAction`, `BrainKind`, `ModHookEvent`, `HOOK_*` 位掩码、`COMP_*` 位掩码
  - `EcsWorld`（纯 SoA 连续数组，零每实体堆分配，自由槽位回收，`lua_hook_mask: Vec<u64>`）
- `pub mod systems`：
  - `EcsWorld::step_parallel(&mut self, dt: f32) -> TickSummary`（4 阶段：`rayon` 生态三维并行 → `FlatSpatialGrid::rebuild` → `rayon` AI/碰撞/火焰/查理并行 → 确定性提交 + 稀疏 `ModHookEvent` 输出）
  - `run_apples_to_apples_survival_bench(total_entities: usize, mobile_ratio_pct: usize, ticks: usize) -> SurvivalBenchReport`
- Phase 2 新增 `pub mod gameplay`：`Inventory`, `RecipeRegistry`, `PlayerController`, `cmd_move_intent`, `cmd_smart_action`, `cmd_force_attack`, `cmd_use_slot`, `cmd_craft`
- Phase 4 新增：`pub mod worldgen`, `pub mod seasons`, `pub mod cooking`, `pub mod boss_ai`
- 向后兼容保留：`SimWorld`, `LuaHost`, `ScriptProvider`, `ZipScriptProvider`

## 4. `opendst-modcompat`（Phase 3 零驻留开销工坊沙盒）
- `pub mod modinfo`：`ModInfo`, `parse_modinfo`
- `pub mod sandbox`：`ModTier`, `ModHost`, `load_mod`, `apply_postinits`, `dispatch_hook_events`
- `pub mod audit`：`WorkshopAuditSummary`, `audit_local_workshop_mods`

## 5. `opendst-net`（Phase 5 权威 UDP + AOI 增量）
- `pub mod protocol`：`PacketKind`, `PacketHeader` (16B `ODST` + CRC32), `QuantizedEntityNetState` (12B), `ClientHello`, `ServerWelcome`, `ClientInput`, `ReliableCmd`, `AoiDeltaSnapshot`
- `pub mod server`：`AuthoritativeNetServer`, `NetBenchReport`, `run_100_players_50k_entities_udp_bench`
- `pub mod client`：`PredictedNetClient`

## 6. `opendst-viewer`（既有 CLI 兼容 + 可玩/联机/新世界）
- 保留：`--screenshot`, `--bench-frames`, `--showcase`, `--save`
- Phase 2/4/5 新增：`--play`, `--new-world`, `--seed`, `--gameplay-screenshots`, `--save-snapshot`, `--host`, `--connect`
