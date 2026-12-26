# OpenDST v0.9 Specification — Dual-Shard Caves Migration, Cave Survival & Full-Production-Path Scale Re-Audit

- **Stage**: Stage 5 (`v0.9-caves-shards-scale`) of [docs/ROADMAP.md](ROADMAP.md)
- **License**: `LicenseRef-Freeware-Non-Commercial` (ZERO MIT, ZERO Lua/LuaJIT, ZERO Workshop/Mod hooks, ZERO Klei assets in repo)
- **Strict Backward Compatibility**: All v0.5 (`day1_survival`), v0.6 (`v06_survival`), v0.7 (`v07_world`), and v0.8 (`v08_raid_coop`) scenarios, E2E verifiers, and persistence Schemas v1–v6 MUST continue to pass without weakening any assertion. `PacketKind` tag `3` remains strictly unassigned and rejected.
- **Prerequisite Types Already in Repo**: `ShardKind::{Master, Caves}`, `ShardManager`, `ShardTransferEvent`, and `ShardTickReport` already exist in [crates/opendst-sim/src/shard.rs](../crates/opendst-sim/src/shard.rs).

---

## 1. Official Steam DST Stage 5 Oracle Constants & Cave Tiles

Verified directly against local `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`, 5038 entries) and `.cache/dst_oracle/world_tiles.json` (76 `GROUND` tile IDs). Never commit `.cache/dst_oracle/` to git.

Expose `v09_tuning_entries() -> Vec<(&'static str, f64)>` in `crates/opendst-sim/src/data.rs` containing at least the **33 core Stage 5 official DST constants** enforced by `tools/v09_e2e_verify.py` (selected from the verified table below):

