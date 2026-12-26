// License: LicenseRef-Freeware-Non-Commercial
//! Pure-data 30 Hz live render, terrain, lighting, and audio snapshot exporter
//! for bridging `OfficialSimHost` to the M4.2 hybrid renderer.

use serde::{Deserialize, Serialize};

use crate::entity_store::{EntityRecord, EntityStore};

/// Maximum number of nearest entities exported in a single [`HybridSimFrame`].
pub const MAX_SNAPSHOT_ENTITIES: usize = 4096;

/// World terrain snapshot exported once on world attach or reload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HybridWorldTerrain {
    pub width: u32,
    pub height: u32,
    pub tile_scale: f32,
    pub tiles: Vec<u16>,
    pub spawn_xz: [f32; 2],
}

/// Serializable render snapshot for a single live, visible entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HybridEntitySnapshot {
    pub guid: u32,
    pub prefab: String,
    pub pos: [f32; 3],
    pub facing_rad: f32,
    pub scale: [f32; 3],
    pub bank: String,
    pub build: String,
    pub skin_build: Option<String>,
    pub anim: String,
    pub anim_time_sec: f32,
    pub anim_speed: f32,
    pub looping: bool,
    pub mult_colour: [f32; 4],
    pub add_colour: [f32; 4],
    /// Sorted list of `(symbol_name, override_build, override_symbol)`.
    pub override_symbols: Vec<(String, String, String)>,
    /// Sorted list of hidden symbol names.
    pub hidden_symbols: Vec<String>,
    /// Sorted list of hidden layer names.
    pub hidden_layers: Vec<String>,
    pub layer: i32,
    pub sort_order: i32,
    pub has_light: bool,
}

/// Serializable active dynamic light snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HybridLightSnapshot {
    pub guid: u32,
    pub pos: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    pub falloff: f32,
    pub colour: [f32; 3],
    pub enabled: bool,
}

/// Serializable sound event drained from [`EntityStore::sound_events`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HybridSoundEvent {
    pub guid: u32,
    pub event_path: String,
    pub name: Option<String>,
    pub volume: f32,
    pub pos: [f32; 3],
    pub is_kill: bool,
}

/// Complete 30 Hz simulation frame pushed to the hybrid renderer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HybridSimFrame {
    pub sim_tick: u64,
    pub sim_time_sec: f64,
    pub day_phase_01: f32,
    pub phase_name: String,
    pub season: String,
    pub ambient_light: [f32; 3],
    pub player_guid: u32,
    pub player_pos: [f32; 3],
    pub total_world_entities: usize,
    /// Entities sorted by ascending `guid` for O(N) merge-scan interpolation.
    pub entities: Vec<HybridEntitySnapshot>,
    /// Active finite lights sorted by ascending `guid`.
    pub lights: Vec<HybridLightSnapshot>,
    /// Sound events drained from `EntityStore::sound_events` during this export.
    pub sound_events: Vec<HybridSoundEvent>,
}

#[inline]
fn sanitize_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn sanitize_f64(v: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn sanitize_vec2(v: [f32; 2], fallback: [f32; 2]) -> [f32; 2] {
    [sanitize_f32(v[0], fallback[0]), sanitize_f32(v[1], fallback[1])]
}

#[inline]
fn sanitize_vec3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    [
        sanitize_f32(v[0], fallback[0]),
        sanitize_f32(v[1], fallback[1]),
        sanitize_f32(v[2], fallback[2]),
    ]
}

#[inline]
fn sanitize_vec4(v: [f32; 4], fallback: [f32; 4]) -> [f32; 4] {
    [
        sanitize_f32(v[0], fallback[0]),
        sanitize_f32(v[1], fallback[1]),
        sanitize_f32(v[2], fallback[2]),
        sanitize_f32(v[3], fallback[3]),
    ]
}

/// Resolves summed ancestor yaw rotation (degrees) up to depth 16, matching
/// `EntityStore::get_world_position`.
fn world_rotation_deg(store: &EntityStore, guid: u32) -> f32 {
    let mut rot = 0.0_f32;
    let mut cur = Some(guid);
    let mut depth = 0usize;
    while let Some(g) = cur {
        if depth >= 16 {
            break;
        }
        let Some(rec) = store.get(g) else {
            break;
        };
        if let Some(t) = &rec.transform {
            rot += sanitize_f32(t.rotation_deg, 0.0);
        }
        cur = rec.parent;
        depth += 1;
    }
    sanitize_f32(rot, 0.0)
}

