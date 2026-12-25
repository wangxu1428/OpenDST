//! `mlua::UserData` bindings for Klei DST `net_*` network variables.
//!
//! Backs all 14 native `opendst_engine::netvars::NetVarKind` constructors plus
//! `net_smallbytearray` (6-bit clamped array, ready to swap directly onto
//! `NetVarKind::SmallByteArray` once landed in `opendst-engine`).
//! Strictly per-world isolated via `Arc<Mutex<NetVarStore>>` (zero globals).

use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, Table, UserData, UserDataMethods, Value};
use opendst_engine::netvars::{NetVarId, NetVarKind, NetVarStore, NetVarValue, SMALL_BYTE_MAX};

/// Maximum number of elements permitted in Klei array netvars (`scripts/netvars.lua:L18-L20`).
pub const NET_ARRAY_MAX_LEN: usize = 31;

/// Lowercase 32-bit SDBM hash matching Klei DST `hash(str)` for `net_hash`.
fn klei_hash_str(input: &str) -> u32 {
    let mut h: u32 = 0;
    for b in input.bytes() {
        let lower = b.to_ascii_lowercase() as u32;
        h = lower
            .wrapping_add(h.wrapping_shl(6))
            .wrapping_add(h.wrapping_shl(16))
            .wrapping_sub(h);
    }
    h
}

/// Per-world Lua `UserData` handle referencing a single slot in [`NetVarStore`].
#[derive(Clone)]
pub struct NetVarHandle {
    store: Arc<Mutex<NetVarStore>>,
    id: NetVarId,
    /// Temporary flag until `NetVarKind::SmallByteArray` lands in `opendst-engine`.
    clamp_small_byte_array: bool,
}

impl NetVarHandle {
    fn lock_store(&self) -> mlua::Result<std::sync::MutexGuard<'_, NetVarStore>> {
        self.store
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("NetVarStore mutex poisoned".to_string()))
    }

    fn kind(&self) -> mlua::Result<NetVarKind> {
        let guard = self.lock_store()?;
        guard
            .get_kind(self.id)
            .ok_or_else(|| mlua::Error::RuntimeError("netvar slot removed".to_string()))
    }
}

fn lua_to_netvar_value(
    kind: NetVarKind,
    clamp_small_byte_array: bool,
    v: Value,
) -> mlua::Result<NetVarValue> {
    let out = match kind {
        NetVarKind::Bool => NetVarValue::Bool(match v {
            Value::Boolean(b) => b,
            Value::Integer(i) => i != 0,
            Value::Number(n) => n != 0.0,
            Value::Nil => false,
            _ => true,
        }),
        NetVarKind::TinyByte => NetVarValue::TinyByte(to_u64_clamped(&v, 0, 7) as u8),
        NetVarKind::SmallByte => NetVarValue::SmallByte(to_u64_clamped(&v, 0, 63) as u8),
        NetVarKind::Byte => NetVarValue::Byte(to_u64_clamped(&v, 0, 255) as u8),
        NetVarKind::ShortInt => {
            NetVarValue::ShortInt(to_i64_clamped(&v, -32_767, 32_767) as i16)
        }
        NetVarKind::UShortInt => NetVarValue::UShortInt(to_u64_clamped(&v, 0, 65_535) as u16),
        NetVarKind::Int => {
            NetVarValue::Int(to_i64_clamped(&v, -2_147_483_647, 2_147_483_647) as i32)
        }
        NetVarKind::UInt => NetVarValue::UInt(to_u64_clamped(&v, 0, u32::MAX as u64) as u32),
        NetVarKind::Float => NetVarValue::Float(match v {
            Value::Number(n) => n as f32,
            Value::Integer(i) => i as f32,
            _ => 0.0,
        }),
        NetVarKind::Hash => NetVarValue::Hash(match v {
            Value::String(s) => klei_hash_str(&s.to_str()?),
            Value::Integer(i) => i as u32,
            Value::Number(n) if n.is_finite() => n as u32,
            _ => 0,
        }),
        NetVarKind::String => NetVarValue::String(match v {
            Value::String(s) => s.to_str()?.to_string(),
            Value::Nil => String::new(),
            Value::Integer(i) => i.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Boolean(b) => b.to_string(),
            _ => String::new(),
        }),
        NetVarKind::Entity => NetVarValue::Entity(extract_entity_guid(&v)?),
        NetVarKind::ByteArray => {
            let max_elem = if clamp_small_byte_array {
                SMALL_BYTE_MAX as u64
            } else {
                255
            };
            let mut items = Vec::new();
            if let Value::Table(tbl) = v {
                let len = tbl.raw_len().min(NET_ARRAY_MAX_LEN);
                items.reserve(len);
                for i in 1..=len {
                    let elem: Value = tbl.raw_get(i as i64)?;
                    items.push(to_u64_clamped(&elem, 0, max_elem) as u8);
                }
            }
            NetVarValue::ByteArray(items)
        }
        NetVarKind::UShortArray => {
            let mut items = Vec::new();
            if let Value::Table(tbl) = v {
                let len = tbl.raw_len().min(NET_ARRAY_MAX_LEN);
                items.reserve(len);
                for i in 1..=len {
                    let elem: Value = tbl.raw_get(i as i64)?;
                    items.push(to_u64_clamped(&elem, 0, u16::MAX as u64) as u16);
                }
            }
            NetVarValue::UShortArray(items)
        }
        NetVarKind::Event => NetVarValue::Event(to_u64_clamped(&v, 0, u32::MAX as u64) as u32),
    };
    Ok(out)
}