| Category | Oracle Key | Exact Value | Notes |
|---|---|---:|---|
| Light & Fuel | `LANTERN_LIGHTTIME` | `468.0` | Seconds (`0.975 * TOTAL_DAY_TIME`) |
| Light & Fuel | `MINERHAT_LIGHTTIME` | `468.0` | Seconds |
| Light & Fuel | `TORCH_FUEL` | `75.0` | Baseline handheld light comparison |
| Light & Fuel | `FLOWER_CAVE_LIGHT_TIME` | `90` | Surface/cave bulb flower lit phase |
| Light & Fuel | `FLOWER_CAVE_WITHERED_LIGHT_TIME` | `20` | Withered bulb flower lit phase |
| Light & Fuel | `FLOWER_CAVE_RECHARGE_TIME` | `110` | Closed recharge duration |
| Light & Fuel | `FLOWER_CAVE_REGROW_TIME` | `1440` | Picked lightbulb regrow (`3 * TOTAL_DAY_TIME`) |
| Light & Fuel | `FLOWER_CAVE_REGROWTH_TIME` | `2400` | Destroyed plant regrowth |
| Light & Fuel | `WORMLIGHT_DURATION` | `240` | Glow berry buff duration |
| Light & Fuel | `WORMLIGHT_RADIUS` | `3` | Glow berry light radius |
| Light & Fuel | `CAVE_LIGHT_WAKE_TIME` | `4.0` | Natural sinkhole light wake delay |
| Sanity | `SANITY_NIGHT_DARK` | `-0.8333333333333334` | `-50 / 60` sanity/s in darkness |
| Sanity | `SANITY_NIGHT_LIGHT` | `-0.08333333333333333` | `-5 / 60` sanity/s near light |
| Sanity | `SANITY_NIGHT_MID` | `-0.08333333333333333` | Dusk/cave-light baseline |
| Sanity | `SANITY_BECOME_SANE_THRESH` | `0.175` | Shadow hysteresis exit |
| Sanity | `SANITY_BECOME_INSANE_THRESH` | `0.15` | Shadow hysteresis enter |
| Environment | `CAVES_TEMP_MULT` | `0.6` | Ambient temp scaling in caves |
| Environment | `CAVES_TEMP_LOCUS` | `0` | Ambient temp pivot (°C) |
| Environment | `CAVES_MOISTURE_MULT` | `3` | Cave moisture rate multiplier |
| Earthquake | `CAVEIN_BOULDER_MINE` | `3` | Pickaxe hits for cave-in boulder |
| Earthquake | `QUAKE_BLOCKER_RANGE` | `40` | Structural quake blocker radius |
| Earthquake | `QUAKE_FREQUENCY_MULTIPLIER` | `1` | Default frequency multiplier |
| Earthquake | `ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN` | `50` | Quake structural damage reference |
| Earthquake | `ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK` | `3` | Bridge break delay reference |
| Bat | `BAT_HEALTH` | `50` | Bat HP |
| Bat | `BAT_DAMAGE` | `20` | Bat melee damage |
| Bat | `BAT_ATTACK_PERIOD` | `1` | Bat attack interval (s) |
| Bat | `BAT_ATTACK_DIST` | `1.5` | Bat attack initiation range |
| Bat | `BAT_HIT_DIST` | `1` | Bat hit check distance |
| Bat | `BAT_TARGET_DIST` | `8` | Bat aggro range |
| Bat | `BAT_WALK_SPEED` | `8` | Bat fly/chase speed |
| Bat | `BAT_ESCAPE_RADIUS` | `40` | Despawn/escape radius |
| Bat | `BAT_ESCAPE_TIME` | `60` | Escape timer (s) |
| Bat Spawn | `CAVE_ENTRANCE_BATS_MAX_CHILDREN` | `6` | Sinkhole bat pool cap |
| Bat Spawn | `CAVE_ENTRANCE_BATS_REGEN_PERIOD` | `60` | Sinkhole bat regen (s) |
| Bat Spawn | `CAVE_ENTRANCE_BATS_SPAWN_PERIOD` | `1` | Sinkhole release cadence (s) |
| Bat Spawn | `BATCAVE_MAX_CHILDREN` | `4` | Batcave pool cap |
| Bat Spawn | `BATCAVE_REGEN_PERIOD` | `120` | Batcave regen (s) |
| Bat Spawn | `BATCAVE_SPAWN_PERIOD` | `20` | Batcave release cadence (s) |
| Depths Worm | `WORM_HEALTH` | `900` | Depths worm HP |
| Depths Worm | `WORM_DAMAGE` | `75` | Depths worm bite damage |
| Depths Worm | `WORM_ATTACK_PERIOD` | `4` | Worm attack interval (s) |
| Depths Worm | `WORM_ATTACK_DIST` | `3` | Worm bite range |
| Depths Worm | `WORM_TARGET_DIST` | `20` | Worm aggro range |
| Depths Worm | `WORM_CHASE_TIME` | `20` | Max chase duration (s) |
| Depths Worm | `WORM_CHASE_DIST` | `50` | Leash/chase radius |
| Depths Worm | `WORM_WANDER_DIST` | `30` | Patrol radius |
| Depths Worm | `WORM_LURE_TIME` | `30` | Lure display duration (s) |
| Depths Worm | `WORM_LURE_VARIANCE` | `10` | Lure timer variance (s) |
| Depths Worm | `WORM_LURE_COOLDOWN` | `30` | Cooldown between lures (s) |
| Depths Worm | `WORM_FOOD_DIST` | `15` | Bait attract radius |
| Depths Worm | `WORM_EATING_COOLDOWN` | `30` | Post-eat cooldown (s) |
| Splumonkey | `MONKEY_HEALTH` | `125` | Cave monkey HP |
| Splumonkey | `MONKEY_MELEE_DAMAGE` | `20` | Cave monkey melee damage |
| Splumonkey | `MONKEY_MELEE_RANGE` | `3` | Melee range |
| Splumonkey | `MONKEY_ATTACK_PERIOD` | `2` | Attack period (s) |
| Splumonkey | `MONKEY_MOVE_SPEED` | `7` | Movement speed |
| Splumonkey | `MONKEY_RANGED_DAMAGE` | `0` | Poop fling damage (aggro/sanity) |
| Splumonkey | `MONKEY_RANGED_RANGE` | `17` | Poop fling range |
| Bunnyman | `BUNNYMAN_HEALTH` | `200` | Bunnyman HP (meat-hostile) |
| Bunnyman | `BUNNYMAN_DAMAGE` | `40` | Bunnyman damage |
| Bunnyman | `BUNNYMAN_ATTACK_PERIOD` | `2` | Bunnyman attack interval (s) |
| Bunnyman | `BUNNYMAN_WALK_SPEED` | `3` | Walk speed |
| Bunnyman | `BUNNYMAN_RUN_SPEED` | `6` | Run speed |
| Bunnyman | `BUNNYMAN_SEE_MEAT_DIST` | `8` | Meat-carrier aggro distance |
| Cave Flora/Time | `CAVE_BANANA_GROW_TIME` | `1920` | Banana regrowth |
| Cave Flora/Time | `CAVE_BANANA_TREE_REGROWTH_TIME` | `2400` | Banana tree regrowth |
| Cave Bonus Mobs | `SLURTLE_HEALTH` / `SLURTLE_DAMAGE` / `SLURTLE_SHELL_ABSORB` | `1200` / `25` / `0.95` | Reference if enabled |
| Cave Bonus Mobs | `SPIDER_HIDER_HEALTH` / `SPIDER_SPITTER_HEALTH` | `225.0` / `350` | Reference if enabled |

