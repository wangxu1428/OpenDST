//! Pure-Rust per-world store for Klei DST `net_*` replicated variables.
//!
//! No scripting runtime, platform, or process-global state. All types are `Send + Sync`.

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// Maximum value of a 3-bit `net_tinybyte`.
pub const TINY_BYTE_MAX: u8 = 7;
/// Maximum value of a 6-bit `net_smallbyte`.
pub const SMALL_BYTE_MAX: u8 = 63;

/// Opaque handle identifying a registered netvar within a [`NetVarStore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NetVarId(pub u32);

/// All 15 Klei DST `net_*` variable kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NetVarKind {
    Bool,
    /// 3-bit unsigned integer (`0..=7`).
    TinyByte,
    /// 6-bit unsigned integer (`0..=63`).
    SmallByte,
    Byte,
    ShortInt,
    UShortInt,
    Int,
    UInt,
    Float,
    Hash,
    String,
    Entity,
    ByteArray,
    /// 6-bit unsigned values (`0..=63`), at most 31 values in Klei's wire format.
    SmallByteArray,
    UShortArray,
    Event,
}

impl NetVarKind {
    /// Default zero/empty value for this netvar kind.
    pub fn default_value(self) -> NetVarValue {
        match self {
            Self::Bool => NetVarValue::Bool(false),
            Self::TinyByte => NetVarValue::TinyByte(0),
            Self::SmallByte => NetVarValue::SmallByte(0),
            Self::Byte => NetVarValue::Byte(0),
            Self::ShortInt => NetVarValue::ShortInt(0),
            Self::UShortInt => NetVarValue::UShortInt(0),
            Self::Int => NetVarValue::Int(0),
            Self::UInt => NetVarValue::UInt(0),
            Self::Float => NetVarValue::Float(0.0),
            Self::Hash => NetVarValue::Hash(0),
            Self::String => NetVarValue::String(String::new()),
            Self::Entity => NetVarValue::Entity(None),
            Self::ByteArray => NetVarValue::ByteArray(Vec::new()),
            Self::SmallByteArray => NetVarValue::SmallByteArray(Vec::new()),
            Self::UShortArray => NetVarValue::UShortArray(Vec::new()),
            Self::Event => NetVarValue::Event(0),
        }
    }
}

/// Typed value stored inside a [`NetVarStore`] slot.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum NetVarValue {
    Bool(bool),
    TinyByte(u8),
    SmallByte(u8),
    Byte(u8),
    ShortInt(i16),
    UShortInt(u16),
    Int(i32),
    UInt(u32),
    Float(f32),
    Hash(u32),
    String(String),
    Entity(Option<u32>),
    ByteArray(Vec<u8>),
    SmallByteArray(Vec<u8>),
    UShortArray(Vec<u16>),
    Event(u32),
}

impl NetVarValue {
    /// Return the [`NetVarKind`] matching this value variant.
    pub fn kind(&self) -> NetVarKind {
        match self {
            Self::Bool(_) => NetVarKind::Bool,
            Self::TinyByte(_) => NetVarKind::TinyByte,
            Self::SmallByte(_) => NetVarKind::SmallByte,
            Self::Byte(_) => NetVarKind::Byte,
            Self::ShortInt(_) => NetVarKind::ShortInt,
            Self::UShortInt(_) => NetVarKind::UShortInt,
            Self::Int(_) => NetVarKind::Int,
            Self::UInt(_) => NetVarKind::UInt,
            Self::Float(_) => NetVarKind::Float,
            Self::Hash(_) => NetVarKind::Hash,
            Self::String(_) => NetVarKind::String,
            Self::Entity(_) => NetVarKind::Entity,
            Self::ByteArray(_) => NetVarKind::ByteArray,
            Self::SmallByteArray(_) => NetVarKind::SmallByteArray,
            Self::UShortArray(_) => NetVarKind::UShortArray,
            Self::Event(_) => NetVarKind::Event,
        }
    }

    fn normalize(self) -> Self {
        match self {
            Self::TinyByte(v) => Self::TinyByte(v.min(TINY_BYTE_MAX)),
            Self::SmallByte(v) => Self::SmallByte(v.min(SMALL_BYTE_MAX)),
            Self::SmallByteArray(values) => Self::SmallByteArray(
                values.into_iter().map(|value| value.min(SMALL_BYTE_MAX)).collect(),
            ),
            other => other,
        }
    }

