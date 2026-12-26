// License: LicenseRef-Freeware-Non-Commercial
//! Native per-world `AnimState`, `SoundEmitter`, `Network`, `_G.Map`, and
//! `_G.Pathfinder` prototype table bindings for OpenDST v4.1+.
//!
//! Strictly per-world isolated (zero process-global statics). Every binding uses
//! explicit literal `.set("MethodName", ...)` calls on mutable global prototype
//! tables (`_G.AnimState`, `_G.SoundEmitter`, `_G.Network`, `_G.Map`,
//! `_G.Pathfinder`) so both official DST Lua monkey-patching and
//! `tools/v4_api_coverage.py` work accurately.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use mlua::{Lua, MultiValue, Value};
use opendst_formats::anim::klei_hash;
use opendst_formats::save::{decode_vrsn_tiles, encode_vrsn_tiles};
use opendst_world::map_grid::{PathFlags, PathHandle, PathStatus, Pathfinder, ServerMap};
use opendst_world::worldsim::{is_land_tile, is_ocean_tile, world_tiles};

use crate::entity_store::{
    extract_guid, install_class_table, lock_entities, AnimStateData, EntityStore, NetworkData,
    PlayingSoundInfo, SimWorldBridge, SoundEmitterData, SoundEventRecord,
    DEFAULT_ANIM_DURATION_SEC,
};

/// Maximum single dimension allowed by `Map:SetSize`.
const MAX_MAP_DIM: u32 = 4096;
/// Maximum total tile count allowed by `Map:SetSize`.
const MAX_MAP_TILES: usize = (MAX_MAP_DIM as usize) * (MAX_MAP_DIM as usize);

/// Installs `_G.AnimState`, `_G.SoundEmitter`, `_G.Network`, `_G.Map`, and
/// `_G.Pathfinder` mutable global prototype tables into `lua`.
pub fn install_anim_sound_net(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    install_anim_state(lua, bridge)?;
    install_sound_emitter(lua, bridge)?;
    install_network(lua, bridge)?;
    install_map(lua, bridge)?;
    install_pathfinder(lua, bridge)?;
    Ok(())
}

/// Advances active animations in `entities` by `dt` seconds, drops the lock
/// BEFORE calling into Lua, and dispatches global `PushEntityEvent(guid, event)`
/// for each emitted `animover` / `animqueueover` event.
///
/// Returns the number of events dispatched to `PushEntityEvent`.
pub fn tick_animations_and_dispatch(
    lua: &Lua,
    entities: &Arc<Mutex<EntityStore>>,
    dt: f32,
    sim_paused: bool,
) -> mlua::Result<usize> {
    let events = {
        let mut store = lock_entities(entities)?;
        store.advance_animations(dt, sim_paused)
    };
    if events.is_empty() {
        return Ok(0);
    }
    let push_fn = match lua.globals().get::<Value>("PushEntityEvent")? {
        Value::Function(f) => f,
        _ => return Ok(0),
    };
    let mut dispatched = 0usize;
    for (guid, event_name) in events {
        push_fn.call::<()>((guid as i64, event_name))?;
        dispatched += 1;
    }
    Ok(dispatched)
}

#[inline]
fn check_finite(v: f32, label: &str) -> mlua::Result<f32> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{label} must be finite, got {v}"
        )))
    }
}

#[inline]
fn check_finite_opt(v: Option<f32>, default: f32, label: &str) -> mlua::Result<f32> {
    match v {
        Some(x) => check_finite(x, label),
        None => Ok(default),
    }
}

#[inline]
fn check_non_neg_finite(v: f32, label: &str) -> mlua::Result<f32> {
    let val = check_finite(v, label)?;
    if val < 0.0 {
        return Err(mlua::Error::RuntimeError(format!(
            "{label} must be non-negative, got {val}"
        )));
    }
    Ok(val)
}

fn lock_map(map: &Arc<Mutex<ServerMap>>) -> mlua::Result<MutexGuard<'_, ServerMap>> {
    map.lock()
        .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".to_string()))
}

fn lock_pf(pf: &Arc<Mutex<Pathfinder>>) -> mlua::Result<MutexGuard<'_, Pathfinder>> {
    pf.lock()
        .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".to_string()))
}

fn ensure_anim_mut(store: &mut EntityStore, guid: u32) -> Option<&mut AnimStateData> {
    let rec = store.get_mut(guid)?;
    if !rec.valid {
        return None;
    }
    Some(rec.anim.get_or_insert_with(AnimStateData::default))
}

fn get_anim_ref(store: &EntityStore, guid: u32) -> Option<&AnimStateData> {
    let rec = store.get(guid)?;
    if !rec.valid {
        return None;
    }
    rec.anim.as_ref()
}

fn ensure_sound_mut(store: &mut EntityStore, guid: u32) -> Option<&mut SoundEmitterData> {
    let rec = store.get_mut(guid)?;
    if !rec.valid {
        return None;
    }
    Some(rec.sound.get_or_insert_with(SoundEmitterData::default))
}

fn get_sound_ref(store: &EntityStore, guid: u32) -> Option<&SoundEmitterData> {
    let rec = store.get(guid)?;
    if !rec.valid {
        return None;
    }
    rec.sound.as_ref()
}

fn ensure_network_mut(store: &mut EntityStore, guid: u32) -> Option<&mut NetworkData> {
    let rec = store.get_mut(guid)?;
    if !rec.valid {
        return None;
    }
    Some(rec.network.get_or_insert_with(NetworkData::default))
}

fn get_network_ref(store: &EntityStore, guid: u32) -> Option<&NetworkData> {
    let rec = store.get(guid)?;
    if !rec.valid {
        return None;
    }
    rec.network.as_ref()
}

fn resolve_lua_ent(lua: &Lua, guid: u32) -> mlua::Result<Value> {
    if let Value::Table(ents) = lua.globals().get::<Value>("Ents")? {
        return ents.raw_get::<Value>(guid as i64);
    }
    Ok(Value::Nil)
}

/// Maximum number of entries accepted when reading a Lua tag array.
const MAX_TAG_LIST_LEN: i64 = 1_000_000;

fn read_tag_list(val: Option<Value>) -> mlua::Result<Vec<String>> {
    match val {
        Some(Value::Table(tbl)) => {
            let mut out = Vec::new();
            let mut i: i64 = 1;
            loop {
                if i > MAX_TAG_LIST_LEN {
                    return Err(mlua::Error::RuntimeError(format!(
                        "tag list exceeds maximum length {MAX_TAG_LIST_LEN}"
                    )));
                }
                let item: Value = tbl.get(i)?;
                if item.is_nil() {
                    break;
                }
                if let Value::String(s) = item {
                    out.push(s.to_str()?.to_string());
                }
                i += 1;
            }
            Ok(out)
        }
        Some(Value::String(s)) => Ok(vec![s.to_str()?.to_string()]),
        _ => Ok(Vec::new()),
    }
}

fn apply_clip_meta(store: &EntityStore, bank: &str, build: &str, name: &str) -> Option<(f32, usize)> {
    store.resolve_clip_meta(bank, build, name)
}

fn start_anim_clip(store: &mut EntityStore, guid: u32, name: String, looping: bool) {
    let meta = store
        .get(guid)
        .and_then(|r| r.anim.as_ref())
        .and_then(|a| apply_clip_meta(store, &a.bank, &a.build, &name));
    if let Some(anim) = ensure_anim_mut(store, guid) {
        anim.current_anim = name;
        anim.looping = looping;
        anim.queue.clear();
        anim.time_sec = 0.0;
        anim.percent = None;
        anim.done = false;
        anim.paused = false;
        if let Some((dur, nf)) = meta {
            anim.duration_sec = dur;
            anim.num_frames = nf as u32;
        } else if !anim.duration_sec.is_finite() || anim.duration_sec <= 1e-4 {
            anim.duration_sec = DEFAULT_ANIM_DURATION_SEC;
        }
        store.set_anim_active(guid, true);
    }
}

fn fast_forward_anim(anim: &mut AnimStateData, dt: f32) -> bool {
    if dt <= 0.0 || anim.done {
        return !anim.done;
    }
    let mult = if anim.delta_time_mult.is_finite() && anim.delta_time_mult > 0.0 {
        anim.delta_time_mult
    } else {
        1.0
    };
    let dur = if anim.duration_sec.is_finite() && anim.duration_sec > 1e-4 {
        anim.duration_sec
    } else {
        DEFAULT_ANIM_DURATION_SEC
    };
    let mut remaining = dt * mult;
    while remaining > 0.0 && !anim.done {
        let needed = (dur - anim.time_sec).max(0.0);
        if remaining < needed {
            anim.time_sec += remaining;
            break;
        }
        remaining -= needed;
        if let Some((next_name, next_loop)) = anim.queue.pop_front() {
            anim.current_anim = next_name;
            anim.looping = next_loop;
            anim.time_sec = 0.0;
            anim.done = false;
        } else if anim.looping {
            anim.time_sec = remaining % dur;
            break;
        } else {
            anim.time_sec = dur;
            anim.done = true;
            break;
        }
    }
    !anim.done
}

#[inline]
fn world_to_tile_math(w: u32, h: u32, scale: f32, x: f32, z: f32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 || !x.is_finite() || !z.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let cx = (w as f32 - 1.0) * 0.5;
    let cz = (h as f32 - 1.0) * 0.5;
    let tx = (x / scale + cx).round();
    let ty = (z / scale + cz).round();
    if tx < 0.0 || ty < 0.0 || tx >= w as f32 || ty >= h as f32 {
        return None;
    }
    Some((tx as u32, ty as u32))
}