> **Honest Oracle Absence Note**: The following names do **not** exist as standalone keys in `.cache/dst_oracle/tuning_evaluated.json` (their logic lives outside `TUNING` in prefab/component scripts such as `quaker.lua`): `LIGHTBULB_LIGHTTIME`, `PERISH_CAVE_LIGHT_MULT`, `QUAKING_COOLDOWN`, `QUAKING_TIME`, `QUAKE_DURATION`, `WORM_WALK_SPEED`, `MONKEY_WALK_SPEED`, `MONKEY_RUN_SPEED`. OpenDST MUST **never** fabricate fake oracle entries for them; engine-side defaults for quake cadence, worm locomotion speed, and lightbulb fuel value must be labeled `engine_default` (non-oracle) and kept separate from `v09_tuning_entries()`.

### Official Cave `GROUND` Tile IDs (`.cache/dst_oracle/world_tiles.json`)

- Core cave terrain: `CAVE=13`, `FUNGUS=14`, `SINKHOLE=15`, `UNDERROCK=16`, `MUD=17`, `BRICK=18`, `BRICK_GLOW=19`, `TILES=20`, `TILES_GLOW=21`, `TRIM=22`, `TRIM_GLOW=23`, `FUNGUSRED=24`, `FUNGUSGREEN=25`, `FUNGUSMOON=46`.
- Noise/Wall variants: `FUNGUSMOON_NOISE=120`, `CAVE_NOISE=126`, `FUNGUS_NOISE=127`, `WALL_ROCKY=151`, `WALL_CAVE=154`, `WALL_FUNGUS=155`, `WALL_SINKHOLE=156`, `WALL_MUD=157`.

---

## 2. Live Dual-Shard Architecture (`Master` <-> `Caves`)

### 2.1 Process Topology & CLI

Support **both** in-process deterministic testing (via existing `ShardManager` in `crates/opendst-sim/src/shard.rs`) AND **real dual-process live UDP shards** in `crates/opendst-server`:

- **Forest (`Master`) Shard**:
  ```text
  opendst-server --serve 127.0.0.1:<master_port> \
    --shard-role master --shard-id 0 \
    --shard-ipc 127.0.0.1:<ipc_port> --peer-shard 127.0.0.1:<caves_port> \
    --scenario v09_caves_master --save-dir <dir>/master --time-scale 8.0 --seed 1337 --json
  ```