fn is_exportable_light(rec: &EntityRecord) -> Option<(&crate::entity_store::LightData,)> {
    if !rec.valid || rec.in_limbo || rec.tags.contains("inlimbo") {
        return None;
    }
    let light = rec.light.as_ref()?;
    if !light.enabled
        || !light.radius.is_finite()
        || light.radius <= 0.0
        || !light.intensity.is_finite()
        || !light.falloff.is_finite()
    {
        return None;
    }
    Some((light,))
}

/// Converts DST clock segment proportions and elapsed `time_in_phase` (`0..1`
/// normalized, or seconds if `> 1.0`) into continuous `day_phase_01` in `[0.0, 1.0)`.
pub fn compute_day_phase_01(
    phase: &str,
    time_in_phase: f64,
    day_segs: f64,
    dusk_segs: f64,
    night_segs: f64,
) -> f32 {
    let mut d = if day_segs.is_finite() && day_segs >= 0.0 {
        day_segs
    } else {
        8.0
    };
    let mut k = if dusk_segs.is_finite() && dusk_segs >= 0.0 {
        dusk_segs
    } else {
        6.0
    };
    let mut n = if night_segs.is_finite() && night_segs >= 0.0 {
        night_segs
    } else {
        2.0
    };
    let mut total = d + k + n;
    if !total.is_finite() || total <= 0.0 {
        d = 8.0;
        k = 6.0;
        n = 2.0;
        total = 16.0;
    }

    let phase_norm = phase.trim().to_ascii_lowercase();
    let (start_segs, phase_segs) = match phase_norm.as_str() {
        "dusk" => (d, k),
        "night" => (d + k, n),
        _ => (0.0, d),
    };

    let progress = if !time_in_phase.is_finite() || time_in_phase <= 0.0 {
        0.0
    } else if time_in_phase <= 1.0 {
        time_in_phase
    } else {
        // Fallback when a clock API reports elapsed seconds instead of normalized fraction.
        let phase_len_sec = phase_segs * 30.0;
        if phase_len_sec > 0.0 {
            (time_in_phase / phase_len_sec).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };

    let raw = (start_segs + phase_segs * progress) / total;
    sanitize_f64(raw, 0.0).clamp(0.0, 0.999_999) as f32
}

fn build_entity_snapshot(store: &EntityStore, rec: &EntityRecord) -> HybridEntitySnapshot {
    let transform = rec.transform.as_ref().expect("caller filtered transform.is_none()");
    let pos = sanitize_vec3(store.get_world_position(rec.guid), [0.0, 0.0, 0.0]);
    let facing_rad = sanitize_f32(world_rotation_deg(store, rec.guid).to_radians(), 0.0);
    let t_scale = sanitize_vec3(transform.scale, [1.0, 1.0, 1.0]);

    let (
        scale,
        bank,
        build,
        skin_build,
        anim_name,
        anim_time_sec,
        anim_speed,
        looping,
        mult_colour,
        add_colour,
        override_symbols,
        hidden_symbols,
        hidden_layers,
        layer,
        sort_order,
    ) = if let Some(anim) = rec.anim.as_ref() {
        let a_scale = sanitize_vec3(anim.scale, [1.0, 1.0, 1.0]);
        let combined_scale = sanitize_vec3(
            [
                t_scale[0] * a_scale[0],
                t_scale[1] * a_scale[1],
                t_scale[2] * a_scale[2],
            ],
            [1.0, 1.0, 1.0],
        );
        let speed = if anim.paused || anim.done {
            0.0
        } else if anim.delta_time_mult.is_finite() && anim.delta_time_mult >= 0.0 {
            anim.delta_time_mult
        } else {
            1.0
        };
        let mut overrides: Vec<(String, String, String)> = anim
            .override_symbols
            .iter()
            .map(|(sym, (obuild, osym))| (sym.clone(), obuild.clone(), osym.clone()))
            .collect();
        overrides.sort_unstable();

        let mut h_syms: Vec<String> = anim.hidden_symbols.iter().cloned().collect();
        h_syms.sort_unstable();

        let mut h_layers: Vec<String> = anim.hidden_layers.iter().cloned().collect();
        h_layers.sort_unstable();

        (
            combined_scale,
            anim.bank.clone(),
            anim.build.clone(),
            anim.skin_build.clone(),
            anim.current_anim.clone(),
            sanitize_f32(anim.time_sec, 0.0).max(0.0),
            sanitize_f32(speed, 0.0),
            anim.looping,
            sanitize_vec4(anim.mult_colour, [1.0, 1.0, 1.0, 1.0]),
            sanitize_vec4(anim.add_colour, [0.0, 0.0, 0.0, 0.0]),
            overrides,
            h_syms,
            h_layers,
            anim.layer,
            anim.sort_order,
        )
    } else {
        (
            t_scale,
            String::new(),
            String::new(),
            None,
            String::new(),
            0.0,
            0.0,
            false,
            [1.0, 1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 0.0],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            3,
            0,
        )
    };

    HybridEntitySnapshot {
        guid: rec.guid,
        prefab: rec.prefab_name.clone(),
        pos,
        facing_rad,
        scale,
        bank,
        build,
        skin_build,
        anim: anim_name,
        anim_time_sec,
        anim_speed,
        looping,
        mult_colour,
        add_colour,
        override_symbols,
        hidden_symbols,
        hidden_layers,
        layer,
        sort_order,
        has_light: is_exportable_light(rec).is_some(),
    }
}

/// Exports a pure-data [`HybridSimFrame`] from `store`, using O(1)
/// [`EntityStore::find_entities_3d`] radius culling when `cull_radius > 0.0`,
/// capping to `max_entities` nearest renderable entities sorted by ascending
/// `guid`, collecting active enabled finite lights, and draining
/// `store.sound_events`.
#[allow(clippy::too_many_arguments)]
pub fn export_hybrid_frame_from_store(
    store: &mut EntityStore,
    sim_tick: u64,
    sim_time_sec: f64,
    day_phase_01: f32,
    phase_name: String,
    season: String,
    focus_xz: [f32; 2],
    cull_radius: f32,
    player_guid: u32,
    max_entities: usize,
) -> HybridSimFrame {
    let [fx, fz] = sanitize_vec2(focus_xz, [0.0, 0.0]);
    let total_world_entities = store.live_count();

    let player_pos = if player_guid > 0 && store.is_valid(player_guid) {
        sanitize_vec3(store.get_world_position(player_guid), [0.0, 0.0, 0.0])
    } else {
        [0.0, 0.0, 0.0]
    };

    let selected_guids: Vec<u32> = if max_entities == 0 {
        Vec::new()
    } else if cull_radius.is_finite() && cull_radius > 0.0 {
        let mut out = Vec::with_capacity(max_entities.min(256));
        for guid in store.find_entities_3d(fx, 0.0, fz, cull_radius, &[], &[], &[]) {
            if out.len() >= max_entities {
                break;
            }
            let Some(rec) = store.get(guid) else {
                continue;
            };
            if !rec.valid
                || rec.in_limbo
                || rec.tags.contains("inlimbo")
                || !rec.visible
                || rec.transform.is_none()
            {
                continue;
            }
            out.push(guid);
        }
        out
    } else {
        let mut candidates: Vec<(f64, u32)> = store
            .iter_live()
            .filter(|rec| {
                rec.valid
                    && !rec.in_limbo
                    && !rec.tags.contains("inlimbo")
                    && rec.visible
                    && rec.transform.is_some()
            })
            .map(|rec| {
                let p = sanitize_vec3(store.get_world_position(rec.guid), [0.0, 0.0, 0.0]);
                let dx = (p[0] as f64) - (fx as f64);
                let dz = (p[2] as f64) - (fz as f64);
                (dx * dx + dz * dz, rec.guid)
            })
            .collect();
        if candidates.len() > max_entities {
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            candidates.truncate(max_entities);
        }
        candidates.into_iter().map(|(_, guid)| guid).collect()
    };

    let mut entities: Vec<HybridEntitySnapshot> = selected_guids
        .into_iter()
        .filter_map(|guid| store.get(guid).map(|rec| build_entity_snapshot(store, rec)))
        .collect();
    entities.sort_unstable_by_key(|e| e.guid);

    let mut lights: Vec<HybridLightSnapshot> = store
        .iter_live()
        .filter_map(|rec| {
            let (light,) = is_exportable_light(rec)?;
            let raw_pos = store.get_world_position(rec.guid);
            if !raw_pos.iter().all(|v| v.is_finite()) {
                return None;
            }
            let colour = [
                sanitize_f32(light.colour[0], 1.0).max(0.0),
                sanitize_f32(light.colour[1], 1.0).max(0.0),
                sanitize_f32(light.colour[2], 1.0).max(0.0),
            ];
            Some(HybridLightSnapshot {
                guid: rec.guid,
                pos: raw_pos,
                radius: light.radius,
                intensity: light.intensity.max(0.0),
                falloff: light.falloff.max(0.0),
                colour,
                enabled: true,
            })
        })
        .collect();
    lights.sort_unstable_by_key(|l| l.guid);

    let sound_events: Vec<HybridSoundEvent> = std::mem::take(&mut store.sound_events)
        .into_iter()
        .map(|s| HybridSoundEvent {
            guid: s.guid,
            event_path: s.path,
            name: s.name,
            volume: sanitize_f32(s.volume, 1.0).max(0.0),
            pos: sanitize_vec3(s.pos, [0.0, 0.0, 0.0]),
            is_kill: s.is_kill,
        })
        .collect();

    let ambient_light = [
        sanitize_f32(store.ambient_light[0], 1.0).clamp(0.0, 2.0),
        sanitize_f32(store.ambient_light[1], 1.0).clamp(0.0, 2.0),
        sanitize_f32(store.ambient_light[2], 1.0).clamp(0.0, 2.0),
    ];

    HybridSimFrame {
        sim_tick,
        sim_time_sec: sanitize_f64(sim_time_sec, 0.0).max(0.0),
        day_phase_01: sanitize_f32(day_phase_01, 0.0).clamp(0.0, 0.999_999),
        phase_name,
        season,
        ambient_light,
        player_guid,
        player_pos,
        total_world_entities,
        entities,
        lights,
        sound_events,
    }
}

/// Finds a deterministic world-space spawn position from portal/spawnpoint entities.
pub(crate) fn find_spawn_xz(store: &EntityStore) -> [f32; 2] {
    let mut best_portal: Option<(u32, [f32; 2])> = None;
    for rec in store.iter_live() {
        let is_spawn_prefab = matches!(
            rec.prefab_name.as_str(),
            "multiplayer_portal" | "multiplayer_portal_moonrock" | "spawnpoint_multiplayer"
        );
        let is_spawn_tag =
            rec.tags.contains("multiplayer_portal") || rec.tags.contains("spawnpoint_multiplayer");
        if (is_spawn_prefab || is_spawn_tag) && rec.transform.is_some() {
            let p = store.get_world_position(rec.guid);
            let xz = sanitize_vec2([p[0], p[2]], [0.0, 0.0]);
            if best_portal.is_none_or(|(best_g, _)| rec.guid < best_g) {
                best_portal = Some((rec.guid, xz));
            }
        }
    }
    best_portal.map(|(_, xz)| xz).unwrap_or([0.0, 0.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_world::components::NativeComponentKind;

    use crate::entity_store::{AnimStateData, LightData, SoundEventRecord, TransformData};

    fn spawn_test_entity(store: &mut EntityStore, prefab: &str, x: f32, y: f32, z: f32) -> u32 {
        let g = store.create_entity().expect("create entity");
        if let Some(rec) = store.get_mut(g) {
            rec.prefab_name = prefab.to_string();
            rec.transform = Some(TransformData {
                pos: [x, y, z],
                ..TransformData::default()
            });
        }
        store.mark_component(g, NativeComponentKind::Transform);
        store.set_position(g, x, y, z);
        g
    }

    #[test]
    fn spatial_culling_filters_limbo_invisible_and_sorts_by_guid() {
        let mut store = EntityStore::new();
        let g_far = spawn_test_entity(&mut store, "pine", 100.0, 0.0, 0.0);
        let g_inlimbo_flag = spawn_test_entity(&mut store, "axe", 1.0, 0.0, 0.0);
        store.set_in_limbo(g_inlimbo_flag, true);
        let g_inlimbo_tag = spawn_test_entity(&mut store, "log", 2.0, 0.0, 0.0);
        store.add_tag(g_inlimbo_tag, "INLIMBO");
        let g_hidden = spawn_test_entity(&mut store, "hidden_prop", 3.0, 0.0, 0.0);
        if let Some(rec) = store.get_mut(g_hidden) {
            rec.visible = false;
        }
        let g_no_tx = store.create_entity().expect("create no_tx entity");
        if let Some(rec) = store.get_mut(g_no_tx) {
            rec.prefab_name = "no_transform".to_string();
        }
        let g_near_a = spawn_test_entity(&mut store, "wilson", 5.0, 0.0, 0.0);
        let g_near_b = spawn_test_entity(&mut store, "campfire", 0.5, 0.0, 0.0);

        let frame = export_hybrid_frame_from_store(
            &mut store,
            42,
            1.4,
            0.25,
            "day".to_string(),
            "autumn".to_string(),
            [0.0, 0.0],
            20.0,
            g_near_a,
            MAX_SNAPSHOT_ENTITIES,
        );

        assert_eq!(frame.total_world_entities, 7);
        assert_eq!(frame.player_pos, [5.0, 0.0, 0.0]);
        let exported_guids: Vec<u32> = frame.entities.iter().map(|e| e.guid).collect();
        let mut expected = vec![g_near_a, g_near_b];
        expected.sort_unstable();
        assert_eq!(exported_guids, expected);
        assert!(!exported_guids.contains(&g_far));
        assert!(!exported_guids.contains(&g_inlimbo_flag));
        assert!(!exported_guids.contains(&g_inlimbo_tag));
        assert!(!exported_guids.contains(&g_hidden));
        assert!(!exported_guids.contains(&g_no_tx));
    }

    #[test]
    fn nearest_cap_keeps_closest_entities_and_sorts_by_guid() {
        let mut store = EntityStore::new();
        let g_far = spawn_test_entity(&mut store, "far", 15.0, 0.0, 0.0);
        let g_mid = spawn_test_entity(&mut store, "mid", 5.0, 0.0, 0.0);
        let g_close = spawn_test_entity(&mut store, "close", 1.0, 0.0, 0.0);

        let frame = export_hybrid_frame_from_store(
            &mut store,
            1,
            0.03,
            0.0,
            "day".to_string(),
            "autumn".to_string(),
            [0.0, 0.0],
            50.0,
            0,
            2,
        );
        let guids: Vec<u32> = frame.entities.iter().map(|e| e.guid).collect();
        let mut expected = vec![g_close, g_mid];
        expected.sort_unstable();
        assert_eq!(guids, expected);
        assert!(!guids.contains(&g_far));
    }

    #[test]
    fn anim_overrides_hidden_lists_and_nan_sanitization() {
        let mut store = EntityStore::new();
        store.ambient_light = [f32::NAN, 0.5, f32::INFINITY];
        let g = spawn_test_entity(&mut store, "wilson", 1.0, f32::NAN, 2.0);
        if let Some(rec) = store.get_mut(g) {
            if let Some(tx) = rec.transform.as_mut() {
                tx.rotation_deg = f32::INFINITY;
                tx.scale = [f32::NAN, 2.0, 1.0];
            }
            let mut anim = AnimStateData::default();
            anim.bank = "wilson".to_string();
            anim.build = "wilson".to_string();
            anim.skin_build = Some("wilson_formal".to_string());
            anim.current_anim = "idle".to_string();
            anim.time_sec = f32::NAN;
            anim.delta_time_mult = 1.5;
            anim.paused = false;
            anim.done = false;
            anim.looping = true;
            anim.scale = [1.0, 1.5, f32::INFINITY];
            anim.mult_colour = [f32::NAN, 0.8, 0.7, 1.0];
            anim.add_colour = [0.1, f32::NEG_INFINITY, 0.0, 0.0];
            anim.override_symbols
                .insert("swap_object".to_string(), ("swap_axe".to_string(), "swap_axe".to_string()));
            anim.override_symbols
                .insert("head".to_string(), ("hat_top".to_string(), "swap_hat".to_string()));
            anim.hidden_symbols.insert("beard".to_string());
            anim.hidden_symbols.insert("arm_carry".to_string());
            anim.hidden_layers.insert("shadow".to_string());
            anim.hidden_layers.insert("bg".to_string());
            anim.layer = 4;
            anim.sort_order = 2;
            rec.anim = Some(anim);
        }

        let frame = export_hybrid_frame_from_store(
            &mut store,
            7,
            f64::NAN,
            f32::NAN,
            "day".to_string(),
            "autumn".to_string(),
            [f32::NAN, f32::INFINITY],
            0.0,
            g,
            MAX_SNAPSHOT_ENTITIES,
        );
        assert_eq!(frame.sim_time_sec, 0.0);
        assert_eq!(frame.day_phase_01, 0.0);
        assert_eq!(frame.ambient_light, [1.0, 0.5, 1.0]);
        assert_eq!(frame.entities.len(), 1);
        let e = &frame.entities[0];
        assert_eq!(e.pos, [1.0, 0.0, 2.0]);
        assert_eq!(e.facing_rad, 0.0);
        assert_eq!(e.scale, [1.0, 3.0, 1.0]);
        assert_eq!(e.anim_time_sec, 0.0);
        assert_eq!(e.anim_speed, 1.5);
        assert_eq!(e.mult_colour, [1.0, 0.8, 0.7, 1.0]);
        assert_eq!(e.add_colour, [0.1, 0.0, 0.0, 0.0]);
        assert_eq!(
            e.override_symbols,
            vec![
                ("head".to_string(), "hat_top".to_string(), "swap_hat".to_string()),
                ("swap_object".to_string(), "swap_axe".to_string(), "swap_axe".to_string()),
            ]
        );
        assert_eq!(e.hidden_symbols, vec!["arm_carry".to_string(), "beard".to_string()]);
        assert_eq!(e.hidden_layers, vec!["bg".to_string(), "shadow".to_string()]);
        assert_eq!(e.skin_build.as_deref(), Some("wilson_formal"));
        assert_eq!(e.layer, 4);
        assert_eq!(e.sort_order, 2);
    }

    #[test]
    fn lights_export_and_sound_events_drain_cleanly() {
        let mut store = EntityStore::new();
        let g_good = spawn_test_entity(&mut store, "campfire", 2.0, 0.0, 3.0);
        let g_disabled = spawn_test_entity(&mut store, "lamp_off", 0.0, 0.0, 0.0);
        let g_zero = spawn_test_entity(&mut store, "lamp_zero", 0.0, 0.0, 0.0);
        let g_nan = spawn_test_entity(&mut store, "lamp_nan", 0.0, 0.0, 0.0);
        let g_limbo = spawn_test_entity(&mut store, "lamp_limbo", 0.0, 0.0, 0.0);
        let g_nan_pos = spawn_test_entity(&mut store, "lamp_badpos", f32::NAN, 0.0, 0.0);

        let attach_light = |store: &mut EntityStore, guid: u32, light: LightData| {
            if let Some(rec) = store.get_mut(guid) {
                rec.light = Some(light);
            }
            store.set_light_active(guid, true);
        };
        attach_light(
            &mut store,
            g_good,
            LightData {
                enabled: true,
                radius: 4.5,
                intensity: 0.85,
                falloff: 0.4,
                colour: [1.0, 0.7, 0.3],
                ..LightData::default()
            },
        );
        attach_light(
            &mut store,
            g_disabled,
            LightData {
                enabled: false,
                radius: 4.0,
                ..LightData::default()
            },
        );
        attach_light(
            &mut store,
            g_zero,
            LightData {
                enabled: true,
                radius: 0.0,
                ..LightData::default()
            },
        );
        attach_light(
            &mut store,
            g_nan,
            LightData {
                enabled: true,
                radius: f32::NAN,
                ..LightData::default()
            },
        );
        attach_light(
            &mut store,
            g_limbo,
            LightData {
                enabled: true,
                radius: 5.0,
                ..LightData::default()
            },
        );
        store.set_in_limbo(g_limbo, true);
        attach_light(
            &mut store,
            g_nan_pos,
            LightData {
                enabled: true,
                radius: 5.0,
                ..LightData::default()
            },
        );

        store.push_sound_event(SoundEventRecord {
            guid: g_good,
            path: "dontstarve/common/campfire_LP".to_string(),
            name: Some("fire".to_string()),
            volume: 0.8,
            pos: [2.0, 0.0, 3.0],
            is_kill: false,
        });
        store.push_sound_event(SoundEventRecord {
            guid: g_good,
            path: String::new(),
            name: Some("fire".to_string()),
            volume: f32::NAN,
            pos: [f32::INFINITY, 0.0, 0.0],
            is_kill: true,
        });

        let frame = export_hybrid_frame_from_store(
            &mut store,
            10,
            0.33,
            0.8,
            "night".to_string(),
            "autumn".to_string(),
            [0.0, 0.0],
            0.0,
            0,
            MAX_SNAPSHOT_ENTITIES,
        );
        assert_eq!(frame.lights.len(), 1);
        assert_eq!(frame.lights[0].guid, g_good);
        assert_eq!(frame.lights[0].radius, 4.5);
        assert_eq!(frame.lights[0].colour, [1.0, 0.7, 0.3]);
        assert!(frame.entities.iter().find(|e| e.guid == g_good).unwrap().has_light);
        assert!(!frame.entities.iter().find(|e| e.guid == g_disabled).unwrap().has_light);

        assert_eq!(frame.sound_events.len(), 2);
        assert_eq!(frame.sound_events[0].event_path, "dontstarve/common/campfire_LP");
        assert_eq!(frame.sound_events[1].volume, 1.0);
        assert_eq!(frame.sound_events[1].pos, [0.0, 0.0, 0.0]);
        assert!(frame.sound_events[1].is_kill);
        assert!(store.sound_events.is_empty());

        let json = serde_json::to_string(&frame).expect("serialize frame");
        let decoded: HybridSimFrame = serde_json::from_str(&json).expect("deserialize frame");
        assert_eq!(frame, decoded);
    }

    #[test]
    fn compute_day_phase_respects_official_segment_proportions() {
        let p_day = compute_day_phase_01("day", 0.5, 8.0, 4.0, 4.0);
        let p_dusk = compute_day_phase_01("dusk", 0.5, 8.0, 4.0, 4.0);
        let p_night = compute_day_phase_01("night", 0.5, 8.0, 4.0, 4.0);
        assert!((p_day - 0.25).abs() < 1e-5);
        assert!((p_dusk - 0.625).abs() < 1e-5);
        assert!((p_night - 0.875).abs() < 1e-5);

        let p_night_sec = compute_day_phase_01("night", 30.0, 8.0, 6.0, 2.0);
        assert!((p_night_sec - 0.9375).abs() < 1e-5);
        assert!(compute_day_phase_01("night", 1.0, 8.0, 6.0, 2.0) < 1.0);
    }

    #[test]
    fn explicit_zero_delta_time_mult_preserves_zero_anim_speed() {
        let mut store = EntityStore::new();
        let g = spawn_test_entity(&mut store, "wilson", 0.0, 0.0, 0.0);
        if let Some(rec) = store.get_mut(g) {
            let mut anim = AnimStateData::default();
            anim.paused = false;
            anim.done = false;
            anim.delta_time_mult = 0.0;
            rec.anim = Some(anim);
        }

        let frame = export_hybrid_frame_from_store(
            &mut store,
            1,
            0.03,
            0.0,
            "day".to_string(),
            "autumn".to_string(),
            [0.0, 0.0],
            0.0,
            g,
            MAX_SNAPSHOT_ENTITIES,
        );
        assert_eq!(frame.entities.len(), 1);
        assert_eq!(frame.entities[0].anim_speed, 0.0);
    }
}
