# OpenDST Phase 2 (`v2.0` – `v2.5`, Stages 8–13) 诚实交付与跨平台验收总报告

> **许可证**：`LicenseRef-Freeware-Non-Commercial` / All Rights Reserved（全仓禁商用、零 MIT）
> **报告日期**：2026-12-26
> **主线提交范围**：`48c48e3` → Stage 13 收官提交（`opendst` `main` 分支）
> **独立物理隔离副仓**：`opendst-workshop-sidecar`（`8bc4339`，标签 `v2.4-real-workshop-mod-sidecar`，与主仓零耦合）
> **零上下文盲审结论**：**`VERDICT: APPROVED`**（Stage 8 客户端、Stage 9–11 后端 + 毒菌蟾蜍、Stage 12 隔离副仓均实现 **0 P0 / 0 P1 / 0 P2**）

---

## 1. Phase 2 全量回归门禁总账（`tools/phase2_full_regression.py --suite all`）

实机串行执行全部 15 道硬门禁（本地 Windows 20 线程 + RTX 4060 Vulkan + Zig 0.17.1 交叉编译 Linux `x86_64-unknown-linux-musl`），耗时 **355.78s**，结果 **`PASS=15 / FAIL=0 / SKIPPED=0 / UNKNOWN=0`**：

| # | 门禁 ID | 结果 | 耗时 | 实测硬指标 |
| :-: | :--- | :-: | :-: | :--- |
| 1 | `unit_workspace_tests` | **PASS** | 23.94s | **418 passed, 0 failed, 0 warnings**（9 crates 全量 Release） |
| 2 | `odsv_compat_v1_v9` | **PASS** | 0.55s | **28 passed, 0 warnings**（ODSV Schema v1–v9 100% 向后兼容） |
| 3 | `oracle_parity_summary` | **PASS** | 0.09s | 离线 Steam DST Oracle 真值摘要校验通过 |
| 4 | `v05_e2e` | **PASS** | 31.50s | **8/8 gates**（Day-1 实时 UDP 纵切 + 冷重启位一致） |
| 5 | `v06_e2e` | **PASS** | 72.75s | **9/9 gates**（战斗/AI/科学机器/烹饪锅） |
| 6 | `v07_e2e` | **PASS** | 95.22s | **10/10 gates**（7 群系世界生成/76 地皮/四季温湿） |
| 7 | `v08_e2e` | **PASS** | 70.66s | **9/9 gates**（猎犬潮/巨鹿熊獾/双人真联机/共享箱子） |
| 8 | `v09_e2e` | **PASS** | 10.91s | **13/13 gates**（双进程 Master↔Caves WAL 原子迁徙） |
| 9 | `v10_e2e` | **PASS** | 26.70s | **10/10 gates**（6 经典角色/炼金与灵子科技台/迷雾小地图/实机动画） |
| 10 | `v20_e2e` | **PASS** | 6.06s | **15/15 gates**（菜单/选人/射线建造/Steam 图标/骨骼/调色/FSB5 音频/位一致） |
| 11 | `v21_v23_e2e` | **PASS** | 14.08s | **15/15 gates**（18 角色/15 Boss 服务端真数值回执/81 料理/驯牛/农耕遗迹/航海月岛） |
| 12 | `linux_target_check` | **PASS** | 0.17s | `x86_64-unknown-linux-musl` 工具链就绪 |
| 13 | `linux_musl_build` | **PASS** | 0.39s | `opendst-server` 静态 Linux ELF **0 warnings** |
| 14 | `linux_elf_audit` | **PASS** | 0.06s | `ELF64` `x86_64` `static-pie` (`dt_needed=[]`, 0 GUI/音频/脚本库导入) |
| 15 | `n0_isolation_audit` | **PASS** | 0.92s | **5/5 gates PASS**（10 Cargo.toml / 301 Cargo.lock / 73 源码构建文件 / 0 Klei 资产 / Win+Linux 二进制 + 启动冒烟） |

完整机器可读回归账本见 [phase2_regression_summary.json](phase2_regression_summary.json) 与 [phase2_regression_summary.md](phase2_regression_summary.md)。

---

## 2. 六大 Steam 官版 Oracle 100.00% 纯 Rust 覆盖率（`tools/oracle_codegen.py report --json`）

通过离线提取本地正版 Steam DST 数据（存于 `.gitignore` 的 `.cache/dst_oracle/`，仓库内 **0** 版权二进制资产）并由新造元开发工具 `tools/oracle_codegen.py` 生成零警告静态目录与校验测试：

