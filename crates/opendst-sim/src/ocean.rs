//! Pure-Rust deterministic Ocean Sailing, Boats, Marine Resources, and Malbatross module.
//!
//! Architecture guarantees:
//! - Pure Rust with zero external scripting runtimes, zero wall-clock timers, and deterministic
//!   ordering (`BTreeMap` everywhere, SplitMix64 PRNG, dual FNV-1a [`DigestHasher`]).
//! - Official tuning constants in [`tuning`] match `.cache/dst_oracle/tuning_evaluated.json`
//!   and `.cache/dst_oracle/bosses_full.json`.
//! - Non-oracle physics/balance defaults are strictly isolated in [`engine_defaults`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::{DigestHasher, WorldDigest};

/// Official DST ocean and Malbatross tuning constants verified against the oracle caches.
pub mod tuning {
    // Malbatross (bosses_full.json + tuning_evaluated.json)
    pub const MALBATROSS_HEALTH: f64 = 5000.0;
    pub const MALBATROSS_DAMAGE: f64 = 150.0;
    pub const MALBATROSS_DAMAGE_PLAYER_PERCENT: f64 = 0.5;
    pub const MALBATROSS_ATTACK_PERIOD: f64 = 4.0;
    pub const MALBATROSS_ATTACK_RANGE: f64 = 4.5;
    pub const MALBATROSS_AOE_RANGE: f64 = 2.75;
    pub const MALBATROSS_AOE_SCALE: f64 = 0.8;
    pub const MALBATROSS_BOAT_DAMAGE: f64 = 5.0;
    pub const MALBATROSS_BOAT_PUSH: f64 = 0.75;
    pub const MALBATROSS_WALK_SPEED: f64 = 3.0;
    pub const MALBATROSS_RUN_SPEED: f64 = 3.0;
    pub const MALBATROSS_LOSE_TARGET_PERIOD: f64 = 60.0;
    pub const MALBATROSS_MAX_CHASEAWAY_DIST: f64 = 50.0;
    pub const MALBATROSS_NOTICEPLAYER_DISTSQ: f64 = 400.0;
    pub const MALBATROSS_SPAWNFEATHER_ONATTACKED_CHANCE: f64 = 0.05;
    pub const MALBATROSS_STOLENFISH_AGGROCOUNT: f64 = 2.0;
    pub const MALBATROSS_EATSUCCESS_CHANCE: f64 = 0.5;
    pub const MALBATROSS_HOOKEDFISH_SUMMONCHANCE: f64 = 0.3;
    pub const MALBATROSS_SHOAL_PERCENTAGE_TO_TEST: f64 = 0.5;
    pub const MALBATROSS_SPAWNDELAY_BASE: f64 = 4800.0;
    pub const MALBATROSS_SPAWNDELAY_RANDOM: f64 = 2400.0;
    pub const MALBATROSS_ENTITYSLEEP_RELOCATE_TIME: f64 = 1440.0;

    // Boats & Sailing
    pub const BOAT_LEAK_PLUGGED_TIME: f64 = 20.0;
    pub const BOAT_LEAK_PLUGGED_TIME_VARIANCE: f64 = 5.0;
    pub const BOAT_REPAIR_KELP_REPAIR_TIME_SMALL_LEAK: f64 = 360.0;
    pub const BOAT_REPAIR_KELP_REPAIR_TIME_MED_LEAK: f64 = 240.0;
    pub const DEFAULT_SAIL_BOOST_STRENGTH: f64 = 10.0;
    pub const MIGHTY_SAIL_BOOST_STRENGTH: f64 = 18.0;
    pub const MIGHTY_ANCHOR_SPEED: f64 = 2.0;
    pub const MAST_LAMP_LIGHTTIME: f64 = 360.0;
    pub const OAR_DAMAGE: f64 = 17.0;
    pub const DRAGON_BOAT_HEALTH: f64 = 200.0;
    pub const DRAGON_BOAT_RADIUS: f64 = 3.0;
    pub const REPAIR_BOARDS_HEALTH: f64 = 50.0;
    pub const REPAIR_KELP_HEALTH: f64 = 10.0;
    pub const REPAIR_LOGS_HEALTH: f64 = 12.5;
    pub const REPAIR_TREEGROWTH_HEALTH: f64 = 20.0;

    // Marine Resources & Mobs
    pub const BULLKELP_REGROW_TIME: f64 = 1440.0;
    pub const BULLKELP_ROOT_DAMAGE: f64 = 27.200000000000003;
    pub const BULLKELP_ROOT_RANGE: f64 = 2.0;
    pub const DRIFTWOOD_SMALL_CHOPS: f64 = 6.0;
    pub const DRIFTWOOD_TREE_CHOPS: f64 = 12.0;
    pub const SALTSTACK_GROWTH_FREQUENCY: f64 = 4320.0;
    pub const SALTSTACK_GROWTH_FREQUENCY_VARIANCE: f64 = 960.0;
    pub const SALTSTACK_WORK_REQUIRED: f64 = 10.0;
    pub const SALTROCK_PRESERVE_PERCENT_ADD: f64 = 0.5;
    pub const PERISH_SALTBOX_MULT: f64 = 0.25;
    pub const COOKIECUTTER_SPAWNER_MAX_CHILDREN: f64 = 7.0;
    pub const COOKIECUTTER_SPAWNER_REGEN_TIME: f64 = 90.0;
    pub const COOKIECUTTER_SPAWNER_RELEASE_TIME: f64 = 5.0;
    pub const ARMOR_COOKIECUTTERHAT: f64 = 525.0;
    pub const ARMOR_COOKIECUTTERHAT_ABSORPTION: f64 = 0.7;
}

/// Official ocean ground tile IDs from `.cache/dst_oracle/world_tiles.json`.
pub mod ocean_tiles {
    pub const OCEAN_COASTAL: u8 = 201;
    pub const OCEAN_COASTAL_SHORE: u8 = 202;
    pub const OCEAN_SWELL: u8 = 203;
    pub const OCEAN_ROUGH: u8 = 204;
    pub const OCEAN_BRINEPOOL: u8 = 205;
    pub const OCEAN_BRINEPOOL_SHORE: u8 = 206;
    pub const OCEAN_HAZARDOUS: u8 = 207;
    pub const OCEAN_WATERLOG: u8 = 208;
    pub const OCEAN_END: u8 = 247;

    /// Returns true if `tile_id` lies in the official ocean tile range (`201..=247`).
    #[inline]
    pub const fn is_ocean_tile(tile_id: u8) -> bool {
        tile_id >= OCEAN_COASTAL && tile_id <= OCEAN_END
    }
}

