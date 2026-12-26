//! Native DST Entity, 42 `entity:Add*` components, Transform, Physics, Light,
//! Follower, DynamicShadow, MiniMapEntity, VFXEffect, Label, GroundCreep,
//! PostProcessor, UI Widget, and headless visual manager class tables.
//!
//! Strictly per-Lua-state isolated (zero process-global statics). Every target
//! installs explicit literal `.set("MethodName", ...)` entries onto its mutable
//! global prototype table (`_G.Entity`, `_G.Transform`, `_G.Physics`, ...) so
//! official DST scripts (`scripts/entityscript.lua`, `scripts/postprocesseffects.lua`,
//! etc.) can monkey-patch native methods cleanly while `tools/v4_api_coverage.py`
//! attributes coverage accurately.
//!
//! License: LicenseRef-Freeware-Non-Commercial

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, MultiValue, Table, Value};
use opendst_world::components::NativeComponentKind;

use crate::entity_store::{
    attach_to_lua_inst, extract_guid, install_class_table, lock_entities, make_component_instance,
    DynamicShadowData, EntityStore, FollowerData, GroundCreepData, ImageWidgetData, LabelData,
    LightData, LightWatcherData, MiniMapEntityData, NetworkData, PhysicsData, SimWorldBridge,
    TextWidgetData, TransformData, UiTransformData, VfxEffectData,
};
use crate::ui_widgets::{
    ensure_ui_bridge_handles, get_ui_bridge_handles, install_ui_widget_bridge_with_queue,
    ImageWidgetNode, ScissorRect, TextEditWidgetNode, TextWidgetNode, UiAnimNode, UiWidgetGraph,
};

const COLLISION_CBS_REG_KEY: &str = "__opendst_physics_collision_cbs";
const MAX_TAG_ARGS: usize = 256;

/// Per-Lua-state auxiliary metadata for headless visual components and PostProcessor.
#[derive(Default)]
struct EntityBridgeAuxState {
    next_pp_handle: i64,
    pp_bloom_enabled: bool,
    pp_distortion_enabled: bool,
    pp_lunacy_enabled: bool,
    pp_lunacy_intensity: f32,
    pp_effects_enabled: HashMap<i64, bool>,
    pp_colour_modifier: f32,
    pp_distortion_factor: f32,
    pp_overlay_blend: f32,
    aabbs: HashMap<u32, [f32; 6]>,
    next_road_point_count: usize,
    next_layer_handle: i64,
}

impl EntityBridgeAuxState {
    fn alloc_pp_handle(&mut self) -> i64 {
        self.next_pp_handle = self.next_pp_handle.saturating_add(1);
        self.next_pp_handle
    }
}

fn ensure_aux_state(lua: &Lua) {
    if lua.app_data_ref::<EntityBridgeAuxState>().is_none() {
        lua.set_app_data(EntityBridgeAuxState::default());
    }
}

fn with_aux_mut<R>(
    lua: &Lua,
    f: impl FnOnce(&mut EntityBridgeAuxState) -> R,
) -> mlua::Result<R> {
    ensure_aux_state(lua);
    let mut aux = lua
        .app_data_mut::<EntityBridgeAuxState>()
        .ok_or_else(|| mlua::Error::RuntimeError("EntityBridgeAuxState unavailable".to_string()))?;
    Ok(f(&mut aux))
}

fn with_aux_ref<R>(lua: &Lua, f: impl FnOnce(&EntityBridgeAuxState) -> R) -> mlua::Result<R> {
    ensure_aux_state(lua);
    let aux = lua
        .app_data_ref::<EntityBridgeAuxState>()
        .ok_or_else(|| mlua::Error::RuntimeError("EntityBridgeAuxState unavailable".to_string()))?;
    Ok(f(&aux))
}

#[inline]
fn finite_f32(v: f64) -> Option<f32> {
    if v.is_finite() {
        let out = v as f32;
        if out.is_finite() {
            return Some(out);
        }
    }
    None
}

#[inline]
fn finite_or_zero(v: Option<f64>) -> f32 {
    v.and_then(finite_f32).unwrap_or(0.0)
}

fn lookup_lua_ent(lua: &Lua, guid: Option<u32>) -> mlua::Result<Value> {
    let Some(g) = guid else {
        return Ok(Value::Nil);
    };
    if let Value::Table(ents) = lua.globals().get::<Value>("Ents")? {
        return ents.raw_get::<Value>(g as i64);
    }
    Ok(Value::Nil)
}

fn extract_optional_guid(val: &Value) -> mlua::Result<Option<u32>> {
    match val {
        Value::Nil | Value::Boolean(false) => Ok(None),
        other => extract_guid(other).map(Some),
    }
}

fn collect_tag_args(args: MultiValue, skip_self: bool) -> Vec<String> {
    let mut iter = args.into_iter();
    if skip_self {
        let _ = iter.next();
    }
    let Some(first) = iter.next() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match first {
        Value::Table(tbl) => {
            let len = tbl.raw_len().min(MAX_TAG_ARGS);
            for i in 1..=len {
                if let Ok(Value::String(s)) = tbl.raw_get::<Value>(i as i64) {
                    if let Ok(st) = s.to_str() {
                        out.push(st.to_string());
                    }
                }
            }
        }
        other => {
            if let Value::String(s) = other {
                if let Ok(st) = s.to_str() {
                    out.push(st.to_string());
                }
            }
            for item in iter.take(MAX_TAG_ARGS.saturating_sub(1)) {
                if let Value::String(s) = item {
                    if let Ok(st) = s.to_str() {
                        out.push(st.to_string());
                    }
                }
            }
        }
    }
    out
}

fn attach_std_component(
    lua: &Lua,
    entities: &Arc<Mutex<EntityStore>>,
    guid: u32,
    kind: NativeComponentKind,
    class_name: &str,
    init: impl FnOnce(&mut EntityStore, u32),
) -> mlua::Result<Table> {
    {
        let mut store = lock_entities(entities)?;
        if store.mark_component(guid, kind) {
            init(&mut store, guid);
        }
    }
    let comp = make_component_instance(lua, class_name, guid)?;
    attach_to_lua_inst(lua, guid, class_name, &comp)?;
    Ok(comp)
}

fn get_collision_cb_table(lua: &Lua) -> mlua::Result<Table> {
    match lua.named_registry_value::<Value>(COLLISION_CBS_REG_KEY)? {
        Value::Table(t) => Ok(t),
        _ => {
            let t = lua.create_table()?;
            lua.set_named_registry_value(COLLISION_CBS_REG_KEY, t.clone())?;
            Ok(t)
        }
    }
}

fn clear_entity_aux_state(lua: &Lua, guid: u32) -> mlua::Result<()> {
    if let Value::Table(cbs) = lua.named_registry_value::<Value>(COLLISION_CBS_REG_KEY)? {
        cbs.raw_set(guid as i64, Value::Nil)?;
    }
    with_aux_mut(lua, |aux| {
        aux.aabbs.remove(&guid);
    })?;
    Ok(())
}

/// Retires `guid` inside `EntityStore` and removes its UI subtree from
/// `UiWidgetGraph` (releasing all locks before touching netvars or Lua),
/// removes all netvars owned by `guid`, and invokes global `OnRemoveEntity(guid)` once if live.
fn retire_entity_and_notify(
    lua: &Lua,
    entities: &Arc<Mutex<EntityStore>>,
    netvars: &Arc<Mutex<opendst_world::netvars::NetVarStore>>,
    guid: u32,
) -> mlua::Result<()> {
    let was_live = {
        let mut store = lock_entities(entities)?;
        store.retire(guid)
    };
    if let Some(handles) = get_ui_bridge_handles(lua) {
        let mut g = handles
            .graph
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string()))?;
        g.remove_subtree(guid);
    }
    if !was_live {
        return Ok(());
    }
    if let Ok(mut nv) = netvars.lock() {
        nv.remove_entity(guid);
    }
    clear_entity_aux_state(lua, guid)?;
    if let Value::Function(on_remove) = lua.globals().get::<Value>("OnRemoveEntity")? {
        on_remove.call::<()>(guid as i64)?;
    }
    Ok(())
}

fn with_ui_graph_mut<R>(
    lua: &Lua,
    f: impl FnOnce(&mut UiWidgetGraph) -> R,
) -> mlua::Result<Option<R>> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(None);
    };
    let mut g = handles
        .graph
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string()))?;
    Ok(Some(f(&mut g)))
}

fn with_ui_graph_ref<R>(
    lua: &Lua,
    f: impl FnOnce(&UiWidgetGraph) -> R,
) -> mlua::Result<Option<R>> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(None);
    };
    let g = handles
        .graph
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string()))?;
    Ok(Some(f(&g)))
}

fn is_entity_live(entities: &Arc<Mutex<EntityStore>>, guid: u32) -> mlua::Result<bool> {
    Ok(lock_entities(entities)?.is_valid(guid))
}

fn with_live_ui_graph_mut<R>(
    lua: &Lua,
    entities: &Arc<Mutex<EntityStore>>,
    guid: u32,
    f: impl FnOnce(&mut UiWidgetGraph) -> R,
) -> mlua::Result<Option<R>> {
    if !is_entity_live(entities, guid)? {
        return Ok(None);
    }
    with_ui_graph_mut(lua, f)
}

/// Unconditionally retires a native entity and purges its UI subtree, netvars, and aux state
/// (used during failure rollback even when Lua `ent:Remove()` threw). Keeps `Ents[guid]` intact
/// while `OnRemoveEntity(guid)` runs so official `NumEnts` and update registries clean up properly.
/// When `already_decremented_in_lua` is true (e.g. `ent:Remove()` ran `OnRemoveEntity` and
/// cleared `Ents[guid]` before throwing), skips `OnRemoveEntity` and fallback `NumEnts` decrement.
pub(crate) fn force_retire_entity_and_netvars_with_flag(
    lua: &Lua,
    bridge: &SimWorldBridge,
    guid: u32,
    already_decremented_in_lua: bool,
) {
    let was_live = lock_entities(&bridge.entities)
        .map(|mut store| store.retire(guid))
        .unwrap_or(false);
    if let Some(handles) = get_ui_bridge_handles(lua) {
        if let Ok(mut g) = handles.graph.lock() {
            g.remove_subtree(guid);
        }
    }
    if let Ok(mut nv) = bridge.netvars.lock() {
        nv.remove_entity(guid);
    }
    let g_i64 = guid as i64;
    // P2-02 / P2-04: read `had_lua_entry` BEFORE `OnRemoveEntity(guid)` runs, and skip
    // calling `OnRemoveEntity` or fallback decrement if Lua already ran `OnRemoveEntity`
    // for this GUID before throwing.
    let had_lua_entry = lua
        .globals()
        .raw_get::<Value>("Ents")
        .ok()
        .and_then(|v| match v {
            Value::Table(ents) => ents.raw_get::<Value>(g_i64).ok(),
            _ => None,
        })
        .is_some_and(|v| !matches!(v, Value::Nil));
    if was_live {
        let _ = clear_entity_aux_state(lua, guid);
        if !already_decremented_in_lua {
            if let Ok(Value::Function(on_remove)) = lua.globals().get::<Value>("OnRemoveEntity") {
                let _ = on_remove.call::<()>(g_i64);
            }
        }
    }
    for tbl_name in [
        "UpdatingEnts",
        "NewUpdatingEnts",
        "WallUpdatingEnts",
        "NewWallUpdatingEnts",
        "StaticUpdatingEnts",
        "NewStaticUpdatingEnts",
    ] {
        if let Ok(Value::Table(tbl)) = lua.globals().raw_get::<Value>(tbl_name) {
            let _ = tbl.raw_set(g_i64, Value::Nil);
        }
    }
    if let Ok(Value::Table(ents)) = lua.globals().raw_get::<Value>("Ents") {
        let _ = ents.raw_set(g_i64, Value::Nil);
        // Reconcile `NumEnts` only when a failing constructor deleted `Ents[guid]`
        // before throwing without ever invoking `OnRemoveEntity`.
        if was_live && !had_lua_entry && !already_decremented_in_lua {
            if let Ok(Value::Integer(n)) = lua.globals().raw_get::<Value>("NumEnts") {
                let _ = lua.globals().raw_set("NumEnts", (n - 1).max(0));
            } else if let Ok(Value::Number(n)) = lua.globals().raw_get::<Value>("NumEnts") {
                let _ = lua.globals().raw_set("NumEnts", (n - 1.0).max(0.0));
            }
        }
    }
}

/// Resolves summed ancestor yaw rotation (degrees) up to depth 16.
fn world_rotation_deg(store: &EntityStore, guid: u32) -> f32 {
    let mut rot = 0.0_f32;
    let mut cur = Some(guid);
    let mut depth = 0;
    while let Some(g) = cur {
        if depth >= 16 {
            break;
        }
        let Some(rec) = store.get(g) else {
            break;
        };
        if let Some(t) = &rec.transform {
            rot += t.rotation_deg;
        }
        cur = rec.parent;
        depth += 1;
    }
    rot
}

/// Installs `_G.Entity` (all 42 `Add*` + 45 `Entity` methods), `_G.Transform`,
/// `_G.Physics`, `_G.PhysicsWaker`, `_G.Light`, `_G.Follower`, `_G.DynamicShadow`,
/// `_G.MiniMapEntity`, `_G.VFXEffect`, `_G.Label`, `_G.GroundCreep`,
/// `_G.PostProcessor`, `_G.ImageWidget`, `_G.TextWidget`, `_G.UITransform`, and
/// all 22 headless visual-only manager class tables.
pub fn install_entity_bridge(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    ensure_aux_state(lua);
    install_entity(lua, bridge)?;
    install_transform(lua, bridge)?;
    install_physics(lua, bridge)?;
    install_physics_waker(lua, bridge)?;
    install_light(lua, bridge)?;
    install_follower(lua, bridge)?;
    install_dynamic_shadow(lua, bridge)?;
    install_minimap_entity(lua, bridge)?;
    install_vfx_effect(lua, bridge)?;
    install_label(lua, bridge)?;
    install_ground_creep(lua, bridge)?;
    install_post_processor(lua, bridge)?;
    install_image_widget(lua, bridge)?;
    install_text_widget(lua, bridge)?;
    install_ui_transform(lua, bridge)?;
    install_headless_managers(lua, bridge)?;
    let handles = ensure_ui_bridge_handles(lua, Arc::clone(&bridge.entities));
    install_ui_widget_bridge_with_queue(lua, handles.graph, handles.queue)?;
    Ok(())
}

