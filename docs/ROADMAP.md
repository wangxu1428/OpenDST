# OpenDST 总开发路线与阶段验收总账（Master Roadmap）

> **项目目标**：100% 纯原生 Rust 重写《饥荒联机版》（Don't Starve Together）底层与玩法逻辑；主线**零 Lua / 零 LuaJIT / 零工坊适配器 / 零 Klei 版权资产 / 零 MIT**（全仓统一 `LicenseRef-Freeware-Non-Commercial`）。
> **架构依据**：[opendst_v04_native_rust_scope_corrected.md](docs/SPEC_CONTRACT.md) · 正版 Steam DST 只读资产挂载（运行时 `opendst-vfs`）· 离线真值表（本地 `.cache/dst_oracle/`，不入仓）。
> **打勾铁律**：任何阶段只有全部通过**五道硬门禁**并完成 `git tag` + `git push private` 后，才允许将 `[ ]` 改为 `[x]` 并记录提交哈希与证据路径；未实测子系统一律如实标注 `未测`。

---

## 全阶段统一五道验收门禁（缺一不可）

1. **零污染隔离审计**：`tools/n0_isolation_audit.py` **5/5 PASS**（零 Lua/LuaJIT/Workshop/MIT/Klei 资产，Windows PE + Linux `x86_64-unknown-linux-musl` 静态 ELF 双端干净）。
2. **双端 Release 全绿构建与单测**：`tools/cargo_run.ps1 test --workspace --release` 退出码 `0`、`0` 警告、全部测试通过；静态 Linux `musl` 无头专服编译退出码 `0`。
3. **官方 Steam 离线真值表核对**：本阶段新增常量、配方、地皮、属性与本地 `.cache/dst_oracle/`（`tuning_evaluated.json` / `world_tiles.json` / `prefab_catalog.json`）逐项机器比对通过。
4. **真机 UDP + Vulkan 实机 E2E 与视觉复核**：真实 `opendst-server`（UDP）+ 真实 `opendst-client`（Vulkan）完整跑通本阶段实机流程、原子存读档冷重启状态摘要逐位一致，输出多帧实机截图及 `<= 2 MiB` 拼接预览图并由主控亲眼核验。
5. **零上下文独立盲审**：全新零上下文 `reviewer` 子代理基于精确 `git diff` 与阶段 Spec 独立审查，清零全部 P0/P1 阻断项后放行，随后打勾、打 Tag 并推送 `private` 远端。

---

## 阶段总进度表

- [x] **Stage 0 (`v0.4-n0` ~ `v0.4-n5`) — 纯 Rust 引擎底座工程基线（N0–N5）**
  - **状态**：已完成并验收结项 · Tag: `v0.4-n5` (`8ba65d7`) · 报告：[docs/Full_Handover.md](docs/Full_Handover.md)
  - **已交付核验**：
    - [x] `N0` 9-Crate 零 Lua 工作区 + `x86_64-unknown-linux-musl` 静态无头 ELF + 5/5 隔离审计（[docs/N0_REPORT.md](docs/N0_REPORT.md)）
    - [x] `N1` 单世界 5 阶段并行 `SimEngine` + `FlatSpatialGrid` + 1~20 线程位精确一致（[docs/N1_REPORT.md](docs/N1_REPORT.md)）
    - [x] `N2` 10 万 Tick 浸泡 + 5 万 Tick 原子存档冷重启逐位一致 + 断电 `.tmp` 恢复（[docs/N2_REPORT.md](docs/N2_REPORT.md)）
    - [x] `N3` RTX 4060 Vulkan 固定镜头 10,000 帧基准 + GPU 时间戳查询 + 160/240Hz 候选达标（[docs/N3_REPORT.md](docs/N3_REPORT.md)）
    - [x] `N4` 10/10 原生 UDP 联机矩阵（丢包/慢客户端背压/重连/并发冲突裁决 + 客户端独立 AOI 副本校验）（[docs/N4_REPORT.md](docs/N4_REPORT.md)）
    - [x] `N5` 本机容量矩阵（`20,000` 稳过，`70,000` dense_zone 首个失败档）+ 云端零独显 Linux 跨 OS 位精确一致性 + `cargo clean` 复建证据（[docs/N5_REPORT.md](docs/N5_REPORT.md)）

- [x] **Stage 1 (`v0.5-slice`) — Day-1 生存可玩纵切（实机联机闭环）**
  - **状态**：已完成并验收结项 · Tag: `v0.5-slice` (`c736df3`) · 报告：[docs/V05_REPORT.md](docs/V05_REPORT.md) · 规格：[docs/V05_VERTICAL_SLICE_SPEC.md](docs/V05_VERTICAL_SLICE_SPEC.md)
  - **已交付核验**：
    - [x] 权威 30 Hz UDP 实时服务端（`--serve --scenario day1_survival`）与 Vulkan 可玩客户端（`--host-play` / `--connect`）
    - [x] 威尔逊三围（150/150/200）、秋日 `10/4/2` 昼夜时钟、饥饿/饿死、黄昏/黑夜理智衰减、查理黑夜警告与营火庇护
    - [x] 15 格可堆叠背包 + 手部装备、采集（树枝/草/浆果）、制造斧头砍树、建造营火生火与添柴、吃浆果回饱食
    - [x] Schema v3 (`ODSV`) 原子存档 + `RequestSave`/`SaveAck` + 冷重启重连摘要逐位一致 + 22/22 官方 TUNING 对齐 + 两轮零上下文盲审全清（`126/126` Release 测试全绿）

