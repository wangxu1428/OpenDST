//! OpenDST v0.2 多阶段 Boss AI（独眼巨鹿冰冻拍击拆家 + 龙蝇半血暴怒火焰环）。

use crate::ecs::{
    BrainKind, EcsWorld, SgState, COMP_HEALTH, COMP_TEMPERATURE, TAG_DEAD, TAG_INLIMBO,
    TAG_PLAYER, TAG_STRUCTURE,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BossTickStats {
    pub deerclops_slams: u32,
    pub structures_smashed: u32,
    pub dragonfly_enrages: u32,
    pub dragonfly_flame_rings: u32,
    pub boss_damage_dealt: f32,
}

pub fn step_boss_ai(world: &mut EcsWorld, dt: f32) -> BossTickStats {
    let mut stats = BossTickStats::default();
    let mut boss_slots = Vec::new();
    for slot in 0..world.ids.len() {
        if world.alive[slot] == 0 {
            continue;
        }
        if matches!(world.brain_kind[slot], BrainKind::Deerclops | BrainKind::Dragonfly) {
            boss_slots.push(slot);
        }
    }
    if boss_slots.is_empty() {
        return stats;
    }

    world.rebuild_grid();
    let mut nearby = Vec::with_capacity(32);

    for boss in boss_slots {
        if world.alive[boss] == 0 || world.hp[boss] <= 0.0 {
            continue;
        }
        let bx = world.pos_x[boss];
        let bz = world.pos_z[boss];
        match world.brain_kind[boss] {
            BrainKind::Deerclops => {
                let target = world
                    .grid
                    .find_nearest(bx, bz, 24.0, TAG_STRUCTURE, TAG_INLIMBO | TAG_DEAD, boss as u32)
                    .or_else(|| {
                        world.grid.find_nearest(
                            bx,
                            bz,
                            24.0,
                            TAG_PLAYER,
                            TAG_INLIMBO | TAG_DEAD,
                            boss as u32,
                        )
                    });
                if let Some((t_slot, dist)) = target {
                    let tx = world.pos_x[t_slot as usize];
                    let tz = world.pos_z[t_slot as usize];
                    if dist > 4.5 && dist > 0.01 {
                        let speed = world.run_speed[boss].max(2.0);
                        world.vel_x[boss] = (tx - bx) / dist * speed;
                        world.vel_z[boss] = (tz - bz) / dist * speed;
                        world.pos_x[boss] += world.vel_x[boss] * dt;
                        world.pos_z[boss] += world.vel_z[boss] * dt;
                        world.sg_state[boss] = SgState::Run;
                    } else if world.atk_cd[boss] <= 0.0 {
                        // 冰冻拍击 AOE（半径 6.0 wu）
                        world.atk_cd[boss] = 3.0;
                        world.sg_state[boss] = SgState::Attack;
                        stats.deerclops_slams += 1;
                        world.grid.query_radius(bx, bz, 6.0, 0, TAG_INLIMBO | TAG_DEAD, &mut nearby);
                        for &hit in &nearby {
                            let h = hit as usize;
                            if h == boss || world.alive[h] == 0 {
                                continue;
                            }
                            if world.tag_masks[h] & TAG_STRUCTURE != 0 {
                                world.hp[h] = (world.hp[h] - 150.0).max(0.0);
                                stats.boss_damage_dealt += 150.0;
                                if world.hp[h] <= 0.0 {
                                    stats.structures_smashed += 1;
                                }
                            } else if world.comp_mask[h] & COMP_HEALTH != 0 {
                                let dmg = 75.0 * (1.0 - world.armor_absorb[h].clamp(0.0, 0.95));
                                world.hp[h] = (world.hp[h] - dmg).max(0.0);
                                stats.boss_damage_dealt += dmg;
                                if world.comp_mask[h] & COMP_TEMPERATURE != 0 {
                                    world.temp[h] -= 15.0;
                                }
                            }
                        }
                    }
                }
            }
            BrainKind::Dragonfly => {
                let enraged = world.hp[boss] < world.max_hp[boss] * 0.5;
                if enraged {
                    stats.dragonfly_enrages += 1;
                    world.run_speed[boss] = (world.tuning.core.dragonfly_run_speed as f32) * 1.35;
                    world.atk_damage[boss] = 150.0;
                    if world.atk_cd[boss] <= 0.0 {
                        world.atk_cd[boss] = 2.0;
                        world.sg_state[boss] = SgState::Attack;
                        stats.dragonfly_flame_rings += 1;
                        world.grid.query_radius(bx, bz, 7.0, 0, TAG_INLIMBO | TAG_DEAD, &mut nearby);
                        for &hit in &nearby {
                            let h = hit as usize;
                            if h == boss || world.alive[h] == 0 {
                                continue;
                            }
                            if world.comp_mask[h] & COMP_HEALTH != 0 {
                                let dmg = 55.0 * (1.0 - world.armor_absorb[h].clamp(0.0, 0.95));
                                world.hp[h] = (world.hp[h] - dmg).max(0.0);
                                stats.boss_damage_dealt += dmg;
                                if world.comp_mask[h] & COMP_TEMPERATURE != 0 {
                                    world.temp[h] += 20.0;
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tuning::OfficialTuning;

    #[test]
    fn boss_deerclops_ice_slam_and_structure_smash() {
        let mut world = EcsWorld::new(OfficialTuning::default_cleanroom());
        let dc_id = world.spawn_prefab("deerclops", 0.0, 0.0);
        let p_id = world.spawn_prefab("wilson", 3.0, 0.0);
        let s_id = world.spawn_prefab("cookpot", 2.0, 0.0);
        let dc = world.slot_of(dc_id).unwrap();
        let p = world.slot_of(p_id).unwrap();
        let s = world.slot_of(s_id).unwrap();
        world.atk_cd[dc] = 0.0;
        let t0 = world.temp[p];
        let hp0 = world.hp[p];
        world.hp[s] = 100.0;
        let stats = step_boss_ai(&mut world, 1.0 / 30.0);
        assert_eq!(stats.deerclops_slams, 1);
        assert_eq!(stats.structures_smashed, 1);
        assert!(world.hp[p] < hp0);
        assert!(world.temp[p] < t0);
    }

    #[test]
    fn boss_dragonfly_enrage_phase_under_half_hp() {
        let mut world = EcsWorld::new(OfficialTuning::default_cleanroom());
        let df_id = world.spawn_prefab("dragonfly", 0.0, 0.0);
        let p_id = world.spawn_prefab("wilson", 4.0, 0.0);
        let df = world.slot_of(df_id).unwrap();
        let p = world.slot_of(p_id).unwrap();
        world.hp[df] = world.max_hp[df] * 0.4;
        world.atk_cd[df] = 0.0;
        let t0 = world.temp[p];
        let hp0 = world.hp[p];
        let stats = step_boss_ai(&mut world, 1.0 / 30.0);
        assert_eq!(stats.dragonfly_enrages, 1);
        assert_eq!(stats.dragonfly_flame_rings, 1);
        assert!(world.hp[p] < hp0);
        assert!(world.temp[p] > t0);
    }
}