- **Caves (`Caves`) Shard**:
  ```text
  opendst-server --serve 127.0.0.1:<caves_port> \
    --shard-role caves --shard-id 1 \
    --shard-ipc 127.0.0.1:<ipc_port> --peer-shard 127.0.0.1:<master_port> \
    --scenario v09_caves_under --save-dir <dir>/caves --time-scale 8.0 --seed 1337 --json
  ```
- Cold restart adds `--resume-day1` (or alias `--resume-shard`) on both shards pointing to the same `<dir>/master` and `<dir>/caves`.
- Optional `--shard-token <hex>` authenticates loopback/LAN shard IPC frames; when omitted in local single-host mode, generate an ephemeral per-launch token or restrict IPC bind strictly to `127.0.0.1`.

### 2.2 Portal Linking (`cave_entrance` <-> `cave_exit`)

- `Master` scenario `v09_caves_master` spawns a Day-1 clearing with `cave_entrance` (sinkhole, `portal_id=1` -> target `shard_id=1, portal_id=101`) plus baseline tools/resources (`sapling`, `grass`, `flint`, `rocks`, `goldnugget`, `evergreen`, `berrybush`, `rope` materials, optional pre-placed `researchlab`).
- `Caves` scenario `v09_caves_under` spawns a deterministic cave clearing with `cave_exit` (rope exit, `portal_id=101` -> target `shard_id=0, portal_id=1`), `CAVE`/`FUNGUS`/`SINKHOLE`/`UNDERROCK`/`MUD` tiles, `flower_cave` clusters yielding `lightbulb`, `rock_flintless`/`stalagmite` boulders, `batcave` spawning `bat`, optional `worm` patrol further out, and optional `monkeybarrel`/`splumonkey`.
- Interaction: `SmartAction` (or dedicated `NetCommandKind::UsePortal`) within `2.5` units of an open portal initiates atomic migration.

### 2.3 Two-Phase Atomic Player Transfer & Zero-Duplication Invariant

**Hard Invariants (must hold on every tick and across crashes):**
1. **Single-Home Mutual Exclusion**: Any `player_id` is `Active` on **at most 1 shard** at any tick (`max_simultaneous_shards_for_player == 1`).
2. **Zero Item Duplication / Loss**: Across any migration `Master -> Caves` or `Caves -> Master`, every inventory/backpack/equipped item preserves its exact `item_kind`, `count`, `durability_uses`, `freshness_permille`, and monotonic `item_uid: u64`. No item may exist on both shards simultaneously or disappear silently.
   - Ledger invariant: `pre_count + acquired_count - consumed_count == post_count` per item kind, `duplicate_item_uids == 0`.
3. **Monotonic Migration Epoch**: Each player carries `migration_epoch: u64` (starts at `0`, increments by `+1` on every committed transfer). Stale packets/transfers with `epoch < current_epoch` are rejected idempotently.

**State Machine (WAL-backed, deterministic):**
```text
Source Shard                           Target Shard                     Client
  1. Lock player (Active -> PendingOut)
     Assign transfer_id, epoch += 1
     Persist WAL PendingOut entry
     Build full ShardPlayerPayload
  2. ---- IPC TransferPrepare(payload) --->
                                       3. Check epoch > last_seen_epoch
                                          Verify item_ledger_digest
                                          Check spawn slot free near target portal
                                          Persist WAL InFlight entry
                                          Insert player (Staging)
     <--- IPC TransferPrepared(ok) -------
  4. Persist WAL CommittedOut
     Remove player entity from source
     Emit ShardRedirect packet to client
     (target_addr, target_shard_id,
      transfer_id, one_time_ticket, epoch)
                                                                     5. Open UDP to target
                                                                        Send ClientShardJoin
                                       6. Validate ticket + epoch
                                          Promote Staging -> Active
                                          Persist WAL CommittedIn
                                          Send ServerWelcome + HUD + AOI
                                          Send IPC TransferCommitAck ->
  7. Clear PendingOut WAL record
     Mark player MigratedOut(target_shard)
```

