//! Deterministic native Day-1 survival simulation.

use serde::de::{Error as DeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

pub mod tuning {
    pub const WILSON_HEALTH: f32 = 150.0;
    pub const WILSON_HUNGER: f32 = 150.0;
    pub const WILSON_SANITY: f32 = 200.0;
    pub const WILSON_RUN_SPEED: f32 = 6.0;
    pub const SEG_TIME: f32 = 30.0;
    pub const DAY_SEGMENTS: u8 = 10;
    pub const DUSK_SEGMENTS: u8 = 4;
    pub const NIGHT_SEGMENTS: u8 = 2;
    pub const TOTAL_DAY_TIME: f32 = 480.0;
    pub const WILSON_HUNGER_RATE: f32 = 75.0 / 480.0;
    pub const STARVE_KILL_TIME: f32 = 120.0;
    pub const STARVE_DAMAGE_RATE: f32 = 150.0 / 120.0;
    pub const SANITY_NIGHT_MID: f32 = -5.0 / 60.0;
    pub const SANITY_NIGHT_DARK: f32 = -50.0 / 60.0;
    pub const SANITY_NIGHT_DRAIN_RATE: f32 = SANITY_NIGHT_MID;
    pub const AXE_USES: u16 = 100;
    pub const EVERGREEN_CHOPS_SMALL: u8 = 5;
    pub const EVERGREEN_CHOPS_NORMAL: u8 = 10;
    pub const EVERGREEN_CHOPS_TALL: u8 = 15;
    pub const CALORIES_TINY: f32 = 9.375;
    pub const CALORIES_SMALL: f32 = 12.5;
    pub const HEALING_TINY: f32 = 1.0;
    pub const CAMPFIRE_FUEL_START: f32 = 135.0;
    pub const CAMPFIRE_FUEL_MAX: f32 = 270.0;
    pub const CAMPFIRE_LIGHT_RADIUS: f32 = 12.0;
    pub const SMALL_FUEL: f32 = 15.0;
    pub const MED_FUEL: f32 = 45.0;
    pub const LARGE_FUEL: f32 = 180.0;
    pub const FUEL_SMALL: f32 = SMALL_FUEL;
    pub const FUEL_MED: f32 = MED_FUEL;
    pub const CHARLIE_WARN_SECONDS: f32 = 5.0;
    pub const CHARLIE_ATTACK_SECONDS: f32 = 8.0;
    pub const CHARLIE_DAMAGE: f32 = 100.0;
    pub const INTERACT_RADIUS: f32 = 3.2;
    pub const PICKUP_RADIUS: f32 = 2.6;
    pub const INVENTORY_SLOTS: usize = 15;

    pub fn engine_tuning_entries() -> [(&'static str, f64); 22] {
        [
            ("SEG_TIME", f64::from(SEG_TIME)),
            ("TOTAL_DAY_TIME", f64::from(TOTAL_DAY_TIME)),
            ("WILSON_HEALTH", f64::from(WILSON_HEALTH)),
            ("WILSON_HUNGER", f64::from(WILSON_HUNGER)),
            ("WILSON_SANITY", f64::from(WILSON_SANITY)),
            ("WILSON_HUNGER_RATE", f64::from(WILSON_HUNGER_RATE)),
            ("WILSON_RUN_SPEED", f64::from(WILSON_RUN_SPEED)),
            ("STARVE_KILL_TIME", f64::from(STARVE_KILL_TIME)),
            ("AXE_USES", f64::from(AXE_USES)),
            ("EVERGREEN_CHOPS_SMALL", f64::from(EVERGREEN_CHOPS_SMALL)),
            ("EVERGREEN_CHOPS_NORMAL", f64::from(EVERGREEN_CHOPS_NORMAL)),
            ("EVERGREEN_CHOPS_TALL", f64::from(EVERGREEN_CHOPS_TALL)),
            ("CALORIES_TINY", f64::from(CALORIES_TINY)),
            ("CALORIES_SMALL", f64::from(CALORIES_SMALL)),
            ("HEALING_TINY", f64::from(HEALING_TINY)),
            ("CAMPFIRE_FUEL_MAX", f64::from(CAMPFIRE_FUEL_MAX)),
            ("CAMPFIRE_FUEL_START", f64::from(CAMPFIRE_FUEL_START)),
            ("SMALL_FUEL", f64::from(SMALL_FUEL)),
            ("MED_FUEL", f64::from(MED_FUEL)),
            ("LARGE_FUEL", f64::from(LARGE_FUEL)),
            ("SANITY_NIGHT_MID", f64::from(SANITY_NIGHT_MID)),
            ("SANITY_NIGHT_DARK", f64::from(SANITY_NIGHT_DARK)),
        ]
    }
}

macro_rules! numeric_enum {
    ($name:ident { $($variant:ident = $code:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum $name { $($variant = $code),+ }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where S: Serializer {
                serializer.serialize_u8(*self as u8)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where D: Deserializer<'de> {
                struct EnumVisitor;
                impl<'de> Visitor<'de> for EnumVisitor {
                    type Value = $name;
                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str(concat!("a numeric ", stringify!($name), " code"))
                    }
                    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
                    where E: DeError {
                        match value { $($code => Ok($name::$variant),)+ _ => Err(E::custom(concat!("invalid ", stringify!($name), " code"))) }
                    }
                    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
                    where E: DeError {
                        if value < 0 { return Err(E::custom(concat!("invalid ", stringify!($name), " code"))); }
                        self.visit_u64(value as u64)
                    }
                }
                deserializer.deserialize_u8(EnumVisitor)
            }
        }
    };
}

numeric_enum!(ItemKind {
    None = 0,
    Twigs = 1,
    CutGrass = 2,
    Flint = 3,
    Log = 4,
    Berries = 5,
    Pinecone = 6,
    Axe = 7,
});

impl ItemKind {
    pub const fn max_stack(&self) -> u16 {
        match self {
            Self::Twigs | Self::CutGrass | Self::Flint | Self::Berries | Self::Pinecone => 40,
            Self::Log => 20,
            Self::Axe => 1,
            Self::None => 0,
        }
    }

    pub const fn prefab_id(&self) -> u16 {
        match self {
            Self::None => 0,
            Self::Twigs => 9,
            Self::CutGrass => 10,
            Self::Flint => 5,
            Self::Log => 8,
            Self::Berries => 11,
            Self::Pinecone => 12,
            Self::Axe => 13,
        }
    }

    pub const fn prefab_name(&self) -> &'static str {
        match self {
            Self::None => "",
            Self::Twigs => "twigs",
            Self::CutGrass => "cutgrass",
            Self::Flint => "flint",
            Self::Log => "log",
            Self::Berries => "berries",
            Self::Pinecone => "pinecone",
            Self::Axe => "axe",
        }
    }
}

numeric_enum!(CraftRecipe { Axe = 1, Campfire = 2 });
numeric_enum!(DayPhase { Day = 0, Dusk = 1, Night = 2 });
numeric_enum!(PromptKind {
    None = 0,
    PickSapling = 1,
    PickGrass = 2,
    PickBerryBush = 3,
    PickupItem = 4,
    ChopEvergreen = 5,
    NeedAxeForTree = 6,
    RefuelCampfire = 7,
});
numeric_enum!(EntityAnimState {
    Idle = 0,
    Run = 1,
    Chop = 2,
    Depleted = 3,
    LitSmall = 4,
    LitMed = 5,
    LitLarge = 6,
    Extinguished = 7,
});

pub fn pack_sg_facing(state: EntityAnimState, facing: u8) -> u8 {
    ((state as u8) << 2) | (facing & 0x03)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldClock {
    pub day: u32,
    pub time_in_day: f32,
}

impl Default for WorldClock {
    fn default() -> Self {
        Self { day: 1, time_in_day: 0.0 }
    }
}

impl WorldClock {
    pub fn phase(&self) -> DayPhase {
        let dusk_start = f32::from(tuning::DAY_SEGMENTS) * tuning::SEG_TIME;
        let night_start = dusk_start + f32::from(tuning::DUSK_SEGMENTS) * tuning::SEG_TIME;
        if self.time_in_day < dusk_start {
            DayPhase::Day
        } else if self.time_in_day < night_start {
            DayPhase::Dusk
        } else {
            DayPhase::Night
        }
    }

    pub fn phase_progress(&self) -> f32 {
        let (start, duration) = match self.phase() {
            DayPhase::Day => (0.0, f32::from(tuning::DAY_SEGMENTS) * tuning::SEG_TIME),
            DayPhase::Dusk => (
                f32::from(tuning::DAY_SEGMENTS) * tuning::SEG_TIME,
                f32::from(tuning::DUSK_SEGMENTS) * tuning::SEG_TIME,
            ),
            DayPhase::Night => (
                f32::from(tuning::DAY_SEGMENTS + tuning::DUSK_SEGMENTS) * tuning::SEG_TIME,
                f32::from(tuning::NIGHT_SEGMENTS) * tuning::SEG_TIME,
            ),
        };
        ((self.time_in_day - start) / duration).clamp(0.0, 1.0)
    }

    pub fn advance(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let total = self.time_in_day + dt;
        if total >= tuning::TOTAL_DAY_TIME {
            let days = (total / tuning::TOTAL_DAY_TIME).floor();
            self.day = self.day.saturating_add(days.min(u32::MAX as f32) as u32);
            self.time_in_day = total.rem_euclid(tuning::TOTAL_DAY_TIME);
        } else {
            self.time_in_day = total;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventorySlot {
    pub item: ItemKind,
    pub count: u16,
    pub uses: u16,
}

impl Default for InventorySlot {
    fn default() -> Self {
        Self { item: ItemKind::None, count: 0, uses: 0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSurvivalState {
    pub entity_id: u32,
    pub player_slot: u32,
    pub x: f32,
    pub z: f32,
    pub move_x: f32,
    pub move_z: f32,
    pub facing: u8,
    pub anim_state: EntityAnimState,
    pub chop_anim_ticks: u8,
    pub health: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub slots: [InventorySlot; tuning::INVENTORY_SLOTS],
    pub hands: InventorySlot,
    pub dark_timer: f32,
    pub charlie_warning: bool,
    pub in_light: bool,
    pub alive: bool,
    pub items_picked: u32,
    pub trees_chopped: u32,
    pub axes_crafted: u32,
    pub campfires_crafted: u32,
    pub charlie_hits: u32,
}

impl PlayerSurvivalState {
    fn new(player_slot: u32) -> Self {
        let offset = if player_slot == 0 { 0.0 } else { (player_slot as f32) * 1.25 };
        Self {
            entity_id: u32::MAX.wrapping_sub(player_slot),
            player_slot,
            x: offset,
            z: 0.0,
            move_x: 0.0,
            move_z: 0.0,
            facing: 0,
            anim_state: EntityAnimState::Idle,
            chop_anim_ticks: 0,
            health: tuning::WILSON_HEALTH,
            hunger: tuning::WILSON_HUNGER,
            sanity: tuning::WILSON_SANITY,
            slots: [InventorySlot::default(); tuning::INVENTORY_SLOTS],
            hands: InventorySlot::default(),
            dark_timer: 0.0,
            charlie_warning: false,
            in_light: true,
            alive: true,
            items_picked: 0,
            trees_chopped: 0,
            axes_crafted: 0,
            campfires_crafted: 0,
            charlie_hits: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SurvivalEntityKind {
    Evergreen { chops_left: u8, max_chops: u8 },
    Sapling { regrow_secs: f32 },
    Grass { regrow_secs: f32 },
    BerryBush { regrow_secs: f32 },
    GroundItem { item: ItemKind, count: u16, uses: u16 },
    Campfire { fuel: f32, max_fuel: f32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurvivalEntity {
    pub id: u32,
    pub x: f32,
    pub z: f32,
    pub kind: SurvivalEntityKind,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SurvivalCommand {
    MoveIntent { player_slot: u32, x: f32, z: f32 },
    SmartAction { player_slot: u32 },
    CraftRecipe { player_slot: u32, recipe: CraftRecipe },
    UseSlot { player_slot: u32, slot: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurvivalNetEntity {
    pub entity_id: u32,
    pub x: f32,
    pub z: f32,
    pub prefab_id: u16,
    pub sg_and_facing: u8,
    pub hp_pct: u8,
    pub light_intensity_u8: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day1World {
    pub seed: u64,
    pub tick: u64,
    pub clock: WorldClock,
    pub half_bound: f32,
    pub players: Vec<PlayerSurvivalState>,
    pub entities: Vec<SurvivalEntity>,
    pub next_entity_id: u32,
    rng_state: u64,
}

impl Day1World {
    pub fn new_day1_clearing(seed: u64) -> Self {
        let mut world = Self {
            seed,
            tick: 0,
            clock: WorldClock::default(),
            half_bound: 120.0,
            players: vec![PlayerSurvivalState::new(0)],
            entities: Vec::with_capacity(180),
            next_entity_id: 1,
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
        };
        let mut placed = Vec::new();
        for _ in 0..10 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Sapling { regrow_secs: 0.0 }, alive: true }); }
        for _ in 0..12 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Grass { regrow_secs: 0.0 }, alive: true }); }
        for _ in 0..8 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| world_ground(id, x, z, ItemKind::Flint, 1, 0)); }
        for _ in 0..8 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::BerryBush { regrow_secs: 0.0 }, alive: true }); }
        for chops in [5, 10, 15, 5, 10, 15, 5, 10, 15, 5, 10, 15, 5, 10] {
            world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Evergreen { chops_left: chops, max_chops: chops }, alive: true });
        }
        for index in 0..120 {
            let choice = world.next_random() % 10;
            world.spawn_near(&mut placed, 34.0, 90.0, |id, x, z| {
                let kind = if choice < 6 {
                    let chops = [5, 10, 15][(index as usize + choice as usize) % 3];
                    SurvivalEntityKind::Evergreen { chops_left: chops, max_chops: chops }
                } else if choice < 8 {
                    SurvivalEntityKind::BerryBush { regrow_secs: 0.0 }
                } else if choice == 8 {
                    SurvivalEntityKind::Sapling { regrow_secs: 0.0 }
                } else {
                    SurvivalEntityKind::Grass { regrow_secs: 0.0 }
                };
                SurvivalEntity { id, x, z, kind, alive: true }
            });
        }
        world
    }

    fn spawn_near<F>(&mut self, placed: &mut Vec<(f32, f32)>, min_radius: f32, max_radius: f32, make: F)
    where F: Fn(u32, f32, f32) -> SurvivalEntity {
        for _ in 0..20_000 {
            let x = self.random_range(-max_radius, max_radius);
            let z = self.random_range(-max_radius, max_radius);
            let radius_sq = x * x + z * z;
            if radius_sq < min_radius * min_radius || radius_sq > max_radius * max_radius {
                continue;
            }
            if placed.iter().any(|&(px, pz)| (px - x) * (px - x) + (pz - z) * (pz - z) < 6.25) {
                continue;
            }
            let id = self.allocate_entity_id();
            self.entities.push(make(id, x, z));
            placed.push((x, z));
            return;
        }
    }

    fn next_random(&mut self) -> u64 {
        let mut value = self.rng_state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.rng_state = value;
        value
    }

    fn random_range(&mut self, min: f32, max: f32) -> f32 {
        let unit = (self.next_random() >> 40) as f32 / ((1u32 << 24) as f32);
        min + (max - min) * unit
    }

    fn allocate_entity_id(&mut self) -> u32 {
        let id = self.next_entity_id;
        self.next_entity_id = self.next_entity_id.wrapping_add(1).max(1);
        id
    }

    pub fn ensure_player(&mut self, player_slot: u32) -> &mut PlayerSurvivalState {
        if let Some(index) = self.players.iter().position(|player| player.player_slot == player_slot) {
            return &mut self.players[index];
        }
        self.players.push(PlayerSurvivalState::new(player_slot));
        self.players.sort_by_key(|player| player.player_slot);
        let index = self.players.iter().position(|player| player.player_slot == player_slot).expect("inserted player");
        &mut self.players[index]
    }

    pub fn step_tick(&mut self, dt: f32, time_scale: f32, commands: &[SurvivalCommand]) {
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let safe_scale = if time_scale.is_finite() { time_scale.clamp(0.0, 120.0) } else { 0.0 };
        let effective_dt = safe_dt * safe_scale;
        for player in &mut self.players {
            player.move_x = 0.0;
            player.move_z = 0.0;
        }
        let mut order: Vec<usize> = (0..commands.len()).collect();
        order.sort_by_key(|&index| (command_player_slot(&commands[index]), index));
        for index in order {
            let command = &commands[index];
            let slot = command_player_slot(command);
            self.ensure_player(slot);
            match command {
                SurvivalCommand::MoveIntent { x, z, .. } => {
                    if !x.is_finite() || !z.is_finite() { continue; }
                    let length_sq = x * x + z * z;
                    let scale = if length_sq > 1.0 { length_sq.sqrt().recip() } else { 1.0 };
                    let player = self.player_mut(slot);
                    player.move_x = *x * scale;
                    player.move_z = *z * scale;
                }
                SurvivalCommand::SmartAction { .. } => self.smart_action(slot),
                SurvivalCommand::CraftRecipe { recipe, .. } => self.craft(slot, *recipe),
                SurvivalCommand::UseSlot { slot: inventory_slot, .. } => self.use_slot(slot, *inventory_slot),
            }
        }

        for player in &mut self.players {
            if !player.alive { continue; }
            player.x = (player.x + player.move_x * tuning::WILSON_RUN_SPEED * safe_dt).clamp(-118.0, 118.0);
            player.z = (player.z + player.move_z * tuning::WILSON_RUN_SPEED * safe_dt).clamp(-118.0, 118.0);
            if player.move_x.abs() >= player.move_z.abs() && player.move_x != 0.0 {
                player.facing = if player.move_x > 0.0 { 0 } else { 1 };
            } else if player.move_z != 0.0 {
                player.facing = if player.move_z < 0.0 { 2 } else { 3 };
            }
            if player.chop_anim_ticks > 0 { player.chop_anim_ticks -= 1; }
            player.anim_state = if player.chop_anim_ticks > 0 { EntityAnimState::Chop }
                else if player.move_x != 0.0 || player.move_z != 0.0 { EntityAnimState::Run }
                else { EntityAnimState::Idle };
        }

        self.clock.advance(effective_dt);
        self.tick = self.tick.saturating_add(1);
        for entity in &mut self.entities {
            if !entity.alive { continue; }
            match &mut entity.kind {
                SurvivalEntityKind::Campfire { fuel, .. } if *fuel > 0.0 => *fuel = (*fuel - effective_dt).max(0.0),
                SurvivalEntityKind::Sapling { regrow_secs }
                | SurvivalEntityKind::Grass { regrow_secs }
                | SurvivalEntityKind::BerryBush { regrow_secs } if *regrow_secs > 0.0 => *regrow_secs = (*regrow_secs - effective_dt).max(0.0),
                _ => {}
            }
        }

        let phase = self.clock.phase();
        let is_night = phase == DayPhase::Night;
        let is_dusk = phase == DayPhase::Dusk;
        let lights: Vec<(f32, f32)> = self.entities.iter().filter_map(|entity| {
            if !entity.alive { return None; }
            match entity.kind {
                SurvivalEntityKind::Campfire { fuel, .. } if fuel > 0.0 => Some((entity.x, entity.z)),
                _ => None,
            }
        }).collect();
        for player in &mut self.players {
            if !player.alive { continue; }
            let old_hunger = player.hunger;
            let hunger_loss = tuning::WILSON_HUNGER_RATE * effective_dt;
            player.hunger = (player.hunger - hunger_loss).max(0.0);
            if old_hunger <= 0.0 {
                player.health = (player.health - tuning::STARVE_DAMAGE_RATE * effective_dt).max(0.0);
            } else if hunger_loss > old_hunger {
                player.health = (player.health - tuning::STARVE_DAMAGE_RATE * (hunger_loss - old_hunger) / tuning::WILSON_HUNGER_RATE).max(0.0);
            }
            player.in_light = !is_night || lights.iter().any(|&(x, z)| distance_sq(player.x, player.z, x, z) <= tuning::CAMPFIRE_LIGHT_RADIUS * tuning::CAMPFIRE_LIGHT_RADIUS);
            if !player.in_light {
                player.sanity = (player.sanity + tuning::SANITY_NIGHT_DARK * effective_dt).max(0.0);
            } else if is_dusk || is_night {
                player.sanity = (player.sanity + tuning::SANITY_NIGHT_MID * effective_dt).max(0.0);
            }
            if player.in_light {
                player.dark_timer = 0.0;
                player.charlie_warning = false;
            } else {
                player.dark_timer += effective_dt;
                player.charlie_warning = player.dark_timer >= tuning::CHARLIE_WARN_SECONDS;
                while player.dark_timer >= tuning::CHARLIE_ATTACK_SECONDS && player.alive {
                    player.health = (player.health - tuning::CHARLIE_DAMAGE).max(0.0);
                    player.charlie_hits = player.charlie_hits.saturating_add(1);
                    player.dark_timer -= tuning::CHARLIE_ATTACK_SECONDS - tuning::CHARLIE_WARN_SECONDS;
                    if player.health <= 0.0 { player.alive = false; }
                }
            }
            if player.health <= 0.0 { player.alive = false; }
        }
    }

    fn player_mut(&mut self, slot: u32) -> &mut PlayerSurvivalState {
        let index = self.players.iter().position(|player| player.player_slot == slot).expect("player ensured");
        &mut self.players[index]
    }

    fn smart_action(&mut self, player_slot: u32) {
        let (px, pz) = match self.players.iter().find(|player| player.player_slot == player_slot) {
            Some(player) if player.alive => (player.x, player.z),
            _ => return,
        };
        let candidate = self.entities.iter().enumerate().filter_map(|(index, entity)| {
            if !entity.alive || distance_sq(px, pz, entity.x, entity.z) > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS { return None; }
            let active = match &entity.kind {
                SurvivalEntityKind::Sapling { regrow_secs } | SurvivalEntityKind::Grass { regrow_secs } | SurvivalEntityKind::BerryBush { regrow_secs } => *regrow_secs <= 0.0,
                SurvivalEntityKind::Campfire { fuel, max_fuel } => *fuel < *max_fuel,
                _ => true,
            };
            active.then_some((distance_sq(px, pz, entity.x, entity.z), entity.id, index))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let Some((_, _, index)) = candidate else { return; };
        let (kind, x, z) = {
            let entity = &self.entities[index];
            (entity.kind.clone(), entity.x, entity.z)
        };
        match kind {
            SurvivalEntityKind::GroundItem { item, count, uses } => {
                let remaining = add_item(self.player_mut(player_slot), item, count, uses);
                let picked = count - remaining;
                if picked > 0 {
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(picked as u32);
                    if remaining == 0 { self.entities[index].alive = false; }
                    else if let SurvivalEntityKind::GroundItem { count, .. } = &mut self.entities[index].kind { *count = remaining; }
                }
            }
            SurvivalEntityKind::Sapling { regrow_secs } if regrow_secs <= 0.0 => {
                if add_item(self.player_mut(player_slot), ItemKind::Twigs, 1, 0) == 0 {
                    if let SurvivalEntityKind::Sapling { regrow_secs } = &mut self.entities[index].kind { *regrow_secs = 240.0; }
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(1);
                }
            }
            SurvivalEntityKind::Grass { regrow_secs } if regrow_secs <= 0.0 => {
                if add_item(self.player_mut(player_slot), ItemKind::CutGrass, 1, 0) == 0 {
                    if let SurvivalEntityKind::Grass { regrow_secs } = &mut self.entities[index].kind { *regrow_secs = 240.0; }
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(1);
                }
            }
            SurvivalEntityKind::BerryBush { regrow_secs } if regrow_secs <= 0.0 => {
                if add_item(self.player_mut(player_slot), ItemKind::Berries, 1, 0) == 0 {
                    if let SurvivalEntityKind::BerryBush { regrow_secs } = &mut self.entities[index].kind { *regrow_secs = 240.0; }
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(1);
                }
            }
            SurvivalEntityKind::Evergreen { chops_left, max_chops } => {
                let player = self.player_mut(player_slot);
                if player.hands.item != ItemKind::Axe || player.hands.uses == 0 { return; }
                let remaining = chops_left.saturating_sub(1);
                player.hands.uses -= 1;
                player.chop_anim_ticks = 6;
                if player.hands.uses == 0 { player.hands = InventorySlot::default(); }
                if let SurvivalEntityKind::Evergreen { chops_left, .. } = &mut self.entities[index].kind { *chops_left = remaining; }
                if remaining == 0 {
                    self.entities[index].alive = false;
                    self.player_mut(player_slot).trees_chopped = self.player_mut(player_slot).trees_chopped.saturating_add(1);
                    self.spawn_ground(x - 0.7, z, ItemKind::Log, 2, 0);
                    self.spawn_ground(x + 0.7, z, ItemKind::Pinecone, 1, 0);
                }
                let _ = max_chops;
            }
            SurvivalEntityKind::Campfire { fuel, max_fuel } if fuel < max_fuel => {
                let player = self.player_mut(player_slot);
                let (item, amount) = if has_item(player, ItemKind::Log, 1) { (ItemKind::Log, tuning::FUEL_MED) }
                    else if has_item(player, ItemKind::Twigs, 1) { (ItemKind::Twigs, tuning::FUEL_SMALL) }
                    else if has_item(player, ItemKind::CutGrass, 1) { (ItemKind::CutGrass, tuning::FUEL_SMALL) }
                    else { return; };
                remove_items(player, &[(item, 1)]);
                if let SurvivalEntityKind::Campfire { fuel, max_fuel } = &mut self.entities[index].kind { *fuel = (*fuel + amount).min(*max_fuel); }
            }
            _ => {}
        }
    }

    fn craft(&mut self, player_slot: u32, recipe: CraftRecipe) {
        let player_index = match self.players.iter().position(|player| player.player_slot == player_slot && player.alive) {
            Some(index) => index,
            _ => return,
        };
        let ingredients: &[(ItemKind, u16)] = match recipe {
            CraftRecipe::Axe => &[(ItemKind::Twigs, 1), (ItemKind::Flint, 1)],
            CraftRecipe::Campfire => &[(ItemKind::CutGrass, 3), (ItemKind::Log, 2)],
        };
        let player = &self.players[player_index];
        if !has_all_items(player, ingredients) { return; }
        if matches!(recipe, CraftRecipe::Axe) && player.hands.item != ItemKind::None {
            let mut probe = player.clone();
            remove_items(&mut probe, ingredients);
            if !probe.slots.iter().any(|slot| slot.item == ItemKind::None || slot.count == 0) {
                return;
            }
        }
        let player = &mut self.players[player_index];
        remove_items(player, ingredients);
        match recipe {
            CraftRecipe::Axe => {
                let axe = InventorySlot { item: ItemKind::Axe, count: 1, uses: tuning::AXE_USES };
                if player.hands.item == ItemKind::None {
                    player.hands = axe;
                } else {
                    let leftover = add_item(player, ItemKind::Axe, 1, tuning::AXE_USES);
                    debug_assert_eq!(leftover, 0, "axe capacity pre-check guaranteed free slot");
                }
                player.axes_crafted = player.axes_crafted.saturating_add(1);
            }
            CraftRecipe::Campfire => {
                let (dx, dz) = match player.facing { 0 => (1.0, 0.0), 1 => (-1.0, 0.0), 2 => (0.0, -1.0), _ => (0.0, 1.0) };
                let x = (player.x + dx * 2.2).clamp(-118.0, 118.0);
                let z = (player.z + dz * 2.2).clamp(-118.0, 118.0);
                player.campfires_crafted = player.campfires_crafted.saturating_add(1);
                let id = self.allocate_entity_id();
                self.entities.push(SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Campfire { fuel: tuning::CAMPFIRE_FUEL_START, max_fuel: tuning::CAMPFIRE_FUEL_MAX }, alive: true });
            }
        }
    }

    fn use_slot(&mut self, player_slot: u32, slot: u8) {
        if usize::from(slot) >= tuning::INVENTORY_SLOTS { return; }
        let player_index = match self.players.iter().position(|player| player.player_slot == player_slot && player.alive) { Some(index) => index, None => return };
        let item = self.players[player_index].slots[usize::from(slot)];
        match item.item {
            ItemKind::Axe => {
                self.players[player_index].slots[usize::from(slot)] = self.players[player_index].hands;
                self.players[player_index].hands = item;
            }
            ItemKind::Berries if item.count > 0 => {
                let player = &mut self.players[player_index];
                player.slots[usize::from(slot)].count -= 1;
                if player.slots[usize::from(slot)].count == 0 { player.slots[usize::from(slot)] = InventorySlot::default(); }
                player.hunger = (player.hunger + tuning::CALORIES_TINY).min(tuning::WILSON_HUNGER);
            }
            ItemKind::Log | ItemKind::Twigs | ItemKind::CutGrass if item.count > 0 => {
                let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
                let target = self.entities.iter().enumerate().filter_map(|(index, entity)| {
                    if !entity.alive || distance_sq(px, pz, entity.x, entity.z) > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS { return None; }
                    match &entity.kind { SurvivalEntityKind::Campfire { fuel, max_fuel } if fuel < max_fuel => Some((distance_sq(px, pz, entity.x, entity.z), entity.id, index)), _ => None }
                }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                if let Some((_, _, index)) = target {
                    self.players[player_index].slots[usize::from(slot)].count -= 1;
                    if self.players[player_index].slots[usize::from(slot)].count == 0 { self.players[player_index].slots[usize::from(slot)] = InventorySlot::default(); }
                    let amount = if item.item == ItemKind::Log { tuning::FUEL_MED } else { tuning::FUEL_SMALL };
                    if let SurvivalEntityKind::Campfire { fuel, max_fuel } = &mut self.entities[index].kind { *fuel = (*fuel + amount).min(*max_fuel); }
                }
            }
            _ => {}
        }
    }

    fn spawn_ground(&mut self, x: f32, z: f32, item: ItemKind, count: u16, uses: u16) {
        let id = self.allocate_entity_id();
        self.entities.push(world_ground(id, x, z, item, count, uses));
    }

    pub fn nearest_prompt(&self, player_slot: u32) -> (PromptKind, u32) {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot && player.alive) else { return (PromptKind::None, 0); };
        self.entities.iter().filter_map(|entity| {
            if !entity.alive { return None; }
            let distance = distance_sq(player.x, player.z, entity.x, entity.z);
            if distance > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS { return None; }
            let prompt = match &entity.kind {
                SurvivalEntityKind::GroundItem { .. } => PromptKind::PickupItem,
                SurvivalEntityKind::Sapling { regrow_secs } if *regrow_secs <= 0.0 => PromptKind::PickSapling,
                SurvivalEntityKind::Grass { regrow_secs } if *regrow_secs <= 0.0 => PromptKind::PickGrass,
                SurvivalEntityKind::BerryBush { regrow_secs } if *regrow_secs <= 0.0 => PromptKind::PickBerryBush,
                SurvivalEntityKind::Evergreen { .. } => if player.hands.item == ItemKind::Axe && player.hands.uses > 0 { PromptKind::ChopEvergreen } else { PromptKind::NeedAxeForTree },
                SurvivalEntityKind::Campfire { fuel, max_fuel } if *fuel < *max_fuel => PromptKind::RefuelCampfire,
                _ => return None,
            };
            Some((distance, entity.id, prompt))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, id, prompt)| (prompt, id)).unwrap_or((PromptKind::None, 0))
    }

    pub fn craftable_mask(&self, player_slot: u32) -> u8 {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot) else { return 0; };
        let mut mask = 0;
        if has_all_items(player, &[(ItemKind::Twigs, 1), (ItemKind::Flint, 1)]) { mask |= 1; }
        if has_all_items(player, &[(ItemKind::CutGrass, 3), (ItemKind::Log, 2)]) { mask |= 2; }
        mask
    }

    pub fn iter_net_entities(&self) -> Vec<SurvivalNetEntity> {
        let mut result = Vec::with_capacity(self.players.len() + self.entities.len());
        for player in &self.players {
            if !player.alive { continue; }
            result.push(SurvivalNetEntity {
                entity_id: player.entity_id,
                x: player.x,
                z: player.z,
                prefab_id: 1,
                sg_and_facing: pack_sg_facing(player.anim_state, player.facing),
                hp_pct: percentage(player.health, tuning::WILSON_HEALTH),
                light_intensity_u8: 0,
            });
        }
        for entity in &self.entities {
            if !entity.alive { continue; }
            let (prefab_id, anim, hp_pct, light) = match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => (2, if *chops_left == 0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, percentage(f32::from(*chops_left), f32::from(*max_chops)), 0),
                SurvivalEntityKind::Sapling { regrow_secs } => (3, if *regrow_secs > 0.0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, 100, 0),
                SurvivalEntityKind::Grass { regrow_secs } => (4, if *regrow_secs > 0.0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, 100, 0),
                SurvivalEntityKind::BerryBush { regrow_secs } => (6, if *regrow_secs > 0.0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, 100, 0),
                SurvivalEntityKind::GroundItem { item, .. } => (item.prefab_id(), EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::Campfire { fuel, max_fuel } => {
                    let anim = if *fuel <= 0.0 { EntityAnimState::Extinguished } else if *fuel < 30.0 { EntityAnimState::LitSmall } else if *fuel < 60.0 { EntityAnimState::LitMed } else { EntityAnimState::LitLarge };
                    (7, anim, percentage(*fuel, *max_fuel), if *fuel > 0.0 { 255 } else { 0 })
                }
            };
            result.push(SurvivalNetEntity { entity_id: entity.id, x: entity.x, z: entity.z, prefab_id, sg_and_facing: pack_sg_facing(anim, 0), hp_pct, light_intensity_u8: light });
        }
        result.sort_by_key(|entity| entity.entity_id);
        result
    }

    pub fn survival_digest(&self) -> [u8; 16] {
        use crate::DigestHasher;
        let mut hasher = DigestHasher::new();
        hasher.write_u64(self.seed);
        hasher.write_u64(self.tick);
        hasher.write_u32(self.clock.day);
        hasher.write_f32(self.clock.time_in_day);
        hasher.write_f32(self.half_bound);
        hasher.write_u32(self.players.len() as u32);
        for player in &self.players {
            hasher.write_u32(player.entity_id);
            hasher.write_u32(player.player_slot);
            hasher.write_f32(player.x); hasher.write_f32(player.z);
            hasher.write_f32(player.move_x); hasher.write_f32(player.move_z);
            hasher.write_u8(player.facing); hasher.write_u8(player.anim_state as u8); hasher.write_u8(player.chop_anim_ticks);
            hasher.write_f32(player.health); hasher.write_f32(player.hunger); hasher.write_f32(player.sanity);
            hasher.write_f32(player.dark_timer); hasher.write_u8(u8::from(player.charlie_warning)); hasher.write_u8(u8::from(player.in_light)); hasher.write_u8(u8::from(player.alive));
            hasher.write_u32(player.items_picked); hasher.write_u32(player.trees_chopped); hasher.write_u32(player.axes_crafted); hasher.write_u32(player.campfires_crafted); hasher.write_u32(player.charlie_hits);
            write_inventory(&mut hasher, player.hands);
            for slot in player.slots { write_inventory(&mut hasher, slot); }
        }
        hasher.write_u32(self.entities.len() as u32);
        for entity in &self.entities {
            hasher.write_u32(entity.id); hasher.write_f32(entity.x); hasher.write_f32(entity.z); hasher.write_u8(u8::from(entity.alive));
            match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => { hasher.write_u8(0); hasher.write_u8(*chops_left); hasher.write_u8(*max_chops); }
                SurvivalEntityKind::Sapling { regrow_secs } => { hasher.write_u8(1); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::Grass { regrow_secs } => { hasher.write_u8(2); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::BerryBush { regrow_secs } => { hasher.write_u8(3); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::GroundItem { item, count, uses } => { hasher.write_u8(4); hasher.write_u8(*item as u8); hasher.write_u16(*count); hasher.write_u16(*uses); }
                SurvivalEntityKind::Campfire { fuel, max_fuel } => { hasher.write_u8(5); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
            }
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    pub fn survival_digest_hex(&self) -> String {
        self.survival_digest().iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

fn command_player_slot(command: &SurvivalCommand) -> u32 {
    match command {
        SurvivalCommand::MoveIntent { player_slot, .. }
        | SurvivalCommand::SmartAction { player_slot }
        | SurvivalCommand::CraftRecipe { player_slot, .. }
        | SurvivalCommand::UseSlot { player_slot, .. } => *player_slot,
    }
}

fn distance_sq(x1: f32, z1: f32, x2: f32, z2: f32) -> f32 {
    (x1 - x2) * (x1 - x2) + (z1 - z2) * (z1 - z2)
}

fn percentage(value: f32, max: f32) -> u8 {
    if max <= 0.0 { 0 } else { ((value / max).clamp(0.0, 1.0) * 100.0).round() as u8 }
}

fn world_ground(id: u32, x: f32, z: f32, item: ItemKind, count: u16, uses: u16) -> SurvivalEntity {
    SurvivalEntity { id, x, z, kind: SurvivalEntityKind::GroundItem { item, count, uses }, alive: true }
}

fn has_item(player: &PlayerSurvivalState, item: ItemKind, count: u16) -> bool {
    player.slots.iter().filter(|slot| slot.item == item).map(|slot| slot.count).sum::<u16>() >= count
}

fn has_all_items(player: &PlayerSurvivalState, ingredients: &[(ItemKind, u16)]) -> bool {
    ingredients.iter().all(|&(item, count)| has_item(player, item, count))
}

fn remove_items(player: &mut PlayerSurvivalState, ingredients: &[(ItemKind, u16)]) {
    for &(item, mut count) in ingredients {
        for slot in &mut player.slots {
            if slot.item != item || count == 0 { continue; }
            let removed = slot.count.min(count);
            slot.count -= removed;
            count -= removed;
            if slot.count == 0 { *slot = InventorySlot::default(); }
        }
    }
}

fn add_item(player: &mut PlayerSurvivalState, item: ItemKind, count: u16, uses: u16) -> u16 {
    if item == ItemKind::None || count == 0 { return count; }
    let max_stack = item.max_stack();
    let mut remaining = count;
    if item != ItemKind::Axe {
        for slot in &mut player.slots {
            if slot.item == item && slot.count < max_stack {
                let added = remaining.min(max_stack - slot.count);
                slot.count += added;
                remaining -= added;
                if remaining == 0 { return 0; }
            }
        }
    }
    for slot in &mut player.slots {
        if slot.item == ItemKind::None {
            let added = remaining.min(max_stack);
            *slot = InventorySlot { item, count: added, uses: if item == ItemKind::Axe { uses } else { 0 } };
            remaining -= added;
            if remaining == 0 { return 0; }
        }
    }
    remaining
}

fn write_inventory(hasher: &mut crate::DigestHasher, slot: InventorySlot) {
    hasher.write_u8(slot.item as u8);
    hasher.write_u16(slot.count);
    hasher.write_u16(slot.uses);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place_one_near<F>(world: &mut Day1World, kind: F) -> usize
    where F: Fn(&SurvivalEntityKind) -> bool {
        for entity in &mut world.entities {
            entity.x = 60.0;
            entity.z = 60.0;
        }
        let index = world.entities.iter().position(|entity| entity.alive && kind(&entity.kind)).expect("matching entity exists");
        world.entities[index].x = 0.8;
        world.entities[index].z = 0.0;
        index
    }

    #[test]
    fn day1_full_survival_arc() {
        let mut world = Day1World::new_day1_clearing(17);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Sapling { .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Grass { .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::BerryBush { .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::GroundItem { item: ItemKind::Flint, .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        assert!(has_item(&world.players[0], ItemKind::Twigs, 1));
        assert!(has_item(&world.players[0], ItemKind::CutGrass, 1));
        assert!(has_item(&world.players[0], ItemKind::Berries, 1));
        assert!(has_item(&world.players[0], ItemKind::Flint, 1));
        assert!(world.craftable_mask(0) & 1 != 0);
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Axe }]);
        assert_eq!(world.players[0].hands.item, ItemKind::Axe);
        for chops in [tuning::EVERGREEN_CHOPS_SMALL, tuning::EVERGREEN_CHOPS_NORMAL] {
            let index = place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Evergreen { max_chops, .. } if *max_chops == chops));
            for _ in 0..chops {
                world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
            }
            assert!(!world.entities[index].alive);
        }
        for entity in &mut world.entities {
            if matches!(&entity.kind, SurvivalEntityKind::GroundItem { item: ItemKind::Log, .. }) { entity.x = 0.8; entity.z = 0.0; }
        }
        for _ in 0..2 { world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]); }
        assert!(has_item(&world.players[0], ItemKind::Log, 4));
        for _ in 0..2 {
            place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Grass { regrow_secs } if *regrow_secs == 0.0));
            world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        }
        assert!(has_item(&world.players[0], ItemKind::CutGrass, 3));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Campfire }]);
        assert_eq!(world.players[0].campfires_crafted, 1);
        world.clock.time_in_day = 419.0;
        world.step_tick(1.0, 1.0, &[]);
        assert_eq!(world.clock.phase(), DayPhase::Night);
        assert!(world.players[0].in_light);
        assert_eq!(world.players[0].charlie_hits, 0);
        world.players[0].x = 30.0;
        world.step_tick(5.0, 1.0, &[]);
        assert!(world.players[0].charlie_warning);
        world.step_tick(3.0, 1.0, &[]);
        assert_eq!(world.players[0].charlie_hits, 1);
        assert_eq!(world.players[0].health, 50.0);
    }

    #[test]
    fn starvation_damages_at_authoritative_rate() {
        let mut world = Day1World::new_day1_clearing(2);
        let player = world.ensure_player(0);
        player.hunger = 0.0;
        world.step_tick(2.0, 1.0, &[]);
        assert_eq!(world.players[0].health, tuning::WILSON_HEALTH - 2.0 * tuning::STARVE_DAMAGE_RATE);
    }

    #[test]
    fn identical_command_streams_have_identical_digests() {
        let mut left = Day1World::new_day1_clearing(0x1234);
        let mut right = Day1World::new_day1_clearing(0x1234);
        let stream = [
            SurvivalCommand::MoveIntent { player_slot: 0, x: 0.5, z: 0.5 },
            SurvivalCommand::SmartAction { player_slot: 0 },
            SurvivalCommand::MoveIntent { player_slot: 1, x: -1.0, z: 0.0 },
        ];
        for _ in 0..50 {
            left.step_tick(0.25, 2.0, &stream);
            right.step_tick(0.25, 2.0, &stream);
            assert_eq!(left.survival_digest_hex(), right.survival_digest_hex());
        }
    }

    #[test]
    fn spawn_layout_and_numeric_codes_are_stable() {
        let world = Day1World::new_day1_clearing(9);
        assert!(world.entities.iter().filter(|entity| matches!(entity.kind, SurvivalEntityKind::Sapling { .. })).count() >= 10);
        assert!(world.entities.iter().filter(|entity| matches!(entity.kind, SurvivalEntityKind::Grass { .. })).count() >= 12);
        assert!(world.entities.iter().filter(|entity| matches!(entity.kind, SurvivalEntityKind::Evergreen { .. })).count() >= 14);
        assert_eq!(ItemKind::Axe as u8, 7);
        assert_eq!(CraftRecipe::Axe as u8, 1);
        assert_eq!(DayPhase::Night as u8, 2);
        assert_eq!(pack_sg_facing(EntityAnimState::Run, 3), 7);
    }

    #[test]
    fn crafting_axe_with_full_backpack_and_occupied_hands_preserves_ingredients() {
        let mut world = Day1World::new_day1_clearing(42);
        let player = world.ensure_player(0);
        player.hands = InventorySlot { item: ItemKind::Axe, count: 1, uses: 50 };
        player.slots[0] = InventorySlot { item: ItemKind::Twigs, count: 5, uses: 0 };
        player.slots[1] = InventorySlot { item: ItemKind::Flint, count: 5, uses: 0 };
        for slot in 2..tuning::INVENTORY_SLOTS {
            player.slots[slot] = InventorySlot { item: ItemKind::Log, count: 2, uses: 0 };
        }
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Axe }]);
        let player = &world.players[0];
        assert_eq!(player.slots[0].count, 5, "twigs must not be destroyed when backpack is full");
        assert_eq!(player.slots[1].count, 5, "flint must not be destroyed when backpack is full");
        assert_eq!(player.axes_crafted, 0);
    }

    #[test]
    fn dead_player_cannot_use_slot() {
        let mut world = Day1World::new_day1_clearing(43);
        let player = world.ensure_player(0);
        player.alive = false;
        player.health = 0.0;
        player.hunger = 10.0;
        player.slots[0] = InventorySlot { item: ItemKind::Berries, count: 3, uses: 0 };
        world.step_tick(0.0, 1.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: 0 }]);
        assert_eq!(world.players[0].slots[0].count, 3);
        assert_eq!(world.players[0].hunger, 10.0);
    }
}
