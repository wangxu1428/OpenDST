# OpenDST v0.3 — 双轨原生重构《饥荒联机版》（LuaJIT 2.1 + Rust SoA）

> **许可证：** Freeware Non-Commercial / All Rights Reserved（全仓禁 MIT、禁商用）  
> **当前里程碑：** **M0 — 架构净化、LuaJIT 2.1 GC64 工具链打通、多世界同进程底座与真实资产渲染基线**  
> **v0.2 原型归档：** 已完整封存至 Git 标签 `archive/v0.2-prototype`

## 架构定位

OpenDST v0.3 彻底放弃 v0.2 的“独立山寨玩法原型”路线，采用 **LuaJIT 2.1（GC64）× Rust SoA 透明加速双轨架构**：

1. **100% 兼容原版与工坊生态的基线执行层（`opendst-lua`）**：以每个世界独立的 `LuaRuntime` 直接加载玩家本机正版 Steam DST `scripts.zip` 未修改脚本（零进程级全局静态状态），支持默认 `LuaJIT 2.1 (GC64)` 与对照特性 `lua51` 双后端同口径校验。
2. **多世界同进程引擎与透明加速底座（`opendst-engine`）**：单进程内由 `ShardManager` 通过 `rayon` 并行驱动 `Master`（地上）+ `Caves`（洞穴）等多个 `WorldInstance`，内建 44 项原生 `Entity:Add*()` 组件位掩码（覆盖官方 `scripts.zip` 全部 42/42 审计项）、`SpatialGrid2D` / `FlatSpatialGrid` 空间索引与 `DirtyHookTracker` 脏标记门控（未遭 Mod 挂钩的实体走 Rust SoA 快路径，被 Mod 挂钩的实体/组件透明回退 LuaJIT）。
3. **跨平台无头专服与解耦网络传输层（`opendst-server` + `opendst-net`）**：严禁引入任何 Win32 UI / GPU / 窗口依赖，抽象 `ServerTransport` / `ClientTransport` 边界以便后续解耦接入桥接传输层，保留 16B `ODST` + CRC32 帧头与 `ModListManifest`。
4. **纯正版资产 Vulkan 2.5D 客户端（`opendst-client`）**：基于 `wgpu v24` + `winit 0.30`，只读解码本机正版 KTEX / Atlas XML / BILD v6 / ANIM v4 与真实 `VRSN` 存档快照，提供离线截图、GPU 帧率压测与交互式真实存档查看器。

## 诚实 M0 现状与演进路线（M0 → M5）

| 里程碑 | 目标范围 | 当前状态 |
| :--- | :--- | :--- |
| **M0** | 7-Crate 架构净化、LuaJIT 2.1 GC64 工具链打通、官方核心脚本（`class` / `constants` / `tiledefs` / `tuning`）双世界启动、`opendst-server --check-boot`、真实存档 Vulkan 渲染、开发审计工具链 | **当前交付** |
| **M1** | 补齐 `WorldSim` / `TheSim` / `TheShard` 关键原生绑定，驱动官方 `worldgen_main.lua` 生成完整世界 | 规划中 |
| **M2** | 接入官方 `main.lua` / `sim` 初始化、Prefab 注册表与原生 `Entity` 组件桥接 | 规划中 |
| **M3** | `DirtyHookTracker` 驱动的 Rust SoA 热点系统透明加速（空间查询、Transform、物理、状态同步）与 Mod 兼容验证 | 规划中 |
| **M4** | `opendst-server` ↔ `opendst-client` 实时多人协议联机、Master/Caves 零拷贝跨层迁移与客户端表现层同步 | 规划中 |
| **M5** | 真实官方脚本同口径性能基准、全量工坊 Mod 回归测试与跨平台发布打磨 | 规划中 |

> **说明：** M0 尚未进入完整可玩生存循环或跨引擎吞吐倍率宣传阶段，所有门禁仅记录真实、可复现的工程验证数据（见 `docs/verify_report_m0.json` 与 `docs/api_coverage_m0.json`）。

## 七 Crate 工作区结构

1. `crates/opendst-vfs` — 正版 Steam DST 自动探测、只读多源 VFS、本地存档与工坊 Mod 目录发现
2. `crates/opendst-formats` — 纯 Rust KTEX / Atlas XML / BILD v6 / ANIM v4 / `VRSN` 存档与 DNH 2.0 解码器
3. `crates/opendst-engine` — 零全局状态 `WorldInstance` / `ShardManager`（`rayon` 并行）、`SpatialGrid2D` & `FlatSpatialGrid`、`NativeComponentKind`（44 项，覆盖 `scripts.zip` 42/42）、`DirtyHookTracker` 双轨门控
4. `crates/opendst-lua` — 每世界隔离的 `LuaRuntime`（默认 `luajit` 2.1 GC64，支持 `--no-default-features --features lua51` 对照）
5. `crates/opendst-net` — 解耦 `ServerTransport` / `ClientTransport` + `UdpServerTransport` / `UdpClientTransport` + 16B `ODST` CRC32 协议帧与 `ModListManifest`
6. `crates/opendst-server` — 跨平台零 GPU/Win32 无头专服二进制（`--check-boot` 同进程拉起 Master + Caves 并验证官方核心脚本）
7. `crates/opendst-client` — `wgpu v24` Vulkan 2.5D 真实资产渲染引擎与本机 Steam 存档查看器

## 快速构建与验收

```powershell
# 全链路 6 门禁验收（生成 docs/verify_report_m0.json 与 docs/api_coverage_m0.json）
python tools/verify_opendst.py

# 无头专服双世界官方脚本启动检查
target\release\opendst-server.exe --check-boot --ticks 5

# 启动本机真实 Steam DST 存档 Vulkan 查看器（或双击 根目录 启动OpenDST.bat）
target\release\opendst-client.exe --camera-mode base --time day
```

### 客户端常用参数
- `--save <path>` / `--cluster <name>`：指定本机 Steam DST 存档快照或集群
- `--showcase`：加载正版 Klei 骨骼动画与光影展示场景
- `--camera-mode base|overview|showcase`、`--time day|dusk|night`：控制视角与时段
- `--screenshot <out.png> --width 1280 --height 720`：无头 Vulkan 离线渲染截图
- `--bench-frames 240`：无头 Vulkan GPU 帧率压测

## 净室与合规声明
- 仓库内 **零** Klei 图片、动画、音频、着色器、二进制或 `scripts.zip` 文件。
- `TheInventory:CheckOwnership` 恒返 `false`，不伪造官方皮肤所有权，不实现 Klei 官服鉴权。
- 全仓统一 `LicenseRef-Freeware-Non-Commercial`，严禁 MIT 许可与商业用途。