**Failure & Crash Recovery:**
- If `TransferPrepare` times out or returns `err`: Source shard marks WAL `RolledBack`, restores player `Staging/PendingOut -> Active` in place at portal with **zero item loss**, and informs client.
- If **either** shard crashes mid-transfer and cold-restarts from disk:
  - Any `PendingOut` without matching `CommittedIn` on target rolls back cleanly to `Active` on source.
  - Any `Staging` on target without `CommittedOut` on source is purged on boot.
  - Both shards refuse to emit duplicate player spawns for the same `transfer_id` / `epoch`.

### 2.4 Full Migrated Player Payload (`ShardPlayerPayload`)

Serialized with canonical little-endian binary framing + CRC32/SHA-256 digest (`item_ledger_digest`):
- Identity: `player_id: u64`, `transfer_id: u64`, `migration_epoch: u64`, `source_shard: u16`, `target_shard: u16`, `target_portal_id: u32`, `one_time_ticket: u64`.
- Vitals & Climate: `hp`, `hunger`, `sanity`, `temperature`, `wetness`, `charlie_hits: u16`, `kills: u16`, `day: u32`, `phase_time: f32`.
- Tech & Progression: `tech_tier: u8`, `prototyped_mask: u32`.
- Equipment: `hands_item/uses`, `head_item/uses`, `body_item/uses`, `light_fuel_s: f32` (for `lantern` / `minerhat` / `torch`).
- Inventory: all 15 main slots + backpack slots (when equipped), each carrying `(item_kind: u16, count: u16, freshness_permille: u16, durability_uses: u16, item_uid: u64)`.

### 2.5 Protocol Extensions (`crates/opendst-net/src/protocol.rs`)

Preserve `PROTO_MAGIC = b"ODST"`, `PROTO_VERSION = 1`, `PacketKind` `1,2,4..=14` (keeping `3` strictly unassigned and rejected). Add:
- `PacketKind::ShardRedirect = 15` (server -> client: `target_addr`, `target_shard_id`, `transfer_id`, `migration_epoch`, `one_time_ticket`)
- `PacketKind::ClientShardJoin = 16` (client -> target server: `player_id`, `transfer_id`, `migration_epoch`, `one_time_ticket`)
- `PacketKind::ShardTransferAck = 17` (target server -> client confirming active shard ownership + `item_ledger_digest`)
- `NetCommandKind::UsePortal = 10` (player triggers `cave_entrance` / `cave_exit`)
- `PlayerHudSnapshot` appends/extends (backward-compatible framed tail or v0.9 flag): `shard_id: u8`, `shard_kind: u8` (`0=Master, 1=Caves`), `migration_epoch: u32`, `light_fuel_s: f32`, `in_cave_light: bool`, `quake_active: bool`, `item_count_total: u16`, `item_ledger_hash: u32`.

---

## 3. Cave Survival Rules (`crates/opendst-sim/src/caves.rs` + `data.rs`)

### 3.1 Perpetual Darkness, Lightbulbs, Lantern & Miner Hat

- In `ShardKind::Caves`, ambient sunlight is permanently `0` (Phase = perpetual subterranean dark) except within natural sinkhole daylight cones (`cave_exit`, activated after `CAVE_LIGHT_WAKE_TIME = 4.0`s of server boot).
- **Charlie Darkness Rule**: Same as surface — standing outside any light source in caves triggers Charlie darkness attack timer, bypassing armor and incrementing `player.charlie_hits`.
- **Sanity Drain**:
  - Total dark (before Charlie strike): `SANITY_NIGHT_DARK = -0.8333333333333334` sanity/s.
  - Inside lit light source (`lantern`, `minerhat`, `campfire`, `firepit`, `flower_cave`, sinkhole beam): `SANITY_NIGHT_LIGHT = -0.08333333333333333` sanity/s (matching `SANITY_NIGHT_MID`).