| 类别 | 官版 Oracle 总数 | OpenDST 覆盖数 | 覆盖率 | 代码锚点 |
| :--- | :-: | :-: | :-: | :--- |
| **合成配方（Recipes）** | 965 | **965** | **100.00%** | `crates/opendst-sim/src/vanilla_catalog_gen.rs` |
| **实体预制体（Prefabs）** | 2,234 | **2,234** | **100.00%** | `crates/opendst-sim/src/vanilla_catalog_gen.rs` |
| **背包图标 UV（Inventory Icons）** | 3,662 | **3,662** | **100.00%** | `crates/opendst-client/src/inventory_icon_gen.rs` + `atlas_icons.rs` |
| **烹饪锅料理（Prepared Foods）** | 81 | **81** | **100.00%** | `crates/opendst-sim/src/cooking_full.rs`（68 常规 + 11 Warly + 2 非食物） |
| **可玩角色（Characters）** | 18 | **18** | **100.00%** | `crates/opendst-sim/src/characters.rs` + `characters_ext.rs` |
| **核心大 Boss（Major Bosses）** | 15 | **15** | **100.00%** | `crates/opendst-sim/src/bosses.rs` + `bosses_ext.rs`（含 52,500/99,999 HP `Toadstool`）+ `ocean.rs` + `lunar.rs` |

---

## 3. 双端严格分表实测结果（Windows 本地 vs 云端 A100 Linux）

### 3A. 本地 Windows 环境（20 逻辑核 / 31.8 GiB RAM / RTX 4060 Vulkan）

| 测试项 | 实测结果 | 关键证据 |
| :--- | :--- | :--- |
| `v20_e2e_verify.py --round 3` | **15/15 PASS** | `fsb_banks=157`, `voices=5`, `steam_icons=109`, `colour_cubes=18`, `skeleton_layers=130`, `weather_particles=39`, `deployed_structures=1`, 预览图 `1.72 MiB` (`docs/screenshots/opendst_v20_preview.png`) |
| `v21_v23_e2e_verify.py --round 3` | **15/15 PASS** | 服务端确认 `fuelweaver_hp: 16000.0 -> 15972.8`, `antlion_tribute: 2 -> 1`, `boss_snapshot_tick: 223 -> 313`, `cooked_dishes=1`, `beefalo_mounted=true`, `nightmare=Wild`, `altar_repaired=true`, `on_boat=true`, `moon_phase=2`, 预览图 `1.75 MiB` (`docs/screenshots/opendst_v21_v23_preview.png`) |
| `opendst-server.exe --check-boot` | **PASS** | `master=72391c1f2e64907c1e2150a65850aeee`, `caves=ac809fa666a820c449ca9f04080deca5` |
| `opendst-server.exe --scenario full_dst --soak-ticks 3600` | **PASS** | `digest=fe32fb006a17ef948844aec8ffbfb787`, `miss_pct=0.0000`, `timers=8/8`, `slowest=caves(0.419ms)` |
| 本地独立副仓 `opendst-workshop-sidecar`（Stage 12） | **6/6 PASS** | 对 Phase 2 新版 `opendst-server.exe` 实跑 30s 慢读阻断与 `T1–T6` 全绿（主服 RSS 峰值 `6.98 MiB`、RTT p99 `6.194 ms` vs `6.050 ms` 基线、T4 强杀存盘冷重启位一致 `33b8a388...`、T5 Windows Job Object 256 MiB 熔断）；实扫本地 Steam 101 目录成功解析 **84 个真订阅工坊项**，0 panic，主仓 `N0 5/5` |

### 3B. 云端 Google Colab A100-SXM4-80GB Linux 环境（12 vCPU / 167 GiB RAM / 静态 `musl` ELF）

