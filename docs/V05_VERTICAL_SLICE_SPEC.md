# OpenDST v0.5 Playable Day-1 Survival Vertical Slice Specification

- **Baseline Tag**: `v0.4-n5` (`8ba65d7`, pure Rust 9-crate engine, 5/5 zero-Lua isolation PASS)
- **License**: `LicenseRef-Freeware-Non-Commercial` (ZERO MIT, ZERO Lua, ZERO Workshop/Mod hooks, ZERO Klei assets in repo)
- **Asset Strategy**: Official Steam DST sprites/ground textures loaded read-only at runtime via `opendst-vfs`; vanilla TUNING formulas evaluated offline into gitignored `.cache/dst_oracle/` via upgraded `tools/offline_dst_extractor.py`.

---

## 1. Objective (Real Playable Loop — No Fake Shortcuts)

Connect `opendst-client` (Vulkan) and `opendst-server` (authoritative 30 Hz Rust server) over **real UDP networking** (plus one-command `--host-play` loopback) to deliver a **genuinely playable Day-1 Don't Starve Together survival loop** that a human player can launch and play with keyboard/mouse, AND an automated real-client/real-server E2E playthrough harness can verify end-to-end.

---

## 2. Functional Scope & Vanilla-Aligned Rules

### 2.1 World & Interactables (`--scenario day1_survival`)
- Deterministic playable forest clearing populated around spawn with official-named prefabs:
  - `wilson` (player entity), `sapling` (pickable -> `twigs`), `grass` (pickable -> `cutgrass`), `flint` (pickup -> `flint`), `berrybush` (pickable -> `berries`), `evergreen` (workable small/normal/tall -> `5/10/15` chops with `axe` -> drops `log` + `pinecone`), `campfire` (placed by player, burns fuel & emits dynamic point light).

### 2.2 Vitals, Clock & Charlie Darkness (Oracle-Verified Constants)
- `WILSON_HEALTH = 150.0`, `WILSON_HUNGER = 150.0`, `WILSON_SANITY = 200.0`, `WILSON_RUN_SPEED = 6.0`
- `TOTAL_DAY_TIME = 480.0 s` (`SEG_TIME = 30.0 s`; Autumn default Day `10` segs = `300 s`, Dusk `4` segs = `120 s`, Night `2` segs = `60 s`; optional `--time-scale` for deterministic test acceleration)
- Hunger drain: `75.0 / 480.0 = 0.15625 / s`; starvation (`hunger == 0`) drains `150.0 / 120.0 = 1.25 hp / s` (`STARVE_KILL_TIME = 120`)
- Sanity drain: Dusk/Night in light `SANITY_NIGHT_MID = -5.0 / min` (`-0.08333 / s`), pitch dark `SANITY_NIGHT_DARK = -50.0 / min` (`-0.83333 / s`); Night darkness outside light radius triggers Charlie warning + darkness attack (`100.0 dmg` after grace timer); standing inside lit `campfire` light radius protects completely from Charlie.

### 2.3 Inventory, Equipment, Crafting & Actions
- **Inventory**: 15 backpack slots (stackable up to vanilla stack sizes: `twigs=40`, `cutgrass=40`, `flint=40`, `log=20`, `berries=40`, `pinecone=40`) + 1 `hands` equipment slot (`axe`, `AXE_USES = 100`).
- **Recipes**:
  - `axe`: `1 twigs + 1 flint` (auto-equips to hands if empty; verifies backpack capacity before deducting ingredients if hands occupied)
  - `campfire`: `3 cutgrass + 2 log` (spawns lit `campfire` in front of player with `CAMPFIRE_FUEL_START = 135.0`, `CAMPFIRE_FUEL_MAX = 270.0` & live point light)
- **Actions**:
  - `WASD`: camera-relative authoritative movement at `WILSON_RUN_SPEED`
  - `Space`: context-sensitive smart action (pick `sapling`/`grass`/`berrybush`, pickup ground `flint`/`log`/`berries`, chop `evergreen` if `axe` equipped, or add fuel to nearby `campfire`)
  - `1–9`: use/equip hotbar slot (equip `axe`, eat raw `berries` `CALORIES_TINY = +9.375` hunger, or fuel nearby campfire)
  - `Z` / `X` (and on-screen craft hints): craft `axe` / `campfire`
  - `Q` / `E` & scroll wheel: camera rotate/zoom tracking player