- [x] **Stage 2 (`v0.6-combat-ai-tech`) — 数据驱动表 + 战斗/武器护甲 + 生物 AI/StateGraph + 科技台 + 烹饪锅**
  - **状态**：已完成并验收结项 · Tag: `v0.6-combat-ai-tech` · 报告：[docs/V06_REPORT.md](docs/V06_REPORT.md) · 规格：[docs/V06_SPEC.md](docs/V06_SPEC.md) · 实机预览：[opendst_v06_preview.png](docs/screenshots/opendst_v06_preview.png)
  - **已交付核验**：
    - [x] 纯 Rust 类型化数据注册表（`crates/opendst-sim/src/data.rs`）：统一声明食物数值、燃料、武器伤害/耐久、护甲减伤/耐久、13 项制作配方、生物属性与确定性掉落表，自动对照 `.cache/dst_oracle/tuning_evaluated.json` 校验 **68/68** 官方常量全绿
    - [x] 战斗与血量/护甲系统：武器攻速/攻击距离/耐久（`spear` 34 伤 150 次、`axe` 27.2 伤、`pickaxe` 27.2 伤）、身体装备槽与护甲吸收（`armorwood` 80% 减伤 / 官方实值 `315` HP，`armorgrass` 60% / `157.5` HP）、受击硬直与击杀掉落、治疗道具（`spidergland` +8 HP / 熟食回血）；补齐 `PlayerHudSnapshot` 显式权威 `charlie_hits` 计数与有界非阻塞 `BoundedSurvivalSaveWriter`
    - [x] 纯 Rust 确定性 `StateGraph` + `Brain` 生物 AI 框架（`crates/opendst-sim/src/ai.rs`）：实装 **蜘蛛（`spider` + `spiderden`）**、**猪人（`pigman` + `pighouse`，黄昏归家/反击/主动清敌）**、**猎犬（`hound`，主动追咬）**，含仇恨范围、追击、攻击前摇/冷却、受击僵直、死亡掉落与 128 位状态摘要覆盖
    - [x] 采矿与科学机器科技树：`rock1`/`boulder`（`pickaxe` `ROCKS_MINE=6` 击挖掘掉 `rocks`/`flint`/`goldnugget`）、建造放置 `researchlab`（科学机器：`1 goldnugget + 4 log + 4 rocks`）、靠近解锁 `SCIENCE_ONE` 科技制作（全部 13 配方含 `spear`、`armorwood`、`armorgrass`、`torch`、`cookpot`、`firepit`、`rope`、`boards`、`cutstone`）及首次原型解锁 `+15` 理智奖励
    - [x] 烹饪锅与食物腐烂：`cookpot` 4 格食材白名单投料与 `BASE_COOK_TIME=19.998s` 计时烹饪，按原版标签结算 `meatballs`、`meaty_stew`、`ratatouille`、`fistful_of_jam`、`monsterlasagna`、`wetgoop`；支持营火烤制食物（满包安全落盘不丢件）与加权新鲜度腐烂衰减
    - [x] 联机协议 + Schema v4 原子存读档（向下兼容 v1/v2/v3）+ 双端 `WSAEMSGSIZE (10040)` / `EMSGSIZE (90)` 超大包保护 + Vulkan 客户端战斗/生物/科技台/烹饪锅交互渲染与 HUD（115 项 Steam 实测 Prefab 目录）
    - [x] `tools/v06_e2e_verify.py --round 2` **9/9 PASS**（冷重启摘要逐位一致 `a2be03bcceb7e9ae5cc4855f477f0b88`、`charlie_hits=0`、6 帧真机 Vulkan 截图与 `1.75 MiB` 预览图主控亲眼核验）+ `v05` 回归 **8/8 PASS** + `149/149` Release 单测 0 警告 + `n0_isolation_audit` **5/5 PASS** + A100 云端 Linux 静态 `musl` ELF 实跑全绿 + 两轮零上下文盲审 **APPROVED（0 P0/P1）**

- [x] **Stage 3 (`v0.7-worldgen-seasons`) — 多生态群系原生世界生成 + 四季气候/体温潮湿 + 背包箱子/基础农耕**
  - **状态**：已完成并验收结项 · Tag: `v0.7-worldgen-seasons` · 报告：[docs/V07_REPORT.md](docs/V07_REPORT.md) · 规格：[docs/V07_SPEC.md](docs/V07_SPEC.md) · 实机预览：[opendst_v07_preview.png](docs/screenshots/opendst_v07_preview.png)
  - **已交付核验**：
    - [x] 纯 Rust 多群系世界生成器（`crates/opendst-world/src/worldgen.rs`）：纯 Rust 确定性三角函数与种子生成 `128×128` 大陆（`Forest`、`Grasslands`、`Savanna`、`Rocky`、`Marsh`、`Deciduous`、`Mosaic` 7 群系、5 环海洋测深、鹅卵石道路 `1.3×` 移速、`>=6` 格出生空地与 `>=12u` 蜘蛛巢排除），严格对照 `.cache/dst_oracle/world_tiles.json` **76/76** 官方地皮 ID 全绿；Vulkan 客户端真实渲染多群系地皮、5 环海洋与左下实时迷雾小地图（`crates/opendst-client/src/minimap.rs`）；A100 Linux `1,000/1,000` 种子（500 Forest + 500 Caves）2.42s 0 失败压测通过
    - [x] 四季与昼夜段表、独立逐玩家体温与潮湿系统（`crates/opendst-sim/src/climate.rs` + `survival.rs`）：秋冬春夏（`20/15/20/15`）及段长、环境/角色独立体温模型（`<0°C` 冻伤、`>70°C` 过热伤）、火堆/暖石热辐射、冬帽/牛帽保暖隔热、降雨增湿/烘干/雨伞防水与范围雷击；对照官方真值表 **167 >= 121** 项常量全绿
    - [x] 容器与基础农耕：`backpack`（+8 扩展槽）、`treasurechest` / `icebox`（9 格容器原子转移防复制）、`farm_plot` 播种/浇水/施肥/生长收获闭环；同步加固主线 `UdpServerTransport` 双桶限流防泛洪饿死（实测洪泛下健康对端 `p99=6.17ms`）与未鉴权对端配额驱逐，并修复 Stage 2 遗留猪人跨目标仇恨 P2
    - [x] Schema v5 (`ODSV`) 原子存读档（RLE 地图 + 16 MiB 预读上限 + 反序列化不变量校验，向下兼容 v1/v2/v3/v4）+ `tools/v07_e2e_verify.py --round 2` **10/10 PASS**（冷重启摘要逐位一致 `f30a067f4dd3feab7447c0ac5bdf6524`、6 帧实机预览 `1.56 MiB` 主控亲眼核验）+ `v06` 9/9 + `v05` 8/8 + `204/204` Release 单测 0 警告 + `n0_isolation_audit` **5/5 PASS** + A100 Linux 静态 `musl` ELF 全绿 + 双轮零上下文盲审 **APPROVED（0 P0/P1/P2）**

- [x] **Stage 4 (`v0.8-bosses-raids-multiplayer`) — 周期猎犬潮 + 四季巨兽 Boss + 真多客户端联机协作**
  - **状态**：已完成并验收结项 · Tag: `v0.8-bosses-raids-multiplayer` · 报告：[docs/V08_REPORT.md](docs/V08_REPORT.md) · 规格：[docs/V08_SPEC.md](docs/V08_SPEC.md) · 实机预览：[opendst_v08_preview.png](docs/screenshots/opendst_v08_preview.png)
  - **已交付核验**：
    - [x] 周期性猎犬袭击调度器（`crates/opendst-sim/src/bosses.rs`）：纯 Rust 确定性预警/刷怪/激活/冷却状态机，按生存天数梯度刷怪（`hound` / `firehound` / `icehound`）与元素死亡掉落
    - [x] 经典巨兽 Boss 多阶段 StateGraph（`55/55` 官方常量全绿）：**巨鹿（`deerclops`）**（4000 HP、`-400/min` 理智光环、扇形冰冻重击、护甲破损溢伤计算、建筑破坏、掉落 `deerclops_eyeball` + 8 肉）与 **熊獾（`bearger`）**（6000 HP、寻食/震地/打哈欠催眠/休眠 StateGraph 与单测完备）
    - [x] 真多客户端联机协同（2–4 并发实时 UDP 客户端接入同一权威 `v08_raid_coop` 世界）：服务端权威 `target_tick` 规范 `(target_tick, player_slot, client_seq)` 排序、`VersionedSharedChest` 单调版本 CAS 并发冲突裁决（零复制 + 耐久/新鲜度保留防免费修补）、双客户端实时合击巨鹿（实测 P1 `1428` + P2 `2572` = `4000` HP）、幽灵态理智衰减与 `reviver` / `resurrectionstone` 复活、冻伤/催眠动作门禁
    - [x] Schema v6 (`ODSV`) 原子存读档（向下兼容 v1–v5）+ `tools/v08_e2e_verify.py --round 2` **9/9 PASS**（冷重启摘要逐位一致 `de907642461a8300fc0e6a60c61b25cb`、6 帧双人巨鹿合击预览 `1.82 MiB` 主控亲眼核验）+ `v07` 10/10 + `v06` 9/9 + `v05` 8/8 + `233/233` Release 单测 0 警告 + `n0_isolation_audit` **5/5 PASS** + A100 Linux 静态 `musl` ELF 全绿 + 双轮零上下文盲审 **APPROVED（0 发现）**

