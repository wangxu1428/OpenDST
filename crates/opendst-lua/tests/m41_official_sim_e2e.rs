// License: LicenseRef-Freeware-Non-Commercial
//! Real end-to-end official Steam DST simulation test (M4.1).
//!
//! Boots unmodified `scripts/main.lua` + `Start()` into a real `worldgen_main.lua`
//! Forest world, spawns Wilson, exercises vanilla crafting (axe) and cooking
//! (cookpot), ticks 1 full DST day (14,400 ticks = 480 s) with zero Lua errors,
//! validates native `FlatSpatialGrid` `FindEntities` parity against brute force,
//! and verifies cold reload via `SaveGame()`.

use std::sync::Arc;

use opendst_lua::{DedicatedServerConfig, OfficialSimHost, WorldGenConfig};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::world::ShardKind;

#[test]
fn m41_official_steam_forest_full_day_craft_cook_save_reload() {
    let Ok(install) = DstInstallation::discover() else {
        eprintln!("SKIP: Steam Don't Starve Together installation not found");
        return;
    };
    let vfs = Arc::new(VirtualFs::open(install).expect("open read-only Steam VFS"));
    let wg_cfg = WorldGenConfig::forest(20261226);
    let srv_cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "M41_E2E_SESSION".to_string(),
        world_save_lua: "m41_e2e_forest.lua".to_string(),
        world_name: "M41-Official-E2E".to_string(),
        seed: 20261226,
    };

    let mut host = OfficialSimHost::boot_from_worldgen(Arc::clone(&vfs), &wg_cfg, &srv_cfg)
        .expect("boot unmodified official scripts/main.lua + Start()");

    let initial = host
        .snapshot_telemetry(0, 0.0, None, 0, 0)
        .expect("initial telemetry");
    assert!(
        initial.num_ents_lua > 5_000,
        "expected Forest NumEnts > 5000, got {}",
        initial.num_ents_lua
    );

    let wilson_guid = host
        .spawn_player("wilson", "KU_M41_WILSON", "Wilson")
        .expect("spawn official Wilson");

    // Record initial hunger/sanity/temp before ticking.
    let (h0, s0, t0): (f64, f64, f64) = host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            return p.components.hunger.current,
                   p.components.sanity.current,
                   p.components.temperature.current
            "#,
        )
        .call(wilson_guid as i64)
        .expect("read initial Wilson stats");

    // Exercise real vanilla crafting: give 1 twigs + 1 flint -> build axe.
    let crafted_axe: bool = host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            assert(p ~= nil and p.components.inventory ~= nil and p.components.builder ~= nil)
            local twigs = SpawnPrefab("twigs")
            local flint = SpawnPrefab("flint")
            assert(twigs ~= nil and flint ~= nil)
            p.components.inventory:GiveItem(twigs)
            p.components.inventory:GiveItem(flint)
            assert(p.components.builder:CanBuild("axe") == true, "Wilson cannot build axe with twigs+flint")
            local ok = p.components.builder:DoBuild("axe")
            assert(ok == true, "DoBuild('axe') failed")
            local eq = p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS)
            return p.components.inventory:Has("axe", 1) == true or (eq ~= nil and eq.prefab == "axe")
            "#,
        )
        .call(wilson_guid as i64)
        .expect("vanilla axe craft");
    assert!(crafted_axe, "expected Wilson inventory to contain crafted axe");
    host.set_crafted_axe(crafted_axe);

    // Exercise real vanilla cooking: spawn cookpot, fill 1 meat + 3 berries, start cooking.
    let pot_guid: u32 = host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            local x, y, z = p.Transform:GetWorldPosition()
            local pot = SpawnPrefab("cookpot")
            assert(pot ~= nil and pot.components.container ~= nil and pot.components.stewer ~= nil)
            pot.Transform:SetPosition(x + 2, 0, z)
            pot.components.container:GiveItem(SpawnPrefab("meat"))
            pot.components.container:GiveItem(SpawnPrefab("berries"))
            pot.components.container:GiveItem(SpawnPrefab("berries"))
            pot.components.container:GiveItem(SpawnPrefab("berries"))
            assert(pot.components.stewer:CanCook() == true, "cookpot CanCook() should be true")
            pot.components.stewer:StartCooking(p)
            return pot.GUID
            "#,
        )
        .call::<i64>(wilson_guid as i64)
        .expect("start cookpot") as u32;

    // Step 1 full DST day = 14,400 ticks (480.0 seconds) with zero Lua errors.
    let mut tel = host
        .step_ticks(14_400, Some(wilson_guid))
        .expect("step 1 full DST day (14400 ticks)");
    let rem_at_14400: f64 = host
        .runtime()
        .lua()
        .load(
            r#"
            return tonumber(TheWorld and TheWorld.state and TheWorld.state.timeinphase) or -1
            "#,
        )
        .eval()
        .expect("read timeinphase at tick 14400");
    println!(
        "M41_AT_14400 cycles={} phase={} phases={:?} timeinphase={:.4} hunger={:.2} sanity={:.2} temp={:.2}",
        tel.world_cycles,
        tel.world_phase,
        tel.phases_observed,
        rem_at_14400,
        tel.player_hunger,
        tel.player_sanity,
        tel.player_temperature
    );
    // Official `clock.lua:323-353` discards sub-tick overshoot at each of the
    // 3 phase boundaries (day->dusk->night->day) using 32-bit `net_float`, so
    // `cycles` rolls over 1..=5 ticks past tick 14,400.
    let mut extra_ticks = 0u64;
    while tel.world_cycles < 1 && extra_ticks < 20 {
        let step = host
            .step_ticks(1, Some(wilson_guid))
            .expect("step phase-boundary tick");
        extra_ticks += 1;
        tel.sim_time_sec = step.sim_time_sec;
        tel.wall_time_ms += step.wall_time_ms;
        tel.world_cycles = step.world_cycles;
        tel.world_phase = step.world_phase;
        tel.phases_observed = step.phases_observed;
        tel.world_season = step.world_season;
        tel.num_ents_lua = step.num_ents_lua;
        tel.live_entities_rust = step.live_entities_rust;
        tel.player_health = step.player_health;
        tel.player_hunger = step.player_hunger;
        tel.player_sanity = step.player_sanity;
        tel.player_temperature = step.player_temperature;
        tel.find_entities_near_player = step.find_entities_near_player;
        tel.sound_events_emitted = step.sound_events_emitted;
        tel.anim_events_dispatched += step.anim_events_dispatched;
        tel.netvar_flushes += step.netvar_flushes;
        tel.ticks_executed = 14_400 + extra_ticks;
    }
    println!("M41_BOUNDARY_EXTRA_TICKS={extra_ticks}");

    // Check cookpot finished cooking during the day.
    let cooked_product: Option<String> = host
        .runtime()
        .lua()
        .load(
            r#"
            local pot_guid = ...
            local pot = Ents[pot_guid]
            if pot ~= nil and pot.components ~= nil and pot.components.stewer ~= nil then
                if pot.components.stewer:IsDone() then
                    return tostring(pot.components.stewer.product or "")
                end
            end
            return nil
            "#,
        )
        .call(pot_guid as i64)
        .expect("check cookpot done");
    let cooked_product = cooked_product.filter(|s| !s.is_empty());
    assert_eq!(
        cooked_product.as_deref(),
        Some("meatballs"),
        "expected cookpot dish 'meatballs' to complete during 480s day, got {cooked_product:?}"
    );
    host.set_cooked_food_prefab(cooked_product.clone());
    tel.cooked_food_prefab = cooked_product;

    // Verify full day-dusk-night cycle progression.
    assert!(
        tel.world_cycles >= 1,
        "expected world_cycles >= 1, got {}",
        tel.world_cycles
    );
    for expected in ["day", "dusk", "night"] {
        assert!(
            tel.phases_observed.iter().any(|p| p == expected),
            "expected phase '{expected}' in {:?}",
            tel.phases_observed
        );
    }

    // Verify Wilson's official Lua components actively simulated.
    assert!(
        (tel.player_hunger - h0).abs() > 1e-3,
        "expected Wilson hunger to tick from {h0}, got {}",
        tel.player_hunger
    );
    assert!(
        tel.player_temperature.is_finite() && (tel.player_temperature - t0).abs() > 1e-4,
        "expected Wilson temperature to evolve from {t0}, got {}",
        tel.player_temperature
    );
    assert!(
        tel.player_sanity.is_finite() && (tel.player_sanity - s0).abs() > 1e-3,
        "expected Wilson sanity to evolve from {s0}, got {}",
        tel.player_sanity
    );

    // Verify native FlatSpatialGrid FindEntities matches brute-force distance scan.
    let (grid_count, brute_count): (usize, usize) = host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            local x, y, z = p.Transform:GetWorldPosition()
            local r = 25
            local r2 = r * r
            local found = TheSim:FindEntities(x, y, z, r)
            local brute = 0
            for _, e in pairs(Ents) do
                if e:IsValid() and e.Transform ~= nil and not e:HasTag("INLIMBO") then
                    local ex, ey, ez = e.Transform:GetWorldPosition()
                    local dx, dy, dz = ex - x, ey - y, ez - z
                    if dx*dx + dy*dy + dz*dz <= r2 then
                        brute = brute + 1
                    end
                end
            end
            return #found, brute
            "#,
        )
        .call(wilson_guid as i64)
        .expect("FindEntities vs brute force");
    assert!(grid_count > 0, "expected nearby entities > 0");
    assert_eq!(
        grid_count, brute_count,
        "FindEntities ({grid_count}) must match brute-force ({brute_count})"
    );

    // Save world via official SaveGame() and cold-reload into a brand new VM.
    let saved_lua = host.save_world_to_string().expect("official SaveGame()");
    assert!(saved_lua.len() > 10_000, "saved world payload too small: {}", saved_lua.len());

    let reload_cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "M41_E2E_SESSION".to_string(),
        world_save_lua: "m41_e2e_reloaded.lua".to_string(),
        world_name: "M41-Official-E2E-Reload".to_string(),
        seed: 20261226,
    };
    let reloaded = OfficialSimHost::boot_from_save_lua(vfs, &saved_lua, &reload_cfg)
        .expect("cold reload from SaveGame() output");
    let reloaded_tel = reloaded
        .snapshot_telemetry(0, 0.0, None, 0, 0)
        .expect("reloaded telemetry");
    assert!(
        reloaded_tel.world_cycles >= 1,
        "expected reloaded world_cycles >= 1, got {}",
        reloaded_tel.world_cycles
    );
    assert!(
        reloaded_tel.num_ents_lua > 5_000,
        "expected reloaded NumEnts > 5000, got {}",
        reloaded_tel.num_ents_lua
    );
    assert_eq!(reloaded_tel.world_season, tel.world_season);
    let reloaded_cookpot_count: usize = reloaded
        .runtime()
        .lua()
        .load(
            r#"
            local n = 0
            for _, e in pairs(Ents) do
                if e ~= nil and e.prefab == "cookpot" and e.components ~= nil and e.components.stewer ~= nil then
                    n = n + 1
                end
            end
            return n
            "#,
        )
        .eval()
        .expect("count persisted cookpot entities");
    assert!(
        reloaded_cookpot_count >= 1,
        "expected persisted cookpot entity with stewer component after cold reload"
    );

    println!(
        "M41_E2E_TELEMETRY={}",
        serde_json::to_string(&tel).expect("json telemetry")
    );
}