### 2.4 Authoritative Live Server & Protocol (`opendst-net` + `opendst-server` + `opendst-persistence`)
- Live server mode: `opendst-server --serve 127.0.0.1:PORT --scenario day1_survival [--save-dir DIR] [--time-scale F] [--max-ticks N]`
- Protocol extensions (keeping PacketKind `3` strictly reserved/rejected!):
  - Player gameplay commands (`MoveIntent`, `SmartAction`, `CraftRecipe`, `UseSlot`, `RequestSave`) validated by `InputValidator`
  - Authoritative `PlayerHudSnapshot` packet (HP/Hunger/Sanity, clock day/phase/progress, 15 inventory slots + hands equip + durability, nearby interactable prompt, craftable bitmask, Charlie warning state)
  - Live `AoiEntityDelta` entity sync carrying position, prefab, state/action (`idle`, `run`, `chop`, `depleted`, `lit`), and campfire light intensity
- Persistence Schema v3 (with verified backward compatibility for v1/v2 snapshots): atomically saves & restores player vitals, clock, inventory, equipment, entity resource states, ground drops, and lit campfire fuel on server restart + client reconnect.

### 2.5 Interactive Vulkan Client (`opendst-client`)
- Connects to real UDP server (`--connect 127.0.0.1:PORT`) OR spawns/connects built-in loopback server (`--host-play`, default playable mode!).
- Renders real official Steam DST sprites/ground via `opendst-vfs`, dynamic campfire point light + Day/Dusk/Night lighting, player-follow camera, and interactive on-screen Gameplay HUD (Vitals bars, Clock/Phase, 15-slot Hotbar, Craft panel, `[Space]` Context Prompt).
- Deterministic E2E playthrough mode (`--play-day1-e2e --connect 127.0.0.1:PORT --screenshots-dir DIR --json`) drives the real client over real UDP sockets through the complete Day-1 survival arc and captures 5 real Vulkan screenshots (`01_spawn.png`, `02_axe_crafted.png`, `03_tree_chopped.png`, `04_night_campfire.png`, `05_reconnected.png`) + `<= 2 MiB` stitched preview!

---

## 3. File Boundary

- `crates/opendst-world/**`: gameplay component columns / Day-1 world state data
- `crates/opendst-sim/**`: Day-1 survival rules, vitals, clock, inventory, crafting, workable/pickable, campfire, Charlie darkness, oracle-aligned constants & unit tests
- `crates/opendst-persistence/**`: Schema v3 full Day-1 save/load + v1/v2 backward-compatibility tests
- `crates/opendst-net/**`: `PlayerHudSnapshot` & gameplay command packet codecs + roundtrip/fuzz tests
- `crates/opendst-server/**`: `--serve` real 30 Hz live UDP server loop + graceful save/reload
- `crates/opendst-client/**`: `--connect` / `--host-play` live client loop, gameplay HUD, player camera follow, campfire light, `--play-day1-e2e` real playthrough driver
- `tools/offline_dst_extractor.py`: upgrade to safely evaluate arithmetic TUNING expressions into `.cache/dst_oracle/`
- `tools/v05_e2e_verify.py`: automated real server + real Vulkan client E2E verification, restart/reconnect parity check, oracle TUNING parity check, and `<= 2 MiB` 5-frame contact sheet generator

---

## 4. Mandatory Acceptance Gates (Zero-Context Blind Review + Real Execution)

1. **Zero-Context Blind Review (Fresh Independent Reviewer)**:
   - Newly spawned reviewer with ZERO prior design chat context inspects ONLY `git diff v0.4-n5..HEAD`, this spec, and repo files; hunts real bugs, desyncs, silent failures, fake shortcuts, and isolation violations; all blockers (`>=80` confidence) fixed before sign-off.
2. **Real Execution & Visual Proof**:
   - `cargo test --workspace --release` (`0` warnings, `0` failures, including oracle TUNING parity & Day-1 survival tests)
   - `tools/n0_isolation_audit.py` **5/5 PASS** (zero Lua/Workshop/MIT/Klei, Windows PE + Linux musl static ELF clean)
   - `tools/v05_e2e_verify.py` live UDP `opendst-server` + live Vulkan `opendst-client` playthrough PASS across spawn -> gather -> craft Axe -> chop Evergreen -> craft/light Campfire -> survive Night/Charlie -> save + cold server restart + reconnect state parity
   - Main agent directly visually inspects the 5-frame stitched Vulkan gameplay preview (`<= 2 MiB`) via `read_file`
3. **Honest Parity Ledger**:
   - Mark ONLY verified Day-1 sub-rules as `已测(Day-1子集)` against `.cache/dst_oracle/`; keep combat, cooking, seasons, farming, bosses, caves gameplay, etc. explicitly marked `未测`.
