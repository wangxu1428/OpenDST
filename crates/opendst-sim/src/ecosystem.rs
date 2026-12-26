//! Pure-Rust DST Surface & Cave Living Ecosystem.
//!
//! Covers Beefalo herds & domestication/riding, Pig King gold trading, Walrus Camp winter
//! hunting parties, Bee ecosystem & Beeboxes, Tallbird nests & incubation, Ponds & fishing,
//! Clockworks (Knight/Bishop/Rook), Cave Bunnyman villages, and Rock Lobsters.
//! 100% deterministic, Serde-serializable, zero Lua, zero global RNG.

use crate::climate::SeasonKind;
use crate::digest::{DigestHasher, WorldDigest};
use crate::survival::DayPhase;
use serde::{Deserialize, Serialize};

/// Verified DST ecosystem tuning constants from `.cache/dst_oracle/tuning_evaluated.json`.
pub mod tuning {
    pub const TOTAL_DAY_TIME: f64 = 480.0;

    // Beefalo & domestication
    pub const BEEFALO_HEALTH: f64 = 1000.0;
    pub const BEEFALO_HUNGER: f64 = 375.0;
    pub const BEEFALO_HUNGER_RATE: f64 = 0.625;
    pub const BEEFALO_BEARD_BITS: u32 = 3;
    pub const BEEFALO_HAIR_GROWTH_DAYS: f64 = 3.0;
    pub const BEEFALO_SADDLEABLE_OBEDIENCE: f64 = 0.1;
    pub const BEEFALO_KEEP_SADDLE_OBEDIENCE: f64 = 0.4;
    pub const BEEFALO_MIN_BUCK_OBEDIENCE: f64 = 0.5;
    pub const BEEFALO_DOMESTICATION_FEED_OBEDIENCE: f64 = 0.1;
    pub const BEEFALO_DOMESTICATION_OVERFEED_OBEDIENCE: f64 = -0.3;
    pub const BEEFALO_DOMESTICATION_OVERFEED_DOMESTICATION: f64 = -0.01;
    pub const BEEFALO_DOMESTICATION_BRUSHED_OBEDIENCE: f64 = 0.4;
    pub const BEEFALO_DOMESTICATION_BRUSHED_DOMESTICATION: f64 = 1.0 / 60.0;
    pub const BEEFALO_DOMESTICATION_SHAVED_OBEDIENCE: f64 = -1.0;
    pub const BEEFALO_DOMESTICATION_GAIN_DOMESTICATION: f64 = 0.00010416666666666667;
    pub const BEEFALO_DOMESTICATION_LOSE_DOMESTICATION: f64 = -0.0005208333333333333;
    pub const BEEFALO_MIN_BUCK_TIME: f64 = 50.0;
    pub const BEEFALO_MAX_BUCK_TIME: f64 = 800.0;
    pub const BEEFALO_WALK_SPEED: f64 = 1.0;
    pub const BEEFALO_BASE_DAMAGE: f64 = 34.0;
    pub const BEEFALO_ORNERY_DAMAGE: f64 = 50.0;
    pub const BEEFALO_PUDGY_SANITY_AURA: f64 = 6.25 / 60.0;
    pub const BEEFALO_RIDER_SPEED_MULT: f64 = 1.15;
    pub const BEEFALO_TARGET_DIST: f64 = 5.0;

    // Saddles
    pub const SADDLE_BASIC_SPEEDMULT: f64 = 1.4;
    pub const SADDLE_BASIC_BONUS_DAMAGE: f64 = 0.0;
    pub const SADDLE_BASIC_USES: u32 = 5;
    pub const SADDLE_WAR_SPEEDMULT: f64 = 1.25;
    pub const SADDLE_WAR_BONUS_DAMAGE: f64 = 16.0;
    pub const SADDLE_WAR_USES: u32 = 8;
    pub const SADDLE_RACE_SPEEDMULT: f64 = 1.55;
    pub const SADDLE_RACE_BONUS_DAMAGE: f64 = 0.0;
    pub const SADDLE_RACE_USES: u32 = 8;

    // Walrus Camp
    pub const WALRUS_HEALTH: f64 = 300.0;
    pub const WALRUS_DAMAGE: f64 = 33.0;
    pub const WALRUS_ATTACK_DIST: f64 = 15.0;
    pub const WALRUS_DART_RANGE: f64 = 25.0;
    pub const WALRUS_REGEN_PERIOD: f64 = 1200.0; // 2.5 days * 480s
    pub const LITTLE_WALRUS_HEALTH: f64 = 100.0;
    pub const LITTLE_WALRUS_DAMAGE: f64 = 22.0;
    pub const ICEHOUND_HEALTH: f64 = 100.0;
    pub const ICEHOUND_DAMAGE: f64 = 30.0;

    // Bees
    pub const BEE_HEALTH: f64 = 100.0;
    pub const BEE_DAMAGE: f64 = 10.0;
    pub const BEEBOX_BEES: u32 = 4;
    pub const BEEBOX_HONEY_TIME: f64 = 300.0;
    pub const BEEBOX_REGEN_TIME: f64 = 120.0;
    pub const BEEBOX_MAX_HONEY: u8 = 6;

    // Tallbird
    pub const TALLBIRD_HEALTH: f64 = 800.0;
    pub const TALLBIRD_DAMAGE: f64 = 50.0;
    pub const TALLBIRD_DEFEND_DIST: f64 = 12.0;
    pub const TALLBIRD_TARGET_DIST: f64 = 8.0;
    pub const TALLBIRDNEST_REGEN_PERIOD: f64 = 2400.0;
    pub const SMALLBIRD_HEALTH: f64 = 50.0;
    pub const SMALLBIRD_DAMAGE: f64 = 10.0;
    pub const SMALLBIRD_HATCH_TIME: f64 = 1440.0;
    pub const SMALLBIRD_GROW_TIME: f64 = 4800.0;
    pub const TEENBIRD_HEALTH: f64 = 600.0;
    pub const TEENBIRD_DAMAGE: f64 = 37.5;
    pub const TEENBIRD_GROW_TIME: f64 = 8640.0;

    // Pond
    pub const POND_FROGS: u32 = 4;
    pub const POND_SPAWN_TIME: f64 = 75.0;
    pub const POND_REGEN_TIME: f64 = 150.0;
    pub const MOSQUITO_POND_SPAWN_TIME: f64 = 75.0;