- **Light Items & Flora**:
  - `flower_cave` (single/double/triple variants): emits cave light for `FLOWER_CAVE_LIGHT_TIME = 90`s (withered `20`s), recharges `110`s, regrows picked `lightbulb` after `FLOWER_CAVE_REGROW_TIME = 1440`s.
  - `lightbulb`: edible raw (`CALORIES_TINY = 9.375`, `HEALING_TINY = 1`), fuels `lantern` / `minerhat` (engine default refuel fraction documented as non-oracle `18.0%` per bulb, i.e., `0.18 * 468.0 = 84.24s` clamped to `468.0s`).
  - `lantern`: official DST light time `LANTERN_LIGHTTIME = 468.0`s; recipe `2 Lightbulb + 3 Twigs + 2 Rope` (ScienceOne); toggleable on/off or equipped in hands/placed on ground to emit light pool and pause fuel drain when off.
  - `minerhat`: official DST light time `MINERHAT_LIGHTTIME = 468.0`s; head-slot light freeing hands for weapons/pickaxe.
  - `wormlight`: glow berry buff `WORMLIGHT_DURATION = 240`s, radius `WORMLIGHT_RADIUS = 3`.
- **Cave Climate**:
  - Cave ambient temperature scales surface season temp by `CAVES_TEMP_MULT = 0.6` around `CAVES_TEMP_LOCUS = 0`.
  - Cave rain/moisture ticks scale by `CAVES_MOISTURE_MULT = 3` when active.

### 3.2 Deterministic Earthquake & Falling Debris Scheduler

- Driven purely by fixed `dt = 1/30` and seeded world PRNG (zero wall-clock randomness — bit-exact across OS/restarts).
- Oracle-anchored bounds: `QUAKE_FREQUENCY_MULTIPLIER = 1`, `QUAKE_BLOCKER_RANGE = 40`, `CAVEIN_BOULDER_MINE = 3`, `ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN = 50`, `ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK = 3`.
- Engine-defined default scheduler cadence (non-oracle, explicitly marked): warn rumble `6.0`s -> active quake `12.0`s -> calm cooldown `240.0`s (scaled by `1.0 / QUAKE_FREQUENCY_MULTIPLIER`; `v09_caves_under` triggers first deterministic test quake window promptly so live E2E observes real rumble/debris without hours of wait).
- Active quake drops deterministic loot/debris (`rocks`, `flint`, occasional `nitre`/`goldnugget`/`marble`) outside `QUAKE_BLOCKER_RANGE` of anti-quake pillars, with warning shadow indicators before impact.

### 3.3 Cave Creatures (Deterministic Pure-Rust StateGraphs)

- **Bat (`bat`)**: `50 HP`, `20 dmg`, `1.0s` attack period, `1.5` attack dist, `1.0` hit dist, `8.0` target dist, `8.0` walk/fly speed, `40.0` escape radius, `60.0` escape time. Released from `batcave` (cap `4`, regen `120s`, spawn `20s`) and `cave_entrance` (cap `6`, regen `60s`, spawn `1s`). Drops `batwing` / `guano` / `monstermeat`.
- **Depths Worm (`worm`)**: `900 HP`, `75 dmg`, `4.0s` attack period, `3.0` attack dist, `20.0` target dist, `20.0s` chase time, `50.0` chase dist, `30.0` wander dist, lure phase (`WORM_LURE_TIME=30`, `WORM_LURE_VARIANCE=10`, `WORM_LURE_COOLDOWN=30`, `WORM_FOOD_DIST=15`). StateGraph: `Burrowed -> Lure -> EmergeAmbush -> Chase -> AttackWindup -> AttackCooldown -> EatCooldown -> Burrow`.
- **Splumonkey (`monkey`)**: `125 HP`, `20` melee dmg, `3.0` melee range, `2.0s` attack period, `7.0` move speed, `0` ranged dmg, `17.0` ranged range. Basic deterministic behavior: wander near barrel, opportunistically steal dropped ground items, melee/flee on hit.
- **Bunnyman (`bunnyman`)**: `200 HP`, `40 dmg`, `2.0s` attack period, `3.0/6.0` walk/run speed, `8.0` `BUNNYMAN_SEE_MEAT_DIST` (aggros players carrying meat items).

