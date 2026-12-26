# OpenDST v0.8 Specification — Hound Raids, Seasonal Giant Bosses & Real Multi-Client Co-op

- **Baseline**: Stage 3 (`v0.7-worldgen-seasons`) + `docs/ROADMAP.md` (Stage 4 `v0.8-bosses-raids-multiplayer`)
- **License**: `LicenseRef-Freeware-Non-Commercial` (ZERO MIT, ZERO Lua/LuaJIT, ZERO Workshop/Mod hooks, ZERO Klei assets in repo)
- **Strict Backward Compatibility**: All v0.5 (`--scenario day1_survival`), v0.6 (`--scenario v06_survival`), and v0.7 (`--scenario v07_world`) scenarios, E2E verifiers, and Schema v1–v5 persistence tests MUST continue to pass without weakening any assertion.

---

## 1. Pure-Rust Data-Driven Stage 4 Registry (`crates/opendst-sim/src/data.rs`)

Expose `v08_tuning_entries() -> Vec<(&'static str, f64)>` exporting **55 official Steam DST Stage 4 constants**, every single one verified verbatim against `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`):

### 1.1 Deerclops (`deerclops`) — 9 Oracle Constants
| Constant | Official DST Value | Notes |
|---|---:|---|
| `DEERCLOPS_HEALTH` | `4000.0` | Boss max HP |
| `DEERCLOPS_DAMAGE` | `150.0` | Base dmg vs structures/mobs |
| `DEERCLOPS_DAMAGE_PLAYER_PERCENT` | `0.5` | Effective dmg vs players (`75.0`) |
| `DEERCLOPS_ATTACK_PERIOD` | `4.0` | Base swing interval (s) |
| `DEERCLOPS_ATTACK_RANGE` | `8.0` | Swing trigger distance |
| `DEERCLOPS_AOE_RANGE` | `12.0` | Sector ice slam radius |
| `DEERCLOPS_AOE_SCALE` | `0.8` | Outer AoE scaling multiplier |
| `DEERCLOPS_ATTACKS_PER_SEASON` | `4.0` | Seasonal attack budget |
| `DEERCLOPS_LOSE_TARGET_PERIOD` | `60.0` | De-aggro timeout (s) |

### 1.2 Bearger (`bearger`) — 15 Oracle Constants
| Constant | Official DST Value | Notes |
|---|---:|---|
| `BEARGER_HEALTH` | `6000.0` | Boss max HP |
| `BEARGER_DAMAGE` | `175.0` | Base dmg (slam/swipe) |
| `BEARGER_ATTACK_PERIOD` | `3.0` | Base attack interval (s) |
| `BEARGER_ATTACK_RANGE` | `5.0` | Attack trigger distance |
| `BEARGER_MELEE_RANGE` | `6.0` | Melee reach |
| `BEARGER_CALM_WALK_SPEED` | `3.0` | Foraging walk speed |
| `BEARGER_ANGRY_WALK_SPEED` | `6.0` | Disgruntled pursuit speed |
| `BEARGER_RUN_SPEED` | `10.0` | Charge/chase sprint speed |
| `BEARGER_NORMAL_GROUNDPOUND_COOLDOWN` | `10.0` | Groundpound cooldown (s) |
| `BEARGER_YAWN_COOLDOWN` | `14.0` | Yawn AoE cooldown (s) |
| `BEARGER_YAWN_RANGE` | `25.0` | Yawn sleep radius |
| `BEARGER_YAWN_SLEEPTIME` | `10.0` | Sleep duration (s) |
| `BEARGER_STOLEN_TARGETS_FOR_AGRO` | `3.0` | Stolen/eaten targets to aggro |
| `BEARGER_DISGRUNTLE_TIME` | `30.0` | Disgruntled timer (s) |
| `BEARGER_MAX_CHASE_TIME` | `9.5` | Max chase window before re-eval (s) |