    // Clockworks
    pub const KNIGHT_HEALTH: f64 = 900.0;
    pub const KNIGHT_DAMAGE: f64 = 40.0;
    pub const KNIGHT_ATTACK_RANGE: f64 = 2.5;
    pub const KNIGHT_ATTACK_PERIOD: f64 = 2.0;
    pub const BISHOP_HEALTH: f64 = 900.0;
    pub const BISHOP_DAMAGE: f64 = 40.0;
    pub const BISHOP_ATTACK_DIST: f64 = 8.0;
    pub const BISHOP_ATTACK_PERIOD: f64 = 4.0;
    pub const ROOK_HEALTH: f64 = 900.0;
    pub const ROOK_DAMAGE: f64 = 90.0;
    pub const ROOK_DAMAGE_PLAYER_PERCENT: f64 = 0.5;
    pub const ROOK_RUN_SPEED: f64 = 16.0;

    // Caves: Bunnyman & Rock Lobster
    pub const BUNNYMAN_HEALTH: f64 = 200.0;
    pub const BUNNYMAN_DAMAGE: f64 = 40.0;
    pub const BUNNYMAN_SEE_MEAT_DIST: f64 = 8.0;
    pub const ROCKY_HEALTH: f64 = 3000.0;
    pub const ROCKY_DAMAGE: f64 = 75.0;
    pub const ROCKY_ABSORB: f64 = 0.95;
    pub const ROCKY_LOYALTY: f64 = 180.0;
    pub const ROCKY_POLITENESS_LOYALTY_BONUS: f64 = 60.0;
    pub const ROCKY_REGEN_AMOUNT: f64 = 10.0;
    pub const ROCKY_REGEN_PERIOD: f64 = 1.0;
    pub const ROCKY_SHIELD_TIME: f64 = 60.0;
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[inline]
fn dist_sq(a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = a.0 - b.0;
    let dz = a.1 - b.1;
    dx * dx + dz * dz
}

// ============================================================================
// 1. Beefalo Herd, Domestication & Riding
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BeefaloTendency {
    Default,
    Rider,
    Orny,
    Pudgy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SaddleKind {
    Regular,
    War,
    Glossamer,
}

impl SaddleKind {
    pub const fn speed_mult(self) -> f64 {
        match self {
            Self::Regular => tuning::SADDLE_BASIC_SPEEDMULT,
            Self::War => tuning::SADDLE_WAR_SPEEDMULT,
            Self::Glossamer => tuning::SADDLE_RACE_SPEEDMULT,
        }
    }

    pub const fn bonus_damage(self) -> f64 {
        match self {
            Self::Regular => tuning::SADDLE_BASIC_BONUS_DAMAGE,
            Self::War => tuning::SADDLE_WAR_BONUS_DAMAGE,
            Self::Glossamer => tuning::SADDLE_RACE_BONUS_DAMAGE,
        }
    }

    pub const fn max_uses(self) -> u32 {
        match self {
            Self::Regular => tuning::SADDLE_BASIC_USES,
            Self::War => tuning::SADDLE_WAR_USES,
            Self::Glossamer => tuning::SADDLE_RACE_USES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeefaloState {
    pub id: u32,
    pub pos: (f32, f32),
    pub home: (f32, f32),
    pub health: f64,
    pub hunger: f64,
    /// Normalized obedience `[0.0, 1.0]`.
    pub obedience: f64,
    /// Normalized domestication `[0.0, 1.0]`.
    pub domestication: f64,
    pub rider_score: f64,
    pub orny_score: f64,
    pub pudgy_score: f64,
    pub tendency: BeefaloTendency,
    pub saddle: Option<SaddleKind>,
    pub saddle_uses: u32,
    pub mounted: bool,
    pub buck_timer: f64,
    pub sleeping: bool,
    pub shaved: bool,
    pub hair_growth: f64,
    /// True during mating season (Spring or heat wave): red rear & aggro unless Beefalo Hat.
    pub in_heat: bool,
    pub aggro: bool,
    pub migration_target: (f32, f32),
}

impl BeefaloState {
    pub fn new(id: u32, pos: (f32, f32)) -> Self {
        Self {
            id,
            pos,
            home: pos,
            health: tuning::BEEFALO_HEALTH,
            hunger: tuning::BEEFALO_HUNGER,
            obedience: 0.0,
            domestication: 0.0,
            rider_score: 0.0,
            orny_score: 0.0,
            pudgy_score: 0.0,
            tendency: BeefaloTendency::Default,
            saddle: None,
            saddle_uses: 0,
            mounted: false,
            buck_timer: 0.0,
            sleeping: false,
            shaved: false,
            hair_growth: 1.0,
            in_heat: false,
            aggro: false,
            migration_target: pos,
        }
    }

    pub fn update_tendency(&mut self) {
        let max_score = self.rider_score.max(self.orny_score).max(self.pudgy_score);
        self.tendency = if max_score < 0.05 {
            BeefaloTendency::Default
        } else if self.orny_score >= self.rider_score && self.orny_score >= self.pudgy_score {
            BeefaloTendency::Orny
        } else if self.rider_score >= self.pudgy_score {
            BeefaloTendency::Rider
        } else {
            BeefaloTendency::Pudgy
        };
    }

    pub fn effective_speed_mult(&self) -> f64 {
        let saddle_mult = self.saddle.map_or(1.0, SaddleKind::speed_mult);
        let tendency_mult = if self.tendency == BeefaloTendency::Rider {
            tuning::BEEFALO_RIDER_SPEED_MULT
        } else {
            1.0
        };
        saddle_mult * tendency_mult
    }

    pub fn effective_combat_damage(&self) -> f64 {
        let base = if self.tendency == BeefaloTendency::Orny {
            tuning::BEEFALO_ORNERY_DAMAGE
        } else {
            tuning::BEEFALO_BASE_DAMAGE
        };
        base + self.saddle.map_or(0.0, SaddleKind::bonus_damage)
    }

    pub fn sanity_aura_per_sec(&self) -> f64 {
        if self.tendency == BeefaloTendency::Pudgy && self.domestication >= 0.5 {
            tuning::BEEFALO_PUDGY_SANITY_AURA
        } else {
            0.0
        }
    }

    /// Feed beefalo; overfeeding hurts obedience & domestication while boosting `Pudgy`.
    pub fn feed(&mut self, hunger_gain: f64, is_overfeed: bool) {
        self.hunger = (self.hunger + hunger_gain).clamp(0.0, tuning::BEEFALO_HUNGER);
        if is_overfeed {
            self.obedience =
                (self.obedience + tuning::BEEFALO_DOMESTICATION_OVERFEED_OBEDIENCE).clamp(0.0, 1.0);
            self.domestication = (self.domestication
                + tuning::BEEFALO_DOMESTICATION_OVERFEED_DOMESTICATION)
                .clamp(0.0, 1.0);
            self.pudgy_score += 0.02;
        } else {
            self.obedience =
                (self.obedience + tuning::BEEFALO_DOMESTICATION_FEED_OBEDIENCE).clamp(0.0, 1.0);
            self.domestication = (self.domestication
                + tuning::BEEFALO_DOMESTICATION_GAIN_DOMESTICATION * 30.0)
                .clamp(0.0, 1.0);
        }
        self.update_tendency();
    }

    pub fn brush(&mut self) {
        self.obedience =
            (self.obedience + tuning::BEEFALO_DOMESTICATION_BRUSHED_OBEDIENCE).clamp(0.0, 1.0);
        self.domestication = (self.domestication
            + tuning::BEEFALO_DOMESTICATION_BRUSHED_DOMESTICATION)
            .clamp(0.0, 1.0);
        self.update_tendency();
    }

    /// Shave wool while asleep; returns number of beefalo wool tufts dropped.
    pub fn shave(&mut self) -> Result<u32, &'static str> {
        if !self.sleeping {
            return Err("beefalo must be asleep to shave");
        }
        if self.shaved || self.hair_growth < 1.0 {
            return Err("beefalo has no wool to shave");
        }
        self.shaved = true;
        self.hair_growth = 0.0;
        self.obedience =
            (self.obedience + tuning::BEEFALO_DOMESTICATION_SHAVED_OBEDIENCE).clamp(0.0, 1.0);
        self.drop_saddle_if_unobedient();
        Ok(tuning::BEEFALO_BEARD_BITS)
    }

    pub fn apply_saddle(&mut self, kind: SaddleKind) -> Result<(), &'static str> {
        if self.obedience < tuning::BEEFALO_SADDLEABLE_OBEDIENCE {
            return Err("obedience too low to saddle");
        }
        self.saddle = Some(kind);
        self.saddle_uses = kind.max_uses();
        Ok(())
    }

    pub fn mount(&mut self) -> Result<(), &'static str> {
        if self.saddle.is_none() {
            return Err("cannot mount unsaddled beefalo");
        }
        if self.obedience < tuning::BEEFALO_MIN_BUCK_OBEDIENCE {
            self.buck_timer = 1.0;
            return Err("obedience too low; beefalo refuses rider");
        }
        self.mounted = true;
        self.buck_timer = tuning::BEEFALO_MIN_BUCK_TIME
            + (tuning::BEEFALO_MAX_BUCK_TIME - tuning::BEEFALO_MIN_BUCK_TIME)
                * self.domestication;
        Ok(())
    }

    pub fn dismount(&mut self) {
        self.mounted = false;
        self.buck_timer = 0.0;
    }

    /// When mounted, the beefalo absorbs 100% of incoming combat damage and shifts `Orny`.
    pub fn absorb_rider_damage(&mut self, raw_damage: f64) -> (f64, f64) {
        if !self.mounted {
            return (0.0, raw_damage);
        }
        let applied = raw_damage.max(0.0);
        self.health = (self.health - applied).max(0.0);
        self.orny_score += 0.004;
        self.update_tendency();
        if self.health <= 0.0 {
            self.dismount();
        }
        (applied, 0.0)
    }

    pub fn drop_saddle_if_unobedient(&mut self) -> Option<SaddleKind> {
        if self.saddle.is_some() && self.obedience < tuning::BEEFALO_KEEP_SADDLE_OBEDIENCE {
            self.mounted = false;
            self.saddle_uses = 0;
            return self.saddle.take();
        }
        None
    }

    pub fn set_migration_target(&mut self, target: (f32, f32)) {
        self.migration_target = target;
    }

    /// Advance beefalo simulation by `dt` seconds.
    pub fn tick(
        &mut self,
        dt: f64,
        season: SeasonKind,
        phase: DayPhase,
        player_pos: (f32, f32),
        wearing_beefalo_hat: bool,
    ) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let mut bucked_off = false;
        self.in_heat = season == SeasonKind::Spring;
        self.sleeping = phase == DayPhase::Night && !self.mounted && !self.aggro;

        // Hair regrowth over 3 days.
        if self.shaved {
            let growth_rate = 1.0 / (tuning::BEEFALO_HAIR_GROWTH_DAYS * tuning::TOTAL_DAY_TIME);
            self.hair_growth = (self.hair_growth + growth_rate * dt).min(1.0);
            if self.hair_growth >= 1.0 {
                self.shaved = false;
            }
        }

        // Hunger drain & domestication update.
        self.hunger = (self.hunger - tuning::BEEFALO_HUNGER_RATE * dt).max(0.0);
        if self.hunger > 0.0 {
            self.domestication = (self.domestication
                + tuning::BEEFALO_DOMESTICATION_GAIN_DOMESTICATION * dt)
                .clamp(0.0, 1.0);
        } else {
            self.domestication = (self.domestication
                + tuning::BEEFALO_DOMESTICATION_LOSE_DOMESTICATION * dt)
                .clamp(0.0, 1.0);
        }

        // Mounted riding progression & buck check.
        if self.mounted {
            self.rider_score += 0.0004166666666666667 * dt;
            self.buck_timer -= dt;
            if self.obedience < tuning::BEEFALO_MIN_BUCK_OBEDIENCE || self.buck_timer <= 0.0 {
                self.dismount();
                bucked_off = true;
            }
            self.update_tendency();
        } else {
            // Herd migration step.
            let dx = self.migration_target.0 - self.pos.0;
            let dz = self.migration_target.1 - self.pos.1;
            let dist = (dx * dx + dz * dz).sqrt();
            if dist > 0.1 {
                let step = (tuning::BEEFALO_WALK_SPEED * dt) as f32;
                let ratio = (step / dist).min(1.0);
                self.pos.0 += dx * ratio;
                self.pos.1 += dz * ratio;
            }
        }

        // Mating season aggro unless wearing Beefalo Hat (or mounted).
        let target_r2 = (tuning::BEEFALO_TARGET_DIST as f32).powi(2);
        self.aggro = self.in_heat
            && !wearing_beefalo_hat
            && !self.mounted
            && dist_sq(self.pos, player_pos) <= target_r2;

        self.drop_saddle_if_unobedient();
        bucked_off
    }
}

// ============================================================================
// 2. Pig King Gold Trading
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PigKingState {
    pub pos: (f32, f32),
    pub total_gold_paid: u32,
    pub total_trades: u32,
}

impl PigKingState {
    pub fn new(pos: (f32, f32)) -> Self {
        Self {
            pos,
            total_gold_paid: 0,
            total_trades: 0,
        }
    }

