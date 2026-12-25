use crate::ecs::{
    BrainKind, EcsWorld, SgState, COMP_BURNABLE, COMP_COLLIDER, COMP_COMBAT, COMP_FUELED,
    COMP_GROWABLE, COMP_HEALTH, COMP_HUNGER, COMP_PERISHABLE, COMP_PICKABLE, COMP_SANITY,
    COMP_STATEGRAPH, COMP_TEMPERATURE, HOOK_ON_ATTACK, HOOK_ON_DEATH, HOOK_ON_HIT,
    HOOK_ON_PERISH, TAG_COMBAT, TAG_FLAMMABLE, TAG_INLIMBO, TAG_LIGHTSOURCE, TAG_MONSTER,
    TAG_PLAYER, TAG_SOLID,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const PASS1_PAR_THRESHOLD: usize = 32_000;
const PASS3_PAR_THRESHOLD: usize = 8_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TickSummary {
    pub tick: u64,
    pub alive_entities: usize,
    pub deaths: usize,
    pub perished: usize,
    pub attacks: usize,
    pub charlie_strikes: usize,
    pub fire_spreads: usize,
    pub hook_events: usize,
    pub elapsed_us: u64,
    /// Count of spatial-index lookups performed by this tick.
    pub total_queries: usize,
    /// Count of matching entities returned by those lookups.
    pub total_hits: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurvivalBenchReport {
    pub entity_count: usize,
    pub mobile_count: usize,
    pub ticks: usize,
    pub total_ms: f64,
    pub avg_tick_ms: f64,
    pub p99_tick_ms: f64,
    pub equivalent_tps: f64,
    pub total_queries: usize,
    pub total_hits: usize,
    pub threads_used: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ActionDelta {
    slot: u32,
    move_x: f32,
    move_z: f32,
    velocity_x: f32,
    velocity_z: f32,
    attack_target: Option<u32>,
    charlie_damage: f32,
    ignite_target: Option<u32>,
    state: Option<SgState>,
}

impl ActionDelta {
    fn new(slot: u32) -> Self {
        Self {
            slot,
            move_x: 0.0,
            move_z: 0.0,
            velocity_x: 0.0,
            velocity_z: 0.0,
            attack_target: None,
            charlie_damage: 0.0,
            ignite_target: None,
            state: None,
        }
    }
}

fn unit_hash(mut value: u64) -> f32 {
    value ^= value >> 12;
    value ^= value << 25;
    value ^= value >> 27;
    let value = value.wrapping_mul(0x2545_f491_4f6c_dd1d);
    (value >> 40) as u32 as f32 / 16_777_215.0
}

impl EcsWorld {
    /// Advances one simulation tick in four deterministic phases. Parallel work
    /// only reads immutable world data or writes disjoint SoA chunks; all
    /// cross-entity effects are committed serially in slot order.
    pub fn step_parallel(&mut self, dt: f32) -> TickSummary {
        let started = Instant::now();
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let slot_count = self.ids.len();
        let spoiled_id = self.prefabs.intern("spoiled_food").0;
        let ambient_temp = self.ambient_temp;
        let is_night = self.is_night;
        let rain = self.is_raining;

        // Pre-collect active light sources once so temperature updates avoid
        // spatial grid lookups whenever active lights are empty or few.
        let mut active_lights = std::mem::take(&mut self.scratch_lights);
        active_lights.clear();
        for i in 0..slot_count {
            if self.light_radius[i] > 0.05 && self.alive[i] != 0 {
                active_lights.push((self.pos_x[i], self.pos_z[i], self.light_radius[i]));
            }
        }

        // Pass 1: single fused pass (one Rayon barrier for large worlds, zero
        // thread wakeup overhead for small worlds).
        let temp_factor = (1.0 + (ambient_temp - 20.0) * 0.02).clamp(0.25, 3.0);
        let rain_factor = if rain { 0.92 } else { 1.0 };
        let perish_dt = dt * temp_factor * rain_factor;
        let hunger_rate = self.tuning.core.wilson_hunger_rate.max(0.0) as f32;
        let sanity_dt = (if is_night { -0.08 } else { 0.025 } + if rain { -0.04 } else { 0.0 }) * dt;
        let temp_lerp = (dt * 0.1).clamp(0.0, 1.0);
        let chunk_size = (slot_count / 40).clamp(64, 1024);
        let use_par_pass1 = slot_count >= PASS1_PAR_THRESHOLD;
        let use_par_pass3 = slot_count >= PASS3_PAR_THRESHOLD;
        let saw_zero_hp = AtomicBool::new(false);
        let saw_perish_or_burn = AtomicBool::new(false);

        if use_par_pass1 {
            let alive = &self.alive;
            let comp = &self.comp_mask;
            let max_sanity = &self.max_sanity;
            let positions_x = &self.pos_x;
            let positions_z = &self.pos_z;
            let grid = &self.grid;
            let lights = &active_lights;
            self.perish_rem
                .par_chunks_mut(chunk_size)
                .zip(self.grow_timer.par_chunks_mut(chunk_size))
                .zip(self.grow_stage.par_chunks_mut(chunk_size))
                .zip(self.fuel_rem.par_chunks_mut(chunk_size))
                .zip(self.light_radius.par_chunks_mut(chunk_size))
                .zip(self.hunger.par_chunks_mut(chunk_size))
                .zip(self.hp.par_chunks_mut(chunk_size))
                .zip(self.sanity.par_chunks_mut(chunk_size))
                .zip(self.sg_timer.par_chunks_mut(chunk_size))
                .zip(self.atk_cd.par_chunks_mut(chunk_size))
                .zip(self.burn_timer.par_chunks_mut(chunk_size))
                .zip(self.temp.par_chunks_mut(chunk_size))
                .enumerate()
                .for_each(
                    |(chunk, (((((((((((perish_c, grow_t_c), grow_s_c), fuel_c), light_c), hunger_c), hp_c), sanity_c), sg_c), atk_c), burn_c), temp_c))| {
                        let base = chunk * chunk_size;
                        let mut nearby = Vec::new();
                        let mut local_zero = false;
                        let mut local_perish_or_burn = false;
                        for offset in 0..perish_c.len() {
                            let i = base + offset;
                            if alive[i] == 0 {
                                continue;
                            }
                            let c = comp[i];
                            if c & COMP_HEALTH != 0 && hp_c[offset] <= 0.0 {
                                local_zero = true;
                            }
                            if c & COMP_PERISHABLE != 0 {
                                if perish_c[offset] > 0.0 {
                                    perish_c[offset] = (perish_c[offset] - perish_dt).max(0.0);
                                }
                                if perish_c[offset] <= 0.0 {
                                    local_perish_or_burn = true;
                                }
                            }
                            if c & (COMP_GROWABLE | COMP_PICKABLE) != 0 {
                                let t = &mut grow_t_c[offset];
                                if *t > 0.0 {
                                    *t = (*t - dt).max(0.0);
                                }
                                if *t == 0.0 && c & COMP_GROWABLE != 0 && grow_s_c[offset] < 3 {
                                    grow_s_c[offset] += 1;
                                    *t = 600.0;
                                }
                            }
                            if c & COMP_FUELED != 0 {
                                let fuel = &mut fuel_c[offset];
                                let old_fuel = *fuel;
                                if *fuel > 0.0 {
                                    *fuel = (*fuel - dt).max(0.0);
                                }
                                if old_fuel > 0.0 && *fuel < old_fuel {
                                    light_c[offset] *= (*fuel / old_fuel).clamp(0.0, 1.0);
                                }
                                if *fuel <= 0.0 {
                                    light_c[offset] = 0.0;
                                }
                            }
                            if c & COMP_HUNGER != 0 {
                                let h = &mut hunger_c[offset];
                                *h = (*h - hunger_rate * dt).max(0.0);
                                if *h <= 0.0 && hp_c[offset] > 0.0 {
                                    hp_c[offset] = (hp_c[offset] - dt).max(0.0);
                                }
                            }
                            if c & COMP_SANITY != 0 {
                                sanity_c[offset] = (sanity_c[offset] + sanity_dt).clamp(0.0, max_sanity[i]);
                            }
                            if c & COMP_STATEGRAPH != 0 && sg_c[offset] > 0.0 {
                                sg_c[offset] = (sg_c[offset] - dt).max(0.0);
                            }
                            if c & COMP_COMBAT != 0 && atk_c[offset] > 0.0 {
                                atk_c[offset] = (atk_c[offset] - dt).max(0.0);
                            }
                            if c & COMP_BURNABLE != 0 && burn_c[offset] > 0.0 {
                                burn_c[offset] = (burn_c[offset] - dt).max(0.0);
                                if burn_c[offset] > 0.0 {
                                    local_perish_or_burn = true;
                                }
                            }
                            if c & COMP_TEMPERATURE != 0 {
                                let x = positions_x[i];
                                let z = positions_z[i];
                                let mut target = ambient_temp;
                                if lights.len() <= 32 {
                                    for &(lx, lz, _lr) in lights {
                                        let dx = lx - x;
                                        let dz = lz - z;
                                        let d2 = dx * dx + dz * dz;
                                        if d2 < 324.0 {
                                            target = target.max(ambient_temp + 10.0 * (1.0 - d2.sqrt() / 18.0));
                                        }
                                    }
                                } else {
                                    grid.query_radius(x, z, 18.0, TAG_LIGHTSOURCE, TAG_INLIMBO, &mut nearby);
                                    for &other in &nearby {
                                        let other = other as usize;
                                        if other == i || other >= slot_count {
                                            continue;
                                        }
                                        let dx = positions_x[other] - x;
                                        let dz = positions_z[other] - z;
                                        let d2 = dx * dx + dz * dz;
                                        if d2 < 324.0 {
                                            target = target.max(ambient_temp + 10.0 * (1.0 - d2.sqrt() / 18.0));
                                        }
                                    }
                                }
                                temp_c[offset] += (target - temp_c[offset]) * temp_lerp;
                            }
                        }
                        if local_zero {
                            saw_zero_hp.store(true, Ordering::Relaxed);
                        }
                        if local_perish_or_burn {
                            saw_perish_or_burn.store(true, Ordering::Relaxed);
                        }
                    },
                );
        } else {
            let mut nearby = Vec::new();
            for i in 0..slot_count {
                if self.alive[i] == 0 {
                    continue;
                }
                let c = self.comp_mask[i];
                if c & COMP_HEALTH != 0 && self.hp[i] <= 0.0 {
                    saw_zero_hp.store(true, Ordering::Relaxed);
                }
                if c & COMP_PERISHABLE != 0 {
                    if self.perish_rem[i] > 0.0 {
                        self.perish_rem[i] = (self.perish_rem[i] - perish_dt).max(0.0);
                    }
                    if self.perish_rem[i] <= 0.0 {
                        saw_perish_or_burn.store(true, Ordering::Relaxed);
                    }
                }
                if c & (COMP_GROWABLE | COMP_PICKABLE) != 0 {
                    if self.grow_timer[i] > 0.0 {
                        self.grow_timer[i] = (self.grow_timer[i] - dt).max(0.0);
                    }
                    if self.grow_timer[i] == 0.0 && c & COMP_GROWABLE != 0 && self.grow_stage[i] < 3 {
                        self.grow_stage[i] += 1;
                        self.grow_timer[i] = 600.0;
                    }
                }
                if c & COMP_FUELED != 0 {
                    let old_fuel = self.fuel_rem[i];
                    if self.fuel_rem[i] > 0.0 {
                        self.fuel_rem[i] = (self.fuel_rem[i] - dt).max(0.0);
                    }
                    if old_fuel > 0.0 && self.fuel_rem[i] < old_fuel {
                        self.light_radius[i] *= (self.fuel_rem[i] / old_fuel).clamp(0.0, 1.0);
                    }
                    if self.fuel_rem[i] <= 0.0 {
                        self.light_radius[i] = 0.0;
                    }
                }
                if c & COMP_HUNGER != 0 {
                    self.hunger[i] = (self.hunger[i] - hunger_rate * dt).max(0.0);
                    if self.hunger[i] <= 0.0 && self.hp[i] > 0.0 {
                        self.hp[i] = (self.hp[i] - dt).max(0.0);
                    }
                }
                if c & COMP_SANITY != 0 {
                    self.sanity[i] = (self.sanity[i] + sanity_dt).clamp(0.0, self.max_sanity[i]);
                }
                if c & COMP_STATEGRAPH != 0 && self.sg_timer[i] > 0.0 {
                    self.sg_timer[i] = (self.sg_timer[i] - dt).max(0.0);
                }
                if c & COMP_COMBAT != 0 && self.atk_cd[i] > 0.0 {
                    self.atk_cd[i] = (self.atk_cd[i] - dt).max(0.0);
                }
                if c & COMP_BURNABLE != 0 && self.burn_timer[i] > 0.0 {
                    self.burn_timer[i] = (self.burn_timer[i] - dt).max(0.0);
                    if self.burn_timer[i] > 0.0 {
                        saw_perish_or_burn.store(true, Ordering::Relaxed);
                    }
                }
                if c & COMP_TEMPERATURE != 0 {
                    let x = self.pos_x[i];
                    let z = self.pos_z[i];
                    let mut target = ambient_temp;
                    if active_lights.len() <= 32 {
                        for &(lx, lz, _lr) in &active_lights {
                            let dx = lx - x;
                            let dz = lz - z;
                            let d2 = dx * dx + dz * dz;
                            if d2 < 324.0 {
                                target = target.max(ambient_temp + 10.0 * (1.0 - d2.sqrt() / 18.0));
                            }
                        }
                    } else {
                        self.grid.query_radius(x, z, 18.0, TAG_LIGHTSOURCE, TAG_INLIMBO, &mut nearby);
                        for &other in &nearby {
                            let other = other as usize;
                            if other == i || other >= slot_count {
                                continue;
                            }
                            let dx = self.pos_x[other] - x;
                            let dz = self.pos_z[other] - z;
                            let d2 = dx * dx + dz * dz;
                            if d2 < 324.0 {
                                target = target.max(ambient_temp + 10.0 * (1.0 - d2.sqrt() / 18.0));
                            }
                        }
                    }
                    self.temp[i] += (target - self.temp[i]) * temp_lerp;
                }
            }
        }

        // Pass 2: dual-layer split rebuild (stationary entities stay cached
        // until dirtied; dynamic entities rebuild every tick).
        {
            let brains = &self.brain_kind;
            let vx = &self.vel_x;
            let vz = &self.vel_z;
            self.grid.rebuild_split(
                &self.pos_x,
                &self.pos_z,
                &self.tag_masks,
                &self.alive,
                |i| brains[i] != BrainKind::None || vx[i] != 0.0 || vz[i] != 0.0,
            );
        }

        // Pass 3: read-only AI and local interactions. When no static entity
        // is burning or expired, evaluate ONLY dynamic slots.
        let has_static_events = saw_perish_or_burn.load(Ordering::Relaxed);
        let dyn_slots = self.grid.dynamic_slots();
        let mut single_actions = std::mem::take(&mut self.scratch_actions);
        single_actions.clear();
        let mut single_nearby = std::mem::take(&mut self.scratch_nearby);
        let mut total_queries = 0usize;
        let mut total_hits = 0usize;
        let par_chunks: Vec<(Vec<ActionDelta>, usize, usize)> = if !has_static_events {
            if dyn_slots.len() >= 2_500 {
                let dyn_chunk_size =
                    (dyn_slots.len() / (rayon::current_num_threads().max(1) * 2)).clamp(64, 512);
                dyn_slots
                    .par_chunks(dyn_chunk_size)
                    .map(|chunk_slots| {
                        let mut actions = Vec::with_capacity(chunk_slots.len());
                        let mut nearby = Vec::with_capacity(16);
                        let mut local_queries = 0usize;
                        let mut local_hits = 0usize;
                        for &s in chunk_slots {
                            if let Some(action) = self.eval_slot(
                                s as usize,
                                dt,
                                spoiled_id,
                                &mut nearby,
                                &mut local_queries,
                                &mut local_hits,
                            ) {
                                actions.push(action);
                            }
                        }
                        (actions, local_queries, local_hits)
                    })
                    .collect()
            } else {
                for &s in dyn_slots {
                    if let Some(action) = self.eval_slot(
                        s as usize,
                        dt,
                        spoiled_id,
                        &mut single_nearby,
                        &mut total_queries,
                        &mut total_hits,
                    ) {
                        single_actions.push(action);
                    }
                }
                Vec::new()
            }
        } else if use_par_pass3 {
            let pass3_chunk_size =
                (slot_count / (rayon::current_num_threads().max(1) * 2)).clamp(64, 1024);
            self.ids
                .par_chunks(pass3_chunk_size)
                .enumerate()
                .map(|(chunk, ids)| {
                    let base = chunk * pass3_chunk_size;
                    let mut actions = Vec::with_capacity(ids.len() / 4);
                    let mut nearby = Vec::with_capacity(16);
                    let mut local_queries = 0usize;
                    let mut local_hits = 0usize;
                    for offset in 0..ids.len() {
                        if let Some(action) = self.eval_slot(
                            base + offset,
                            dt,
                            spoiled_id,
                            &mut nearby,
                            &mut local_queries,
                            &mut local_hits,
                        ) {
                            actions.push(action);
                        }
                    }
                    (actions, local_queries, local_hits)
                })
                .collect()
        } else {
            for slot in 0..slot_count {
                if let Some(action) = self.eval_slot(
                    slot,
                    dt,
                    spoiled_id,
                    &mut single_nearby,
                    &mut total_queries,
                    &mut total_hits,
                ) {
                    single_actions.push(action);
                }
            }
            Vec::new()
        };

        // Pass 4: all mutations with cross-entity effects are committed in a
        // stable order. Deaths are deferred until all attacks have resolved.
        let hook_events_before = self.pending_hook_events.len();
        let mut summary = TickSummary::default();
        for &(_, q, h) in &par_chunks {
            total_queries += q;
            total_hits += h;
        }
        summary.total_queries = total_queries;
        summary.total_hits = total_hits;
        let mut died_slots = Vec::new();
        let mut newly_perished = Vec::new();
        let all_actions = par_chunks
            .iter()
            .flat_map(|(v, _, _)| v.iter())
            .chain(single_actions.iter());
        for action in all_actions {
            let slot = action.slot as usize;
            if slot >= self.ids.len() || self.alive[slot] == 0 {
                continue;
            }
            if self.comp_mask[slot] & COMP_PERISHABLE != 0
                && self.perish_rem[slot] <= 0.0
                && self.prefab_id[slot] != spoiled_id
            {
                newly_perished.push(slot);
            }
            self.vel_x[slot] = action.velocity_x;
            self.vel_z[slot] = action.velocity_z;
            let bound = self.world_half_bound.max(0.0);
            let raw_x = self.pos_x[slot] + action.move_x;
            let raw_z = self.pos_z[slot] + action.move_z;
            let next_x = raw_x.clamp(-bound, bound);
            let next_z = raw_z.clamp(-bound, bound);
            if raw_x != next_x {
                self.vel_x[slot] = 0.0;
            }
            if raw_z != next_z {
                self.vel_z[slot] = 0.0;
            }
            self.pos_x[slot] = next_x;
            self.pos_z[slot] = next_z;
            if let Some(state) = action.state {
                self.sg_state[slot] = state;
            }
            if action.charlie_damage > 0.0 {
                self.hp[slot] = (self.hp[slot] - action.charlie_damage).max(0.0);
                self.darkness_timer[slot] = 0.0;
                summary.charlie_strikes += 1;
            } else if self.brain_kind[slot] == BrainKind::Player && self.is_night {
                if self.light_intensity_at(self.pos_x[slot], self.pos_z[slot]) < 0.05 {
                    self.darkness_timer[slot] += dt;
                } else {
                    self.darkness_timer[slot] = 0.0;
                }
            }
            if let Some(target) = action.attack_target {
                let target = target as usize;
                if target < self.ids.len() && self.alive[target] != 0 && self.hp[target] > 0.0 {
                    let damage = (self.atk_damage[slot] * (1.0 - self.armor_absorb[target].clamp(0.0, 1.0))).max(0.0);
                    self.hp[target] = (self.hp[target] - damage).max(0.0);
                    self.atk_cd[slot] = self.atk_period[slot].max(0.0);
                    self.sg_state[slot] = SgState::Attack;
                    self.emit_hook(slot, HOOK_ON_ATTACK, self.ids[target], damage);
                    self.emit_hook(target, HOOK_ON_HIT, self.ids[slot], damage);
                    summary.attacks += 1;
                    if self.hp[target] <= 0.0 {
                        died_slots.push(target);
                    }
                }
            }
            if action.charlie_damage > 0.0 && self.hp[slot] <= 0.0 && !died_slots.contains(&slot) {
                died_slots.push(slot);
            }
            if let Some(target) = action.ignite_target {
                let target = target as usize;
                if target < self.ids.len()
                    && self.alive[target] != 0
                    && self.comp_mask[target] & COMP_BURNABLE != 0
                    && self.burn_timer[target] <= 0.0
                {
                    self.burn_timer[target] = 8.0;
                    self.comp_mask[target] |= COMP_BURNABLE;
                    self.tag_masks[target] |= TAG_FLAMMABLE;
                    summary.fire_spreads += 1;
                }
            }
        }
        if !newly_perished.is_empty() || summary.fire_spreads > 0 {
            self.grid.mark_static_dirty();
        }
        for slot in newly_perished {
            if self.alive[slot] == 0 || self.comp_mask[slot] & COMP_PERISHABLE == 0 {
                continue;
            }
            self.prefab_id[slot] = spoiled_id;
            self.comp_mask[slot] &= !COMP_PERISHABLE;
            self.tag_masks[slot] &= !TAG_FLAMMABLE;
            self.emit_hook(slot, HOOK_ON_PERISH, 0, 0.0);
            summary.perished += 1;
        }
        if saw_zero_hp.load(Ordering::Relaxed) {
            for slot in 0..self.ids.len() {
                if self.alive[slot] != 0
                    && self.comp_mask[slot] & COMP_HEALTH != 0
                    && self.hp[slot] <= 0.0
                {
                    died_slots.push(slot);
                }
            }
        }
        died_slots.sort_unstable();
        died_slots.dedup();
        for slot in died_slots {
            if slot >= self.ids.len() || self.alive[slot] == 0 || self.hp[slot] > 0.0 {
                continue;
            }
            let drop_x = self.pos_x[slot];
            let drop_z = self.pos_z[slot];
            let old_prefab = self.prefab_name(slot).to_owned();
            self.emit_hook(slot, HOOK_ON_DEATH, 0, 0.0);
            let loot = Self::loot_table_for(&old_prefab);
            let mut drops = Vec::with_capacity(loot.len());
            drops.extend_from_slice(loot);
            self.despawn_slot(slot);
            for &(prefab, count) in &drops {
                for _ in 0..count {
                    self.spawn_prefab(prefab, drop_x, drop_z);
                }
            }
            summary.deaths += 1;
        }
        let events_after = self.pending_hook_events.len();
        summary.hook_events = events_after.saturating_sub(hook_events_before);
        summary.alive_entities = self.alive_count();
        self.tick = self.tick.wrapping_add(1);
        self.sim_time += dt as f64;
        summary.tick = self.tick;
        self.scratch_lights = active_lights;
        self.scratch_actions = single_actions;
        self.scratch_nearby = single_nearby;
        summary.elapsed_us = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
        summary
    }

    #[inline]
    fn eval_slot(
        &self,
        slot: usize,
        dt: f32,
        spoiled_id: u16,
        nearby: &mut Vec<u32>,
        queries_out: &mut usize,
        hits_out: &mut usize,
    ) -> Option<ActionDelta> {
        if self.alive[slot] == 0 {
            return None;
        }
        let brain = self.brain_kind[slot];
        let vx = self.vel_x[slot];
        let vz = self.vel_z[slot];
        let c = self.comp_mask[slot];
        if brain == BrainKind::None
            && vx == 0.0
            && vz == 0.0
            && (c & COMP_BURNABLE == 0 || self.burn_timer[slot] <= 0.0)
            && (c & COMP_PERISHABLE == 0
                || self.perish_rem[slot] > 0.0
                || self.prefab_id[slot] == spoiled_id)
        {
            return None;
        }
        let mut action = ActionDelta::new(slot as u32);
        let x = self.pos_x[slot];
        let z = self.pos_z[slot];
        action.velocity_x = vx;
        action.velocity_z = vz;
        action.move_x = action.velocity_x * dt;
        action.move_z = action.velocity_z * dt;
        let tags = self.tag_masks[slot];

                    match brain {
                        BrainKind::Rabbit => {
                            *queries_out += 1;
                            self.grid.query_radius(x, z, 8.0, TAG_PLAYER, TAG_INLIMBO | crate::ecs::TAG_DEAD, nearby);
                            *hits_out += nearby.len();
                            if let Some(player) = nearby.iter().copied().min_by(|a, b| {
                                let da = distance_squared(x, z, self.pos_x[*a as usize], self.pos_z[*a as usize]);
                                let db = distance_squared(x, z, self.pos_x[*b as usize], self.pos_z[*b as usize]);
                                da.total_cmp(&db).then_with(|| a.cmp(b))
                            }) {
                                let (dx, dz) = (x - self.pos_x[player as usize], z - self.pos_z[player as usize]);
                                let (vx, vz) = normalized(dx, dz, slot);
                                action.velocity_x = vx * self.run_speed[slot].max(1.0);
                                action.velocity_z = vz * self.run_speed[slot].max(1.0);
                                action.move_x = action.velocity_x * dt;
                                action.move_z = action.velocity_z * dt;
                                action.state = Some(SgState::Run);
                            }
                        }
                        BrainKind::Spider
                        | BrainKind::Hound
                        | BrainKind::Tentacle
                        | BrainKind::Deerclops
                        | BrainKind::Dragonfly => {
                            *queries_out += 1;
                            let target = self.grid.find_nearest(
                                x,
                                z,
                                16.0,
                                TAG_COMBAT,
                                TAG_INLIMBO | crate::ecs::TAG_DEAD | TAG_MONSTER,
                                slot as u32,
                            );
                            if let Some((target_slot, _)) = target {
                                let target_slot = target_slot as usize;
                                *hits_out += 1;
                                let dx = self.pos_x[target_slot] - x;
                                let dz = self.pos_z[target_slot] - z;
                                let dist = (dx * dx + dz * dz).sqrt();
                                if dist > 0.001 {
                                    let speed = self.run_speed[slot].max(0.0);
                                    action.velocity_x = dx / dist * speed;
                                    action.velocity_z = dz / dist * speed;
                                    action.move_x = action.velocity_x * dt;
                                    action.move_z = action.velocity_z * dt;
                                }
                                action.state = Some(if dist <= self.atk_range[slot] {
                                    SgState::Attack
                                } else {
                                    SgState::Run
                                });
                                if dist <= self.atk_range[slot] && self.atk_cd[slot] <= 0.0 {
                                    action.attack_target = Some(target_slot as u32);
                                }
                            }
                        }
                        BrainKind::Pigman => {
                            *queries_out += 1;
                            if let Some((target, _)) = self.grid.find_nearest(
                                x,
                                z,
                                16.0,
                                TAG_MONSTER,
                                TAG_INLIMBO | crate::ecs::TAG_DEAD,
                                slot as u32,
                            ) {
                                *hits_out += 1;
                                let target = target as usize;
                                let dx = self.pos_x[target] - x;
                                let dz = self.pos_z[target] - z;
                                let dist = (dx * dx + dz * dz).sqrt();
                                if dist > 0.001 {
                                    action.velocity_x = dx / dist * self.run_speed[slot].max(0.0);
                                    action.velocity_z = dz / dist * self.run_speed[slot].max(0.0);
                                    action.move_x = action.velocity_x * dt;
                                    action.move_z = action.velocity_z * dt;
                                }
                                action.state = Some(if dist <= self.atk_range[slot] { SgState::Attack } else { SgState::Run });
                                if dist <= self.atk_range[slot] && self.atk_cd[slot] <= 0.0 {
                                    action.attack_target = Some(target as u32);
                                }
                            } else {
                                let dx = self.home_x[slot] - x;
                                let dz = self.home_z[slot] - z;
                                let dist = (dx * dx + dz * dz).sqrt();
                                if dist > 2.0 {
                                    action.velocity_x = dx / dist * self.run_speed[slot].max(0.0) * 0.35;
                                    action.velocity_z = dz / dist * self.run_speed[slot].max(0.0) * 0.35;
                                    action.move_x = action.velocity_x * dt;
                                    action.move_z = action.velocity_z * dt;
                                } else {
                                    let angle = (self.tick as f32 * 0.07) + slot as f32 * 0.618;
                                    action.velocity_x = angle.cos() * 0.35;
                                    action.velocity_z = angle.sin() * 0.35;
                                    action.move_x = action.velocity_x * dt;
                                    action.move_z = action.velocity_z * dt;
                                }
                            }
                        }
                        BrainKind::Beefalo => {
                            let angle = (self.tick as f32 * 0.025) + slot as f32 * 0.173;
                            action.velocity_x = angle.cos() * self.run_speed[slot].max(0.25) * 0.2;
                            action.velocity_z = angle.sin() * self.run_speed[slot].max(0.25) * 0.2;
                            action.move_x = action.velocity_x * dt;
                            action.move_z = action.velocity_z * dt;
                            action.state = Some(SgState::Run);
                        }
                        _ => {}
                    }

                    if self.comp_mask[slot] & COMP_BURNABLE != 0 && self.burn_timer[slot] > 0.0 {
                        let roll = unit_hash(self.seed ^ self.tick.rotate_left(13) ^ slot as u64);
                        if roll < (dt * 0.25).clamp(0.0, 1.0) {
                            *queries_out += 1;
                            self.grid.query_radius(x, z, 3.5, TAG_FLAMMABLE, TAG_INLIMBO | crate::ecs::TAG_DEAD, nearby);
                            *hits_out += nearby.len();
                            if !nearby.is_empty() {
                                let pick = (unit_hash(self.seed ^ slot as u64 ^ self.tick) * nearby.len() as f32) as usize;
                                action.ignite_target = Some(nearby[pick.min(nearby.len() - 1)]);
                            }
                        }
                    }

                    let movable = action.move_x != 0.0 || action.move_z != 0.0;
                    if movable && self.comp_mask[slot] & COMP_COLLIDER != 0 {
                        *queries_out += 1;
                        self.grid.query_radius(x, z, 1.5, TAG_SOLID, TAG_INLIMBO | crate::ecs::TAG_DEAD, nearby);
                        *hits_out += nearby.len();
                        for &other in nearby.iter() {
                            if other as usize == slot {
                                continue;
                            }
                            let other = other as usize;
                            let dx = x - self.pos_x[other];
                            let dz = z - self.pos_z[other];
                            let d2 = dx * dx + dz * dz;
                            let min_dist = (self.collider_radius[slot] + self.collider_radius[other]).max(0.25);
                            if d2 < min_dist * min_dist {
                                let (nx, nz) = normalized(dx, dz, slot);
                                let force = (min_dist - d2.sqrt().max(0.0)) * 0.18;
                                action.move_x += nx * force;
                                action.move_z += nz * force;
                            }
                        }
                    }

                    if brain == BrainKind::Player && self.is_night {
                        let intensity = self.light_intensity_at(x, z);
                        if intensity < 0.05 {
                            let next = self.darkness_timer[slot] + dt;
                            let delay = self.tuning.core.night_darkness_charlie_delay.max(0.0) as f32;
                            if next > delay {
                                action.charlie_damage = self.tuning.core.night_charlie_damage.max(0.0) as f32;
                            }
                        }
                    }

                    if tags & TAG_COMBAT == 0 {
                        action.attack_target = None;
                    }
                    let perishable_expired = self.comp_mask[slot] & COMP_PERISHABLE != 0
                        && self.perish_rem[slot] <= 0.0
                        && self.prefab_id[slot] != spoiled_id;
                    let moved = action.move_x != 0.0
                        || action.move_z != 0.0
                        || action.velocity_x != self.vel_x[slot]
                        || action.velocity_z != self.vel_z[slot];
                    if moved
                        || action.state.is_some()
                        || action.attack_target.is_some()
                        || action.ignite_target.is_some()
                        || action.charlie_damage > 0.0
                        || perishable_expired
                        || (brain == BrainKind::Player && self.is_night)
                    {
                        Some(action)
                    } else {
                        None
                    }
    }
}

fn distance_squared(ax: f32, az: f32, bx: f32, bz: f32) -> f32 {
    let dx = ax - bx;
    let dz = az - bz;
    dx * dx + dz * dz
}

fn normalized(dx: f32, dz: f32, slot: usize) -> (f32, f32) {
    let dist = (dx * dx + dz * dz).sqrt();
    if dist > 0.0001 {
        (dx / dist, dz / dist)
    } else if slot & 1 == 0 {
        (1.0, 0.0)
    } else {
        (-1.0, 0.0)
    }
}

pub fn run_apples_to_apples_survival_bench(
    total_entities: usize,
    mobile_ratio_pct: usize,
    ticks: usize,
) -> SurvivalBenchReport {
    use crate::tuning::OfficialTuning;

    let mut world = EcsWorld::with_capacity(OfficialTuning::default_cleanroom(), total_entities);
    world.world_half_bound = 850.0;
    world.seed = 0x6a09_e667_f3bc_c909;
    let mobile_count = total_entities.saturating_mul(mobile_ratio_pct.min(100)) / 100;
    let perish_count = total_entities.saturating_sub(mobile_count) / 2;
    let mut seed = world.seed;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) as u32 as f32 / u32::MAX as f32
    };
    let mobiles = ["spider", "hound", "pigman"];
    for index in 0..total_entities {
        let x = (random() - 0.5) * 1700.0;
        let z = (random() - 0.5) * 1700.0;
        if index < mobile_count {
            if index == 0 {
                world.spawn_prefab("wilson", x, z);
                continue;
            }
            let prefab = mobiles[(index - 1) % mobiles.len()];
            world.spawn_prefab(prefab, x, z);
        } else if index < mobile_count + perish_count {
            if index % 10 == 0 {
                world.spawn_prefab("campfire", x, z);
            } else {
                let id = world.spawn_prefab("berries", x, z);
                let slot = world.slot_of(id).expect("new berry slot");
                world.comp_mask[slot] |= COMP_PERISHABLE;
                world.perish_max[slot] = 90.0;
                world.perish_rem[slot] = 90.0;
            }
        } else {
            let prefab = if index & 2 == 0 { "grass" } else { "sapling" };
            let id = world.spawn_prefab(prefab, x, z);
            let slot = world.slot_of(id).expect("new plant slot");
            world.comp_mask[slot] |= COMP_GROWABLE | COMP_PICKABLE;
            world.grow_stage[slot] = 0;
            world.grow_timer[slot] = 1.0 + random() * 600.0;
        }
    }
    for _ in 0..5 {
        std::hint::black_box(world.step_parallel(1.0 / 30.0));
    }
    let mut durations = Vec::with_capacity(ticks);
    let mut total_queries = 0usize;
    let mut total_hits = 0usize;
    let started = Instant::now();
    for _ in 0..ticks {
        let tick_started = Instant::now();
        let summary = world.step_parallel(1.0 / 30.0);
        total_queries = total_queries.saturating_add(summary.total_queries);
        total_hits = total_hits.saturating_add(summary.total_hits);
        durations.push(tick_started.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box((summary.deaths, summary.attacks, world.alive_count()));
    }
    let total_ms = started.elapsed().as_secs_f64() * 1000.0;
    durations.sort_by(f64::total_cmp);
    let avg_tick_ms = if ticks == 0 { 0.0 } else { total_ms / ticks as f64 };
    let p99_tick_ms = if ticks == 0 {
        0.0
    } else {
        durations[((ticks as f64 * 0.99).ceil() as usize).saturating_sub(1).min(ticks - 1)]
    };
    SurvivalBenchReport {
        entity_count: total_entities,
        mobile_count,
        ticks,
        total_ms,
        avg_tick_ms,
        p99_tick_ms,
        equivalent_tps: if avg_tick_ms > 0.0 { 1000.0 / avg_tick_ms } else { 0.0 },
        total_queries,
        total_hits,
        threads_used: rayon::current_num_threads(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tuning::OfficialTuning;

    fn world() -> EcsWorld {
        EcsWorld::new(OfficialTuning::default_cleanroom())
    }

    #[test]
    fn prefab_loot_and_ecology_transitions() {
        let mut world = world();
        let berries_id = world.spawn_prefab("berries", 0.0, 0.0);
        let berries = world.slot_of(berries_id).unwrap();
        assert_eq!(world.prefab_name(berries), "berries");
        assert!(!EcsWorld::loot_table_for("spider").is_empty());
        world.perish_rem[berries] = 0.01;
        world.perish_max[berries] = 1.0;
        let plant_id = world.spawn_prefab("grass", 4.0, 0.0);
        let plant = world.slot_of(plant_id).unwrap();
        world.grow_timer[plant] = 0.01;
        world.grow_stage[plant] = 0;
        let fire_id = world.spawn_prefab("campfire", 9.0, 0.0);
        let fire = world.slot_of(fire_id).unwrap();
        world.fuel_rem[fire] = 0.01;
        world.fuel_max[fire] = 1.0;
        world.step_parallel(0.1);
        assert_eq!(world.prefab_name(berries), "spoiled_food");
        assert_eq!(world.grow_stage[plant], 1);
        assert_eq!(world.fuel_rem[fire], 0.0);
        assert_eq!(world.light_radius[fire], 0.0);
    }

    #[test]
    fn spider_chases_and_attacks_player() {
        let mut world = world();
        let player_id = world.spawn_prefab("wilson", 0.0, 0.0);
        let player = world.slot_of(player_id).unwrap();
        let spider_id = world.spawn_prefab("spider", 1.0, 0.0);
        let spider = world.slot_of(spider_id).unwrap();
        let hp = world.hp[player];
        let summary = world.step_parallel(1.0 / 30.0);
        assert!(summary.attacks > 0);
        assert!(world.hp[player] < hp);
        assert!(world.atk_cd[spider] > 0.0);
    }

    #[test]
    fn charlie_attacks_unlit_player_at_night() {
        let mut world = world();
        let player_id = world.spawn_prefab("wilson", 0.0, 0.0);
        let player = world.slot_of(player_id).unwrap();
        world.is_night = true;
        world.darkness_timer[player] = world.tuning.core.night_darkness_charlie_delay as f32 + 1.0;
        let hp = world.hp[player];
        let summary = world.step_parallel(1.0 / 30.0);
        assert_eq!(summary.charlie_strikes, 1);
        assert!(world.hp[player] < hp);
    }

    #[test]
    fn hooks_are_opt_in_and_death_hook_is_exact() {
        let mut world = world();
        let player_id = world.spawn_prefab("wilson", 0.0, 0.0);
        let player = world.slot_of(player_id).unwrap();
        world.hp[player] = 0.0;
        let summary = world.step_parallel(1.0 / 30.0);
        assert_eq!(summary.hook_events, 0);
        assert!(world.pending_hook_events.is_empty());

        let victim_id = world.spawn_prefab("wilson", 0.0, 0.0);
        let victim = world.slot_of(victim_id).unwrap();
        world.lua_hook_mask[victim] = HOOK_ON_DEATH;
        world.hp[victim] = 0.0;
        let summary = world.step_parallel(1.0 / 30.0);
        assert_eq!(summary.hook_events, 1);
        assert_eq!(world.pending_hook_events[0].entity_id, victim_id);
        assert_eq!(world.pending_hook_events[0].hook_bit, HOOK_ON_DEATH);
    }

    #[test]
    fn survival_bench_reports_both_sizes() {
        for entity_count in [10_000, 50_000] {
            let report = run_apples_to_apples_survival_bench(entity_count, 25, 3);
            let json = serde_json::to_string(&report).expect("bench report serializes");
            println!("SURVIVAL_BENCH_JSON:{json}");
            assert_eq!(report.entity_count, entity_count);
            assert_eq!(report.ticks, 3);
            assert!(report.total_queries > 0);
            assert!(report.threads_used > 0);
        }
    }
}