- [x] **Stage 5 (`v0.9-caves-shards-scale`) — 洞穴多层分片实机迁移 + 全生产路径性能与长稳复测**
  - **状态**：已完成并验收结项 · Tag: `v0.9-caves-shards-scale` · 报告：[docs/V09_REPORT.md](docs/V09_REPORT.md) · 规格：[docs/V09_SPEC.md](docs/V09_SPEC.md) · 实机预览：[opendst_v09_preview.png](docs/screenshots/opendst_v09_preview.png)
  - **已交付核验**：
    - [x] 实机双分片服务端（`Master` 地表 + `Caves` 地下，`v09_caves_master` / `v09_caves_under`）：纯 Rust `HMAC-SHA256` + 128 位反重放窗口 + OS 熵口令 + 对端地址钉死 IPC；`cave_entrance` / `cave_exit` 两阶段 WAL 原子迁移（`PendingOut` 原子冻结锁 + 双分片启动对账恢复 + 防 `CommittedOut` 后脑裂回滚），`duplicate_item_uids=0`、`max_simultaneous_shards=1`、Schema v7 双分片协调存档与冷重启双摘要逐位一致
    - [x] 洞穴核心规则（`crates/opendst-sim/src/caves.rs`，**72 >= 33** 项官方常量 + **7/7** 洞穴地皮全绿）：恒暗与落水洞光束、荧光果（`flower_cave`/`lightbulb`）与提灯（`lantern` 468s）/矿工帽光照与燃料独立持久化、洞穴理智衰减差异（`-83` vs `-833`）、确定性地震落石、洞穴生物（蝙蝠/深渊蠕虫/穴居猴/兔人）
    - [x] 全生产路径性能再审计（按 v0.4 §6/§7 严格分表，Windows [v09_scale_windows.json](docs/bench/v09_scale_windows.json) 与 Cloud A100 Linux [v09_scale_linux_a100.json](docs/bench/v09_scale_linux_a100.json) 独立记账）：本地 Windows `70,000 dense_zone` 从 N5 `321.079 ms (24.33% FAIL)` 降至 **`30.277 ms (0.00% miss PASS，10.60× 提速)`**，达标上限由 `20,000` 升至 **`70,000`**（首个失败档 `200,000`）；Cloud A100 Linux `20,000 dense_zone` `12.444 ms (0% miss PASS，53.6× 提速)`，且 **Windows vs A100 Linux 静态 `musl` ELF 全部 `9/9` 容量格与 `1..20` 线程 128 位状态摘要逐位一致**（已显式标注 `SHORT WINDOW WARNING`）
    - [x] `tools/v09_e2e_verify.py --round 2` **13/13 PASS**（Master `8369176f...` & Caves `149d6bbc...` 双分片冷重启逐位一致、6 帧实机洞穴迁徙预览 `1.38 MiB` 主控亲眼核验）+ `v08` 9/9 + `v07` 10/10 + `v06` 9/9 + `v05` 8/8 + `261/261` Release 单测 0 警告 + `n0_isolation_audit` **5/5 PASS** + A100 Linux 静态 `musl` ELF 全绿 + 双轮零上下文盲审 **APPROVED（0 P0/P1）**

- [x] **Stage 6 (`v1.0-vanilla-parity-release`) — 原版核心玩法收官、多角色体系与全量一致性总审**
  - **状态**：已完成并验收结项 · Tag: `v1.0-vanilla-parity-release` · 报告：[docs/V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) · 规格：[docs/V10_SPEC.md](docs/V10_SPEC.md) · 实机预览：[opendst_v10_preview.png](docs/screenshots/opendst_v10_preview.png)
  - **已交付核验**：
    - [x] 经典 6 大角色可选与原版专属机制全实测（`crates/opendst-sim/src/characters.rs`，**91/91** 官方常量全绿）：`wilson`（胡须隔热与剃须）、`willow`（120 理智/火免/1.5×燃料/600s 打火机）、`wolfgang`（三形态滞回 300/200/150 HP 与 0.5–2.0× 攻击倍率）、`wendy`（0.75× 攻击/理智衰减 + 阿比盖尔 600 HP 20 DPS 召唤）、`wx78`（齿轮永久升级至 400/200/300 + 淋雨电击）、`wickerbottom`（内置 `SCIENCE_ONE` + 园艺书催熟 + 禁睡帐篷 + 腐烂惩罚）
    - [x] 炼金引擎（`researchlab2` / `SCIENCE_TWO`）与灵子分解器（`researchlab4` / `MAGIC_ONE`，含 `0.1` 兔子概率钩子）全套 36 项权威配方（含火腿棒/橄榄球头盔/大理石甲/冰箱/帐篷/影刀/夜魔盔甲/排箫）、真实服务端复制 BILD/ANIM 动作切片（`attack`/`chop`/`idle`/`run`/`sleep`）、`[M]` 可切换 128×128 迷雾小地图（`12` 区块 / `768` 格）与 64 槽确定性 `AudioEvent` 音效事件环
    - [x] 15 大原版子系统诚实总审报告（[docs/V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md)）：`15/15` 全覆核（`verified_core=4`、`verified_subset=11`、`unverified=0`，诚实列出每项剩余未移植边界，零虚假“100% 一致”宣称）
    - [x] 从零干净源码跨平台复建（`cargo clean` + `293/293` Release 单测 0 警告 + Linux 静态 `musl` ELF 0 警告 + A100 Linux 实跑全绿）+ `tools/v10_e2e_verify.py --round 2` **10/10 PASS**（Schema v8 冷重启摘要逐位一致 `d2741bc80c7cda33ac552fda5953527b`、6 帧实机预览 `1.62 MiB` 主控亲眼核验）+ `v09/v08/v07/v06/v05` 五代全回归全绿 + `n0_isolation_audit` **5/5 PASS** + 双轮零上下文盲审 **APPROVED（0 发现）**