    /// Gold payout table for meats (`1` gold) and trinkets (`2..=8` gold).
    pub fn gold_value(item: &str) -> u32 {
        match item.trim() {
            // Rejected monster meats & invalid items
            "monstermeat" | "cookedmonstermeat" | "monstermeat_dried" => 0,
            // Accepted meats & eggs -> 1 gold nugget
            "meat" | "cookedmeat" | "meat_dried" | "smallmeat" | "cookedsmallmeat"
            | "smallmeat_dried" | "drumstick" | "drumstick_cooked" | "froglegs"
            | "froglegs_cooked" | "fish" | "fish_cooked" | "eel" | "eel_cooked" | "bird_egg"
            | "bird_egg_cooked" | "tallbirdegg" | "tallbirdegg_cooked" => 1,
            // Classic DST trinkets (2..=8 gold)
            "trinket_1" => 4,  // Melty Marbles
            "trinket_2" => 4,  // Fake Kazoo
            "trinket_3" => 3,  // Gord's Knot
            "trinket_4" => 4,  // Gnome
            "trinket_5" => 4,  // Tiny Rocketship
            "trinket_6" => 5,  // Frazzled Wires
            "trinket_7" => 3,  // Ball and Cup
            "trinket_8" => 2,  // Hardened Rubber Bung
            "trinket_9" => 7,  // Mismatched Buttons
            "trinket_10" => 2, // Second-hand Dentures
            "trinket_11" => 7, // Lying Robot
            "trinket_12" => 8, // Dessicated Tentacle
            _ => 0,
        }
    }

