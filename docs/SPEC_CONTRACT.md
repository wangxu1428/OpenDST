# OpenDST v0.3 跨 Crate 冻结接口契约（SPEC_CONTRACT v0.3 M0）

> 本契约记录 OpenDST v0.3 M0 阶段 7 个工作区 Crate 的稳定公共边界。所有后续里程碑（M1 → M5）在此基础上增量演进，严禁引入进程级全局世界静态状态或向无头专服泄漏 GPU/Win32 UI 依赖。

## 1. `opendst-vfs`
- `DstInstallation::{from_root, discover}`
- `VirtualFs::{open, mount_mod_root, mounted_mod_roots, install, read_file, exists, read_script, list_scripts, read_anim_zip, list_anim_zips, list_tile_textures}`
- `SaveClusterInfo`, `WorkshopModDir`, `discover_local_saves`, `discover_workshop_mods`

## 2. `opendst-formats`
- 纯 Rust 解码模块：`pub mod anim`, `pub mod atlas`, `pub mod ktex`, `pub mod save`
- 统一错误类型：`FormatError`（已移除 v0.2 原型遗留的 `snapshot` 模块）

## 3. `opendst-engine`（纯跨平台，零 Win32 / GPU / `mlua` 依赖）
- `pub mod spatial`:
  - `morton_encode_2d(x: u16, y: u16) -> u32`
  - `SpatialGrid2D`（`new`, `clear`, `insert`, `update`, `remove`, `query_radius_into`）
  - `FlatSpatialGrid`（`WORLD_HALF`, `CELL_SIZE`, `GRID_DIM`, `NUM_CELLS`）
- `pub mod components`:
  - `NativeComponentKind`（44 项原生组件，覆盖官方 `scripts.zip` 全部 42/42 `Entity:Add*()` 调用；提供 `COUNT`, `ALL`, `from_klei_name`, `klei_name`, `bit`）
  - `NativeComponentMask(pub u64)`（`EMPTY`, `new`, `from_kind`, `contains`, `insert`, `remove`, `raw`, `is_empty`, `count`, `union`, `intersects`）
- `pub mod hooks`:
  - `HookLayer::{RustFastPath, LuaFallback}`
  - `DirtyHookTracker`（每实体 `lua_hook_mask: Vec<u64>` + 每 Prefab 脏掩码 + 全局组件脏掩码；核心门控 `can_use_rust_fast_path(&self, slot: usize, component_bit: u64) -> bool`）
- `pub mod world`:
  - `WorldId(pub u32)`, `ShardKind::{Master, Caves}`, `EntityId(pub u32)`, `WorldConfig`, `WorldTickStats`
  - `WorldInstance`（严格零进程级全局静态状态；`new`, `spawn_entity`, `despawn_entity`, `set_velocity`, `position`, `prefab`, `native_mask`, `slot_of`, `spatial_grid`, `hooks`, `hooks_mut`, `step_tick`）
- `pub mod shard`:
  - `ShardTransferEvent`, `ShardTickReport`
  - `ShardManager`（`new`, `add_shard`, `shard_count`, `shard`, `shard_mut`, `shards`, `enqueue_transfer`, `drain_transfers_for`, `step_all_parallel` 基于 `rayon::prelude::*`）

## 4. `opendst-lua`（每世界隔离，零全局静态状态）
- Cargo 特性：`default = ["luajit"]`、`luajit = ["mlua/luajit", "mlua/vendored"]`、`lua51 = ["mlua/lua51", "mlua/vendored"]`
- 公共接口：
  - `LuaError::{Provider, Lua, Runtime}`
  - `pub trait ScriptProvider: Send + Sync`（已为 `opendst_vfs::VirtualFs` 实现）
  - `LuaEngineKind::{LuaJit21, Lua51}`
  - `OfficialCoreSummary`（`engine_kind`, `lua_version`, `jit_version`, `gc64`, `world_tiles_count`, `tuning_entries_count`, `class_loaded`, `loaded_scripts`）
  - `LuaRuntime::{new, engine_kind, lua, exec_script, boot_official_core}`

## 5. `opendst-net`（纯跨平台，零 `opendst-sim` / GPU / Win32 依赖）
- `pub mod transport`:
  - `PeerId(pub u64)`, `DeliveryMode::{ReliableOrdered, Unreliable}`, `TransportError`, `TransportEvent::{Connected, Disconnected, Message}`
  - `ServerTransport`, `ClientTransport`
  - `UdpServerTransport`, `UdpClientTransport`（纯 `std::net::UdpSocket`）
- `pub mod protocol`:
  - 16B `ODST` CRC32 帧头（`PROTO_MAGIC`, `PROTO_VERSION`, `HEADER_SIZE`, `MAX_UDP_PACKET`, `PacketHeader`）
  - `PacketKind::{ClientHello, ServerWelcome, ModManifest, ClientInput, AoiDeltaSnapshot, Ping, Pong}`
  - `ModEntry`, `ModListManifest`, `ClientHello`, `ServerWelcome`, `ClientInput`, `QuantizedEntityNetState`, `AoiDeltaSnapshot`
  - `encode_packet`, `decode_packet`, `NetError`

## 6. `opendst-server`（无头跨平台专服二进制）
- 依赖边界：仅依赖 `opendst-vfs`, `opendst-engine`, `opendst-lua`, `opendst-net` 及纯跨平台基础库（严禁 `wgpu`/`winit`/`windows-sys`/`winapi`）
- M0 CLI：`--check-boot`、`--ticks <usize>`（默认 5）、`--dst-dir <Option<PathBuf>>`

## 7. `opendst-client`（Vulkan 2.5D 真实资产客户端）
- 依赖边界：仅依赖 `opendst-vfs`, `opendst-formats`, `opendst-engine` 及 `wgpu v24` / `winit 0.30` 等渲染基础库
- M0 CLI：`--save`, `--cluster`, `--showcase`, `--camera-mode`, `--time`, `--screenshot`, `--width`, `--height`, `--bench-frames`, `--vsync`, `--dst-dir`

## 8. 开发工具链（`tools/`，纯 Python 3 标准库）
- `tools/audit_scripts_api.py`：扫描本机 `scripts.zip` 与 Rust 实现覆盖率
- `tools/boot_trace.py`：解析 Lua 报错并回查 `scripts.zip` 上下文定位下一个缺失绑定
- `tools/parity_harness.py`：自动化校验 LuaJIT 2.1 vs Lua 5.1 同口径输出与 `opendst-server` 零 GPU/Win32 依赖树
- `tools/verify_opendst.py`：OpenDST v0.3 M0 六门禁全链路验收脚本（输出 `docs/verify_report_m0.json`）