- [x] **Stage 7 (`v1.1-workshop-sidecar`) — 创意工坊 Mod 物理隔离兼容副仓（决策 2A）**
  - **状态**：已完成并验收结项 · 独立物理隔离仓：`opendst-workshop-sidecar` · 主线规格：[docs/V11_SIDECAR_SPEC.md](docs/V11_SIDECAR_SPEC.md) · 主线 Tag：`v1.1-workshop-sidecar`（主线零新增任何工坊代码/依赖/开关）
  - **已交付核验**：
    - [x] 建立独立物理隔离仓 `opendst-workshop-sidecar`（`LicenseRef-Freeware-Non-Commercial`，仅依赖 `clap`/`crc32fast`/`serde`/`serde_json`/`thiserror`，与 `opendst` 主线零 `Cargo.toml`/`Cargo.lock`/源码耦合，`34/34` 单测 0 警告）
    - [x] 严格通过既有公开 UDP 协议（153B `PlayerHudSnapshot`、`PacketKind=3` 严禁）与受限文件系统沙箱（防符号链接逃逸/Windows 大小写绕过/禁写 `.odsv`）通信，强制开启 Windows Job Object 256 MiB / CPU 硬上限（及 Linux cgroup v2 `quota/period` 校验）与 2.0 ms 看门狗熔断
    - [x] 直连最终 `v1.0` `opendst-server.exe` 实机 30 秒完整故障隔离压测 **`T1–T6` 6/6 PASS**：`T1` 30s 慢读零拖累（`927` 帧，`rx_queue_dropped_oldest=46`，RSS 增量 `1.37 MiB`）、`T2` 泛洪+`1464B` 超大包与 `PacketKind=3` 注入零崩溃（健康对端 `87` 帧不停，`p99=10.34ms`）、`T3` 副仓 `panic(101)` 主服稳跑、`T4` 存档期强杀副仓原子恢复摘要逐位一致（`33b8a388...`）、`T5` 内存失控被 Windows Job Object 强杀于 `255.97/256 MiB`（`exit=137`, `job_object_active=true`）、`T6` 缺席退避 + 主线 `n0_isolation_audit.py` **5/5 PASS** + 三轮零上下文盲审 **APPROVED（0 发现）**

---

## 15 大原版玩法子系统诚实一致性总账（同步 `.cache/dst_oracle/vanilla_parity_checklist.json`）

| # | 子系统 (`subsystem`) | 当前状态 | 对应验证阶段 | 证据 / 说明 |
|---|---|---|---|---|
| 1 | `day_night_dusk_cycle` | `verified_core` | Stage 1, 3, 6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 2 | `hunger_sanity_temperature` | `verified_subset` | Stage 1, 3, 6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 3 | `inventory_and_containers` | `verified_subset` | Stage 1–4, 6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 4 | `persistence_and_rollback` | `verified_core` | Stage 0–6 (ODSV v8 + v1–v7 兼容) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 5 | `multiplayer_sync` | `verified_core` | Stage 0–6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 6 | `crafting_and_recipes` | `verified_subset` | Stage 1–6 (36项 Tier0/SCI-1/SCI-2/MAGIC-1) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 7 | `prefab_lifecycle` | `verified_subset` | Stage 1–6 (117 项核心 Prefab 实测) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 8 | `combat_and_health` | `verified_subset` | Stage 2, 4–6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 9 | `ai_and_stategraphs` | `verified_subset` | Stage 2, 4–6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 10 | `farming_and_cooking` | `verified_subset` | Stage 2–3, 6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 11 | `worldgen` | `verified_subset` | Stage 3, 6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 12 | `tiles_and_biomes` | `verified_core` | Stage 3, 5–6 (76/76 官方地皮) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 13 | `seasons_and_weather` | `verified_subset` | Stage 3, 5–6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 14 | `bosses_and_raids` | `verified_subset` | Stage 4, 6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |
| 15 | `caves_and_shards` | `verified_subset` | Stage 5–6 (v1.0) | [V10_PARITY_REPORT.md](docs/V10_PARITY_REPORT.md) |

---

## Phase 2 总攻路线图（`v2.0` ~ `v2.5`：真·正版可玩体验与全量内容大扩军）

> **立项目标**：在 Phase 1（`v0.4–v1.1` 纯 Rust 引擎底座与核心子集闭环）之上，全面补齐**客户端真·正版鼠标交互/菜单/骨骼动画/真音频/光影滤镜**、**全量主流角色与四季/洞穴/海洋/终局 Boss**、**完整生态与 70+ 烹饪/巨型作物/远古遗迹**、**海洋与航海/月岛启蒙**、**物理隔离副仓真·工坊 Mod 运行时**及 **A100 30 分钟生产路径长稳浸泡**。每一阶段仍严格执行五道硬门禁、主控亲眼核验截图与双轮零上下文盲审后方才打勾并推送 `private`。

- [x] **Stage 8 (`v2.0-playable-client-ux`) — 客户端真·游戏化大改造（鼠标交互 + 原版菜单/制作栏 + 真骨骼动画换装 + 真 FSB5 音频播放 + 地皮融合与光影滤镜）**
  - **规格**：[docs/V20_PLAYABLE_CLIENT_SPEC.md](docs/V20_PLAYABLE_CLIENT_SPEC.md)
  - **目标交付**：
    - [x] 完整客户端屏幕状态机（主菜单 / 选人界面 / 实机游玩 / 暂停保存菜单）与精确射线拾取鼠标交互（左键寻路/采集/砍树/攻击、右键交互/装备/吃食、背包/装备/箱子拖拽、建筑半透明放置虚影预览）
    - [x] 原版风交互 HUD：左侧分类可点击制作栏、底部真实 Steam `inventoryimages` 图标贴图背包与悬停 Tooltip（全量 3,662 图标 UV 映射）、右上角经典昼夜表盘与三围/体温/潮湿圆形徽章、箱子/烹饪锅交互面板
    - [x] 真实多图层 `BILD`/`ANIM` 骨骼逐帧动画求值与纸娃娃装备换装（`swap_object`/`swap_hat`/`swap_body`）
    - [x] 官方 Steam `colour_cubes` 昼夜/季节/洞穴/理智光影调色（18/19 实测加载）+ 地皮边缘平滑过渡混合 + 雨/雪/余烬天气粒子特效
    - [x] 纯 Rust `FSB5` 音频库解析器（`opendst-formats::fsb5`，157 库 / 21,029 采样索引）+ 客户端实时混音输出后端（Windows `winmm` 低延迟混音 + `--mute` 无头模式，严守无头 Linux `musl` 服务端零音频依赖）
    - [x] 五道硬门禁全绿（`v20` 15/15 实机交互 E2E + `v10..v05` 回归全绿 + 主控亲验预览图 + 零上下文盲审 R2 `APPROVED`）

- [x] **Stage 9 (`v2.1-roster-and-bosses`) — 全量主流角色扩展 + 完整四季与洞穴大 Boss 军团**
  - **目标交付**：
    - [x] 扩展全部 18/18 原版经典角色纯 Rust 专属机制（`Wilson`..`Wanda`），全量机测 100% 对齐 Steam Oracle 真值表
    - [x] 实装完整原版巨兽 Boss 多阶段 StateGraph（`Dragonfly` 龙蝇、`Moose/Goose` 麋鹿鹅+小鸭、`Antlion` 蚁狮、`BeeQueen` 蜂后、`Ancient Guardian` 远古守护者、`Klaus` 克劳斯、`Toadstool` 毒菌蟾蜍含悲惨形态，全量 15/15 Boss 100% 对齐）与 Boss 战血条/掉落/蓝图
    - [x] 客户端全角色立绘/骨骼映射与 Boss 实机联机讨伐 E2E（服务端真数值回执）+ 盲审放行 `APPROVED`