    /// Attempt to trade an item; only active during `DayPhase::Day`.
    pub fn trade(&mut self, item: &str, phase: DayPhase) -> Result<u32, &'static str> {
        if phase != DayPhase::Day {
            return Err("pig king only trades during daytime");
        }
        let gold = Self::gold_value(item);
        if gold == 0 {
            return Err("item rejected by pig king");
        }
        self.total_gold_paid += gold;
        self.total_trades += 1;
        Ok(gold)
    }
}

// ============================================================================
// 3. Walrus Camp (Winter-only MacTusk, WeeTusk, 2 Ice Hounds)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MacTuskAiMode {
    Patrol,
    KitingBlowdart,
    Retreating,
    Dead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalrusCampState {
    pub pos: (f32, f32),
    pub active: bool,
    pub mactusk_hp: f64,
    pub mactusk_pos: (f32, f32),
    pub mactusk_ai: MacTuskAiMode,
    pub weetusk_hp: f64,
    pub ice_hounds_hp: [f64; 2],
    /// Respawn timer in seconds (`2.5` days = `1200.0`s).
    pub respawn_timer: f64,
}

impl WalrusCampState {
    pub fn new(pos: (f32, f32)) -> Self {
        Self {
            pos,
            active: false,
            mactusk_hp: 0.0,
            mactusk_pos: pos,
            mactusk_ai: MacTuskAiMode::Dead,
            weetusk_hp: 0.0,
            ice_hounds_hp: [0.0, 0.0],
            respawn_timer: 0.0,
        }
    }

    pub fn spawn_party(&mut self) {
        self.active = true;
        self.mactusk_hp = tuning::WALRUS_HEALTH;
        self.mactusk_pos = self.pos;
        self.mactusk_ai = MacTuskAiMode::Patrol;
        self.weetusk_hp = tuning::LITTLE_WALRUS_HEALTH;
        self.ice_hounds_hp = [tuning::ICEHOUND_HEALTH, tuning::ICEHOUND_HEALTH];
        self.respawn_timer = 0.0;
    }

    pub fn despawn_party(&mut self) {
        self.active = false;
        self.mactusk_hp = 0.0;
        self.mactusk_ai = MacTuskAiMode::Dead;
        self.weetusk_hp = 0.0;
        self.ice_hounds_hp = [0.0, 0.0];
    }

    pub fn tick(&mut self, dt: f64, season: SeasonKind, player_pos: (f32, f32)) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if season != SeasonKind::Winter {
            if self.active {
                self.despawn_party();
            }
            self.respawn_timer = 0.0;
            return;
        }

        if !self.active {
            if self.respawn_timer > 0.0 {
                self.respawn_timer = (self.respawn_timer - dt).max(0.0);
            }
            if self.respawn_timer == 0.0 {
                self.spawn_party();
            } else {
                return;
            }
        }

        if self.mactusk_hp > 0.0 {
            let d = dist_sq(self.mactusk_pos, player_pos).sqrt() as f64;
            if d < tuning::WALRUS_ATTACK_DIST * 0.6 {
                self.mactusk_ai = MacTuskAiMode::Retreating;
            } else if d <= tuning::WALRUS_DART_RANGE {
                self.mactusk_ai = MacTuskAiMode::KitingBlowdart;
            } else {
                self.mactusk_ai = MacTuskAiMode::Patrol;
            }
        } else {
            self.mactusk_ai = MacTuskAiMode::Dead;
            self.active = false;
            self.respawn_timer = tuning::WALRUS_REGEN_PERIOD;
        }
    }

    /// Defeat MacTusk and return deterministic DST loot drops.
    pub fn damage_mactusk(&mut self, dmg: f64, rng_seed: u64) -> Vec<&'static str> {
        if self.mactusk_hp <= 0.0 {
            return Vec::new();
        }
        self.mactusk_hp = (self.mactusk_hp - dmg.max(0.0)).max(0.0);
        if self.mactusk_hp > 0.0 {
            return Vec::new();
        }
        self.mactusk_ai = MacTuskAiMode::Dead;
        self.active = false;
        self.respawn_timer = tuning::WALRUS_REGEN_PERIOD;

        let mut drops = vec!["blowdart_pipe", "meat"];
        let roll_hat = splitmix64(rng_seed ^ 0xA11CE) % 100;
        let roll_tusk = splitmix64(rng_seed ^ 0xB0B0) % 100;
        if roll_hat < 25 {
            drops.push("walrushat"); // Tam o' Shanter
        }
        if roll_tusk < 50 {
            drops.push("walrus_tusk"); // For Walking Cane
        }
        drops
    }
}