### 1.3 Hound Waves (`hound`, `firehound`, `icehound`) — 13 Oracle Constants
| Constant | Official DST Value | Notes |
|---|---:|---|
| `HOUND_HEALTH` | `150.0` | Standard hound HP |
| `HOUND_DAMAGE` | `20.0` | Standard hound bite dmg |
| `HOUND_ATTACK_PERIOD` | `2.0` | Standard attack period (s) |
| `HOUND_SPEED` | `10.0` | Standard chase speed |
| `HOUND_TARGET_DIST` | `20.0` | Aggro scan distance |
| `FIREHOUND_HEALTH` | `100.0` | Summer/Autumn variant HP |
| `FIREHOUND_DAMAGE` | `30.0` | Firehound bite dmg |
| `FIREHOUND_ATTACK_PERIOD` | `2.0` | Firehound attack period (s) |
| `FIREHOUND_SPEED` | `10.0` | Firehound chase speed |
| `ICEHOUND_HEALTH` | `100.0` | Winter/Spring variant HP |
| `ICEHOUND_DAMAGE` | `30.0` | Icehound bite dmg |
| `ICEHOUND_ATTACK_PERIOD` | `2.0` | Icehound attack period (s) |
| `ICEHOUND_SPEED` | `10.0` | Icehound chase speed |

### 1.4 Revival, Ghost & Penalty — 10 Oracle Constants
| Constant | Official DST Value | Notes |
|---|---:|---|
| `REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY` | `1.0` | Effigy-scaled penalty multiplier |
| `REVIVE_HEALTH_PENALTY` | `0.25` | Fractional max-HP penalty |
| `REVIVE_CORPSE_ACTION_TIME` | `6.0` | Revive channel duration (s) |
| `REVIVE_OTHER_SANITY_BONUS` | `80.0` | Sanity granted to reviver |
| `REVIVE_SHADOW_SANITY_PENALTY` | `-40.0` | Shadow/stone sanity delta |
| `EFFIGY_HEALTH_PENALTY` | `40.0` | Flat max-HP penalty per effigy |
| `RESURRECT_HEALTH` | `50.0` | Health restored upon revival |
| `HEART_HEALTH_PENALTY` | `0.125` | Telltale Heart max-HP penalty |
| `MAXIMUM_HEALTH_PENALTY` | `0.75` | Max cumulative HP penalty fraction |
| `MAXIMUM_SANITY_PENALTY` | `0.9` | Max cumulative sanity penalty fraction |

### 1.5 Sanity Auras & Freeze Coupling — 8 Oracle Constants
| Constant | Official DST Value | Notes |
|---|---:|---|
| `SANITYAURA_HUGE` | `6.666666666666667` | Boss aura magnitude (`400/min`, applied negative) |
| `SANITYAURA_LARGE` | `1.6666666666666667` | Elevated threat aura (`100/min`) |
| `SANITYAURA_MED` | `0.6666666666666666` | Moderate aura (`40/min`) |
| `SANITY_AURA_SEACH_RANGE` | `20.0` | Exact DST key spelling (note `SEACH`) |
| `SANITY_GHOST_PLAYER_DRAIN` | `-0.05555555555555555` | Per-ghost sanity drain/s |
| `MAX_SANITY_GHOST_PLAYER_DRAIN_MULT` | `3.0` | Cap on stacked ghost drains |
| `PLAYER_FREEZE_WEAR_OFF_TIME` | `3.0` | Ice freeze thaw duration (s) |
| `FREEZING_KILL_TIME` | `120.0` | Sustained freezing kill timer (s) |

> **Oracle honesty note**: `.cache/dst_oracle/tuning_evaluated.json` does **not** define `DEERCLOPS_SANITYAURA`, `HOUND_WAVE_*`, or `TELLTALEHEART_*` keys; official DST applies `-SANITYAURA_HUGE` for giant boss sanity drain, uses prefab name `reviver` for Telltale Heart (`HEART_HEALTH_PENALTY = 0.125`), and keeps wave interval math inside `hounded.lua`. All 10 Stage 4 prefabs (`deerclops`, `deerclops_eyeball`, `bearger`, `bearger_fur`, `hound`, `firehound`, `icehound`, `houndstooth`, `reviver`, `resurrectionstone`, `treasurechest`) are verified present in `.cache/dst_oracle/prefab_catalog.json`.

### 1.6 `ItemKind` Extensions (preserving all v0.5–v0.7 codes)
Append after Stage 3 item codes without renumbering existing entries:
- `Houndstooth`, `DeerclopsEyeball`, `BeargerFur`, `Reviver` (Telltale Heart, DST prefab `reviver`), `RedGem`, `BlueGem`.
- Craft recipe `Reviver` (`TechTier::None`): `3 SpiderGland` (Wait: official DST is `1 SpiderGland + 3 CutGrass + 40 HP self-cost`; in OpenDST v0.8 apply exact `1 SpiderGland + 3 CutGrass` + `40.0` self HP cost when living player has `> 40` HP).

---

## 2. Periodic Hound Wave Scheduler (`crates/opendst-sim/src/raids.rs`)