- [x] **Stage 10 (`v2.2-full-ecosystem-cooking-farming`) — 完整地表/洞穴生态链 + 81 全烹饪锅食谱 + 巨型作物农耕 + 远古遗迹与梦魇循环**
  - **目标交付**：
    - [x] 完整地表/洞穴生态链（皮弗娄牛群繁殖与驯化骑乘、猪王交易、海象营地/步行手杖、蜂巢/养蜂箱、高脚鸟孵蛋、池塘钓鱼、发条三兄弟、兔人村与石虾）
    - [x] 完整 81/81 原版烹饪锅食谱标签权重裁决引擎 + 14 作物 / 4 杂草 / 3 营养素 / 7 压力值巨型作物农耕体系
    - [x] 洞穴远古遗迹、梦魇周期（平静/警告/暴动/黎明）、暗影怪与远古伪科学科技站（14 项铥矿全套装备与法杖）
    - [x] 全量 Steam Oracle 对齐（含 965/965 配方与 2,234/2,234 Prefab 纯 Rust 静态目录）+ 实机 E2E 15/15 + 盲审放行 `APPROVED`

- [x] **Stage 11 (`v2.3-ocean-sailing-lunar`) — 海洋与航海大板块 + 月岛启蒙 + 暗影月亮终局 Boss 链**
  - **目标交付**：
    - [x] 船只物理平台（木船/划桨/扬帆受风/下锚/舵轮/船体破损修补/沉船落水）与海洋群系资源（海带/浮木/盐矿/盐盒）
    - [x] 月岛生成、20 天月相周期、理智反转启蒙值（Lunacy）与格式塔幻影
    - [x] 海洋与终局 Boss 链（邪天翁 `Malbatross`、远古织影者 `Stalker Atrium` 16,000 HP、天体英雄 `Alter Guardian` 三阶段 + 位面伤害/位面防御框架）
    - [x] 实机航海+月岛+终局战 E2E 15/15（含服务端 `fuelweaver_hp` 实测削血回执）+ 盲审放行 `APPROVED`

- [x] **Stage 12 (`v2.4-real-workshop-mod-sidecar`) — 独立物理隔离副仓真·工坊 Mod 运行时**
  - **目标交付**：
    - [x] 在独立物理隔离仓 `opendst-workshop-sidecar`（`8bc4339`，标签 `v2.4-real-workshop-mod-sidecar`）内实现零 VM 静态安全解析器与沙箱运行时桥接（实扫本地 Steam 101 目录解析 84 个真订阅项，覆盖状态显示/几何布局网格/生物血条/参数清单），主仓 `opendst` 保持 100% 纯 Rust 零耦合 `N0 5/5 PASS`
    - [x] 保持 Windows Job Object 256 MiB / CPU 硬上限与对新版 Phase 2 `opendst-server.exe` 30s 实机 `T1–T6` 6/6 故障隔离全绿 + R2 盲审 `APPROVED`（51/51 单测 0w）

- [x] **Stage 13 (`v2.5-a100-full-soak-and-polish`) — A100 真 30 分钟长稳浸泡、百万级性能剖析与 Phase 2 总收官**
  - **目标交付**：
    - [x] 云端 A100-SXM4-80GB 执行真 30 分钟（`1,795.33s`，`183` 轮，`3,294,000` ticks，`0` 失败，`unique_digests=1`，`max_slowest=0.599ms`）双分片连续长稳浸泡 + 真 10,000 种子世界生成 Fuzz（`forest=5000/5000`, `caves=5000/5000`, `fail=0`, `24.41s`）+ 20k/70k/200k/500k CUDA 空间网格性能总表 + 最终 Linux `musl` 静态服务端 Win↔Linux 跨系统位精确一致对拍（双端分表、零造假）
    - [x] 本机 RTX 4060 全历史 + Phase 2 **15/15** 硬门禁通关（`tools/phase2_full_regression.py --suite all`，418/418 单测 0w，ODSV v1–v9 28/28 0w，`v05..v10` + `v20` + `v21_v23` 全绿）与诚实总审报告（[V25_PHASE2_PARITY_REPORT.md](V25_PHASE2_PARITY_REPORT.md)）
    - [x] 双端 0 警告复建 + 全链零上下文盲审 `APPROVED`（0 P0/P1/P2）+ 推送 `private` 并同步云盘交付件

---

## Phase 3 全面补完与真·原生体验攻坚路线（`v3.0` → `v3.4`，Stages 14–18）

> **目标**：把 Phase 2 诚实披露的残留短板全部打穿——告别 Vorbis 合成兜底、告别固定 6 角色选人/简化面板、告别静态贴图生物、打通真实海洋/月岛世界生成与洞穴双分片无缝穿梭，并借助云端 A100 完成极限压测与性能剖析！

- [x] **Stage 14 (`v3.0-native-fsb5-vorbis-audio`) — 纯 Rust FSB5 原生 Vorbis 音频解码与真实 Steam 音效播放**
  - **目标交付**：
    - [x] 在 `opendst-formats` 实现纯 Rust FSB5 Mode-15 Vorbis 码流重构 + 原生 Vorbis I PCM 解码器（覆盖本地 Steam 143/143 个 Vorbis `.fsb` 音频库、19/19 唯一 CRC32 码表、实解 `90,810,092` 帧真 PCM 波形）
    - [x] 接入 `opendst-client::audio` 实时混音后端（LRU 缓存 + 重采样，保留无头 Linux `musl` 服务端 0 音频/Vorbis 依赖）并跑通 `v30` 实机真 PCM 校验（`vorbis_real=8, fallback=0, rms=0.1715`）与 R2 盲审 `APPROVED`

- [x] **Stage 15 (`v3.1-full-interactive-ui-and-skeletons`) — 全量 18 角色交互界面、烹饪锅/箱子面板、交互大地图、Boss 血条与全实体多图层骨骼渲染**
  - **目标交付**：
    - [x] 18 全角色 3 页选人界面（`Wilson`..`Wanda` 全部可选并下发 `SelectFullCharacter`）+ 跨页错误横幅
    - [x] 可点击交互 4 格烹饪锅面板（实况预测料理 + 无死锁连烹）、12 格箱子/容器面板、全屏可缩放平移世界大地图（`M` 键切换 + 滚轮缩放 + 实时 Boss 标记）与居中顶部 Boss 多阶段血条 HUD
    - [x] 客户端多实体真实 `BILD`/`ANIM` 多图层骨骼与 30 件纸娃娃换装扩展至 18 角色 / 12 大 Boss / 13 生物 / 11 船只建筑（真 Steam 实测 `6,454` 图层 0 失败；实机单帧真实服务端同步绘制 `4,768` 图层）