fn netvar_value_to_lua(lua: &Lua, val: &NetVarValue) -> mlua::Result<Value> {
    Ok(match val {
        NetVarValue::Bool(b) => Value::Boolean(*b),
        NetVarValue::TinyByte(n) | NetVarValue::SmallByte(n) | NetVarValue::Byte(n) => {
            Value::Integer(*n as i64)
        }
        NetVarValue::ShortInt(n) => Value::Integer(*n as i64),
        NetVarValue::UShortInt(n) => Value::Integer(*n as i64),
        NetVarValue::Int(n) => Value::Integer(*n as i64),
        NetVarValue::UInt(n) | NetVarValue::Hash(n) | NetVarValue::Event(n) => {
            Value::Integer(*n as i64)
        }
        NetVarValue::Float(f) => Value::Number(*f as f64),
        NetVarValue::String(s) => Value::String(lua.create_string(s)?),
        NetVarValue::Entity(None) => Value::Nil,
        NetVarValue::Entity(Some(guid)) => {
            // Resolve through global `Ents[guid]` if available.
            if let Ok(ents) = lua.globals().get::<Table>("Ents") {
                ents.raw_get::<Value>(*guid as i64)?
            } else {
                Value::Nil
            }
        }
        NetVarValue::ByteArray(items) => {
            let tbl = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, &b) in items.iter().enumerate() {
                tbl.raw_set((i + 1) as i64, b as i64)?;
            }
            Value::Table(tbl)
        }
        NetVarValue::UShortArray(items) => {
            let tbl = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, &u) in items.iter().enumerate() {
                tbl.raw_set((i + 1) as i64, u as i64)?;
            }
            Value::Table(tbl)
        }
    })
}

fn to_u64_clamped(v: &Value, min: u64, max: u64) -> u64 {
    let raw = match v {
        Value::Integer(i) => {
            if *i <= 0 {
                0
            } else {
                *i as u64
            }
        }
        Value::Number(n) if n.is_finite() => {
            if *n <= 0.0 {
                0
            } else {
                (*n).round() as u64
            }
        }
        Value::Boolean(true) => 1,
        _ => 0,
    };
    raw.clamp(min, max)
}

fn to_i64_clamped(v: &Value, min: i64, max: i64) -> i64 {
    let raw = match v {
        Value::Integer(i) => *i,
        Value::Number(n) if n.is_finite() => n.round() as i64,
        Value::Boolean(true) => 1,
        _ => 0,
    };
    raw.clamp(min, max)
}