// ============================================================================
// 4. Beehive / Killer Bee Hive / Beebox Ecosystem
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HiveKind {
    Beehive,
    KillerBeeHive,
    Beebox,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeeStructure {
    pub id: u32,
    pub kind: HiveKind,
    pub pos: (f32, f32),
    pub bees_inside: u32,
    pub honey_stage: u8,
    pub honey_progress: f64,
    pub nearby_flowers: u32,
    pub spring_aggro: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BeeEcosystem {
    pub hives: Vec<BeeStructure>,
}

impl BeeEcosystem {
    pub fn add_hive(&mut self, id: u32, kind: HiveKind, pos: (f32, f32), nearby_flowers: u32) {
        self.hives.push(BeeStructure {
            id,
            kind,
            pos,
            bees_inside: tuning::BEEBOX_BEES,
            honey_stage: 0,
            honey_progress: 0.0,
            nearby_flowers,
            spring_aggro: false,
        });
    }

    pub fn tick(&mut self, dt: f64, season: SeasonKind, phase: DayPhase) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        for hive in &mut self.hives {
            hive.spring_aggro = season == SeasonKind::Spring || hive.kind == HiveKind::KillerBeeHive;
            if hive.kind == HiveKind::Beebox
                && season != SeasonKind::Winter
                && phase == DayPhase::Day
                && hive.honey_stage < tuning::BEEBOX_MAX_HONEY
            {
                let flower_scale = 1.0 + (hive.nearby_flowers.min(12) as f64) * 0.25;
                hive.honey_progress += dt * flower_scale;
                while hive.honey_progress >= tuning::BEEBOX_HONEY_TIME
                    && hive.honey_stage < tuning::BEEBOX_MAX_HONEY
                {
                    hive.honey_progress -= tuning::BEEBOX_HONEY_TIME;
                    hive.honey_stage += 1;
                }
            }
        }
    }

    /// Harvest a Beebox; returns `(honey_yield, defender_bees_released)`.
    pub fn harvest_beebox(
        &mut self,
        id: u32,
        season: SeasonKind,
    ) -> Result<(u8, u32), &'static str> {
        let hive = self
            .hives
            .iter_mut()
            .find(|h| h.id == id && h.kind == HiveKind::Beebox)
            .ok_or("beebox not found")?;
        let honey = hive.honey_stage;
        hive.honey_stage = 0;
        hive.honey_progress = 0.0;
        let defenders = if season == SeasonKind::Winter {
            0
        } else {
            hive.bees_inside
        };
        Ok((honey, defenders))
    }
}

// ============================================================================
// 5. Tallbird Nest & Fire-Proximity Incubation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TallbirdLifeStage {
    Egg,
    Smallbird,
    Teenbird,
    Tallbird,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TallbirdEcosystem {
    pub nest_pos: (f32, f32),
    pub parent_hp: f64,
    pub parent_aggro: bool,
    pub has_egg: bool,
    pub egg_regen_timer: f64,
    pub chick_stage: Option<TallbirdLifeStage>,
    pub stage_progress: f64,
}

impl TallbirdEcosystem {
    pub fn new(nest_pos: (f32, f32)) -> Self {
        Self {
            nest_pos,
            parent_hp: tuning::TALLBIRD_HEALTH,
            parent_aggro: false,
            has_egg: true,
            egg_regen_timer: 0.0,
            chick_stage: None,
            stage_progress: 0.0,
        }
    }

    pub fn steal_egg(&mut self) -> Result<(), &'static str> {
        if !self.has_egg {
            return Err("nest has no egg");
        }
        self.has_egg = false;
        self.parent_aggro = self.parent_hp > 0.0;
        self.egg_regen_timer = tuning::TALLBIRDNEST_REGEN_PERIOD;
        self.chick_stage = Some(TallbirdLifeStage::Egg);
        self.stage_progress = 0.0;
        Ok(())
    }

    pub fn tick(&mut self, dt: f64, player_pos: (f32, f32), near_fire: bool) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if !self.has_egg {
            self.egg_regen_timer = (self.egg_regen_timer - dt).max(0.0);
            if self.egg_regen_timer == 0.0 && self.parent_hp > 0.0 {
                self.has_egg = true;
            }
        }

        let d = dist_sq(self.nest_pos, player_pos).sqrt() as f64;
        if self.parent_hp > 0.0 && d <= tuning::TALLBIRD_TARGET_DIST {
            self.parent_aggro = true;
        } else if d > tuning::TALLBIRD_DEFEND_DIST && self.has_egg {
            self.parent_aggro = false;
        }

        // Fire-proximity incubation & growth progression.
        if let Some(stage) = self.chick_stage {
            match stage {
                TallbirdLifeStage::Egg => {
                    if near_fire {
                        self.stage_progress += dt;
                        if self.stage_progress >= tuning::SMALLBIRD_HATCH_TIME {
                            self.chick_stage = Some(TallbirdLifeStage::Smallbird);
                            self.stage_progress = 0.0;
                        }
                    }
                }
                TallbirdLifeStage::Smallbird => {
                    self.stage_progress += dt;
                    if self.stage_progress >= tuning::SMALLBIRD_GROW_TIME {
                        self.chick_stage = Some(TallbirdLifeStage::Teenbird);
                        self.stage_progress = 0.0;
                    }
                }
                TallbirdLifeStage::Teenbird => {
                    self.stage_progress += dt;
                    if self.stage_progress >= tuning::TEENBIRD_GROW_TIME {
                        self.chick_stage = Some(TallbirdLifeStage::Tallbird);
                        self.stage_progress = 0.0;
                    }
                }
                TallbirdLifeStage::Tallbird => {}
            }
        }
    }
}

// ============================================================================
// 6. Pond & Fishing State Machine
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FishingPhase {
    Idle,
    Cast,
    Biting,
    Reeling,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PondState {
    pub id: u32,
    pub pos: (f32, f32),
    pub is_cave: bool,
    pub frogs_out: u32,
    pub mosquitoes_out: u32,
    pub fishing_phase: FishingPhase,
    pub phase_timer: f64,
    pub fish_caught: u32,
}

impl PondState {
    pub fn new(id: u32, pos: (f32, f32), is_cave: bool) -> Self {
        Self {
            id,
            pos,
            is_cave,
            frogs_out: 0,
            mosquitoes_out: 0,
            fishing_phase: FishingPhase::Idle,
            phase_timer: 0.0,
            fish_caught: 0,
        }
    }

    pub fn cast_rod(&mut self, rng_seed: u64) -> Result<(), &'static str> {
        if self.fishing_phase != FishingPhase::Idle {
            return Err("fishing rod already cast");
        }
        self.fishing_phase = FishingPhase::Cast;
        self.phase_timer = 2.0 + (splitmix64(rng_seed ^ (self.id as u64)) % 4) as f64;
        Ok(())
    }

    pub fn reel(&mut self) -> Result<&'static str, &'static str> {
        if self.fishing_phase != FishingPhase::Biting && self.fishing_phase != FishingPhase::Reeling
        {
            self.fishing_phase = FishingPhase::Idle;
            self.phase_timer = 0.0;
            return Err("no fish biting");
        }
        self.fishing_phase = FishingPhase::Idle;
        self.phase_timer = 0.0;
        self.fish_caught += 1;
        Ok(if self.is_cave { "eel" } else { "fish" })
    }

    pub fn tick(&mut self, dt: f64, season: SeasonKind, phase: DayPhase) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if self.is_cave || season == SeasonKind::Winter {
            self.frogs_out = 0;
            self.mosquitoes_out = 0;
        } else if phase == DayPhase::Day {
            self.frogs_out = tuning::POND_FROGS;
            self.mosquitoes_out = 0;
        } else {
            self.frogs_out = 0;
            self.mosquitoes_out = tuning::POND_FROGS;
        }

        match self.fishing_phase {
            FishingPhase::Cast => {
                self.phase_timer -= dt;
                if self.phase_timer <= 0.0 {
                    self.fishing_phase = FishingPhase::Biting;
                    self.phase_timer = 3.0;
                }
            }
            FishingPhase::Biting => {
                self.phase_timer -= dt;
                if self.phase_timer <= 0.0 {
                    self.fishing_phase = FishingPhase::Idle;
                    self.phase_timer = 0.0;
                }
            }
            FishingPhase::Idle | FishingPhase::Reeling => {}
        }
    }
}