| 测试项 | 实测结果 | 关键证据 |
| :--- | :--- | :--- |
| 最终 Phase 2 Linux 静态服务端跨系统位一致对拍 | **100% BIT-EXACT** | `/content/opendst_ci/bin/opendst-server-v25-final-musl` (`9,513,752 B`, SHA-256 `e4e3a5ea14064812284b24d8a4e5049b3ff164a76d1cd95c0224b6943caf67e8`, `static-pie linked`, `ldd: statically linked`)：<br>- `check-boot` Master: `72391c1f2e64907c1e2150a65850aeee`（**Win ↔ Linux 位一致**）<br>- `check-boot` Caves: `ac809fa666a820c449ca9f04080deca5`（**Win ↔ Linux 位一致**）<br>- `3,600` tick 双分片 Soak: `fe32fb006a17ef948844aec8ffbfb787`, `slowest=master(0.176ms)`, `miss=0.0%`（**Win ↔ Linux 位一致**）<br>- `18,000` tick 双分片 Soak: `7667bca9855be664fe01d6d8208945a3`, `slowest=caves(0.158ms)`, `timers=36/36`<br>- `--net-verify`: `clients=4, dup=0, bounded_queue=true, reconnect_converged=true, p99_us=12.0` |
| **真·30 分钟连续双分片长稳浸泡** | **PASS (183/183 轮)** | 实际挂钟时长 `1,795.33s`（`2026-12-26T10:12:25Z` → `10:42:34Z`），累计模拟 **`3,294,000` ticks**，`failures=0`，`unique_digests=1` (`7667bca9855be664fe01d6d8208945a3`)，`max_slowest_world_ms=0.599ms`，`max_deadline_miss_pct=0.0%` |
| **真·10,000 种子世界生成 Fuzz** | **PASS (10,000/10,000)** | `forest=5000/5000`, `caves=5000/5000`, `fail=0`, `elapsed=24.41s`（逐种子验证出生点可通行 + 双次生成确定性 + 全部群系枢纽寻路可达 + 路网非空） |
| **A100 CUDA 空间网格多档位基准（120 ticks/档）** | **实测记录** | - `20,000` 实体：`gpu_p50=0.352ms`, `gpu_p99=0.418ms`, `with_d2h_p99=0.490ms`（远低于 33.3ms 30Hz 预算）<br>- `70,000` 实体：`gpu_p50=1.051ms`, `gpu_p99=1.586ms`, `with_d2h_p99=1.770ms`（通过 33.3ms 预算）<br>- `200,000` 实体：`gpu_p50=16.306ms`, `gpu_p99=29.059ms`, `with_d2h_p99=29.528ms`（通过 33.3ms 预算）<br>- `500,000` 实体：`gpu_p50=95.091ms`, `gpu_p99=175.861ms`, `with_d2h_p99=176.937ms`（**诚实上限披露**：超出 33.3ms 单帧预算） |

---

## 4. 新增元开发工具链（Phase 2 效能基础设施）

1. `tools/worktree_orchestrator.py`（1,017 LOC，16/16 自测 PASS）：多工作树生命周期管理 + CPU/RAM 自适应 `CARGO_BUILD_JOBS` 计算 + Rust 括号配平感知的 `lib.rs` 导出冲突解析器。
2. `tools/oracle_codegen.py`（918 LOC，14/14 自测 PASS）：从离线 Steam Oracle 生成零警告、N0 净室合规的纯 Rust 全量配方/Prefab/图标表，并支持 `--check` 漂移检测与覆盖率审计。
3. `tools/blind_review_pack.py`（549 LOC，10/10 自测 PASS）：按 crate 自动切分差异补丁并打包测试/N0 状态，彻底消除零上下文盲审员环境卡点。
4. `tools/phase2_full_regression.py`（1,322 LOC，18/18 自测 PASS）：一键串行编排全部 15 道历史 + Phase 2 门禁、残余进程/端口稽核与 JSON/Markdown 验收账本生成。

---

## 5. 诚实边界与残留局限声明

1. **音频解码边界**：`opendst-formats::fsb5` 已完整解析本地全部 **157 个 FSB5 v1 音频库 / 21,029 采样索引**，原生解码 PCM8/16/24/32/Float 与 IMA-ADPCM；对于 143 个 Vorbis 模式音频库，当前客户端音频后端使用确定性 DST Foley 合成管线发声，尚未引入完整纯 Rust Vorbis 码流解码器。
2. **全量数据表 vs 独立行为脚本边界**：`vanilla_catalog_gen.rs` 与 `inventory_icon_gen.rs` 已达成 965 配方 / 2,234 Prefab / 3,662 图标 UV 的 100% 静态数据与查找覆盖；深度定制 StateGraph 行为模拟已覆盖 18 角色、15 核心 Boss、81 料理、14 农作物、远古遗迹、海洋航海与月岛终局链，但尚未为全部 2,234 个边缘装饰/季节活动 Prefab 逐一编写独立行为机。
3. **CUDA 基准定位**：A100 CUDA 空间网格基准验证的是 GPU 空间邻域加速上限（`200k` 达标、`500k` 为诚实天花板），用于离线架构验证与海量实体算力剖析，权威游戏专服仍以零 GPU 依赖的纯 CPU 静态 `musl` ELF 交付。
4. **独立副仓开销披露**：遵循决策 2A，未启动 `opendst-workshop-sidecar` 时主程序存在 **0** 兼容代码与 **0** 开销；启用外部隔离副仓进程时，其与主服共享宿主机 CPU、内存与回环带宽（实测 30s 慢读下主服 RTT p99 从 `6.050ms` 变至 `6.194ms`）。