- Pure-Rust deterministic state machine driven by `dt = 1/30` and seeded world RNG (zero wall-clock timers, 100% OS/restart deterministic).
- States: `Idle` -> `Warning` -> `Spawning` -> `Active` -> `Cooldown`.
- **Day-scaled wave tiers** (OpenDST scheduler table modeling DST `hounded` escalation; explicitly marked as scheduler parameters rather than `tuning_evaluated.json` constants):
  - Days 1–10: `2–3` hounds, `warning_s = 60.0` (accelerated proportionally by `--time-scale`), standard `hound` only.
  - Days 11–25: `3–5` hounds, `warning_s = 45.0`, `1` elemental hound (`icehound` in Winter/Spring, `firehound` in Summer/Autumn).
  - Days 26+: `5–8` hounds, `warning_s = 30.0`, `2+` elemental hounds scaled by player count (`min(n_players, 4)`).
- Spawns occur on a deterministic ring `18.0..24.0` units around the chosen target player (never inside structures or on top of spawn).
- **Special death effects**:
  - `firehound`: emits a short heat burst (warms nearby players; ignites adjacent dry flammables if enabled), drops `1 MonsterMeat + 1 RedGem` (deterministic roll or guaranteed in E2E seed).
  - `icehound`: applies chill burst toward nearby players using `PLAYER_FREEZE_WEAR_OFF_TIME`, drops `1 MonsterMeat + 1 BlueGem`.
  - Standard `hound`: drops `1 MonsterMeat + 1 Houndstooth`.
- Scenario `v08_raid_coop` exposes a deterministic wave trigger schedule so E2E completes a live wave defense promptly while executing the exact same AI, pathing, damage, and loot codepaths.

---

## 3. Seasonal Giant Boss Multi-Phase StateGraphs (`crates/opendst-sim/src/bosses.rs`)

Shared deterministic boss kernel:
- Per-player **threat table** tracking `damage_dealt: f64` and `last_hit_tick: u64` per `player_id`.
- Target switching selects the highest-threat living player within `DEERCLOPS_LOSE_TARGET_PERIOD` / `BEARGER_MAX_CHASE_TIME` (never locks onto a `Ghost` player).
- Emits negative sanity aura (`-SANITYAURA_HUGE` = `-6.666666666666667` / s) to living players within `SANITY_AURA_SEACH_RANGE` (`20.0`), clamped by distance falloff and server-authoritative.
- Physical hits split through player armor (`ArmorWood` 80%, `ArmorGrass` 60%) using the exact v0.6 damage pipeline; structure hits deal full unscaled damage (`DEERCLOPS_DAMAGE` / `BEARGER_DAMAGE`).

### 3.1 Deerclops (`deerclops`)
- **Stats**: `4000.0 HP`, `75.0` player dmg (`150.0 * 0.5`), `150.0` structure dmg, `4.0s` attack period, `8.0` attack range, `12.0` AoE range, `0.8` AoE scale.
- **Phases**:
  1. `Phase1Normal` (`hp_ratio > 0.5`): advances toward target, telegraphs 12-unit sector ice swipe (`windup -> hit -> cooldown`), smashes blocking player structures inside swipe arc.
  2. `Phase2Enraged` (`hp_ratio <= 0.5`): shorter telegraph window (`0.75 * attack_period`), switches aggro aggressively toward top DPS player, applies frost chill stacks culminating in freeze lock decaying over `PLAYER_FREEZE_WEAR_OFF_TIME` (`3.0s`).
  3. `Dead`: clears sanity aura, drops `1 DeerclopsEyeball + 8 Meat` deterministically, records `damage_dealt_by_player` breakdown.

### 3.2 Bearger (`bearger`)
- **Stats**: `6000.0 HP`, `175.0` dmg, `3.0s` attack period, `5.0` attack range (`6.0` melee), `3.0` calm walk / `6.0` angry walk / `10.0` run speed.
- **Phases**:
  1. `Forage`: calm walk (`3.0`), seeks dropped food or unlocked `treasurechest`, sheds `BeargerFur` on deterministic shed interval (`45.0s`, `0.2` multished chance).
  2. `Disgruntled`: entered on `>= 3` stolen/eaten targets (`BEARGER_STOLEN_TARGETS_FOR_AGRO`) or taking player damage; switches to angry walk (`6.0`) / sprint (`10.0`) with `BEARGER_DISGRUNTLE_TIME` (`30.0s`) and `BEARGER_MAX_CHASE_TIME` (`9.5s`).
  3. `GroundpoundCycle`: telegraphed AoE slam (`BEARGER_NORMAL_GROUNDPOUND_COOLDOWN = 10.0s`), damages players/mobs and clears nearby trees/structures.
  4. `YawnCycle`: drowsiness pulse inside `BEARGER_YAWN_RANGE` (`25.0`), puts hit players to sleep/stun for up to `BEARGER_YAWN_SLEEPTIME` (`10.0s`, breakable on damage), `BEARGER_YAWN_COOLDOWN` (`14.0s`).
  5. `Hibernate`: calm sleep state outside combat window.
  6. `Dead`: drops `1 BeargerFur + 8 Meat` deterministically.

