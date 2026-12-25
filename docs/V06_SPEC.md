# OpenDST v0.6 Specification — Data-Driven Registry, Combat, Armor, Mob AI/StateGraph, Tech Station & Crockpot Cooking

- **Baseline**: `v0.5-slice` (`c736df3`) + `docs/ROADMAP.md` (`e676e6e`)
- **License**: `LicenseRef-Freeware-Non-Commercial` (ZERO MIT, ZERO Lua/LuaJIT, ZERO Workshop/Mod hooks, ZERO Klei assets in repo)
- **Strict Backward Compatibility**: All v0.5 `--scenario day1_survival` tests, `v05_e2e_verify.py`, and Schema v1/v2/v3 persistence tests MUST continue to pass without weakening any assertion.

---

## 1. Pure-Rust Data-Driven Registry (`crates/opendst-sim/src/data.rs`)

Expose `v06_tuning_entries() -> Vec<(&'static str, f64)>` (including all 22 v0.5 constants + 46 new v0.6 constants = **68 official Steam DST constants** verified against `.cache/dst_oracle/tuning_evaluated.json`):
- **Combat & Tools**: `UNARMED_DAMAGE=10.0`, `WILSON_ATTACK_PERIOD=0.4`, `SPEAR_DAMAGE=34.0`, `SPEAR_USES=150.0`, `AXE_DAMAGE=27.2`, `AXE_USES=100.0`, `PICKAXE_USES=33.0`, `TORCH_DAMAGE=17.0`, `TORCH_FUEL=75.0`
- **Armor**: `ARMORWOOD=315.0`, `ARMORWOOD_ABSORPTION=0.8`, `ARMORGRASS=157.5`, `ARMORGRASS_ABSORPTION=0.6`
- **Mining**: `ROCKS_MINE=6.0`, `ROCKS_MINE_MED=4.0`, `ROCKS_MINE_LOW=2.0`
- **Mobs**:
  - `SPIDER_HEALTH=100.0`, `SPIDER_DAMAGE=20.0`, `SPIDER_ATTACK_PERIOD=3.0`, `SPIDER_TARGET_DIST=4.0`, `SPIDER_WALK_SPEED=3.0`, `SPIDER_RUN_SPEED=5.0`, `SPIDER_INVESTIGATETARGET_DIST=6.0`, `SPIDERDEN_RELEASE_TIME=5.0`, `SPIDERDEN_REGEN_TIME=90.0`
  - `PIG_HEALTH=250.0`, `PIG_DAMAGE=33.0`, `PIG_ATTACK_PERIOD=3.0`, `PIG_TARGET_DIST=16.0`, `PIG_WALK_SPEED=3.0`, `PIG_RUN_SPEED=5.0`
  - `HOUND_HEALTH=150.0`, `HOUND_DAMAGE=20.0`, `HOUND_ATTACK_PERIOD=2.0`, `HOUND_SPEED=10.0`, `HOUND_TARGET_DIST=20.0`
- **Food, Sanity, Perishables & Cooking**:
  - `HEALING_TINY=1.0`, `HEALING_SMALL=3.0`, `HEALING_MEDSMALL=8.0`, `HEALING_MED=20.0`, `HEALING_MEDLARGE=30.0`, `HEALING_LARGE=40.0`, `HEALING_HUGE=60.0`
  - `CALORIES_TINY=9.375`, `CALORIES_SMALL=12.5`, `CALORIES_MEDSMALL=18.75`, `CALORIES_MED=25.0`, `CALORIES_LARGE=37.5`, `CALORIES_HUGE=75.0`, `CALORIES_SUPERHUGE=150.0`
  - `SANITY_SUPERTINY=1.0`, `SANITY_TINY=5.0`, `SANITY_SMALL=10.0`, `SANITY_MED=15.0`, `SANITY_MEDLARGE=20.0`, `SANITY_LARGE=33.0`, `SANITY_HUGE=50.0`
  - `PERISH_ONE_DAY=480.0`, `PERISH_SUPERFAST=1440.0`, `PERISH_FAST=2880.0`, `PERISH_MED=4800.0`, `PERISH_SLOW=7200.0`, `PERISH_PRESERVED=9600.0`
  - `FIREPIT_FUEL_START=180.0`, `FIREPIT_FUEL_MAX=360.0`, `BASE_COOK_TIME=19.998`
  - `STACK_SIZE_LARGEITEM=10.0`, `STACK_SIZE_MEDITEM=20.0`, `STACK_SIZE_SMALLITEM=40.0`

