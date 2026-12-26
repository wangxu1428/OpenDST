# OpenDST Stage 8 (`v2.0-playable-client-ux`) Specification

> **Goal**: Transform `opendst-client` from a keyboard-shortcut debug-HUD prototype into a genuinely playable, authentic *Don't Starve Together* Vulkan desktop client with full mouse/keyboard controls, interactive menus & crafting sidebar, real multi-layer BILD/ANIM skeletal animation + equipment paperdoll swaps, real Steam DST `.tex` icon atlases & `colour_cubes` lighting + weather particles, and real pure-Rust FSB5 audio decoding & playback — while preserving 100% pure Rust, zero Lua, zero Workshop coupling, and zero audio/GUI dependencies in headless `opendst-server` (`x86_64-unknown-linux-musl`).

## 1. Strict Zero-Conflict Module Architecture (Wave 1 Parallel Tracks)

| Track | Worker / Engine | Branch / Worktree | Owned Files (Exclusive) |
| :--- | :--- | :--- | :--- |
| **8A-Oracle** | `v20-oracle-extractor` (`gemini-helium-high`) | Main repo (`tools/` & gitignored `.cache/`) | `tools/extract_phase2_oracle.py`, `.cache/dst_oracle/{recipes_full,preparedfoods_full,characters_full,bosses_full,inventory_icons,fsb_banks}.json` |
| **8B-Audio** | `v20-fsb5-audio` (`gemini-helium-high`) | `opendst-wt-v20-audio` (`feat/v20-fsb5-audio`) | `crates/opendst-formats/src/fsb5.rs`, `crates/opendst-client/src/audio.rs` |
| **8C-Skeleton** | `v20-skeleton-anim` (`gemini-helium-xhigh`) | `opendst-wt-v20-skeleton` (`feat/v20-skeleton-anim`) | `crates/opendst-client/src/skeleton.rs` (plus read-only / additive helpers in `crates/opendst-formats/src/anim.rs` if strictly needed) |
| **8D-Shaders** | `v20-shader-weather` (`gemini-helium-high`) | `opendst-wt-v20-shaders` (`feat/v20-shader-weather`) | `crates/opendst-client/src/colour_cube.rs`, `crates/opendst-client/src/weather_fx.rs`, `crates/opendst-client/src/terrain_blend.rs` |
| **8E-InputUI** | External Brain `sol` (`dsh-dispatch.mjs`) | `opendst-wt-v20-ui` (`feat/v20-input-ui`) | `crates/opendst-client/src/input.rs`, `crates/opendst-client/src/ui_state.rs`, `crates/opendst-client/src/ui_layout.rs`, `crates/opendst-client/src/atlas_icons.rs` |

## 2. Hard Engineering Contracts

### 2.1 Track 8A — Phase 2 Steam DST Offline Oracle Extractor
- Reads ONLY from local Steam DST (`D:\steam\steamapps\common\Don't Starve Together\data\databundles\scripts.zip`, `data\images\inventoryimages*.xml`, `data\sound\*.fsb`, `data\images\colour_cubes\*.tex`).
- Never copies any Klei binary asset or raw Lua source into tracked git paths; outputs structured JSON metadata strictly under gitignored `.cache/dst_oracle/`.
- Must extract:
  1. `recipes_full.json`: all vanilla crafting recipes (name, ingredients, tech tier, tab/filter, placer, count).
  2. `preparedfoods_full.json`: all 70+ crockpot recipes (name, hunger, health, sanity, perish, cooktime, priority, foodtype, requirements summary).
  3. `characters_full.json`: all playable character vitals & base tuning (`wilson`..`wanda`).
  4. `bosses_full.json`: all seasonal/cave/ocean/endgame bosses (HP, damage, speed, attack period, loot hints).
  5. `inventory_icons.json`: complete `item_name -> (atlas_tex, u0, v0, u1, v1)` mapping from `inventoryimages1/2/3.xml` & `hud.xml`.
  6. `fsb_banks.json`: index of `.fsb` files in `data/sound/`, header format/codec, sample count, sample names.