---

## 4. Persistence Schema v7 (`ODSV` version `7`)

- Extends `opendst-persistence` Schema v7 while preserving seamless read compatibility with v1–v6 saves.
- Per-shard atomic directory (`<save-dir>/master/` and `<save-dir>/caves/`), written via `.tmp` + `sync_all` + atomic rename on a bounded background writer so 30 Hz tick never blocks.
- Persists:
  - Shard identity (`shard_id`, `shard_kind`, `portal_links`).
  - Migration WAL entries (`transfer_id`, `player_id`, `migration_epoch`, `state: PendingOut|InFlight|CommittedOut|CommittedIn|RolledBack`, `item_ledger_digest`, `serialized_payload`).
  - Cave environment state (quake scheduler timer/PRNG state, `flower_cave` recharge timers, `batcave` child pool counts, `lantern`/`minerhat` fuel seconds, active `wormlight` duration).
  - Full `item_uid` counter so cold restarts never reuse historical UIDs.

---

## 5. Full-Production-Path Scale & `70,000` `dense_zone` Performance Re-Audit Contract (v0.4 §6/§7)

### 5.1 N5 Baseline (Must Be Preserved for Honest Before/After Delta)

| Environment (Strictly Separated) | Entities | Scenario | N5 Status | Miss (%) | Tick p99 (ms) |
|---|---:|---|---|---:|---:|
| Local Windows (`i7-12700KF` / `RTX 4060`, 12t) | 20,000 | `sparse` / `dense_zone` / `cross_zone_motion` | **PASS** | `0.0` / `0.3333` / `0.0` | `3.045` / `29.176` / `3.843` |
| Local Windows (`i7-12700KF` / `RTX 4060`, 12t) | 70,000 | `sparse` / `cross_zone_motion` | **PASS** | `0.0` / `0.0` | `8.819` / `19.417` |
| Local Windows (`i7-12700KF` / `RTX 4060`, 12t) | 70,000 | `dense_zone` | **FAIL** | `24.3333` | `321.079` |
| Local Windows (`i7-12700KF` / `RTX 4060`, 12t) | 200,000 | `sparse` | **PASS** | `0.0` | `25.221` |
| Local Windows (`i7-12700KF` / `RTX 4060`, 12t) | 200,000 | `dense_zone` / `cross_zone_motion` | **FAIL** | `61.0` / `80.3333` | `2506.944` / `108.261` |
| Cloud Linux (`Xeon @ 2.20GHz`, 2 vCPU, no GPU) | 20,000 | `sparse` / `cross_zone_motion` / `dense_zone` | PASS / FAIL / FAIL | `0.0` / `1.6667` / `100.0` | `7.409` / `31.974` / `666.588` |

### 5.2 Re-Audit Requirements (Zero Synthetic Shortcuts)

1. **Full Production Tick Path**: Benchmark harness (`opendst-bench` / v0.9 mode) MUST execute the **real** gameplay Tick pipeline (`SimEngine` + survival vitals/temperature/wetness + StateGraph AI + `FlatSpatialGrid` rebuild/query + combat/cooking/quake timers + AOI snapshot encoding), **not** an empty motion stub.
2. **Thread Scaling & Determinism**: Re-run `1, 2, 4, 8, 12, 20` threads on local Windows and prove **bit-exact identical `world_digest`** across all thread counts.
3. **Capacity Matrix**: Re-run `20,000`, `70,000`, `200,000` × `{sparse, dense_zone, cross_zone_motion}` against `33.333ms` tick budget (`< 1.0%` deadline miss rate required for PASS). Target: optimize `FlatSpatialGrid` hot-cell contention (Morton/spatial bucketing, bounded neighbor query cap, SoA position/velocity buffers, cache-friendly parallel cell batching) to eliminate the `70,000 dense_zone` bottleneck.
4. **Honest Reporting Rules (v0.4 §6/§7)**:
   - Local Windows (`windows_local`) and zero-GPU Cloud Linux (`linux_headless_cloud`) MUST stay in **strictly separate JSON files and Markdown tables** — never averaged or mixed.
   - Any sustain window shorter than `1800.0s` (30 min) MUST print an explicit `SHORT WINDOW WARNING`.
   - Report exact new `highest_passing_tier` and `first_failing_tier` honestly; never suppress a failing cell.
   - Re-verify cloud zero-GPU static `x86_64-unknown-linux-musl` ELF binary and cross-OS bit-exact `world_digest` parity against Windows.