// ============================================================================
// 7. Clockworks (Knight, Bishop, Rook)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClockworkKind {
    Knight,
    Bishop,
    Rook,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockworkMob {
    pub id: u32,
    pub kind: ClockworkKind,
    pub pos: (f32, f32),
    pub health: f64,
    pub charging: bool,
    pub attack_cooldown: f64,
    pub structures_smashed: u32,
}

impl ClockworkMob {
    pub fn new(id: u32, kind: ClockworkKind, pos: (f32, f32)) -> Self {
        let health = match kind {
            ClockworkKind::Knight => tuning::KNIGHT_HEALTH,
            ClockworkKind::Bishop => tuning::BISHOP_HEALTH,
            ClockworkKind::Rook => tuning::ROOK_HEALTH,
        };
        Self {
            id,
            kind,
            pos,
            health,
            charging: false,
            attack_cooldown: 0.0,
            structures_smashed: 0,
        }
    }

    pub fn attack_damage_vs_player(&self) -> f64 {
        match self.kind {
            ClockworkKind::Knight => tuning::KNIGHT_DAMAGE,
            ClockworkKind::Bishop => tuning::BISHOP_DAMAGE,
            ClockworkKind::Rook => tuning::ROOK_DAMAGE * tuning::ROOK_DAMAGE_PLAYER_PERCENT,
        }
    }

    pub fn trigger_attack(&mut self, smashing_structure: bool) -> &'static str {
        match self.kind {
            ClockworkKind::Knight => {
                self.attack_cooldown = tuning::KNIGHT_ATTACK_PERIOD;
                "lunge"
            }
            ClockworkKind::Bishop => {
                self.attack_cooldown = tuning::BISHOP_ATTACK_PERIOD;
                "purple_bolt"
            }
            ClockworkKind::Rook => {
                self.charging = true;
                self.attack_cooldown = 2.0;
                if smashing_structure {
                    self.structures_smashed += 1;
                }
                "ram_charge"
            }
        }
    }

    /// Damage mob and return guaranteed `gears` loot on defeat.
    pub fn take_damage(&mut self, dmg: f64) -> Vec<&'static str> {
        if self.health <= 0.0 {
            return Vec::new();
        }
        self.health = (self.health - dmg.max(0.0)).max(0.0);
        if self.health > 0.0 {
            return Vec::new();
        }
        let mut loot = vec!["gears", "gears"];
        if self.kind == ClockworkKind::Bishop {
            loot.push("purplegem");
        }
        loot
    }
}

// ============================================================================
// 8. Cave Bunnyman Village & Rock Lobster
// ============================================================================

