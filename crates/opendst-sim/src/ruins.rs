//! Caves Ancient Ruins simulation: Nightmare Cycle state machine, Nightmare Lights/Fissures,
//! shadow creature spawns, Splumonkey transformations, Ancient Statues, Clockworks, Ornate Chests,
//! Ancient Pseudoscience Station repair, all 14 official Ancient recipes, and Thulecite gear.

use crate::digest::{DigestHasher, WorldDigest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

// Oracle constants from `tuning_evaluated.json`.
pub const FISSURE_CALMTIME_MIN: f32 = 600.0;
pub const FISSURE_CALMTIME_MAX: f32 = 1200.0;
pub const FISSURE_WARNTIME_MIN: f32 = 20.0;
pub const FISSURE_WARNTIME_MAX: f32 = 30.0;
pub const FISSURE_NIGHTMARETIME_MIN: f32 = 160.0;
pub const FISSURE_NIGHTMARETIME_MAX: f32 = 260.0;
pub const FISSURE_DAWNTIME_MIN: f32 = 30.0;
pub const FISSURE_DAWNTIME_MAX: f32 = 45.0;

pub const CRAWLINGHORROR_HEALTH: f32 = 300.0;
pub const CRAWLINGHORROR_DAMAGE: f32 = 20.0;
pub const CRAWLINGHORROR_ATTACK_PERIOD: f32 = 2.5;
pub const CRAWLINGHORROR_SPEED: f32 = 3.0;

pub const TERRORBEAK_HEALTH: f32 = 400.0;
pub const TERRORBEAK_DAMAGE: f32 = 50.0;
pub const TERRORBEAK_ATTACK_PERIOD: f32 = 1.5;
pub const TERRORBEAK_SPEED: f32 = 7.0;
pub const TERRORBEAK_SPAWN_CHANCE: f32 = 0.5;

pub const NIGHTMAREFISSURE_MAXCHILDREN: usize = 1;
pub const NIGHTMARELIGHT_MAXCHILDREN: usize = 2;
pub const NIGHTMARE_RELEASE_TIME: f32 = 30.0;

pub const MONKEY_HEALTH: f32 = 125.0;
pub const MONKEY_MELEE_DAMAGE: f32 = 20.0;
pub const MONKEY_NIGHTMARE_CHASE_DIST: f32 = 40.0;

pub const STATUERUINS_SPAWN_NIGHTMARE_CHANCE: f32 = 0.3;
pub const ALTAR_REPAIR_THULECITE_COST: u8 = 6;
pub const REPAIR_THULECITE_HEALTH: f32 = 100.0;

pub const ARMORRUINS_DURABILITY: f32 = 1260.0;
pub const ARMORRUINS_ABSORPTION: f32 = 0.9;
pub const ARMORRUINS_SANITY_PER_MIN: f32 = 3.3;

pub const ARMOR_RUINSHAT_DURABILITY: f32 = 840.0;
pub const ARMOR_RUINSHAT_ABSORPTION: f32 = 0.9;
pub const ARMOR_RUINSHAT_COOLDOWN: f32 = 5.0;
pub const ARMOR_RUINSHAT_DURATION: f32 = 4.0;
pub const ARMOR_RUINSHAT_PROC_CHANCE: f32 = 0.33;
pub const ARMOR_RUINSHAT_DMG_AS_SANITY: f32 = 0.05;

pub const RUINS_BAT_DAMAGE: f32 = 59.5;
pub const RUINS_BAT_USES: u16 = 200;
pub const RUINS_BAT_SPEED_MULT: f32 = 1.1;
pub const SHADOW_TENTACLE_RUINS_BAT_CHANCE: f32 = 0.2;

pub const GREENAMULET_INGREDIENTMOD: f32 = 0.5;
pub const GREENAMULET_USES: u16 = 5;
pub const GREENSTAFF_USES: u16 = 5;
pub const ORANGEAMULET_USES: u16 = 225;
pub const ORANGEAMULET_RANGE: f32 = 4.0;
pub const ORANGEAMULET_ICD: f32 = 0.33;
pub const ORANGESTAFF_USES: u16 = 20;
pub const YELLOWAMULET_FUEL: f32 = 480.0;
pub const YELLOWSTAFF_USES: u16 = 20;
pub const YELLOWSTAFF_STAR_DURATION: f32 = 1680.0;
pub const MULTITOOL_AXE_PICKAXE_USES: u16 = 800;
pub const MULTITOOL_DAMAGE: f32 = 42.5;
pub const MULTITOOL_AXE_PICKAXE_EFFICIENCY: f32 = 1.333_333_4;

pub const EYETURRET_HEALTH: f32 = 1000.0;
pub const EYETURRET_DAMAGE: f32 = 65.0;
pub const EYETURRET_ATTACK_PERIOD: f32 = 3.0;
pub const EYETURRET_RANGE: f32 = 15.0;
pub const EYETURRET_REGEN: f32 = 12.0;

/// Deterministic xorshift64* PRNG for ruins simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuinsRng {
    state: u64,
}

impl RuinsRng {
    pub const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0xD1B5_4A32_D192_ED03 } else { seed },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next_f32()
    }
}

/// Official DST Nightmare Cycle phases (`Calm -> Warn -> Wild -> Dawn -> Calm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum NightmarePhase {
    Calm = 0,
    Warn = 1,
    Wild = 2,
    Dawn = 3,
}

