# OpenDST v0.3 架构白皮书（LuaJIT 2.1 × Rust SoA 双轨透明加速）

> **项目：** OpenDST v0.3（当前里程碑：M1，8/8 门禁全绿）  
> **维护方：** Hakimi Tech Lab / wangxu1428  
> **许可证：** Freeware Non-Commercial / All Rights Reserved（全仓禁 MIT、禁商用）  
> **历史归档：** v0.2 独立原型已封存于 Git 标签 `archive/v0.2-prototype`（M0 基线：`v0.3-m0`）

---

## 1. 架构转向：为什么 v0.3 选择“双轨透明加速”而非山寨重写？

v0.2 验证了纯 Rust 解码正版资产、Vulkan 渲染与 SoA/空间网格的数据局部性价值，但也暴露了“手工复刻玩法逻辑”的根本上限：无法与官方 4,119 个持续更新的 Lua 脚本及数千个 Steam 创意工坊 Mod 保持语义一致。

**OpenDST v0.3 回归正统引擎级路线：**

1. **官方脚本是一等公民（`opendst-lua`）**：以每世界隔离的 `LuaRuntime`（默认 **LuaJIT 2.1 GC64**，保留 **Lua 5.1** 特性开关做确定性对照）直接执行玩家本机正版 Steam DST `scripts.zip`，绝不复制官方脚本进仓，绝不在进程内使用全局静态世界状态。
2. **Rust SoA 透明快路径 + 脏标记自动回退（`opendst-engine`）**：
   - `WorldInstance` 以 SoA 连续内存管理实体位置、存活标志、`NativeComponentMask(u64)`（覆盖官方 `scripts.zip` 全部 42/42 `Entity:Add*()` 原生组件）与 `FlatSpatialGrid`。
   - `DirtyHookTracker` 在全局组件、Prefab 级与单实体槽位三个粒度维护脏位图：`can_use_rust_fast_path(slot, component_bit)` 为 `true` 时直接走 Rust SoA 快路径；一旦任意 Mod 挂钩或覆写了目标组件/Prefab/实体，即无缝回退 LuaJIT 执行，兼顾性能与 100% 语义保真。
3. **单进程多世界并行（`ShardManager`）**：将原生 DST 割裂的 `Master` + `Caves` 双进程合入同一无头服务端进程，每个分片拥有独立 `WorldInstance` 与独立 `LuaRuntime`，通过 `rayon` 并行步进，并通过零拷贝内存队列（`enqueue_transfer` / `drain_transfers_for`）完成跨层传输。
4. **跨平台无头专服与可插拔传输层（`opendst-server` + `opendst-net`）**：专服 crate 严格零 GPU / 窗口 / Win32 UI 依赖，可在 Linux/Windows 无头环境一致编译；网络层抽象 `ServerTransport` / `ClientTransport` 边界，当前内置纯 stdlib `UdpServerTransport` / `UdpClientTransport` 与 16B `ODST` CRC32 帧头 + `ModListManifest`，未来可解耦接入外部协议桥接器。
5. **纯正版资产 Vulkan 客户端（`opendst-client`）**：剥离 v0.2 所有伪玩法/程序化 Voronoi 代码，保留 `wgpu v24` 2.5D 渲染器、Klei KTEX/Atlas/BILD/ANIM/VRSN 真实存档加载器与最小化性能 HUD。

---

## 2. 七 Crate 模块架构与依赖边界

```mermaid
flowchart TD
    Steam["本机正版 Steam DST<br/>data/ + scripts.zip + saves"]

    VFS["opendst-vfs<br/>只读多源 VFS + 存档/工坊发现"]
    FMT["opendst-formats<br/>KTEX / Atlas / BILD / ANIM / VRSN"]
    ENG["opendst-engine<br/>WorldInstance / ShardManager(rayon) / Spatial / DirtyHookTracker / 44 NativeComponents"]
    LUA["opendst-lua<br/>每世界隔离 LuaJIT 2.1 GC64 / Lua 5.1 运行时"]
    NET["opendst-net<br/>Transport 抽象 + UDP + 16B ODST CRC32 + ModListManifest"]
    SRV["opendst-server (跨平台无头)<br/>Master+Caves 同进程启动器 (零 GPU/Win32)"]
    CLI["opendst-client (Vulkan 2.5D)<br/>wgpu v24 + winit 0.30 真实资产渲染与存档查看器"]

    Steam --> VFS
    VFS --> LUA
    VFS --> SRV
    VFS --> CLI
    FMT --> CLI
    ENG --> SRV
    ENG --> CLI
    LUA --> SRV
    NET --> SRV
```

---

## 3. 演进路线（M0 → M5）

| 里程碑 | 核心目标 | 验收标准（诚实、可复现） |
| :--- | :--- | :--- |
| **M0** | 架构净化、LuaJIT 2.1 GC64 工具链打通、7-Crate 干净工作区、`Master+Caves` 官方核心脚本同进程启动、真实存档 Vulkan 渲染、自动化脚本 API 审计与报错定位工具 | 已完成（`v0.3-m0`，6/6 门禁，`Entity` 42/42） |
| **M1（当前）** | 纯 Rust `WorldSim` 核心（`opendst-engine/src/worldsim.rs`）+ `mlua::UserData` 56/56 绑定（`opendst-lua/src/worldsim.rs`）+ `VRSN` 字节级编解码（`opendst-formats/src/save.rs`）+ `opendst-server --generate-world` + `worldgen_diff.py` 质量对比 | 8/8 门禁全绿（`docs/verify_report_m1.json`）：75/75 Release 测试 0 警告、`Entity` 42/42、`WorldSim` 56/56、Forest `17,028` ents (`cos=0.9046`, `J=1.0000`) & Caves `13,083` ents (`cos=0.8961`, `J=1.0000`)、3 张 Vulkan 1280×720 实景截图 |
| **M2** | 官方 `main.lua` 引导、Prefab 工厂与 `Entity` 原生组件实例桥接 | 真实官方世界在无头专服中稳定 Tick |
| **M3** | `DirtyHookTracker` 驱动的 Rust SoA 透明快路径与 Mod 钩子降级验证 | 启用真实工坊 Mod 零崩溃且未挂钩实体走 Rust 快路径 |
| **M4** | `opendst-server` ↔ `opendst-client` 实时联机与 Master/Caves 跨层迁移 | 真实网络同步状态并在 Vulkan 客户端实时呈现 |
| **M5** | 真实官方脚本同口径性能基准与跨平台发布打磨 | 同官方专服执行完全一致脚本下的真实吞吐实测报告 |

---

## 4. 净室合规与安全红线

1. 仓库内严禁携带任何 Klei `.tex` / `.ktex` / `.bin` / `.fev` / `.fsb` / `.scml` / `.ksh` / `scripts.zip` 文件或官方源码拷贝。
2. `TheInventory:CheckOwnership` 恒返 `false`，不伪造官方皮肤所有权，不实现 Klei 官服鉴权。
3. 严禁修改玩家 Steam 正版安装目录或生产存档。
4. 全仓许可证统一 `LicenseRef-Freeware-Non-Commercial`（Freeware Non-Commercial / All Rights Reserved），严禁 MIT。