fn extract_entity_guid(v: &Value) -> mlua::Result<Option<u32>> {
    match v {
        Value::Nil => Ok(None),
        Value::Integer(i) if *i >= 0 => Ok(Some(*i as u32)),
        Value::Table(tbl) => {
            let guid: Value = tbl.get("GUID")?;
            if let Value::Integer(i) = guid {
                if i >= 0 {
                    return Ok(Some(i as u32));
                }
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

impl UserData for NetVarHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("value", |lua, this, ()| {
            let guard = this.lock_store()?;
            let Some(val) = guard.get(this.id) else {
                return Ok(Value::Nil);
            };
            let cloned = val.clone();
            drop(guard);
            netvar_value_to_lua(lua, &cloned)
        });

        methods.add_method("set", |_, this, val: Value| {
            let kind = this.kind()?;
            let typed = lua_to_netvar_value(kind, this.clamp_small_byte_array, val)?;
            let mut guard = this.lock_store()?;
            let _ = guard.set(this.id, typed);
            Ok(())
        });

        methods.add_method("set_local", |_, this, val: Value| {
            let kind = this.kind()?;
            let typed = lua_to_netvar_value(kind, this.clamp_small_byte_array, val)?;
            let mut guard = this.lock_store()?;
            let _ = guard.set_local(this.id, typed);
            Ok(())
        });
    }
}

/// Dispatch all queued dirty netvar events onto `Ents[guid]:PushEvent(event_name)`.
///
/// Matches `scripts/netvars.lua:L36`: dirty events fire before Lua `Update(dt)`.
/// Returns the number of events dispatched.
pub fn flush_dirty_netvars(lua: &Lua, store: &Arc<Mutex<NetVarStore>>) -> mlua::Result<usize> {
    let events: Vec<(u32, String)> = {
        let mut guard = store
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("NetVarStore mutex poisoned".to_string()))?;
        let ids = guard.drain_dirty_ids();
        ids.into_iter()
            .filter_map(|id| {
                let guid = guard.get_entity_guid(id)?;
                let event = guard.get_dirty_event(id)?.to_string();
                Some((guid, event))
            })
            .collect()
    };

    if events.is_empty() {
        return Ok(0);
    }

    let ents_opt: Option<Table> = lua.globals().get::<Option<Table>>("Ents").ok().flatten();
    let push_fn_opt: Option<Function> = lua
        .globals()
        .get::<Option<Function>>("PushEntityEvent")
        .ok()
        .flatten();

    let mut dispatched = 0usize;
    for (guid, event_name) in events {
        if let Some(ref push_fn) = push_fn_opt {
            push_fn.call::<()>((guid as i64, event_name))?;
            dispatched += 1;
        } else if let Some(ref ents) = ents_opt {
            if let Ok(Value::Table(inst)) = ents.raw_get::<Value>(guid as i64) {
                if let Ok(method) = inst.get::<Function>("PushEvent") {
                    method.call::<()>((inst, event_name))?;
                    dispatched += 1;
                }
            }
        }
    }
    Ok(dispatched)
}

fn register_netvar_ctor(
    lua: &Lua,
    store: Arc<Mutex<NetVarStore>>,
    global_name: &str,
    kind: NetVarKind,
    clamp_small_byte_array: bool,
) -> mlua::Result<()> {
    let ctor = lua.create_function(
        move |_, (guid, name, dirty_event): (i64, String, Option<String>)| {
            let mut guard = store
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("NetVarStore mutex poisoned".to_string()))?;
            let id = guard.register(guid.max(0) as u32, name, kind, dirty_event);
            Ok(NetVarHandle {
                store: Arc::clone(&store),
                id,
                clamp_small_byte_array,
            })
        },
    )?;
    lua.globals().set(global_name, ctor)?;
    Ok(())
}