Typed data definitions in `data.rs`:
- `ItemKind` extensions (preserving codes `0..=7` exactly!):
  `Rocks=8`, `GoldNugget=9`, `Pickaxe=10`, `Torch=11`, `Rope=12`, `Boards=13`, `CutStone=14`, `Spear=15`, `ArmorWood=16`, `ArmorGrass=17`, `Meat=18`, `CookedMeat=19`, `MonsterMeat=20`, `CookedMonsterMeat=21`, `BerriesCooked=22`, `Silk=23`, `SpiderGland=24`, `Charcoal=25`, `Meatballs=26`, `MeatyStew=27`, `Ratatouille=28`, `FistfulOfJam=29`, `MonsterLasagna=30`, `WetGoop=31`, `SpoiledFood=32`.
- `RecipeId` (preserving `Axe=1`, `Campfire=2`!):
  - Tier 0 (`TechTier::None`):
    - `Axe=1`: `1 Twigs + 1 Flint`
    - `Campfire=2`: `3 CutGrass + 2 Log`
    - `Pickaxe=3`: `2 Twigs + 2 Flint`
    - `Torch=4`: `2 CutGrass + 2 Twigs`
    - `ArmorGrass=5`: `10 CutGrass + 2 Twigs`
    - `ResearchLab=6`: `1 GoldNugget + 4 Log + 4 Rocks` (places `researchlab` structure)
    - `Firepit=7`: `2 Log + 12 Rocks` (places permanent `firepit` structure)
  - Tier 1 (`TechTier::ScienceOne` — requires standing within `4.5` units of `researchlab`, OR already prototyped in player's `prototyped_mask`):
    - `Rope=8`: `3 CutGrass`
    - `Boards=9`: `4 Log`
    - `CutStone=10`: `3 Rocks`
    - `Spear=11`: `2 Twigs + 1 Rope + 1 Flint`
    - `ArmorWood=12`: `8 Log + 2 Rope`
    - `Cookpot=13`: `3 CutStone + 6 Charcoal + 6 Twigs` (or allow 3 CutStone + 6 Twigs + 3 Charcoal; wait: official DST recipe is `3 CutStone + 6 Charcoal + 6 Twigs` — we spawn burnt/charcoal piles or charcoal logs in v06_survival so players can craft Cookpot with the EXACT official DST recipe `3 CutStone + 6 Charcoal + 6 Twigs`!)
  - First-time crafting of any Tier-1 recipe while near `researchlab` sets its bit in `prototyped_mask` and grants `+SANITY_MED` (`+15.0`) sanity!

- **Official DST Crockpot Cooking Engine (`evaluate_crockpot([ItemKind; 4]) -> (ItemKind, f32)`)**:
  - Tag values per ingredient:
    - `Meat`/`CookedMeat`: `meat = 1.0`
    - `MonsterMeat`/`CookedMonsterMeat`: `meat = 1.0`, `monster = 1.0`
    - `Berries`/`BerriesCooked`: `fruit = 0.5`
    - `Twigs`: `inedible = 1.0`
  - Priority matching (matching official DST `preparedfoods.lua` rules):
    1. `MonsterLasagna` (prio 10): `monster >= 2.0 && inedible == 0.0` (`-20 HP, +37.5 Hunger, -20 Sanity`, `0.5 * BASE_COOK_TIME`)
    2. `MeatyStew` (prio 0, higher meat req checked before meatballs): `meat >= 3.0 && inedible == 0.0` (`+12 HP, +150 Hunger, +5 Sanity`, `0.75 * BASE_COOK_TIME`)
    3. `Meatballs` (prio -1): `meat > 0.0 && inedible == 0.0` (`+3 HP, +62.5 Hunger, +5 Sanity`, `0.75 * BASE_COOK_TIME`)
    4. `FistfulOfJam` (prio 0): `fruit > 0.0 && meat == 0.0 && veggie == 0.0 && inedible == 0.0` (`+3 HP, +37.5 Hunger, +5 Sanity`, `0.5 * BASE_COOK_TIME`)
    5. `Ratatouille` (prio 0): `veggie > 0.0 && meat == 0.0 && inedible == 0.0` (`+3 HP, +25 Hunger, +5 Sanity`, `0.5 * BASE_COOK_TIME`)
    6. Fallback: `WetGoop` (`0 HP, 0 Hunger, 0 Sanity`, `0.25 * BASE_COOK_TIME`)

---

## 2. Deterministic Mob AI & StateGraph (`crates/opendst-sim/src/ai.rs`)

- Pure-Rust deterministic `StateGraph` (`Idle`, `Wander`, `Chase`, `AttackWindup`, `AttackCooldown`, `HitStun`, `ReturnHome`, `Dead`) driven by fixed `dt = 1/30` and world RNG (no wall-clock timers, 100% deterministic across OS/restarts).
- **Mobs**:
  - `Spider` (`100 HP`, `20 dmg`, `3.0s` attack period, `4.0` target dist, `3.0/5.0` walk/run speed, home `SpiderDen`): aggros players entering `target_dist` (or when attacked); drops `1 MonsterMeat + 1 Silk + 1 SpiderGland` deterministically on death.
  - `Pigman` (`250 HP`, `33 dmg`, `3.0s` attack period, `16.0` target dist if provoked, `3.0/5.0` speed, home `PigHouse`): peaceful unless attacked (retaliates!) or hostile toward nearby `Spider`/`Hound`; returns home at Dusk/Night; drops `1 Meat` on death.
  - `Hound` (`150 HP`, `20 dmg`, `2.0s` attack period, `10.0` speed, `20.0` target dist): hostile pursuit & bite; drops `1 MonsterMeat` on death.

---

## 3. Combat, Armor, Roasting, Perishables & Persistence

- **Player Combat**:
  - `NetCommandKind::AttackNearest` (tag `8`) + `NetCommandKind::AttackEntity` (tag `2`) + `NetCommandKind::CookpotInsert { slot }` (tag `9`).
  - Attack cooldown `WILSON_ATTACK_PERIOD = 0.4s`, melee range `3.0` units.
  - Damage uses equipped `hands_item` (`Spear=34.0`, `Axe=27.2`, `Pickaxe=27.2`, `Torch=17.0`, `None=10.0`); deducts 1 durability use from `hands_uses` (breaks at 0).
  - Incoming mob/combat damage splits through equipped `body_item` (`ArmorWood`: 80% absorbed into `body_uses` out of `315.0`, 20% to player HP; `ArmorGrass`: 60% into `157.5`, 40% to player HP; breaks when `body_uses <= 0`). Charlie darkness bypasses armor (official DST rule!) and increments explicit authoritative `player.charlie_hits: u16`!
- **Campfire / Firepit Roasting & Cookpot**:
  - Using raw roastable food (`Berries`, `Meat`, `MonsterMeat`) while standing near a lit `campfire` or `firepit` roasts 1 unit into its cooked variant (`BerriesCooked`, `CookedMeat`, `CookedMonsterMeat`), or eating if away from fire.
  - `CookpotInsert { slot }` (or using food near an idle `cookpot`) loads 1 ingredient into the nearest `cookpot` (up to 4 slots); when 4 slots are filled, cooking begins automatically for `cook_duration_s` and produces `cook_result` which `SmartAction` harvests into inventory!
- **Perishables**:
  - Inventory slots carry `freshness_permille: u16` (`1000` = 100% fresh for perishable items, `0` = non-perishable); decays deterministically per tick according to item's `perish_time_s` (`PERISH_FAST`/`MED`/`SLOW`), turning into `SpoiledFood` at 0.
- **Persistence Schema v4 (`ODSV` version `4`) + Non-Blocking Save**:
  - Full atomic serialization of `v06_survival` & `day1_survival` worlds (including mobs, AI state, cookpot slots/timers, armor, `prototyped_mask`, `charlie_hits`, slot freshness, structures).
  - Strict backward compatibility: `load_day1_save_verified` continues to load v3 saves seamlessly; v1/v2 `ODSS` tests untouched.
  - Live server offloads survival save writes onto a bounded background worker (`BoundedSurvivalSaveWriter`, capacity 4) so disk `sync_all` never blocks the 30 Hz authoritative UDP tick loop.

---

## 4. Networking & Vulkan Client (`opendst-net`, `opendst-server`, `opendst-client`)

- **`PlayerHudSnapshot` (Protocol v1, PacketKind `13`, PacketKind `3` stays strictly rejected)**:
  - Add authoritative fields: `body_item: u8`, `body_uses: u16`, `tech_tier: u8`, `charlie_hits: u16`, `craftable_mask: u16`, `prototyped_mask: u16`, `cookpot_slots: [u8; 4]`, `cookpot_progress_u8: u8`, `cookpot_result: u8`, `kills: u16` (and preserve clean roundtrip validation tests).
- **`--scenario v06_survival`** in `opendst-server`:
  - Deterministic clearing containing Day-1 resources (`sapling`, `grass`, `flint`, `berrybush`, `evergreen`) PLUS `rock1` (boulders yielding `rocks` + `flint` + `goldnugget`), `charcoal` ground pickups (or burnt stumps), `spiderden` + live `spider`, `pighouse` + live `pigman` (placed safely away from spawn so player chooses when to engage!).
- **Vulkan Client (`opendst-client`)**:
  - Playable controls (`--host-play` / `--connect`): `WASD` camera-relative move, `Space` smart action (pick/mine/chop/harvest cookpot/fuel fire), `F` attack nearest hostile mob, `1–9` use/eat/equip/cookpot-insert hotbar slot, craft keys + HUD recipe indicator, `F5` atomic save.
  - HUD displays `OPENDST V0.6 ENGINE`, Vitals (HP/Hunger/Sanity), Armor badge (`WOOD 80%`), Tech badge (`SCI-1`), Clock/Phase, Kills & Charlie hits, Cookpot 4-slot progress bar when nearby, 15-slot hotbar + hands/body slots, Context prompt.
  - Real-UDP E2E drivers: `--play-v06-e2e` (captures 6 distinct Vulkan PNGs across spawn -> mine+Science Machine -> craft Spear+ArmorWood & fight Spider -> spider slain & loot -> build Cookpot & cook/eat Meatballs -> save) and `--play-v06-reconnect-check` (verifies bit-exact `world_digest` & full v0.6 state parity after cold server restart).

---

## 5. Mandatory Exit Gates (Before Checking `[x]` in `docs/ROADMAP.md`)

1. `tools/n0_isolation_audit.py` **5/5 PASS** (Windows PE + Linux `musl` static ELF, zero Lua/Workshop/MIT/Klei).
2. `tools/cargo_run.ps1 test --workspace --release` **exit 0, 0 warnings, 100% PASS** + Linux `x86_64-unknown-linux-musl` build **exit 0**.
3. **68/68** official Steam DST oracle constants matched in `tools/v06_e2e_verify.py`.
4. Live UDP + Vulkan E2E PASS for **BOTH** `tools/v06_e2e_verify.py` (6 distinct valid PNGs + `<= 2 MiB` watermarked `docs/screenshots/opendst_v06_preview.png` visually inspected by main agent) AND regression `tools/v05_e2e_verify.py`.
5. Independent zero-context `reviewer` blind audit **PASS** (0 P0/P1 BLOCKERs) -> check off Stage 2 in `docs/ROADMAP.md` & `README.md`, tag `v0.6-combat-ai-tech`, push `private`, sync `00_Flash_Box/`.