---

## 6. Vulkan Client & 6-Screenshot Live Dual-Shard E2E Contract

Client drivers in `crates/opendst-client`:
- `--play-v09-shard-e2e --connect 127.0.0.1:<master_port> --screenshots-dir docs/screenshots/v09 --json`
- `--play-v09-reconnect-check --connect 127.0.0.1:<master_port2> --screenshots-dir docs/screenshots/v09 --json`

HUD MUST show `OPENDST V0.9 ENGINE`, active shard badge (`MASTER` / `CAVES`), migration epoch, lantern/light fuel bar, quake rumble indicator, item count + ledger hash, vitals/temp/wetness, `charlie_hits`, and `RECONNECTED` banner on reconnect check.

Six required distinct Vulkan PNG screenshots (stitched into `<= 2 MiB` 3×2 watermarked `docs/screenshots/opendst_v09_preview.png` with top banner `OpenDST v0.9 E2E  |  Round N | YYYY-MM-DD HH:MM`):
1. `01_forest_sinkhole.png` — Forest (`Master`) clearing at `cave_entrance` sinkhole with pre-migration inventory/tools.
2. `02_caves_arrival_dark.png` — Caves (`Caves`) arrival near `cave_exit`, cave `GROUND` tiles rendered, perpetual darkness active.
3. `03_lantern_lightbulbs.png` — Picked `lightbulb` from `flower_cave`, lit `lantern` illumination pool active, reduced cave sanity drain.
4. `04_bat_combat_quake.png` — Live cave `bat` combat & deterministic earthquake debris event active.
5. `05_forest_return_save.png` — Returned through `cave_exit` to `Master`, zero item duplication verified, `RequestSave`/`SaveAck` on both shards.
6. `06_reconnected_dual_shard.png` — Cold-restarted **both** `Master` and `Caves` shards, reconnected with bit-exact `world_digest` parity on both shards.

---

## 7. Mandatory 5-Gate Exit Criteria (Before Checking `[x]` in `docs/ROADMAP.md`)

1. `tools/n0_isolation_audit.py` **5/5 PASS** (Windows PE + Linux `musl` static ELF, zero Lua/Workshop/MIT/Klei).
2. `tools/cargo_run.ps1 test --workspace --release` **exit 0, 0 warnings, 100% PASS** + Linux `x86_64-unknown-linux-musl` build **exit 0**.
3. **33/33+** official Steam DST cave oracle constants matched against `.cache/dst_oracle/tuning_evaluated.json` + cave `GROUND` tile IDs matched against `.cache/dst_oracle/world_tiles.json`.
4. Live dual-shard UDP + Vulkan E2E PASS via `tools/v09_e2e_verify.py` (atomic `Master <-> Caves <-> Master`, zero item duplication, `charlie_hits == 0`, cold restart of **both** shards with bit-exact digests, 6 distinct valid PNGs + `<= 2 MiB` watermarked `docs/screenshots/opendst_v09_preview.png` visually inspected) + full-production-path scale re-audit (N5 baseline delta + cloud Linux parity) + regressions (`v05`/`v06`/`v07`/`v08`).
5. Independent zero-context `reviewer` blind audit **PASS** (0 P0/P1 BLOCKERs) -> check off Stage 5 in `docs/ROADMAP.md`, tag `v0.9-caves-shards-scale`, push `private`, sync `00_Flash_Box/`.