### 2.2 Track 8B — Pure-Rust FSB5 Decoder (`opendst-formats::fsb5`) & Real Client Audio (`opendst-client::audio`)
- `opendst-formats/src/fsb5.rs`:
  - Pure-Rust FSB5 container parser (`b"FSB5"`, version 0/1, header flags, sample headers with variable metadata chunks: channels/frequency/loop/vorbis-crc32, name table, payload slice extraction).
  - Supports PCM8, PCM16, PCM24, PCM32, PCMFLOAT, IMA-ADPCM decoding directly to normalized `Vec<f32>` / `Vec<i16>` PCM, plus Vorbis sample header/CRC metadata inspection and clean deterministic Ogg/Vorbis header reconstruction or graceful procedural synth fallback for Vorbis samples without adding forbidden C/Lua deps.
  - Unit tests using synthetic in-memory FSB5 byte buffers (zero `.fsb` files in git!) PLUS an optional local-Steam integration test that parses real `data/sound/*.fsb` headers when `VirtualFs::discover()` succeeds.
- `crates/opendst-client/src/audio.rs`:
  - Strictly client-only (zero dependencies added to `opendst-server` or `opendst-sim`, so Linux `x86_64-unknown-linux-musl` remains 100% static & zero `libasound`).
  - Real Windows audio output via `winmm.dll` (`waveOutOpen`, `waveOutPrepareHeader`, `waveOutWrite`, `waveOutClose` via clean FFI with `#[cfg(target_os = "windows")]`) + null headless sink on non-Windows or when `--mute` is enabled!
  - Dedicated background audio mixer thread consuming `opendst_net::AudioEvent` (step, chop, mine, attack, hurt, eat, craft, build, fire_crackle, rain, thunder, boss_roar, portal, UI click) with distance attenuation, polyphony cap (32 voices), master/sfx/ambient volume controls, and telemetry counters (`voices_played`, `fsb_banks_loaded`, `samples_mixed`, `backend_active`).

### 2.3 Track 8C — Real Multi-Layer BILD/ANIM Skeletal Evaluator & Paperdoll (`opendst-client::skeleton`)
- Upgrades rendering from single static pose quads to real Klei `BILD`/`ANIM` skeletal frame evaluation:
  - Evaluates `AnimClip` -> `AnimFrame` -> ordered `AnimElement` layers using exact 2×3 affine matrices `(m_a, m_b, m_c, m_d, m_tx, m_ty)` + symbol/frame lookup into `BuildData`.
  - **Paperdoll Symbol Overrides**: dynamic swap of `swap_object` (axe/pickaxe/spear/torch/hambat/nightsword/lantern), `swap_hat` (winterhat/beefalohat/footballhat/minerhat/eyebrellahat), `swap_body` (armorgrass/armorwood/armormarble/armor_sanity/backpack), `head`/`beard` per character (`wilson`..`wickerbottom`).
  - Supports facing direction (left/right horizontal mirror + 4-way facing bank selection `idle_loop`, `run_loop`, `atk`, `chop`, `pickup`, `sleep_loop` when available) with deterministic frame advancement from server-replicated `EntityAnimState`.
  - Produces sorted `SpriteQuad` batches with per-layer tint/alpha & bounding box for accurate mouse hit-testing!

### 2.4 Track 8D — Official Colour-Cube Grading, Ground Tile Blending & Weather FX
- `crates/opendst-client/src/colour_cube.rs`:
  - Loads official Steam DST `data/images/colour_cubes/*.tex` (32×32×32 LUT packed as 1024×32 KTEX) via `VirtualFs` + `opendst_formats::ktex`, with clean analytical LUT fallback when Steam assets are unavailable.
  - Selects & smoothly blends colour cubes by `(WorldPhase, Season, is_cave, sanity_ratio)` (day/dusk/night/winter/spring/summer/cave/insanity).
  - Provides both a 3D LUT / 2D-strip GPU sampling WGSL helper and CPU LUT evaluator for unit verification.
- `crates/opendst-client/src/weather_fx.rs`:
  - Deterministic GPU billboard particle system for rain streaks (Spring/wetness), drifting snowflakes (Winter), summer heat-shimmer embers, campfire sparks, and hit/chop burst particles.
- `crates/opendst-client/src/terrain_blend.rs`:
  - Multi-layer tile priority ordering & soft edge-blend alpha masks between adjacent turf types (`GROUND::GRASS`, `FOREST`, `SAVANNA`, `ROCKY`, `ROAD`, `OCEAN_*`, `CAVE_*`) matching DST's turf layering rules, eliminating harsh checkerboard tile seams.

