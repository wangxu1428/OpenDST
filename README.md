# OpenDST v0.4 — 100% 原生 Rust 重写《饥荒联机版》底层引擎

> **许可证：** `LicenseRef-Freeware-Non-Commercial` / All Rights Reserved（全仓禁 MIT、禁商用）
> **当前里程碑：** **N0 — 9-Crate 零 Lua / 零工坊原生架构独立构建、五门禁隔离审计与无独显 Linux 静态 ELF 实机启动通过**
> **历史归档：** `archive/v0.2-prototype`（v0.2 原型）、`archive/v0.3-m1-lua`（v0.3 M1 LuaJIT 双轨基线）、`archive/v0.3-m2-wip`（v0.3 M2 迁前 WIP）

## 项目目标与工程边界

- **纯原生 Rust 主线**：权威世界状态、规则、物理、存档演进、网络同步与客户端交互全部由 Rust 编译；安装、构建、启动与完整运行期间，主程序**不依赖 Lua、LuaJIT、任何脚本虚拟机或创意工坊适配器**。
- **原版玩法硬要求**：完整保留原版《饥荒联机版》玩法与游戏逻辑，严禁通过简化规则换取性能数字；`N0–N5` 仅验证引擎工程能力，原版玩法一致性按子系统独立标注并对照验证（未验证一律标为 `未测`）。
- **创意工坊物理隔离**：工坊 Mod 兼容由独立仓库、独立进程与独立周期推进，主线不含任何兼容字段、回调、开关或扫描逻辑。
- **正版依托与净室合规**：玩家须拥有本机正版 Steam DST；仓库内 **0** Klei 版权资产，绝不绕过 Klei 官服鉴权或付费皮肤校验。

## 9-Crate 工作区结构（`version = "0.4.0"`）

1. `crates/opendst-vfs` — 本机正版 Steam DST 只读资产 VFS 与本地存档探测（零工坊扫描、零运行时 `scripts.zip` 加载）
2. `crates/opendst-formats` — 纯 Rust KTEX / Atlas XML / BILD v6 / ANIM v4 / `VRSN` 存档编解码器
3. `crates/opendst-world` — 代际 `EntityId`、SoA 世界状态列、`FlatSpatialGrid` / `SpatialGrid2D`、`ServerMap` / `Pathfinder`、`NetVarStore` 与世界几何工具
4. `crates/opendst-sim` — 权威模拟层、共享 Rayon 线程预算、命令缓冲与冲突裁决、逐阶段计时及跨平台确定性 128 位权威状态摘要
5. `crates/opendst-persistence` — 原子落盘（临时文件 + `sync_all` + 原子重命名）、`ODSS` schema 版本头与 CRC32 校验恢复
6. `crates/opendst-net` — 16B `ODST` + CRC32 原生 UDP 协议帧与传输抽象（零工坊协议字段）
7. `crates/opendst-server` — 跨平台零 GPU / 零桌面无头专服二进制（支持 Windows 与 `x86_64-unknown-linux-musl` 静态 ELF）
8. `crates/opendst-client` — `wgpu v24` + Vulkan 2.5D 真实资产表现客户端
9. `crates/opendst-bench` — 生产路径压测与确定性回放 CLI

## N0–N5 引擎工程路线

| 阶段 | 目标 | 当前状态 |
| :--- | :--- | :--- |
| **N0** | 依赖清点、零 Lua / 零工坊独立构建、五门禁隔离审计、无独显 Linux 静态 ELF 启动与主动工程工具链 | **已完成** |
| **N1** | 单世界并行扩展验证（`FlatSpatialGrid` vs `SpatialGrid2D`、1~20 线程扩展曲线、最慢 Tick 分解、单/多线程逐位一致与资源竞争回放） | 进行中 |
| **N2** | 权威模拟与崩溃安全持久化（≥10 万 Tick 连续推进与中途存读档比对、写入中断恢复、多世界共享预算） | 待开展 |
| **N3** | 客户端独立计时表现层（RTX 4060 固定镜头 10,000 帧分布、显存峰值与实机截图、160 Hz / 240 Hz 候选评估） | 待开展 |
| **N4** | 原生多人（本地开房与独立专服、AOI 增量、延迟/丢包/慢客户端/重连与并发冲突收敛） | 待开展 |
| **N5** | 2 万 / 7 万 / 20 万可持续容量矩阵、干净源码复建、版本迁移回滚与无独显 Linux 压测收官 | 待开展 |

## 常用构建与自动化工具

```powershell
# 全工作区 Release 编译与测试（Windows GNU + Zig 0.17.1）
.\tools\cargo_run.ps1 test --workspace --release

# 交叉编译静态无头 Linux x86_64 musl ELF（零共享库依赖）
.\tools\cargo_run.ps1 build -p opendst-server -p opendst-bench --release --target x86_64-unknown-linux-musl

# 运行 v0.4 五门禁零 Lua / 零工坊隔离审计
python tools/n0_isolation_audit.py --repo . --run-cargo-tree --win-bins target/release/opendst-server.exe,target/release/opendst-client.exe,target/release/opendst-bench.exe --linux-bin target/x86_64-unknown-linux-musl/release/opendst-server,target/x86_64-unknown-linux-musl/release/opendst-bench --win-server target/release/opendst-server.exe

# 运行生产路径压测工具（交替轮次 + 跨线程确定性摘要校验）
python tools/bench_harness.py --bench-bin target/release/opendst-bench.exe --mode smoke
```
