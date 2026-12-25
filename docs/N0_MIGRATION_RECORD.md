# OpenDST v0.4 N0 迁移记录与可恢复备份清单

依据 `opendst_v04_native_rust_scope_corrected.md` §2 与项目负责人全 A 定案（1A 停止 v0.3 M2 并切入 v0.4 N0、2A 工坊兼容物理独立仓库与进程、3A Rayon 为原生并行调度起点、4A GPU 先用于客户端表现且专服保留纯 CPU 无头路径）。

## 1. 迁移前提交、差异与可重建备份

- **原 `main` 基准提交（v0.3 M1）**：`7ba85d0906da0e23f8ccbf01ee3da147a10bce10`
- **永久归档标签（v0.3 M1 Lua 版）**：`archive/v0.3-m1-lua` -> `7ba85d0906da0e23f8ccbf01ee3da147a10bce10`（已推送私仓 `OpenDST-Private`）
- **原未提交 M2 WIP 归档分支**：`archive/v0.3-m2-wip` -> `110a0deb9b825cde3a98315fad54e191a5efa53e`（已推送私仓 `OpenDST-Private`）
  - 快照包含原 M2 未提交差异（8 个文件）：
    - `M crates/opendst-engine/src/lib.rs`
    - `A crates/opendst-engine/src/map_grid.rs`（纯 Rust，已迁入 `opendst-world`）
    - `A crates/opendst-engine/src/netvars.rs`（纯 Rust，已迁入 `opendst-world`）
    - `M crates/opendst-lua/src/lib.rs`（封存，未进入 v0.4 主线）
    - `A crates/opendst-lua/src/netvar_bindings.rs`（封存，未进入 v0.4 主线）
    - `A crates/opendst-lua/src/save_loader.rs`（封存，未进入 v0.4 主线）
    - `A crates/opendst-lua/src/server_env.rs`（封存，未进入 v0.4 主线）
    - `A docs/M2_SERVER_CONTRACT.md`（封存，仅作历史参考）
- **原工作副本状态**：`C:\Users\Administrator\.gemini\antigravity\scratch\opendst` 在整个 N0 迁移期间保持在 `7ba85d0` 未动；玩家真实 Steam 存档与正版安装目录全程只读未动。
- **独立迁移工作副本**：`C:\Users\Administrator\.gemini\antigravity\scratch\opendst-v04`（分支 `v0.4-native`，基于 `7ba85d0`）。
- **一键恢复命令**：
  ```bash
  git checkout archive/v0.3-m1-lua      # 恢复 v0.3 M1（LuaJIT/Lua51 双轨基线）
  git checkout archive/v0.3-m2-wip      # 恢复 v0.3 M2 未提交 WIP 完整现场
  ```

## 2. 逐模块保留、剥离与归档对照表（v0.4 §2）

| 旧模块 / 产物 | v0.4 去向 | 剥离内容与入线证据 |
|---|---|---|
| `opendst-vfs` | **保留（净化）** | 彻底移除 `WorkshopModDir`、`discover_workshop_mods`、`mount_mod_root`、`mounted_mod_roots`、`mods_dir`、`read_script`、`list_scripts` 及运行时 `scripts.zip` 索引；改以 `images.zip` + `anim_dynamic.zip` 校验正版安装；4/4 单测通过 |
| `opendst-formats` | **保留** | 纯 Rust Klei `ktex`/`atlas`/`anim`/`save`（VRSN）编解码器，无 Lua/工坊依赖；26/26 单测通过 |
| `opendst-engine`（世界/空间/地图/网络变量/世界几何） | **拆分为 `opendst-world` + `opendst-sim`** | 迁入 `FlatSpatialGrid` 与 `SpatialGrid2D`（留待 N1 同负载对比）、`ServerMap` + `Pathfinder`、`NetVarStore`、`WorldSimCore`、`NativeComponentKind/Mask`；升级为代际 `EntityId(index, gen)` + SoA `WorldState`；**彻底删除** `hooks.rs`、`DirtyHookTracker`、`lua_fallback_entities`；31+4 单测通过 |
| `opendst-persistence` | **新建** | 原生原子快照（`ODSS` schema v1 + CRC32 + temp/fsync/rename），3/3 单测通过 |
| `opendst-net` | **保留（净化）** | 保留 CRC32 UDP 帧与 `Transport` 抽象；**彻底移除** `ModEntry`、`ModListManifest`、`PacketKind::ModManifest`（ID 3 保留并拒绝）；4/4 单测通过 |
| `opendst-server` | **保留（净化重构）** | 移除 `opendst-lua` 依赖，纯 Rust 无头专服，无 GUI/GPU 依赖；Windows 与无独显 Linux 静态 ELF 双端实测启动通过且摘要逐位一致 |
| `opendst-client` | **保留（切依赖）** | 切换依赖 `opendst-engine` -> `opendst-world`，保留 `wgpu v24` + Vulkan 渲染/相机/骨骼加载，7/7 单测通过 |
| `opendst-bench` | **新建** | 生产路径基准与回放 CLI（直接驱动 `opendst-world` + `opendst-sim`），与 `tools/bench_harness.py` 联调通过 |
| `opendst-lua` / `mlua` / `luajit_make` | **彻底移出主线（仅留 `archive/v0.3-*`）** | 主线 `Cargo.toml`、`Cargo.lock`、`cargo tree`、构建脚本、PE/ELF 产物导入表均为 0 命中 |
| `tools/{parity_harness,boot_trace,worldgen_diff,audit_scripts_api,verify_opendst}.py` | **彻底移出主线（仅留 `archive/v0.3-*`）** | 旧测试与覆盖率报告原样封存，不折算为 v0.4 原生功能覆盖率 |

## 3. 新增主动开发与自动化验收工具链（`tools/`）

1. `tools/n0_isolation_audit.py`：v0.4 §1/§5 零 Lua / 零工坊 / 零 MIT / 零 Klei 资产 / PE & ELF 导入表 / 启动冒烟五门禁自动化审计器（12/12 含负向用例自测通过）。
2. `tools/linux_headless_verify.py`：纯 Python ELF64 静态/动态头校验与无头 Linux 执行脚本生成器（5/5 自测通过）。
3. `tools/bench_harness.py`：v0.4 §7 交替轮次压测、权威摘要比对（含首个分歧 Tick 定位）、尾延迟与轮间波动统计自动化工具（11/11 自测通过）。
4. `tools/offline_dst_extractor.py`：严格离线开发期工具（不链接/不进入 Rust 二进制），从本机正版 `scripts.zip` 提取结构化数值参考与 `vanilla_parity_checklist.json`（默认 15/15 子系统标 `unverified`，写入 `.gitignore` 忽略的 `.cache/dst_oracle/`；7/7 自测通过）。
5. `tools/flashbox_report.py`：v0.4 §8 与云盘闪存区自动归档、时间戳防脏读与 4 行【云审凭条】打包工具（9/9 自测通过）。
6. `tools/cargo_run.ps1` + `tools/zig_cc_linux.rs`：剥离全部 LuaJIT 构建逻辑，新增 Zig 0.17.1 `x86_64-unknown-linux-musl` 静态 ELF 一键交叉编译支持。
