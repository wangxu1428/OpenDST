# OpenDST v0.2 — 纯 Rust 多线程全栈重写《饥荒联机版》

> **许可证：** Freeware Non-Commercial / All Rights Reserved（全仓禁 MIT、禁商用）  
> **架构定位：** **100% 纯 Rust 多线程 SoA/ECS 从头重写饥荒引擎底座与核心玩法逻辑**（主循环 `0.00 ms` 原版 Lua 参与）；运行时只读挂载本机正版 Steam DST 资产与静态数值表；外挂零驻留开销的创意工坊 Mod 尝试性兼容沙盒。

## 快速开玩

双击根目录 **[启动OpenDST.bat](启动OpenDST.bat)** 即可进入程序化生成的 7 群系 Voronoi 岛屿操控威尔逊生存体验！

### 常用按键
- `W A S D` / 方向键：移动威尔逊（卵石路 `1.3×` 移速加成）
- `Space`：智能交互（拾取 / 采摘 / 自动切斧头砍树 / 自动切镐子挖矿）
- `F`：强制攻击最近敌对生物 / 动物
- `1..9`：使用对应快捷栏格子（装备工具/护甲、进食、给篝火添柴）
- `Z / X / V / G / H / J / K`：快速合成 `axe` / `pickaxe` / `torch` / `campfire` / `spear` / `cookpot` / `researchlab`
- `C`：靠近烹饪锅时按原版优先级矩阵煮料理
- `Q / E` / 滚轮 / `Tab`：旋转 / 缩放 / 切换跟随或自由相机
- `F5 / F9`：保存 / 读取纯 Rust 无损快照（`saves/quicksave.odst`）

### 高阶启动参数
- `--play --new-world --seed 20261225`：生成指定种子的 7 群系 Voronoi 岛屿并开玩
- `--host 127.0.0.1:10999` / `--connect 127.0.0.1:10999`：启动权威 UDP 主机或预测客户端
- `--gameplay-screenshots docs/screenshots`：输出 4 张实机 Vulkan 生存场景图
- `--screenshot out.png --camera-mode base|overview|showcase --time day|dusk|night`：兼容 M1 实景存档查看器
- `--bench-frames 240`：RTX 4060 Vulkan 帧率压测

## 六 Crate 工作区结构
1. `crates/opendst-vfs` — Steam DST 自动探测、只读 VFS、本地存档与创意工坊 Mod 目录发现（实测发现 **93** 个带 `modinfo.lua` 工坊 Mod）
2. `crates/opendst-formats` — 纯 Rust KTEX / Atlas XML / BILD v6 / ANIM v4 / `VRSN` Lua 存档 / DNH 2.0 `.dnhmap` / `ODSTSNAP` 无损快照（20k 实体序列化 `7.80 ms`）
3. `crates/opendst-sim` — `FlatSpatialGrid`（`128×128` L1/L2 稀疏 `touched_cells`）、`OfficialTuning`（启动期一次性抽取 79 地皮 / 5,434 项 `TUNING`）、`EcsWorld` + `rayon` 多线程系统、生存玩法闭环、7 群系 Voronoi 生成、16 段昼夜四季温湿度、4 槽烹饪锅优先级求解器、巨鹿/龙蝇多阶段 Boss AI
4. `crates/opendst-modcompat` — Tier-A（零运行时损耗）/ Tier-B（`lua_hook_mask: u64` 离散事件桥）/ Tier-C（隔离防崩）创意工坊沙盒
5. `crates/opendst-net` — 16B `ODST` UDP 协议 + CRC32 + 12B 量化实体状态 + AOI 裁剪（`<= 1,400 B` MTU）+ 预测回滚客户端
6. `crates/opendst-viewer` — `wgpu v24` Vulkan 2.5D 实时渲染器、动态点光源、方向柔影、零外部字体生存 HUD、`winit 0.30` 交互窗口

## 净室与合规声明
- 仓库内 **零** Klei 图片、动画、音频、着色器、二进制或 `scripts.zip` 文件。
- `TheInventory:CheckOwnership` 恒返 `false`，不伪造官方皮肤所有权，不实现 Klei 官服鉴权。