---

## 4. Real Multi-Client Co-op Multiplayer, Conflict Arbitration & Revival

### 4.1 2–4 Concurrent Live UDP Clients (`opendst-net`, `opendst-server`)
- Single authoritative 30 Hz world accepts **2–4 concurrent real UDP clients** simultaneously, each bound to a distinct `player_id` and `client_session`.
- Deterministic command ordering per tick: sort incoming validated commands by `(target_tick, player_id, client_seq)`.
- Replicate peer players within AOI: position, facing, animation state (`Idle`/`Move`/`Attack`/`Ghost`/`Reviving`), equipped `hands_item`/`body_item`, and `hp_ratio`.
- Preserve protocol security: `PacketKind 3` remains strictly rejected.

### 4.2 Shared Container / Cookpot Conflict Arbitration (Zero Duplication)
- Every shared `treasurechest` and `cookpot` owns a monotonic `version: u64`.
- All mutations travel as `ContainerOp { container_id, slot, op, expected_version, client_op_id }`.
- Server executes compare-and-swap (CAS) in canonical `(tick, player_id, client_seq)` order:
  - First matching op succeeds, mutates inventory + container atomically, increments `version += 1`, emits updated snapshot to all observers.
  - Concurrent losing op with stale `expected_version` is explicitly rejected with `ContainerConflict { container_id, server_version, reason }` and refreshed authoritative slot state.
- **Hard Conservation Invariant**: Across every tick and reconnect, total item count across `{all player inventories} + {all shared containers} + {ground pickups}` MUST obey `after == before - consumed + crafted_or_dropped`. Zero duplication, zero silent loss.

### 4.3 Ghost State & Revival (`reviver` & `resurrectionstone`)
- When a player's `hp` reaches `0`, they transition to `PlayerLifeState::Ghost`:
  - Emits `SANITY_GHOST_PLAYER_DRAIN` (`-0.0555556/s`) to nearby living players, capped by `MAX_SANITY_GHOST_PLAYER_DRAIN_MULT` (`3.0`).
  - Cannot attack, mine, craft, or withdraw items; can move freely and haunt `resurrectionstone`.
- **Co-op Revival (`reviver` / Telltale Heart)**:
  - Living teammate stands within `3.0` units of ghost player and uses `reviver` (`REVIVE_CORPSE_ACTION_TIME = 6.0s` channel).
  - Target revives at `RESURRECT_HEALTH = 50.0`, receives max-HP penalty (`min(MAXIMUM_HEALTH_PENALTY, penalty + HEART_HEALTH_PENALTY)` or effigy-scaled `REVIVE_HEALTH_PENALTY`), reviver receives `+REVIVE_OTHER_SANITY_BONUS` (`+80.0`, clamped to max sanity).
- **Self Revival (`resurrectionstone` / Touch Stone)**:
  - Ghost haunts an unused `resurrectionstone`, reviving at `RESURRECT_HEALTH = 50.0`, consuming that player's stone use and applying `REVIVE_SHADOW_SANITY_PENALTY` (`-40.0`) sanity delta if enabled.

---

## 5. Persistence Schema v6 (`ODSV` version `6`)

- Atomically persists (via existing `BoundedSurvivalSaveWriter` non-blocking background worker):
  - All player records (up to 4 players: pos, vitals, `life_state`, `health_penalty`, inventory, equipment, `prototyped_mask`, `charlie_hits`, `kills`, `damage_dealt_to_boss`).
  - Hound wave scheduler state (`wave_state`, `wave_index`, `timer_s`, spawned hound entity IDs).
  - Boss StateGraphs (`deerclops`, `bearger`: HP, phase, threat table, AoE/groundpound/yawn/shed cooldowns, killed flag).
  - Shared containers (`treasurechest`, `cookpot`) with monotonic `version` and exact slot contents.