- [x] **Stage 16 (`v3.2-ocean-lunar-worldgen-and-cave-travel`) — 真实海洋/月岛群系世界生成、扩展生态行为与落水洞坐标配对**
  - **目标交付**：
    - [x] 新增 `WorldGenPreset::FullDstArchipelago`（保持原 `ForestContinent`/`Caves` 100% 确定性零回归），100 种子 Fuzz 全绿原生生成海洋 4 层水深带、须航海抵达的月岛大陆、海蚀柱/盐矿/海带浮木与配对洞穴落水洞
    - [x] 专服接入 `--scenario archipelago`（云端 Linux `160×160` 实测生成 `sinkholes=2, lunar_island=true, ocean_pois=38`）并实机 UDP 同步全部扩展 Boss 与生态生物

- [x] **Stage 17 (`v3.3-multiplayer-lan-lobby-and-admin`) — 真局域网发现、联机大厅、服务器浏览器与专服运维回档**
  - **目标交付**：
    - [x] 原生零依赖 CRC32 UDP 局域网广播发现协议（`opendst-net::lan_discovery`，容量上限/单 IP 限流/Windows `10054` 容错）+ 客户端联机大厅/服务器浏览器 UI 实测发现真实 `opendst-server --lan-beacon`
    - [x] 专服单写盘线程串行化原子轮转备份（`--auto-save-secs`，逐槽校验防坏槽污染）与 `--rollback-save <1..=3>` 一键校验回档

- [x] **Stage 18 (`v3.4-a100-deep-perf-and-final-signoff`) — 云端 A100 深度剖析、150k 压测与 Phase 3 全量回归收官**
  - **目标交付**：
    - [x] 云端 A100 12-vCPU `20k..150k` CPU vs CUDA 阶梯剖析（`70k dense_zone` 58.7× 实测加速）+ `108,000` tick（模拟 1 小时）`7.11s` 长稳 + 最终 Linux `musl` 静态专服 Win↔Linux 位一致与 Linux 实机 `--lan-beacon` 探测全绿（[V34_PHASE3_PARITY_REPORT.md](V34_PHASE3_PARITY_REPORT.md)）
    - [x] 全仓 453/453 单测 0 警告 + `v30` (12/12) / `v20` (15/15) / `v21_v23` (15/15) 全绿 + N0 5/5 + 零上下文盲审 R2 `APPROVED`（0 发现）+ 推送 `private` 同步云盘

---

## Phase 4 战略升级路线图（`v4.0` → `v4.5`：OpenMW 范式混合引擎 — 纯 Rust 240Hz 底座 + 正版 `scripts.zip` & 社区工坊 Mod）

> **战略拍板（2026-12-26，老大选定路线二）**：
> - 完整纯 Rust 里程碑 `v0.4–v3.4`（Stages 0–18，136k LOC，453/453 单测全绿）已永久封存至远端归档分支 `archive/v3.4-pure-rust`（`72badd3`）。
> - 主线 `main` 升级为 **OpenDST v4.0 混合引擎**：85%+ 复用既有纯 Rust 240Hz 底座（`opendst-vfs` / `opendst-formats` 含 143/143 FSB5 Vorbis 真解码 / `opendst-world` `FlatSpatialGrid` O(1) 空间网格 / `opendst-client` Vulkan `wgpu v24` / `opendst-net` / `opendst-persistence`），引入隔离的 **`crates/opendst-lua`（LuaJIT 2.1 GC64 via `mlua 0.10`）**，在运行时只读挂载玩家本机正版 Steam `databundles/scripts.zip` 与 `workshop/content/322330/*` 社区工坊 Mod，实现 **100% 原版内容与社区 Mod 兼容 + 天生 240Hz/高刷解耦插值渲染 + Rust 原生热路径加速**。
> - **v4 净室合规红线不变**：0 Klei 版权资产入库（`.tex`/`.ktex`/`.fsb`/`.fev`/`.scml`/`.ksh`/`.zip`/`.bin`/`.dyn`/提取的官方 `.lua` 严禁进 Git）、全仓 0 MIT（统一 `LicenseRef-Freeware-Non-Commercial`）、`opendst-server` 静态 Linux `musl` 保持 100% 零 GPU/GUI/音频依赖、Lua 运行时严格隔离在 `crates/opendst-lua` 与入口层（严禁渗透 `opendst-formats`/`opendst-world`/`opendst-net`/`opendst-persistence`）。

- [x] **Stage M4.0 (`v4.0-hybrid-foundation`) — 归档 `v3.4` + 复活 `opendst-lua`（LuaJIT 2.1 GC64）+ 正版 `worldgen_main.lua` + `.dyn`/`.fev` 格式 + 240Hz 亚帧插值与 2D 光照**
  - **状态**：已完成并验收结项 · Tag: `v4.0-hybrid-foundation`（代码定格 `1cee17b`，盲审 R4 `4a61bc01` `No findings. VERDICT: APPROVED`）
  - **目标交付**：
    - [x] 创建并推送 `archive/v3.4-pure-rust`（`72badd3`）永久保存纯 Rust 里程碑
    - [x] 复活并升级 `crates/opendst-lua`（对接现有 `opendst-world` + `opendst-vfs` `scripts.zip`/Mod/动态包挂载 + `debug` 只读沙箱与符号链接逃逸防线；扩展 `tools/cargo_run.ps1` 支持 Windows GNU 与 Linux `musl` 双端 LuaJIT 2.1 GC64 0 警告编译），实跑未修改正版 Steam `worldgen_main.lua` 生成完整 425×425 Forest（16k+ 实体）与 Caves（10k+ 实体）世界（连续 3/3 全绿）
    - [x] 在 `opendst-formats` 新增纯 Rust `.fev`（FMOD Designer RIFF/FEV 事件-音频库映射解析，覆盖本地全部 59/59 `.fev` / 6,093 音效事件 / 93.4% 音频库直连 + `Arc<str>` 防 OOM 放大）与动态角色包加载（`anim_dynamic.zip` 18/18 全角色 276 符号 0 失败）
    - [x] 在 `opendst-client` 实装 **30Hz→240Hz+ 无锁三缓冲 `RenderSnapshotChannel` 亚帧插值管线**（RTX 4060 实测 `392.81 FPS`，`p99=4.03ms / 1% Low 247.9 FPS`，GPU `p99=0.342ms`，761 独立亚帧插值点）+ **2D 动态光照与黑夜查理暗影通道**（主控亲眼核验实机截图）
    - [x] 升级 `tools/n0_isolation_audit.py` 为 **v4 混合引擎净室审计**（42/42 自测全绿，主干带 `--run-cargo-tree` 5/5 PASS）+ 新增 `tools/v4_api_coverage.py`（17/17 自测全绿，全量扫描 4,119 官方脚本）+ 全仓 500/500 单测 0 警告 + 零上下文盲审 R4 `APPROVED`

