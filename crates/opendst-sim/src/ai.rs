//! Deterministic fixed-step brains for the v0.6 hostile and neutral mobs.

use serde::{Deserialize, Serialize};

use crate::data::mob_def;
pub use crate::data::MobKind;
use crate::survival::DayPhase;

pub const FIXED_DT: f32 = 1.0 / 30.0;
pub const ATTACK_RANGE: f32 = 2.0;
pub const ATTACK_WINDUP_SECONDS: f32 = 0.5;
pub const HIT_STUN_SECONDS: f32 = 0.25;
const POSITION_EPSILON: f32 = 0.01;
const FIXED_DT_EPSILON: f32 = 0.000_001;
const WANDER_IDLE_SECONDS: f32 = 3.0;
const WANDER_SECONDS: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StateGraph {
    Idle,
    Wander,
    Chase,
    AttackWindup,
    AttackCooldown,
    HitStun,
    ReturnHome,
    Dead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LootDrop {
    pub item: crate::survival::ItemKind,
    pub count: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BrainAction {
    Move { dx: f32, dz: f32, speed: f32 },
    Attack { damage: f32 },
    Dead,
    Loot { drops: Vec<LootDrop> },
}

/// Serializable AI state. Survival owns the entity transform and should call
/// [`MobBrain::set_position`] before each step, then apply any returned move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MobBrain {
    pub species: MobKind,
    pub state: StateGraph,
    pub health: f32,
    pub timer: f32,
    pub home_x: f32,
    pub home_z: f32,
    pub x: f32,
    pub z: f32,
    pub aggro: bool,
    #[serde(default)]
    pub provoked_by_player: bool,
    pub death_reported: bool,
    pub target_x: f32,
    pub target_z: f32,
    pub wander_heading: u8,
}

impl MobBrain {
    pub fn new(species: MobKind, home_x: f32, home_z: f32) -> Self {
        let def = mob_def(species);
        Self {
            species,
            state: StateGraph::Idle,
            health: def.health,
            timer: 0.0,
            home_x,
            home_z,
            x: home_x,
            z: home_z,
            aggro: false,
            provoked_by_player: false,
            death_reported: false,
            target_x: home_x,
            target_z: home_z,
            wander_heading: 0,
        }
    }

    /// Synchronizes the brain's position mirror with survival's entity transform.
    pub fn set_position(&mut self, x: f32, z: f32) {
        if x.is_finite() && z.is_finite() {
            self.x = x;
            self.z = z;
        }
    }

    /// Applies incoming damage and marks the attacker as the retaliation target.
    /// Returns true when this hit killed the mob.
    pub fn on_attacked(&mut self, damage: f32, attacker_pos: (f32, f32)) -> bool {
        if !damage.is_finite()
            || damage <= 0.0
            || !attacker_pos.0.is_finite()
            || !attacker_pos.1.is_finite()
            || self.state == StateGraph::Dead
        {
            return false;
        }
        self.health = (self.health - damage).max(0.0);
        self.target_x = attacker_pos.0;
        self.target_z = attacker_pos.1;
        self.aggro = true;
        if self.health == 0.0 {
            self.state = StateGraph::Dead;
            self.timer = 0.0;
            true
        } else {
            self.state = StateGraph::HitStun;
            self.timer = HIT_STUN_SECONDS;
            false
        }
    }

    /// Advances exactly one 30 Hz brain tick. Non-fixed or invalid `dt` values
    /// are ignored so callers cannot accidentally make state timing frame-rate
    /// dependent. Movement is a normalized direction and speed for survival to apply.
    pub fn step(
        &mut self,
        dt: f32,
        player_pos: (f32, f32),
        player_alive: bool,
        provoked: bool,
        phase: DayPhase,
    ) -> Vec<BrainAction> {
        if self.state == StateGraph::Dead {
            return self.death_actions();
        }
        if !dt.is_finite() || (dt - FIXED_DT).abs() > FIXED_DT_EPSILON {
            return Vec::new();
        }
        if !player_pos.0.is_finite() || !player_pos.1.is_finite() {
            return Vec::new();
        }

        self.target_x = player_pos.0;
        self.target_z = player_pos.1;
        let def = mob_def(self.species);
        let target_dist_sq = squared_distance(self.x, self.z, self.target_x, self.target_z);
        if player_alive
            && (provoked
                || self.aggro
                || (self.species != MobKind::Pigman
                    && target_dist_sq <= def.target_dist * def.target_dist))
        {
            self.aggro = true;
        } else if !player_alive {
            self.aggro = false;
        }

        if self.species == MobKind::Pigman && phase != DayPhase::Day && !self.aggro {
            self.state = StateGraph::ReturnHome;
            self.timer = 0.0;
        }

        match self.state {
            StateGraph::Idle => {
                if self.aggro {
                    self.state = StateGraph::Chase;
                    self.timer = 0.0;
                } else {
                    self.timer += FIXED_DT;
                    if self.timer >= WANDER_IDLE_SECONDS {
                        self.state = StateGraph::Wander;
                        self.timer = 0.0;
                        self.wander_heading = self.wander_heading.wrapping_add(1) % 4;
                    }
                }
                Vec::new()
            }
            StateGraph::Wander => {
                if self.aggro {
                    self.state = StateGraph::Chase;
                    self.timer = 0.0;
                    Vec::new()
                } else {
                    self.timer += FIXED_DT;
                    if self.timer >= WANDER_SECONDS {
                        self.state = StateGraph::Idle;
                        self.timer = 0.0;
                        Vec::new()
                    } else {
                        let (dx, dz) = cardinal_direction(self.wander_heading);
                        vec![BrainAction::Move {
                            dx,
                            dz,
                            speed: def.walk_speed,
                        }]
                    }
                }
            }
            StateGraph::Chase => {
                if !player_alive || !self.aggro {
                    self.state = if self.species == MobKind::Pigman {
                        StateGraph::ReturnHome
                    } else {
                        StateGraph::Idle
                    };
                    self.timer = 0.0;
                    Vec::new()
                } else if target_dist_sq <= ATTACK_RANGE * ATTACK_RANGE {
                    self.state = StateGraph::AttackWindup;
                    self.timer = 0.0;
                    Vec::new()
                } else {
                    let (dx, dz) =
                        normalized_direction(self.target_x - self.x, self.target_z - self.z);
                    vec![BrainAction::Move {
                        dx,
                        dz,
                        speed: def.run_speed,
                    }]
                }
            }
            StateGraph::AttackWindup => {
                if !player_alive || !self.aggro {
                    self.state = StateGraph::Idle;
                    self.timer = 0.0;
                    Vec::new()
                } else if target_dist_sq > ATTACK_RANGE * ATTACK_RANGE {
                    self.state = StateGraph::Chase;
                    self.timer = 0.0;
                    Vec::new()
                } else if self.timer + FIXED_DT + FIXED_DT_EPSILON >= ATTACK_WINDUP_SECONDS {
                    self.state = StateGraph::AttackCooldown;
                    self.timer = (def.attack_period_s - ATTACK_WINDUP_SECONDS).max(0.0);
                    vec![BrainAction::Attack { damage: def.damage }]
                } else {
                    self.timer += FIXED_DT;
                    Vec::new()
                }
            }
            StateGraph::AttackCooldown => {
                if !player_alive || !self.aggro {
                    self.state = StateGraph::Idle;
                    self.timer = 0.0;
                } else {
                    self.timer -= FIXED_DT;
                    if self.timer <= 0.0 {
                        self.state = StateGraph::AttackWindup;
                        self.timer = 0.0;
                    }
                }
                Vec::new()
            }
            StateGraph::HitStun => {
                self.timer = (self.timer - FIXED_DT).max(0.0);
                if self.timer == 0.0 {
                    self.state = if self.aggro {
                        StateGraph::Chase
                    } else {
                        StateGraph::Idle
                    };
                }
                Vec::new()
            }
            StateGraph::ReturnHome => {
                let dx = self.home_x - self.x;
                let dz = self.home_z - self.z;
                if dx * dx + dz * dz <= POSITION_EPSILON * POSITION_EPSILON {
                    self.state = StateGraph::Idle;
                    self.timer = 0.0;
                    Vec::new()
                } else {
                    let (dx, dz) = normalized_direction(dx, dz);
                    vec![BrainAction::Move {
                        dx,
                        dz,
                        speed: def.walk_speed,
                    }]
                }
            }
            StateGraph::Dead => self.death_actions(),
        }
    }

    /// Advances a fixed tick using a sample from the world's deterministic RNG
    /// to choose the next cardinal wander heading. All other state transitions
    /// and combat timing are independent of the RNG sample.
    pub fn step_with_rng(
        &mut self,
        dt: f32,
        player_pos: (f32, f32),
        player_alive: bool,
        provoked: bool,
        phase: DayPhase,
        world_rng: u64,
    ) -> Vec<BrainAction> {
        let old_state = self.state;
        let actions = self.step(dt, player_pos, player_alive, provoked, phase);
        if old_state != StateGraph::Wander && self.state == StateGraph::Wander {
            self.wander_heading = (world_rng as u8) % 4;
        }
        actions
    }

    fn death_actions(&mut self) -> Vec<BrainAction> {
        if self.death_reported {
            return Vec::new();
        }
        self.death_reported = true;
        vec![
            BrainAction::Dead,
            BrainAction::Loot {
                drops: deterministic_loot(self.species),
            },
        ]
    }
}

pub fn deterministic_loot(species: MobKind) -> Vec<LootDrop> {
    use crate::survival::ItemKind;

    match species {
        MobKind::Spider => vec![
            LootDrop {
                item: ItemKind::MonsterMeat,
                count: 1,
            },
            LootDrop {
                item: ItemKind::Silk,
                count: 1,
            },
            LootDrop {
                item: ItemKind::SpiderGland,
                count: 1,
            },
        ],
        MobKind::Pigman => vec![LootDrop {
            item: ItemKind::Meat,
            count: 1,
        }],
        MobKind::Hound => vec![LootDrop {
            item: ItemKind::MonsterMeat,
            count: 1,
        }],
    }
}

fn squared_distance(ax: f32, az: f32, bx: f32, bz: f32) -> f32 {
    let dx = bx - ax;
    let dz = bz - az;
    dx * dx + dz * dz
}

fn normalized_direction(dx: f32, dz: f32) -> (f32, f32) {
    let length = (dx * dx + dz * dz).sqrt();
    if length <= f32::EPSILON {
        (0.0, 0.0)
    } else {
        (dx / length, dz / length)
    }
}

fn cardinal_direction(heading: u8) -> (f32, f32) {
    match heading % 4 {
        0 => (1.0, 0.0),
        1 => (0.0, 1.0),
        2 => (-1.0, 0.0),
        _ => (0.0, -1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_step_spider_aggros_and_attacks_after_windup() {
        let mut spider = MobBrain::new(MobKind::Spider, 0.0, 0.0);
        let player = (1.0, 0.0);
        assert!(spider
            .step(FIXED_DT, player, true, false, DayPhase::Day)
            .is_empty());
        assert_eq!(spider.state, StateGraph::Chase);
        assert!(spider
            .step(FIXED_DT, player, true, false, DayPhase::Day)
            .is_empty());
        assert_eq!(spider.state, StateGraph::AttackWindup);

        let mut attacks = Vec::new();
        for _ in 0..15 {
            attacks.extend(spider.step(FIXED_DT, player, true, false, DayPhase::Day));
        }
        assert_eq!(attacks, vec![BrainAction::Attack { damage: 20.0 }]);
        assert_eq!(spider.state, StateGraph::AttackCooldown);
    }

    #[test]
    fn pigman_only_aggros_when_provoked_and_returns_home_at_night() {
        let mut pig = MobBrain::new(MobKind::Pigman, 0.0, 0.0);
        assert!(pig
            .step(FIXED_DT, (1.0, 0.0), true, false, DayPhase::Day)
            .is_empty());
        assert_eq!(pig.state, StateGraph::Idle);
        pig.step(FIXED_DT, (1.0, 0.0), true, true, DayPhase::Day);
        assert_eq!(pig.state, StateGraph::Chase);

        pig.aggro = false;
        pig.set_position(2.0, 0.0);
        let actions = pig.step(FIXED_DT, (1.0, 0.0), true, false, DayPhase::Night);
        assert_eq!(pig.state, StateGraph::ReturnHome);
        assert_eq!(
            actions,
            vec![BrainAction::Move {
                dx: -1.0,
                dz: 0.0,
                speed: 3.0,
            }]
        );
    }

    #[test]
    fn hit_stun_retaliation_and_loot_are_deterministic() {
        let mut first = MobBrain::new(MobKind::Hound, 0.0, 0.0);
        let mut second = first.clone();
        assert!(!first.on_attacked(20.0, (1.0, 0.0)));
        assert!(!second.on_attacked(20.0, (1.0, 0.0)));
        assert_eq!(first, second);
        assert_eq!(first.health, 130.0);
        assert_eq!(first.state, StateGraph::HitStun);

        first.on_attacked(130.0, (1.0, 0.0));
        assert_eq!(
            first.step(FIXED_DT, (1.0, 0.0), true, false, DayPhase::Day),
            vec![
                BrainAction::Dead,
                BrainAction::Loot {
                    drops: deterministic_loot(MobKind::Hound),
                },
            ]
        );
        assert!(first
            .step(FIXED_DT, (1.0, 0.0), true, false, DayPhase::Day)
            .is_empty());
    }

    #[test]
    fn invalid_dt_does_not_advance_state() {
        let mut brain = MobBrain::new(MobKind::Spider, 0.0, 0.0);
        brain.step(0.1, (1.0, 0.0), true, false, DayPhase::Day);
        assert_eq!(brain.state, StateGraph::Idle);
        assert_eq!(brain.timer, 0.0);
    }
}