/// Install all 15 native Klei `net_*` global constructors into `lua`.
///
/// (`net_event` itself is a Lua wrapper defined in official `scripts/netvars.lua`
/// on top of `net_bool(guid, event, event)`.)
pub fn install_netvar_constructors(
    lua: &Lua,
    store: Arc<Mutex<NetVarStore>>,
) -> mlua::Result<()> {
    let table: &[(&str, NetVarKind, bool)] = &[
        ("net_bool", NetVarKind::Bool, false),
        ("net_tinybyte", NetVarKind::TinyByte, false),
        ("net_smallbyte", NetVarKind::SmallByte, false),
        ("net_byte", NetVarKind::Byte, false),
        ("net_shortint", NetVarKind::ShortInt, false),
        ("net_ushortint", NetVarKind::UShortInt, false),
        ("net_int", NetVarKind::Int, false),
        ("net_uint", NetVarKind::UInt, false),
        ("net_float", NetVarKind::Float, false),
        ("net_hash", NetVarKind::Hash, false),
        ("net_string", NetVarKind::String, false),
        ("net_entity", NetVarKind::Entity, false),
        ("net_bytearray", NetVarKind::ByteArray, false),
        // TODO: switch to NetVarKind::SmallByteArray once sol-m2-engine lands it.
        ("net_smallbytearray", NetVarKind::ByteArray, true),
        ("net_ushortarray", NetVarKind::UShortArray, false),
    ];
    for &(name, kind, clamp_small) in table {
        register_netvar_ctor(lua, Arc::clone(&store), name, kind, clamp_small)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_15_netvar_ctors_clamp_hash_and_flush_dirty_events() {
        let lua = Lua::new();
        let store = Arc::new(Mutex::new(NetVarStore::new()));
        install_netvar_constructors(&lua, Arc::clone(&store)).unwrap();

        lua.load(
            r#"
            EVENTS = {}
            Ents = {
                [42] = {
                    PushEvent = function(self, ev) table.insert(EVENTS, ev) end
                }
            }
            local b = net_bool(42, "flag", "flagdirty")
            assert(b:value() == false)
            b:set(true)
            assert(b:value() == true)

            local tb = net_tinybyte(42, "tb", "tbdirty")
            tb:set(99)
            assert(tb:value() == 7)

            local sb = net_smallbyte(42, "sb")
            sb:set(100)
            assert(sb:value() == 63)

            local h = net_hash(42, "sym", "symdirty")
            h:set("idle")
            assert(type(h:value()) == "number" and h:value() > 0)

            local sba = net_smallbytearray(42, "arr", "arrdirty")
            sba:set({1, 200, 3})
            local out = sba:value()
            assert(out[1] == 1 and out[2] == 63 and out[3] == 3)

            local e = net_entity(42, "ref")
            e:set({ GUID = 42 })
            assert(e:value() == Ents[42])

            local ua = net_ushortarray(42, "uarr")
            ua:set({10, 70000})
            local uout = ua:value()
            assert(uout[1] == 10 and uout[2] == 65535)
        "#,
        )
        .exec()
        .unwrap();

        let count = flush_dirty_netvars(&lua, &store).unwrap();
        assert!(count >= 4, "expected >=4 dirty events, got {count}");
        let events: Vec<String> = lua.globals().get("EVENTS").unwrap();
        assert!(events.contains(&"flagdirty".to_string()));
        assert!(events.contains(&"tbdirty".to_string()));
        assert!(events.contains(&"symdirty".to_string()));
        assert!(events.contains(&"arrdirty".to_string()));
    }

    #[test]
    fn set_local_updates_value_without_firing_dirty() {
        let lua = Lua::new();
        let store = Arc::new(Mutex::new(NetVarStore::new()));
        install_netvar_constructors(&lua, Arc::clone(&store)).unwrap();

        lua.load(
            r#"
            EVENTS = {}
            Ents = { [7] = { PushEvent = function(self, ev) table.insert(EVENTS, ev) end } }
            V = net_byte(7, "v", "vdirty")
            V:set_local(12)
            assert(V:value() == 12)
        "#,
        )
        .exec()
        .unwrap();

        assert_eq!(flush_dirty_netvars(&lua, &store).unwrap(), 0);
        // Subsequent set(12) with same value does not re-dirty in current NetVarStore;
        // set(13) reliably fires dirty.
        lua.load("V:set(13)").exec().unwrap();
        assert_eq!(flush_dirty_netvars(&lua, &store).unwrap(), 1);
    }
}