/// Check whether an inventory/backpack prefab triggers Bunnyman meat aggro.
pub fn is_meat_item(item: &str) -> bool {
    matches!(
        item.trim(),
        "meat"
            | "cookedmeat"
            | "meat_dried"
            | "smallmeat"
            | "cookedsmallmeat"
            | "smallmeat_dried"
            | "monstermeat"
            | "cookedmonstermeat"
            | "monstermeat_dried"
            | "drumstick"
            | "drumstick_cooked"
            | "froglegs"
            | "froglegs_cooked"
            | "fish"
            | "fish_cooked"
            | "eel"
            | "eel_cooked"
            | "hambat"
            | "meatballs"
            | "bonestew"
            | "baconeggs"
            | "honeyham"
            | "honeynuggets"
            | "perogies"
            | "turkeydinner"
            | "batwing"
            | "batwing_cooked"
            | "trunk_summer"
            | "trunk_winter"
            | "trunk_cooked"
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BunnymanState {
    pub id: u32,
    pub pos: (f32, f32),
    pub health: f64,
    pub aggro: bool,
}

impl BunnymanState {
    pub fn new(id: u32, pos: (f32, f32)) -> Self {
        Self {
            id,
            pos,
            health: tuning::BUNNYMAN_HEALTH,
            aggro: false,
        }
    }

    pub fn scan_player_meat(&mut self, player_pos: (f32, f32), inventory_and_backpack: &[&str]) {
        let within = dist_sq(self.pos, player_pos) <= (tuning::BUNNYMAN_SEE_MEAT_DIST as f32).powi(2);
        self.aggro = within && inventory_and_backpack.iter().any(|item| is_meat_item(item));
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RockLobsterState {
    pub id: u32,
    pub pos: (f32, f32),
    pub health: f64,
    pub loyalty: f64,
    pub shell_hidden: bool,
    pub shell_timer: f64,
}

impl RockLobsterState {
    pub fn new(id: u32, pos: (f32, f32)) -> Self {
        Self {
            id,
            pos,
            health: tuning::ROCKY_HEALTH,
            loyalty: 0.0,
            shell_hidden: false,
            shell_timer: 0.0,
        }
    }

    pub fn is_mineral(item: &str) -> bool {
        matches!(
            item.trim(),
            "rocks"
                | "flint"
                | "nitre"
                | "goldnugget"
                | "marble"
                | "moonrocknugget"
                | "redgem"
                | "bluegem"
                | "purplegem"
                | "greengem"
                | "orangegem"
                | "yellowgem"
        )
    }

    pub fn feed_mineral(&mut self, item: &str) -> Result<f64, &'static str> {
        if !Self::is_mineral(item) {
            return Err("rock lobster only eats minerals");
        }
        let max_loyalty = tuning::ROCKY_LOYALTY + tuning::ROCKY_POLITENESS_LOYALTY_BONUS;
        self.loyalty = (self.loyalty + tuning::ROCKY_LOYALTY).min(max_loyalty);
        Ok(self.loyalty)
    }

    pub fn enter_shell(&mut self) {
        self.shell_hidden = true;
        self.shell_timer = tuning::ROCKY_SHIELD_TIME;
    }

    pub fn take_damage(&mut self, raw_dmg: f64) -> f64 {
        let mult = if self.shell_hidden {
            1.0 - tuning::ROCKY_ABSORB // 95% reduction
        } else {
            1.0
        };
        let applied = raw_dmg.max(0.0) * mult;
        self.health = (self.health - applied).max(0.0);
        applied
    }

    pub fn tick(&mut self, dt: f64) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.loyalty = (self.loyalty - dt).max(0.0);
        if self.shell_hidden {
            self.shell_timer = (self.shell_timer - dt).max(0.0);
            self.health = (self.health
                + (tuning::ROCKY_REGEN_AMOUNT / tuning::ROCKY_REGEN_PERIOD) * dt)
                .min(tuning::ROCKY_HEALTH);
            if self.shell_timer == 0.0 {
                self.shell_hidden = false;
            }
        }
    }
}

// ============================================================================
// Unified EcosystemWorld + Deterministic 128-bit Digest
// ============================================================================

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EcosystemWorld {
    pub beefalo_herd: Vec<BeefaloState>,
    pub pig_king: Option<PigKingState>,
    pub walrus_camps: Vec<WalrusCampState>,
    pub bees: BeeEcosystem,
    pub tallbirds: Vec<TallbirdEcosystem>,
    pub ponds: Vec<PondState>,
    pub clockworks: Vec<ClockworkMob>,
    pub bunnymen: Vec<BunnymanState>,
    pub rock_lobsters: Vec<RockLobsterState>,
}

impl EcosystemWorld {
    pub fn step(
        &mut self,
        dt: f64,
        season: SeasonKind,
        phase: DayPhase,
        player_pos: (f32, f32),
        wearing_beefalo_hat: bool,
        near_fire: bool,
        player_items: &[&str],
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        for b in &mut self.beefalo_herd {
            b.tick(dt, season, phase, player_pos, wearing_beefalo_hat);
        }
        for wc in &mut self.walrus_camps {
            wc.tick(dt, season, player_pos);
        }
        self.bees.tick(dt, season, phase);
        for tb in &mut self.tallbirds {
            tb.tick(dt, player_pos, near_fire);
        }
        for pond in &mut self.ponds {
            pond.tick(dt, season, phase);
        }
        for bm in &mut self.bunnymen {
            bm.scan_player_meat(player_pos, player_items);
        }
        for rl in &mut self.rock_lobsters {
            rl.tick(dt);
        }
    }

    /// Compute a canonical 128-bit deterministic digest of the ecosystem state.
    pub fn state_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_u32(self.beefalo_herd.len() as u32);
        for b in &self.beefalo_herd {
            h.write_u32(b.id);
            h.write_f32(b.pos.0);
            h.write_f32(b.pos.1);
            h.write_f64(b.health);
            h.write_f64(b.hunger);
            h.write_f64(b.obedience);
            h.write_f64(b.domestication);
            h.write_u8(b.tendency as u8);
            h.write_u8(b.saddle.map_or(255, |s| s as u8));
            h.write_u8(u8::from(b.mounted));
            h.write_u8(u8::from(b.shaved));
            h.write_u8(u8::from(b.in_heat));
        }
        if let Some(pk) = &self.pig_king {
            h.write_u8(1);
            h.write_u32(pk.total_gold_paid);
            h.write_u32(pk.total_trades);
        } else {
            h.write_u8(0);
        }
        h.write_u32(self.walrus_camps.len() as u32);
        for wc in &self.walrus_camps {
            h.write_u8(u8::from(wc.active));
            h.write_f64(wc.mactusk_hp);
            h.write_f64(wc.respawn_timer);
        }
        h.write_u32(self.bees.hives.len() as u32);
        for hive in &self.bees.hives {
            h.write_u32(hive.id);
            h.write_u8(hive.honey_stage);
            h.write_u8(u8::from(hive.spring_aggro));
        }
        h.write_u32(self.tallbirds.len() as u32);
        for tb in &self.tallbirds {
            h.write_u8(u8::from(tb.has_egg));
            h.write_u8(u8::from(tb.parent_aggro));
            h.write_u8(tb.chick_stage.map_or(255, |s| s as u8));
        }
        h.write_u32(self.ponds.len() as u32);
        for p in &self.ponds {
            h.write_u32(p.id);
            h.write_u8(u8::from(p.is_cave));
            h.write_u32(p.fish_caught);
            h.write_u8(p.fishing_phase as u8);
        }
        h.write_u32(self.clockworks.len() as u32);
        for cw in &self.clockworks {
            h.write_u32(cw.id);
            h.write_u8(cw.kind as u8);
            h.write_f64(cw.health);
            h.write_u32(cw.structures_smashed);
        }
        h.write_u32(self.bunnymen.len() as u32);
        for bm in &self.bunnymen {
            h.write_u32(bm.id);
            h.write_u8(u8::from(bm.aggro));
        }
        h.write_u32(self.rock_lobsters.len() as u32);
        for rl in &self.rock_lobsters {
            h.write_u32(rl.id);
            h.write_f64(rl.health);
            h.write_f64(rl.loyalty);
            h.write_u8(u8::from(rl.shell_hidden));
        }
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beefalo_domestication_shave_heat_and_riding() {
        let mut b = BeefaloState::new(1, (0.0, 0.0));
        // Spring heat aggro respects Beefalo Hat.
        b.tick(1.0, SeasonKind::Spring, DayPhase::Day, (2.0, 0.0), false);
        assert!(b.in_heat && b.aggro);
        b.tick(1.0, SeasonKind::Spring, DayPhase::Day, (2.0, 0.0), true);
        assert!(!b.aggro);

        // Shave requires sleeping.
        assert!(b.shave().is_err());
        b.sleeping = true;
        assert_eq!(b.shave().unwrap(), 3);
        assert!(b.shaved);

        // Feed -> brush -> saddle -> mount -> absorb rider damage.
        for _ in 0..6 {
            b.feed(25.0, false);
        }
        b.brush();
        assert!(b.obedience >= 0.5);
        b.apply_saddle(SaddleKind::War).unwrap();
        assert_eq!(b.effective_speed_mult(), tuning::SADDLE_WAR_SPEEDMULT);
        b.mount().unwrap();
        let (bdmg, rdmg) = b.absorb_rider_damage(50.0);
        assert_eq!(bdmg, 50.0);
        assert_eq!(rdmg, 0.0);
        assert!(b.orny_score > 0.0);
    }

    #[test]
    fn pig_king_daytime_gold_trading() {
        let mut pk = PigKingState::new((10.0, 10.0));
        assert!(pk.trade("meat", DayPhase::Dusk).is_err());
        assert!(pk.trade("monstermeat", DayPhase::Day).is_err());
        assert_eq!(pk.trade("meat", DayPhase::Day).unwrap(), 1);
        assert_eq!(pk.trade("trinket_12", DayPhase::Day).unwrap(), 8);
        assert_eq!(pk.trade("trinket_8", DayPhase::Day).unwrap(), 2);
        assert_eq!(pk.total_gold_paid, 11);
        assert_eq!(pk.total_trades, 3);
    }

    #[test]
    fn walrus_camp_winter_party_and_respawn() {
        let mut wc = WalrusCampState::new((50.0, 50.0));
        wc.tick(10.0, SeasonKind::Autumn, (0.0, 0.0));
        assert!(!wc.active);

        wc.tick(1.0, SeasonKind::Winter, (68.0, 50.0));
        assert!(wc.active);
        assert_eq!(wc.mactusk_ai, MacTuskAiMode::KitingBlowdart);
        assert_eq!(wc.ice_hounds_hp, [100.0, 100.0]);

        let loot = wc.damage_mactusk(999.0, 42);
        assert!(loot.contains(&"blowdart_pipe"));
        assert!(!wc.active);
        assert_eq!(wc.respawn_timer, tuning::WALRUS_REGEN_PERIOD);
        wc.tick(1200.0, SeasonKind::Winter, (0.0, 0.0));
        assert!(wc.active);
    }

    #[test]
    fn beebox_honey_and_spring_aggro() {
        let mut bees = BeeEcosystem::default();
        bees.add_hive(1, HiveKind::Beebox, (0.0, 0.0), 8);
        bees.add_hive(2, HiveKind::Beehive, (5.0, 0.0), 0);
        bees.tick(600.0, SeasonKind::Spring, DayPhase::Day);
        assert!(bees.hives[0].spring_aggro);
        assert!(bees.hives[1].spring_aggro);
        assert_eq!(bees.hives[0].honey_stage, 6);
        let (honey, defenders) = bees.harvest_beebox(1, SeasonKind::Spring).unwrap();
        assert_eq!(honey, 6);
        assert_eq!(defenders, 4);
    }

    #[test]
    fn tallbird_steal_and_fire_incubation() {
        let mut tb = TallbirdEcosystem::new((0.0, 0.0));
        tb.steal_egg().unwrap();
        assert!(tb.parent_aggro);
        tb.tick(1440.0, (50.0, 0.0), true);
        assert_eq!(tb.chick_stage, Some(TallbirdLifeStage::Smallbird));
        tb.tick(4800.0, (50.0, 0.0), false);
        assert_eq!(tb.chick_stage, Some(TallbirdLifeStage::Teenbird));
        tb.tick(8640.0, (50.0, 0.0), false);
        assert_eq!(tb.chick_stage, Some(TallbirdLifeStage::Tallbird));
    }

    #[test]
    fn pond_fishing_surface_and_cave() {
        let mut surface = PondState::new(1, (0.0, 0.0), false);
        surface.tick(1.0, SeasonKind::Autumn, DayPhase::Day);
        assert_eq!(surface.frogs_out, 4);
        surface.tick(1.0, SeasonKind::Autumn, DayPhase::Dusk);
        assert_eq!(surface.mosquitoes_out, 4);
        surface.cast_rod(1).unwrap();
        surface.tick(10.0, SeasonKind::Autumn, DayPhase::Day);
        assert_eq!(surface.fishing_phase, FishingPhase::Biting);
        assert_eq!(surface.reel().unwrap(), "fish");

        let mut cave = PondState::new(2, (0.0, 0.0), true);
        cave.cast_rod(2).unwrap();
        cave.tick(10.0, SeasonKind::Autumn, DayPhase::Night);
        assert_eq!(cave.reel().unwrap(), "eel");
    }

    #[test]
    fn clockworks_bunnyman_and_rock_lobster() {
        let mut rook = ClockworkMob::new(1, ClockworkKind::Rook, (0.0, 0.0));
        assert_eq!(rook.trigger_attack(true), "ram_charge");
        assert_eq!(rook.structures_smashed, 1);
        assert_eq!(rook.attack_damage_vs_player(), 45.0);
        assert!(rook.take_damage(1000.0).contains(&"gears"));

        let bishop = ClockworkMob::new(2, ClockworkKind::Bishop, (0.0, 0.0));
        assert_eq!(bishop.attack_damage_vs_player(), 40.0);

        let mut bunny = BunnymanState::new(1, (0.0, 0.0));
        bunny.scan_player_meat((2.0, 0.0), &["carrot", "twigs"]);
        assert!(!bunny.aggro);
        bunny.scan_player_meat((2.0, 0.0), &["meatballs"]);
        assert!(bunny.aggro);

        let mut rocky = RockLobsterState::new(1, (0.0, 0.0));
        assert!(rocky.feed_mineral("flint").unwrap() >= 180.0);
        rocky.enter_shell();
        assert!((rocky.take_damage(100.0) - 5.0).abs() < 1e-6);
    }

    #[test]
    fn ecosystem_serde_and_digest_determinism() {
        let mut w = EcosystemWorld::default();
        w.beefalo_herd.push(BeefaloState::new(1, (1.0, 2.0)));
        w.pig_king = Some(PigKingState::new((5.0, 5.0)));
        w.walrus_camps.push(WalrusCampState::new((10.0, 10.0)));
        w.bees.add_hive(1, HiveKind::Beebox, (2.0, 2.0), 4);
        w.tallbirds.push(TallbirdEcosystem::new((3.0, 3.0)));
        w.ponds.push(PondState::new(1, (4.0, 4.0), false));
        w.clockworks
            .push(ClockworkMob::new(1, ClockworkKind::Knight, (6.0, 6.0)));
        w.bunnymen.push(BunnymanState::new(1, (7.0, 7.0)));
        w.rock_lobsters.push(RockLobsterState::new(1, (8.0, 8.0)));

        w.step(
            5.0,
            SeasonKind::Winter,
            DayPhase::Day,
            (1.0, 2.0),
            false,
            false,
            &["meat"],
        );
        fn assert_serde<T: Serialize + for<'de> Deserialize<'de>>() {}
        assert_serde::<EcosystemWorld>();
        let w2 = w.clone();
        assert_eq!(w.state_digest(), w2.state_digest());
        let mut w3 = w.clone();
        w3.pig_king.as_mut().unwrap().trade("meat", DayPhase::Day).unwrap();
        assert_ne!(w.state_digest(), w3.state_digest());
    }
}