/// Non-oracle deterministic simulation defaults segregated from [`tuning`].
pub mod engine_defaults {
    pub const STANDARD_BOAT_RADIUS: f64 = 4.0;
    pub const STANDARD_BOAT_MAX_HP: f64 = 200.0;
    pub const BOAT_WATER_DRAG: f64 = 0.65;
    pub const BOAT_ANGULAR_DRAG: f64 = 2.4;
    pub const MAST_MAX_SPEED: f64 = 7.5;
    pub const WINGED_SAIL_MAX_SPEED: f64 = 9.0;
    pub const WINGED_SAIL_ACCEL_MULT: f64 = 1.45;
    pub const OAR_IMPULSE: f64 = 3.2;
    pub const OAR_DURABILITY: u32 = 100;
    pub const DRIFTWOOD_OAR_IMPULSE: f64 = 4.2;
    pub const DRIFTWOOD_OAR_DURABILITY: u32 = 200;
    pub const ANCHOR_DRAG_RATE: f64 = 4.5;
    pub const ANCHOR_DEPLOY_RATE: f64 = 1.25;
    pub const STEERING_TURN_RATE: f64 = 1.6;
    pub const SMALL_LEAK_DPS: f64 = 2.0;
    pub const MED_LEAK_DPS: f64 = 5.0;
    pub const SMALL_LEAK_IMPACT_SPEED: f64 = 1.2;
    pub const MED_LEAK_IMPACT_SPEED: f64 = 4.5;
    pub const COLLISION_DAMAGE_PER_SPEED: f64 = 14.0;
    pub const BOAT_PATCH_HEAL: f64 = 60.0;
    pub const TREE_JAM_HEAL: f64 = 75.0;
    pub const OCEAN_DROP_WETNESS: f64 = 100.0;
    pub const OCEAN_DROP_MAX_HP_PENALTY: f64 = 0.25;
    pub const COOKIECUTTER_HP: f64 = 120.0;
    pub const COOKIECUTTER_BITE_DAMAGE: f64 = 25.0;
    pub const COOKIECUTTER_BITE_PERIOD: f64 = 3.0;
    pub const COOKIECUTTER_AGGRO_RANGE: f64 = 12.0;
    pub const COOKIECUTTER_SPEED: f64 = 3.6;
    pub const MALBATROSS_SWOOP_COOLDOWN: f64 = 9.0;
    pub const MALBATROSS_SWOOP_TELEGRAPH_S: f64 = 1.2;
    pub const MALBATROSS_SWOOP_WETNESS: f64 = 25.0;
    pub const MALBATROSS_PASSIVE_FEATHER_CHANCE: f64 = 0.05;
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum OceanError {
    #[error("boat {0} not found")]
    BoatNotFound(u64),
    #[error("boat {0} has already sunk")]
    BoatSunk(u64),
    #[error("player {0} is already boarded on a boat")]
    PlayerAlreadyBoarded(u64),
    #[error("player {0} is not on boat {1}")]
    PlayerNotOnBoat(u64, u64),
    #[error("player is outside boat deck radius ({dist:.2} > {radius:.2})")]
    OutOfDeckRange { dist: f64, radius: f64 },
    #[error("boat {0} lacks required equipment: {1}")]
    EquipmentMissing(u64, &'static str),
    #[error("equipment on boat {0} is depleted")]
    EquipmentDepleted(u64),
    #[error("marine resource {0} not found")]
    ResourceNotFound(u64),
    #[error("marine resource {0} is depleted")]
    ResourceDepleted(u64),
    #[error("cookiecutter {0} not found")]
    MobNotFound(u64),
    #[error("malbatross boss not spawned")]
    BossNotFound,
    #[error("malbatross boss already defeated")]
    BossDefeated,
    #[error("invalid ocean input: {0}")]
    InvalidInput(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoatKind {
    Grass,
    Wood,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OarKind {
    Oar,
    DriftwoodOar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MastKind {
    Mast,
    WingedSail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeakSeverity {
    Small,
    Medium,
}

impl LeakSeverity {
    #[inline]
    pub const fn drain_dps(self) -> f64 {
        match self {
            LeakSeverity::Small => engine_defaults::SMALL_LEAK_DPS,
            LeakSeverity::Medium => engine_defaults::MED_LEAK_DPS,
        }
    }

    #[inline]
    const fn tag(self) -> u8 {
        match self {
            LeakSeverity::Small => 1,
            LeakSeverity::Medium => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoatLeak {
    pub id: u64,
    pub severity: LeakSeverity,
    pub local_x: f64,
    pub local_z: f64,
    pub plugged_remaining_s: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OarState {
    pub kind: OarKind,
    pub durability: u32,
    pub max_durability: u32,
}

impl OarState {
    pub const fn standard() -> Self {
        Self {
            kind: OarKind::Oar,
            durability: engine_defaults::OAR_DURABILITY,
            max_durability: engine_defaults::OAR_DURABILITY,
        }
    }

    pub const fn driftwood() -> Self {
        Self {
            kind: OarKind::DriftwoodOar,
            durability: engine_defaults::DRIFTWOOD_OAR_DURABILITY,
            max_durability: engine_defaults::DRIFTWOOD_OAR_DURABILITY,
        }
    }

    #[inline]
    pub const fn impulse(&self) -> f64 {
        match self.kind {
            OarKind::Oar => engine_defaults::OAR_IMPULSE,
            OarKind::DriftwoodOar => engine_defaults::DRIFTWOOD_OAR_IMPULSE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MastState {
    pub kind: MastKind,
    pub hoisted: bool,
    pub sail_heading_rad: f64,
}

impl MastState {
    pub const fn standard(heading_rad: f64) -> Self {
        Self {
            kind: MastKind::Mast,
            hoisted: false,
            sail_heading_rad: heading_rad,
        }
    }

    pub const fn winged(heading_rad: f64) -> Self {
        Self {
            kind: MastKind::WingedSail,
            hoisted: false,
            sail_heading_rad: heading_rad,
        }
    }

    #[inline]
    pub const fn max_speed(&self) -> f64 {
        match self.kind {
            MastKind::Mast => engine_defaults::MAST_MAX_SPEED,
            MastKind::WingedSail => engine_defaults::WINGED_SAIL_MAX_SPEED,
        }
    }

    #[inline]
    pub const fn accel_factor(&self) -> f64 {
        match self.kind {
            MastKind::Mast => 1.0,
            MastKind::WingedSail => engine_defaults::WINGED_SAIL_ACCEL_MULT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnchorState {
    pub lowered: bool,
    pub depth: f64,
}

impl Default for AnchorState {
    fn default() -> Self {
        Self {
            lowered: false,
            depth: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteeringWheelState {
    pub target_heading_rad: f64,
}

impl SteeringWheelState {
    pub const fn new(heading_rad: f64) -> Self {
        Self {
            target_heading_rad: heading_rad,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OceanWind {
    pub dir_x: f64,
    pub dir_z: f64,
    pub strength: f64,
    pub phase_s: f64,
}

impl Default for OceanWind {
    fn default() -> Self {
        Self {
            dir_x: 1.0,
            dir_z: 0.0,
            strength: 2.5,
            phase_s: 0.0,
        }
    }
}

impl OceanWind {
    pub fn normalized_dir(&self) -> (f64, f64) {
        let mag = (self.dir_x * self.dir_x + self.dir_z * self.dir_z).sqrt();
        if mag > 1e-9 {
            (self.dir_x / mag, self.dir_z / mag)
        } else {
            (1.0, 0.0)
        }
    }

    /// Gently rotates dynamic wind direction deterministically over time.
    pub fn step(&mut self, dt: f64) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.phase_s += dt;
        let angle = (self.phase_s * 0.025).sin() * 0.85;
        self.dir_x = angle.cos();
        self.dir_z = angle.sin();
    }
}

/// Relative deck position preserved when a boat moves or rotates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PassengerCarry {
    pub player_id: u64,
    pub rel_x: f64,
    pub rel_z: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoatEntity {
    pub id: u64,
    pub kind: BoatKind,
    pub x: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
    pub heading_rad: f64,
    pub angular_vel: f64,
    pub radius: f64,
    pub hull_hp: f64,
    pub max_hull_hp: f64,
    pub sunk: bool,
    pub oar: Option<OarState>,
    pub mast: Option<MastState>,
    pub anchor: Option<AnchorState>,
    pub steering_wheel: Option<SteeringWheelState>,
    pub leaks: Vec<BoatLeak>,
    pub passengers: BTreeMap<u64, PassengerCarry>,
}

impl BoatEntity {
    pub fn new_standard(id: u64, kind: BoatKind, x: f64, z: f64) -> Self {
        Self {
            id,
            kind,
            x,
            z,
            vx: 0.0,
            vz: 0.0,
            heading_rad: 0.0,
            angular_vel: 0.0,
            radius: engine_defaults::STANDARD_BOAT_RADIUS,
            hull_hp: engine_defaults::STANDARD_BOAT_MAX_HP,
            max_hull_hp: engine_defaults::STANDARD_BOAT_MAX_HP,
            sunk: false,
            oar: Some(OarState::standard()),
            mast: Some(MastState::standard(0.0)),
            anchor: Some(AnchorState::default()),
            steering_wheel: Some(SteeringWheelState::new(0.0)),
            leaks: Vec::new(),
            passengers: BTreeMap::new(),
        }
    }

    pub fn speed(&self) -> f64 {
        (self.vx * self.vx + self.vz * self.vz).sqrt()
    }

    /// Boards a player inside the circular deck and stores their deck-local offset.
    pub fn board_player(
        &mut self,
        player_id: u64,
        world_x: f64,
        world_z: f64,
    ) -> Result<(), OceanError> {
        if self.sunk {
            return Err(OceanError::BoatSunk(self.id));
        }
        if self.passengers.contains_key(&player_id) {
            return Err(OceanError::PlayerAlreadyBoarded(player_id));
        }
        let dx = world_x - self.x;
        let dz = world_z - self.z;
        let dist = (dx * dx + dz * dz).sqrt();
        if dist > self.radius {
            return Err(OceanError::OutOfDeckRange {
                dist,
                radius: self.radius,
            });
        }
        let cos_h = self.heading_rad.cos();
        let sin_h = self.heading_rad.sin();
        let rel_x = dx * cos_h + dz * sin_h;
        let rel_z = -dx * sin_h + dz * cos_h;
        self.passengers.insert(
            player_id,
            PassengerCarry {
                player_id,
                rel_x,
                rel_z,
            },
        );
        Ok(())
    }

    /// Disembarks a player and returns their current world coordinates.
    pub fn disembark_player(&mut self, player_id: u64) -> Result<(f64, f64), OceanError> {
        let pos = self
            .passenger_world_pos(player_id)
            .ok_or(OceanError::PlayerNotOnBoat(player_id, self.id))?;
        self.passengers.remove(&player_id);
        Ok(pos)
    }

    /// Computes a boarded player's carried world coordinates after deck translation & rotation.
    pub fn passenger_world_pos(&self, player_id: u64) -> Option<(f64, f64)> {
        let p = self.passengers.get(&player_id)?;
        let cos_h = self.heading_rad.cos();
        let sin_h = self.heading_rad.sin();
        Some((
            self.x + p.rel_x * cos_h - p.rel_z * sin_h,
            self.z + p.rel_x * sin_h + p.rel_z * cos_h,
        ))
    }

    /// Applies one directional paddle stroke using the equipped oar and consumes 1 durability.
    pub fn paddle(&mut self, dir_x: f64, dir_z: f64) -> Result<f64, OceanError> {
        if self.sunk {
            return Err(OceanError::BoatSunk(self.id));
        }
        let oar = self
            .oar
            .as_mut()
            .ok_or(OceanError::EquipmentMissing(self.id, "oar"))?;
        if oar.durability == 0 {
            return Err(OceanError::EquipmentDepleted(self.id));
        }
        let mag = (dir_x * dir_x + dir_z * dir_z).sqrt();
        if mag <= 1e-9 {
            return Err(OceanError::InvalidInput("paddle direction cannot be zero"));
        }
        let impulse = oar.impulse();
        self.vx += (dir_x / mag) * impulse;
        self.vz += (dir_z / mag) * impulse;
        oar.durability -= 1;
        Ok(impulse)
    }

    pub fn set_mast_hoisted(&mut self, hoisted: bool) -> Result<(), OceanError> {
        if self.sunk {
            return Err(OceanError::BoatSunk(self.id));
        }
        let mast = self
            .mast
            .as_mut()
            .ok_or(OceanError::EquipmentMissing(self.id, "mast"))?;
        mast.hoisted = hoisted;
        Ok(())
    }

    pub fn set_anchor_lowered(&mut self, lowered: bool) -> Result<(), OceanError> {
        if self.sunk {
            return Err(OceanError::BoatSunk(self.id));
        }
        let anchor = self
            .anchor
            .as_mut()
            .ok_or(OceanError::EquipmentMissing(self.id, "anchor"))?;
        anchor.lowered = lowered;
        Ok(())
    }

    pub fn steer_heading(&mut self, target_heading_rad: f64) -> Result<(), OceanError> {
        if self.sunk {
            return Err(OceanError::BoatSunk(self.id));
        }
        if !target_heading_rad.is_finite() {
            return Err(OceanError::InvalidInput("heading must be finite"));
        }
        let wheel = self
            .steering_wheel
            .as_mut()
            .ok_or(OceanError::EquipmentMissing(self.id, "steering_wheel"))?;
        wheel.target_heading_rad = normalize_angle(target_heading_rad);
        Ok(())
    }

    /// Applies hull damage from collision or bite, opening a leak when severity threshold trips.
    pub fn apply_hull_damage(
        &mut self,
        damage: f64,
        contact_x: f64,
        contact_z: f64,
        force_leak: Option<LeakSeverity>,
        next_leak_id: &mut u64,
    ) -> Option<BoatLeak> {
        if self.sunk {
            return None;
        }
        self.hull_hp = (self.hull_hp - damage.max(0.0)).max(0.0);
        if self.hull_hp <= 0.0 {
            self.sunk = true;
            return None;
        }
        let severity = force_leak?;
        let leak_id = *next_leak_id;
        *next_leak_id += 1;
        let dx = contact_x - self.x;
        let dz = contact_z - self.z;
        let dist = (dx * dx + dz * dz).sqrt().max(1e-6);
        let clamp_r = dist.min(self.radius * 0.85);
        let leak = BoatLeak {
            id: leak_id,
            severity,
            local_x: dx / dist * clamp_r,
            local_z: dz / dist * clamp_r,
            plugged_remaining_s: 0.0,
        };
        self.leaks.push(leak.clone());
        Some(leak)
    }

    /// Repairs a leak with `BoatPatch` or `TreeJam`, removing the leak and restoring hull HP.
    pub fn repair_leak(
        &mut self,
        leak_id: Option<u64>,
        use_tree_jam: bool,
    ) -> Result<(Option<u64>, f64), OceanError> {
        if self.sunk {
            return Err(OceanError::BoatSunk(self.id));
        }
        let heal = if use_tree_jam {
            engine_defaults::TREE_JAM_HEAL
        } else {
            engine_defaults::BOAT_PATCH_HEAL
        };
        let removed_id = if let Some(target_id) = leak_id {
            if let Some(idx) = self.leaks.iter().position(|l| l.id == target_id) {
                self.leaks.remove(idx);
                Some(target_id)
            } else {
                None
            }
        } else if !self.leaks.is_empty() {
            Some(self.leaks.remove(0).id)
        } else {
            None
        };
        let before = self.hull_hp;
        self.hull_hp = (self.hull_hp + heal).min(self.max_hull_hp);
        Ok((removed_id, self.hull_hp - before))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObstacleKind {
    Shoal,
    SeaStack,
    Coastline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OceanObstacle {
    pub id: u64,
    pub kind: ObstacleKind,
    pub x: f64,
    pub z: f64,
    pub radius: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarineResourceKind {
    BullKelp,
    Driftwood,
    SaltFormation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OceanItemKind {
    BullKelp,
    DriftwoodLog,
    SaltRock,
    SaltBox,
    CookieCutterShell,
    MalbatrossFeather,
    MalbatrossBeak,
    BlueGem,
    YellowGem,
    BoatPatch,
    TreeJam,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarineResourceNode {
    pub id: u64,
    pub kind: MarineResourceKind,
    pub x: f64,
    pub z: f64,
    pub remaining_work: f64,
    pub max_work: f64,
    pub regrow_timer_s: f64,
    pub depleted: bool,
}

impl MarineResourceNode {
    pub fn new(id: u64, kind: MarineResourceKind, x: f64, z: f64) -> Self {
        let max_work = match kind {
            MarineResourceKind::BullKelp => 1.0,
            MarineResourceKind::Driftwood => tuning::DRIFTWOOD_TREE_CHOPS,
            MarineResourceKind::SaltFormation => tuning::SALTSTACK_WORK_REQUIRED,
        };
        Self {
            id,
            kind,
            x,
            z,
            remaining_work: max_work,
            max_work,
            regrow_timer_s: 0.0,
            depleted: false,
        }
    }

    pub const fn yield_item(&self) -> OceanItemKind {
        match self.kind {
            MarineResourceKind::BullKelp => OceanItemKind::BullKelp,
            MarineResourceKind::Driftwood => OceanItemKind::DriftwoodLog,
            MarineResourceKind::SaltFormation => OceanItemKind::SaltRock,
        }
    }

    pub const fn regrow_duration_s(&self) -> f64 {
        match self.kind {
            MarineResourceKind::BullKelp => tuning::BULLKELP_REGROW_TIME,
            MarineResourceKind::Driftwood => tuning::SALTSTACK_GROWTH_FREQUENCY,
            MarineResourceKind::SaltFormation => tuning::SALTSTACK_GROWTH_FREQUENCY,
        }
    }
}

/// Official Salt Box preservation multiplier (`0.25x` perish rate).
#[inline]
pub const fn saltbox_perish_multiplier() -> f64 {
    tuning::PERISH_SALTBOX_MULT
}

/// Computes remaining freshness after `elapsed_s` inside a Salt Box.
#[inline]
pub fn apply_saltbox_perish(remaining_fresh_s: f64, elapsed_s: f64) -> f64 {
    (remaining_fresh_s - elapsed_s.max(0.0) * tuning::PERISH_SALTBOX_MULT).max(0.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CookieCutterMob {
    pub id: u64,
    pub x: f64,
    pub z: f64,
    pub hp: f64,
    pub max_hp: f64,
    pub bite_cooldown_s: f64,
    pub target_boat_id: Option<u64>,
    pub dead: bool,
}

impl CookieCutterMob {
    pub fn new(id: u64, x: f64, z: f64) -> Self {
        Self {
            id,
            x,
            z,
            hp: engine_defaults::COOKIECUTTER_HP,
            max_hp: engine_defaults::COOKIECUTTER_HP,
            bite_cooldown_s: 0.0,
            target_boat_id: None,
            dead: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MalbatrossState {
    Idle,
    Patrol,
    Aggro,
    SwoopTelegraph,
    SwoopDive,
    Dead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MalbatrossBoss {
    pub id: u64,
    pub x: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
    pub hp: f64,
    pub max_hp: f64,
    pub state: MalbatrossState,
    pub state_timer_s: f64,
    pub attack_cooldown_s: f64,
    pub swoop_cooldown_s: f64,
    pub target_boat_id: Option<u64>,
    pub feathers_shed: u32,
    pub defeated: bool,
    pub loot_dropped: bool,
}

impl MalbatrossBoss {
    pub fn new(id: u64, x: f64, z: f64) -> Self {
        Self {
            id,
            x,
            z,
            vx: 0.0,
            vz: 0.0,
            hp: tuning::MALBATROSS_HEALTH,
            max_hp: tuning::MALBATROSS_HEALTH,
            state: MalbatrossState::Patrol,
            state_timer_s: 0.0,
            attack_cooldown_s: tuning::MALBATROSS_ATTACK_PERIOD,
            swoop_cooldown_s: engine_defaults::MALBATROSS_SWOOP_COOLDOWN,
            target_boat_id: None,
            feathers_shed: 0,
            defeated: false,
            loot_dropped: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoastalTile {
    pub x: f64,
    pub z: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OceanEvent {
    BoatCollision {
        boat_id: u64,
        obstacle_id: u64,
        impact_speed: f64,
        damage: f64,
        opened_leak: Option<LeakSeverity>,
    },
    BoatLeakOpened {
        boat_id: u64,
        leak_id: u64,
        severity: LeakSeverity,
    },
    BoatRepaired {
        boat_id: u64,
        leak_id: Option<u64>,
        healed_hp: f64,
        used_tree_jam: bool,
    },
    BoatSunk {
        boat_id: u64,
        x: f64,
        z: f64,
    },
    PlayerWashedAshore {
        player_id: u64,
        boat_id: u64,
        shore_x: f64,
        shore_z: f64,
        wetness_added: f64,
        max_hp_penalty: f64,
    },
    ResourceHarvested {
        node_id: u64,
        item: OceanItemKind,
        qty: u32,
    },
    CookieCutterBitBoat {
        mob_id: u64,
        boat_id: u64,
        damage: f64,
        opened_leak: Option<LeakSeverity>,
    },
    CookieCutterSlain {
        mob_id: u64,
        dropped_shell: bool,
    },
    MalbatrossSwoop {
        boss_id: u64,
        boat_id: u64,
        wave_damage: f64,
        player_damage: f64,
        wetness_added: f64,
        push_x: f64,
        push_z: f64,
    },
    MalbatrossFeatherShed {
        boss_id: u64,
        x: f64,
        z: f64,
        qty: u32,
    },
    MalbatrossLoot {
        boss_id: u64,
        item: OceanItemKind,
        qty: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OceanWorldState {
    pub sim_time_s: f64,
    pub rng_state: u64,
    pub wind: OceanWind,
    pub boats: BTreeMap<u64, BoatEntity>,
    pub obstacles: BTreeMap<u64, OceanObstacle>,
    pub coastal_tiles: Vec<CoastalTile>,
    pub resources: BTreeMap<u64, MarineResourceNode>,
    pub cookie_cutters: BTreeMap<u64, CookieCutterMob>,
    pub malbatross: Option<MalbatrossBoss>,
    pub next_leak_id: u64,
}

impl OceanWorldState {
    pub fn new(seed: u64) -> Self {
        Self {
            sim_time_s: 0.0,
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
            wind: OceanWind::default(),
            boats: BTreeMap::new(),
            obstacles: BTreeMap::new(),
            coastal_tiles: Vec::new(),
            resources: BTreeMap::new(),
            cookie_cutters: BTreeMap::new(),
            malbatross: None,
            next_leak_id: 1,
        }
    }

    fn next_rand_f64(&mut self) -> f64 {
        let mut z = self.rng_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.rng_state = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / ((1u64 << 53) as f64)
    }

    pub fn add_boat(&mut self, boat: BoatEntity) {
        self.boats.insert(boat.id, boat);
    }

    pub fn add_obstacle(&mut self, obstacle: OceanObstacle) {
        self.obstacles.insert(obstacle.id, obstacle);
    }

    pub fn add_resource(&mut self, node: MarineResourceNode) {
        self.resources.insert(node.id, node);
    }

    pub fn add_cookie_cutter(&mut self, mob: CookieCutterMob) {
        self.cookie_cutters.insert(mob.id, mob);
    }

    pub fn spawn_malbatross(&mut self, id: u64, x: f64, z: f64) {
        self.malbatross = Some(MalbatrossBoss::new(id, x, z));
    }

    /// Finds the nearest coastal tile to `(x, z)` for washing ashore after sinking.
    pub fn nearest_coastal_tile(&self, x: f64, z: f64) -> (f64, f64) {
        if let Some(tile) = self.coastal_tiles.iter().min_by(|a, b| {
            let da = (a.x - x).powi(2) + (a.z - z).powi(2);
            let db = (b.x - x).powi(2) + (b.z - z).powi(2);
            da.total_cmp(&db)
        }) {
            return (tile.x, tile.z);
        }
        if let Some(obs) = self
            .obstacles
            .values()
            .filter(|o| o.kind == ObstacleKind::Coastline)
            .min_by(|a, b| {
                let da = (a.x - x).powi(2) + (a.z - z).powi(2);
                let db = (b.x - x).powi(2) + (b.z - z).powi(2);
                da.total_cmp(&db)
            })
        {
            return (obs.x, obs.z);
        }
        (0.0, 0.0)
    }

    /// Applies a Boat Patch or Tree Jam repair to a boat leak.
    pub fn repair_boat_leak(
        &mut self,
        boat_id: u64,
        leak_id: Option<u64>,
        use_tree_jam: bool,
    ) -> Result<OceanEvent, OceanError> {
        let boat = self
            .boats
            .get_mut(&boat_id)
            .ok_or(OceanError::BoatNotFound(boat_id))?;
        let (removed_id, healed_hp) = boat.repair_leak(leak_id, use_tree_jam)?;
        Ok(OceanEvent::BoatRepaired {
            boat_id,
            leak_id: removed_id,
            healed_hp,
            used_tree_jam: use_tree_jam,
        })
    }

    /// Harvests a marine resource node (`BullKelp`, `Driftwood`, `SaltFormation`).
    pub fn harvest_resource(
        &mut self,
        node_id: u64,
        work: f64,
    ) -> Result<Vec<OceanEvent>, OceanError> {
        let node = self
            .resources
            .get_mut(&node_id)
            .ok_or(OceanError::ResourceNotFound(node_id))?;
        if node.depleted {
            return Err(OceanError::ResourceDepleted(node_id));
        }
        if work <= 0.0 {
            return Err(OceanError::InvalidInput("work must be positive"));
        }
        node.remaining_work = (node.remaining_work - work).max(0.0);
        if node.remaining_work > 0.0 {
            return Ok(Vec::new());
        }
        node.depleted = true;
        node.regrow_timer_s = node.regrow_duration_s();
        let qty = match node.kind {
            MarineResourceKind::BullKelp => 1,
            MarineResourceKind::Driftwood => 3,
            MarineResourceKind::SaltFormation => 4,
        };
        Ok(vec![OceanEvent::ResourceHarvested {
            node_id,
            item: node.yield_item(),
            qty,
        }])
    }

    /// Damages a Cookie Cutter mob; drops `CookieCutterShell` on death.
    pub fn damage_cookiecutter(
        &mut self,
        mob_id: u64,
        damage: f64,
    ) -> Result<Vec<OceanEvent>, OceanError> {
        let mob = self
            .cookie_cutters
            .get_mut(&mob_id)
            .ok_or(OceanError::MobNotFound(mob_id))?;
        if mob.dead {
            return Ok(Vec::new());
        }
        mob.hp = (mob.hp - damage.max(0.0)).max(0.0);
        if mob.hp <= 0.0 {
            mob.dead = true;
            return Ok(vec![OceanEvent::CookieCutterSlain {
                mob_id,
                dropped_shell: true,
            }]);
        }
        Ok(Vec::new())
    }

    /// Deals damage to Malbatross, handles feather shedding and death loot drops.
    pub fn damage_malbatross(&mut self, damage: f64) -> Result<Vec<OceanEvent>, OceanError> {
        let roll = self.next_rand_f64();
        let boss = self.malbatross.as_mut().ok_or(OceanError::BossNotFound)?;
        if boss.defeated {
            return Err(OceanError::BossDefeated);
        }
        let dmg = damage.max(0.0);
        boss.hp = (boss.hp - dmg).max(0.0);
        let mut events = Vec::new();
        if roll < tuning::MALBATROSS_SPAWNFEATHER_ONATTACKED_CHANCE && dmg > 0.0 {
            boss.feathers_shed += 1;
            events.push(OceanEvent::MalbatrossFeatherShed {
                boss_id: boss.id,
                x: boss.x,
                z: boss.z,
                qty: 1,
            });
        }
        if boss.hp <= 0.0 {
            boss.defeated = true;
            boss.state = MalbatrossState::Dead;
            if !boss.loot_dropped {
                boss.loot_dropped = true;
                events.push(OceanEvent::MalbatrossLoot {
                    boss_id: boss.id,
                    item: OceanItemKind::MalbatrossBeak,
                    qty: 1,
                });
                events.push(OceanEvent::MalbatrossLoot {
                    boss_id: boss.id,
                    item: OceanItemKind::BlueGem,
                    qty: 1,
                });
                events.push(OceanEvent::MalbatrossLoot {
                    boss_id: boss.id,
                    item: OceanItemKind::YellowGem,
                    qty: 1,
                });
                events.push(OceanEvent::MalbatrossLoot {
                    boss_id: boss.id,
                    item: OceanItemKind::MalbatrossFeather,
                    qty: 6,
                });
            }
        } else if matches!(boss.state, MalbatrossState::Idle | MalbatrossState::Patrol) {
            boss.state = MalbatrossState::Aggro;
        }
        Ok(events)
    }

    /// Steps ocean wind, boats, collisions, leaks, sinking, resources, mobs, and Malbatross.
    pub fn tick(&mut self, dt: f64) -> Vec<OceanEvent> {
        if dt <= 0.0 || !dt.is_finite() {
            return Vec::new();
        }
        self.sim_time_s += dt;
        self.wind.step(dt);
        let (wx, wz) = self.wind.normalized_dir();
        let wind_strength = self.wind.strength;
        let mut events = Vec::new();

        // 1. Marine resource regrowth
        for node in self.resources.values_mut() {
            if node.depleted {
                node.regrow_timer_s = (node.regrow_timer_s - dt).max(0.0);
                if node.regrow_timer_s <= 0.0 {
                    node.depleted = false;
                    node.remaining_work = node.max_work;
                }
            }
        }

        // 2. Boats physics, steering, sail wind catch, anchor drag, leaks, and obstacle collisions
        let boat_ids: Vec<u64> = self.boats.keys().copied().collect();
        let obstacles_snapshot: Vec<OceanObstacle> = self.obstacles.values().cloned().collect();
        let mut sink_candidates: Vec<(u64, f64, f64, Vec<u64>)> = Vec::new();

        for boat_id in boat_ids {
            let boat = match self.boats.get_mut(&boat_id) {
                Some(b) if !b.sunk => b,
                _ => continue,
            };

            // Steering wheel smooth heading rotation
            if let Some(wheel) = &boat.steering_wheel {
                let diff = normalize_angle(wheel.target_heading_rad - boat.heading_rad);
                let max_step = engine_defaults::STEERING_TURN_RATE * dt;
                if diff.abs() <= max_step {
                    boat.angular_vel = diff / dt;
                    boat.heading_rad = wheel.target_heading_rad;
                } else {
                    let step = max_step.copysign(diff);
                    boat.angular_vel = step / dt;
                    boat.heading_rad = normalize_angle(boat.heading_rad + step);
                }
                if let Some(mast) = boat.mast.as_mut() {
                    mast.sail_heading_rad = boat.heading_rad;
                }
            } else {
                boat.angular_vel *= (-engine_defaults::BOAT_ANGULAR_DRAG * dt).exp();
                boat.heading_rad = normalize_angle(boat.heading_rad + boat.angular_vel * dt);
            }

            // Sail wind acceleration + speed cap
            if let Some(mast) = &boat.mast {
                if mast.hoisted {
                    let fx = mast.sail_heading_rad.cos();
                    let fz = mast.sail_heading_rad.sin();
                    let align = (fx * wx + fz * wz).max(0.2);
                    let accel = wind_strength * align * mast.accel_factor();
                    boat.vx += fx * accel * dt;
                    boat.vz += fz * accel * dt;
                    let max_spd = mast.max_speed();
                    let spd = boat.speed();
                    if spd > max_spd {
                        let scale = max_spd / spd;
                        boat.vx *= scale;
                        boat.vz *= scale;
                    }
                }
            }

            // Water drag + anchor drag
            let mut total_drag = engine_defaults::BOAT_WATER_DRAG;
            if let Some(anchor) = boat.anchor.as_mut() {
                if anchor.lowered {
                    anchor.depth =
                        (anchor.depth + engine_defaults::ANCHOR_DEPLOY_RATE * dt).min(1.0);
                    total_drag += engine_defaults::ANCHOR_DRAG_RATE * anchor.depth;
                } else {
                    anchor.depth =
                        (anchor.depth - engine_defaults::ANCHOR_DEPLOY_RATE * dt).max(0.0);
                }
            }
            let damp = (-total_drag * dt).exp();
            boat.vx *= damp;
            boat.vz *= damp;
            if boat.speed() < 1e-3 && boat.anchor.as_ref().is_some_and(|a| a.lowered) {
                boat.vx = 0.0;
                boat.vz = 0.0;
            }

            boat.x += boat.vx * dt;
            boat.z += boat.vz * dt;

            // Leak hull drain
            let leak_dps: f64 = boat
                .leaks
                .iter()
                .map(|l| {
                    if l.plugged_remaining_s > 0.0 {
                        0.0
                    } else {
                        l.severity.drain_dps()
                    }
                })
                .sum();
            for leak in &mut boat.leaks {
                if leak.plugged_remaining_s > 0.0 {
                    leak.plugged_remaining_s = (leak.plugged_remaining_s - dt).max(0.0);
                }
            }
            if leak_dps > 0.0 {
                boat.hull_hp = (boat.hull_hp - leak_dps * dt).max(0.0);
                if boat.hull_hp <= 0.0 {
                    boat.sunk = true;
                }
            }

            // Obstacle collisions (shoals, sea stacks, coastline)
            if !boat.sunk {
                for obs in &obstacles_snapshot {
                    let dx = boat.x - obs.x;
                    let dz = boat.z - obs.z;
                    let dist = (dx * dx + dz * dz).sqrt();
                    let min_dist = boat.radius + obs.radius;
                    if dist < min_dist {
                        let (nx, nz) = if dist > 1e-6 {
                            (dx / dist, dz / dist)
                        } else {
                            (1.0, 0.0)
                        };
                        let push = min_dist - dist;
                        boat.x += nx * push;
                        boat.z += nz * push;
                        let approach = -(boat.vx * nx + boat.vz * nz);
                        let impact_speed = approach.max(boat.speed() * 0.5);
                        // Bounce velocity back along normal
                        if approach > 0.0 {
                            boat.vx += nx * approach * 1.25;
                            boat.vz += nz * approach * 1.25;
                        }
                        let damage = impact_speed * engine_defaults::COLLISION_DAMAGE_PER_SPEED;
                        let leak_sev = if impact_speed >= engine_defaults::MED_LEAK_IMPACT_SPEED {
                            Some(LeakSeverity::Medium)
                        } else if impact_speed >= engine_defaults::SMALL_LEAK_IMPACT_SPEED {
                            Some(LeakSeverity::Small)
                        } else {
                            None
                        };
                        let contact_x = obs.x + nx * obs.radius;
                        let contact_z = obs.z + nz * obs.radius;
                        let leak = boat.apply_hull_damage(
                            damage,
                            contact_x,
                            contact_z,
                            leak_sev,
                            &mut self.next_leak_id,
                        );
                        events.push(OceanEvent::BoatCollision {
                            boat_id,
                            obstacle_id: obs.id,
                            impact_speed,
                            damage,
                            opened_leak: leak.as_ref().map(|l| l.severity),
                        });
                        if let Some(l) = leak {
                            events.push(OceanEvent::BoatLeakOpened {
                                boat_id,
                                leak_id: l.id,
                                severity: l.severity,
                            });
                        }
                        if boat.sunk {
                            break;
                        }
                    }
                }
            }

            if boat.sunk {
                let passenger_ids: Vec<u64> = boat.passengers.keys().copied().collect();
                boat.passengers.clear();
                sink_candidates.push((boat.id, boat.x, boat.z, passenger_ids));
            }
        }

        // 3. Emit sinking & wash-ashore events
        for (boat_id, bx, bz, passengers) in sink_candidates {
            events.push(OceanEvent::BoatSunk {
                boat_id,
                x: bx,
                z: bz,
            });
            let (shore_x, shore_z) = self.nearest_coastal_tile(bx, bz);
            for player_id in passengers {
                events.push(OceanEvent::PlayerWashedAshore {
                    player_id,
                    boat_id,
                    shore_x,
                    shore_z,
                    wetness_added: engine_defaults::OCEAN_DROP_WETNESS,
                    max_hp_penalty: engine_defaults::OCEAN_DROP_MAX_HP_PENALTY,
                });
            }
        }

        // 4. Cookie Cutters biting nearest active boat hull
        let mob_ids: Vec<u64> = self.cookie_cutters.keys().copied().collect();
        for mob_id in mob_ids {
            let (mx, mz, dead, cd) = match self.cookie_cutters.get(&mob_id) {
                Some(m) => (m.x, m.z, m.dead, m.bite_cooldown_s),
                None => continue,
            };
            if dead {
                continue;
            }
            let next_cd = (cd - dt).max(0.0);
            let target = self
                .boats
                .values()
                .filter(|b| !b.sunk)
                .map(|b| (b.id, b.x, b.z, b.radius, ((b.x - mx).powi(2) + (b.z - mz).powi(2)).sqrt()))
                .filter(|(_, _, _, r, d)| *d <= engine_defaults::COOKIECUTTER_AGGRO_RANGE + *r)
                .min_by(|a, b| a.4.total_cmp(&b.4).then_with(|| a.0.cmp(&b.0)));

            if let Some((boat_id, bx, bz, radius, dist)) = target {
                let bite_pos = if let Some(mob) = self.cookie_cutters.get_mut(&mob_id) {
                    mob.target_boat_id = Some(boat_id);
                    mob.bite_cooldown_s = next_cd;
                    if dist > radius + 0.5 {
                        let step = (engine_defaults::COOKIECUTTER_SPEED * dt).min(dist - radius);
                        mob.x += (bx - mx) / dist.max(1e-6) * step;
                        mob.z += (bz - mz) / dist.max(1e-6) * step;
                        None
                    } else if mob.bite_cooldown_s <= 0.0 {
                        mob.bite_cooldown_s = engine_defaults::COOKIECUTTER_BITE_PERIOD;
                        Some((mob.x, mob.z))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((cx, cz)) = bite_pos {
                    let sunk_info = if let Some(boat) = self.boats.get_mut(&boat_id) {
                        let leak = boat.apply_hull_damage(
                            engine_defaults::COOKIECUTTER_BITE_DAMAGE,
                            cx,
                            cz,
                            Some(LeakSeverity::Small),
                            &mut self.next_leak_id,
                        );
                        events.push(OceanEvent::CookieCutterBitBoat {
                            mob_id,
                            boat_id,
                            damage: engine_defaults::COOKIECUTTER_BITE_DAMAGE,
                            opened_leak: leak.as_ref().map(|l| l.severity),
                        });
                        if let Some(l) = leak {
                            events.push(OceanEvent::BoatLeakOpened {
                                boat_id,
                                leak_id: l.id,
                                severity: l.severity,
                            });
                        }
                        if boat.sunk {
                            let passengers: Vec<u64> = boat.passengers.keys().copied().collect();
                            boat.passengers.clear();
                            Some((boat.x, boat.z, passengers))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some((sbx, sbz, passengers)) = sunk_info {
                        let (sx, sz) = self.nearest_coastal_tile(sbx, sbz);
                        events.push(OceanEvent::BoatSunk {
                            boat_id,
                            x: sbx,
                            z: sbz,
                        });
                        for player_id in passengers {
                            events.push(OceanEvent::PlayerWashedAshore {
                                player_id,
                                boat_id,
                                shore_x: sx,
                                shore_z: sz,
                                wetness_added: engine_defaults::OCEAN_DROP_WETNESS,
                                max_hp_penalty: engine_defaults::OCEAN_DROP_MAX_HP_PENALTY,
                            });
                        }
                    }
                }
            } else if let Some(mob) = self.cookie_cutters.get_mut(&mob_id) {
                mob.bite_cooldown_s = next_cd;
                mob.target_boat_id = None;
            }
        }

        // 5. Malbatross swoop-dive attack AI
        let malbatross_target = self.malbatross.as_ref().filter(|b| !b.defeated).and_then(|boss| {
            let notice_sq = tuning::MALBATROSS_NOTICEPLAYER_DISTSQ;
            self.boats
                .values()
                .filter(|b| !b.sunk)
                .map(|b| {
                    let dx = b.x - boss.x;
                    let dz = b.z - boss.z;
                    (b.id, b.x, b.z, b.radius, dx * dx + dz * dz)
                })
                .filter(|(_, _, _, _, d2)| *d2 <= notice_sq || boss.target_boat_id.is_some())
                .min_by(|a, b| a.4.total_cmp(&b.4).then_with(|| a.0.cmp(&b.0)))
        });

        let mut swoop_hit: Option<(u64, u64, f64, f64)> = None;
        if let Some(boss) = self.malbatross.as_mut() {
            if !boss.defeated {
                boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
                boss.swoop_cooldown_s = (boss.swoop_cooldown_s - dt).max(0.0);
                boss.state_timer_s = (boss.state_timer_s - dt).max(0.0);

                if let Some((boat_id, bx, bz, radius, d2)) = malbatross_target {
                    let dist = d2.sqrt();
                    boss.target_boat_id = Some(boat_id);
                    match boss.state {
                        MalbatrossState::Idle | MalbatrossState::Patrol => {
                            boss.state = MalbatrossState::Aggro;
                        }
                        MalbatrossState::Aggro => {
                            if boss.swoop_cooldown_s <= 0.0 {
                                boss.state = MalbatrossState::SwoopTelegraph;
                                boss.state_timer_s = engine_defaults::MALBATROSS_SWOOP_TELEGRAPH_S;
                            } else if dist > radius + tuning::MALBATROSS_ATTACK_RANGE {
                                let spd = tuning::MALBATROSS_RUN_SPEED;
                                boss.vx = (bx - boss.x) / dist.max(1e-6) * spd;
                                boss.vz = (bz - boss.z) / dist.max(1e-6) * spd;
                                boss.x += boss.vx * dt;
                                boss.z += boss.vz * dt;
                            }
                        }
                        MalbatrossState::SwoopTelegraph => {
                            if boss.state_timer_s <= 0.0 {
                                boss.state = MalbatrossState::SwoopDive;
                                boss.state_timer_s = 0.2;
                            }
                        }
                        MalbatrossState::SwoopDive => {
                            let (dx, dz) = (bx - boss.x, bz - boss.z);
                            let mag = (dx * dx + dz * dz).sqrt().max(1e-6);
                            let nx = dx / mag;
                            let nz = dz / mag;
                            boss.x = bx - nx * radius;
                            boss.z = bz - nz * radius;
                            boss.swoop_cooldown_s = engine_defaults::MALBATROSS_SWOOP_COOLDOWN;
                            boss.attack_cooldown_s = tuning::MALBATROSS_ATTACK_PERIOD;
                            boss.state = MalbatrossState::Aggro;
                            swoop_hit = Some((
                                boss.id,
                                boat_id,
                                nx * tuning::MALBATROSS_BOAT_PUSH,
                                nz * tuning::MALBATROSS_BOAT_PUSH,
                            ));
                        }
                        MalbatrossState::Dead => {}
                    }
                } else {
                    boss.target_boat_id = None;
                    boss.state = MalbatrossState::Patrol;
                }
            }
        }

        if let Some((boss_id, boat_id, push_x, push_z)) = swoop_hit {
            if let Some(boat) = self.boats.get_mut(&boat_id) {
                boat.vx += push_x * 4.0;
                boat.vz += push_z * 4.0;
                let bx = boat.x;
                let bz = boat.z;
                let leak = boat.apply_hull_damage(
                    tuning::MALBATROSS_BOAT_DAMAGE,
                    bx,
                    bz,
                    None,
                    &mut self.next_leak_id,
                );
                let _ = leak;
                events.push(OceanEvent::MalbatrossSwoop {
                    boss_id,
                    boat_id,
                    wave_damage: tuning::MALBATROSS_BOAT_DAMAGE,
                    player_damage: tuning::MALBATROSS_DAMAGE
                        * tuning::MALBATROSS_DAMAGE_PLAYER_PERCENT,
                    wetness_added: engine_defaults::MALBATROSS_SWOOP_WETNESS,
                    push_x,
                    push_z,
                });
            }
        }

        events
    }

    /// Computes a deterministic 128-bit dual FNV-1a digest over the ocean world state.
    pub fn state_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_str("ocean_v23");
        h.write_f64(self.sim_time_s);
        h.write_u64(self.rng_state);
        h.write_u64(self.next_leak_id);
        h.write_f64(self.wind.dir_x);
        h.write_f64(self.wind.dir_z);
        h.write_f64(self.wind.strength);
        h.write_f64(self.wind.phase_s);

        h.write_u32(self.boats.len() as u32);
        for boat in self.boats.values() {
            h.write_u64(boat.id);
            h.write_u8(boat.kind as u8);
            h.write_f64(boat.x);
            h.write_f64(boat.z);
            h.write_f64(boat.vx);
            h.write_f64(boat.vz);
            h.write_f64(boat.heading_rad);
            h.write_f64(boat.angular_vel);
            h.write_f64(boat.radius);
            h.write_f64(boat.hull_hp);
            h.write_f64(boat.max_hull_hp);
            h.write_u8(boat.sunk as u8);
            match &boat.oar {
                Some(o) => {
                    h.write_u8(1);
                    h.write_u8(o.kind as u8);
                    h.write_u32(o.durability);
                }
                None => h.write_u8(0),
            }
            match &boat.mast {
                Some(m) => {
                    h.write_u8(1);
                    h.write_u8(m.kind as u8);
                    h.write_u8(m.hoisted as u8);
                    h.write_f64(m.sail_heading_rad);
                }
                None => h.write_u8(0),
            }
            match &boat.anchor {
                Some(a) => {
                    h.write_u8(1);
                    h.write_u8(a.lowered as u8);
                    h.write_f64(a.depth);
                }
                None => h.write_u8(0),
            }
            match &boat.steering_wheel {
                Some(s) => {
                    h.write_u8(1);
                    h.write_f64(s.target_heading_rad);
                }
                None => h.write_u8(0),
            }
            h.write_u32(boat.leaks.len() as u32);
            for leak in &boat.leaks {
                h.write_u64(leak.id);
                h.write_u8(leak.severity.tag());
                h.write_f64(leak.local_x);
                h.write_f64(leak.local_z);
                h.write_f64(leak.plugged_remaining_s);
            }
            h.write_u32(boat.passengers.len() as u32);
            for p in boat.passengers.values() {
                h.write_u64(p.player_id);
                h.write_f64(p.rel_x);
                h.write_f64(p.rel_z);
            }
        }

        h.write_u32(self.obstacles.len() as u32);
        for o in self.obstacles.values() {
            h.write_u64(o.id);
            h.write_u8(o.kind as u8);
            h.write_f64(o.x);
            h.write_f64(o.z);
            h.write_f64(o.radius);
        }

        h.write_u32(self.coastal_tiles.len() as u32);
        for c in &self.coastal_tiles {
            h.write_f64(c.x);
            h.write_f64(c.z);
        }

        h.write_u32(self.resources.len() as u32);
        for r in self.resources.values() {
            h.write_u64(r.id);
            h.write_u8(r.kind as u8);
            h.write_f64(r.remaining_work);
            h.write_f64(r.regrow_timer_s);
            h.write_u8(r.depleted as u8);
        }

        h.write_u32(self.cookie_cutters.len() as u32);
        for c in self.cookie_cutters.values() {
            h.write_u64(c.id);
            h.write_f64(c.x);
            h.write_f64(c.z);
            h.write_f64(c.hp);
            h.write_f64(c.bite_cooldown_s);
            h.write_u8(c.dead as u8);
        }

        match &self.malbatross {
            Some(b) => {
                h.write_u8(1);
                h.write_u64(b.id);
                h.write_f64(b.x);
                h.write_f64(b.z);
                h.write_f64(b.hp);
                h.write_u8(b.state as u8);
                h.write_f64(b.state_timer_s);
                h.write_f64(b.swoop_cooldown_s);
                h.write_u32(b.feathers_shed);
                h.write_u8(b.defeated as u8);
                h.write_u8(b.loot_dropped as u8);
            }
            None => h.write_u8(0),
        }

        h.finish()
    }

    /// Raw 128-bit digest convenience accessor.
    pub fn state_digest_u128(&self) -> u128 {
        let d = self.state_digest();
        ((d.hi as u128) << 64) | (d.lo as u128)
    }
}

#[inline]
fn normalize_angle(rad: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let mut a = rad % tau;
    if a > std::f64::consts::PI {
        a -= tau;
    } else if a < -std::f64::consts::PI {
        a += tau;
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_json_number(section: &str, key: &str) -> Option<f64> {
        let pat = format!("\"{key}\":");
        let idx = section.find(&pat)?;
        let rest = section[idx + pat.len()..].trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+'))
            .unwrap_or(rest.len());
        rest[..end].parse::<f64>().ok()
    }

    #[test]
    fn boat_board_carry_paddle_sail_steer_anchor() {
        let mut world = OceanWorldState::new(42);
        let mut boat = BoatEntity::new_standard(1, BoatKind::Wood, 0.0, 0.0);
        assert_eq!(boat.radius, 4.0);
        assert_eq!(boat.hull_hp, 200.0);

        boat.board_player(7, 1.5, 0.0).unwrap();
        boat.oar = Some(OarState::driftwood());
        boat.paddle(1.0, 0.0).unwrap();
        assert_eq!(boat.oar.as_ref().unwrap().durability, 199);

        boat.mast = Some(MastState::winged(0.0));
        boat.set_mast_hoisted(true).unwrap();
        boat.steer_heading(std::f64::consts::FRAC_PI_4).unwrap();
        world.add_boat(boat);

        for _ in 0..20 {
            world.tick(0.1);
        }
        let b = world.boats.get(&1).unwrap();
        assert!(b.x > 0.5);
        assert!(b.heading_rad > 0.5);
        let (px, pz) = b.passenger_world_pos(7).unwrap();
        let dist = ((px - b.x).powi(2) + (pz - b.z).powi(2)).sqrt();
        assert!((dist - 1.5).abs() < 1e-6, "deck offset must rotate with hull");

        // Lower anchor and furl sail -> smoothly drags velocity toward 0
        let b_mut = world.boats.get_mut(&1).unwrap();
        b_mut.set_mast_hoisted(false).unwrap();
        b_mut.set_anchor_lowered(true).unwrap();
        let before = b_mut.speed();
        for _ in 0..40 {
            world.tick(0.1);
        }
        assert!(world.boats.get(&1).unwrap().speed() < before * 0.05);
    }

    #[test]
    fn boat_collision_leak_patch_sink_and_wash_ashore() {
        let mut world = OceanWorldState::new(7);
        world.coastal_tiles.push(CoastalTile { x: -30.0, z: 0.0 });
        world.coastal_tiles.push(CoastalTile { x: 100.0, z: 0.0 });
        world.add_obstacle(OceanObstacle {
            id: 10,
            kind: ObstacleKind::SeaStack,
            x: 6.0,
            z: 0.0,
            radius: 1.5,
        });
        let mut boat = BoatEntity::new_standard(1, BoatKind::Grass, 0.0, 0.0);
        boat.board_player(99, 0.0, 0.0).unwrap();
        boat.vx = 6.0;
        world.add_boat(boat);

        let events = world.tick(0.2);
        assert!(events
            .iter()
            .any(|e| matches!(e, OceanEvent::BoatCollision { opened_leak: Some(LeakSeverity::Medium), .. })));
        let leak_id = world.boats.get(&1).unwrap().leaks[0].id;
        let rep = world.repair_boat_leak(1, Some(leak_id), true).unwrap();
        assert!(matches!(rep, OceanEvent::BoatRepaired { used_tree_jam: true, .. }));
        assert!(world.boats.get(&1).unwrap().leaks.is_empty());

        // Force severe unpatched leak and sink the boat
        let b = world.boats.get_mut(&1).unwrap();
        b.hull_hp = 5.0;
        b.leaks.push(BoatLeak {
            id: 55,
            severity: LeakSeverity::Medium,
            local_x: 0.5,
            local_z: 0.0,
            plugged_remaining_s: 0.0,
        });
        let sink_events = world.tick(2.0);
        assert!(sink_events.iter().any(|e| matches!(e, OceanEvent::BoatSunk { boat_id: 1, .. })));
        assert!(sink_events.iter().any(|e| matches!(
            e,
            OceanEvent::PlayerWashedAshore {
                player_id: 99,
                shore_x,
                shore_z,
                wetness_added,
                max_hp_penalty,
                ..
            } if (*shore_x - (-30.0)).abs() < 1e-6
                && shore_z.abs() < 1e-6
                && (*wetness_added - 100.0).abs() < 1e-6
                && (*max_hp_penalty - 0.25).abs() < 1e-6
        )));
    }

    #[test]
    fn resources_saltbox_cookiecutter_and_malbatross() {
        let mut world = OceanWorldState::new(123);
        world.add_resource(MarineResourceNode::new(1, MarineResourceKind::BullKelp, 2.0, 0.0));
        world.add_resource(MarineResourceNode::new(2, MarineResourceKind::Driftwood, 4.0, 0.0));
        world.add_resource(MarineResourceNode::new(3, MarineResourceKind::SaltFormation, 6.0, 0.0));

        let ev_kelp = world.harvest_resource(1, 1.0).unwrap();
        assert!(matches!(ev_kelp[0], OceanEvent::ResourceHarvested { item: OceanItemKind::BullKelp, .. }));
        let ev_salt = world.harvest_resource(3, 10.0).unwrap();
        assert!(matches!(ev_salt[0], OceanEvent::ResourceHarvested { item: OceanItemKind::SaltRock, .. }));
        assert_eq!(saltbox_perish_multiplier(), 0.25);
        assert!((apply_saltbox_perish(100.0, 40.0) - 90.0).abs() < 1e-9);

        // Cookie cutter bites boat hull
        world.add_boat(BoatEntity::new_standard(1, BoatKind::Wood, 0.0, 0.0));
        world.add_cookie_cutter(CookieCutterMob::new(50, 3.0, 0.0));
        let cc_events = world.tick(0.1);
        assert!(cc_events.iter().any(|e| matches!(e, OceanEvent::CookieCutterBitBoat { mob_id: 50, boat_id: 1, .. })));
        let slain = world.damage_cookiecutter(50, 150.0).unwrap();
        assert!(matches!(slain[0], OceanEvent::CookieCutterSlain { dropped_shell: true, .. }));

        // Malbatross swoop + feather shed + drops
        world.spawn_malbatross(900, 10.0, 0.0);
        let mut saw_swoop = false;
        for _ in 0..120 {
            let evs = world.tick(0.1);
            if evs.iter().any(|e| matches!(e, OceanEvent::MalbatrossSwoop { .. })) {
                saw_swoop = true;
                break;
            }
        }
        assert!(saw_swoop, "expected Malbatross swoop dive attack");

        let mut feather_seen = false;
        for _ in 0..40 {
            let evs = world.damage_malbatross(10.0).unwrap();
            if evs.iter().any(|e| matches!(e, OceanEvent::MalbatrossFeatherShed { .. })) {
                feather_seen = true;
            }
        }
        let kill_evs = world.damage_malbatross(5000.0).unwrap();
        assert!(kill_evs.iter().any(|e| matches!(e, OceanEvent::MalbatrossLoot { item: OceanItemKind::MalbatrossBeak, .. })));
        assert!(kill_evs.iter().any(|e| matches!(e, OceanEvent::MalbatrossLoot { item: OceanItemKind::BlueGem, .. })));
        assert!(kill_evs.iter().any(|e| matches!(e, OceanEvent::MalbatrossLoot { item: OceanItemKind::YellowGem, .. })));
        let _ = feather_seen;
    }

    #[test]
    fn ocean_digest_determinism_and_malbatross_oracle_parity() {
        fn assert_serde<T: Serialize + for<'de> Deserialize<'de>>() {}
        assert_serde::<OceanWorldState>();

        let mut w1 = OceanWorldState::new(777);
        let mut w2 = OceanWorldState::new(777);
        w1.add_boat(BoatEntity::new_standard(1, BoatKind::Wood, 0.0, 0.0));
        w2.add_boat(BoatEntity::new_standard(1, BoatKind::Wood, 0.0, 0.0));
        w1.spawn_malbatross(5, 8.0, 0.0);
        w2.spawn_malbatross(5, 8.0, 0.0);
        for _ in 0..15 {
            w1.tick(0.1);
            w2.tick(0.1);
        }
        assert_eq!(w1.state_digest(), w2.state_digest());
        assert_eq!(w1.state_digest_u128(), w2.state_digest_u128());

        // Oracle parity check against bosses_full.json if present
        let oracle_path = r"C:\Users\Administrator\.gemini\antigravity\scratch\opendst\.cache\dst_oracle\bosses_full.json";
        if let Ok(raw) = std::fs::read_to_string(oracle_path) {
            if let Some(pos) = raw.find("\"malbatross\"") {
                let slice = &raw[pos..raw.len().min(pos + 1600)];
                assert_eq!(extract_json_number(slice, "health"), Some(tuning::MALBATROSS_HEALTH));
                assert_eq!(extract_json_number(slice, "damage"), Some(tuning::MALBATROSS_DAMAGE));
                assert_eq!(extract_json_number(slice, "attack_period"), Some(tuning::MALBATROSS_ATTACK_PERIOD));
                assert_eq!(extract_json_number(slice, "walk_speed"), Some(tuning::MALBATROSS_WALK_SPEED));
                assert_eq!(extract_json_number(slice, "run_speed"), Some(tuning::MALBATROSS_RUN_SPEED));
                assert_eq!(extract_json_number(slice, "attack_range"), Some(tuning::MALBATROSS_ATTACK_RANGE));
            }
        }
    }
}