fn install_anim_state(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "AnimState")?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "PlayAnimation",
        lua.create_function(move |_, (this, anim, loop_flag): (Value, String, Option<bool>)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            start_anim_clip(&mut store, guid, anim, loop_flag.unwrap_or(false));
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "PushAnimation",
        lua.create_function(move |_, (this, anim, loop_flag): (Value, String, Option<bool>)| {
            let guid = extract_guid(&this)?;
            let looping = loop_flag.unwrap_or(false);
            let mut store = lock_entities(&e)?;
            let start_now = match get_anim_ref(&store, guid) {
                Some(a) => a.current_anim.is_empty() || a.done,
                None => true,
            };
            if start_now {
                start_anim_clip(&mut store, guid, anim, looping);
            } else if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.queue.push_back((anim, looping));
                store.set_anim_active(guid, true);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetBuild",
        lua.create_function(move |_, (this, build): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.build = build;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetBank",
        lua.create_function(move |_, (this, bank): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.bank = bank;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetBankAndPlayAnimation",
        lua.create_function(
            move |_, (this, bank, anim, loop_flag): (Value, String, String, Option<bool>)| {
                let guid = extract_guid(&this)?;
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.bank = bank;
                }
                start_anim_clip(&mut store, guid, anim, loop_flag.unwrap_or(false));
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "AnimDone",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).is_none_or(|a| a.done))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "IsCurrentAnimation",
        lua.create_function(move |_, (this, anim): (Value, String)| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).is_some_and(|a| a.current_anim == anim))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "Hide",
        lua.create_function(move |_, (this, layer): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.hidden_layers.insert(layer);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "Show",
        lua.create_function(move |_, (this, layer): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.hidden_layers.remove(&layer);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "HideSymbol",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.hidden_symbols.insert(sym);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "ShowSymbol",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.hidden_symbols.remove(&sym);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "OverrideSymbol",
        lua.create_function(
            move |_, (this, sym, override_build, override_sym): (Value, String, String, String)| {
                let guid = extract_guid(&this)?;
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.override_symbols.insert(sym, (override_build, override_sym));
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "ClearOverrideSymbol",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.override_symbols.remove(&sym);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "ClearAllOverrideSymbols",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.override_symbols.clear();
            }
            Ok(())
        })?,
    )?;
    proto.set("ClearSymbolExchanges", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetSymbolExchange", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMultiSymbolExchange", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetMultColor",
        lua.create_function(move |_, (this, r, g, b, a): (Value, f32, f32, f32, f32)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                anim.mult_colour = [r, g, b, a];
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetSymbolOverride",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid)
                .and_then(|a| a.override_symbols.get(&sym))
                .map(|(_, new_sym)| new_sym.clone()))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "OverrideItemSkinSymbol",
        lua.create_function(
            move |_,
                  (this, sym, skin_build, override_sym, _guid, _base_build): (
                Value,
                String,
                String,
                String,
                Option<Value>,
                Option<String>,
            )| {
                let guid = extract_guid(&this)?;
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.override_symbols.insert(sym, (skin_build, override_sym));
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "OverrideSkinSymbol",
        lua.create_function(
            move |_, (this, sym, skin_build, override_sym): (Value, String, String, String)| {
                let guid = extract_guid(&this)?;
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.override_symbols.insert(sym, (skin_build, override_sym));
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "AddOverrideBuild",
        lua.create_function(move |_, (this, build): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                if !a.override_builds.contains(&build) {
                    a.override_builds.push(build);
                }
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "ClearOverrideBuild",
        lua.create_function(move |_, (this, build): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.override_builds.retain(|b| b != &build);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetTime",
        lua.create_function(move |_, (this, t): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let time = check_non_neg_finite(t, "AnimState:SetTime")?;
            let mut store = lock_entities(&e)?;
            let meta = store
                .get(guid)
                .and_then(|r| r.anim.as_ref())
                .and_then(|a| apply_clip_meta(&store, &a.bank, &a.build, &a.current_anim));
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                if let Some((d, nf)) = meta {
                    a.duration_sec = d;
                    a.num_frames = nf as u32;
                }
                let dur = if a.duration_sec.is_finite() && a.duration_sec > 1e-4 {
                    a.duration_sec
                } else {
                    DEFAULT_ANIM_DURATION_SEC
                };
                a.percent = None;
                if a.looping {
                    a.time_sec = time % dur;
                    a.done = false;
                } else if time >= dur {
                    a.time_sec = dur;
                    a.done = true;
                } else {
                    a.time_sec = time;
                    a.done = false;
                }
                let active = !a.done;
                store.set_anim_active(guid, active);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetFrame",
        lua.create_function(move |_, (this, frame): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let f = check_non_neg_finite(frame, "AnimState:SetFrame")?;
            let mut store = lock_entities(&e)?;
            let meta = store
                .get(guid)
                .and_then(|r| r.anim.as_ref())
                .and_then(|a| apply_clip_meta(&store, &a.bank, &a.build, &a.current_anim));
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                if let Some((d, nf)) = meta {
                    a.duration_sec = d;
                    a.num_frames = nf as u32;
                }
                let dur = if a.duration_sec.is_finite() && a.duration_sec > 1e-4 {
                    a.duration_sec
                } else {
                    DEFAULT_ANIM_DURATION_SEC
                };
                let nf = a.num_frames.max(1) as f32;
                let t = (f / nf) * dur;
                a.percent = None;
                if a.looping {
                    a.time_sec = t % dur;
                    a.done = false;
                } else if t >= dur {
                    a.time_sec = dur;
                    a.done = true;
                } else {
                    a.time_sec = t;
                    a.done = false;
                }
                let active = !a.done;
                store.set_anim_active(guid, active);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetPercent",
        lua.create_function(move |_, (this, _anim, pct_or_anim): (Value, Value, Option<f32>)| {
            // DST supports both SetPercent(anim, percent) and SetPercent(percent) in some wrappers.
            let (anim_name, raw_pct) = match (pct_or_anim, &_anim) {
                (Some(p), Value::String(s)) => (Some(s.to_str()?.to_string()), p),
                (None, Value::Number(n)) => (None, *n as f32),
                (None, Value::Integer(i)) => (None, *i as f32),
                (Some(p), _) => (None, p),
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "AnimState:SetPercent expects numeric percent".to_string(),
                    ))
                }
            };
            let guid = extract_guid(&this)?;
            let pct = check_finite(raw_pct, "AnimState:SetPercent")?.clamp(0.0, 1.0);
            let mut store = lock_entities(&e)?;
            let meta = store.get(guid).and_then(|r| r.anim.as_ref()).and_then(|a| {
                let target_anim = anim_name.as_deref().unwrap_or(&a.current_anim);
                apply_clip_meta(&store, &a.bank, &a.build, target_anim)
            });
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                if let Some(name) = anim_name {
                    a.current_anim = name;
                }
                if let Some((d, nf)) = meta {
                    a.duration_sec = d;
                    a.num_frames = nf as u32;
                }
                let dur = if a.duration_sec.is_finite() && a.duration_sec > 1e-4 {
                    a.duration_sec
                } else {
                    DEFAULT_ANIM_DURATION_SEC
                };
                let nf = a.num_frames.max(1) as f32;
                // Clamp percentage strictly to final frame index (num_frames - 1), never wrapping to 0.
                a.time_sec = if nf > 1.0 {
                    pct * ((nf - 1.0) / nf) * dur
                } else {
                    0.0
                };
                a.percent = Some(pct);
                a.looping = false;
                a.done = pct >= 1.0;
                store.set_anim_active(guid, false);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "FastForward",
        lua.create_function(move |_, (this, dt): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let dt = check_non_neg_finite(dt, "AnimState:FastForward")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                let still_active = fast_forward_anim(a, dt);
                store.set_anim_active(guid, still_active);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetDeltaTimeMultiplier",
        lua.create_function(move |_, (this, mult): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let m = check_non_neg_finite(mult, "AnimState:SetDeltaTimeMultiplier")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.delta_time_mult = m;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "Pause",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.paused = true;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "Resume",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.paused = false;
                let active = !a.done;
                store.set_anim_active(guid, active);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "AnimateWhilePaused",
        lua.create_function(move |_, (this, enable): (Value, bool)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.animate_while_paused = enable;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentAnimationLength",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid)
                .map_or(DEFAULT_ANIM_DURATION_SEC as f64, |a| a.duration_sec as f64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentAnimationTime",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).map_or(0.0_f64, |a| a.time_sec as f64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentAnimationFrame",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let frame = get_anim_ref(&store, guid).map_or(0_i64, |a| {
                let dur = if a.duration_sec.is_finite() && a.duration_sec > 1e-4 {
                    a.duration_sec
                } else {
                    DEFAULT_ANIM_DURATION_SEC
                };
                let ratio = (a.time_sec / dur).clamp(0.0, 1.0);
                (ratio * a.num_frames as f32).floor() as i64
            });
            Ok(frame)
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentAnimationNumFrames",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).map_or(20_i64, |a| a.num_frames as i64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentBankName",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).map_or_else(String::new, |a| a.bank.clone()))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetBuild",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).map_or_else(String::new, |a| a.build.clone()))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetSkinBuild",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid)
                .and_then(|a| a.skin_build.clone())
                .unwrap_or_default())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "IsSkinBuild",
        lua.create_function(move |_, (this, name): (Value, Option<String>)| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let is_skin = match (get_anim_ref(&store, guid).and_then(|a| a.skin_build.as_deref()), name.as_deref()) {
                (Some(s), Some(target)) => s == target,
                (Some(s), None) => !s.is_empty(),
                (None, _) => false,
            };
            Ok(is_skin)
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetBankHash",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let h = get_anim_ref(&store, guid).map_or(0u32, |a| klei_hash(&a.bank));
            Ok(h as f64)
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentAnimationHash",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let h = get_anim_ref(&store, guid).map_or(0u32, |a| klei_hash(&a.current_anim));
            Ok(h as f64)
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetMultColour",
        lua.create_function(
            move |_, (this, r, g, b, a): (Value, f32, f32, f32, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let col = [
                    check_finite(r, "AnimState:SetMultColour.r")?,
                    check_finite(g, "AnimState:SetMultColour.g")?,
                    check_finite(b, "AnimState:SetMultColour.b")?,
                    check_finite_opt(a, 1.0, "AnimState:SetMultColour.a")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                    anim.mult_colour = col;
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetMultColour",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let c = get_anim_ref(&store, guid).map_or([1.0, 1.0, 1.0, 1.0], |a| a.mult_colour);
            Ok((c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "OverrideMultColour",
        lua.create_function(
            move |_, (this, r, g, b, a): (Value, f32, f32, f32, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let col = [
                    check_finite(r, "AnimState:OverrideMultColour.r")?,
                    check_finite(g, "AnimState:OverrideMultColour.g")?,
                    check_finite(b, "AnimState:OverrideMultColour.b")?,
                    check_finite_opt(a, 1.0, "AnimState:OverrideMultColour.a")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                    anim.mult_colour = col;
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetAddColour",
        lua.create_function(
            move |_, (this, r, g, b, a): (Value, f32, f32, f32, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let col = [
                    check_finite(r, "AnimState:SetAddColour.r")?,
                    check_finite(g, "AnimState:SetAddColour.g")?,
                    check_finite(b, "AnimState:SetAddColour.b")?,
                    check_finite_opt(a, 0.0, "AnimState:SetAddColour.a")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                    anim.add_colour = col;
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetAddColour",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let c = get_anim_ref(&store, guid).map_or([0.0, 0.0, 0.0, 0.0], |a| a.add_colour);
            Ok((c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetHighlightColour",
        lua.create_function(
            move |_, (this, r, g, b, a): (Value, Option<f32>, Option<f32>, Option<f32>, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let col = [
                    check_finite_opt(r, 0.0, "AnimState:SetHighlightColour.r")?,
                    check_finite_opt(g, 0.0, "AnimState:SetHighlightColour.g")?,
                    check_finite_opt(b, 0.0, "AnimState:SetHighlightColour.b")?,
                    check_finite_opt(a, 0.0, "AnimState:SetHighlightColour.a")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                    anim.highlight_colour = col;
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetLightOverride",
        lua.create_function(move |_, (this, v): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(v, "AnimState:SetLightOverride")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.light_override = val;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSymbolLightOverride",
        lua.create_function(move |_, (this, sym, v): (Value, String, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(v, "AnimState:SetSymbolLightOverride")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.symbol_light_overrides.insert(sym, val);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetLayer",
        lua.create_function(move |_, (this, layer): (Value, i32)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.layer = layer;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetLayer",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).map_or(3_i64, |a| a.layer as i64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSortOrder",
        lua.create_function(move |_, (this, order): (Value, i32)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.sort_order = order;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetFinalOffset",
        lua.create_function(move |_, (this, offset): (Value, i32)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.final_offset = offset;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSortWorldOffset",
        lua.create_function(
            move |_, (this, x, y, z): (Value, f32, Option<f32>, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let off = [
                    check_finite(x, "AnimState:SetSortWorldOffset.x")?,
                    check_finite_opt(y, 0.0, "AnimState:SetSortWorldOffset.y")?,
                    check_finite_opt(z, 0.0, "AnimState:SetSortWorldOffset.z")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.sort_world_offset = off;
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetOrientation",
        lua.create_function(move |_, (this, orientation): (Value, i32)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.orientation = orientation;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetScale",
        lua.create_function(
            move |_, (this, x, y, z): (Value, f32, Option<f32>, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let sx = check_finite(x, "AnimState:SetScale.x")?;
                let sy = check_finite_opt(y, sx, "AnimState:SetScale.y")?;
                let sz = check_finite_opt(z, 1.0, "AnimState:SetScale.z")?;
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.scale = [sx, sy, sz];
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetBloomEffectHandle",
        lua.create_function(move |_, (this, handle): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.bloom_handle = handle;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "ClearBloomEffectHandle",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.bloom_handle.clear();
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSymbolBloom",
        lua.create_function(move |_, (this, sym, handle): (Value, String, Option<String>)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.symbol_blooms.insert(sym, handle.unwrap_or_default());
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "ClearSymbolBloom",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.symbol_blooms.remove(&sym);
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSkin",
        lua.create_function(
            move |_, (this, skin_build, default_build): (Value, String, Option<String>)| {
                let guid = extract_guid(&this)?;
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.skin_build = if skin_build.is_empty() {
                        None
                    } else {
                        Some(skin_build)
                    };
                    if let Some(def) = default_build {
                        if a.build.is_empty() {
                            a.build = def;
                        }
                    }
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSaturation",
        lua.create_function(move |_, (this, v): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(v, "AnimState:SetSaturation")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.saturation = val;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetHue",
        lua.create_function(move |_, (this, v): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(v, "AnimState:SetHue")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.hue = val;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetBrightness",
        lua.create_function(move |_, (this, v): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(v, "AnimState:SetBrightness")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.brightness = val;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "OverrideBrightness",
        lua.create_function(move |_, (this, v): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(v, "AnimState:OverrideBrightness")?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.brightness = val;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetHaunted",
        lua.create_function(move |_, (this, enabled): (Value, bool)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.haunted = enabled;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetCurrentFacing",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).map_or(0_i64, |a| a.facing as i64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "MakeFacingDirty",
        lua.create_function(move |_, this: Value| {
            let _guid = extract_guid(&this)?;
            let _store = lock_entities(&e)?;
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetSymbolPosition",
        lua.create_function(
            move |_, (this, _sym, ox, oy, oz): (Value, String, Option<f32>, Option<f32>, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let dx = check_finite_opt(ox, 0.0, "AnimState:GetSymbolPosition.x")?;
                let dy = check_finite_opt(oy, 0.0, "AnimState:GetSymbolPosition.y")?;
                let dz = check_finite_opt(oz, 0.0, "AnimState:GetSymbolPosition.z")?;
                let store = lock_entities(&e)?;
                let [wx, wy, wz] = store.get_world_position(guid);
                Ok(((wx + dx) as f64, (wy + dy) as f64, (wz + dz) as f64))
            },
        )?,
    )?;

    proto.set(
        "GetVisualBB",
        lua.create_function(|_, _this: Value| Ok((-1.0_f64, -1.0_f64, 1.0_f64, 1.0_f64)))?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "BuildHasSymbol",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_anim_ref(&store, guid).is_some_and(|a| a.override_symbols.contains_key(&sym)))
        })?,
    )?;

    proto.set(
        "CompareSymbolBuilds",
        lua.create_function(
            |_, (_this, _sym, build_a, build_b): (Value, String, String, String)| {
                Ok(build_a == build_b)
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetRayTestOnBB",
        lua.create_function(move |_, (this, enable): (Value, bool)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.ray_test_on_bb = enable;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "UsePointFiltering",
        lua.create_function(move |_, (this, enable): (Value, bool)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.point_filtering = enable;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetInheritsSortKey",
        lua.create_function(move |_, (this, enable): (Value, bool)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(a) = ensure_anim_mut(&mut store, guid) {
                a.inherits_sort_key = enable;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetErosionParams",
        lua.create_function(
            move |_, (this, p0, p1, p2): (Value, f32, Option<f32>, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let params = [
                    check_finite(p0, "AnimState:SetErosionParams.p0")?,
                    check_finite_opt(p1, 0.0, "AnimState:SetErosionParams.p1")?,
                    check_finite_opt(p2, 0.0, "AnimState:SetErosionParams.p2")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.erosion_params = params;
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetFloatParams",
        lua.create_function(
            move |_, (this, p0, p1, p2): (Value, f32, Option<f32>, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let params = [
                    check_finite(p0, "AnimState:SetFloatParams.p0")?,
                    check_finite_opt(p1, 0.0, "AnimState:SetFloatParams.p1")?,
                    check_finite_opt(p2, 0.0, "AnimState:SetFloatParams.p2")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(a) = ensure_anim_mut(&mut store, guid) {
                    a.float_params = params;
                }
                Ok(())
            },
        )?,
    )?;

    proto.set(
        "SetOceanBlendParams",
        lua.create_function(|_, (_this, v): (Value, Option<f32>)| {
            let _ = check_finite_opt(v, 0.0, "AnimState:SetOceanBlendParams")?;
            Ok(())
        })?,
    )?;

    proto.set(
        "SetClientsideBuildOverride",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    proto.set(
        "SetClientSideBuildOverrideFlag",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSymbolMultColour",
        lua.create_function(
            move |_, (this, sym, r, g, b, a): (Value, String, f32, f32, f32, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let col = [
                    check_finite(r, "AnimState:SetSymbolMultColour.r")?,
                    check_finite(g, "AnimState:SetSymbolMultColour.g")?,
                    check_finite(b, "AnimState:SetSymbolMultColour.b")?,
                    check_finite_opt(a, 1.0, "AnimState:SetSymbolMultColour.a")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                    anim.symbol_mult_colours.insert(sym, col);
                }
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetSymbolMultColour",
        lua.create_function(move |_, (this, sym): (Value, String)| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let c = get_anim_ref(&store, guid)
                .and_then(|a| a.symbol_mult_colours.get(&sym).copied())
                .unwrap_or([1.0, 1.0, 1.0, 1.0]);
            Ok((c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetSymbolAddColour",
        lua.create_function(
            move |_, (this, sym, r, g, b, a): (Value, String, f32, f32, f32, Option<f32>)| {
                let guid = extract_guid(&this)?;
                let col = [
                    check_finite(r, "AnimState:SetSymbolAddColour.r")?,
                    check_finite(g, "AnimState:SetSymbolAddColour.g")?,
                    check_finite(b, "AnimState:SetSymbolAddColour.b")?,
                    check_finite_opt(a, 0.0, "AnimState:SetSymbolAddColour.a")?,
                ];
                let mut store = lock_entities(&e)?;
                if let Some(anim) = ensure_anim_mut(&mut store, guid) {
                    anim.symbol_add_colours.insert(sym, col);
                }
                Ok(())
            },
        )?,
    )?;

    proto.set(
        "SetSymbolSaturation",
        lua.create_function(|_, (_this, _sym, v): (Value, String, f32)| {
            let _ = check_finite(v, "AnimState:SetSymbolSaturation")?;
            Ok(())
        })?,
    )?;

    proto.set(
        "SetSymbolHue",
        lua.create_function(|_, (_this, _sym, v): (Value, String, f32)| {
            let _ = check_finite(v, "AnimState:SetSymbolHue")?;
            Ok(())
        })?,
    )?;

    proto.set(
        "SetSymbolBrightness",
        lua.create_function(|_, (_this, _sym, v): (Value, String, f32)| {
            let _ = check_finite(v, "AnimState:SetSymbolBrightness")?;
            Ok(())
        })?,
    )?;

    proto.set(
        "AssignItemSkins",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    proto.set(
        "OverrideShade",
        lua.create_function(|_, (_this, v): (Value, f32)| {
            let _ = check_finite(v, "AnimState:OverrideShade")?;
            Ok(())
        })?,
    )?;

    proto.set(
        "UseHeadHatExchange",
        lua.create_function(|_, (_this, _enable): (Value, Option<bool>)| Ok(()))?,
    )?;

    proto.set(
        "GetHistoryData",
        lua.create_function(|lua, _this: Value| lua.create_table())?,
    )?;

    proto.set(
        "SetErosionParallax",
        lua.create_function(|_, (_this, v): (Value, Option<f32>)| {
            let _ = check_finite_opt(v, 0.0, "AnimState:SetErosionParallax")?;
            Ok(())
        })?,
    )?;

    proto.set(
        "SetForceSinglePass",
        lua.create_function(|_, (_this, _enable): (Value, Option<bool>)| Ok(()))?,
    )?;

    proto.set(
        "SetHatOffset",
        lua.create_function(|_, (_this, x, y): (Value, f32, Option<f32>)| {
            let _ = check_finite(x, "AnimState:SetHatOffset.x")?;
            let _ = check_finite_opt(y, 0.0, "AnimState:SetHatOffset.y")?;
            Ok(())
        })?,
    )?;

    // Client UI AnimState shader/lighting/bounds methods used by official widgets/screens
    // (PlayerHud, Leafcanopy, Controls, StatusDisplays, Badges).
    for noop_method in [
        "SetDefaultEffectHandle",
        "SetUILightParams",
        "UseColourCube",
        "SetWorldSpaceAmbientLightPos",
    ] {
        proto.set(
            noop_method,
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
    }
    proto.set(
        "GetVisualBB",
        lua.create_function(|_, _this: Value| Ok((-32.0_f64, -32.0_f64, 32.0_f64, 32.0_f64)))?,
    )?;

    Ok(())
}

fn install_sound_emitter(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "SoundEmitter")?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "PlaySound",
        lua.create_function(
            move |_,
                  (this, path, name, volume, _ispredicted): (
                Value,
                String,
                Option<String>,
                Option<f32>,
                Option<bool>,
            )| {
                let guid = extract_guid(&this)?;
                let vol = check_non_neg_finite(
                    volume.unwrap_or(1.0),
                    "SoundEmitter:PlaySound.volume",
                )?;
                let mut store = lock_entities(&e)?;
                let pos = store.get_world_position(guid);
                let mult = if let Some(s) = ensure_sound_mut(&mut store, guid) {
                    if let Some(ref key) = name {
                        s.playing.insert(
                            key.clone(),
                            PlayingSoundInfo {
                                path: path.clone(),
                                name: key.clone(),
                                volume: vol,
                                params: HashMap::new(),
                            },
                        );
                    }
                    s.volume_mult
                } else {
                    return Ok(());
                };
                store.push_sound_event(SoundEventRecord {
                    guid,
                    path,
                    name,
                    volume: vol * mult,
                    pos,
                    is_kill: false,
                });
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "PlaySoundWithParams",
        lua.create_function(
            move |_, (this, path, params_val, name): (Value, String, Option<Value>, Option<String>)| {
                let guid = extract_guid(&this)?;
                let mut params = HashMap::new();
                if let Some(Value::Table(tbl)) = params_val {
                    for pair in tbl.pairs::<String, f32>() {
                        let (k, v) = pair?;
                        params.insert(k, check_finite(v, "SoundEmitter:PlaySoundWithParams.param")?);
                    }
                }
                let mut store = lock_entities(&e)?;
                let pos = store.get_world_position(guid);
                let mult = if let Some(s) = ensure_sound_mut(&mut store, guid) {
                    if let Some(ref key) = name {
                        s.playing.insert(
                            key.clone(),
                            PlayingSoundInfo {
                                path: path.clone(),
                                name: key.clone(),
                                volume: 1.0,
                                params,
                            },
                        );
                    }
                    s.volume_mult
                } else {
                    return Ok(());
                };
                store.push_sound_event(SoundEventRecord {
                    guid,
                    path,
                    name,
                    volume: mult,
                    pos,
                    is_kill: false,
                });
                Ok(())
            },
        )?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "KillSound",
        lua.create_function(move |_, (this, name): (Value, String)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            let pos = store.get_world_position(guid);
            if let Some(s) = ensure_sound_mut(&mut store, guid) {
                s.playing.remove(&name);
            } else {
                return Ok(());
            }
            store.push_sound_event(SoundEventRecord {
                guid,
                path: String::new(),
                name: Some(name),
                volume: 0.0,
                pos,
                is_kill: true,
            });
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "KillAllSounds",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            let pos = store.get_world_position(guid);
            let killed: Vec<String> = if let Some(s) = ensure_sound_mut(&mut store, guid) {
                s.playing.drain().map(|(k, _)| k).collect()
            } else {
                return Ok(());
            };
            for name in killed {
                store.push_sound_event(SoundEventRecord {
                    guid,
                    path: String::new(),
                    name: Some(name),
                    volume: 0.0,
                    pos,
                    is_kill: true,
                });
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "PlayingSound",
        lua.create_function(move |_, (this, name): (Value, String)| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_sound_ref(&store, guid).is_some_and(|s| s.playing.contains_key(&name)))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetParameter",
        lua.create_function(move |_, (this, name, param, value): (Value, String, String, f32)| {
            let guid = extract_guid(&this)?;
            let val = check_finite(value, "SoundEmitter:SetParameter")?;
            let mut store = lock_entities(&e)?;
            if let Some(s) = ensure_sound_mut(&mut store, guid) {
                if let Some(info) = s.playing.get_mut(&name) {
                    info.params.insert(param, val);
                }
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetVolume",
        lua.create_function(move |_, (this, name, volume): (Value, String, f32)| {
            let guid = extract_guid(&this)?;
            let vol = check_non_neg_finite(volume, "SoundEmitter:SetVolume")?;
            let mut store = lock_entities(&e)?;
            if let Some(s) = ensure_sound_mut(&mut store, guid) {
                if let Some(info) = s.playing.get_mut(&name) {
                    info.volume = vol;
                }
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "OverrideVolumeMultiplier",
        lua.create_function(move |_, (this, mult): (Value, f32)| {
            let guid = extract_guid(&this)?;
            let m = check_non_neg_finite(mult, "SoundEmitter:OverrideVolumeMultiplier")?;
            let mut store = lock_entities(&e)?;
            if let Some(s) = ensure_sound_mut(&mut store, guid) {
                s.volume_mult = m;
            }
            Ok(())
        })?,
    )?;

    proto.set(
        "GetEntity",
        lua.create_function(|lua, this: Value| {
            let guid = extract_guid(&this)?;
            resolve_lua_ent(lua, guid)
        })?,
    )?;

    Ok(())
}

fn install_network(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Network")?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetNetworkID",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_network_ref(&store, guid).map_or(0_i64, |n| n.network_id as i64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetClassifiedTarget",
        lua.create_function(move |_, (this, target): (Value, Option<Value>)| {
            let guid = extract_guid(&this)?;
            let target_guid = match target {
                Some(Value::Nil) | None => None,
                Some(ref v) => Some(extract_guid(v)?),
            };
            let mut store = lock_entities(&e)?;
            if let Some(n) = ensure_network_mut(&mut store, guid) {
                n.classified_target = target_guid;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetUserID",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_network_ref(&store, guid).map_or_else(String::new, |n| n.user_id.clone()))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetClientName",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_network_ref(&store, guid).map_or_else(String::new, |n| n.client_name.clone()))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "IsServerAdmin",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_network_ref(&store, guid).is_some_and(|n| n.is_server_admin))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetPlayerAge",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_network_ref(&store, guid).map_or(1_i64, |n| n.player_age as i64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetPlayerAge",
        lua.create_function(move |_, (this, age): (Value, u32)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(n) = ensure_network_mut(&mut store, guid) {
                n.player_age = age;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "AddUserFlag",
        lua.create_function(move |_, (this, flag): (Value, u64)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(n) = ensure_network_mut(&mut store, guid) {
                n.user_flags |= flag;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "RemoveUserFlag",
        lua.create_function(move |_, (this, flag): (Value, u64)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(n) = ensure_network_mut(&mut store, guid) {
                n.user_flags &= !flag;
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetUserFlags",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            Ok(get_network_ref(&store, guid).map_or(0_i64, |n| n.user_flags as i64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetPlayerColour",
        lua.create_function(move |_, this: Value| {
            let guid = extract_guid(&this)?;
            let store = lock_entities(&e)?;
            let c = get_network_ref(&store, guid).map_or([1.0, 1.0, 1.0, 1.0], |n| n.player_colour);
            Ok((c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64))
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetPlayerEquip",
        lua.create_function(move |_, (this, slot, prefab): (Value, i32, Option<String>)| {
            let guid = extract_guid(&this)?;
            let mut store = lock_entities(&e)?;
            if let Some(n) = ensure_network_mut(&mut store, guid) {
                match prefab {
                    Some(p) if !p.is_empty() => {
                        n.equip.insert(slot, p);
                    }
                    _ => {
                        n.equip.remove(&slot);
                    }
                }
            }
            Ok(())
        })?,
    )?;

    let e = Arc::clone(&bridge.entities);
    proto.set(
        "SetPlayerSkin",
        lua.create_function(move |_, args: MultiValue| {
            let mut iter = args.into_iter();
            let this = iter
                .next()
                .ok_or_else(|| mlua::Error::RuntimeError("Network:SetPlayerSkin missing self".into()))?;
            let guid = extract_guid(&this)?;
            let mut skin = Vec::new();
            for v in iter {
                if let Value::String(s) = v {
                    skin.push(s.to_str()?.to_string());
                } else {
                    skin.push(String::new());
                }
            }
            let mut store = lock_entities(&e)?;
            if let Some(n) = ensure_network_mut(&mut store, guid) {
                n.skin = skin;
            }
            Ok(())
        })?,
    )?;

    proto.set(
        "SetPlayerSkillSelection",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    proto.set(
        "GetEntity",
        lua.create_function(|lua, this: Value| {
            let guid = extract_guid(&this)?;
            resolve_lua_ent(lua, guid)
        })?,
    )?;

    Ok(())
}

fn install_map(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Map")?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetSize",
        lua.create_function(move |_, _this: Value| {
            let g = lock_map(&m)?;
            let (w, h) = g.get_size();
            Ok((w as i64, h as i64))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "SetSize",
        lua.create_function(move |_, (_this, w, h): (Value, u32, u32)| {
            if w > MAX_MAP_DIM || h > MAX_MAP_DIM {
                return Err(mlua::Error::RuntimeError(format!(
                    "Map:SetSize({w}, {h}) exceeds max dimension {MAX_MAP_DIM}"
                )));
            }
            let len = (w as usize)
                .checked_mul(h as usize)
                .filter(|&n| n <= MAX_MAP_TILES)
                .ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "Map:SetSize({w}, {h}) overflows or exceeds max tiles {MAX_MAP_TILES}"
                    ))
                })?;
            let mut g = lock_map(&m)?;
            let scale = g.tile_scale();
            *g = ServerMap::from_raw(w, h, vec![world_tiles::INVALID; len]).with_tile_scale(scale);
            Ok(())
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetTile",
        lua.create_function(move |_, (_this, tx, ty): (Value, i32, i32)| {
            Ok(lock_map(&m)?.get_tile(tx, ty) as i64)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "SetTile",
        lua.create_function(move |_, (_this, tx, ty, id): (Value, i32, i32, u16)| {
            lock_map(&m)?.set_tile(tx, ty, id);
            Ok(())
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "SetTileNodeId",
        lua.create_function(move |_, (_this, tx, ty, node_id): (Value, f64, f64, f64)| {
            if !tx.is_finite()
                || !ty.is_finite()
                || !node_id.is_finite()
                || tx < 0.0
                || ty < 0.0
                || tx > (i32::MAX as f64)
                || ty > (i32::MAX as f64)
                || node_id < 0.0
                || node_id > (u16::MAX as f64)
            {
                return Ok(());
            }
            let mut g = lock_map(&m)?;
            let (w, h) = g.get_size();
            let (ux, uy) = (tx.floor() as u32, ty.floor() as u32);
            if ux < w && uy < h {
                g.set_node_id(ux as i32, uy as i32, node_id.floor() as u16);
            }
            Ok(())
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetTileNodeId",
        lua.create_function(move |_, (_this, tx, ty): (Value, f64, f64)| {
            if !tx.is_finite()
                || !ty.is_finite()
                || tx < 0.0
                || ty < 0.0
                || tx > (u32::MAX as f64)
                || ty > (u32::MAX as f64)
            {
                return Ok(0_i64);
            }
            let g = lock_map(&m)?;
            let (w, h) = g.get_size();
            let (ux, uy) = (tx.floor() as u32, ty.floor() as u32);
            if ux >= w || uy >= h {
                return Ok(0_i64);
            }
            let (cx, cz) = g.tile_to_world_center(ux, uy);
            Ok(g.get_node_id_at_point(cx, 0.0, cz) as i64)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetTileAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            Ok(lock_map(&m)?.get_tile_at_point(x, y, z) as i64)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetTileCoordsAtPoint",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            let g = lock_map(&m)?;
            match g.world_to_tile(x, z) {
                Some((tx, ty)) => Ok((tx as i64, ty as i64)),
                None => Ok((-1_i64, -1_i64)),
            }
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetTileXYAtPoint",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            let g = lock_map(&m)?;
            match g.world_to_tile(x, z) {
                Some((tx, ty)) => Ok((tx as i64, ty as i64)),
                None => Ok((-1_i64, -1_i64)),
            }
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetTileCenterPoint",
        lua.create_function(
            move |_, (_this, a, b, c): (Value, f32, f32, Option<f32>)| {
                let g = lock_map(&m)?;
                if let Some(z) = c {
                    // Official 3-arg overload: `Map:GetTileCenterPoint(x, y, z)`.
                    let (w, h) = g.get_size();
                    let scale = g.tile_scale().max(1e-4);
                    if let Some((tx, ty)) = world_to_tile_math(w, h, scale, a, z) {
                        let (cx, cz) = g.tile_to_world_center(tx, ty);
                        return Ok((cx as f64, 0.0_f64, cz as f64));
                    }
                    let cx = (a / scale).floor() * scale + scale * 0.5;
                    let cz = (z / scale).floor() * scale + scale * 0.5;
                    return Ok((cx as f64, 0.0_f64, cz as f64));
                }
                // 2-arg tile-index overload: `Map:GetTileCenterPoint(tx, ty)`.
                if a < 0.0 || b < 0.0 || !a.is_finite() || !b.is_finite() {
                    return Ok((0.0_f64, 0.0_f64, 0.0_f64));
                }
                let (cx, cz) = g.tile_to_world_center(a as u32, b as u32);
                Ok((cx as f64, 0.0_f64, cz as f64))
            },
        )?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetPointAtTile",
        lua.create_function(move |_, (_this, tx, ty): (Value, f32, f32)| {
            if tx < 0.0 || ty < 0.0 || !tx.is_finite() || !ty.is_finite() {
                return Ok((0.0_f64, 0.0_f64, 0.0_f64));
            }
            let (cx, cz) = lock_map(&m)?.tile_to_world_center(tx as u32, ty as u32);
            Ok((cx as f64, 0.0_f64, cz as f64))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsPassableAtPoint",
        lua.create_function(
            move |_,
                  (_this, x, y, z, allow_water, exclude_boats): (
                Value,
                f32,
                f32,
                f32,
                Option<bool>,
                Option<bool>,
            )| {
                Ok(lock_map(&m)?.is_passable_at_point(
                    x,
                    y,
                    z,
                    allow_water.unwrap_or(false),
                    exclude_boats.unwrap_or(false),
                ))
            },
        )?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsAboveGroundAtPoint",
        lua.create_function(
            move |_, (_this, x, y, z, allow_water): (Value, f32, f32, f32, Option<bool>)| {
                Ok(lock_map(&m)?.is_above_ground_at_point(x, y, z, allow_water.unwrap_or(false)))
            },
        )?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsVisualGroundAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            Ok(lock_map(&m)?.is_visual_ground_at_point(x, y, z))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsOceanAtPoint",
        lua.create_function(
            move |_, (_this, x, y, z, allow_boats): (Value, f32, f32, f32, Option<bool>)| {
                Ok(lock_map(&m)?.is_ocean_at_point(x, y, z, allow_boats.unwrap_or(false)))
            },
        )?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsOceanTileAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            Ok(lock_map(&m)?.is_ocean_tile_at_point(x, y, z))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsLandTileAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            let tile = lock_map(&m)?.get_tile_at_point(x, y, z);
            Ok(is_land_tile(tile))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsValidTileAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            let tile = lock_map(&m)?.get_tile_at_point(x, y, z);
            Ok(tile != world_tiles::INVALID)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsPointNearHole",
        lua.create_function(
            move |_, (_this, x, y, z, radius): (Value, f32, f32, f32, Option<f32>)| {
                let g = lock_map(&m)?;
                let r = radius.unwrap_or(0.5);
                for (dx, dz) in [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                    let t = g.get_tile_at_point(x + dx, y, z + dz);
                    if t == world_tiles::INVALID || is_ocean_tile(t) {
                        return Ok(true);
                    }
                }
                Ok(false)
            },
        )?,
    )?;

    proto.set(
        "GetPlatformAtPoint",
        lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "CanDeployAtPoint",
        lua.create_function(
            move |_,
                  (_this, x, _y, z, _recipe, _rot, spacing): (
                Value,
                f32,
                f32,
                f32,
                Option<Value>,
                Option<f32>,
                Option<f32>,
            )| {
                Ok(lock_map(&m)?.can_deploy_at_point(x, z, spacing.unwrap_or(0.0)))
            },
        )?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetNodeIdAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            Ok(lock_map(&m)?.get_node_id_at_point(x, y, z) as i64)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetNavAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            Ok(lock_map(&m)?.get_nav_at_point(x, y, z) as i64)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "SetFromString",
        lua.create_function(move |_, (_this, encoded): (Value, String)| {
            let mut g = lock_map(&m)?;
            let (w, h) = g.get_size();
            if w == 0 || h == 0 {
                return Ok(false);
            }
            if let Ok(tiles) = decode_vrsn_tiles(&encoded, w, h) {
                let scale = g.tile_scale();
                *g = ServerMap::from_raw(w, h, tiles).with_tile_scale(scale);
                return Ok(true);
            }
            Ok(false)
        })?,
    )?;

    proto.set(
        "SetFromStringLegacy",
        lua.create_function(|_, (_this, _encoded): (Value, String)| Ok(true))?,
    )?;

    proto.set(
        "SetMapDataFromString",
        lua.create_function(|_, (_this, _encoded): (Value, String)| Ok(true))?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "SetNodeIdTileMapFromString",
        lua.create_function(move |_, (_this, encoded): (Value, String)| {
            let mut g = lock_map(&m)?;
            let (w, h) = g.get_size();
            if let Ok(ids) = decode_vrsn_tiles(&encoded, w, h) {
                g.set_node_id_map(ids);
                return Ok(true);
            }
            Ok(false)
        })?,
    )?;

    proto.set(
        "RepopulateNodeIdTileMap",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    proto.set(
        "SetNavSize",
        lua.create_function(|_, (_this, _w, _h): (Value, u32, u32)| Ok(()))?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "SetNavFromString",
        lua.create_function(move |_, (_this, encoded): (Value, String)| {
            let mut g = lock_map(&m)?;
            let (w, h) = g.get_size();
            if let Ok(nav) = decode_vrsn_tiles(&encoded, w, h) {
                g.set_nav_map(nav);
                return Ok(true);
            }
            Ok(false)
        })?,
    )?;

    proto.set(
        "ResetVisited",
        lua.create_function(|_, _this: Value| Ok(()))?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetStringEncode",
        lua.create_function(move |_, _this: Value| {
            let g = lock_map(&m)?;
            let (w, h) = g.get_size();
            if w == 0 || h == 0 {
                return Ok(String::new());
            }
            encode_vrsn_tiles(w, h, g.tiles())
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))
        })?,
    )?;

    proto.set(
        "GetDataStringEncode",
        lua.create_function(|_, _this: Value| Ok(String::new()))?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetNavStringEncode",
        lua.create_function(move |_, _this: Value| {
            let g = lock_map(&m)?;
            let (w, h) = g.get_size();
            if w == 0 || h == 0 {
                return Ok(String::new());
            }
            let mut nav = Vec::with_capacity((w as usize).saturating_mul(h as usize));
            for ty in 0..h {
                for tx in 0..w {
                    let (cx, cz) = g.tile_to_world_center(tx, ty);
                    nav.push(g.get_nav_at_point(cx, 0.0, cz));
                }
            }
            encode_vrsn_tiles(w, h, &nav).map_err(|e| mlua::Error::RuntimeError(e.to_string()))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetNodeIdTileMapStringEncode",
        lua.create_function(move |_, _this: Value| {
            let g = lock_map(&m)?;
            let (w, h) = g.get_size();
            if w == 0 || h == 0 {
                return Ok(String::new());
            }
            let mut ids = Vec::with_capacity((w as usize).saturating_mul(h as usize));
            for ty in 0..h {
                for tx in 0..w {
                    let (cx, cz) = g.tile_to_world_center(tx, ty);
                    ids.push(g.get_node_id_at_point(cx, 0.0, cz));
                }
            }
            encode_vrsn_tiles(w, h, &ids).map_err(|e| mlua::Error::RuntimeError(e.to_string()))
        })?,
    )?;

    proto.set("Finalize", lua.create_function(|_, _this: Value| Ok(()))?)?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetWorldSize",
        lua.create_function(move |_, _this: Value| {
            let g = lock_map(&m)?;
            let (w, h) = g.get_size();
            Ok((w.max(h) as f64) * (g.tile_scale() as f64))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsInMapBounds",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            Ok(lock_map(&m)?.world_to_tile(x, z).is_some())
        })?,
    )?;

    // Headless ocean minimap shader parameter no-ops preserved from MapHandle.
    proto.set("SetMinimapOceanEdgeColor0", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeParams0", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeColor1", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeParams1", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeShadowColor", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeShadowParams", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeFadeParams", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanEdgeNoiseParams", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanTextureBlurParameters", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetMinimapOceanMaskBlurParameters", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOceanEnabled", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOceanTextureBlurParameters", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOceanNoiseParameters0", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOceanNoiseParameters1", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOceanNoiseParameters2", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetWaterfallFadeParameters", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetWaterfallNoiseParameters0", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetWaterfallNoiseParameters1", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("DoDynamicTileConversion", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    let m = Arc::clone(&bridge.map);
    proto.set(
        "IsNotValidGroundAtPoint",
        lua.create_function(move |_, (_this, x, y, z): (Value, f32, f32, f32)| {
            Ok(!lock_map(&m)?.is_visual_ground_at_point(x, y, z))
        })?,
    )?;
    let m = Arc::clone(&bridge.map);
    proto.set(
        "CalcPercentOceanTilesAtPoint",
        lua.create_function(
            move |_, (_this, x, _y, z, radius): (Value, f32, f32, f32, f32)| {
                let g = lock_map(&m)?;
                let r = radius.max(0.0);
                let scale = g.tile_scale().max(1e-4);
                let steps = (r / scale).ceil().min(32.0) as i32;
                let r2 = r * r;
                let mut total = 0u32;
                let mut ocean = 0u32;
                for dz in -steps..=steps {
                    for dx in -steps..=steps {
                        let ox = dx as f32 * scale;
                        let oz = dz as f32 * scale;
                        if ox * ox + oz * oz <= r2 {
                            total += 1;
                            if is_ocean_tile(g.get_tile_at_point(x + ox, 0.0, z + oz)) {
                                ocean += 1;
                            }
                        }
                    }
                }
                if total == 0 {
                    Ok(0.0_f64)
                } else {
                    Ok((ocean as f64) / (total as f64))
                }
            },
        )?,
    )?;
    proto.set("DrawLine", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetInstantPhysicsRebuild", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("GetInstantPhysicsRebuild", lua.create_function(|_, _a: MultiValue| Ok(false))?)?;
    // VirtualRoomSet APIs used by newer DST worlds (e.g. playervision/charlie arena/vault checks).
    proto.set("DeclareVirtualRoomSet", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("DeleteVirtualRoomSet", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetVirtualRoomSetBoundingBox", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetVirtualRoomSetBoundingBoxMask", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetVirtualRoomSetIsInLobby", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetVirtualRoomSetOriginInTiles", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetVirtualRoomSetTeleportingInLobbyProhibited", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetVirtualRoomSetTeleportingOutProhibited", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("IsVirtualRoomSetInLobby", lua.create_function(|_, _a: MultiValue| Ok(false))?)?;
    proto.set("IsVirtualRoomSetTeleportingInLobbyProhibited", lua.create_function(|_, _a: MultiValue| Ok(false))?)?;
    proto.set("IsVirtualRoomSetTeleportingOutProhibited", lua.create_function(|_, _a: MultiValue| Ok(false))?)?;
    proto.set("IsPointInVirtualRoomSet", lua.create_function(|_, _a: MultiValue| Ok(false))?)?;
    proto.set("IsTileInVirtualRoomSet", lua.create_function(|_, _a: MultiValue| Ok(false))?)?;
    proto.set("GetVirtualRoomSetBoundingBox", lua.create_function(|_, _a: MultiValue| Ok((0i64, 0i64, 0i64, 0i64)))?)?;
    proto.set("GetVirtualRoomSetOriginInTiles", lua.create_function(|_, _a: MultiValue| Ok((0i64, 0i64)))?)?;
    proto.set("GetVirtualRoomSetHashes", lua.create_function(|lua, _a: MultiValue| lua.create_table())?)?;
    proto.set("GetVirtualRoomSetNameAtPoint", lua.create_function(|_, _a: MultiValue| Ok(Value::Nil))?)?;
    proto.set("GetVirtualRoomSetHashAtPoint", lua.create_function(|_, _a: MultiValue| Ok(Value::Nil))?)?;

    // Native C++ render/setup methods called during gamelogic/world/components/map init.
    proto.set("AddTileCollisionSet", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("AddRenderLayer", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("AddFalloffTexture", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetClearColor", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOceanTextureBlendAmount", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOverlayLerp", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOverlayTexture", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOverlayColor0", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOverlayColor1", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetOverlayColor2", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("AlwaysDrawWaves", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("DoOceanRender", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("SetUndergroundFadeHeight", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;
    proto.set("RetrofitNavGrid", lua.create_function(|_, _a: MultiValue| Ok(()))?)?;

    let m = Arc::clone(&bridge.map);
    let e = Arc::clone(&bridge.entities);
    proto.set(
        "GetEntitiesOnTileAtPoint",
        lua.create_function(
            move |lua,
                  (_this, x, _y, z, must_v, cant_v, oneof_v): (
                Value,
                f32,
                f32,
                f32,
                Option<Value>,
                Option<Value>,
                Option<Value>,
            )| {
                let (w, h, scale, target_tx, target_ty, cx, cz) = {
                    let g = lock_map(&m)?;
                    let (w, h) = g.get_size();
                    let scale = g.tile_scale();
                    let Some((tx, ty)) = g.world_to_tile(x, z) else {
                        return lua.create_table();
                    };
                    let (cx, cz) = g.tile_to_world_center(tx, ty);
                    (w, h, scale, tx, ty, cx, cz)
                };
                let must = read_tag_list(must_v)?;
                let cant = read_tag_list(cant_v)?;
                let oneof = read_tag_list(oneof_v)?;
                let radius = scale * std::f32::consts::FRAC_1_SQRT_2 + 0.05;
                let guids: Vec<u32> = {
                    let mut store = lock_entities(&e)?;
                    store
                        .find_entities(cx, cz, radius, &must, &cant, &oneof)
                        .into_iter()
                        .filter(|&g| {
                            let [px, _, pz] = store.get_world_position(g);
                            world_to_tile_math(w, h, scale, px, pz) == Some((target_tx, target_ty))
                        })
                        .collect()
                };
                let out = lua.create_table_with_capacity(guids.len(), 0)?;
                let ents_opt = match lua.globals().get::<Value>("Ents")? {
                    Value::Table(t) => Some(t),
                    _ => None,
                };
                let mut idx = 1i64;
                for guid in guids {
                    if let Some(ref ents) = ents_opt {
                        let ent = ents.raw_get::<Value>(guid as i64)?;
                        if !ent.is_nil() {
                            out.raw_set(idx, ent)?;
                            idx += 1;
                        }
                    }
                }
                Ok(out)
            },
        )?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "CalcTotalSeeableTiles",
        lua.create_function(move |_, _this: Value| {
            let g = lock_map(&m)?;
            let count = g
                .tiles()
                .iter()
                .filter(|&&t| t != world_tiles::INVALID)
                .count();
            Ok(count as i64)
        })?,
    )?;

    proto.set(
        "IsTileOcean",
        lua.create_function(|_, (_this, tile_id): (Value, u16)| Ok(is_ocean_tile(tile_id)))?,
    )?;

    proto.set(
        "IsTileLandNoDocks",
        lua.create_function(|_, (_this, tile_id): (Value, u16)| Ok(is_land_tile(tile_id)))?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "HasAdjacentLandTile",
        lua.create_function(move |_, (_this, tx, ty): (Value, i32, i32)| {
            let g = lock_map(&m)?;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    if is_land_tile(g.get_tile(tx + dx, ty + dy)) {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetRandomPointsForSite",
        lua.create_function(
            move |lua, (_this, x, z, poly_v, num): (Value, f32, f32, Value, Option<usize>)| {
                let x = check_finite(x, "Map:GetRandomPointsForSite.x")?;
                let z = check_finite(z, "Map:GetRandomPointsForSite.z")?;
                let want = num.unwrap_or(1).min(4096);
                let out_x = lua.create_table()?;
                let out_z = lua.create_table()?;
                if want == 0 {
                    return Ok((out_x, out_z));
                }
                // Parse official DST `poly` (`{{x1, z1}, {x2, z2}, ...}`) or legacy radius.
                let mut poly: Vec<(f32, f32)> = Vec::new();
                let mut fallback_radius: f32 = 8.0;
                match poly_v {
                    Value::Table(tbl) => {
                        let len = tbl.raw_len().min(10_000);
                        for i in 1..=len {
                            if let Ok(Value::Table(pt)) = tbl.raw_get::<Value>(i as i64) {
                                let px = pt
                                    .raw_get::<Option<f32>>(1)?
                                    .or(pt.get::<Option<f32>>("x")?);
                                let pz = pt
                                    .raw_get::<Option<f32>>(2)?
                                    .or(pt.get::<Option<f32>>("y")?)
                                    .or(pt.get::<Option<f32>>("z")?);
                                if let (Some(px), Some(pz)) = (px, pz) {
                                    if px.is_finite() && pz.is_finite() {
                                        poly.push((px, pz));
                                    }
                                }
                            }
                        }
                    }
                    Value::Number(r) if r.is_finite() && r >= 0.0 => fallback_radius = r as f32,
                    Value::Integer(r) if r >= 0 => fallback_radius = r as f32,
                    _ => {}
                }
                let point_in_poly = |px: f32, pz: f32| -> bool {
                    if poly.len() < 3 {
                        return true;
                    }
                    let mut inside = false;
                    let mut j = poly.len() - 1;
                    for i in 0..poly.len() {
                        let (xi, zi) = poly[i];
                        let (xj, zj) = poly[j];
                        let intersect = ((zi > pz) != (zj > pz))
                            && (px < (xj - xi) * (pz - zi) / ((zj - zi) + 1e-12) + xi);
                        if intersect {
                            inside = !inside;
                        }
                        j = i;
                    }
                    inside
                };
                let (min_x, max_x, min_z, max_z) = if poly.len() >= 3 {
                    let mut min_x = f32::INFINITY;
                    let mut max_x = f32::NEG_INFINITY;
                    let mut min_z = f32::INFINITY;
                    let mut max_z = f32::NEG_INFINITY;
                    for &(px, pz) in &poly {
                        min_x = min_x.min(px);
                        max_x = max_x.max(px);
                        min_z = min_z.min(pz);
                        max_z = max_z.max(pz);
                    }
                    (min_x, max_x, min_z, max_z)
                } else {
                    (
                        x - fallback_radius,
                        x + fallback_radius,
                        z - fallback_radius,
                        z + fallback_radius,
                    )
                };
                let span_x = (max_x - min_x).max(1.0);
                let span_z = (max_z - min_z).max(1.0);
                let g = lock_map(&m)?;
                let mut found = 0usize;
                // Deterministic quasi-random sampling inside polygon bounding box.
                let max_samples = want.saturating_mul(64).max(256).min(16_384);
                let mut seed = (x.to_bits() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                    ^ (z.to_bits() as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
                    ^ (want as u64);
                let mut next_u01 = || -> f32 {
                    seed ^= seed >> 12;
                    seed ^= seed << 25;
                    seed ^= seed >> 27;
                    let v = seed.wrapping_mul(0x2545_f491_4f6c_dd1d);
                    ((v >> 40) as f32) / ((1u32 << 24) as f32)
                };
                for _ in 0..max_samples {
                    let px = min_x + next_u01() * span_x;
                    let pz = min_z + next_u01() * span_z;
                    if point_in_poly(px, pz) && g.is_visual_ground_at_point(px, 0.0, pz) {
                        found += 1;
                        out_x.raw_set(found as i64, px as f64)?;
                        out_z.raw_set(found as i64, pz as f64)?;
                        if found >= want {
                            break;
                        }
                    }
                }
                if found < want && g.is_visual_ground_at_point(x, 0.0, z) {
                    while found < want {
                        found += 1;
                        out_x.raw_set(found as i64, x as f64)?;
                        out_z.raw_set(found as i64, z as f64)?;
                    }
                }
                Ok((out_x, out_z))
            },
        )?,
    )?;

    Ok(())
}

fn install_pathfinder(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Pathfinder")?;

    let m = Arc::clone(&bridge.map);
    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "AddWall",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            let map = lock_map(&m)?;
            let mut p = lock_pf(&pf)?;
            p.add_wall_at_point(&map, x, z);
            Ok(())
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "RemoveWall",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            let map = lock_map(&m)?;
            let mut p = lock_pf(&pf)?;
            p.remove_wall_at_point(&map, x, z);
            Ok(())
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "HasWall",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            let map = lock_map(&m)?;
            let p = lock_pf(&pf)?;
            Ok(p.has_wall_at_point(&map, x, z))
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "SubmitSearch",
        lua.create_function(
            move |_,
                  (_this, x1, _y1, z1, x2, _y2, z2, _data): (
                Value,
                f32,
                f32,
                f32,
                f32,
                f32,
                f32,
                Option<Value>,
            )| {
                if !x1.is_finite() || !z1.is_finite() || !x2.is_finite() || !z2.is_finite() {
                    return Ok(0_i64);
                }
                let map = lock_map(&m)?;
                let mut p = lock_pf(&pf)?;
                let handle = p.submit_search(&map, (x1, z1), (x2, z2), PathFlags::default());
                Ok(handle.0 as i64)
            },
        )?,
    )?;

    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "GetSearchStatus",
        lua.create_function(move |_, (_this, handle_id): (Value, u32)| {
            let p = lock_pf(&pf)?;
            let code = match p.get_search_status(PathHandle(handle_id)) {
                Some(PathStatus::Pending) => 0_i64,
                Some(PathStatus::Found) => 1_i64,
                Some(PathStatus::Failed) | None => 2_i64,
            };
            Ok(code)
        })?,
    )?;

    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "GetSearchResult",
        lua.create_function(move |lua, (_this, handle_id): (Value, u32)| {
            let p = lock_pf(&pf)?;
            let Some(pts) = p.get_search_result(PathHandle(handle_id)) else {
                return Ok(Value::Nil);
            };
            let tbl = lua.create_table()?;
            let steps = lua.create_table_with_capacity(pts.len(), 0)?;
            for (i, &(x, z)) in pts.iter().enumerate() {
                let step = lua.create_table()?;
                step.raw_set("x", x as f64)?;
                step.raw_set("y", 0.0_f64)?;
                step.raw_set("z", z as f64)?;
                steps.raw_set((i + 1) as i64, step)?;
            }
            tbl.raw_set("steps", steps)?;
            Ok(Value::Table(tbl))
        })?,
    )?;

    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "KillSearch",
        lua.create_function(move |_, (_this, handle_id): (Value, u32)| {
            let mut p = lock_pf(&pf)?;
            p.kill_search(PathHandle(handle_id));
            Ok(())
        })?,
    )?;

    let m = Arc::clone(&bridge.map);
    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "IsClear",
        lua.create_function(
            move |_, (_this, x1, _y1, z1, x2, _y2, z2): (Value, f32, f32, f32, f32, f32, f32)| {
                if !x1.is_finite() || !z1.is_finite() || !x2.is_finite() || !z2.is_finite() {
                    return Ok(false);
                }
                let map = lock_map(&m)?;
                let mut p = lock_pf(&pf)?;
                let handle = p.submit_search(&map, (x1, z1), (x2, z2), PathFlags::default());
                let clear = p.get_search_status(handle) == Some(PathStatus::Found);
                p.kill_search(handle);
                Ok(clear)
            },
        )?,
    )?;

    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "SetMaxSearchSteps",
        lua.create_function(move |_, (_this, steps): (Value, usize)| {
            let mut p = lock_pf(&pf)?;
            p.set_max_steps(steps);
            Ok(())
        })?,
    )?;

    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "GetMaxSearchSteps",
        lua.create_function(move |_, _this: Value| {
            let p = lock_pf(&pf)?;
            Ok(p.max_steps() as i64)
        })?,
    )?;

    let pf = Arc::clone(&bridge.pathfinder);
    proto.set(
        "GetNumActiveSearches",
        lua.create_function(move |_, _this: Value| {
            let p = lock_pf(&pf)?;
            Ok(p.active_search_count() as i64)
        })?,
    )?;

    // Preserve extra PathfinderHandle methods from server_env.rs.
    let m = Arc::clone(&bridge.map);
    proto.set(
        "GetPathTileIndexFromPoint",
        lua.create_function(move |_, (_this, x, _y, z): (Value, f32, f32, f32)| {
            let map = lock_map(&m)?;
            let (w, _) = map.get_size();
            match map.world_to_tile(x, z) {
                Some((tx, ty)) => Ok((ty * w + tx) as i64),
                None => Ok(-1_i64),
            }
        })?,
    )?;

    proto.set(
        "AddStaticHoppablePlatform",
        lua.create_function(|_, _a: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "RemoveStaticHoppablePlatform",
        lua.create_function(|_, _a: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "HasStaticHoppablePlatform",
        lua.create_function(|_, _a: MultiValue| Ok(false))?,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Table;
    use crate::entity_store::make_component_instance;
    use crate::save_loader::PersistentStore;
    use crate::server_env::{DedicatedServerConfig, ServerRuntimeState};
    use opendst_world::components::NativeComponentKind;
    use opendst_world::netvars::NetVarStore;
    use opendst_world::world::ShardKind;

    fn make_bridge() -> (Lua, SimWorldBridge) {
        let lua = Lua::new();
        let cfg = DedicatedServerConfig {
            shard_kind: ShardKind::Master,
            shard_id: "1".to_string(),
            session_id: "sess".to_string(),
            world_save_lua: "return {}".to_string(),
            world_name: "test".to_string(),
            seed: 42,
        };
        let entities = Arc::new(Mutex::new(EntityStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(
            8,
            8,
            vec![world_tiles::DIRT; 64],
        )));
        let pathfinder = Arc::new(Mutex::new(Pathfinder::new()));
        let netvars = Arc::new(Mutex::new(NetVarStore::new()));
        let state = Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg)));
        let store = PersistentStore::new();
        let bridge = SimWorldBridge::new(entities, map, pathfinder, netvars, state, store);
        lua.globals()
            .set("Ents", lua.create_table().unwrap())
            .unwrap();
        install_anim_sound_net(&lua, &bridge).unwrap();
        (lua, bridge)
    }

    fn spawn_lua_entity(lua: &Lua, bridge: &SimWorldBridge) -> u32 {
        let guid = {
            let mut s = lock_entities(&bridge.entities).unwrap();
            let g = s.create_entity().unwrap();
            s.mark_component(g, NativeComponentKind::Transform);
            let net_id = s.alloc_network_id();
            let rec = s.get_mut(g).unwrap();
            rec.anim = Some(AnimStateData::default());
            rec.sound = Some(SoundEmitterData::default());
            let mut net = NetworkData::default();
            net.network_id = net_id;
            net.user_id = "KU_test".to_string();
            net.client_name = "Wilson".to_string();
            net.is_server_admin = true;
            rec.network = Some(net);
            g
        };
        let ents: Table = lua.globals().get("Ents").unwrap();
        let inst = lua.create_table().unwrap();
        inst.set("GUID", guid as i64).unwrap();
        inst.set(
            "AnimState",
            make_component_instance(lua, "AnimState", guid).unwrap(),
        )
        .unwrap();
        inst.set(
            "SoundEmitter",
            make_component_instance(lua, "SoundEmitter", guid).unwrap(),
        )
        .unwrap();
        inst.set(
            "Network",
            make_component_instance(lua, "Network", guid).unwrap(),
        )
        .unwrap();
        ents.raw_set(guid as i64, inst).unwrap();
        guid
    }

    #[test]
    fn anim_state_playback_queue_dispatch_and_nan_guard() {
        let (lua, bridge) = make_bridge();
        let g = spawn_lua_entity(&lua, &bridge);

        lua.load(format!(
            r#"
            EVENTS = {{}}
            function PushEntityEvent(guid, ev)
                table.insert(EVENTS, {{ guid = guid, ev = ev }})
            end
            local a = Ents[{g}].AnimState
            a:SetBank("wilson")
            a:SetBuild("wilson")
            assert(a:GetCurrentBankName() == "wilson")
            assert(a:GetBuild() == "wilson")
            assert(a:GetBankHash() == a:GetBankHash() and a:GetBankHash() > 0)

            a:PlayAnimation("chop_pre", false)
            a:PushAnimation("chop_pst", false)
            assert(not a:AnimDone())
            assert(a:IsCurrentAnimation("chop_pre"))
            a:SetTime(0.6)
            assert(a:GetCurrentAnimationTime() >= 0.59)
            a:SetMultColour(0.5, 0.25, 0.75, 0.9)
            local r, g, b, al = a:GetMultColour()
            assert(math.abs(r - 0.5) < 1e-4 and math.abs(al - 0.9) < 1e-4)
            a:OverrideSymbol("swap_object", "axe", "swap_axe")
            assert(a:GetSymbolOverride("swap_object") == "swap_axe")
            a:ClearOverrideSymbol("swap_object")
            assert(a:GetSymbolOverride("swap_object") == nil)
            a:SetSkin("wilson_formal", "wilson")
            assert(a:GetSkinBuild() == "wilson_formal")
            assert(a:IsSkinBuild("wilson_formal"))

            -- Non-finite values must be rejected cleanly.
            local ok = pcall(function() a:SetMultColour(0/0, 1, 1, 1) end)
            assert(not ok, "NaN SetMultColour must error")
            "#
        ))
        .exec()
        .unwrap();

        let d1 = tick_animations_and_dispatch(&lua, &bridge.entities, 0.1, false).unwrap();
        assert_eq!(d1, 1);
        let d2 = tick_animations_and_dispatch(&lua, &bridge.entities, 1.0, true).unwrap();
        assert_eq!(d2, 0, "sim_paused should freeze animation");
        let d3 = tick_animations_and_dispatch(&lua, &bridge.entities, 1.0, false).unwrap();
        assert_eq!(d3, 2, "expected animover + animqueueover");

        let ok: bool = lua
            .load(format!(
                r#"
                assert(#EVENTS == 3)
                assert(EVENTS[1].guid == {g} and EVENTS[1].ev == "animover")
                assert(EVENTS[2].guid == {g} and EVENTS[2].ev == "animover")
                assert(EVENTS[3].guid == {g} and EVENTS[3].ev == "animqueueover")
                assert(Ents[{g}].AnimState:AnimDone())
                assert(Ents[{g}].AnimState:IsCurrentAnimation("chop_pst"))
                return true
                "#
            ))
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn anim_state_fast_forward_and_monkey_patch() {
        let (lua, bridge) = make_bridge();
        let g = spawn_lua_entity(&lua, &bridge);

        let ok: bool = lua
            .load(format!(
                r#"
                local wrapped = 0
                local _Play = AnimState.PlayAnimation
                function AnimState:PlayAnimation(name, loop)
                    wrapped = wrapped + 1
                    return _Play(self, name, loop)
                end
                local a = Ents[{g}].AnimState
                a:PlayAnimation("run_pre", false)
                a:PushAnimation("run_loop", true)
                a:FastForward(1.0)
                assert(wrapped == 1)
                assert(a:IsCurrentAnimation("run_loop"))
                assert(not a:AnimDone())
                a:Pause()
                a:AnimateWhilePaused(true)
                a:Resume()
                a:SetSymbolMultColour("head", 0.2, 0.3, 0.4, 0.5)
                local r, g, b, al = a:GetSymbolMultColour("head")
                assert(math.abs(r - 0.2) < 1e-4 and math.abs(al - 0.5) < 1e-4)
                return true
                "#
            ))
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn sound_emitter_events_volume_and_network_metadata() {
        let (lua, bridge) = make_bridge();
        let g1 = spawn_lua_entity(&lua, &bridge);
        let g2 = spawn_lua_entity(&lua, &bridge);

        let ok: bool = lua
            .load(format!(
                r#"
                local s = Ents[{g1}].SoundEmitter
                assert(s:GetEntity() == Ents[{g1}])
                s:OverrideVolumeMultiplier(0.5)
                s:PlaySound("dontstarve/wilson/chop", "chop", 0.8)
                assert(s:PlayingSound("chop"))
                s:SetParameter("chop", "intensity", 0.7)
                s:SetVolume("chop", 0.4)
                s:PlaySoundWithParams("dontstarve/common/rain", {{ intensity = 0.9 }}, "rain")
                assert(s:PlayingSound("rain"))
                s:KillSound("chop")
                assert(not s:PlayingSound("chop"))
                s:KillAllSounds()
                assert(not s:PlayingSound("rain"))

                local n = Ents[{g1}].Network
                assert(n:GetEntity() == Ents[{g1}])
                assert(n:GetNetworkID() > 0)
                assert(n:GetUserID() == "KU_test")
                assert(n:GetClientName() == "Wilson")
                assert(n:IsServerAdmin())
                n:SetPlayerAge(12)
                assert(n:GetPlayerAge() == 12)
                n:AddUserFlag(4)
                n:AddUserFlag(1)
                assert(n:GetUserFlags() == 5)
                n:RemoveUserFlag(4)
                assert(n:GetUserFlags() == 1)
                n:SetClassifiedTarget(Ents[{g2}])
                n:SetPlayerEquip(1, "axe")
                n:SetPlayerSkin("wilson_formal", "body_default", "", "", "")
                n:SetPlayerSkillSelection({{}})
                local r, g, b, a = n:GetPlayerColour()
                assert(r == 1 and g == 1 and b == 1 and a == 1)
                return true
                "#
            ))
            .eval()
            .unwrap();
        assert!(ok);

        let store = lock_entities(&bridge.entities).unwrap();
        assert_eq!(store.sound_events.len(), 4);
        assert_eq!(store.sound_events[0].path, "dontstarve/wilson/chop");
        assert!((store.sound_events[0].volume - 0.4).abs() < 1e-4);
        assert!(!store.sound_events[0].is_kill);
        assert!(store.sound_events[2].is_kill);
        assert_eq!(store.sound_events[2].name.as_deref(), Some("chop"));
        assert!(store.sound_events[3].is_kill);
        assert_eq!(store.sound_events[3].name.as_deref(), Some("rain"));
    }

    #[test]
    fn map_and_pathfinder_prototype_monkey_patch_bounds_and_vrsn() {
        let (lua, bridge) = make_bridge();
        let g = spawn_lua_entity(&lua, &bridge);
        {
            let mut s = lock_entities(&bridge.entities).unwrap();
            let (cx, cz) = lock_map(&bridge.map).unwrap().tile_to_world_center(2, 3);
            s.set_position(g, cx, 0.0, cz);
            s.add_tag(g, "tree");
        }

        let ok: bool = lua
            .load(format!(
                r#"
                -- Verify mutable global prototype monkey-patching on _G.Map.
                local set_calls = 0
                local _SetTile = Map.SetTile
                function Map:SetTile(tx, ty, id)
                    set_calls = set_calls + 1
                    return _SetTile(self, tx, ty, id)
                end

                local w, h = Map:GetSize()
                assert(w == 8 and h == 8)
                assert(Map:GetWorldSize() == 32)
                Map:SetTile(1, 1, 201)
                assert(set_calls == 1)
                assert(Map:GetTile(1, 1) == 201)
                assert(Map:IsTileOcean(201))
                assert(not Map:IsTileLandNoDocks(201))
                assert(Map:HasAdjacentLandTile(1, 1))
                assert(Map:CalcTotalSeeableTiles() == 64)

                local encoded = Map:GetStringEncode()
                assert(#encoded > 0)
                Map:SetTile(1, 1, 4)
                assert(Map:SetFromString(encoded))
                assert(Map:GetTile(1, 1) == 201)

                local ok_big = pcall(function() Map:SetSize(5000, 5000) end)
                assert(not ok_big, "Map:SetSize > 4096 must error")

                local cx, _, cz = Map:GetTileCenterPoint(2, 3)
                assert(Map:IsInMapBounds(cx, 0, cz))
                local tx, ty = Map:GetTileXYAtPoint(cx, 0, cz)
                assert(tx == 2 and ty == 3)
                local ents = Map:GetEntitiesOnTileAtPoint(cx, 0, cz, {{ "tree" }})
                assert(#ents == 1 and ents[1] == Ents[{g}])
                local poly = {{{{cx - 8, cz - 8}}, {{cx + 8, cz - 8}}, {{cx + 8, cz + 8}}, {{cx - 8, cz + 8}}}}
                local pxs, pzs = Map:GetRandomPointsForSite(cx, cz, poly, 3)
                assert(#pxs == 3 and #pzs == 3)

                -- Pathfinder checks.
                local sx, _, sz = Map:GetTileCenterPoint(0, 0)
                local gx, _, gz = Map:GetTileCenterPoint(6, 6)
                assert(Pathfinder:IsClear(sx, 0, sz, gx, 0, gz))
                Pathfinder:AddWall(cx, 0, cz)
                assert(Pathfinder:HasWall(cx, 0, cz))
                Pathfinder:RemoveWall(cx, 0, cz)
                assert(not Pathfinder:HasWall(cx, 0, cz))
                Pathfinder:SetMaxSearchSteps(1024)
                assert(Pathfinder:GetMaxSearchSteps() == 1024)
                local h = Pathfinder:SubmitSearch(sx, 0, sz, gx, 0, gz)
                assert(Pathfinder:GetSearchStatus(h) == 1)
                assert(Pathfinder:GetNumActiveSearches() == 1)
                local res = Pathfinder:GetSearchResult(h)
                assert(res and #res.steps >= 2)
                Pathfinder:KillSearch(h)
                assert(Pathfinder:GetNumActiveSearches() == 0)
                return true
                "#
            ))
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn map_get_entities_on_tile_propagates_tag_metatable_errors() {
        let (lua, bridge) = make_bridge();
        let g = spawn_lua_entity(&lua, &bridge);
        {
            let mut s = lock_entities(&bridge.entities).unwrap();
            let (cx, cz) = lock_map(&bridge.map).unwrap().tile_to_world_center(2, 3);
            s.set_position(g, cx, 0.0, cz);
            s.add_tag(g, "tree");
        }

        let ok: bool = lua
            .load(
                r#"
                local cx, _, cz = Map:GetTileCenterPoint(2, 3)
                local bad = setmetatable({ [2] = "sentinel" }, {
                    __index = function(_, k)
                        if k == 1 then
                            error("boom_tag_index")
                        end
                        return nil
                    end,
                })
                local function assert_throws(label, must_t, cant_t, oneof_t)
                    local ok, err = pcall(function()
                        return Map:GetEntitiesOnTileAtPoint(cx, 0, cz, must_t, cant_t, oneof_t)
                    end)
                    assert(not ok, label .. " must propagate tag metatable error")
                    assert(tostring(err):find("boom_tag_index", 1, true),
                        label .. " unexpected error: " .. tostring(err))
                end
                assert_throws("must", bad, nil, nil)
                assert_throws("cant", nil, bad, nil)
                assert_throws("oneof", nil, nil, bad)
                return true
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn per_lua_state_isolation_for_prototype_tables() {
        let (lua_a, bridge_a) = make_bridge();
        let (lua_b, _bridge_b) = make_bridge();

        lua_a.load("Map:SetTile(0, 0, 5)").exec().unwrap();
        let a_tile: i64 = lua_a.load("return Map:GetTile(0, 0)").eval().unwrap();
        let b_tile: i64 = lua_b.load("return Map:GetTile(0, 0)").eval().unwrap();
        assert_eq!(a_tile, 5);
        assert_eq!(b_tile, world_tiles::DIRT as i64);
        assert_eq!(lock_map(&bridge_a.map).unwrap().get_tile(0, 0), 5);
    }
}