- **Backward Compatibility**: `load_day1_save_verified` continues loading v3/v4/v5 saves seamlessly; v1/v2 `ODSS` unchanged.

---

## 6. `--scenario v08_raid_coop` & 6 Real Vulkan E2E Screenshots

### 6.1 Scenario Setup (`opendst-server --scenario v08_raid_coop`)
- Deterministic clearing hosting 2 concurrent co-op spawns (`P1`, `P2`) near a fortified camp: `firepit`, `researchlab`, `cookpot`, `treasurechest` (pre-stocked with contested `spear`, `armorwood`, `healing`, `reviver` supplies for CAS conflict arbitration), `resurrectionstone`.
- Starts P1 & P2 equipped with basic survival gear, schedules a fast deterministic Hound wave (`hound` + elemental variant), then spawns `deerclops` (and exposes `bearger` stategraph verification hook/encounter report) so both real UDP clients fight cooperatively, trigger a controlled ghost revival, loot `deerclops_eyeball`, atomically save, and cold-restart.

### 6.2 Concurrent Real UDP Drivers (`opendst-client`)
- `--play-v08-coop-p1 --connect 127.0.0.1:<port1> --screenshots-dir <dir> --json`
- `--play-v08-coop-p2 --connect 127.0.0.1:<port1> --screenshots-dir <dir> --json`
  (Both spawned **simultaneously** against the SAME `opendst-server` instance!)
- `--play-v08-reconnect-check --connect 127.0.0.1:<port2> --screenshots-dir <dir> --json`
  (Runs against cold-restarted server #2 with `--resume-day1` on the same `--save-dir`.)

### 6.3 6 Distinct Real Vulkan Screenshots (`docs/screenshots/v08/`)
1. `01_coop_spawn_camp.png` — P1 & P2 both connected and visible in camp beside shared `treasurechest`, `firepit`, and `resurrectionstone`.
2. `02_hound_wave_defense.png` — Active Hound wave (`hound` + elemental `firehound`/`icehound`) warning & co-op combat defense.
3. `03_chest_conflict_sync.png` — Concurrent shared `treasurechest` CAS conflict arbitration & synced non-duplicated inventories.
4. `04_deerclops_coop_raid.png` — Live Deerclops multi-phase boss fight with boss HP bar, AoE ice swipe, sanity aura warning, and both P1 & P2 attacking.
5. `05_revival_and_boss_kill.png` — Ghost revival (`reviver` / `resurrectionstone`) & Deerclops slain loot (`deerclops_eyeball`).
6. `06_reconnected_v08.png` — Cold-restarted server #2 reconnect proving bit-exact `world_digest` & co-op/boss/container parity.

- Watermarked 3x2 contact sheet: `docs/screenshots/opendst_v08_preview.png` (`<= 2 MiB`, top banner `OpenDST v0.8 E2E  |  Round N | YYYY-MM-DD HH:MM`).
- Structured outputs: `docs/bench/v08_e2e.json` and `docs/V08_REPORT.md` (honest parity ledger keeping unbuilt v0.9–v1.0 systems explicitly `未测`).

---

## 7. Mandatory 5-Gate Exit Criteria (Before Checking `[x]` Stage 4 in `docs/ROADMAP.md`)

1. `tools/n0_isolation_audit.py` **5/5 PASS** (Windows PE + Linux `x86_64-unknown-linux-musl` static ELF, zero Lua/Workshop/MIT/Klei).
2. `tools/cargo_run.ps1 test --workspace --release` **exit 0, 0 warnings, 100% PASS** + static Linux `musl` headless server build **exit 0**.
3. **55/55** official Steam DST Stage 4 oracle constants matched in `tools/v08_e2e_verify.py` against `.cache/dst_oracle/tuning_evaluated.json`.
4. Live **multi-client** UDP + Vulkan E2E PASS (`tools/v08_e2e_verify.py`: 1 server + 2 real concurrent clients + cold restart, boss co-op kill, hound wave survived, revival verified, shared-chest CAS conflict with zero duplication, 6 distinct valid PNGs + `<= 2 MiB` preview visually inspected by main agent) + regression pass on `v05`/`v06`/`v07` verifiers.
5. Independent zero-context `reviewer` blind audit **PASS** (0 P0/P1 BLOCKERs) -> check off Stage 4 in `docs/ROADMAP.md`, tag `v0.8-bosses-raids-multiplayer`, push `private`.