    fn bitwise_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Float(a), Self::Float(b)) => a.to_bits() == b.to_bits(),
            _ => self == other,
        }
    }
}

// Deserialize through the same normalization path used by `set` so serialized
// values cannot bypass the 6-bit domain of `net_smallbytearray`.
#[derive(Deserialize)]
enum NetVarValueRepr {
    Bool(bool),
    TinyByte(u8),
    SmallByte(u8),
    Byte(u8),
    ShortInt(i16),
    UShortInt(u16),
    Int(i32),
    UInt(u32),
    Float(f32),
    Hash(u32),
    String(String),
    Entity(Option<u32>),
    ByteArray(Vec<u8>),
    SmallByteArray(Vec<u8>),
    UShortArray(Vec<u16>),
    Event(u32),
}

impl<'de> Deserialize<'de> for NetVarValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = match NetVarValueRepr::deserialize(deserializer)? {
            NetVarValueRepr::Bool(value) => Self::Bool(value),
            NetVarValueRepr::TinyByte(value) => Self::TinyByte(value),
            NetVarValueRepr::SmallByte(value) => Self::SmallByte(value),
            NetVarValueRepr::Byte(value) => Self::Byte(value),
            NetVarValueRepr::ShortInt(value) => Self::ShortInt(value),
            NetVarValueRepr::UShortInt(value) => Self::UShortInt(value),
            NetVarValueRepr::Int(value) => Self::Int(value),
            NetVarValueRepr::UInt(value) => Self::UInt(value),
            NetVarValueRepr::Float(value) => Self::Float(value),
            NetVarValueRepr::Hash(value) => Self::Hash(value),
            NetVarValueRepr::String(value) => Self::String(value),
            NetVarValueRepr::Entity(value) => Self::Entity(value),
            NetVarValueRepr::ByteArray(value) => Self::ByteArray(value),
            NetVarValueRepr::SmallByteArray(value) => Self::SmallByteArray(value),
            NetVarValueRepr::UShortArray(value) => Self::UShortArray(value),
            NetVarValueRepr::Event(value) => Self::Event(value),
        };
        Ok(value.normalize())
    }
}

#[derive(Debug, Clone)]
struct NetVarEntry {
    entity_guid: u32,
    name: String,
    kind: NetVarKind,
    dirty_event: Option<String>,
    value: NetVarValue,
}

/// Per-world registry and dirty-tracking store for all `net_*` variables.
#[derive(Debug, Default)]
pub struct NetVarStore {
    entries: FxHashMap<NetVarId, NetVarEntry>,
    entity_vars: FxHashMap<u32, Vec<NetVarId>>,
    dirty_ids: Vec<NetVarId>,
    dirty_set: FxHashSet<NetVarId>,
    next_id: u32,
}

impl NetVarStore {
    /// Create an empty `NetVarStore`.
    pub fn new() -> Self {
        Self {
            entries: FxHashMap::default(),
            entity_vars: FxHashMap::default(),
            dirty_ids: Vec::new(),
            dirty_set: FxHashSet::default(),
            next_id: 1,
        }
    }

    /// Register a new netvar owned by `entity_guid` initialized to `kind.default_value()`.
    pub fn register(
        &mut self,
        entity_guid: u32,
        name: String,
        kind: NetVarKind,
        dirty_event: Option<String>,
    ) -> NetVarId {
        let id = self.alloc_id();
        let entry = NetVarEntry {
            entity_guid,
            name,
            kind,
            dirty_event,
            value: kind.default_value(),
        };
        self.entries.insert(id, entry);
        self.entity_vars.entry(entity_guid).or_default().push(id);
        id
    }

    /// Borrow the current value of `id`.
    pub fn get(&self, id: NetVarId) -> Option<&NetVarValue> {
        self.entries.get(&id).map(|e| &e.value)
    }

    /// Entity GUID owning `id`.
    pub fn get_entity_guid(&self, id: NetVarId) -> Option<u32> {
        self.entries.get(&id).map(|e| e.entity_guid)
    }

    /// Variable name registered for `id`.
    pub fn get_name(&self, id: NetVarId) -> Option<&str> {
        self.entries.get(&id).map(|e| e.name.as_str())
    }

    /// Variable kind registered for `id`.
    pub fn get_kind(&self, id: NetVarId) -> Option<NetVarKind> {
        self.entries.get(&id).map(|e| e.kind)
    }