fn install_entity(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Entity")?;

    // --- 42 entity:Add* methods (explicit literals for coverage & monkey-patching) ---
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddTransform",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Transform, "Transform", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.transform.get_or_insert_with(TransformData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddAnimState",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::AnimState, "AnimState", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.anim.get_or_insert_with(Default::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddNetwork",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Network, "Network", |s, g| {
                    let needs_id = s
                        .get(g)
                        .and_then(|r| r.network.as_ref())
                        .is_none_or(|n| n.network_id == 0);
                    let nid = if needs_id { s.alloc_network_id() } else { 0 };
                    if let Some(r) = s.get_mut(g) {
                        let net = r.network.get_or_insert_with(NetworkData::default);
                        if net.network_id == 0 && nid != 0 {
                            net.network_id = nid;
                        }
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddSoundEmitter",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::SoundEmitter, "SoundEmitter", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.sound.get_or_insert_with(Default::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddMiniMapEntity",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::MiniMapEntity, "MiniMapEntity", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.minimap.get_or_insert_with(MiniMapEntityData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddFollower",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Follower, "Follower", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.follower.get_or_insert_with(FollowerData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddDynamicShadow",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::DynamicShadow, "DynamicShadow", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.dynamic_shadow.get_or_insert_with(DynamicShadowData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddLight",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Light, "Light", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.light.get_or_insert_with(LightData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddPhysics",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Physics, "Physics", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.physics.get_or_insert_with(PhysicsData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddVFXEffect",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::VFXEffect, "VFXEffect", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.vfx.get_or_insert_with(VfxEffectData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddClientSleepable",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::ClientSleepable, "ClientSleepable", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddDebugRender",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::DebugRender, "DebugRender", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddLightWatcher",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::LightWatcher, "LightWatcher", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.light_watcher.get_or_insert_with(LightWatcherData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddGroundCreepEntity",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::GroundCreepEntity, "GroundCreepEntity", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.ground_creep.get_or_insert_with(GroundCreepData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddLabel",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Label, "Label", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.label.get_or_insert_with(LabelData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddTag",
            lua.create_function(move |_, (self_val, tag): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                let mut store = lock_entities(&e)?;
                store.add_tag(guid, &tag);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddWaveComponent",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::WaveComponent, "WaveComponent", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddImage",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Image, "Image", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddImageWidget",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let comp = attach_std_component(lua, &e, guid, NativeComponentKind::ImageWidget, "ImageWidget", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.image_widget.get_or_insert_with(ImageWidgetData::default);
                    }
                })?;
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    // Match Klei C++ default: ImageWidget instances participate in hit-testing
                    // unless Lua explicitly calls SetClickable(false).
                    g.ensure_node(guid)
                        .image
                        .get_or_insert_with(|| ImageWidgetNode {
                            clickable: true,
                            ..ImageWidgetNode::default()
                        });
                })?;
                Ok(comp)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddPhysicsWaker",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::PhysicsWaker, "PhysicsWaker", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddTextEditWidget",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let comp = attach_std_component(lua, &e, guid, NativeComponentKind::TextEditWidget, "TextEditWidget", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.text_widget.get_or_insert_with(TextWidgetData::default);
                    }
                })?;
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    g.ensure_node(guid).text_edit.get_or_insert_with(TextEditWidgetNode::default);
                })?;
                Ok(comp)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddUITransform",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let (is_live, visible, name, parent, children) = {
                    let store = lock_entities(&e)?;
                    let r = store.get(guid);
                    (
                        store.is_valid(guid),
                        r.map(|r| r.visible).unwrap_or(true),
                        r.map(|r| r.debug_name.clone()).unwrap_or_default(),
                        r.and_then(|r| r.parent),
                        r.map(|r| r.children.clone()).unwrap_or_default(),
                    )
                };
                let comp = attach_std_component(lua, &e, guid, NativeComponentKind::UITransform, "UITransform", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.ui_transform.get_or_insert_with(UiTransformData::default);
                    }
                })?;
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    let node = g.ensure_node(guid);
                    node.transform.visible = visible;
                    if node.name.is_empty() && !name.is_empty() {
                        node.name = name;
                    }
                    if let Some(p) = parent {
                        if g.contains(p) {
                            g.reparent(guid, Some(p));
                        }
                    }
                    // Reconcile any deferred children that were registered before this parent.
                    for child_id in children {
                        if g.contains(child_id)
                            && g.get(child_id).and_then(|n| n.transform.parent).is_none()
                        {
                            g.reparent(child_id, Some(guid));
                        }
                    }
                })?;
                let _ = is_live;
                Ok(comp)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddUIAnim",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let comp = make_component_instance(lua, "UIAnim", guid)?;
                attach_to_lua_inst(lua, guid, "UIAnim", &comp)?;
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    g.ensure_node(guid).ui_anim.get_or_insert_with(UiAnimNode::default);
                })?;
                Ok(comp)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddAccountManager",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::AccountManager, "AccountManager", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddEnvelopeManager",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::EnvelopeManager, "EnvelopeManager", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddFontManager",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::FontManager, "FontManager", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddGraphicsOptions",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::GraphicsOptions, "GraphicsOptions", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddGroundCreep",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::GroundCreep, "GroundCreep", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.ground_creep.get_or_insert_with(GroundCreepData::default);
                    }
                })
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddMap",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Map, "Map", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddMapExplorer",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::MapExplorer, "MapExplorer", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddMapLayerManager",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::MapLayerManager, "MapLayerManager", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddMiniMap",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::MiniMap, "MiniMap", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddNineSlice",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::NineSlice, "NineSlice", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddPathfinder",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::Pathfinder, "Pathfinder", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddPostProcessor",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::PostProcessor, "PostProcessor", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddRoadManager",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::RoadManager, "RoadManager", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddServerNonSleepable",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::ServerNonSleepable, "ServerNonSleepable", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddShadowManager",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::ShadowManager, "ShadowManager", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddShardClient",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::ShardClient, "ShardClient", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddShardNetwork",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::ShardNetwork, "ShardNetwork", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddTextWidget",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let comp = attach_std_component(lua, &e, guid, NativeComponentKind::TextWidget, "TextWidget", |s, g| {
                    if let Some(r) = s.get_mut(g) {
                        r.text_widget.get_or_insert_with(TextWidgetData::default);
                    }
                })?;
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    g.ensure_node(guid).text.get_or_insert_with(TextWidgetNode::default);
                })?;
                Ok(comp)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddTwitchOptions",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::TwitchOptions, "TwitchOptions", |_, _| {})
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "AddVideoWidget",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                attach_std_component(lua, &e, guid, NativeComponentKind::VideoWidget, "VideoWidget", |_, _| {})
            })?,
        )?;
    }

    // --- 45 Entity instance methods (explicit literals) ---
    proto.set(
        "GetGUID",
        lua.create_function(|_, self_val: Value| Ok(extract_guid(&self_val)? as i64))?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPristine",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.pristine = true;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetParent",
            lua.create_function(move |lua, (self_val, parent_val): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let parent = extract_optional_guid(&parent_val)?;
                if !lock_entities(&e)?.set_parent(guid, parent) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "Entity:SetParent failed for entity {guid} -> {parent:?} (invalid or cyclic parent)"
                    )));
                }
                with_ui_graph_mut(lua, |g| {
                    if g.contains(guid) {
                        // Detach stale UI parent links even when reparented to a non-UI entity.
                        let ui_parent = parent.filter(|&p| g.contains(p));
                        g.reparent(guid, ui_parent);
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetParent",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let parent = lock_entities(&e)?.get(guid).and_then(|r| r.parent);
                lookup_lua_ent(lua, parent)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetPlatform",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let platform = lock_entities(&e)?.get(guid).and_then(|r| r.platform);
                lookup_lua_ent(lua, platform)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPlatform",
            lua.create_function(move |_, (self_val, platform_val): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let platform = extract_optional_guid(&platform_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.platform = platform;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "RemoveTag",
            lua.create_function(move |_, (self_val, tag): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                lock_entities(&e)?.remove_tag(guid, &tag);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "HasTag",
            lua.create_function(move |_, (self_val, tag): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?.has_tag(guid, &tag))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "HasAllTags",
            lua.create_function(move |_, args: MultiValue| {
                let Some(self_val) = args.front() else {
                    return Ok(false);
                };
                let guid = extract_guid(self_val)?;
                let tags = collect_tag_args(args, true);
                let store = lock_entities(&e)?;
                Ok(tags.iter().all(|t| store.has_tag(guid, t)))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "HasAnyTag",
            lua.create_function(move |_, args: MultiValue| {
                let Some(self_val) = args.front() else {
                    return Ok(false);
                };
                let guid = extract_guid(self_val)?;
                let tags = collect_tag_args(args, true);
                let store = lock_entities(&e)?;
                Ok(tags.iter().any(|t| store.has_tag(guid, t)))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        let nv = Arc::clone(&bridge.netvars);
        proto.set(
            "Retire",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                retire_entity_and_notify(lua, &e, &nv, guid)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        let nv = Arc::clone(&bridge.netvars);
        proto.set(
            "Remove",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                retire_entity_and_notify(lua, &e, &nv, guid)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsValid",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?.is_valid(guid))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsAwake",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .is_some_and(|r| r.valid && r.awake))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCanSleep",
            lua.create_function(move |_, (self_val, can_sleep): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.can_sleep = can_sleep;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetInLimbo",
            lua.create_function(move |_, (self_val, in_limbo): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                lock_entities(&e)?.set_in_limbo(guid, in_limbo);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsInLimbo",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?.get(guid).is_some_and(|r| r.in_limbo))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Hide",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.visible = false;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(n) = g.get_mut(guid) {
                        n.transform.visible = false;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Show",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.visible = true;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(n) = g.get_mut(guid) {
                        n.transform.visible = true;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsVisible",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?.get(guid).is_some_and(|r| r.visible))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPrefabName",
            lua.create_function(move |_, (self_val, name): (Value, Option<String>)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.prefab_name = name.unwrap_or_default();
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetPrefabName",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .map(|r| r.prefab_name.clone())
                    .unwrap_or_default())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetName",
            lua.create_function(move |lua, (self_val, name): (Value, Option<String>)| {
                let guid = extract_guid(&self_val)?;
                let n = name.unwrap_or_default();
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.debug_name = n.clone();
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(node) = g.get_mut(guid) {
                        node.name = n;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetDebugString",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let store = lock_entities(&e)?;
                let [x, y, z] = store.get_world_position(guid);
                let out = if let Some(r) = store.get(guid) {
                    format!(
                        "{} - {} ({}) @ ({:.2}, {:.2}, {:.2})",
                        r.guid, r.prefab_name, r.debug_name, x, y, z
                    )
                } else {
                    format!("{guid} - INVALID")
                };
                Ok(out)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetPosition",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [x, y, z] = lock_entities(&e)?.get_world_position(guid);
                Ok((x as f64, y as f64, z as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "LocalToWorldSpace",
            lua.create_function(
                move |_, (self_val, lx, ly, lz): (Value, Option<f64>, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (lx, ly, lz) = (
                        finite_or_zero(lx) as f64,
                        finite_or_zero(ly) as f64,
                        finite_or_zero(lz) as f64,
                    );
                    let store = lock_entities(&e)?;
                    let (px, py, pz, rot_deg) = store
                        .get(guid)
                        .and_then(|r| r.transform.as_ref())
                        .map(|t| (t.pos[0] as f64, t.pos[1] as f64, t.pos[2] as f64, t.rotation_deg as f64))
                        .unwrap_or((0.0, 0.0, 0.0, 0.0));
                    let rad = rot_deg.to_radians();
                    let (s, c) = rad.sin_cos();
                    Ok((px + lx * c + lz * s, py + ly, pz - lx * s + lz * c))
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "LocalToWorldSpaceIncParent",
            lua.create_function(
                move |_, (self_val, lx, ly, lz): (Value, Option<f64>, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (lx, ly, lz) = (
                        finite_or_zero(lx) as f64,
                        finite_or_zero(ly) as f64,
                        finite_or_zero(lz) as f64,
                    );
                    let store = lock_entities(&e)?;
                    let [px, py, pz] = store.get_world_position(guid);
                    let rad = (world_rotation_deg(&store, guid) as f64).to_radians();
                    let (s, c) = rad.sin_cos();
                    Ok((
                        px as f64 + lx * c + lz * s,
                        py as f64 + ly,
                        pz as f64 - lx * s + lz * c,
                    ))
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "WorldToLocalSpace",
            lua.create_function(
                move |_, (self_val, wx, wy, wz): (Value, Option<f64>, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (wx, wy, wz) = (
                        finite_or_zero(wx) as f64,
                        finite_or_zero(wy) as f64,
                        finite_or_zero(wz) as f64,
                    );
                    let store = lock_entities(&e)?;
                    let [px, py, pz] = store.get_world_position(guid);
                    let rad = (-world_rotation_deg(&store, guid) as f64).to_radians();
                    let (s, c) = rad.sin_cos();
                    let dx = wx - px as f64;
                    let dy = wy - py as f64;
                    let dz = wz - pz as f64;
                    Ok((dx * c + dz * s, dy, -dx * s + dz * c))
                },
            )?,
        )?;
    }
    proto.set(
        "SetAABB",
        lua.create_function(|lua, args: MultiValue| {
            let Some(self_val) = args.front() else {
                return Ok(());
            };
            let guid = extract_guid(self_val)?;
            let nums: Vec<f32> = args
                .iter()
                .skip(1)
                .filter_map(|v| match v {
                    Value::Number(n) => finite_f32(*n),
                    Value::Integer(i) => finite_f32(*i as f64),
                    _ => None,
                })
                .collect();
            let aabb = if nums.len() >= 6 {
                [nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]]
            } else if nums.len() >= 2 {
                [-nums[0], 0.0, -nums[0], nums[0], nums[1], nums[0]]
            } else {
                return Ok(());
            };
            with_aux_mut(lua, |aux| {
                aux.aabbs.insert(guid, aabb);
            })
        })?,
    )?;
    proto.set(
        "FrustumCheck",
        lua.create_function(|_, _self: Value| Ok(true))?,
    )?;
    proto.set(
        "FrustumCheckWithAABB",
        lua.create_function(|_, _args: MultiValue| Ok(true))?,
    )?;
    proto.set(
        "FlattenMovementPrediction",
        lua.create_function(|_, _self: Value| Ok(()))?,
    )?;
    proto.set(
        "EnableMovementPrediction",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "SetIsPredictingMovement",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "CanPredictMovement",
        lua.create_function(|_, _self: Value| Ok(false))?,
    )?;
    proto.set(
        "ClearMovementPrediction",
        lua.create_function(|_, _self: Value| Ok(()))?,
    )?;
    {
        let netvars = Arc::clone(&bridge.netvars);
        proto.set(
            "FlushLocalDirtyNetVars",
            lua.create_function(move |lua, _self: Value| {
                let _ = crate::netvar_bindings::flush_dirty_netvars(lua, &netvars)?;
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "CallPrefabConstructionComplete",
        lua.create_function(|_, _self: Value| Ok(()))?,
    )?;
    proto.set(
        "LoadPostPass",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "LongUpdate",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "MoveToBack",
        lua.create_function(|lua, self_val: Value| {
            let guid = extract_guid(&self_val)?;
            with_ui_graph_mut(lua, |g| {
                g.move_to_back(guid);
            })?;
            Ok(())
        })?,
    )?;
    proto.set(
        "MoveToFront",
        lua.create_function(|lua, self_val: Value| {
            let guid = extract_guid(&self_val)?;
            with_ui_graph_mut(lua, |g| {
                g.move_to_front(guid);
            })?;
            Ok(())
        })?,
    )?;
    proto.set(
        "PushEvent",
        lua.create_function(|lua, (self_val, ev, data): (Value, String, Value)| {
            let guid = extract_guid(&self_val)?;
            if let Value::Function(push_fn) = lua.globals().get::<Value>("PushEntityEvent")? {
                push_fn.call::<()>((guid as i64, ev, data))?;
            }
            Ok(())
        })?,
    )?;
    proto.set(
        "SetClickable",
        lua.create_function(|lua, (self_val, clickable): (Value, Option<bool>)| {
            let guid = extract_guid(&self_val)?;
            let c = clickable.unwrap_or(false);
            with_ui_graph_mut(lua, |g| {
                if let Some(node) = g.get_mut(guid) {
                    node.clickable = c;
                    if let Some(ref mut img) = node.image {
                        img.clickable = c;
                    }
                    if let Some(ref mut anim) = node.ui_anim {
                        anim.clickable = c;
                    }
                }
            })?;
            Ok(())
        })?,
    )?;
    proto.set(
        "SetSelected",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    Ok(())
}

fn install_transform(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Transform")?;

    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetWorldPosition",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [x, y, z] = lock_entities(&e)?.get_world_position(guid);
                Ok((x as f64, y as f64, z as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPosition",
            lua.create_function(
                move |_, (self_val, x, y, z): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(x), Some(y), Some(z)) = (
                        finite_f32(x),
                        finite_f32(y.unwrap_or(0.0)),
                        finite_f32(z.unwrap_or(0.0)),
                    ) else {
                        return Ok(());
                    };
                    lock_entities(&e)?.set_position(guid, x, y, z);
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetRotation",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.transform.as_ref())
                    .map(|t| t.rotation_deg as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRotation",
            lua.create_function(move |_, (self_val, rot): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(rot_f32) = finite_f32(rot) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).rotation_deg = rot_f32;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFourFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).facing_model = 4;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetScale",
            lua.create_function(
                move |_, (self_val, sx, sy, sz): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(sx), Some(sy), Some(sz)) = (
                        finite_f32(sx),
                        finite_f32(sy.unwrap_or(sx)),
                        finite_f32(sz.unwrap_or(sx)),
                    ) else {
                        return Ok(());
                    };
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.transform.get_or_insert_with(TransformData::default).scale = [sx, sy, sz];
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetSixFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).facing_model = 6;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetEightFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).facing_model = 8;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetNoFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).facing_model = 0;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetTwoFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).facing_model = 2;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFromProxy",
            lua.create_function(move |_, (self_val, proxy_val): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let Some(proxy_guid) = extract_optional_guid(&proxy_val)? else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let Some(src) = store.get(proxy_guid).and_then(|r| r.transform.clone()) else {
                    return Ok(());
                };
                store.set_position(guid, src.pos[0], src.pos[1], src.pos[2]);
                if let Some(r) = store.get_mut(guid) {
                    let dst = r.transform.get_or_insert_with(TransformData::default);
                    dst.rotation_deg = src.rotation_deg;
                    dst.scale = src.scale;
                    dst.facing_model = src.facing_model;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ClearPredictedFacingModel",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform
                        .get_or_insert_with(TransformData::default)
                        .predicted_facing = None;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetScale",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [sx, sy, sz] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.transform.as_ref())
                    .map(|t| t.scale)
                    .unwrap_or([1.0, 1.0, 1.0]);
                Ok((sx as f64, sy as f64, sz as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPredictedEightFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform
                        .get_or_insert_with(TransformData::default)
                        .predicted_facing = Some(8);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPredictedNoFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform
                        .get_or_insert_with(TransformData::default)
                        .predicted_facing = Some(0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPredictedSixFaced",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform
                        .get_or_insert_with(TransformData::default)
                        .predicted_facing = Some(6);
                }
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "ClearTransformationHistory",
        lua.create_function(|_, _self: Value| Ok(()))?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetIsOnPlatform",
            lua.create_function(move |_, (self_val, on_plat): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform
                        .get_or_insert_with(TransformData::default)
                        .is_on_platform = on_plat;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetPredictionPosition",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [x, y, z] = lock_entities(&e)?.get_world_position(guid);
                Ok((x as f64, y as f64, z as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "OffsetPosition",
            lua.create_function(
                move |_, (self_val, dx, dy, dz): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(dx), Some(dy), Some(dz)) = (
                        finite_f32(dx),
                        finite_f32(dy.unwrap_or(0.0)),
                        finite_f32(dz.unwrap_or(0.0)),
                    ) else {
                        return Ok(());
                    };
                    let mut store = lock_entities(&e)?;
                    let [px, py, pz] = store
                        .get(guid)
                        .and_then(|r| r.transform.as_ref())
                        .map(|t| t.pos)
                        .unwrap_or([0.0, 0.0, 0.0]);
                    store.set_position(guid, px + dx, py + dy, pz + dz);
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetInterpolateRotation",
            lua.create_function(move |_, (self_val, interp): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform
                        .get_or_insert_with(TransformData::default)
                        .interpolate_rotation = interp;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "LoadRotation",
            lua.create_function(move |_, (self_val, rot): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(rot_f32) = finite_f32(rot) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.transform.get_or_insert_with(TransformData::default).rotation_deg = rot_f32;
                }
                Ok(())
            })?,
        )?;
    }

    Ok(())
}

fn install_physics(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Physics")?;

    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Stop",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let mut store = lock_entities(&e)?;
                if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.vel = [0.0, 0.0, 0.0];
                    p.motor_vel = [0.0, 0.0, 0.0];
                    p.motor_vel_override = None;
                    p.motor_vel_external = [0.0, 0.0, 0.0];
                }
                store.set_physics_active(guid, false);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMotorVelOverride",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let moving = if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.motor_vel_override = Some([x, y, z]);
                    p.is_moving()
                } else {
                    false
                };
                store.set_physics_active(guid, moving);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Teleport",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                lock_entities(&e)?.set_position(guid, x, y, z);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMotorVel",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let moving = if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.motor_vel = [x, y, z];
                    p.is_moving()
                } else {
                    false
                };
                store.set_physics_active(guid, moving);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ClearMotorVelOverride",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let mut store = lock_entities(&e)?;
                let moving = if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.motor_vel_override = None;
                    p.is_moving()
                } else {
                    false
                };
                store.set_physics_active(guid, moving);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCollisionMask",
            lua.create_function(move |_, args: MultiValue| {
                let Some(self_val) = args.front() else {
                    return Ok(());
                };
                let guid = extract_guid(self_val)?;
                let mut mask = 0u32;
                for arg in args.iter().skip(1) {
                    match arg {
                        Value::Integer(i) => mask |= *i as u32,
                        Value::Number(n) if n.is_finite() => mask |= *n as u32,
                        _ => {}
                    }
                }
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).collision_mask = mask;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMass",
            lua.create_function(move |_, (self_val, mass): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(m) = finite_f32(mass) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).mass = m;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetActive",
            lua.create_function(move |_, (self_val, active): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                let mut store = lock_entities(&e)?;
                let moving = if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.active = active;
                    p.is_moving()
                } else {
                    false
                };
                store.set_physics_active(guid, moving);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCollisionGroup",
            lua.create_function(move |_, (self_val, group): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                if !group.is_finite() {
                    return Ok(());
                }
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics
                        .get_or_insert_with(PhysicsData::default)
                        .collision_group = group as u32;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCapsule",
            lua.create_function(move |_, (self_val, radius, height): (Value, f64, Option<f64>)| {
                let guid = extract_guid(&self_val)?;
                let Some(rad) = finite_f32(radius) else {
                    return Ok(());
                };
                let h = finite_f32(height.unwrap_or(1.0));
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.radius = rad.max(0.0);
                    if let Some(hv) = h {
                        p.height = hv.max(0.0);
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetDamping",
            lua.create_function(move |_, (self_val, damping): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(d) = finite_f32(damping) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).damping = d.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetVel",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let moving = if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.vel = [x, y, z];
                    p.is_moving()
                } else {
                    false
                };
                store.set_physics_active(guid, moving);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFriction",
            lua.create_function(move |_, (self_val, friction): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(f) = finite_f32(friction) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).friction = f.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "CollidesWith",
            lua.create_function(move |_, (self_val, bit): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                if !bit.is_finite() {
                    return Ok(());
                }
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).collision_mask |= bit as u32;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetVelocity",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [vx, vy, vz] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| p.vel)
                    .unwrap_or([0.0, 0.0, 0.0]);
                Ok((vx as f64, vy as f64, vz as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCollides",
            lua.create_function(move |_, (self_val, collides): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).collides = collides;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsActive",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .is_some_and(|p| p.active))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ClearCollidesWith",
            lua.create_function(move |_, (self_val, bit): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                if !bit.is_finite() {
                    return Ok(());
                }
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).collision_mask &=
                        !(bit as u32);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetRadius",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| p.radius as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetDontRemoveOnSleep",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics
                        .get_or_insert_with(PhysicsData::default)
                        .dont_remove_on_sleep = flag;
                }
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "SetCollisionCallback",
        lua.create_function(|lua, (self_val, cb): (Value, Value)| {
            let guid = extract_guid(&self_val)?;
            let tbl = get_collision_cb_table(lua)?;
            match cb {
                Value::Function(f) => tbl.raw_set(guid as i64, f)?,
                Value::Nil => tbl.raw_set(guid as i64, Value::Nil)?,
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "Physics:SetCollisionCallback expects a function or nil".to_string(),
                    ));
                }
            }
            Ok(())
        })?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetSphere",
            lua.create_function(move |_, (self_val, radius): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(rad) = finite_f32(radius) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).radius = rad.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetCollisionMask",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| p.collision_mask as i64)
                    .unwrap_or(0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRestitution",
            lua.create_function(move |_, (self_val, rest): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(rv) = finite_f32(rest) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).restitution = rv;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCylinder",
            lua.create_function(move |_, (self_val, radius, height): (Value, f64, Option<f64>)| {
                let guid = extract_guid(&self_val)?;
                let Some(rad) = finite_f32(radius) else {
                    return Ok(());
                };
                let h = finite_f32(height.unwrap_or(1.0));
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.radius = rad.max(0.0);
                    if let Some(hv) = h {
                        p.height = hv.max(0.0);
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetMotorVel",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [vx, vy, vz] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| p.motor_vel_override.unwrap_or(p.motor_vel))
                    .unwrap_or([0.0, 0.0, 0.0]);
                Ok((vx as f64, vy as f64, vz as f64))
            })?,
        )?;
    }
    proto.set(
        "SetTriangleMesh",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ClearCollisionMask",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).collision_mask = 0;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetMass",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| if p.temp_mass0 { 0.0 } else { p.mass as f64 })
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetMotorSpeed",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [vx, vy, vz] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| p.motor_vel_override.unwrap_or(p.motor_vel))
                    .unwrap_or([0.0, 0.0, 0.0]);
                Ok(((vx * vx + vy * vy + vz * vz) as f64).sqrt())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ClearLocalCollisionMask",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics
                        .get_or_insert_with(PhysicsData::default)
                        .local_collision_mask = 0;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ConstrainTo",
            lua.create_function(move |_, (self_val, target): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let target_guid = extract_optional_guid(&target)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics
                        .get_or_insert_with(PhysicsData::default)
                        .constrained_to = target_guid;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetLocalCollisionMask",
            lua.create_function(move |_, args: MultiValue| {
                let Some(self_val) = args.front() else {
                    return Ok(());
                };
                let guid = extract_guid(self_val)?;
                let mut mask = 0u32;
                for arg in args.iter().skip(1) {
                    match arg {
                        Value::Integer(i) => mask |= *i as u32,
                        Value::Number(n) if n.is_finite() => mask |= *n as u32,
                        _ => {}
                    }
                }
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics
                        .get_or_insert_with(PhysicsData::default)
                        .local_collision_mask = mask;
                }
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "CheckGridOffset",
        lua.create_function(|_, _args: MultiValue| Ok(true))?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetCollisionGroup",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.physics.as_ref())
                    .map(|p| p.collision_group as i64)
                    .unwrap_or(0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMotorVelExternal",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let moving = if let Some(r) = store.get_mut(guid) {
                    let p = r.physics.get_or_insert_with(PhysicsData::default);
                    p.motor_vel_external = [x, y, z];
                    p.is_moving()
                } else {
                    false
                };
                store.set_physics_active(guid, moving);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "P2PConstrainTo",
            lua.create_function(move |_, (self_val, target): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let target_guid = extract_optional_guid(&target)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics
                        .get_or_insert_with(PhysicsData::default)
                        .p2p_constrained_to = target_guid;
                }
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "SetP2PConstrainPivots",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetTempMass0",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.physics.get_or_insert_with(PhysicsData::default).temp_mass0 = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "TeleportOffset",
            lua.create_function(move |_, (self_val, dx, dy, dz): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(dx), Some(dy), Some(dz)) = (finite_f32(dx), finite_f32(dy), finite_f32(dz))
                else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let [px, py, pz] = store
                    .get(guid)
                    .and_then(|r| r.transform.as_ref())
                    .map(|t| t.pos)
                    .unwrap_or([0.0, 0.0, 0.0]);
                store.set_position(guid, px + dx, py + dy, pz + dz);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "TeleportRespectingInterpolation",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                lock_entities(&e)?.set_position(guid, x, y, z);
                Ok(())
            })?,
        )?;
    }

    Ok(())
}

fn install_physics_waker(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "PhysicsWaker")?;
    let e = Arc::clone(&bridge.entities);
    // Called statically by scripts/main.lua:483 (`PhysicsWaker.SetMaxPhysicsRadius(r)`),
    // also tolerates method call syntax (`pw:SetMaxPhysicsRadius(r)`).
    proto.set(
        "SetMaxPhysicsRadius",
        lua.create_function(move |_, args: MultiValue| {
            let num_val = match args.len() {
                0 => return Ok(()),
                1 => args.front(),
                _ => args.get(1),
            };
            let radius = match num_val {
                Some(Value::Number(n)) => finite_f32(*n),
                Some(Value::Integer(i)) => finite_f32(*i as f64),
                _ => None,
            };
            if let Some(r) = radius {
                if r >= 0.0 {
                    lock_entities(&e)?.max_physics_radius = r;
                }
            }
            Ok(())
        })?,
    )?;
    proto.set("SetTimeBetweenWakeTests", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetMaxWakeTestsPerTick", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("StartWakeTests", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("StopWakeTests", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    Ok(())
}

fn install_light(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Light")?;

    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Enable",
            lua.create_function(move |_, (self_val, enabled): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                let mut store = lock_entities(&e)?;
                if let Some(r) = store.get_mut(guid) {
                    r.light.get_or_insert_with(LightData::default).enabled = enabled;
                }
                store.set_light_active(guid, enabled);
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRadius",
            lua.create_function(move |_, (self_val, radius): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(rad) = finite_f32(radius) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.light.get_or_insert_with(LightData::default).radius = rad.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetIntensity",
            lua.create_function(move |_, (self_val, intensity): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(val) = finite_f32(intensity) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.light.get_or_insert_with(LightData::default).intensity = val.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFalloff",
            lua.create_function(move |_, (self_val, falloff): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(val) = finite_f32(falloff) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.light.get_or_insert_with(LightData::default).falloff = val.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetColour",
            lua.create_function(move |_, (self_val, rc, gc, bc): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(rc), Some(gc), Some(bc)) =
                    (finite_f32(rc), finite_f32(gc), finite_f32(bc))
                else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.light.get_or_insert_with(LightData::default).colour = [rc, gc, bc];
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "EnableClientModulation",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.light
                        .get_or_insert_with(LightData::default)
                        .client_modulation = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsEnabled",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light.as_ref())
                    .is_some_and(|l| l.enabled))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetCalculatedRadius",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light.as_ref())
                    .map(|l| l.radius as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetColour",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [r, g, b] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|rec| rec.light.as_ref())
                    .map(|l| l.colour)
                    .unwrap_or([1.0, 1.0, 1.0]);
                Ok((r as f64, g as f64, b as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetDisableOnSceneRemoval",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light.as_ref())
                    .is_none_or(|l| l.disable_on_scene_removal))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetFalloff",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light.as_ref())
                    .map(|l| l.falloff as f64)
                    .unwrap_or(0.5))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetIntensity",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light.as_ref())
                    .map(|l| l.intensity as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetRadius",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light.as_ref())
                    .map(|l| l.radius as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }

    Ok(())
}

fn install_follower(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Follower")?;

    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "FollowSymbol",
            lua.create_function(move |_, args: MultiValue| {
                let Some(self_val) = args.front() else {
                    return Ok(());
                };
                let guid = extract_guid(self_val)?;
                let target_guid = match args.get(1) {
                    Some(v) => extract_optional_guid(v)?,
                    None => None,
                };
                let symbol = match args.get(2) {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => String::new(),
                };
                let ox = args.get(3).and_then(|v| match v {
                    Value::Number(n) => finite_f32(*n),
                    Value::Integer(i) => finite_f32(*i as f64),
                    _ => None,
                }).unwrap_or(0.0);
                let oy = args.get(4).and_then(|v| match v {
                    Value::Number(n) => finite_f32(*n),
                    Value::Integer(i) => finite_f32(*i as f64),
                    _ => None,
                }).unwrap_or(0.0);
                let oz = args.get(5).and_then(|v| match v {
                    Value::Number(n) => finite_f32(*n),
                    Value::Integer(i) => finite_f32(*i as f64),
                    _ => None,
                }).unwrap_or(0.0);
                let follow_lidx = args.get(6).and_then(|v| match v {
                    Value::Integer(i) => Some(*i as i32),
                    Value::Number(n) if n.is_finite() => Some(*n as i32),
                    _ => None,
                });
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    let f = r.follower.get_or_insert_with(FollowerData::default);
                    f.target_guid = target_guid;
                    f.symbol = symbol;
                    f.offset = [ox, oy, oz];
                    f.follow_lidx = follow_lidx;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "StopFollowing",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    let f = r.follower.get_or_insert_with(FollowerData::default);
                    f.target_guid = None;
                    f.symbol.clear();
                    f.follow_lidx = None;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetLeader",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let target = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.follower.as_ref())
                    .and_then(|f| f.target_guid);
                lookup_lua_ent(lua, target)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetOffset",
            lua.create_function(
                move |_, (self_val, ox, oy, oz): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(ox), Some(oy), Some(oz)) = (
                        finite_f32(ox),
                        finite_f32(oy.unwrap_or(0.0)),
                        finite_f32(oz.unwrap_or(0.0)),
                    ) else {
                        return Ok(());
                    };
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.follower.get_or_insert_with(FollowerData::default).offset = [ox, oy, oz];
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    proto.set("IsNearLeader", lua.create_function(|_, _args: MultiValue| Ok(false))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetLeader",
            lua.create_function(move |_, (self_val, leader): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let leader_guid = extract_optional_guid(&leader)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.follower
                        .get_or_insert_with(FollowerData::default)
                        .target_guid = leader_guid;
                }
                Ok(())
            })?,
        )?;
    }
    proto.set("KeepLeaderOnAttacked", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("AddLoyaltyTime", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("CachePlayerLeader", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("CanBeRollCalled", lua.create_function(|_, _self: Value| Ok(false))?)?;
    proto.set("CancelLoyaltyTask", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("ClearCachedPlayerLeader", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("DisableLeashing", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("EnableLeashing", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("GetDebugString", lua.create_function(|_, _self: Value| Ok(""))?)?;
    proto.set("GetLoyaltyPercent", lua.create_function(|_, _self: Value| Ok(0.0_f64))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "IsLeaderSame",
            lua.create_function(move |_, (self_val, other): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let other_guid = extract_optional_guid(&other)?;
                let cur = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.follower.as_ref())
                    .and_then(|f| f.target_guid);
                Ok(cur == other_guid)
            })?,
        )?;
    }
    proto.set("LongUpdate", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("LoseLeaderOnAttacked", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("OnItemSourceNewOwner", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("OnItemSourceRemoved", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("OnLoad", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("OnRemoveEntity", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("OnRemoveFromEntity", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("OnSave", lua.create_function(|_, _self: Value| Ok(Value::Nil))?)?;
    proto.set("SetCanBeRollCalledFn", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetItemOwner", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("StartLeashing", lua.create_function(|_, _self: Value| Ok(()))?)?;
    proto.set("StopLeashing", lua.create_function(|_, _self: Value| Ok(()))?)?;

    Ok(())
}

fn install_dynamic_shadow(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "DynamicShadow")?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Enable",
            lua.create_function(move |_, (self_val, enabled): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.dynamic_shadow
                        .get_or_insert_with(DynamicShadowData::default)
                        .enabled = enabled;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetSize",
            lua.create_function(move |_, (self_val, w, h): (Value, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(wf), Some(hf)) = (finite_f32(w), finite_f32(h)) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.dynamic_shadow
                        .get_or_insert_with(DynamicShadowData::default)
                        .size = [wf.max(0.0), hf.max(0.0)];
                }
                Ok(())
            })?,
        )?;
    }
    Ok(())
}

fn install_minimap_entity(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "MiniMapEntity")?;
    proto.set("SetRenderOnTopOfMask", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetIcon",
            lua.create_function(move |_, (self_val, icon): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap.get_or_insert_with(MiniMapEntityData::default).icon = icon;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPriority",
            lua.create_function(move |_, (self_val, prio): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .priority = prio;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetEnabled",
            lua.create_function(move |_, (self_val, enabled): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .enabled = enabled;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetCanUseCache",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .can_use_cache = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetDrawOverFogOfWar",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .draw_over_fog = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRestriction",
            lua.create_function(move |_, (self_val, restr): (Value, Option<String>)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .restriction = restr.unwrap_or_default();
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetIsProxy",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .is_proxy = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "EntityHasRestriction",
            lua.create_function(move |_, (self_val, restr): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.minimap.as_ref())
                    .is_some_and(|m| !m.restriction.is_empty() && m.restriction == restr))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetAlwaysOutsideVRS",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .always_outside_vrs = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetIsFogRevealer",
            lua.create_function(move |_, (self_val, flag): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.minimap
                        .get_or_insert_with(MiniMapEntityData::default)
                        .is_fog_revealer = flag;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "CopyIcon",
            lua.create_function(move |_, (self_val, src_val): (Value, Value)| {
                let guid = extract_guid(&self_val)?;
                let Some(src_guid) = extract_optional_guid(&src_val)? else {
                    return Ok(());
                };
                let mut store = lock_entities(&e)?;
                let icon = store
                    .get(src_guid)
                    .and_then(|r| r.minimap.as_ref())
                    .map(|m| m.icon.clone());
                if let (Some(icon), Some(r)) = (icon, store.get_mut(guid)) {
                    r.minimap.get_or_insert_with(MiniMapEntityData::default).icon = icon;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetAlwaysOutsideVRS",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.minimap.as_ref())
                    .is_some_and(|m| m.always_outside_vrs))
            })?,
        )?;
    }
    Ok(())
}

fn install_vfx_effect(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "VFXEffect")?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "InitEmitters",
            lua.create_function(move |_, (self_val, count): (Value, u32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    let v = r.vfx.get_or_insert_with(VfxEffectData::default);
                    v.num_emitters = count;
                    v.enabled = true;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRenderResources",
            lua.create_function(
                move |_, (self_val, idx, tex, shader): (Value, u32, String, String)| {
                    let guid = extract_guid(&self_val)?;
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.vfx
                            .get_or_insert_with(VfxEffectData::default)
                            .render_resources
                            .insert(idx, (tex, shader));
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMaxNumParticles",
            lua.create_function(move |_, (self_val, idx, max_n): (Value, u32, u32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.vfx
                        .get_or_insert_with(VfxEffectData::default)
                        .max_num_particles
                        .insert(idx, max_n);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMaxLifetime",
            lua.create_function(move |_, (self_val, idx, life): (Value, u32, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(lf) = finite_f32(life) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.vfx
                        .get_or_insert_with(VfxEffectData::default)
                        .max_lifetime
                        .insert(idx, lf.max(0.0));
                }
                Ok(())
            })?,
        )?;
    }
    proto.set("SetSortOrder", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetColourEnvelope", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetScaleEnvelope", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetBlendMode", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetSortOffset", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetUVFrameSize", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("EnableBloomPass", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetDragCoefficient", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRotationStatus", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("AddParticleUV", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("AddRotatingParticleUV", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetAcceleration", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRadius", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("AddRotatingParticle", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("AddParticle", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetFollowEmitter", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetKillOnEntityDeath", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("ClearAllParticles", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("EnableDepthTest", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("FastForward", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetGroundPhysics", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetAngularDragCoefficient", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetSpawnVectors", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRotateOnVelocity", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    Ok(())
}

fn install_label(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "Label")?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "Enable",
            lua.create_function(move |_, (self_val, enabled): (Value, bool)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).enabled = enabled;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetText",
            lua.create_function(move |_, (self_val, text): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).text = text;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFont",
            lua.create_function(move |_, (self_val, font): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).font = font;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFontSize",
            lua.create_function(move |_, (self_val, size): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(sf) = finite_f32(size) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).font_size = sf.max(0.0);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetWorldOffset",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).world_offset = [x, y, z];
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetColour",
            lua.create_function(move |_, (self_val, rc, gc, bc): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(rc), Some(gc), Some(bc)) =
                    (finite_f32(rc), finite_f32(gc), finite_f32(bc))
                else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).colour = [rc, gc, bc];
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetUIOffset",
            lua.create_function(move |_, (self_val, x, y, z): (Value, f64, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(x), Some(y), Some(z)) = (finite_f32(x), finite_f32(y), finite_f32(z))
                else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.label.get_or_insert_with(LabelData::default).ui_offset = [x, y, z];
                }
                Ok(())
            })?,
        )?;
    }
    Ok(())
}

fn install_ground_creep(lua: &Lua, _bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "GroundCreep")?;
    proto.set("OnCreep", lua.create_function(|_, _args: MultiValue| Ok(false))?)?;
    proto.set("FastForward", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("AddRenderLayer", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("GetAsString", lua.create_function(|_, _self: Value| Ok(""))?)?;
    proto.set(
        "GetTriggeredCreepSpawners",
        lua.create_function(|lua, _args: MultiValue| lua.create_table())?,
    )?;
    proto.set("SetFromString", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    Ok(())
}

fn install_post_processor(lua: &Lua, _bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "PostProcessor")?;

    proto.set("SetColourCubeLerp", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetColourCubeData", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "AddUniformVariable",
        lua.create_function(|lua, _args: MultiValue| with_aux_mut(lua, |a| a.alloc_pp_handle()))?,
    )?;
    proto.set(
        "AddSampler",
        lua.create_function(|lua, _args: MultiValue| with_aux_mut(lua, |a| a.alloc_pp_handle()))?,
    )?;
    proto.set("SetEffectUniformVariables", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "AddPostProcessEffect",
        lua.create_function(|lua, _args: MultiValue| with_aux_mut(lua, |a| a.alloc_pp_handle()))?,
    )?;
    proto.set(
        "AddTextureSampler",
        lua.create_function(|lua, _args: MultiValue| with_aux_mut(lua, |a| a.alloc_pp_handle()))?,
    )?;
    proto.set("SetTextureSamplerFilter", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetTextureSamplerState", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "EnablePostProcessEffect",
        lua.create_function(|lua, (_self, id, enabled): (Value, i64, bool)| {
            with_aux_mut(lua, |a| {
                a.pp_effects_enabled.insert(id, enabled);
            })
        })?,
    )?;
    proto.set("SetPostProcessEffectBefore", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "IsBloomEnabled",
        lua.create_function(|lua, _self: Value| with_aux_ref(lua, |a| a.pp_bloom_enabled))?,
    )?;
    proto.set(
        "AddSamplerEffect",
        lua.create_function(|lua, _args: MultiValue| with_aux_mut(lua, |a| a.alloc_pp_handle()))?,
    )?;
    proto.set(
        "SetBloomEnabled",
        lua.create_function(|lua, (_self, enabled): (Value, bool)| {
            with_aux_mut(lua, |a| a.pp_bloom_enabled = enabled)
        })?,
    )?;
    proto.set(
        "SetDistortionEnabled",
        lua.create_function(|lua, (_self, enabled): (Value, bool)| {
            with_aux_mut(lua, |a| a.pp_distortion_enabled = enabled)
        })?,
    )?;
    proto.set(
        "SetDistortionFactor",
        lua.create_function(|lua, (_self, factor): (Value, f64)| {
            if let Some(f) = finite_f32(factor) {
                with_aux_mut(lua, |a| a.pp_distortion_factor = f)?;
            }
            Ok(())
        })?,
    )?;
    proto.set("SetDistortionFishLensRadius", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetLineDistortDistortionParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "SetLunacyEnabled",
        lua.create_function(|lua, (_self, enabled): (Value, bool)| {
            with_aux_mut(lua, |a| a.pp_lunacy_enabled = enabled)
        })?,
    )?;
    proto.set(
        "SetOverlayBlend",
        lua.create_function(|lua, (_self, blend): (Value, f64)| {
            if let Some(b) = finite_f32(blend) {
                with_aux_mut(lua, |a| a.pp_overlay_blend = b)?;
            }
            Ok(())
        })?,
    )?;
    proto.set("SetPostProcessEffectAfter", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "SetColourModifier",
        lua.create_function(|lua, (_self, m): (Value, f64)| {
            if let Some(mv) = finite_f32(m) {
                with_aux_mut(lua, |a| a.pp_colour_modifier = mv)?;
            }
            Ok(())
        })?,
    )?;
    proto.set("SetDistortionFishLensAspectRatio", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetMoonPulseGradingParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetMoonPulseParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetSamplerEffectFilter", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "IsDistortionEnabled",
        lua.create_function(|lua, _self: Value| with_aux_ref(lua, |a| a.pp_distortion_enabled))?,
    )?;
    proto.set("SetBasePostProcessEffect", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetBloomSamplerParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetColourCubeSamplerEffect", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetDistortionEffectTime", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetDistortionFishEyeIntensity", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetDistortionFishEyeTime", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetDistortionRadii", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetLineDistortLineParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "SetLunacyIntensity",
        lua.create_function(|lua, (_self, val): (Value, f64)| {
            if let Some(v) = finite_f32(val) {
                with_aux_mut(lua, |a| a.pp_lunacy_intensity = v)?;
            }
            Ok(())
        })?,
    )?;
    proto.set("SetRingDistortPhase", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRingDistortPoints", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRingDistortRadii", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRingDistortRingCount", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRingDistortShapeParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetSamplerEffectState", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    Ok(())
}

fn install_image_widget(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "ImageWidget")?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetTexture",
            lua.create_function(
                move |lua,
                      (self_val, atlas, tex, default_tex): (
                    Value,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                )| {
                    let guid = extract_guid(&self_val)?;
                    let a = atlas.unwrap_or_default();
                    let t = match tex {
                        Some(s) if !s.is_empty() => s,
                        _ => default_tex.unwrap_or_default(),
                    };
                    let resolved_size = {
                        let provider_opt = lua
                            .app_data_ref::<crate::ScriptProviderHandle>()
                            .map(|h| Arc::clone(&h.0));
                        with_live_ui_graph_mut(lua, &e, guid, |g| {
                            let auto_size = if let Some(ref prov) = provider_opt {
                                g.resolve_atlas_element_size(prov.as_ref(), &a, &t)
                            } else {
                                None
                            };
                            let Some(__n) = g.get_mut(guid) else {
                                return None;
                            };
                            let img = __n.image.get_or_insert_with(|| ImageWidgetNode {
                                clickable: true,
                                ..ImageWidgetNode::default()
                            });
                            img.atlas = a.clone();
                            img.texture = t.clone();
                            if !img.explicit_size {
                                if let Some(sz) = auto_size {
                                    img.size = sz;
                                    return Some(sz);
                                }
                            }
                            None
                        })?
                        .flatten()
                    };
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        let w = r.image_widget.get_or_insert_with(ImageWidgetData::default);
                        w.atlas = a;
                        w.texture = t;
                        if let Some(sz) = resolved_size {
                            w.size = sz;
                        }
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetSize",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [w, h] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.image_widget.as_ref())
                    .map(|iw| iw.size)
                    .unwrap_or([0.0, 0.0]);
                Ok((w as f64, h as f64))
            })?,
        )?;
    }
    proto.set(
        "SetBlendMode",
        lua.create_function(|lua, (self_val, mode): (Value, Option<i32>)| {
            let guid = extract_guid(&self_val)?;
            let m = mode.unwrap_or(0);
            with_ui_graph_mut(lua, |g| {
                if let Some(__n) = g.get_mut(guid) {
                        __n.image.get_or_insert_with(ImageWidgetNode::default).blend_mode = m;
                    }
            })?;
            Ok(())
        })?,
    )?;
    proto.set("SetEffectParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetSize",
            lua.create_function(move |lua, (self_val, w, h): (Value, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(wf), Some(hf)) = (finite_f32(w), finite_f32(h)) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.image_widget
                        .get_or_insert_with(ImageWidgetData::default)
                        .size = [wf, hf];
                }
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    let Some(__n) = g.get_mut(guid) else {
                        return;
                    };
                    let img = __n.image.get_or_insert_with(|| ImageWidgetNode {
                        clickable: true,
                        ..ImageWidgetNode::default()
                    });
                    img.size = [wf.max(0.0), hf.max(0.0)];
                    img.explicit_size = true;
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetTint",
            lua.create_function(
                move |lua, (self_val, rc, gc, bc, ac): (Value, f64, f64, f64, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(rc), Some(gc), Some(bc), Some(ac)) = (
                        finite_f32(rc),
                        finite_f32(gc),
                        finite_f32(bc),
                        finite_f32(ac.unwrap_or(1.0)),
                    ) else {
                        return Ok(());
                    };
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.image_widget
                            .get_or_insert_with(ImageWidgetData::default)
                            .tint = [rc, gc, bc, ac];
                    }
                    with_ui_graph_mut(lua, |g| {
                        if let Some(__n) = g.get_mut(guid) {
                        __n.image.get_or_insert_with(ImageWidgetNode::default).tint =
                            [rc, gc, bc, ac];
                    }
                    })?;
                    Ok(())
                },
            )?,
        )?;
    }
    proto.set("EnableEffectParams", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("EnableEffectParams2", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetAlphaRange", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "SetEffect",
        lua.create_function(|lua, (self_val, effect): (Value, Option<String>)| {
            let guid = extract_guid(&self_val)?;
            let eff = effect.unwrap_or_default();
            with_ui_graph_mut(lua, |g| {
                if let Some(__n) = g.get_mut(guid) {
                        __n.image.get_or_insert_with(ImageWidgetNode::default).effect = eff;
                    }
            })?;
            Ok(())
        })?,
    )?;
    proto.set("SetEffectParams2", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetHAnchor",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.image_widget
                        .get_or_insert_with(ImageWidgetData::default)
                        .h_align = anchor;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.image.get_or_insert_with(ImageWidgetNode::default).h_align =
                        anchor;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    proto.set("SetRadiusForRayTraces", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetRadiusForRayCasting", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "SetClickable",
        lua.create_function(|lua, (self_val, clickable): (Value, Option<bool>)| {
            let guid = extract_guid(&self_val)?;
            let c = clickable.unwrap_or(false);
            with_ui_graph_mut(lua, |g| {
                let Some(node) = g.get_mut(guid) else { return; };
                node.image.get_or_insert_with(ImageWidgetNode::default).clickable = c;
                if !c {
                    node.clickable = false;
                }
            })?;
            Ok(())
        })?,
    )?;
    proto.set("SetHRegPoint", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetVRegPoint", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetTextureHandle", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("SetUVMode", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "SetUVScale",
        lua.create_function(|lua, (self_val, u, v): (Value, f64, Option<f64>)| {
            let guid = extract_guid(&self_val)?;
            let (Some(uf), Some(vf)) = (finite_f32(u), finite_f32(v.unwrap_or(u))) else {
                return Ok(());
            };
            with_ui_graph_mut(lua, |g| {
                if let Some(__n) = g.get_mut(guid) {
                        __n.image.get_or_insert_with(ImageWidgetNode::default).uv_scale =
                    [uf, vf];
                    }
            })?;
            Ok(())
        })?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetVAnchor",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.image_widget
                        .get_or_insert_with(ImageWidgetData::default)
                        .v_align = anchor;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.image.get_or_insert_with(ImageWidgetNode::default).v_align =
                        anchor;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    Ok(())
}

fn estimate_text_width(text: &str, size_pt: f32) -> f32 {
    let mut w = 0.0f32;
    for ch in text.chars() {
        let adv = if ch == ' ' {
            0.33
        } else if ch.is_ascii() {
            0.55
        } else {
            1.0
        };
        w += adv * size_pt;
    }
    w
}

fn estimate_text_height(text: &str, size_pt: f32) -> f32 {
    let lines = text.split('\n').count().max(1) as f32;
    lines * size_pt * 1.2
}

fn install_text_widget(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "TextWidget")?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetString",
            lua.create_function(move |lua, (self_val, text): (Value, Option<String>)| {
                let guid = extract_guid(&self_val)?;
                let t = text.unwrap_or_default();
                let alive = if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget.get_or_insert_with(TextWidgetData::default).text = t.clone();
                    true
                } else {
                    false
                };
                if alive {
                    with_ui_graph_mut(lua, |g| {
                        if let Some(node) = g.get_mut(guid) {
                            node.text.get_or_insert_with(TextWidgetNode::default).text = t;
                        }
                    })?;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetCursorAtLocalPoint",
            lua.create_function(move |lua, (self_val, lx, ly): (Value, Option<f64>, Option<f64>)| {
                let guid = extract_guid(&self_val)?;
                let x = lx.unwrap_or(0.0) as f32;
                let y = ly.unwrap_or(0.0) as f32;
                if let Some(Some(idx)) = with_ui_graph_ref(lua, |g| {
                    let n = g.get(guid)?;
                    let text = n
                        .text_edit
                        .as_ref()
                        .map(|te| te.display_text())
                        .or_else(|| n.text.as_ref().map(|t| t.text.clone()))
                        .unwrap_or_default();
                    let t = n.text.as_ref();
                    let size_pt = t.map(|t| t.size_pt).unwrap_or(24.0);
                    let region = t.and_then(|t| t.region_size);
                    let h_align = t.map(|t| t.h_align).unwrap_or(0);
                    let v_align = t.map(|t| t.v_align).unwrap_or(0);
                    let wrap = t.is_some_and(|t| t.enable_word_wrap);
                    Some(crate::ui_widgets::compute_text_cursor_at_local_point(
                        &text, size_pt, region, h_align, v_align, wrap, x, y,
                    ) as i64)
                })? {
                    return Ok(idx);
                }
                let (text, size_pt, region, h_align, v_align, wrap) = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.text_widget.as_ref())
                    .map(|tw| (tw.text.clone(), tw.size.max(8.0), None, tw.h_align, tw.v_align, false))
                    .unwrap_or_default();
                Ok(crate::ui_widgets::compute_text_cursor_at_local_point(
                    &text, size_pt, region, h_align, v_align, wrap, x, y,
                ) as i64)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetCursorPoint",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                // Official DST widgets/textedit.lua:339-364 expects local (x, y) coordinates.
                if let Some(Some((cx, cy))) = with_ui_graph_ref(lua, |g| {
                    let n = g.get(guid)?;
                    let (text, cursor_byte) = if let Some(te) = n.text_edit.as_ref() {
                        (te.display_text(), te.cursor_pos)
                    } else if let Some(t) = n.text.as_ref() {
                        (t.text.clone(), t.text.len())
                    } else {
                        return Some((0.0_f32, 0.0_f32));
                    };
                    let t = n.text.as_ref();
                    let size_pt = t.map(|t| t.size_pt).unwrap_or(24.0);
                    let region = t.and_then(|t| t.region_size);
                    let h_align = t.map(|t| t.h_align).unwrap_or(0);
                    let v_align = t.map(|t| t.v_align).unwrap_or(0);
                    let wrap = t.is_some_and(|t| t.enable_word_wrap);
                    Some(crate::ui_widgets::compute_text_cursor_local_xy(
                        &text,
                        cursor_byte,
                        size_pt,
                        region,
                        h_align,
                        v_align,
                        wrap,
                    ))
                })? {
                    return Ok((cx as f64, cy as f64));
                }
                let (text, size_pt, region, h_align, v_align, wrap) = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.text_widget.as_ref())
                    .map(|tw| (tw.text.clone(), tw.size.max(8.0), None, tw.h_align, tw.v_align, false))
                    .unwrap_or_default();
                let (cx, cy) = crate::ui_widgets::compute_text_cursor_local_xy(
                    &text,
                    text.len(),
                    size_pt,
                    region,
                    h_align,
                    v_align,
                    wrap,
                );
                Ok((cx as f64, cy as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetColour",
            lua.create_function(
                move |lua, (self_val, rc, gc, bc, ac): (Value, f64, f64, f64, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(rc), Some(gc), Some(bc), Some(ac)) = (
                        finite_f32(rc),
                        finite_f32(gc),
                        finite_f32(bc),
                        finite_f32(ac.unwrap_or(1.0)),
                    ) else {
                        return Ok(());
                    };
                    let alive = if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.text_widget
                            .get_or_insert_with(TextWidgetData::default)
                            .colour = [rc, gc, bc, ac];
                        true
                    } else {
                        false
                    };
                    if alive {
                        with_ui_graph_mut(lua, |g| {
                            if let Some(node) = g.get_mut(guid) {
                                node.text.get_or_insert_with(TextWidgetNode::default).colour =
                                    [rc, gc, bc, ac];
                            }
                        })?;
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    proto.set("SetEditCursorColour", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetRegionSize",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let (w, h) = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.text_widget.as_ref())
                    .map(|tw| {
                        if tw.region[0] > 0.0 || tw.region[1] > 0.0 {
                            (tw.region[0], tw.region[1])
                        } else {
                            let sz = tw.size.max(8.0);
                            (estimate_text_width(&tw.text, sz), estimate_text_height(&tw.text, sz))
                        }
                    })
                    .unwrap_or((0.0, 0.0));
                Ok((w as f64, h as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetString",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(s) = with_ui_graph_ref(lua, |g| {
                    g.get(guid)
                        .and_then(|n| n.text_edit.as_ref())
                        .map(|te| te.text.clone())
                })?
                .flatten()
                {
                    return Ok(s);
                }
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.text_widget.as_ref())
                    .map(|tw| tw.text.clone())
                    .unwrap_or_default())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "HasOverflow",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let overflow = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.text_widget.as_ref())
                    .is_some_and(|tw| {
                        if tw.region[0] <= 0.0 && tw.region[1] <= 0.0 {
                            return false;
                        }
                        let sz = tw.size.max(8.0);
                        let est_w = estimate_text_width(&tw.text, sz);
                        let est_h = estimate_text_height(&tw.text, sz);
                        (tw.region[0] > 0.0 && est_w > tw.region[0])
                            || (tw.region[1] > 0.0 && est_h > tw.region[1])
                    });
                Ok(overflow)
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "ResetRegionSize",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let alive = if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget
                        .get_or_insert_with(TextWidgetData::default)
                        .region = [0.0, 0.0];
                    true
                } else {
                    false
                };
                if alive {
                    with_ui_graph_mut(lua, |g| {
                        if let Some(node) = g.get_mut(guid) {
                            node.text
                                .get_or_insert_with(TextWidgetNode::default)
                                .region_size = None;
                        }
                    })?;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFont",
            lua.create_function(move |lua, (self_val, font): (Value, String)| {
                let guid = extract_guid(&self_val)?;
                let alive = if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget.get_or_insert_with(TextWidgetData::default).font = font.clone();
                    true
                } else {
                    false
                };
                if alive {
                    with_ui_graph_mut(lua, |g| {
                        if let Some(node) = g.get_mut(guid) {
                            node.text.get_or_insert_with(TextWidgetNode::default).font = font;
                        }
                    })?;
                }
                Ok(())
            })?,
        )?;
    }
    proto.set("ShowEditCursor", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set("EnableWhitespaceWrap", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    proto.set(
        "EnableWordWrap",
        lua.create_function(|lua, (self_val, enable): (Value, Option<bool>)| {
            let guid = extract_guid(&self_val)?;
            let en = enable.unwrap_or(false);
            with_ui_graph_mut(lua, |g| {
                if let Some(__n) = g.get_mut(guid) {
                        __n.text
                    .get_or_insert_with(TextWidgetNode::default)
                    .enable_word_wrap = en;
                    }
            })?;
            Ok(())
        })?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetHAnchor",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget
                        .get_or_insert_with(TextWidgetData::default)
                        .h_align = anchor;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.text.get_or_insert_with(TextWidgetNode::default).h_align =
                        anchor;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetHAlign",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget
                        .get_or_insert_with(TextWidgetData::default)
                        .h_align = anchor;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.text.get_or_insert_with(TextWidgetNode::default).h_align =
                        anchor;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    proto.set("SetHorizontalSqueeze", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRegionSize",
            lua.create_function(move |lua, (self_val, w, h): (Value, f64, f64)| {
                let guid = extract_guid(&self_val)?;
                let (Some(wf), Some(hf)) = (finite_f32(w), finite_f32(h)) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget
                        .get_or_insert_with(TextWidgetData::default)
                        .region = [wf.max(0.0), hf.max(0.0)];
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.text
                        .get_or_insert_with(TextWidgetNode::default)
                        .region_size = Some([wf.max(0.0), hf.max(0.0)]);
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetSize",
            lua.create_function(move |lua, (self_val, size): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(sf) = finite_f32(size) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget.get_or_insert_with(TextWidgetData::default).size = sf.max(0.0);
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.text.get_or_insert_with(TextWidgetNode::default).size_pt =
                        sf.max(0.0);
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetVAnchor",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget
                        .get_or_insert_with(TextWidgetData::default)
                        .v_align = anchor;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.text.get_or_insert_with(TextWidgetNode::default).v_align =
                        anchor;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetVAlign",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.text_widget
                        .get_or_insert_with(TextWidgetData::default)
                        .v_align = anchor;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.text.get_or_insert_with(TextWidgetNode::default).v_align =
                        anchor;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetTruncatedString",
            lua.create_function(
                move |lua, (self_val, text, max_width): (Value, Option<String>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let t = text.unwrap_or_default();
                    let mw = max_width.and_then(finite_f32).filter(|w| *w > 0.0);
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.text_widget.get_or_insert_with(TextWidgetData::default).text = t.clone();
                    }
                    with_ui_graph_mut(lua, |g| {
                        let Some(__rec) = g.get_mut(guid) else { return; };
                    let node = __rec.text.get_or_insert_with(TextWidgetNode::default);
                        node.text = t;
                        node.max_width = mw;
                    })?;
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetMultilineTruncatedString",
            lua.create_function(
                move |lua,
                      (self_val, text, _max_lines, max_width): (
                    Value,
                    Option<String>,
                    Option<i32>,
                    Option<f64>,
                )| {
                    let guid = extract_guid(&self_val)?;
                    let t = text.unwrap_or_default();
                    let mw = max_width.and_then(finite_f32).filter(|w| *w > 0.0);
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.text_widget.get_or_insert_with(TextWidgetData::default).text = t.clone();
                    }
                    with_ui_graph_mut(lua, |g| {
                        let Some(__rec) = g.get_mut(guid) else { return; };
                    let node = __rec.text.get_or_insert_with(TextWidgetNode::default);
                        node.text = t;
                        node.enable_word_wrap = true;
                        node.max_width = mw;
                    })?;
                    Ok(())
                },
            )?,
        )?;
    }
    Ok(())
}

fn install_ui_transform(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "UITransform")?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetPosition",
            lua.create_function(
                move |lua, (self_val, x, y, z): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(x), Some(y), Some(z)) = (
                        finite_f32(x),
                        finite_f32(y.unwrap_or(0.0)),
                        finite_f32(z.unwrap_or(0.0)),
                    ) else {
                        return Ok(());
                    };
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.ui_transform
                            .get_or_insert_with(UiTransformData::default)
                            .pos = [x, y, z];
                    }
                    with_ui_graph_mut(lua, |g| {
                        if let Some(__n) = g.get_mut(guid) {
                        __n.transform.position = [x, y, z];
                    }
                    })?;
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetScale",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [sx, sy, sz] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.ui_transform.as_ref())
                    .map(|u| u.scale)
                    .unwrap_or([1.0, 1.0, 1.0]);
                Ok((sx as f64, sy as f64, sz as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetWorldPosition",
            lua.create_function(move |lua, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                if let Some(Some(resolved)) = with_ui_graph_ref(lua, |g| {
                    let [vp_w, vp_h] = g.viewport;
                    g.resolve_node_world_transform(guid, vp_w, vp_h)
                        .map(|r| (r.pos_px[0], vp_h - r.pos_px[1], r.world_z))
                })? {
                    return Ok((resolved.0 as f64, resolved.1 as f64, resolved.2 as f64));
                }
                let store = lock_entities(&e)?;
                let mut total = [0.0_f32; 3];
                let mut seen = std::collections::HashSet::new();
                let mut cur = Some(guid);
                while let Some(g) = cur {
                    if !seen.insert(g) {
                        break;
                    }
                    let Some(rec) = store.get(g) else {
                        break;
                    };
                    if let Some(u) = rec.ui_transform.as_ref() {
                        total[0] += u.pos[0];
                        total[1] += u.pos[1];
                        total[2] += u.pos[2];
                    }
                    cur = rec.parent;
                }
                Ok((total[0] as f64, total[1] as f64, total[2] as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetRotation",
            lua.create_function(move |lua, (self_val, rot): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                let Some(rv) = finite_f32(rot) else {
                    return Ok(());
                };
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.ui_transform
                        .get_or_insert_with(UiTransformData::default)
                        .rotation = rv;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.transform.rotation_deg = rv;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetScale",
            lua.create_function(
                move |lua, (self_val, sx, sy, sz): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_guid(&self_val)?;
                    let (Some(sx), Some(sy), Some(sz)) = (
                        finite_f32(sx),
                        finite_f32(sy.unwrap_or(sx)),
                        finite_f32(sz.unwrap_or(sx)),
                    ) else {
                        return Ok(());
                    };
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.ui_transform
                            .get_or_insert_with(UiTransformData::default)
                            .scale = [sx, sy, sz];
                    }
                    with_ui_graph_mut(lua, |g| {
                        if let Some(__n) = g.get_mut(guid) {
                        __n.transform.scale = [sx, sy, sz];
                    }
                    })?;
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetLocalPosition",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [x, y, z] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.ui_transform.as_ref())
                    .map(|u| u.pos)
                    .unwrap_or([0.0, 0.0, 0.0]);
                Ok((x as f64, y as f64, z as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetRotation",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.ui_transform.as_ref())
                    .map(|u| u.rotation as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "GetWorldScale",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let [sx, sy, sz] = lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.ui_transform.as_ref())
                    .map(|u| u.scale)
                    .unwrap_or([1.0, 1.0, 1.0]);
                Ok((sx as f64, sy as f64, sz as f64))
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetFacing",
            lua.create_function(move |lua, (self_val, facing): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.ui_transform
                        .get_or_insert_with(UiTransformData::default)
                        .facing = facing;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(a) = g.get_mut(guid).and_then(|n| n.ui_anim.as_mut()) {
                        a.facing = facing;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetHAnchor",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.ui_transform
                        .get_or_insert_with(UiTransformData::default)
                        .h_anchor = anchor;
                }
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    let Some(__rec) = g.get_mut(guid) else { return; };
                    let t = &mut __rec.transform;
                    t.h_anchor = anchor;
                    t.has_h_anchor = true;
                })?;
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "SetMaxPropUpscale",
        lua.create_function(|lua, (self_val, max_scale): (Value, f64)| {
            let guid = extract_guid(&self_val)?;
            let val = finite_f32(max_scale).filter(|v| *v > 0.0);
            with_ui_graph_mut(lua, |g| {
                if let Some(__n) = g.get_mut(guid) {
                        __n.transform.max_prop_upscale = val;
                    }
            })?;
            Ok(())
        })?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetScaleMode",
            lua.create_function(move |lua, (self_val, mode): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.ui_transform
                        .get_or_insert_with(UiTransformData::default)
                        .scale_mode = mode;
                }
                with_ui_graph_mut(lua, |g| {
                    if let Some(__n) = g.get_mut(guid) {
                        __n.transform.scale_mode = mode;
                    }
                })?;
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "SetScissor",
        lua.create_function(|lua, args: MultiValue| {
            let mut it = args.into_iter();
            let Some(self_val) = it.next() else {
                return Ok(());
            };
            let guid = extract_guid(&self_val)?;
            let nums: Vec<f32> = it
                .filter_map(|v| match v {
                    Value::Number(n) => finite_f32(n),
                    Value::Integer(i) => finite_f32(i as f64),
                    _ => None,
                })
                .collect();
            let rect = if nums.len() >= 4 {
                Some(ScissorRect::new(nums[0], nums[1], nums[2], nums[3]))
            } else {
                None
            };
            with_ui_graph_mut(lua, |g| {
                if let Some(__n) = g.get_mut(guid) {
                        __n.transform.local_scissor = rect;
                    }
            })?;
            Ok(())
        })?,
    )?;
    {
        let e = Arc::clone(&bridge.entities);
        proto.set(
            "SetVAnchor",
            lua.create_function(move |lua, (self_val, anchor): (Value, i32)| {
                let guid = extract_guid(&self_val)?;
                if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                    r.ui_transform
                        .get_or_insert_with(UiTransformData::default)
                        .v_anchor = anchor;
                }
                with_live_ui_graph_mut(lua, &e, guid, |g| {
                    let Some(__rec) = g.get_mut(guid) else { return; };
                    let t = &mut __rec.transform;
                    t.v_anchor = anchor;
                    t.has_v_anchor = true;
                })?;
                Ok(())
            })?,
        )?;
    }
    proto.set("UpdateTransform", lua.create_function(|_, _self: Value| Ok(()))?)?;
    Ok(())
}

/// Installs the 22 headless visual-only manager class tables with real
/// `LightWatcher`, `ShadowManager`, `RoadManager`, `MapLayerManager`,
/// `EnvelopeManager`, `FontManager`, `MiniMap`, `MapExplorer` hooks plus a safe
/// `__index` no-op closure fallback ONLY on these visual-only tables.
fn install_headless_managers(lua: &Lua, bridge: &SimWorldBridge) -> mlua::Result<()> {
    let noop: Function = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let attach_noop_mt = |proto: &Table| -> mlua::Result<()> {
        let mt = lua.create_table()?;
        let noop_clone = noop.clone();
        mt.set(
            "__index",
            lua.create_function(move |_, (_tbl, _key): (Table, Value)| Ok(noop_clone.clone()))?,
        )?;
        proto.set_metatable(Some(mt));
        Ok(())
    };

    let manager_names = [
        "ShadowManager",
        "RoadManager",
        "EnvelopeManager",
        "FontManager",
        "MapLayerManager",
        "MiniMap",
        "ShardNetwork",
        "MapExplorer",
        "ShardClient",
        "DebugRender",
        "LightWatcher",
        "WaveComponent",
        "ClientSleepable",
        "ServerNonSleepable",
        "GroundCreepEntity",
        "TextEditWidget",
        "Image",
        "GraphicsOptions",
        "TwitchOptions",
        "AccountManager",
        "NineSlice",
        "VideoWidget",
    ];
    for name in manager_names {
        let (proto, _) = install_class_table(lua, name)?;
        attach_noop_mt(&proto)?;
    }

    // LightWatcher: backed by EntityStore::get_light_at_point
    {
        let (lw, _) = install_class_table(lua, "LightWatcher")?;
        lw.set("GetLightAngle", lua.create_function(|_, _self: Value| Ok(0.0_f64))?)?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "GetLightValue",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let store = lock_entities(&e)?;
                let [x, _, z] = store.get_world_position(guid);
                Ok(store.get_light_at_point(x, z) as f64)
            })?,
        )?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "IsInLight",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                let store = lock_entities(&e)?;
                let [x, _, z] = store.get_world_position(guid);
                let val = store.get_light_at_point(x, z);
                let thresh = store
                    .get(guid)
                    .and_then(|r| r.light_watcher.as_ref())
                    .map(|w| w.light_thresh)
                    .unwrap_or(0.075);
                Ok(val >= thresh)
            })?,
        )?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "SetLightThresh",
            lua.create_function(move |_, (self_val, val): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                if let Some(v) = finite_f32(val) {
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.light_watcher
                            .get_or_insert_with(LightWatcherData::default)
                            .light_thresh = v;
                    }
                }
                Ok(())
            })?,
        )?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "SetDarkThresh",
            lua.create_function(move |_, (self_val, val): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                if let Some(v) = finite_f32(val) {
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.light_watcher
                            .get_or_insert_with(LightWatcherData::default)
                            .dark_thresh = v;
                    }
                }
                Ok(())
            })?,
        )?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "SetMinLightThresh",
            lua.create_function(move |_, (self_val, val): (Value, f64)| {
                let guid = extract_guid(&self_val)?;
                if let Some(v) = finite_f32(val) {
                    if let Some(r) = lock_entities(&e)?.get_mut(guid) {
                        r.light_watcher
                            .get_or_insert_with(LightWatcherData::default)
                            .min_light_thresh = v;
                    }
                }
                Ok(())
            })?,
        )?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "GetTimeInLight",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light_watcher.as_ref())
                    .filter(|w| w.in_light)
                    .map(|w| w.time_in_state as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
        let e = Arc::clone(&bridge.entities);
        lw.set(
            "GetTimeInDark",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_guid(&self_val)?;
                Ok(lock_entities(&e)?
                    .get(guid)
                    .and_then(|r| r.light_watcher.as_ref())
                    .filter(|w| !w.in_light)
                    .map(|w| w.time_in_state as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }

    // ShadowManager
    {
        let (sm, _) = install_class_table(lua, "ShadowManager")?;
        sm.set("SetTexture", noop.clone())?;
        sm.set("GenerateQuadTree", noop.clone())?;
    }

    // RoadManager
    {
        let (rm, _) = install_class_table(lua, "RoadManager")?;
        rm.set(
            "BeginRoad",
            lua.create_function(|lua, _self: Value| {
                with_aux_mut(lua, |a| a.next_road_point_count = 0)
            })?,
        )?;
        rm.set(
            "AddControlPoint",
            lua.create_function(|lua, _args: MultiValue| {
                with_aux_mut(lua, |a| a.next_road_point_count += 1)
            })?,
        )?;
        rm.set(
            "AddSmoothedPoint",
            lua.create_function(|lua, _args: MultiValue| {
                with_aux_mut(lua, |a| a.next_road_point_count += 1)
            })?,
        )?;
        rm.set("SetStripEffect", noop.clone())?;
        rm.set("SetStripTextures", noop.clone())?;
        rm.set("GenerateVB", noop.clone())?;
        rm.set("GenerateQuadTree", noop.clone())?;
        rm.set("IsOnRoad", lua.create_function(|_, _args: MultiValue| Ok(false))?)?;
    }

    // MapLayerManager
    {
        let (mlm, _) = install_class_table(lua, "MapLayerManager")?;
        mlm.set(
            "CreateRenderLayer",
            lua.create_function(|lua, _args: MultiValue| {
                with_aux_mut(lua, |a| {
                    a.next_layer_handle = a.next_layer_handle.saturating_add(1);
                    a.next_layer_handle
                })
            })?,
        )?;
        mlm.set("SetPrimaryColor", noop.clone())?;
        mlm.set("SetSecondaryColor", noop.clone())?;
        mlm.set("SetSecondaryColorDusk", noop.clone())?;
        mlm.set("SetMinimapColor", noop.clone())?;
    }

    // EnvelopeManager
    {
        let (em, _) = install_class_table(lua, "EnvelopeManager")?;
        em.set("AddColourEnvelope", noop.clone())?;
        em.set("AddVector2Envelope", noop.clone())?;
        em.set("AddVector3Envelope", noop.clone())?;
    }

    // FontManager
    {
        let (fm, _) = install_class_table(lua, "FontManager")?;
        fm.set("RegisterFont", noop.clone())?;
    }

    // MiniMap
    {
        let (mm, _) = install_class_table(lua, "MiniMap")?;
        mm.set("IsVisible", lua.create_function(|_, _self: Value| Ok(false))?)?;
        mm.set("GetZoom", lua.create_function(|_, _self: Value| Ok(1.0_f64))?)?;
        mm.set("WorldPosToMapPos", lua.create_function(|_, _args: MultiValue| Ok((0.0_f64, 0.0_f64, 0.0_f64)))?)?;
        mm.set("MapPosToWorldPos", lua.create_function(|_, _args: MultiValue| Ok((0.0_f64, 0.0_f64, 0.0_f64)))?)?;
        mm.set("ContinuouslyClearRevealedAreas", noop.clone())?;
        mm.set("DrawForgottenFogOfWar", noop.clone())?;
        mm.set("AddAtlas", noop.clone())?;
        mm.set("ClearRevealedAreas", noop.clone())?;
        mm.set("EnableFogOfWar", noop.clone())?;
        mm.set("ResetOffset", noop.clone())?;
        mm.set("SetEffects", noop.clone())?;
        mm.set("ShowArea", noop.clone())?;
        mm.set("ToggleVisibility", noop.clone())?;
    }

    // MapExplorer
    {
        let (me, _) = install_class_table(lua, "MapExplorer")?;
        me.set("IsTileSeeable", lua.create_function(|_, _args: MultiValue| Ok(true))?)?;
        me.set("IsWorldPosInFog", lua.create_function(|_, _args: MultiValue| Ok(false))?)?;
        me.set("RecordMap", lua.create_function(|_, _self: Value| Ok(""))?)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netvar_bindings::install_netvar_constructors;
    use crate::save_loader::PersistentStore;
    use crate::server_env::{DedicatedServerConfig, ServerRuntimeState};
    use opendst_world::map_grid::{Pathfinder, ServerMap};
    use opendst_world::netvars::NetVarStore;
    use opendst_world::world::ShardKind;

    fn make_test_bridge() -> (Lua, SimWorldBridge) {
        let lua = Lua::new();
        let entities = Arc::new(Mutex::new(EntityStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(16, 16, Vec::new())));
        let pathfinder = Arc::new(Mutex::new(Pathfinder::new()));
        let netvars = Arc::new(Mutex::new(NetVarStore::new()));
        let cfg = DedicatedServerConfig {
            shard_kind: ShardKind::Master,
            shard_id: "1".to_string(),
            session_id: "test-session".to_string(),
            world_save_lua: String::new(),
            world_name: "TestWorld".to_string(),
            seed: 42,
        };
        let state = Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg)));
        let persistent_store = PersistentStore::new();
        let bridge = SimWorldBridge::new(entities, map, pathfinder, netvars, state, persistent_store);
        install_netvar_constructors(&lua, Arc::clone(&bridge.netvars)).unwrap();
        install_entity_bridge(&lua, &bridge).unwrap();
        (lua, bridge)
    }

    #[test]
    fn add_components_attach_to_ents_and_allocate_unique_network_ids() {
        let (lua, bridge) = make_test_bridge();
        let (g1, g2) = {
            let mut s = lock_entities(&bridge.entities).unwrap();
            (s.create_entity().unwrap(), s.create_entity().unwrap())
        };
        lua.globals()
            .set(
                "Ents",
                lua.load(&format!("return {{ [{g1}] = {{ GUID = {g1} }}, [{g2}] = {{ GUID = {g2} }} }}"))
                    .eval::<Table>()
                    .unwrap(),
            )
            .unwrap();
        let e1 = make_component_instance(&lua, "Entity", g1).unwrap();
        let e2 = make_component_instance(&lua, "Entity", g2).unwrap();
        lua.globals().set("E1", e1).unwrap();
        lua.globals().set("E2", e2).unwrap();

        lua.load(
            r#"
            -- Monkey-patch pattern used by scripts/entityscript.lua
            local AddNetworkProxy = Entity.AddNetwork
            local patched = 0
            function Entity:AddNetwork()
                patched = patched + 1
                return AddNetworkProxy(self)
            end
            E1:AddTransform()
            E1:AddPhysics()
            E1:AddLight()
            E1:AddNetwork()
            E2:AddNetwork()
            E1:AddTag("Tree")
            E1:AddTag("burnable")
            assert(patched == 2)
            assert(Ents[E1:GetGUID()].Transform ~= nil)
            assert(Ents[E1:GetGUID()].Physics ~= nil)
            assert(Ents[E1:GetGUID()].Light ~= nil)
            assert(Ents[E1:GetGUID()].Network ~= nil)
            assert(E1:HasTag("tree"))
            assert(E1:HasAllTags("TREE", "burnable"))
            assert(E1:HasAllTags({"tree", "burnable"}))
            assert(not E1:HasAllTags("tree", "missing"))
            assert(E1:HasAnyTag("missing", "BURNABLE"))
            assert(E1:HasAnyTag({"missing", "tree"}))
            assert(not E1:HasAnyTag("missing"))
            E1:RemoveTag("burnable")
            assert(not E1:HasTag("burnable"))
        "#,
        )
        .exec()
        .unwrap();

        let s = lock_entities(&bridge.entities).unwrap();
        let n1 = s.get(g1).unwrap().network.as_ref().unwrap().network_id;
        let n2 = s.get(g2).unwrap().network.as_ref().unwrap().network_id;
        assert!(n1 > 0 && n2 > 0 && n1 != n2);
    }

    #[test]
    fn transform_physics_light_follower_and_nan_rejection() {
        let (lua, bridge) = make_test_bridge();
        let (g1, g2) = {
            let mut s = lock_entities(&bridge.entities).unwrap();
            (s.create_entity().unwrap(), s.create_entity().unwrap())
        };
        let ents = lua
            .load(&format!("return {{ [{g1}] = {{ GUID = {g1} }}, [{g2}] = {{ GUID = {g2} }} }}"))
            .eval::<Table>()
            .unwrap();
        lua.globals().set("Ents", ents).unwrap();
        lua.globals().set("E1", make_component_instance(&lua, "Entity", g1).unwrap()).unwrap();
        lua.globals().set("E2", make_component_instance(&lua, "Entity", g2).unwrap()).unwrap();

        lua.load(
            r#"
            local t1 = E1:AddTransform()
            local t2 = E2:AddTransform()
            t1:SetPosition(10, 0, 5)
            t1:SetPosition(0/0, 99, 99) -- rejected NaN
            local x, y, z = t1:GetWorldPosition()
            assert(x == 10 and y == 0 and z == 5)
            t1:OffsetPosition(2, 1, -3)
            x, y, z = t1:GetWorldPosition()
            assert(x == 12 and y == 1 and z == 2)
            t1:SetRotation(90)
            t1:SetRotation(1/0) -- rejected Inf
            assert(t1:GetRotation() == 90)
            t1:SetScale(2, 3, 4)
            t2:SetFromProxy(E1)
            local sx, sy, sz = t2:GetScale()
            assert(sx == 2 and sy == 3 and sz == 4 and t2:GetRotation() == 90)

            local wx, wy, wz = E1:LocalToWorldSpace(1, 0, 0)
            local lx, ly, lz = E1:WorldToLocalSpace(wx, wy, wz)
            assert(math.abs(lx - 1) < 1e-4 and math.abs(ly) < 1e-4 and math.abs(lz) < 1e-4)

            local p = E1:AddPhysics()
            p:SetMotorVel(3, 0, 4)
            assert(math.abs(p:GetMotorSpeed() - 5) < 1e-4)
            p:SetCollisionCallback(function() end)
            p:Stop()
            assert(p:GetMotorSpeed() == 0)
            p:Teleport(1, 2, 3)
            x, y, z = t1:GetWorldPosition()
            assert(x == 1 and y == 2 and z == 3)
            p:SetCollisionMask(1, 4)
            p:CollidesWith(8)
            p:ClearCollidesWith(4)
            assert(p:GetCollisionMask() == 9)

            local l = E1:AddLight()
            l:SetRadius(5)
            l:SetIntensity(0.8)
            l:SetFalloff(0.6)
            l:SetColour(0.2, 0.4, 0.6)
            l:Enable(true)
            assert(l:IsEnabled() and l:GetCalculatedRadius() == 5)
            local lw = E1:AddLightWatcher()
            assert(lw:GetLightValue() > 0.5 and lw:IsInLight())

            local f = E2:AddFollower()
            f:FollowSymbol(E1:GetGUID(), "swap_object", 1, 2, 3)
            assert(f:GetLeader() == Ents[E1:GetGUID()])
            assert(f:IsLeaderSame(E1))
            f:StopFollowing()
            assert(f:GetLeader() == nil)

            -- Static PhysicsWaker.SetMaxPhysicsRadius call (scripts/main.lua:483)
            PhysicsWaker.SetMaxPhysicsRadius(12.5)
        "#,
        )
        .exec()
        .unwrap();

        let s = lock_entities(&bridge.entities).unwrap();
        assert!((s.max_physics_radius - 12.5).abs() < 1e-4);
    }

    #[test]
    fn retire_prevents_recursion_and_clears_callbacks_and_flush_netvars_works() {
        let (lua, bridge) = make_test_bridge();
        let g = lock_entities(&bridge.entities).unwrap().create_entity().unwrap();
        let ents = lua
            .load(&format!("return {{ [{g}] = {{ GUID = {g} }} }}"))
            .eval::<Table>()
            .unwrap();
        lua.globals().set("Ents", ents).unwrap();
        lua.globals().set("E", make_component_instance(&lua, "Entity", g).unwrap()).unwrap();

        lua.load(
            r#"
            REMOVE_COUNT = 0
            function OnRemoveEntity(guid)
                REMOVE_COUNT = REMOVE_COUNT + 1
                E:Retire() -- re-entrant call must be ignored
            end
            EVENTS = {}
            function PushEntityEvent(guid, ev, data)
                table.insert(EVENTS, ev)
            end
            local nv = net_bool(E:GetGUID(), "flag", "flagdirty")
            nv:set(true)
            E:FlushLocalDirtyNetVars()
            assert(EVENTS[1] == "flagdirty")
            E:PushEvent("custom_ev")
            assert(EVENTS[2] == "custom_ev")

            -- Headless manager fallback __index works only on visual managers
            local sm = E:AddShadowManager()
            sm:AnyUnknownRenderHook(1, 2, 3)
            local tw = E:AddTextWidget()
            tw:SetString("hi")
            assert(tw:GetString() == "hi")
            local iw = E:AddImageWidget()
            iw:SetSize(64, 32)
            local w, h = iw:GetSize()
            assert(w == 64 and h == 32)

            local p = E:AddPhysics()
            p:SetCollisionCallback(function() end)
            E:Retire()
            assert(not E:IsValid())
            assert(REMOVE_COUNT == 1)

            -- PostProcessor handles & state
            local h1 = PostProcessor:AddTextureSampler("a")
            local h2 = PostProcessor:AddUniformVariable("b", 2)
            assert(h1 > 0 and h2 > h1)
            PostProcessor:SetBloomEnabled(true)
            assert(PostProcessor:IsBloomEnabled())
        "#,
        )
        .exec()
        .unwrap();

        let cbs = get_collision_cb_table(&lua).unwrap();
        assert!(matches!(cbs.raw_get::<Value>(g as i64).unwrap(), Value::Nil));
    }

    #[test]
    fn parent_platform_limbo_widgets_vfx_and_managers_work_in_isolation() {
        let (lua, bridge) = make_test_bridge();
        let (gp, gc, gplat) = {
            let mut s = lock_entities(&bridge.entities).unwrap();
            (
                s.create_entity().unwrap(),
                s.create_entity().unwrap(),
                s.create_entity().unwrap(),
            )
        };
        let ents = lua
            .load(&format!(
                "return {{ [{gp}] = {{ GUID = {gp} }}, [{gc}] = {{ GUID = {gc} }}, [{gplat}] = {{ GUID = {gplat} }} }}"
            ))
            .eval::<Table>()
            .unwrap();
        lua.globals().set("Ents", ents).unwrap();
        lua.globals().set("P", make_component_instance(&lua, "Entity", gp).unwrap()).unwrap();
        lua.globals().set("C", make_component_instance(&lua, "Entity", gc).unwrap()).unwrap();
        lua.globals().set("PL", make_component_instance(&lua, "Entity", gplat).unwrap()).unwrap();

        lua.load(
            r#"
            local pt = P:AddTransform()
            pt:SetPosition(10, 0, 20)
            pt:SetRotation(90)
            local ct = C:AddTransform()
            ct:SetPosition(2, 0, 0)
            C:SetParent(P)
            assert(C:GetParent() == Ents[P:GetGUID()])
            C:SetPlatform(PL)
            assert(C:GetPlatform() == Ents[PL:GetGUID()])
            C:SetInLimbo(true)
            assert(C:IsInLimbo())
            C:SetInLimbo(false)
            assert(not C:IsInLimbo())
            C:Hide()
            assert(not C:IsVisible())
            C:Show()
            assert(C:IsVisible())
            C:SetPrefabName("wilson")
            assert(C:GetPrefabName() == "wilson")
            C:SetName("Wilson")
            assert(string.find(C:GetDebugString(), "wilson") ~= nil)
            C:SetAABB(1.5, 2.5)
            local wx, wy, wz = C:LocalToWorldSpaceIncParent(0, 1, 0)
            assert(math.abs(wx - 12) < 1e-4 and math.abs(wy - 1) < 1e-4 and math.abs(wz - 20) < 1e-4)

            local ds = C:AddDynamicShadow()
            ds:Enable(true)
            ds:SetSize(2.0, 1.0)
            local mm = C:AddMiniMapEntity()
            mm:SetIcon("wilson.png")
            mm:SetAlwaysOutsideVRS(true)
            assert(mm:GetAlwaysOutsideVRS())
            mm:SetRestriction("ghost")
            assert(mm:EntityHasRestriction("ghost"))
            local vfx = C:AddVFXEffect()
            vfx:InitEmitters(2)
            vfx:SetRenderResources(0, "tex", "shader")
            vfx:SetMaxNumParticles(0, 16)
            vfx:SetMaxLifetime(0, 1.5)
            local lbl = C:AddLabel()
            lbl:SetText("hello")
            lbl:SetFont("body")
            lbl:SetFontSize(18)
            lbl:SetWorldOffset(0, 2, 0)
            lbl:SetUIOffset(1, 1, 0)
            lbl:SetColour(1, 0.5, 0.25)
            lbl:Enable(true)
            local gc = C:AddGroundCreep()
            assert(gc:OnCreep(0, 0, 0) == false)
            assert(gc:GetAsString() == "")
            local ut = C:AddUITransform()
            ut:SetPosition(5, 6, 7)
            ut:SetScale(2, 2, 2)
            ut:SetRotation(45)
            local ux, uy, uz = ut:GetLocalPosition()
            assert(ux == 5 and uy == 6 and uz == 7 and ut:GetRotation() == 45)
            local mlm = C:AddMapLayerManager()
            assert(mlm:CreateRenderLayer(0) == 1)
            local me = C:AddMapExplorer()
            assert(me:IsTileSeeable(0, 0) == true)
            local rm = C:AddRoadManager()
            rm:BeginRoad()
            rm:AddControlPoint(0, 0)
            assert(rm:IsOnRoad(0, 0) == false)
            C:Remove()
            assert(not C:IsValid())
        "#,
        )
        .exec()
        .unwrap();

        // Confirm Transform/Physics/Entity do NOT have a no-op __index fallback.
        let has_missing_method = lua
            .load("return Transform.NoSuchMethod == nil and Physics.NoSuchMethod == nil and Entity.NoSuchMethod == nil")
            .eval::<bool>()
            .unwrap();
        assert!(has_missing_method);
    }

    #[test]
    fn set_parent_and_optional_guids_propagate_errors_and_retire_clears_aux_state() {
        let (lua, bridge) = make_test_bridge();
        let (ga, gb, gc) = {
            let mut s = lock_entities(&bridge.entities).unwrap();
            (
                s.create_entity().unwrap(),
                s.create_entity().unwrap(),
                s.create_entity().unwrap(),
            )
        };
        let ents = lua
            .load(&format!(
                "return {{ [{ga}] = {{ GUID = {ga} }}, [{gb}] = {{ GUID = {gb} }}, [{gc}] = {{ GUID = {gc} }} }}"
            ))
            .eval::<Table>()
            .unwrap();
        lua.globals().set("Ents", ents).unwrap();
        lua.globals().set("EA", make_component_instance(&lua, "Entity", ga).unwrap()).unwrap();
        lua.globals().set("EB", make_component_instance(&lua, "Entity", gb).unwrap()).unwrap();
        lua.globals().set("EC", make_component_instance(&lua, "Entity", gc).unwrap()).unwrap();

        lua.load(
            r#"
            EA:SetAABB(1.0, 2.0, 3.0, 4.0, 5.0, 6.0)
            EB:SetParent(EA)
            EC:SetParent(EB)

            -- Cyclic SetParent must error and keep EB's parent intact.
            assert(not pcall(function() EA:SetParent(EC) end))
            assert(EB:GetParent() == Ents[EA:GetGUID()])
            -- Non-existent GUID must error.
            assert(not pcall(function() EA:SetParent(999999) end))
            -- Invalid non-nil/non-false handles must error across all optional-guid callers.
            assert(not pcall(function() EA:SetParent("bad") end))
            assert(not pcall(function() EA:SetPlatform("bad") end))
            local tr = EA:AddTransform()
            assert(not pcall(function() tr:SetFromProxy("bad") end))
            local ph = EA:AddPhysics()
            assert(not pcall(function() ph:ConstrainTo("bad") end))
            assert(not pcall(function() ph:P2PConstrainTo("bad") end))
            local fl = EA:AddFollower()
            assert(not pcall(function() fl:FollowSymbol("bad", "swap") end))
            assert(not pcall(function() fl:SetLeader("bad") end))
            assert(not pcall(function() fl:IsLeaderSame("bad") end))
            local mm = EA:AddMiniMapEntity()
            assert(not pcall(function() mm:CopyIcon("bad") end))

            -- nil and false still cleanly unparent/clear optional handles.
            EB:SetParent(nil)
            assert(EB:GetParent() == nil)
            EC:SetParent(false)
            assert(EC:GetParent() == nil)
            EA:SetPlatform(false)
            assert(EA:GetPlatform() == nil)
        "#,
        )
        .exec()
        .unwrap();

        assert!(with_aux_ref(&lua, |aux| aux.aabbs.contains_key(&ga)).unwrap());
        clear_entity_aux_state(&lua, ga).unwrap();
        assert!(!with_aux_ref(&lua, |aux| aux.aabbs.contains_key(&ga)).unwrap());

        // Re-set AABB and verify Retire clears it too.
        lua.load("EA:SetAABB(1.0, 2.0)").exec().unwrap();
        assert!(with_aux_ref(&lua, |aux| aux.aabbs.contains_key(&ga)).unwrap());
        lua.load("EA:Retire()").exec().unwrap();
        assert!(!with_aux_ref(&lua, |aux| aux.aabbs.contains_key(&ga)).unwrap());
    }
}
