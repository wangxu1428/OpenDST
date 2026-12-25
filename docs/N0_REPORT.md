Round 1 | 2026-12-25 22:52

# OpenDST v0.4 N0 阶段验收报告（依赖清点与零 Lua 独立构建）

- **N0 引擎工程结论**：**通过（PASS）**
- **原版玩法与逻辑一致性结论**：**未测（NOT VERIFIED）**（N0 仅完成零 Lua 原生构建、依赖隔离与无头 Linux 启动验收，严禁将 N0 通过折算为原版玩法覆写完成；离线参考清单 `.cache/dst_oracle/vanilla_parity_checklist.json` 当前 15/15 子系统均为 `unverified`）
- **版本与分支**：`v0.4.0`（分支 `v0.4-native`，原 v0.3 基线封存于 `archive/v0.3-m1-lua` = `7ba85d0` 及 `archive/v0.3-m2-wip` = `110a0de`）
- **本机环境**：Windows x64 / i7-12700KF (20 逻辑线程) / RTX 4060 8GB / 32GB RAM / Zig 0.17.1 + Rust `stable-x86_64-pc-windows-gnu` + `x86_64-unknown-linux-musl`
- **无独显 Linux 环境（云机单列）**：Linux `6.6.159+` x86_64 / Intel Xeon 2.20GHz (2 vCPU) / `DISPLAY=null` / 无 GPU (`nvidia-smi` 不存在)

## 1. 核心结果摘要

1. **五重零 Lua / 零工坊隔离门禁全绿（5/5 PASS）**：
   - 9-crate 纯原生工作区（`opendst-vfs`, `opendst-formats`, `opendst-world`, `opendst-sim`, `opendst-persistence`, `opendst-net`, `opendst-server`, `opendst-client`, `opendst-bench`），全部遵循 `LicenseRef-Freeware-Non-Commercial`，0 编译告警，**79/79 Release 单元测试通过**。
   - `Cargo.toml` / `Cargo.lock` (301 包) / `cargo tree --workspace --all-features` / 38 个源码与构建脚本 / 75 个文本文件（含未跟踪）/ 3 个 Windows PE32+ 产物 / 2 个静态 Linux ELF64 产物中，Lua / LuaJIT / `mlua` / `DirtyHookTracker` / 工坊发现 / `ModListManifest` / MIT / Klei 版权资产命中数均为 **0**。
2. **无独显 Linux 静态 ELF 实机启动通过 + 跨 OS 权威摘要逐位一致**：
   - 使用 Zig 0.17.1 在 Windows 一键交叉编译出 `3.30 MB` 静态 PIE `opendst-server` ELF（`ldd: statically linked`，0 共享库依赖）。
   - 在无桌面、无显卡的纯 CPU Linux 实例中实跑 `--check-boot --ticks 10` 与 `--ticks 5 --threads 2`，退出码 `0`，Master (`308642cdc84c34844e486cce3e152437`) 与 Caves (`135336b6688dcb2c60e843003d1036fa`) 权威状态摘要与本机 Windows 20 线程执行结果**逐位完全一致**。
3. **5 把主动自动化工程工具落盘并通过 48/48 自测（含负向回归测试）**：
   - `tools/n0_isolation_audit.py` (16/16)、`tools/linux_headless_verify.py` (5/5)、`tools/bench_harness.py` (11/11)、`tools/offline_dst_extractor.py` (7/7 + 实机离线提取本机正版 DST 76 地皮 / 4,120 静态 TUNING 常量 / 2,234 prefab 名 / 1,232 tags / 756 组件索引至 gitignored `.cache/dst_oracle/`)、`tools/flashbox_report.py` (9/9)。

## 2. 原始证据索引（仓库 `docs/`）

- 迁移记录与恢复命令：`docs/N0_MIGRATION_RECORD.md`
- 9-Crate 依赖图与 PE/ELF 导入表：`docs/N0_DEPENDENCY_GRAPH.md`
- 隔离审计原始 JSON & MD：`docs/verify_report_n0.json`、`docs/N0_ISOLATION_AUDIT.md`
- 无独显 Linux 实机执行证据：`docs/n0_linux_headless_proof.json`
- 基准压测工具冒烟数据：`docs/bench/n0_smoke.json`、`docs/bench/n0_smoke.md`

## 3. 已知限制与未测项

- **单世界多核扩展（N1）**：未测（当前仅完成 N0 冒烟，尚未运行 2 万 / 7 万 / 20 万 × 1~20 线程完整矩阵与 `FlatSpatialGrid` vs `SpatialGrid2D` 对照基准）。
- **长期持久化压测（N2）、客户端 10,000 帧 Vulkan 基准（N3）、多人并发压测（N4）、完整容量矩阵（N5）**：均未测。
- **原版 DST 玩法规则覆盖度**：未测（15/15 子系统尚在待迁移/待校验清单中）。

## 4. 下一阶段建议

完成 N0 独立只读 `verifier` 复核并合入 `main`（打标 `v0.4-n0`）后，立即进入 **N1（单世界并行验证）**：在同一原生负载下实测 `FlatSpatialGrid` vs `SpatialGrid2D` 对比朴素查询、实现单世界超密集活跃区 Rayon 任务并行与确定性冲突裁决（含双角色争抢最后一份资源回放测试），并跑出 1/2/4/8/12/16/20 线程扩展曲线与最慢 Tick 分解。