### 2.5 Track 8E — Complete Mouse Raycast, Menu State Machine, Clickable Crafting/Inventory & Icon Atlas (`sol`)
- `crates/opendst-client/src/atlas_icons.rs`:
  - Parses Steam DST `data/images/inventoryimages1.xml`, `inventoryimages2.xml`, `inventoryimages3.xml`, `hud.xml` via `VirtualFs` + `opendst_formats::atlas` + `ktex`, mapping every `ItemKind` (0..=79) and `CraftRecipe` (1..=36) to real icon atlas UV rectangles & cached GPU texture slices (with crisp procedural vector fallback if a specific icon isn't found).
- `crates/opendst-client/src/input.rs`:
  - Exact inverse view-projection camera raycast (`screen_px -> ground plane (x, z)`) matching `DstCamera` isometric 3D projection.
  - Screen-space & world-space entity picking (with bounding boxes, priority: hostile mob > interactable station > harvestable/pickup > ground walk target).
  - Complete mouse & keyboard action mapper:
    - Left-click ground -> smooth path/move-to waypoint (`MoveTarget`).
    - Left-click entity -> auto-walk into range & chop/mine/pick/attack/harvest.
    - Right-click entity -> inspect/cook/open container/fuel fire/revive/enter cave.
    - Right-click inventory item -> eat/equip/unequip/drop/transfer to open chest/cookpot.
    - Drag-and-drop between 15 inventory slots, backpack slots, 3 equip slots (hand/body/head), and open chest/icebox/cookpot slots.
    - Building placement ghost mode: selecting a deployable recipe (`campfire`, `firepit`, `researchlab`, `researchlab2`, `researchlab4`, `cookpot`, `treasurechest`, `icebox`, `tent`, `farm_plot`) shows a real-time green/red validity placement ghost under the cursor; left-click deploys, right-click/Esc cancels.
- `crates/opendst-client/src/ui_state.rs` & `crates/opendst-client/src/ui_layout.rs`:
  - Full client screen state machine: `MainMenu`, `CharacterSelect`, `InGame`, `PauseMenu`.
  - Responsive hit-tested UI panels for:
    - **Main Menu**: `HOST & PLAY` (starts local server), `JOIN SERVER` (address input), `SELECT CHARACTER`, `QUIT`.
    - **Character Select**: clickable 6-character cards (`Wilson`, `Willow`, `Wolfgang`, `Wendy`, `WX-78`, `Wickerbottom`) with live stats & perk summary.
    - **In-Game Left Crafting Sidebar**: category tabs (`TOOLS`, `LIGHT`, `SURVIVAL`, `FOOD`, `SCIENCE`, `FIGHT`, `STRUCTURES`, `REFINE`, `MAGIC`), clickable recipe cards with ingredient availability indicators & prototype status.
    - **In-Game Bottom Inventory Bar**: 15 clickable/draggable item slots + 3 equip slots + hover Tooltip (item name, stack count, durability %, freshness %).
    - **In-Game Top-Right Classic Status Badges**: circular Day/Dusk/Night dial + Health/Hunger/Sanity/Temperature/Wetness gauges + Minimap toggle `[M]` + Mute toggle `[V]`.
    - **Container/Cookpot Overlay** when a chest, icebox, or cookpot is opened.

## 3. Wave 2 Integration & Acceptance Gates (v2.0)
1. Merge all 5 Wave 1 branches into `main`, wire into `main.rs`, `renderer.rs`, `scene.rs`, `hud.rs`, `network.rs`, and update window title to `"OpenDST v2.0 — Pure Rust Don't Starve Together"`.
2. Add `tools/v20_e2e_verify.py` & `--play-v20-e2e` live UDP + Vulkan interactive UX verification driving:
   - MainMenu -> CharacterSelect -> live server join -> real mouse raycast ground move -> mouse click harvest & craft via sidebar -> placement ghost deploy -> inventory icon bar & drag-equip -> live skeletal animation multi-frame progression -> colour-cube Dusk/Night/Winter transition + weather particles -> real FSB5 audio bank parse & mixer telemetry (`voices_played > 0`) -> PauseMenu Save -> Cold Restart bit-exact digest!
3. Produce 6-frame `<= 2 MiB` preview [docs/screenshots/opendst_v20_preview.png](screenshots/opendst_v20_preview.png) and inspect directly as main agent.
4. Pass all 5 mandatory gates (`N0 5/5`, `cargo test --workspace --release` 0 warnings + Linux `musl` 0 warnings, Steam Oracle check, `v20` + `v10..v05` regressions, Dual Zero-Context Blind Review `APPROVED`), check off `[x]` in `docs/ROADMAP.md`, tag `v2.0-playable-client-ux`, and push to `private`.