- [x] **Stage M4.1 (`v4.1-headless-official-sim`) — 无头权威运行未修改正版 `sim_main.lua`（42 核心 C++ 组件 + `FlatSpatialGrid` O(1) 加速）**
  - **状态**：已完成并验收结项 · Tag: `v4.1-headless-official-sim`（代码定格 `5fe443e`，5 轮零上下文盲审全通过：A2 `31e5a310` + R5 `f8ed7197` `No findings. VERDICT: APPROVED`）
  - **目标交付**：
    - [x] 在 `crates/opendst-lua` 按实测调用频次补齐 42/42（100%）原生 `entity:Add*()` 组件与 1,079/1,179（91.52%，100% 全部 C++ 原生类方法；其余为运行期由 `components/map.lua` 等脚本动态挂载的 Lua 方法）核心绑定（`TheSim` 197/197、`TheNet` 179/179、`TheInventory` 68/68、`TheItems` 23/23、`WorldSim` 48/48、`PostProcessor` 42/42、`TheInputProxy` 29/29、`TheSystemService` 20/20、`TheShard` 7/7、`Entity` 45/45、`Transform` 22/22、`AnimState` 89/89、`Physics` 41/41、`Network` 14/14、`SoundEmitter` 8/8、`MiniMapEntity` 12/12、`Light` 13/13、`Follower` 29/29、`DynamicShadow` 2/2、`GroundCreep` 6/6、`VFXEffect` 28/28、`Label` 7/7、`Pathfinder` 11/11、`Map` 47 C++ 原生方法等），并加固 `debug.getmetatable` 锁保护、纯 Rust `RunInSandboxSafeCatchInfiniteLoops`（`maxops` + 暂停 JIT + `_G.string` RAII 隔离）、`compact_upper_const_upvalues_bytes`（适配官方 `weather.lua` >60 上值限制）与 VFS 原始字节读取（防 Latin-1 膨胀、拒 `\x1b` 字节码）
    - [x] 将 `TheSim:FindEntities` / `CountEntities` / `FindEntities_Registered` 原生下沉至 `opendst-world::FlatSpatialGrid` O(1) 空间哈希与精确 3D 欧氏距离/`INLIMBO` 标签窄相过滤（含父子链世界坐标同步与局部空间物理积分），并与暴力全表扫描 100% 精确一致
    - [x] 硬验收全绿（严格双端分表）：
      - **本地 Windows Release（`5fe443e`/`3870bd3`）**：全仓 `529/529` 单测+E2E 0 警告 PASS；未修改正版 Steam `scripts.zip`（4,119 Lua 文件）完整跑满 `14,402 ticks`（480.07s = 1 完整饥荒日，穿过 `day/dusk/night` 达 `cycles=1`），`num_ents_lua=22,172 == live_entities_rust=22,172`，Wilson 原版出生/造斧（`crafted_axe=true`）/煮锅肉丸（`cooked_food_prefab="meatballs"`）/`hunger=75.00`/`sanity=139.93`/`temp=29.70°C`/`FindEntities=36==暴力36`，`SaveGame()` 存档并在全新 VM 冷重载通过；`n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS**（0 Klei 资产、0 MIT、0 跨边界泄漏）
      - **云端 A100 Linux `x86_64-unknown-linux-musl` 静态 ELF（`Linux 6.6.159+`, 12 vCPUs）**：`static-pie linked`、`HAS_PT_INTERP: False`、`DT_NEEDED: 0`、`ldd: statically linked`；`--check-boot` exit 0；`--hybrid-lua-day --hybrid-ticks 14400` 实跑未修改正版 `scripts.zip` **exit 0**（tick 墙钟 `158.4s` = **3.03x 实时**，`19,552` 实体 Lua/Rust 1:1 对齐，Wilson 造斧+煮锅肉丸全绿，跑完即焚 0 版权残留）

- [x] **Stage M4.2 (`v4.2-live-240hz-hybrid-client`) — 实时接通 `opendst-lua` 权威模拟到 240Hz Vulkan 渲染与 `.fev` 真音频**
  - **状态**：已完成并验收结项 · Tag: `v4.2-live-240hz-hybrid-client`（代码定格 `f8d39d1`，含 `fsb5.rs` 二次名表 OOM 封顶与 `fev_audio.rs` 缓存失效加固；R3 零上下文盲审 `50222430` `No findings. VERDICT: APPROVED`）
  - **已交付核验**：
    - [x] 30Hz LuaJIT 权威模拟线程通过无锁双缓冲 `RenderSnapshot`（`opendst-lua` → `opendst-client` 原子相机合并 + 有界控制通道）实时驱动 240Hz+ Vulkan `wgpu v24` 渲染线程，实绘正版 `sim_main.lua` `425×425` Forest 全部实体（多图层 `BILD`/`ANIM` + `.dyn` 骨骼 + 负缓存防帧内重解、`2,558–2,712` 实时骨骼四边面、近景 `0` 兜底精灵、2D 动态火光与黑夜查理暗影、官方 `colour_cubes` 调色 `day=0.535 > dusk=0.426 > night=0.303`）与 `.fev` → FSB5 Vorbis 真音效路由（`59` 个 `.fev` / `6,093` 音效事件 / `730` 实解析 / `0` 未解析 / `0` 解码错 / `audio_rms=0.1303`）
    - [x] 本地 RTX 4060 `--verify-hybrid-240hz` 实机验收全绿：**`avg_fps = 486.10 FPS`**、**`1% Low = 475.87 FPS`**、`p50 = 1.25ms`、`p99 = 2.10ms`（260 帧 / 534.87ms，13 个独立 30Hz 模拟刻、218 个独立亚帧 `alpha`、233 个独立威尔逊位置）；6 帧实机拼接预览图由主控亲眼核验通过；Windows Release（`opendst-client` 125/125、`opendst-formats` 48/48）与 Linux `musl` 静态无头专服 0 警告全绿 + `n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS** + R3 盲审 `APPROVED`