impl NightmarePhase {
    pub const fn next(self) -> Self {
        match self {
            Self::Calm => Self::Warn,
            Self::Warn => Self::Wild,
            Self::Wild => Self::Dawn,
            Self::Dawn => Self::Calm,
        }
    }

    pub const fn duration_band_secs(self) -> (f32, f32) {
        match self {
            Self::Calm => (FISSURE_CALMTIME_MIN, FISSURE_CALMTIME_MAX),
            Self::Warn => (FISSURE_WARNTIME_MIN, FISSURE_WARNTIME_MAX),
            Self::Wild => (FISSURE_NIGHTMARETIME_MIN, FISSURE_NIGHTMARETIME_MAX),
            Self::Dawn => (FISSURE_DAWNTIME_MIN, FISSURE_DAWNTIME_MAX),
        }
    }

    /// Ambient red tint factor (`0.0` calm, `1.0` full nightmare wild).
    pub const fn ambient_red_tint(self) -> f32 {
        match self {
            Self::Calm => 0.0,
            Self::Warn => 0.35,
            Self::Wild => 1.0,
            Self::Dawn => 0.45,
        }
    }

    pub const fn emitters_active(self) -> bool {
        matches!(self, Self::Warn | Self::Wild)
    }

    pub const fn shadows_hostile_regardless_of_sanity(self) -> bool {
        matches!(self, Self::Wild)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NightmareCycle {
    pub phase: NightmarePhase,
    pub elapsed_secs: f32,
    pub phase_duration_secs: f32,
    pub cycle_count: u64,
}

impl NightmareCycle {
    pub fn new(rng: &mut RuinsRng) -> Self {
        let (min_d, max_d) = NightmarePhase::Calm.duration_band_secs();
        Self {
            phase: NightmarePhase::Calm,
            elapsed_secs: 0.0,
            phase_duration_secs: rng.range_f32(min_d, max_d),
            cycle_count: 0,
        }
    }

    pub fn force_phase(&mut self, phase: NightmarePhase, rng: &mut RuinsRng) {
        let (min_d, max_d) = phase.duration_band_secs();
        self.phase = phase;
        self.elapsed_secs = 0.0;
        self.phase_duration_secs = rng.range_f32(min_d, max_d);
    }

    pub fn time_remaining(&self) -> f32 {
        (self.phase_duration_secs - self.elapsed_secs).max(0.0)
    }

    pub fn step(&mut self, dt_secs: f32, rng: &mut RuinsRng) -> Vec<NightmarePhase> {
        let mut transitions = Vec::new();
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return transitions;
        }
        self.elapsed_secs += dt_secs;
        while self.elapsed_secs >= self.phase_duration_secs {
            self.elapsed_secs -= self.phase_duration_secs;
            let next = self.phase.next();
            if next == NightmarePhase::Calm {
                self.cycle_count += 1;
            }
            let (min_d, max_d) = next.duration_band_secs();
            self.phase = next;
            self.phase_duration_secs = rng.range_f32(min_d, max_d);
            transitions.push(next);
        }
        transitions
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ShadowCreatureKind {
    CrawlingHorror = 0,
    Terrorbeak = 1,
}

impl ShadowCreatureKind {
    pub const fn max_hp(self) -> f32 {
        match self {
            Self::CrawlingHorror => CRAWLINGHORROR_HEALTH,
            Self::Terrorbeak => TERRORBEAK_HEALTH,
        }
    }

    pub const fn damage(self) -> f32 {
        match self {
            Self::CrawlingHorror => CRAWLINGHORROR_DAMAGE,
            Self::Terrorbeak => TERRORBEAK_DAMAGE,
        }
    }

    pub const fn attack_period(self) -> f32 {
        match self {
            Self::CrawlingHorror => CRAWLINGHORROR_ATTACK_PERIOD,
            Self::Terrorbeak => TERRORBEAK_ATTACK_PERIOD,
        }
    }

    pub const fn speed(self) -> f32 {
        match self {
            Self::CrawlingHorror => CRAWLINGHORROR_SPEED,
            Self::Terrorbeak => TERRORBEAK_SPEED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowCreature {
    pub id: u64,
    pub kind: ShadowCreatureKind,
    pub hp: f32,
    pub max_hp: f32,
    pub damage: f32,
    pub x: f32,
    pub z: f32,
    pub source_id: u64,
    pub hostile: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum NightmareEmitterKind {
    Light = 0,
    Fissure = 1,
}

impl NightmareEmitterKind {
    pub const fn max_children(self) -> usize {
        match self {
            Self::Light => NIGHTMARELIGHT_MAXCHILDREN,
            Self::Fissure => NIGHTMAREFISSURE_MAXCHILDREN,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NightmareEmitter {
    pub id: u64,
    pub kind: NightmareEmitterKind,
    pub x: f32,
    pub z: f32,
    pub active: bool,
    pub light_radius: f32,
    pub spawned_ids: Vec<u64>,
    pub spawn_timer: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum RuinsGemKind {
    Red = 0,
    Blue = 1,
    Purple = 2,
    Orange = 3,
    Yellow = 4,
    Green = 5,
}

impl RuinsGemKind {
    pub const fn item_id(self) -> &'static str {
        match self {
            Self::Red => "redgem",
            Self::Blue => "bluegem",
            Self::Purple => "purplegem",
            Self::Orange => "orangegem",
            Self::Yellow => "yellowgem",
            Self::Green => "greengem",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AncientStatue {
    pub id: u64,
    pub x: f32,
    pub z: f32,
    pub work_remaining: f32,
    pub mined: bool,
    pub gem_drop: RuinsGemKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ClockworkKind {
    Knight = 0,
    Bishop = 1,
    Rook = 2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokenClockwork {
    pub id: u64,
    pub kind: ClockworkKind,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub broken: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplumonkeyPod {
    pub id: u64,
    pub x: f32,
    pub z: f32,
    pub monkey_count: u8,
    pub shadow_transformed: bool,
    pub destroyed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OrnateChestKind {
    Standard = 0,
    LargeMinotaur = 1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuinsLootDrop {
    pub item: String,
    pub amount: u32,
}

impl RuinsLootDrop {
    pub fn new(item: &str, amount: u32) -> Self {
        Self {
            item: item.to_string(),
            amount,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrnateChest {
    pub id: u64,
    pub kind: OrnateChestKind,
    pub x: f32,
    pub z: f32,
    pub opened: bool,
    pub loot: Vec<RuinsLootDrop>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum AncientTechTier {
    AncientTwo = 2,
    AncientFour = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AncientAltarState {
    Broken { thulecite_applied: u8 },
    Repaired,
}

impl AncientAltarState {
    pub const fn tier(self) -> AncientTechTier {
        match self {
            Self::Broken { .. } => AncientTechTier::AncientTwo,
            Self::Repaired => AncientTechTier::AncientFour,
        }
    }

    /// Apply Thulecite to repair the broken altar (`6` total required).
    /// Returns `(consumed, just_repaired)`.
    pub fn apply_thulecite(&mut self, available: u8) -> (u8, bool) {
        match self {
            Self::Repaired => (0, false),
            Self::Broken { thulecite_applied } => {
                let needed = ALTAR_REPAIR_THULECITE_COST.saturating_sub(*thulecite_applied);
                let take = available.min(needed);
                *thulecite_applied += take;
                if *thulecite_applied >= ALTAR_REPAIR_THULECITE_COST {
                    *self = Self::Repaired;
                    (take, true)
                } else {
                    (take, false)
                }
            }
        }
    }
}

/// All 14 official Ancient Pseudoscience recipes verified against `recipes_full.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum AncientRecipe {
    Thulecite = 0,
    WallRuinsItem = 1,
    NightmareTimepiece = 2,
    OrangeAmulet = 3,
    YellowAmulet = 4,
    GreenAmulet = 5,
    OrangeStaff = 6,
    YellowStaff = 7,
    GreenStaff = 8,
    MultitoolAxePickaxe = 9,
    RuinsHat = 10,
    ArmorRuins = 11,
    RuinsBat = 12,
    EyeTurretItem = 13,
}

impl AncientRecipe {
    pub const ALL: [Self; 14] = [
        Self::Thulecite,
        Self::WallRuinsItem,
        Self::NightmareTimepiece,
        Self::OrangeAmulet,
        Self::YellowAmulet,
        Self::GreenAmulet,
        Self::OrangeStaff,
        Self::YellowStaff,
        Self::GreenStaff,
        Self::MultitoolAxePickaxe,
        Self::RuinsHat,
        Self::ArmorRuins,
        Self::RuinsBat,
        Self::EyeTurretItem,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Thulecite => "thulecite",
            Self::WallRuinsItem => "wall_ruins_item",
            Self::NightmareTimepiece => "nightmare_timepiece",
            Self::OrangeAmulet => "orangeamulet",
            Self::YellowAmulet => "yellowamulet",
            Self::GreenAmulet => "greenamulet",
            Self::OrangeStaff => "orangestaff",
            Self::YellowStaff => "yellowstaff",
            Self::GreenStaff => "greenstaff",
            Self::MultitoolAxePickaxe => "multitool_axe_pickaxe",
            Self::RuinsHat => "ruinshat",
            Self::ArmorRuins => "armorruins",
            Self::RuinsBat => "ruins_bat",
            Self::EyeTurretItem => "eyeturret_item",
        }
    }

    pub const fn required_tier(self) -> AncientTechTier {
        match self {
            Self::Thulecite
            | Self::WallRuinsItem
            | Self::NightmareTimepiece
            | Self::YellowAmulet
            | Self::GreenAmulet
            | Self::YellowStaff
            | Self::GreenStaff => AncientTechTier::AncientTwo,
            Self::OrangeAmulet
            | Self::OrangeStaff
            | Self::MultitoolAxePickaxe
            | Self::RuinsHat
            | Self::ArmorRuins
            | Self::RuinsBat
            | Self::EyeTurretItem => AncientTechTier::AncientFour,
        }
    }

    pub const fn ingredients(self) -> &'static [(&'static str, u32)] {
        match self {
            Self::Thulecite => &[("thulecite_pieces", 6)],
            Self::WallRuinsItem => &[("thulecite", 1)],
            Self::NightmareTimepiece => &[("thulecite", 2), ("nightmarefuel", 2)],
            Self::OrangeAmulet => &[("thulecite", 2), ("nightmarefuel", 3), ("orangegem", 1)],
            Self::YellowAmulet => &[("thulecite", 2), ("nightmarefuel", 3), ("yellowgem", 1)],
            Self::GreenAmulet => &[("thulecite", 2), ("nightmarefuel", 3), ("greengem", 1)],
            Self::OrangeStaff => &[("nightmarefuel", 2), ("cane", 1), ("orangegem", 2)],
            Self::YellowStaff => &[("nightmarefuel", 4), ("livinglog", 2), ("yellowgem", 2)],
            Self::GreenStaff => &[("nightmarefuel", 4), ("livinglog", 2), ("greengem", 2)],
            Self::MultitoolAxePickaxe => &[("goldenaxe", 1), ("goldenpickaxe", 1), ("thulecite", 2)],
            Self::RuinsHat => &[("thulecite", 4), ("nightmarefuel", 4)],
            Self::ArmorRuins => &[("thulecite", 6), ("nightmarefuel", 4)],
            Self::RuinsBat => &[("livinglog", 3), ("thulecite", 4), ("nightmarefuel", 4)],
            Self::EyeTurretItem => &[("deerclops_eyeball", 1), ("minotaurhorn", 1), ("thulecite", 5)],
        }
    }

    /// Computes ingredient counts, applying Construction Amulet 50% discount (`ceil(amt * 0.5).max(1)`).
    pub fn effective_ingredients(self, has_green_amulet: bool) -> Vec<(&'static str, u32)> {
        self.ingredients()
            .iter()
            .map(|&(name, amt)| {
                let effective = if has_green_amulet {
                    ((amt as f32) * GREENAMULET_INGREDIENTMOD).ceil().max(1.0) as u32
                } else {
                    amt
                };
                (name, effective)
            })
            .collect()
    }

    /// Full ingredient refund when dismantled with a Deconstruction Staff.
    pub fn deconstruct_refund(self) -> Vec<(&'static str, u32)> {
        self.ingredients().to_vec()
    }
}

/// Thulecite Crown (`ruinshat`) state: 90% armor + 33% chance for 4s invulnerability forcefield on 5s cooldown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ThuleciteCrownState {
    pub durability: f32,
    pub shield_active: bool,
    pub shield_timer: f32,
    pub cooldown_timer: f32,
}

impl Default for ThuleciteCrownState {
    fn default() -> Self {
        Self::new()
    }
}

impl ThuleciteCrownState {
    pub const fn new() -> Self {
        Self {
            durability: ARMOR_RUINSHAT_DURABILITY,
            shield_active: false,
            shield_timer: 0.0,
            cooldown_timer: 0.0,
        }
    }

    pub fn step(&mut self, dt_secs: f32) {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return;
        }
        if self.shield_active {
            self.shield_timer -= dt_secs;
            if self.shield_timer <= 0.0 {
                self.shield_active = false;
                self.shield_timer = 0.0;
                self.cooldown_timer = ARMOR_RUINSHAT_COOLDOWN;
            }
        } else if self.cooldown_timer > 0.0 {
            self.cooldown_timer = (self.cooldown_timer - dt_secs).max(0.0);
        }
    }

    /// Processes an incoming hit and returns `(damage_taken, sanity_delta)`.
    pub fn on_hit(&mut self, incoming_dmg: f32, force_proc: Option<bool>, rng: &mut RuinsRng) -> (f32, f32) {
        if self.durability <= 0.0 {
            return (incoming_dmg.max(0.0), 0.0);
        }
        let dmg = incoming_dmg.max(0.0);
        if self.shield_active {
            let sanity_cost = -dmg * ARMOR_RUINSHAT_DMG_AS_SANITY;
            return (0.0, sanity_cost);
        }
        let absorbed = dmg * ARMOR_RUINSHAT_ABSORPTION;
        let taken = dmg - absorbed;
        self.durability = (self.durability - absorbed).max(0.0);

        if self.cooldown_timer <= 0.0 {
            let proc_ok = force_proc.unwrap_or_else(|| rng.next_f32() < ARMOR_RUINSHAT_PROC_CHANCE);
            if proc_ok {
                self.shield_active = true;
                self.shield_timer = ARMOR_RUINSHAT_DURATION;
            }
        }
        (taken, 0.0)
    }
}

/// Thulecite Suit (`armorruins`) state: 1260 durability, 90% absorption, +3.3 sanity/min aura.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ArmorRuinsState {
    pub durability: f32,
}

impl Default for ArmorRuinsState {
    fn default() -> Self {
        Self::new()
    }
}

impl ArmorRuinsState {
    pub const fn new() -> Self {
        Self {
            durability: ARMORRUINS_DURABILITY,
        }
    }

    pub const fn sanity_aura_per_min() -> f32 {
        ARMORRUINS_SANITY_PER_MIN
    }

    pub fn on_hit(&mut self, incoming_dmg: f32) -> f32 {
        if self.durability <= 0.0 {
            return incoming_dmg.max(0.0);
        }
        let dmg = incoming_dmg.max(0.0);
        let absorbed = dmg * ARMORRUINS_ABSORPTION;
        self.durability = (self.durability - absorbed).max(0.0);
        dmg - absorbed
    }
}

/// Thulecite Club (`ruins_bat`) state: 59.5 dmg, 200 uses, 20% shadow tentacle proc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuinsBatState {
    pub uses_left: u16,
}

impl Default for RuinsBatState {
    fn default() -> Self {
        Self::new()
    }
}

impl RuinsBatState {
    pub const fn new() -> Self {
        Self {
            uses_left: RUINS_BAT_USES,
        }
    }

    /// Returns `(damage, spawned_shadow_tentacle)`.
    pub fn on_attack(&mut self, rng: &mut RuinsRng) -> (f32, bool) {
        if self.uses_left == 0 {
            return (0.0, false);
        }
        self.uses_left -= 1;
        let tentacle = rng.next_f32() < SHADOW_TENTACLE_RUINS_BAT_CHANCE;
        (RUINS_BAT_DAMAGE, tentacle)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuinsEvent {
    PhaseChanged {
        phase: NightmarePhase,
        ambient_red_tint: f32,
    },
    ShadowSpawned {
        creature_id: u64,
        kind: ShadowCreatureKind,
        source_id: u64,
    },
    MonkeysTransformed {
        pod_id: u64,
        to_shadow: bool,
    },
    AltarRepaired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuinsError {
    EntityNotFound,
    AlreadyMined,
    AlreadyOpened,
    InsufficientTier {
        required: AncientTechTier,
        current: AncientTechTier,
    },
    MissingIngredient {
        item: &'static str,
        required: u32,
        have: u32,
    },
    ToolDepleted,
}

impl fmt::Display for RuinsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for RuinsError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AncientCraftResult {
    pub recipe: AncientRecipe,
    pub product: &'static str,
    pub consumed: Vec<(&'static str, u32)>,
    pub used_green_amulet: bool,
}

/// Authoritative Caves Ancient Ruins state with deterministic `BTreeMap` storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuinsWorld {
    pub rng: RuinsRng,
    pub cycle: NightmareCycle,
    pub altar: AncientAltarState,
    pub next_entity_id: u64,
    pub emitters: BTreeMap<u64, NightmareEmitter>,
    pub shadows: BTreeMap<u64, ShadowCreature>,
    pub statues: BTreeMap<u64, AncientStatue>,
    pub clockworks: BTreeMap<u64, BrokenClockwork>,
    pub monkey_pods: BTreeMap<u64, SplumonkeyPod>,
    pub chests: BTreeMap<u64, OrnateChest>,
}

impl RuinsWorld {
    pub fn new(seed: u64) -> Self {
        let mut rng = RuinsRng::new(seed);
        let cycle = NightmareCycle::new(&mut rng);
        Self {
            rng,
            cycle,
            altar: AncientAltarState::Broken {
                thulecite_applied: 0,
            },
            next_entity_id: 1,
            emitters: BTreeMap::new(),
            shadows: BTreeMap::new(),
            statues: BTreeMap::new(),
            clockworks: BTreeMap::new(),
            monkey_pods: BTreeMap::new(),
            chests: BTreeMap::new(),
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        id
    }

    pub fn add_emitter(&mut self, kind: NightmareEmitterKind, x: f32, z: f32) -> u64 {
        let id = self.alloc_id();
        self.emitters.insert(
            id,
            NightmareEmitter {
                id,
                kind,
                x,
                z,
                active: self.cycle.phase.emitters_active(),
                light_radius: if self.cycle.phase.emitters_active() { 6.0 } else { 0.0 },
                spawned_ids: Vec::new(),
                spawn_timer: 0.0,
            },
        );
        id
    }

    pub fn add_statue(&mut self, x: f32, z: f32, gem_drop: RuinsGemKind) -> u64 {
        let id = self.alloc_id();
        self.statues.insert(
            id,
            AncientStatue {
                id,
                x,
                z,
                work_remaining: 6.0,
                mined: false,
                gem_drop,
            },
        );
        id
    }

    pub fn add_clockwork(&mut self, kind: ClockworkKind, x: f32, z: f32) -> u64 {
        let id = self.alloc_id();
        self.clockworks.insert(
            id,
            BrokenClockwork {
                id,
                kind,
                x,
                z,
                hp: 300.0,
                broken: true,
            },
        );
        id
    }

    pub fn add_monkey_pod(&mut self, x: f32, z: f32, monkey_count: u8) -> u64 {
        let id = self.alloc_id();
        self.monkey_pods.insert(
            id,
            SplumonkeyPod {
                id,
                x,
                z,
                monkey_count,
                shadow_transformed: self.cycle.phase == NightmarePhase::Wild,
                destroyed: false,
            },
        );
        id
    }

    pub fn add_chest(&mut self, kind: OrnateChestKind, x: f32, z: f32, loot: Vec<RuinsLootDrop>) -> u64 {
        let id = self.alloc_id();
        self.chests.insert(
            id,
            OrnateChest {
                id,
                kind,
                x,
                z,
                opened: false,
                loot,
            },
        );
        id
    }

    pub fn repair_altar(&mut self, thulecite_available: &mut u32) -> bool {
        let give = (*thulecite_available).min(ALTAR_REPAIR_THULECITE_COST as u32) as u8;
        let (used, repaired) = self.altar.apply_thulecite(give);
        *thulecite_available = thulecite_available.saturating_sub(used as u32);
        repaired
    }

    pub fn craft_ancient(
        &self,
        recipe: AncientRecipe,
        inventory: &mut BTreeMap<String, u32>,
        green_amulet_uses: Option<&mut u16>,
    ) -> Result<AncientCraftResult, RuinsError> {
        let required = recipe.required_tier();
        let current = self.altar.tier();
        if current < required {
            return Err(RuinsError::InsufficientTier { required, current });
        }
        let use_green = matches!(&green_amulet_uses, Some(u) if **u > 0);
        let cost = recipe.effective_ingredients(use_green);
        for &(item, needed) in &cost {
            let have = inventory.get(item).copied().unwrap_or(0);
            if have < needed {
                return Err(RuinsError::MissingIngredient {
                    item,
                    required: needed,
                    have,
                });
            }
        }
        for &(item, needed) in &cost {
            if let Some(entry) = inventory.get_mut(item) {
                *entry -= needed;
            }
        }
        if let Some(uses) = green_amulet_uses {
            if *uses > 0 {
                *uses -= 1;
            }
        }
        *inventory.entry(recipe.as_str().to_string()).or_insert(0) += 1;
        Ok(AncientCraftResult {
            recipe,
            product: recipe.as_str(),
            consumed: cost,
            used_green_amulet: use_green,
        })
    }

    pub fn deconstruct_ancient(
        &self,
        recipe: AncientRecipe,
        inventory: &mut BTreeMap<String, u32>,
        green_staff_uses: &mut u16,
    ) -> Result<Vec<(&'static str, u32)>, RuinsError> {
        if *green_staff_uses == 0 {
            return Err(RuinsError::ToolDepleted);
        }
        *green_staff_uses -= 1;
        let refund = recipe.deconstruct_refund();
        for &(item, amt) in &refund {
            *inventory.entry(item.to_string()).or_insert(0) += amt;
        }
        Ok(refund)
    }

    pub fn mine_statue(&mut self, id: u64, work: f32) -> Result<Vec<RuinsLootDrop>, RuinsError> {
        let statue = self.statues.get_mut(&id).ok_or(RuinsError::EntityNotFound)?;
        if statue.mined {
            return Err(RuinsError::AlreadyMined);
        }
        statue.work_remaining = (statue.work_remaining - work.max(0.0)).max(0.0);
        if statue.work_remaining > 0.0 {
            return Ok(Vec::new());
        }
        statue.mined = true;
        let mut drops = vec![
            RuinsLootDrop::new("thulecite", 1 + (self.rng.next_u64() % 2) as u32),
            RuinsLootDrop::new(statue.gem_drop.item_id(), 1),
        ];
        if self.cycle.phase == NightmarePhase::Wild {
            drops.push(RuinsLootDrop::new("nightmarefuel", 1));
        }
        Ok(drops)
    }

    pub fn open_chest(&mut self, id: u64) -> Result<Vec<RuinsLootDrop>, RuinsError> {
        let chest = self.chests.get_mut(&id).ok_or(RuinsError::EntityNotFound)?;
        if chest.opened {
            return Err(RuinsError::AlreadyOpened);
        }
        chest.opened = true;
        Ok(std::mem::take(&mut chest.loot))
    }

    /// Advance the Nightmare Cycle, emitter emissions, shadow spawns, and Splumonkey transforms.
    pub fn step(&mut self, dt_secs: f32) -> Vec<RuinsEvent> {
        let mut events = Vec::new();
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return events;
        }
        let transitions = self.cycle.step(dt_secs, &mut self.rng);
        for phase in transitions {
            events.push(RuinsEvent::PhaseChanged {
                phase,
                ambient_red_tint: phase.ambient_red_tint(),
            });
            let is_wild = phase == NightmarePhase::Wild;
            let active = phase.emitters_active();
            for em in self.emitters.values_mut() {
                em.active = active;
                em.light_radius = if active { 6.0 } else { 0.0 };
                if phase == NightmarePhase::Calm {
                    em.spawned_ids.clear();
                    em.spawn_timer = 0.0;
                }
            }
            if phase == NightmarePhase::Calm {
                self.shadows.clear();
            } else {
                for sc in self.shadows.values_mut() {
                    sc.hostile = is_wild;
                }
            }
            for pod in self.monkey_pods.values_mut() {
                if !pod.destroyed && pod.shadow_transformed != is_wild {
                    pod.shadow_transformed = is_wild;
                    events.push(RuinsEvent::MonkeysTransformed {
                        pod_id: pod.id,
                        to_shadow: is_wild,
                    });
                }
            }
        }

        // Spawn shadow creatures from active emitters during Wild phase.
        if self.cycle.phase == NightmarePhase::Wild && dt_secs > 0.0 {
            let emitter_ids: Vec<u64> = self.emitters.keys().copied().collect();
            for eid in emitter_ids {
                let spawn_pos = {
                    let Some(em) = self.emitters.get_mut(&eid) else {
                        continue;
                    };
                    if !em.active || em.spawned_ids.len() >= em.kind.max_children() {
                        continue;
                    }
                    em.spawn_timer += dt_secs;
                    if em.spawn_timer < NIGHTMARE_RELEASE_TIME {
                        continue;
                    }
                    em.spawn_timer = 0.0;
                    Some((em.x, em.z))
                };
                if let Some((x, z)) = spawn_pos {
                    let kind = if self.rng.next_f32() < TERRORBEAK_SPAWN_CHANCE {
                        ShadowCreatureKind::Terrorbeak
                    } else {
                        ShadowCreatureKind::CrawlingHorror
                    };
                    let cid = self.alloc_id();
                    self.shadows.insert(
                        cid,
                        ShadowCreature {
                            id: cid,
                            kind,
                            hp: kind.max_hp(),
                            max_hp: kind.max_hp(),
                            damage: kind.damage(),
                            x,
                            z,
                            source_id: eid,
                            hostile: true,
                        },
                    );
                    if let Some(em) = self.emitters.get_mut(&eid) {
                        em.spawned_ids.push(cid);
                    }
                    events.push(RuinsEvent::ShadowSpawned {
                        creature_id: cid,
                        kind,
                        source_id: eid,
                    });
                }
            }
        }

        events
    }

    pub fn state_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_u64(self.rng.state);
        h.write_u8(self.cycle.phase as u8);
        h.write_f32(self.cycle.elapsed_secs);
        h.write_f32(self.cycle.phase_duration_secs);
        h.write_u64(self.cycle.cycle_count);
        match self.altar {
            AncientAltarState::Broken { thulecite_applied } => {
                h.write_u8(0);
                h.write_u8(thulecite_applied);
            }
            AncientAltarState::Repaired => h.write_u8(1),
        }
        h.write_u64(self.next_entity_id);
        h.write_u32(self.emitters.len() as u32);
        for em in self.emitters.values() {
            h.write_u64(em.id);
            h.write_u8(em.kind as u8);
            h.write_u8(em.active as u8);
            h.write_f32(em.light_radius);
            h.write_f32(em.spawn_timer);
            h.write_u32(em.spawned_ids.len() as u32);
        }
        h.write_u32(self.shadows.len() as u32);
        for sc in self.shadows.values() {
            h.write_u64(sc.id);
            h.write_u8(sc.kind as u8);
            h.write_f32(sc.hp);
            h.write_u8(sc.hostile as u8);
        }
        h.write_u32(self.statues.len() as u32);
        for st in self.statues.values() {
            h.write_u64(st.id);
            h.write_f32(st.work_remaining);
            h.write_u8(st.mined as u8);
            h.write_u8(st.gem_drop as u8);
        }
        h.write_u32(self.monkey_pods.len() as u32);
        for pod in self.monkey_pods.values() {
            h.write_u64(pod.id);
            h.write_u8(pod.shadow_transformed as u8);
            h.write_u8(pod.destroyed as u8);
        }
        h.write_u32(self.chests.len() as u32);
        for c in self.chests.values() {
            h.write_u64(c.id);
            h.write_u8(c.opened as u8);
            h.write_u32(c.loot.len() as u32);
        }
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightmare_cycle_transitions_fissures_and_shadow_monkeys() {
        let mut world = RuinsWorld::new(2026);
        let fid = world.add_emitter(NightmareEmitterKind::Fissure, 0.0, 0.0);
        let lid = world.add_emitter(NightmareEmitterKind::Light, 10.0, 0.0);
        let pod_id = world.add_monkey_pod(20.0, 0.0, 2);

        assert_eq!(world.cycle.phase, NightmarePhase::Calm);
        assert_eq!(world.cycle.phase.ambient_red_tint(), 0.0);

        // Advance Calm -> Warn -> Wild.
        let to_warn = world.cycle.time_remaining();
        let ev1 = world.step(to_warn);
        assert!(ev1.iter().any(|e| matches!(e, RuinsEvent::PhaseChanged { phase: NightmarePhase::Warn, .. })));
        assert!(world.emitters[&fid].active);

        let to_wild = world.cycle.time_remaining();
        let ev2 = world.step(to_wild);
        assert!(ev2.iter().any(|e| matches!(e, RuinsEvent::PhaseChanged { phase: NightmarePhase::Wild, .. })));
        assert!(world.cycle.phase.shadows_hostile_regardless_of_sanity());
        assert_eq!(world.cycle.phase.ambient_red_tint(), 1.0);
        assert!(world.monkey_pods[&pod_id].shadow_transformed);

        // Tick 30s -> both emitters spawn shadow creatures.
        let ev3 = world.step(NIGHTMARE_RELEASE_TIME);
        let spawned = ev3.iter().filter(|e| matches!(e, RuinsEvent::ShadowSpawned { .. })).count();
        assert_eq!(spawned, 2);
        assert!(world.emitters[&fid].spawned_ids.len() <= 1);
        assert!(world.emitters[&lid].spawned_ids.len() <= 2);
        for sc in world.shadows.values() {
            assert!(sc.hostile);
            assert!(sc.max_hp == 300.0 || sc.max_hp == 400.0);
        }

        // Advance Wild -> Dawn -> Calm: shadows despawn & monkeys revert.
        let to_dawn = world.cycle.time_remaining();
        world.step(to_dawn);
        assert_eq!(world.cycle.phase, NightmarePhase::Dawn);
        let to_calm = world.cycle.time_remaining();
        world.step(to_calm);
        assert_eq!(world.cycle.phase, NightmarePhase::Calm);
        assert_eq!(world.cycle.cycle_count, 1);
        assert!(world.shadows.is_empty());
        assert!(!world.monkey_pods[&pod_id].shadow_transformed);
    }

    #[test]
    fn ancient_altar_repair_and_all_14_recipes_and_green_amulet() {
        assert_eq!(AncientRecipe::ALL.len(), 14);
        let mut world = RuinsWorld::new(77);
        assert_eq!(world.altar.tier(), AncientTechTier::AncientTwo);

        // AncientFour recipe rejected while altar is broken.
        let mut inv = BTreeMap::new();
        inv.insert("thulecite".to_string(), 100);
        inv.insert("nightmarefuel".to_string(), 100);
        inv.insert("thulecite_pieces".to_string(), 100);
        inv.insert("orangegem".to_string(), 10);
        inv.insert("yellowgem".to_string(), 10);
        inv.insert("greengem".to_string(), 10);
        inv.insert("cane".to_string(), 5);
        inv.insert("livinglog".to_string(), 20);
        inv.insert("goldenaxe".to_string(), 5);
        inv.insert("goldenpickaxe".to_string(), 5);
        inv.insert("deerclops_eyeball".to_string(), 2);
        inv.insert("minotaurhorn".to_string(), 2);

        assert!(matches!(
            world.craft_ancient(AncientRecipe::RuinsHat, &mut inv, None),
            Err(RuinsError::InsufficientTier { .. })
        ));

        // Repair with 6 Thulecite.
        let mut thulecite_pool = 10;
        assert!(world.repair_altar(&mut thulecite_pool));
        assert_eq!(thulecite_pool, 4);
        assert_eq!(world.altar.tier(), AncientTechTier::AncientFour);

        // Craft all 14 recipes.
        for recipe in AncientRecipe::ALL {
            let res = world.craft_ancient(recipe, &mut inv, None).unwrap();
            assert_eq!(res.product, recipe.as_str());
        }

        // Construction Amulet cuts Thulecite Suit cost in half: 6->3 thulecite, 4->2 nightmarefuel.
        let mut green_uses = GREENAMULET_USES;
        let t_before = inv["thulecite"];
        let nf_before = inv["nightmarefuel"];
        let res = world
            .craft_ancient(AncientRecipe::ArmorRuins, &mut inv, Some(&mut green_uses))
            .unwrap();
        assert!(res.used_green_amulet);
        assert_eq!(green_uses, 4);
        assert_eq!(t_before - inv["thulecite"], 3);
        assert_eq!(nf_before - inv["nightmarefuel"], 2);

        // Deconstruction Staff refunds 100% of ingredients.
        let mut staff_uses = GREENSTAFF_USES;
        let refund = world
            .deconstruct_ancient(AncientRecipe::ArmorRuins, &mut inv, &mut staff_uses)
            .unwrap();
        assert_eq!(staff_uses, 4);
        assert_eq!(refund, vec![("thulecite", 6), ("nightmarefuel", 4)]);
    }

    #[test]
    fn thulecite_crown_forcefield_cooldown_and_ruins_gear() {
        let mut rng = RuinsRng::new(55);
        let mut crown = ThuleciteCrownState::new();

        // Force proc on first hit: absorbs 90%, activates 4s shield.
        let (taken, san) = crown.on_hit(100.0, Some(true), &mut rng);
        assert!((taken - 10.0).abs() < 1e-4);
        assert_eq!(san, 0.0);
        assert!(crown.shield_active);

        // During shield: 0 damage, -5% sanity cost.
        let (taken2, san2) = crown.on_hit(100.0, None, &mut rng);
        assert_eq!(taken2, 0.0);
        assert!((san2 + 5.0).abs() < 1e-4);

        // Expire 4s shield -> enters 5s cooldown.
        crown.step(4.0);
        assert!(!crown.shield_active);
        assert!((crown.cooldown_timer - 5.0).abs() < 1e-4);

        // Cannot re-proc during cooldown even if force_proc is true.
        let (taken3, _) = crown.on_hit(50.0, Some(true), &mut rng);
        assert!((taken3 - 5.0).abs() < 1e-4);
        assert!(!crown.shield_active);

        // After 5s cooldown, can proc again.
        crown.step(5.0);
        assert_eq!(crown.cooldown_timer, 0.0);
        let _ = crown.on_hit(50.0, Some(true), &mut rng);
        assert!(crown.shield_active);

        // Thulecite Suit & Club checks.
        let mut suit = ArmorRuinsState::new();
        assert!((suit.on_hit(100.0) - 10.0).abs() < 1e-4);
        assert!((ArmorRuinsState::sanity_aura_per_min() - 3.3).abs() < 1e-4);
        let mut bat = RuinsBatState::new();
        let (dmg, _) = bat.on_attack(&mut rng);
        assert!((dmg - 59.5).abs() < 1e-4);
        assert_eq!(bat.uses_left, 199);
    }

    #[test]
    fn statue_mining_in_wild_drops_nightmarefuel_and_digest_deterministic() {
        let build = || {
            let mut w = RuinsWorld::new(888);
            let sid = w.add_statue(5.0, 5.0, RuinsGemKind::Green);
            let cid = w.add_chest(
                OrnateChestKind::LargeMinotaur,
                10.0,
                10.0,
                vec![RuinsLootDrop::new("thulecite", 8)],
            );
            w.cycle.force_phase(NightmarePhase::Wild, &mut w.rng.clone());
            let drops = w.mine_statue(sid, 6.0).unwrap();
            assert!(drops.iter().any(|d| d.item == "thulecite"));
            assert!(drops.iter().any(|d| d.item == "greengem"));
            assert!(drops.iter().any(|d| d.item == "nightmarefuel"));
            let loot = w.open_chest(cid).unwrap();
            assert_eq!(loot[0].amount, 8);
            w.state_digest()
        };
        assert_eq!(build(), build());
    }
}
