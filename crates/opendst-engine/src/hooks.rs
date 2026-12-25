use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookLayer {
    RustFastPath,
    LuaFallback,
}

#[derive(Debug, Default, Clone)]
pub struct DirtyHookTracker {
    pub lua_hook_mask: Vec<u64>,
    prefab_bindings: Vec<Option<String>>,
    prefab_dirty_masks: FxHashMap<String, u64>,
    global_dirty_mask: u64,
}

impl DirtyHookTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn can_use_rust_fast_path(&self, slot: usize, component_bit: u64) -> bool {
        component_bit != 0
            && self.global_dirty_mask & component_bit == 0
            && self
                .prefab_bindings
                .get(slot)
                .and_then(Option::as_deref)
                .map(|prefab| self.prefab_dirty_mask(prefab) & component_bit == 0)
                .unwrap_or(true)
            && self.entity_hook_mask(slot) & component_bit == 0
    }

    pub fn resolve_layer(&self, slot: usize, component_bit: u64) -> HookLayer {
        if self.can_use_rust_fast_path(slot, component_bit) {
            HookLayer::RustFastPath
        } else {
            HookLayer::LuaFallback
        }
    }

    pub fn ensure_slot(&mut self, slot: usize, prefab: &str) {
        if self.lua_hook_mask.len() <= slot {
            self.lua_hook_mask.resize(slot + 1, 0);
        }
        if self.prefab_bindings.len() <= slot {
            self.prefab_bindings.resize(slot + 1, None);
        }
        self.prefab_bindings[slot] = Some(prefab.to_owned());
    }

    pub fn clear_slot(&mut self, slot: usize) {
        if let Some(mask) = self.lua_hook_mask.get_mut(slot) {
            *mask = 0;
        }
        if let Some(binding) = self.prefab_bindings.get_mut(slot) {
            *binding = None;
        }
    }

    pub fn mark_entity_hooked(&mut self, slot: usize, component_bit: u64) {
        if self.lua_hook_mask.len() <= slot {
            self.lua_hook_mask.resize(slot + 1, 0);
        }
        self.lua_hook_mask[slot] |= component_bit;
    }

    pub fn clear_entity_hook(&mut self, slot: usize, component_bit: u64) {
        if let Some(mask) = self.lua_hook_mask.get_mut(slot) {
            *mask &= !component_bit;
        }
    }

    pub fn mark_prefab_dirty(&mut self, prefab: &str, component_bit: u64) {
        *self.prefab_dirty_masks.entry(prefab.to_owned()).or_default() |= component_bit;
    }

    pub fn clear_prefab_dirty(&mut self, prefab: &str, component_bit: u64) {
        if let Some(mask) = self.prefab_dirty_masks.get_mut(prefab) {
            *mask &= !component_bit;
            if *mask == 0 {
                self.prefab_dirty_masks.remove(prefab);
            }
        }
    }

    pub fn mark_global_dirty(&mut self, component_bit: u64) {
        self.global_dirty_mask |= component_bit;
    }

    pub fn clear_global_dirty(&mut self, component_bit: u64) {
        self.global_dirty_mask &= !component_bit;
    }

    pub fn entity_hook_mask(&self, slot: usize) -> u64 {
        self.lua_hook_mask.get(slot).copied().unwrap_or(0)
    }

    pub fn prefab_dirty_mask(&self, prefab: &str) -> u64 {
        self.prefab_dirty_masks.get(prefab).copied().unwrap_or(0)
    }

    pub fn global_dirty_mask(&self) -> u64 {
        self.global_dirty_mask
    }

    pub fn lua_hook_mask(&self) -> &[u64] {
        &self.lua_hook_mask
    }
}

#[cfg(test)]
mod tests {
    use super::{DirtyHookTracker, HookLayer};

    #[test]
    fn entity_prefab_and_global_dirty_masks_gate_fast_path() {
        const TRANSFORM: u64 = 1;
        const PHYSICS: u64 = 1 << 8;
        let mut hooks = DirtyHookTracker::new();
        hooks.ensure_slot(2, "rabbit");
        assert!(hooks.can_use_rust_fast_path(2, TRANSFORM));
        assert!(!hooks.can_use_rust_fast_path(2, 0));

        hooks.mark_entity_hooked(2, TRANSFORM);
        assert_eq!(hooks.entity_hook_mask(2), TRANSFORM);
        assert_eq!(hooks.resolve_layer(2, TRANSFORM), HookLayer::LuaFallback);
        assert!(hooks.can_use_rust_fast_path(2, PHYSICS));
        hooks.clear_entity_hook(2, TRANSFORM);
        assert!(hooks.can_use_rust_fast_path(2, TRANSFORM));

        hooks.mark_prefab_dirty("rabbit", TRANSFORM | PHYSICS);
        assert_eq!(hooks.prefab_dirty_mask("rabbit"), TRANSFORM | PHYSICS);
        assert!(!hooks.can_use_rust_fast_path(2, TRANSFORM));
        assert!(hooks.can_use_rust_fast_path(2, 1 << 3));
        hooks.clear_prefab_dirty("rabbit", TRANSFORM);
        assert!(hooks.can_use_rust_fast_path(2, TRANSFORM));

        hooks.mark_global_dirty(TRANSFORM);
        assert_eq!(hooks.global_dirty_mask(), TRANSFORM);
        assert!(!hooks.can_use_rust_fast_path(2, TRANSFORM));
        hooks.clear_global_dirty(TRANSFORM);
        assert_eq!(hooks.resolve_layer(2, TRANSFORM), HookLayer::RustFastPath);
        assert_eq!(hooks.lua_hook_mask(), &[0, 0, 0]);
    }
}