    /// Dirty event name registered for `id`, if any.
    pub fn get_dirty_event(&self, id: NetVarId) -> Option<&str> {
        self.entries.get(&id).and_then(|e| e.dirty_event.as_deref())
    }

    /// Look up a netvar ID by `(entity_guid, name)`.
    pub fn find_by_name(&self, entity_guid: u32, name: &str) -> Option<NetVarId> {
        let ids = self.entity_vars.get(&entity_guid)?;
        ids.iter()
            .copied()
            .find(|id| self.entries.get(id).is_some_and(|e| e.name == name))
    }

    /// Return all netvar IDs currently registered on `entity_guid`.
    pub fn vars_for_entity(&self, entity_guid: u32) -> &[NetVarId] {
        self.entity_vars.get(&entity_guid).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Update `id` to `value`, marking it dirty on change (or always for `Event`).
    ///
    /// `TinyByte` is clamped to `0..=7`; `SmallByte` and each
    /// `SmallByteArray` element are clamped to `0..=63`.
    /// Returns `Some((entity_guid, dirty_event))` when changed/pushed and a dirty event is set.
    /// Type mismatches and unknown IDs are ignored and return `None`.
    pub fn set(&mut self, id: NetVarId, value: NetVarValue) -> Option<(u32, String)> {
        let entry = self.entries.get_mut(&id)?;
        if value.kind() != entry.kind {
            return None;
        }
        if entry.kind == NetVarKind::Event {
            let next = match entry.value {
                NetVarValue::Event(c) => c.wrapping_add(1),
                _ => 1,
            };
            entry.value = NetVarValue::Event(next);
            let event_out = entry.dirty_event.clone().map(|ev| (entry.entity_guid, ev));
            self.mark_dirty(id);
            return event_out;
        }
        let normalized = value.normalize();
        if entry.value.bitwise_eq(&normalized) {
            return None;
        }
        entry.value = normalized;
        let event_out = entry.dirty_event.clone().map(|ev| (entry.entity_guid, ev));
        self.mark_dirty(id);
        event_out
    }

    /// Update `id` locally without marking it dirty or emitting a dirty event.
    ///
    /// Returns `true` if `id` existed and `value.kind()` matched.
    pub fn set_local(&mut self, id: NetVarId, value: NetVarValue) -> bool {
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if value.kind() != entry.kind {
            return false;
        }
        entry.value = value.normalize();
        true
    }

    /// Increment an `Event` netvar push counter, mark it dirty, and return its dirty event.
    pub fn push_event(&mut self, id: NetVarId) -> Option<(u32, String)> {
        let entry = self.entries.get_mut(&id)?;
        if entry.kind != NetVarKind::Event {
            return None;
        }
        let next = match entry.value {
            NetVarValue::Event(c) => c.wrapping_add(1),
            _ => 1,
        };
        entry.value = NetVarValue::Event(next);
        let event_out = entry.dirty_event.clone().map(|ev| (entry.entity_guid, ev));
        self.mark_dirty(id);
        event_out
    }

    /// Drain all deduplicated dirty netvar IDs in first-dirty order.
    pub fn drain_dirty_ids(&mut self) -> Vec<NetVarId> {
        self.dirty_set.clear();
        std::mem::take(&mut self.dirty_ids)
    }

    /// Whether `id` is currently queued as dirty.
    pub fn is_dirty(&self, id: NetVarId) -> bool {
        self.dirty_set.contains(&id)
    }

    /// Number of currently queued dirty netvar IDs.
    pub fn dirty_len(&self) -> usize {
        self.dirty_ids.len()
    }

    /// Remove all netvars owned by `entity_guid`, purging any pending dirty entries.
    ///
    /// Returns the number of removed netvars.
    pub fn remove_entity(&mut self, entity_guid: u32) -> usize {
        let Some(ids) = self.entity_vars.remove(&entity_guid) else {
            return 0;
        };
        let mut removed = 0usize;
        let mut removed_dirty = false;
        for id in ids {
            if self.entries.remove(&id).is_some() {
                removed += 1;
            }
            if self.dirty_set.remove(&id) {
                removed_dirty = true;
            }
        }
        if removed_dirty {
            self.dirty_ids.retain(|id| self.dirty_set.contains(id));
        }
        removed
    }

    /// Total number of registered netvars across all entities.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Return all registered `(NetVarId, &NetVarValue)` pairs in ascending ID order.
    pub fn iter_sorted(&self) -> Vec<(NetVarId, &NetVarValue)> {
        let mut out: Vec<(NetVarId, &NetVarValue)> = self
            .entries
            .iter()
            .map(|(&id, entry)| (id, &entry.value))
            .collect();
        out.sort_unstable_by_key(|(id, _)| id.0);
        out
    }

    /// Whether the store has no registered netvars.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn alloc_id(&mut self) -> NetVarId {
        if self.next_id == 0 {
            self.next_id = 1;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        NetVarId(id)
    }

    #[inline]
    fn mark_dirty(&mut self, id: NetVarId) {
        if self.dirty_set.insert(id) {
            self.dirty_ids.push(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_sync_check() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NetVarStore>();
        assert_send_sync::<NetVarValue>();
    }

    #[test]
    fn all_15_kinds_round_trip_and_dirty_semantics() {
        let mut store = NetVarStore::new();
        let cases: Vec<(NetVarKind, NetVarValue)> = vec![
            (NetVarKind::Bool, NetVarValue::Bool(true)),
            (NetVarKind::TinyByte, NetVarValue::TinyByte(6)),
            (NetVarKind::SmallByte, NetVarValue::SmallByte(55)),
            (NetVarKind::Byte, NetVarValue::Byte(200)),
            (NetVarKind::ShortInt, NetVarValue::ShortInt(-1234)),
            (NetVarKind::UShortInt, NetVarValue::UShortInt(54321)),
            (NetVarKind::Int, NetVarValue::Int(-999_999)),
            (NetVarKind::UInt, NetVarValue::UInt(4_000_000_000)),
            (NetVarKind::Float, NetVarValue::Float(3.5)),
            (NetVarKind::Hash, NetVarValue::Hash(0xDEAD_BEEF)),
            (NetVarKind::String, NetVarValue::String("wilson".to_string())),
            (NetVarKind::Entity, NetVarValue::Entity(Some(101))),
            (NetVarKind::ByteArray, NetVarValue::ByteArray(vec![1, 2, 3])),
            (NetVarKind::SmallByteArray, NetVarValue::SmallByteArray(vec![1, 2, 63])),
            (NetVarKind::UShortArray, NetVarValue::UShortArray(vec![100, 200])),
            (NetVarKind::Event, NetVarValue::Event(1)),
        ];
        assert_eq!(cases.len(), 16); // 15 native constructors plus `net_event`'s backing type.

        let mut ids = Vec::with_capacity(15);
        for (i, (kind, val)) in cases.iter().enumerate() {
            let name = format!("var_{i}");
            let ev = format!("dirty_{i}");
            let id = store.register(7, name.clone(), *kind, Some(ev.clone()));
            assert_eq!(store.get(id), Some(&kind.default_value()));
            assert_eq!(store.get_entity_guid(id), Some(7));
            assert_eq!(store.get_name(id), Some(name.as_str()));
            assert_eq!(store.get_kind(id), Some(*kind));
            assert_eq!(store.get_dirty_event(id), Some(ev.as_str()));
            assert_eq!(store.find_by_name(7, &name), Some(id));

            let emitted = store.set(id, val.clone());
            assert_eq!(emitted, Some((7, ev)));
            assert_eq!(store.get(id), Some(val));
            ids.push(id);
        }

        let drained = store.drain_dirty_ids();
        assert_eq!(drained, ids);
        assert_eq!(store.dirty_len(), 0);
        assert!(store.drain_dirty_ids().is_empty());

        // Setting identical non-event value does NOT mark dirty or emit event.
        for (id, (kind, val)) in ids.iter().copied().zip(cases.iter()) {
            if *kind != NetVarKind::Event {
                assert_eq!(store.set(id, val.clone()), None);
                assert!(!store.is_dirty(id));
            }
        }
        assert_eq!(store.dirty_len(), 0);

        // Event always increments and marks dirty on set/push_event.
        let ev_id = ids[15];
        assert_eq!(store.push_event(ev_id), Some((7, "dirty_15".to_string())));
        assert_eq!(store.get(ev_id), Some(&NetVarValue::Event(2)));
        assert_eq!(store.set(ev_id, NetVarValue::Event(999)), Some((7, "dirty_15".to_string())));
        assert_eq!(store.get(ev_id), Some(&NetVarValue::Event(3)));
        assert_eq!(store.drain_dirty_ids(), vec![ev_id]);
    }

    #[test]
    fn clamps_tiny_and_small_bytes_and_rejects_type_mismatch() {
        let mut store = NetVarStore::new();
        let tiny = store.register(1, "tiny".into(), NetVarKind::TinyByte, Some("td".into()));
        let small = store.register(1, "small".into(), NetVarKind::SmallByte, None);

        assert_eq!(store.set(tiny, NetVarValue::TinyByte(255)), Some((1, "td".into())));
        assert_eq!(store.get(tiny), Some(&NetVarValue::TinyByte(TINY_BYTE_MAX)));

        assert_eq!(store.set(small, NetVarValue::SmallByte(255)), None);
        assert_eq!(store.get(small), Some(&NetVarValue::SmallByte(SMALL_BYTE_MAX)));
        assert!(store.is_dirty(small));

        // Mismatched type ignored.
        assert_eq!(store.set(tiny, NetVarValue::Bool(true)), None);
        assert!(!store.set_local(tiny, NetVarValue::Int(5)));
        assert_eq!(store.get(tiny), Some(&NetVarValue::TinyByte(TINY_BYTE_MAX)));
        assert_eq!(store.push_event(tiny), None);
    }

    #[test]
    fn set_local_and_float_nan_stability_and_entity_cleanup() {
        let mut store = NetVarStore::new();
        let f = store.register(10, "health".into(), NetVarKind::Float, Some("hd".into()));
        let b = store.register(10, "alive".into(), NetVarKind::Bool, Some("ad".into()));
        let other = store.register(20, "other".into(), NetVarKind::Int, None);

        assert!(store.set_local(f, NetVarValue::Float(100.0)));
        assert_eq!(store.get(f), Some(&NetVarValue::Float(100.0)));
        assert_eq!(store.dirty_len(), 0);

        // NaN written twice only dirties once due to bitwise equality.
        assert_eq!(store.set(f, NetVarValue::Float(f32::NAN)), Some((10, "hd".into())));
        assert_eq!(store.set(f, NetVarValue::Float(f32::NAN)), None);

        assert_eq!(store.set(b, NetVarValue::Bool(true)), Some((10, "ad".into())));
        assert_eq!(store.set(other, NetVarValue::Int(42)), None);
        assert_eq!(store.dirty_len(), 3);

        // Remove entity 10 -> removes 2 vars and purges them from dirty queue.
        assert_eq!(store.remove_entity(10), 2);
        assert_eq!(store.len(), 1);
        assert_eq!(store.get(f), None);
        assert_eq!(store.get(b), None);
        assert_eq!(store.vars_for_entity(10), &[]);
        assert_eq!(store.drain_dirty_ids(), vec![other]);
        assert_eq!(store.remove_entity(10), 0);
    }

    #[test]
    fn small_byte_array_clamps_defaults_tracks_dirty_and_round_trips() {
        let mut store = NetVarStore::new();
        let id = store.register(
            42,
            "small_bytes".into(),
            NetVarKind::SmallByteArray,
            Some("small_bytes_dirty".into()),
        );
        assert_eq!(store.get(id), Some(&NetVarValue::SmallByteArray(Vec::new())));

        let input = NetVarValue::SmallByteArray(vec![0, 63, 64, 255]);
        assert_eq!(store.set(id, input), Some((42, "small_bytes_dirty".into())));
        let expected = NetVarValue::SmallByteArray(vec![0, 63, 63, 63]);
        assert_eq!(store.get(id), Some(&expected));
        assert!(store.is_dirty(id));
        assert_eq!(store.drain_dirty_ids(), vec![id]);

        assert_eq!(store.set(id, expected.clone()), None);
        assert!(!store.is_dirty(id));
        assert!(store.set_local(id, NetVarValue::SmallByteArray(vec![64, 8])));
        assert_eq!(store.get(id), Some(&NetVarValue::SmallByteArray(vec![63, 8])));

        let encoded = serde_json::to_string(&NetVarValue::SmallByteArray(vec![2, 64, 99])).unwrap();
        let decoded: NetVarValue = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, NetVarValue::SmallByteArray(vec![2, 63, 63]));
        assert_eq!(decoded.kind(), NetVarKind::SmallByteArray);
        assert_eq!(NetVarKind::SmallByteArray.default_value(), NetVarValue::SmallByteArray(vec![]));
    }
}