- [x] **Stage M4.3 (`v4.3-official-ui-widgets-and-input`) — 原生 `TheFrontEnd` UI Widget 引擎与输入事件系统**
  - **状态**：已完成并验收结项 · Tag: `v4.3-official-ui-widgets-and-input`（代码定格 `d267eca`，跨厂原生 Codex `gpt-6.3-astra` 6 轮零上下文盲审 `codex_700c9d947c832363` `VERDICT: APPROVED`，0 P0/P1/P2）
  - **已交付核验**：
    - [x] 在 `opendst-lua` + `opendst-client` 实装完整保留模式 UI Widget 图与渲染输入链路（`UITransform`、`ImageWidget`、`TextWidget`、`TextEditWidget`、`UIAnim`、`FontManager`、`TheInputProxy`、`TheFrontEnd` 统一客户端输入路由器与有界保序命令队列、屏幕空间 GPU UI 合批管线 `UiBatchPipeline` + BMFont 通道打包 CJK 着色器 + 硬件 `set_scissor_rect` 裁剪 + 后提交延迟显存驱逐）
    - [x] 共享生产引导零报错激活未修改正版 `PlayerHud` + `Controls` + `CraftingMenu` + `StatusDisplays` + `InventoryBar` + `MapControls` + `Leafcanopy`（实测 `player_hud_verified=true`、`player_hud_draw_cmds=88`）
    - [x] 本地 RTX 4060 `--verify-ui-e2e` 实机验收全绿（主控亲眼高分核验 1600×900 4 面板实机截图）：实加载正版 `fonts/fallback_full_packed.zip`（44,201 Noto Sans CJK SC 字形）+ `dst_buttonfont` + `dst_opensans50`，`quads=482`、`batches=32`、`glyphs_rasterized=477`、`missing_glyphs=0`、`gpu_errors=0`、`unresolved_bindings=0`、`anim_clip_fallbacks=0`；悬停/点击回调（`button_clicks_fired=2`）、走官方 `scripts/input.lua -> frontend.lua` 完整中文编辑提交（`text_edit_commit_count=1`, `text_edit_final_text="你好DS!"`）、Panel 4 实景世界叠加由威尔逊实时 `components.health`（`150/150 -> 75/150`）驱动的真实 `status_meter/anim` 血条（`health_meter_pixel_diff_ratio=0.1534`）与紧贴 1px 四边零泄漏 GPU Scissor 裁剪（`scissor_outside_max_channel_diff=0`、`scissor_interior_edge_min_diff_ratio=1.0`）；静态 UI 合成吞吐 `418.19 FPS`（`2.39ms`，`live_hybrid_sim_ticks=5`）
    - [x] 双端 Release 0 警告全绿（`opendst-vfs` 8/8、`opendst-client` 145/145、`opendst-lua ui_widgets` 9/9、`official_ui_e2e` 3/3、Linux `musl` 静态无头专服 0w）+ `n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS** + 跨厂 Codex R6 `APPROVED`

- [x] **Stage M4.4 (`v4.4-community-workshop-mods`) — 原生社区创意工坊 Mod 运行时兼容**
  - **状态**：已完成并验收结项 · Tag: `v4.4-community-workshop-mods`（代码定格 `352b2b9`，跨厂原生 Codex `gpt-6.3-astra` 13 轮零上下文盲审 `codex_1ed6b46fad507456` `VERDICT: APPROVED`，0 P0/P1/P2）
  - **已交付核验**：
    - [x] 在 `opendst-vfs` + `opendst-lua` 实装原子工坊 VFS 覆盖挂载（`WorkshopModRegistry`、`exists_exact` 精确匹配、防符号链接/遍历逃逸）、隔离 `modinfo.lua` 配置求值与优先级排序、Lua 5.1 隐式 `arg` 词法兼容注入（保留精确行号）、准备态 worldgen VM 挂载 `modworldgenmain.lua`、`VmBudget` 粘性取消与宿主级 `RawDebugUpvalues`（不开放 Lua 写调试权限）、以及跨 Mod 所有权链式事务回滚（`ActionKeyDeltaLedger`、`RpcDeltaLedger`、`ModuleProvenanceLedger`、6 表更新注册 + 原生 `NetVarStore` 清理、原子延迟 `Prefab.is_instance` 发布）
    - [x] 本地 Steam 真实订阅 5 大热门工坊 Mod 全量实测零报错通关（`OPENDST_REQUIRE_STEAM_MODS=1`，`workshop_mod_e2e` **8/8 PASS**，`168.35s`）：`1185229307`（**Epic Healthbar** v105，实机生成 `deerclops` 触发 `b.epichealth.prefab == "epichealth_proxy"`）、`2287303119`（**Show Me (New)** v1.0.0，`115` prefab postinits）、`376333686`（**Combined Status** v1.9.8，`10` class postconstructs）、`351325790`（**Geometric Placement** v3.2.0，`28` assets / `2` prefabs / `3` keys，无头态使用官方 `CONTROLLEROFFSET=true` 覆盖）、`1365141672`（**Too Many Items Plus** v1.1.3），全 5 项真实工坊预制体实机生成校验通过、`ticks=30`、`ents=19,389 == rust_ents=19,389`、`total_errors=0`、`callback_errors=[]`
    - [x] 双端 Release 0 警告全绿（`opendst-vfs` 11/11、`workshop_mod_e2e` 8/8、Windows 客户端/专服 + Linux `musl` 静态无头专服 0w）+ `n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS** + 跨厂 Codex R13 `APPROVED`

- [x] **Stage M4.5 (`v4.5-multiplayer-240hz-a100-bench`) — 真多人联机/洞穴切服 + 热点加速 + 云端 A100 压测与终审收官**
  - **状态**：已完成并验收结项 · Tag: `v4.5-multiplayer-240hz-a100-bench`（代码合并定格 `28d92b4` / `f6283c5`，跨厂原生 Codex `gpt-6.3-astra` 9 轮零上下文盲审 `codex_eb5960dc93daaf34` `VERDICT: APPROVED`，0 P0/P1/P2；详单见 [V45_HYBRID_PARITY_REPORT.md](V45_HYBRID_PARITY_REPORT.md)）
  - **已交付核验**：
    - [x] 打通 `TheNet` / `TheShard` 多客户端 TCP 实时同步与地表↔洞穴 2PC 原子跨分片迁移（含租约防幽灵、不可丢弃物品校验、丢 ACK 对账恢复、AOI 边界隔离）；合成 2PC `mp_shard_e2e` 5/5 PASS、`opendst-server live_tests` 21/21 PASS
    - [x] 严格双端分表实测全绿（零造假）：
      - **本地 Windows RTX 4060**：全 10-Crate Release `611/611 PASS` (+3 长程真 Steam E2E = 614，0w)；`--hybrid-mp-e2e` (`341.09s`, Forest `15,030` / Caves `11,478`, F→C `3,328.44ms` + C→F **`39.60ms`**, `ghost=false`, 斧头与三围保真, AOI 与回归互见全绿)；`--hybrid-bench-spatial --queries 3000`（`16,224` 实体, **`0` 误差**, O(1) `2.58µs` vs O(N) `822.63µs` = **`319.39×`**，`r=4: 968.74×`）；M4.2 240Hz 实绘 `486.10 FPS` & M4.3 正版 `PlayerHud` + CJK + Scissor 主控亲眼 10/10 核验
      - **云端 A100 Linux `musl` 静态 ELF**（`17.06 MiB`, `static-pie linked`, `HAS_PT_INTERP=False`, `DT_NEEDED=0`）：`--hybrid-bench-spatial --queries 3000`（`19,266` 实体, **`0` 误差**, O(1) `7.01µs` vs O(N) `2,567.86µs` = **`366.28×`**, **`r=4: 1,525.68×`**）；`--hybrid-mp-e2e`（`93.23s`, Forest `18,812` / Caves `16,701`, F→C `945.01ms` + C→F **`67.57ms`**, 全断言 PASS）；**2 完整饥荒日 `28,800`-tick 长稳浸泡**（`960s` 模拟 / `313.20s` 墙钟 = **`3.07×` 实时**, `20,878` 实体 Lua/Rust 1:1 零漂移, `1,462,857` 动画事件, `8,874` NetVar 刷新, 跑完即焚 `ephemeral_dst` 清零核验 PASS）
    - [x] `n0_isolation_audit.py --policy v4-hybrid --run-cargo-tree` **5/5 PASS** + 跨厂 Codex R9 `APPROVED` + 打标 `v4.5-multiplayer-240hz-a100-bench` 推送 `private` 并同步云盘交付件
