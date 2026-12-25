# OpenDST v0.2 架构白皮书（真·全栈 Rust 百倍重写 + 零驻留开销工坊 Mod 兼容）

> **项目：** OpenDST v0.2  
> **维护方：** Hakimi Tech Lab / wangxu1428  
> **许可证：** Freeware Non-Commercial / All Rights Reserved（全仓禁 MIT、禁商用）  
> **核心定位：** **100% 纯 Rust 多线程 SoA/ECS 从头重写《饥荒联机版》底层引擎与全套核心玩法逻辑（每帧 `0.00 ms` 原版 Lua 参与）**；运行时只读挂载玩家本机正版 Steam DST 资产与 `scripts.zip` 静态数据表；外挂零驻留开销的创意工坊 Mod 尝试性兼容沙盒（`opendst-modcompat`）。

---

## 1. 为什么 v0.2 彻底告别「小打小闹」？

M1（v0.1）证明了我们能以纯 Rust 解码正版 Klei 资产、读取真实存档并达到 921 FPS Vulkan 渲染，但若继续让官方 4,119 个单线程 Lua 5.1 脚本留在每帧主循环里，受阿姆达尔定律限制，服务端模拟永远无法突破 5×～15× 天花板。

**OpenDST v0.2 采用 Hyperion 式主干重写 + 零开销 Mod Shim 双轨架构：**

1. **原版玩法 100% Rust 多线程 SoA/ECS (`opendst-sim`)**：移动碰撞、状态机、三维与温湿度、查理黑暗袭击、腐烂/生长/燃料/燃烧、砍挖采造、烹饪锅矩阵、AI 寻路与战斗、四季天灾与 Boss 机制全部编译为原生 Rust 代码，由 `rayon` 多核并行驱动，**零 GC 停顿、每帧 0 原版 Lua 执行**。
2. **官方 `scripts.zip` 仅在启动期读取一次（~20 ms）**：只读抽取官方 `5,434` 项 `TUNING` 平衡数值与 `79` 种 `WORLD_TILES` 到强类型 Rust 结构后立即销毁临时 Lua 状态。仓库零 Klei 版权资产或数值拷贝。
3. **创意工坊 Mod 按 `lua_hook_mask: u64` 三级兼容 (`opendst-modcompat`)**：
   - **Tier-A（零运行时损耗）**：`TUNING` / `AddRecipe` / `AddRecipe2` / `AddIngredientValues` / `AddPrefabPostInit` 属性修改，直接在启动/生成阶段写入 Rust ECS 字段，运行时 **0 Lua 调用**。
   - **Tier-B（离散事件桥接）**：注册了 `ListenForEvent` 的实体在 `EcsWorld::lua_hook_mask[slot]` 打位标记；全图 99.9% 未挂钩实体永不跨界，仅在匹配事件发生时才微秒级进入 Lua 5.1 沙盒。
   - **Tier-C（安全隔离）**：强扒 Klei 私有 `debug.setupvalue` 的黑魔法 Mod 被捕获分类并安全跳过，绝不崩服。
4. **纯 Rust 权威 UDP 多人同步 (`opendst-net`)**：16B 帧头 + CRC32 校验 + 半径 `64.0 wu` AOI 量化增量快照（12B/实体，严格 `< 1,400 B` MTU）+ 客户端预测回滚，目标单服承载 **100 名实时 UDP 玩家 + 50,000 活跃实体稳定 `>= 60 TPS`**。

---

## 2. 六 Crate 模块架构与单向依赖

```mermaid
flowchart TD
    Steam["本机正版 DST<br/>data/ + scripts.zip"]
    WS["Steam Workshop<br/>content/322330/* (101 Mods)"]

    VFS["opendst-vfs<br/>只读多源 VFS + 存档与工坊发现"]
    FMT["opendst-formats<br/>KTEX / Atlas / BILD v6 / ANIM v4 / VRSN / ODSTSNAP"]
    SIM["opendst-sim<br/>rayon 多线程 SoA ECS / FlatSpatialGrid / 世界生成 / 烹饪 / Boss"]
    MOD["opendst-modcompat<br/>Tier-A/B/C 工坊沙盒 + lua_hook_mask 事件桥"]
    NET["opendst-net<br/>权威 UDP 服务器 / AOI 增量快照 / 客户端预测"]
    VIEW["opendst-viewer<br/>wgpu v24 Vulkan 渲染 / 可玩生存 HUD / winit 交互窗口"]

    Steam --> VFS
    WS --> VFS
    VFS --> FMT
    VFS --> SIM
    VFS --> MOD
    FMT --> SIM
    FMT --> VIEW
    SIM --> MOD
    SIM --> NET
    MOD --> NET
    SIM --> VIEW
    MOD --> VIEW
    NET --> VIEW
```

---

## 3. 五阶段交付总纲（Phases 1 → 5）

| 阶段 | 核心交付 | 硬验收门禁 |
| :--- | :--- | :--- |
| **Phase 1** | `FlatSpatialGrid`（无锁 CSR 并行查询）、`OfficialTuning`（启动期一次性抽取）、`EcsWorld`（SoA + `lua_hook_mask`）、`rayon` 多线程生存 Tick 系统 | 与本机官方 `dontstarve_dedicated_server_nullrenderer_x64.exe` 交替 A/B 同口径压测，实测模拟吞吐 **`>= 100×`** |
| **Phase 2** | 玩家移动/采集/砍挖/建造/装备/进食/战斗/查理黑夜、纯 Rust `.odst` 快照存读档、`opendst-viewer --play` 生存 HUD 与状态机动画 | 600-tick 无头自动生存闭环全通 + `F5/F9` 无损存读档 + 实时 Vulkan 渲染 |
| **Phase 3** | `opendst-modcompat`（`modinfo.lua`、`modmain.lua`、`TUNING`/`AddRecipe2`/`AddIngredientValues`/`AddPrefabPostInit`/`ListenForEvent`） | 全量审计本机 **101 个真实 Steam 工坊 Mod**：`0` Rust panic、启 Mod 后 5 万实体 Tick 开销 **`< 5%`** |
| **Phase 4** | Voronoi 7 群系程序化世界生成、4 槽烹饪锅优先级求解器、16 段昼夜 + 四季温湿度/雨雪/野火、巨鹿与龙蝇多阶段 AOE Boss | 确定性世界生成、全食谱优先级矩阵、四季冻伤/过热与 Boss 拆家战斗测试全绿 |
| **Phase 5** | `opendst-net`（`ODST` 16B UDP 帧 + CRC32 + AOI `12B/entity` 量化增量 + 客户端预测回滚） | 真实回环 OS Socket **100 玩家 + 50,000 活跃实体**压测：`100/100` 握手、`avg_tick_ms <= 16.6 ms`（`>= 60 TPS`）、带宽 `<= 45 KB/s/人` |

---

## 4. 净室合规与安全红线

1. 仓库内严禁包含任何 Klei `.tex` / `.ktex` / `.bin` / `.fev` / `.fsb` / `.scml` / `.ksh` / `scripts.zip` 文件或官方源码拷贝。
2. `TheInventory:CheckOwnership` 恒返 `false`，不伪造官方皮肤所有权或 Steam/Klei 联网鉴权。
3. 严禁修改 Steam 正版安装目录或用户生产存档；官方专服压测使用完全隔离的临时存储根目录并在 `finally` 中彻底清理临时 junction 与进程树。
4. 全仓许可证统一 `LicenseRef-Freeware-Non-Commercial`（Freeware Non-Commercial / All Rights Reserved）。
