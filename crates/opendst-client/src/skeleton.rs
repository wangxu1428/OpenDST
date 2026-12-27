//! Multi-layer Klei `BILD`/`ANIM` skeletal evaluator and equipment paperdoll override engine.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use glam::Vec3;
use opendst_formats::anim::{
    klei_hash, load_anim_zip, parse_anim_bin, AnimClip, AnimElement, AnimFrame, BuildSymbol,
    BuildSymbolFrame, KleiAnimBank, KleiBuild,
};
use opendst_formats::dyn_anim::DynAnimPackage;
use opendst_vfs::VirtualFs;

use crate::types::{SpriteBatch, SpriteVertex, TextureUpload};

/// Canonical Klei slot and body symbol names used in DST character rigs and equipment swaps.
pub mod symbols {
    pub const SWAP_OBJECT: &str = "swap_object";
    pub const SWAP_HAT: &str = "swap_hat";
    pub const SWAP_BODY: &str = "swap_body";
    pub const SWAP_BODY_TALL: &str = "swap_body_tall";
    pub const SWAP_FACE: &str = "swap_face";
    pub const HEADBASE: &str = "headbase";
    pub const HEADBASE_HAT: &str = "headbase_hat";
    pub const HAIR: &str = "hair";
    pub const HAIR_HAT: &str = "hair_hat";
    pub const BEARD: &str = "beard";
    pub const TORSO: &str = "torso";
    pub const ARM_UPPER: &str = "arm_upper";
    pub const ARM_UPPER_SKIN: &str = "arm_upper_skin";
    pub const ARM_LOWER: &str = "arm_lower";
    pub const HAND: &str = "hand";
    pub const LEG: &str = "leg";
    pub const FOOT: &str = "foot";
    pub const LANTERN_OVERLAY: &str = "lantern_overlay";
}

/// Default-hidden helper/overlay symbol names stripped unless explicitly unhidden or overridden.
const DEFAULT_HIDDEN_SYMBOLS: &[&str] = &[
    "snow",
    "mouseover",
    "legs_mouseover",
    "shadow",
    "swap_frozen",
];

/// Klei facing bitmask constants from `ANIM` v4 clip headers.
pub mod facing_bits {
    pub const RIGHT: u8 = 0x01;
    pub const UP: u8 = 0x02;
    pub const LEFT: u8 = 0x04;
    pub const DOWN: u8 = 0x08;
    pub const UPRIGHT: u8 = 0x10;
    pub const UPLEFT: u8 = 0x20;
    pub const DOWNRIGHT: u8 = 0x40;
    pub const DOWNLEFT: u8 = 0x80;
    pub const SIDE: u8 = RIGHT | LEFT;
    pub const ALL: u8 = 0xff;
}

/// Opaque handle referencing a parsed [`CachedBuild`] inside [`SkeletonCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuildAssetId(pub u32);

/// Single paperdoll symbol redirection from a base rig slot hash to an override build/symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SymbolOverride {
    pub build_id: BuildAssetId,
    pub symbol_hash: u32,
    pub frame_offset: i32,
}

impl SymbolOverride {
    pub fn new(build_id: BuildAssetId, symbol_hash: u32, frame_offset: i32) -> Self {
        Self {
            build_id,
            symbol_hash,
            frame_offset,
        }
    }

    pub fn from_name(build_id: BuildAssetId, symbol_name: &str, frame_offset: i32) -> Self {
        Self::new(build_id, klei_hash(symbol_name), frame_offset)
    }
}

/// Bounded dynamic asset cache limits preventing unbounded growth over long sessions.
const MAX_CACHED_BUILDS: usize = 256;
const MAX_CACHED_BANKS: usize = 128;
const MAX_NEGATIVE_LOOKUPS: usize = 2048;

/// Maps Klei slot symbol hashes (`swap_object`, `swap_hat`, `swap_body`, `beard`, ...) to
/// override `(BuildAssetId, symbol_hash, frame_offset)` entries and optional hidden slot masks.
#[derive(Debug, Clone, Default)]
pub struct SymbolOverrideMap {
    overrides: HashMap<u32, SymbolOverride>,
    hidden: HashSet<u32>,
    hidden_layers: HashSet<u32>,
    hat_hides_hair: bool,
}

impl SymbolOverrideMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty() && self.hidden.is_empty()
    }

    pub fn len(&self) -> usize {
        self.overrides.len()
    }

    pub fn clear(&mut self) {
        self.overrides.clear();
        self.hidden.clear();
        self.hat_hides_hair = false;
    }

    pub fn set_override(&mut self, slot_hash: u32, entry: SymbolOverride) {
        self.overrides.insert(slot_hash, entry);
        self.hidden.remove(&slot_hash);
    }

    pub fn set_override_name(
        &mut self,
        slot_name: &str,
        build_id: BuildAssetId,
        target_symbol_name: &str,
        frame_offset: i32,
    ) {
        self.set_override(
            klei_hash(slot_name),
            SymbolOverride::from_name(build_id, target_symbol_name, frame_offset),
        );
    }

    pub fn set_hat_hides_hair(&mut self, hides_hair: bool) {
        self.hat_hides_hair = hides_hair;
    }

    pub fn hat_hides_hair(&self) -> bool {
        self.hat_hides_hair
    }

    pub fn has_hat_override(&self) -> bool {
        self.overrides.contains_key(&klei_hash(symbols::SWAP_HAT))
    }

    pub fn get(&self, slot_hash: u32) -> Option<SymbolOverride> {
        self.overrides.get(&slot_hash).copied()
    }

    pub fn get_by_name(&self, slot_name: &str) -> Option<SymbolOverride> {
        self.get(klei_hash(slot_name))
    }

    pub fn remove(&mut self, slot_hash: u32) -> Option<SymbolOverride> {
        self.overrides.remove(&slot_hash)
    }

    pub fn remove_by_name(&mut self, slot_name: &str) -> Option<SymbolOverride> {
        self.remove(klei_hash(slot_name))
    }

    pub fn hide_symbol(&mut self, symbol_hash: u32) {
        self.hidden.insert(symbol_hash);
    }

    pub fn hide_symbol_name(&mut self, symbol_name: &str) {
        self.hide_symbol(klei_hash(symbol_name));
    }

    pub fn unhide_symbol(&mut self, symbol_hash: u32) {
        self.hidden.remove(&symbol_hash);
    }

    pub fn is_hidden(&self, symbol_hash: u32) -> bool {
        self.hidden.contains(&symbol_hash)
    }

    pub fn hide_layer_name(&mut self, layer_name: &str) {
        self.hidden_layers.insert(klei_hash(layer_name));
    }

    pub fn is_layer_hidden(&self, hash: u32) -> bool {
        self.hidden_layers.contains(&hash)
    }
}

/// Declarative entry describing one Steam DST `anim/*.zip` symbol swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolOverrideSpec {
    pub slot_name: &'static str,
    pub zip_name: &'static str,
    pub target_symbol: &'static str,
    pub frame_offset: i32,
    pub hides_hair: bool,
}

/// Maps `(character_id, hand_item, body_item, head_item)` to Steam DST `anim/*.zip` paperdoll swaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquipmentPaperdollSpec {
    pub character_id: u8,
    pub character_key: &'static str,
    pub character_build_zip: &'static str,
    pub hand_item: u8,
    pub body_item: u8,
    pub head_item: u8,
    overrides: Vec<SymbolOverrideSpec>,
}

impl EquipmentPaperdollSpec {
    /// Build a paperdoll specification from replicated numeric character and `ItemKind` IDs
    /// (`opendst-sim` `ItemKind` codes: 7=Axe, 10=Pickaxe, 11=Torch, 15=Spear, 16=ArmorWood,
    /// 17=ArmorGrass, 33=WinterHat, 34=BeefaloHat, 35=EarmuffsHat, 36=StrawHat, 38=RainHat,
    /// 41=Backpack, 55=Lantern, 56=MinerHat, 67=TopHat, 68=FootballHat, 69=HamBat,
    /// 70=ArmorMarble, 71=NightSword, 72=ArmorSanity).
    pub fn from_equipment(character_id: u8, hand_item: u8, body_item: u8, head_item: u8) -> Self {
        let (character_key, character_build_zip) = character_build_spec(character_id);
        let mut overrides = Vec::with_capacity(4);
        if let Some(hand) = hand_override_for_item(hand_item) {
            overrides.push(hand);
        }
        if let Some(body) = body_override_for_item(body_item) {
            overrides.push(body);
        }
        if let Some(head) = head_override_for_item(head_item) {
            overrides.push(head);
        }
        Self {
            character_id,
            character_key,
            character_build_zip,
            hand_item,
            body_item,
            head_item,
            overrides,
        }
    }

    /// Attach a Wilson beard growth stage (`1` = short, `2` = medium, `3` = long).
    pub fn with_beard_stage(mut self, stage: u8) -> Self {
        let symbol = match stage {
            1 => Some("beard_short"),
            2 => Some("beard_medium"),
            3.. => Some("beard_long"),
            0 => None,
        };
        if let Some(target_symbol) = symbol {
            self.overrides.push(SymbolOverrideSpec {
                slot_name: symbols::BEARD,
                zip_name: "beard.zip",
                target_symbol,
                frame_offset: 0,
                hides_hair: false,
            });
        }
        self
    }

    /// Add an explicit override spec (for example `hat_eyebrella.zip` via [`head_override_by_key`]).
    pub fn with_override(mut self, spec: SymbolOverrideSpec) -> Self {
        self.overrides.retain(|existing| existing.slot_name != spec.slot_name);
        self.overrides.push(spec);
        self
    }

    pub fn overrides(&self) -> &[SymbolOverrideSpec] {
        &self.overrides
    }

    /// Build a paperdoll spec from canonical prefab names (`hand`, `body`, `head`).
    pub fn from_keys(
        character_key: &str,
        hand_key: Option<&str>,
        body_key: Option<&str>,
        head_key: Option<&str>,
    ) -> Self {
        let character_id = character_id_by_key(character_key).unwrap_or(0);
        let (canonical_key, character_build_zip) = character_build_spec(character_id);
        let mut overrides = Vec::with_capacity(4);
        if let Some(hand) = hand_key.and_then(hand_override_by_key) {
            overrides.push(hand);
        }
        if let Some(body) = body_key.and_then(body_override_by_key) {
            overrides.push(body);
        }
        if let Some(head) = head_key.and_then(head_override_by_key) {
            overrides.push(head);
        }
        Self {
            character_id,
            character_key: canonical_key,
            character_build_zip,
            hand_item: 0,
            body_item: 0,
            head_item: 0,
            overrides,
        }
    }

    /// Apply all configured paperdoll equipment overrides via `cache`, verifying symbol presence.
    pub fn apply_equipment_swaps(&self, cache: &mut SkeletonCache) -> SymbolOverrideMap {
        self.build_override_map(cache)
    }

    /// Load all referenced equipment swap zips via `cache`, skipping missing zips/symbols gracefully.
    pub fn build_override_map(&self, cache: &mut SkeletonCache) -> SymbolOverrideMap {
        let mut map = SymbolOverrideMap::new();
        for spec in &self.overrides {
            if let Some(build_id) = cache.load_build_zip(spec.zip_name) {
                let has_sym = cache
                    .get_build(build_id)
                    .is_some_and(|b| b.has_symbol(spec.target_symbol));
                if !has_sym {
                    continue;
                }
                map.set_override_name(spec.slot_name, build_id, spec.target_symbol, spec.frame_offset);
                if spec.slot_name == symbols::SWAP_HAT && spec.hides_hair {
                    map.set_hat_hides_hair(true);
                }
            }
        }
        map
    }
}

/// Type alias matching the Stage 15B paperdoll equipment API naming.
pub type PaperdollEquipment = EquipmentPaperdollSpec;

/// Canonical `(character_key, build_zip)` lookup for all 18 playable DST characters (`0..=17`).
pub const PLAYER_CHARACTER_KEYS: [&str; 18] = [
    "wilson",
    "willow",
    "wolfgang",
    "wendy",
    "wx78",
    "wickerbottom",
    "woodie",
    "wes",
    "waxwell",
    "wathgrithr",
    "webber",
    "winona",
    "warly",
    "wortox",
    "wormwood",
    "wurt",
    "walter",
    "wanda",
];

/// Reverse lookup from canonical DST character prefab key (or display alias) to roster ID `0..=17`.
pub fn character_id_by_key(key: &str) -> Option<u8> {
    match key {
        "wilson" => Some(0),
        "willow" => Some(1),
        "wolfgang" => Some(2),
        "wendy" => Some(3),
        "wx78" => Some(4),
        "wickerbottom" => Some(5),
        "woodie" => Some(6),
        "wes" => Some(7),
        "waxwell" | "maxwell" => Some(8),
        "wathgrithr" | "wigfrid" => Some(9),
        "webber" => Some(10),
        "winona" => Some(11),
        "warly" => Some(12),
        "wortox" => Some(13),
        "wormwood" => Some(14),
        "wurt" => Some(15),
        "walter" => Some(16),
        "wanda" => Some(17),
        _ => None,
    }
}

/// High-level category for skeleton registry LOD and Steam archive resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkeletonCategory {
    Character,
    Boss,
    Mob,
    Boat,
    Structure,
}

/// Registry entry mapping a canonical prefab key to Steam DST `BILD` and `ANIM` zip archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkeletonEntitySpec {
    pub key: &'static str,
    pub build_zip: &'static str,
    pub bank_zips: &'static [&'static str],
    pub fallback_build_zip: Option<&'static str>,
    pub category: SkeletonCategory,
}

const PLAYER_BANKS: &[&str] = &[
    "player_idles.zip",
    "player_basic.zip",
    "player_actions_axe.zip",
    "player_actions_pickaxe.zip",
    "player_actions_shovel.zip",
    "player_attacks.zip",
    "player_actions.zip",
];

const SKELETON_ENTITY_SPECS: &[SkeletonEntitySpec] = &[
    // 18 Playable Characters (DLC 12..=17 use dynamic .dyn in Steam; fall back cleanly to wilson.zip)
    SkeletonEntitySpec { key: "wilson", build_zip: "wilson.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: None, category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "willow", build_zip: "willow.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wolfgang", build_zip: "wolfgang.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wendy", build_zip: "wendy.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wx78", build_zip: "wx78.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wickerbottom", build_zip: "wickerbottom.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "woodie", build_zip: "woodie.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wes", build_zip: "wes.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "waxwell", build_zip: "waxwell.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wathgrithr", build_zip: "wathgrithr.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "webber", build_zip: "webber.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "winona", build_zip: "winona.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "warly", build_zip: "warly.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wortox", build_zip: "wortox.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wormwood", build_zip: "wormwood.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wurt", build_zip: "wurt.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "walter", build_zip: "walter.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    SkeletonEntitySpec { key: "wanda", build_zip: "wanda.zip", bank_zips: PLAYER_BANKS, fallback_build_zip: Some("wilson.zip"), category: SkeletonCategory::Character },
    // 12 Major Bosses
    SkeletonEntitySpec { key: "deerclops", build_zip: "deerclops_build.zip", bank_zips: &["deerclops_basic.zip", "deerclops_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "bearger", build_zip: "bearger_build.zip", bank_zips: &["bearger_basic.zip", "bearger_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "dragonfly", build_zip: "dragonfly_build.zip", bank_zips: &["dragonfly_basic.zip", "dragonfly_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "moose", build_zip: "goosemoose_build.zip", bank_zips: &["goosemoose_basic.zip", "goosemoose_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "antlion", build_zip: "antlion_build.zip", bank_zips: &["antlion_basic.zip", "antlion_action.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "beequeen", build_zip: "bee_queen_build.zip", bank_zips: &["bee_queen_basic.zip", "bee_queen_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "klaus", build_zip: "klaus_build.zip", bank_zips: &["klaus_basic.zip", "klaus_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "toadstool", build_zip: "toadstool_build.zip", bank_zips: &["toadstool_basic.zip", "toadstool_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "malbatross", build_zip: "malbatross_build.zip", bank_zips: &["malbatross_basic.zip", "malbatross_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "stalker_atrium", build_zip: "stalker_atrium_build.zip", bank_zips: &["stalker_atrium.zip", "stalker_basic.zip", "stalker_action.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "alterguardian_phase1", build_zip: "alterguardian_phase1.zip", bank_zips: &["alterguardian_phase1.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    SkeletonEntitySpec { key: "minotaur", build_zip: "rook_rhino.zip", bank_zips: &["rook.zip", "rook_attacks.zip"], fallback_build_zip: None, category: SkeletonCategory::Boss },
    // 13 Key Mobs & Ecosystem (+ existing abigail/worm/firehound/icehound/evergreen)
    SkeletonEntitySpec { key: "spider", build_zip: "spider_build.zip", bank_zips: &["ds_spider_basic.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "hound", build_zip: "hound.zip", bank_zips: &["hound_basic.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "firehound", build_zip: "hound.zip", bank_zips: &["hound_basic.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "icehound", build_zip: "hound.zip", bank_zips: &["hound_basic.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "pigman", build_zip: "pig_build.zip", bank_zips: &["ds_pig_basic.zip", "ds_pig_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "beefalo", build_zip: "beefalo_build.zip", bank_zips: &["beefalo_basic.zip", "beefalo_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "bunnyman", build_zip: "manrabbit_build.zip", bank_zips: &["manrabbit_basic.zip", "manrabbit_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "knight", build_zip: "knight_build.zip", bank_zips: &["knight.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "bishop", build_zip: "bishop_build.zip", bank_zips: &["bishop.zip", "bishop_attack.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "rook", build_zip: "rook_build.zip", bank_zips: &["rook.zip", "rook_attacks.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "tallbird", build_zip: "ds_tallbird_basic.zip", bank_zips: &["ds_tallbird_basic.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "walrus", build_zip: "walrus_build.zip", bank_zips: &["walrus_basic.zip", "walrus_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "tentacle", build_zip: "tentacle.zip", bank_zips: &["tentacle.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "merm", build_zip: "merm_build.zip", bank_zips: &["ds_pig_basic.zip", "ds_pig_actions.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "bat", build_zip: "bat_basic.zip", bank_zips: &["bat_basic.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "abigail", build_zip: "ghost_abigail_build.zip", bank_zips: &["ghost_abigail.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "worm", build_zip: "worm.zip", bank_zips: &["worm.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "crow", build_zip: "crow_build.zip", bank_zips: &["crow.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "robin", build_zip: "robin_build.zip", bank_zips: &["crow.zip"], fallback_build_zip: None, category: SkeletonCategory::Mob },
    SkeletonEntitySpec { key: "robin_winter", build_zip: "robin_winter_build.zip", bank_zips: &["crow.zip"], fallback_build_zip: Some("robin_build.zip"), category: SkeletonCategory::Mob },
    // Boats & Core Interactive Structures (11 + evergreen)
    SkeletonEntitySpec { key: "boat_player", build_zip: "boat_test.zip", bank_zips: &["boat_test.zip"], fallback_build_zip: None, category: SkeletonCategory::Boat },
    SkeletonEntitySpec { key: "cookpot", build_zip: "cook_pot.zip", bank_zips: &["cook_pot.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "researchlab", build_zip: "researchlab.zip", bank_zips: &["researchlab.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "researchlab2", build_zip: "researchlab2.zip", bank_zips: &["researchlab2.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "researchlab4", build_zip: "researchlab4.zip", bank_zips: &["researchlab4.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "campfire", build_zip: "campfire.zip", bank_zips: &["campfire.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "firepit", build_zip: "firepit.zip", bank_zips: &["firepit.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "treasurechest", build_zip: "treasure_chest.zip", bank_zips: &["treasure_chest.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "icebox", build_zip: "ice_box.zip", bank_zips: &["ice_box.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "tent", build_zip: "tent.zip", bank_zips: &["tent.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "beebox", build_zip: "bee_box.zip", bank_zips: &["bee_box.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
    SkeletonEntitySpec { key: "evergreen", build_zip: "evergreen_new.zip", bank_zips: &["evergreen_short_normal.zip"], fallback_build_zip: None, category: SkeletonCategory::Structure },
];

/// Return the full verified multi-entity skeleton registry.
pub fn all_skeleton_entity_specs() -> &'static [SkeletonEntitySpec] {
    SKELETON_ENTITY_SPECS
}

/// Resolve a prefab key (or canonical alias) to its registered [`SkeletonEntitySpec`].
pub fn entity_skeleton_spec(key: &str) -> Option<&'static SkeletonEntitySpec> {
    let canonical = match key {
        "maxwell" => "waxwell",
        "wigfrid" => "wathgrithr",
        "goosemoose" => "moose",
        "boat" => "boat_player",
        other => other,
    };
    SKELETON_ENTITY_SPECS.iter().find(|s| s.key == canonical)
}

/// Canonical `(character_key, build_zip)` lookup for all 18 playable DST characters (`0..=17`).
pub const fn character_build_spec(character_id: u8) -> (&'static str, &'static str) {
    match character_id {
        1 => ("willow", "willow.zip"),
        2 => ("wolfgang", "wolfgang.zip"),
        3 => ("wendy", "wendy.zip"),
        4 => ("wx78", "wx78.zip"),
        5 => ("wickerbottom", "wickerbottom.zip"),
        6 => ("woodie", "woodie.zip"),
        7 => ("wes", "wes.zip"),
        8 => ("waxwell", "waxwell.zip"),
        9 => ("wathgrithr", "wathgrithr.zip"),
        10 => ("webber", "webber.zip"),
        11 => ("winona", "winona.zip"),
        12 => ("warly", "warly.zip"),
        13 => ("wortox", "wortox.zip"),
        14 => ("wormwood", "wormwood.zip"),
        15 => ("wurt", "wurt.zip"),
        16 => ("walter", "walter.zip"),
        17 => ("wanda", "wanda.zip"),
        _ => ("wilson", "wilson.zip"),
    }
}

/// Hand-slot (`swap_object`) override spec mapped from `opendst-sim::ItemKind` numeric code.
pub const fn hand_override_for_item(item_id: u8) -> Option<SymbolOverrideSpec> {
    let (zip_name, target_symbol) = match item_id {
        7 => ("swap_axe.zip", "swap_axe"),
        10 => ("swap_pickaxe.zip", "swap_pickaxe"),
        11 => ("swap_torch.zip", "swap_torch"),
        15 => ("swap_spear.zip", "swap_spear"),
        55 => ("swap_lantern.zip", "swap_lantern"),
        69 => ("swap_ham_bat.zip", "swap_ham_bat"),
        71 => ("swap_nightmaresword.zip", "swap_nightmaresword"),
        _ => return None,
    };
    Some(SymbolOverrideSpec {
        slot_name: symbols::SWAP_OBJECT,
        zip_name,
        target_symbol,
        frame_offset: 0,
        hides_hair: false,
    })
}

/// Body-slot (`swap_body`) override spec mapped from `opendst-sim::ItemKind` numeric code.
pub const fn body_override_for_item(item_id: u8) -> Option<SymbolOverrideSpec> {
    let zip_name = match item_id {
        16 => "armor_wood.zip",
        17 => "armor_grass.zip",
        41 => "swap_backpack.zip",
        70 => "armor_marble.zip",
        72 => "armor_sanity.zip",
        _ => return None,
    };
    Some(SymbolOverrideSpec {
        slot_name: symbols::SWAP_BODY,
        zip_name,
        target_symbol: symbols::SWAP_BODY,
        frame_offset: 0,
        hides_hair: false,
    })
}

/// Head-slot (`swap_hat`) override spec mapped from `opendst-sim::ItemKind` numeric code.
pub const fn head_override_for_item(item_id: u8) -> Option<SymbolOverrideSpec> {
    let (zip_name, hides_hair) = match item_id {
        33 => ("hat_winter.zip", true),
        34 => ("hat_beefalo.zip", true),
        35 => ("hat_earmuffs.zip", false),
        36 => ("hat_straw.zip", true),
        38 => ("hat_rain.zip", true),
        56 => ("hat_miner.zip", true),
        67 => ("hat_top.zip", true),
        68 => ("hat_football.zip", true),
        _ => return None,
    };
    Some(SymbolOverrideSpec {
        slot_name: symbols::SWAP_HAT,
        zip_name,
        target_symbol: symbols::SWAP_HAT,
        frame_offset: 0,
        hides_hair,
    })
}

/// Name-based hand override lookup (covers canonical DST prefab names and swap aliases).
pub fn hand_override_by_key(key: &str) -> Option<SymbolOverrideSpec> {
    let (zip_name, target_symbol) = match key {
        "axe" | "swap_axe" => ("swap_axe.zip", "swap_axe"),
        "goldenaxe" | "swap_goldenaxe" => ("swap_goldenaxe.zip", "swap_goldenaxe"),
        "pickaxe" | "swap_pickaxe" => ("swap_pickaxe.zip", "swap_pickaxe"),
        "goldenpickaxe" | "swap_goldenpickaxe" => ("swap_goldenpickaxe.zip", "swap_goldenpickaxe"),
        "shovel" | "swap_shovel" => ("swap_shovel.zip", "swap_shovel"),
        "goldenshovel" | "swap_goldenshovel" => ("swap_goldenshovel.zip", "swap_goldenshovel"),
        "spear" | "swap_spear" => ("swap_spear.zip", "swap_spear"),
        "hambat" | "ham_bat" | "swap_ham_bat" => ("swap_ham_bat.zip", "swap_ham_bat"),
        "nightsword" | "nightmaresword" | "swap_nightmaresword" => {
            ("swap_nightmaresword.zip", "swap_nightmaresword")
        }
        "tentaclespike" | "tentacle_spike" | "swap_spike" => ("swap_spike.zip", "swap_spike"),
        "torch" | "swap_torch" => ("swap_torch.zip", "swap_torch"),
        "lantern" | "swap_lantern" => ("swap_lantern.zip", "swap_lantern"),
        "cane" | "walking_cane" | "swap_cane" => ("swap_cane.zip", "swap_cane"),
        "staff" | "firestaff" | "redstaff" | "swap_redstaff" => {
            ("swap_staffs.zip", "swap_redstaff")
        }
        "icestaff" | "bluestaff" | "swap_bluestaff" => ("swap_staffs.zip", "swap_bluestaff"),
        "telestaff" | "purplestaff" | "swap_purplestaff" => {
            ("swap_staffs.zip", "swap_purplestaff")
        }
        "yellowstaff" | "swap_yellowstaff" => ("swap_staffs.zip", "swap_yellowstaff"),
        "orangestaff" | "swap_orangestaff" => ("swap_staffs.zip", "swap_orangestaff"),
        "greenstaff" | "swap_greenstaff" => ("swap_staffs.zip", "swap_greenstaff"),
        "opalstaff" | "swap_opalstaff" => ("swap_staffs.zip", "swap_opalstaff"),
        "fishingrod" | "swap_fishingrod" => ("swap_fishingrod.zip", "swap_fishingrod"),
        "umbrella" | "swap_umbrella" => ("swap_umbrella.zip", "swap_umbrella"),
        "lighter" | "swap_lighter" => ("swap_lighter.zip", "swap_lighter"),
        _ => return None,
    };
    Some(SymbolOverrideSpec {
        slot_name: symbols::SWAP_OBJECT,
        zip_name,
        target_symbol,
        frame_offset: 0,
        hides_hair: false,
    })
}

/// Name-based body override lookup.
pub fn body_override_by_key(key: &str) -> Option<SymbolOverrideSpec> {
    let zip_name = match key {
        "armorgrass" | "armor_grass" => "armor_grass.zip",
        "armorwood" | "armor_wood" => "armor_wood.zip",
        "armormarble" | "armor_marble" => "armor_marble.zip",
        "armorruins" | "armor_ruins" => "armor_ruins.zip",
        "armorsanity" | "armor_sanity" => "armor_sanity.zip",
        "backpack" | "swap_backpack" => "swap_backpack.zip",
        "krampus_sack" | "krampussack" | "swap_krampus_sack" => "swap_krampus_sack.zip",
        _ => return None,
    };
    Some(SymbolOverrideSpec {
        slot_name: symbols::SWAP_BODY,
        zip_name,
        target_symbol: symbols::SWAP_BODY,
        frame_offset: 0,
        hides_hair: false,
    })
}

/// Name-based head override lookup (includes `eyebrellahat`, `ruins_hat`, `hivehat`, `alterguardianhat`).
pub fn head_override_by_key(key: &str) -> Option<SymbolOverrideSpec> {
    let (zip_name, hides_hair) = match key {
        "winterhat" | "hat_winter" => ("hat_winter.zip", true),
        "beefalohat" | "hat_beefalo" => ("hat_beefalo.zip", true),
        "footballhat" | "footballhelm" | "hat_football" => ("hat_football.zip", true),
        "minerhat" | "hat_miner" => ("hat_miner.zip", true),
        "eyebrellahat" | "eyerbrellahat" | "eyebrella" | "hat_eyebrella" => {
            ("hat_eyebrella.zip", true)
        }
        "ruinshat" | "ruins_hat" | "hat_ruins" => ("hat_ruins.zip", true),
        "hivehat" | "hat_hive" => ("hat_hive.zip", true),
        "alterguardianhat" | "hat_alterguardian" => ("hat_alterguardian.zip", true),
        "tophat" | "hat_top" => ("hat_top.zip", true),
        "strawhat" | "hat_straw" => ("hat_straw.zip", true),
        "rainhat" | "hat_rain" => ("hat_rain.zip", true),
        "earmuffshat" | "hat_earmuffs" => ("hat_earmuffs.zip", false),
        _ => return None,
    };
    Some(SymbolOverrideSpec {
        slot_name: symbols::SWAP_HAT,
        zip_name,
        target_symbol: symbols::SWAP_HAT,
        frame_offset: 0,
        hides_hair,
    })
}

/// Resolve any equipment item key across hand, body, and head slots.
pub fn equipment_override_by_key(key: &str) -> Option<SymbolOverrideSpec> {
    hand_override_by_key(key)
        .or_else(|| body_override_by_key(key))
        .or_else(|| head_override_by_key(key))
}

/// Canonical StateGraph animation state codes for Stage 15B multi-entity clip resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SgAnimState {
    Idle = 0,
    Run = 1,
    Chop = 2,
    Mine = 3,
    Work = 4,
    Hit = 5,
    Death = 6,
    Sleep = 7,
    Attack = 8,
}

impl SgAnimState {
    /// Convert numeric `sg_state` (`0=Idle..=8=Attack`) to [`SgAnimState`].
    pub const fn from_sg_code(code: u8) -> Self {
        match code {
            1 => Self::Run,
            2 => Self::Chop,
            3 => Self::Mine,
            4 => Self::Work,
            5 => Self::Hit,
            6 => Self::Death,
            7 => Self::Sleep,
            8 => Self::Attack,
            _ => Self::Idle,
        }
    }

    /// Map a scene state name (`"idle"`, `"run"`, `"walk"`, `"chop"`, `"mine"`, `"work"`, `"cook"`, `"hit"`, `"death"`, `"sleep"`, `"attack"`, `"atk"`) to [`SgAnimState`].
    pub fn from_state_name(name: &str) -> Self {
        match name {
            "run" | "walk" | "walk_loop" | "run_loop" => Self::Run,
            "chop" | "chop_loop" => Self::Chop,
            "mine" | "mine_loop" => Self::Mine,
            "work" | "dig" | "dig_loop" | "cook" | "cooking_loop" => Self::Work,
            "hit" => Self::Hit,
            "death" | "dead" | "die" => Self::Death,
            "sleep" | "sleep_loop" => Self::Sleep,
            "attack" | "atk" | "atk_pre" => Self::Attack,
            _ => Self::Idle,
        }
    }

    /// Whether the state normally loops when evaluated over time.
    pub const fn is_looping(self) -> bool {
        !matches!(self, Self::Hit | Self::Death)
    }
}

/// Ordered authentic DST animation clip fallback chain for `sg_state` (`0=Idle..=8=Attack`).
pub const fn sg_clip_candidates(sg_state: u8) -> &'static [&'static str] {
    match sg_state {
        1 => &[
            "run_loop", "walk_loop", "run", "walk", "glide_loop", "fly_loop", "idle_loop", "idle",
        ],
        2 => &["chop_loop", "chop_pre", "chop", "work", "atk", "attack", "idle_loop", "idle"],
        3 => &["mine_loop", "mine_pre", "mine", "work", "atk", "attack", "idle_loop", "idle"],
        4 => &[
            "dig_loop",
            "dig",
            "work_loop",
            "work",
            "cook",
            "cooking_loop",
            "build_loop",
            "pickup",
            "open",
            "idle_loop",
            "idle",
        ],
        5 => &["hit", "hit_pst", "hit_loop", "atk", "idle_loop", "idle"],
        6 => &["death", "death_pst", "dead", "die", "open", "idle_loop", "idle"],
        7 => &["sleep_loop", "sleep_pre", "sleep", "idle_loop", "idle"],
        8 => &[
            "atk",
            "attack",
            "atk_pre",
            "atk_loop",
            "taunt",
            "charge_loop",
            "hit",
            "idle_loop",
            "idle",
        ],
        _ => &[
            "idle_loop",
            "idle",
            "closed",
            "idle_empty",
            "idle_activate",
            "idle_loop_short",
            "sway1_loop_short",
            "fly_loop",
            "swarm_loop",
        ],
    }
}

/// Resolve the best matching clip in `package` for `sg_state` (`0..=8`) and `facing`,
/// falling back to the first available clip in the package if no candidate matches.
pub fn resolve_sg_clip<'a>(
    package: &'a AnimPackage,
    sg_state: u8,
    facing: FacingDir,
) -> Option<(&'a AnimClip, bool)> {
    for &cand in sg_clip_candidates(sg_state) {
        if let Some(found) = package.find_clip(cand, facing) {
            return Some(found);
        }
    }
    for bank in &package.banks {
        if let Some(clip) = bank.clips.first() {
            return Some((clip, facing.needs_flip_x(clip.facing_byte)));
        }
    }
    None
}

/// Four-way billboard facing selection matching Klei `ANIM` facing masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FacingDir {
    Down,
    Up,
    SideRight,
    SideLeft,
}

impl FacingDir {
    /// Convert network 2-bit facing (`0=Down, 1=SideRight, 2=Up, 3=SideLeft`) to [`FacingDir`].
    pub const fn from_net_facing(facing: u8) -> Self {
        match facing & 0x03 {
            1 => Self::SideRight,
            2 => Self::Up,
            3 => Self::SideLeft,
            _ => Self::Down,
        }
    }

    /// Convert StateGraph 4-way facing (`0=Down, 1=Up, 2=Left, 3=Right`) to [`FacingDir`].
    pub const fn from_sg_facing(facing: u8) -> Self {
        match facing & 0x03 {
            1 => Self::Up,
            2 => Self::SideLeft,
            3 => Self::SideRight,
            _ => Self::Down,
        }
    }

    /// Primary Klei `facing_byte` bitmask for this direction.
    pub const fn klei_facing_mask(self) -> u8 {
        match self {
            Self::Down => facing_bits::DOWN,
            Self::Up => facing_bits::UP,
            Self::SideRight => facing_bits::RIGHT,
            Self::SideLeft => facing_bits::LEFT,
        }
    }

    /// Diagonal Klei fallback bitmask when a bank omits exact cardinal facings.
    pub const fn diagonal_fallback_mask(self) -> u8 {
        match self {
            Self::Down => facing_bits::DOWNRIGHT | facing_bits::DOWNLEFT,
            Self::Up => facing_bits::UPRIGHT | facing_bits::UPLEFT,
            Self::SideRight => facing_bits::DOWNRIGHT | facing_bits::UPRIGHT,
            Self::SideLeft => facing_bits::DOWNLEFT | facing_bits::UPLEFT,
        }
    }

    /// Canonical bank clip suffix preferred for this facing direction.
    pub const fn bank_suffix(self) -> &'static str {
        match self {
            Self::Down => "_down",
            Self::Up => "_up",
            Self::SideRight | Self::SideLeft => "_side",
        }
    }

    /// Whether this direction mirrors right-facing side sprites horizontally.
    pub const fn is_left(self) -> bool {
        matches!(self, Self::SideLeft)
    }

    /// Returns true if a clip with `clip_facing_byte` must be horizontally mirrored for `self`.
    pub const fn needs_flip_x(self, clip_facing_byte: u8) -> bool {
        if !self.is_left() {
            return false;
        }
        // Dedicated left-only clips are already authored facing left.
        !matches!(
            clip_facing_byte,
            facing_bits::LEFT | facing_bits::UPLEFT | facing_bits::DOWNLEFT
        )
    }
}

/// Screen-independent local bounding box in Klei Y-up pixel units (used for mouse hit-testing).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkeletonBounds {
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
}

impl SkeletonBounds {
    pub const fn empty() -> Self {
        Self {
            min_x: f32::INFINITY,
            max_x: f32::NEG_INFINITY,
            min_y: f32::INFINITY,
            max_y: f32::NEG_INFINITY,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.min_x.is_finite()
            && self.max_x.is_finite()
            && self.min_y.is_finite()
            && self.max_y.is_finite()
            && self.min_x <= self.max_x
            && self.min_y <= self.max_y
    }

    pub fn expand_point(&mut self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            self.min_x = self.min_x.min(x);
            self.max_x = self.max_x.max(x);
            self.min_y = self.min_y.min(y);
            self.max_y = self.max_y.max(y);
        }
    }

    pub fn width(&self) -> f32 {
        if self.is_valid() {
            (self.max_x - self.min_x).max(0.0)
        } else {
            0.0
        }
    }

    pub fn height(&self) -> f32 {
        if self.is_valid() {
            (self.max_y - self.min_y).max(0.0)
        } else {
            0.0
        }
    }

    pub fn center(&self) -> [f32; 2] {
        if self.is_valid() {
            [
                (self.min_x + self.max_x) * 0.5,
                (self.min_y + self.max_y) * 0.5,
            ]
        } else {
            [0.0, 0.0]
        }
    }

    pub fn contains_point(&self, x: f32, y: f32) -> bool {
        self.is_valid() && x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }

    /// Convert local bounds into a safe zero-based fallback if empty.
    pub fn normalized(self) -> Self {
        if self.is_valid() {
            self
        } else {
            Self {
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            }
        }
    }
}

impl Default for SkeletonBounds {
    fn default() -> Self {
        Self::empty()
    }
}

/// Ready-to-render evaluated quad layer emitted by [`SkeletonEvaluator`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedLayerQuad {
    pub texture_id: u32,
    pub corners_local: [[f32; 2]; 4],
    pub uvs: [[f32; 2]; 4],
    pub color: [f32; 4],
    pub layer_idx: usize,
}

/// Explicit classification of how a requested animation clip resolved (P2-04).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipResolutionKind {
    Exact,
    FacingVariant,
    SemanticFallback,
}

/// Full frame evaluation output including sorted quads, hit-test bounds, and playback metadata.
#[derive(Debug, Clone)]
pub struct EvaluatedSkeleton {
    pub layers: Vec<EvaluatedLayerQuad>,
    pub bounds: SkeletonBounds,
    pub clip_name: String,
    pub frame_index: usize,
    pub next_frame_index: usize,
    pub blend_alpha: f32,
    pub flipped_x: bool,
}

/// Parsed Klei `BILD` build paired with O(1) symbol hash index and GPU atlas texture IDs.
#[derive(Debug, Clone)]
pub struct CachedBuild {
    pub id: BuildAssetId,
    pub name: String,
    pub build: KleiBuild,
    pub atlas_texture_ids: Vec<u32>,
    symbol_index: HashMap<u32, usize>,
}

impl CachedBuild {
    pub fn new(
        id: BuildAssetId,
        name: String,
        build: KleiBuild,
        atlas_texture_ids: Vec<u32>,
    ) -> Self {
        let mut symbol_index = HashMap::with_capacity(build.symbols.len());
        for (idx, symbol) in build.symbols.iter().enumerate() {
            symbol_index.entry(symbol.hash).or_insert(idx);
        }
        Self {
            id,
            name,
            build,
            atlas_texture_ids,
            symbol_index,
        }
    }

    pub fn find_symbol(&self, symbol_hash: u32) -> Option<&BuildSymbol> {
        self.symbol_index
            .get(&symbol_hash)
            .and_then(|&idx| self.build.symbols.get(idx))
    }

    pub fn has_symbol(&self, symbol_name: &str) -> bool {
        self.symbol_index.contains_key(&klei_hash(symbol_name))
    }

    pub fn texture_id_for_atlas(&self, atlas_index: u32) -> u32 {
        self.atlas_texture_ids
            .get(atlas_index as usize)
            .or_else(|| self.atlas_texture_ids.first())
            .copied()
            .unwrap_or(0)
    }
}

/// Cached skeletal package combining one primary build ID and one or more `ANIM` banks.
#[derive(Debug, Clone)]
pub struct AnimPackage {
    pub key: String,
    pub build_id: Option<BuildAssetId>,
    pub banks: Vec<KleiAnimBank>,
    pub atlas_texture_ids: Vec<u32>,
}

impl AnimPackage {
    /// Resolve the best matching clip and horizontal flip flag across all attached banks.
    pub fn find_clip(&self, clip_name: &str, facing: FacingDir) -> Option<(&AnimClip, bool)> {
        for bank in &self.banks {
            if let Some(found) = find_clip_for_facing(bank, clip_name, facing) {
                return Some(found);
            }
        }
        None
    }

    pub fn clip_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for bank in &self.banks {
            for clip in &bank.clips {
                if seen.insert(clip.name.as_str()) {
                    out.push(clip.name.as_str());
                }
            }
        }
        out
    }
}

/// Asset cache for parsed `BILD` builds, multi-bank `ANIM` packages, and pending atlas uploads.
pub struct SkeletonCache {
    vfs: Option<Arc<VirtualFs>>,
    builds: Vec<Option<CachedBuild>>,
    live_build_count: usize,
    free_build_slots: Vec<u32>,
    pinned_build_ids: HashSet<BuildAssetId>,
    pinned_ui_tex_ids: HashSet<u32>,
    dynamic_build_lru: VecDeque<(String, BuildAssetId)>,
    build_ids_by_zip: HashMap<String, BuildAssetId>,
    packages: HashMap<String, AnimPackage>,
    bank_cache: HashMap<String, Arc<KleiAnimBank>>,
    bank_lru: VecDeque<String>,
    missing_zips: HashSet<String>,
    missing_order: VecDeque<String>,
    failed_packages: HashSet<String>,
    pending_textures: Vec<TextureUpload>,
    pending_evicted_textures: Vec<u32>,
    next_tex_id: u32,
    meta_only: bool,
}

impl SkeletonCache {
    pub fn new(vfs: Arc<VirtualFs>) -> Self {
        Self {
            vfs: Some(vfs),
            builds: Vec::new(),
            live_build_count: 0,
            free_build_slots: Vec::new(),
            pinned_build_ids: HashSet::new(),
            pinned_ui_tex_ids: HashSet::new(),
            dynamic_build_lru: VecDeque::new(),
            build_ids_by_zip: HashMap::new(),
            packages: HashMap::new(),
            bank_cache: HashMap::new(),
            bank_lru: VecDeque::new(),
            missing_zips: HashSet::new(),
            missing_order: VecDeque::new(),
            failed_packages: HashSet::new(),
            pending_textures: Vec::new(),
            pending_evicted_textures: Vec::new(),
            next_tex_id: 10_000,
            meta_only: false,
        }
    }

    /// Lightweight metadata-only cache that parses only `anim.bin` clip headers
    /// without decoding `build.bin` or KTEX RGBA textures (zero `pending_textures` buildup).
    pub fn new_meta_only(vfs: Arc<VirtualFs>) -> Self {
        let mut s = Self::new(vfs);
        s.meta_only = true;
        s
    }

    /// Construct a VFS-free cache for offline evaluation and deterministic unit testing.
    pub fn empty() -> Self {
        Self {
            vfs: None,
            builds: Vec::new(),
            live_build_count: 0,
            free_build_slots: Vec::new(),
            pinned_build_ids: HashSet::new(),
            pinned_ui_tex_ids: HashSet::new(),
            dynamic_build_lru: VecDeque::new(),
            build_ids_by_zip: HashMap::new(),
            packages: HashMap::new(),
            bank_cache: HashMap::new(),
            bank_lru: VecDeque::new(),
            missing_zips: HashSet::new(),
            missing_order: VecDeque::new(),
            failed_packages: HashSet::new(),
            pending_textures: Vec::new(),
            pending_evicted_textures: Vec::new(),
            next_tex_id: 10_000,
            meta_only: false,
        }
    }

    pub fn missing_zip_count(&self) -> usize {
        self.missing_zips.len()
    }

    pub fn with_tex_id_start(mut self, start_id: u32) -> Self {
        self.next_tex_id = start_id;
        self
    }

    pub fn build_count(&self) -> usize {
        self.live_build_count
    }

    pub fn bank_count(&self) -> usize {
        self.bank_cache.len()
    }

    pub fn package_count(&self) -> usize {
        self.packages.len()
    }

    pub fn drain_pending_textures(&mut self) -> Vec<TextureUpload> {
        std::mem::take(&mut self.pending_textures)
    }

    pub fn drain_evicted_textures(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.pending_evicted_textures)
    }

    /// Pins atlas texture IDs referenced by an in-flight UI batch so LRU eviction
    /// cannot cancel their pending upload or drop them before GPU submission.
    pub fn set_ui_pinned_textures(&mut self, tex_ids: &[u32]) {
        self.pinned_ui_tex_ids.clear();
        self.pinned_ui_tex_ids.extend(tex_ids.iter().copied());
    }

    pub fn clear_ui_pinned_textures(&mut self) {
        self.pinned_ui_tex_ids.clear();
    }

    /// Returns whether `tex_id` belongs to a currently live cached build.
    pub fn has_live_texture(&self, tex_id: u32) -> bool {
        self.builds.iter().flatten().any(|b| b.atlas_texture_ids.contains(&tex_id))
    }

    /// Resolves authoritative `(num_frames, fps)` metadata for a live bank/build/anim,
    /// matching `eval_live_anim`'s bank resolution rules.
    pub fn clip_frame_info(&mut self, bank: &str, build: &str, anim: &str) -> Option<(usize, f32)> {
        let mut bank_candidates = Vec::new();
        for raw in [bank, build] {
            let stem = Self::normalize_asset_stem(raw);
            if !stem.is_empty() {
                let z = format!("{stem}.zip");
                if !bank_candidates.iter().any(|c: &String| c == &z) {
                    bank_candidates.push(z);
                }
            }
        }
        for z in &bank_candidates {
            if let Some(b) = self.load_bank_zip(z, &[]) {
                if let Some((clip, _)) = find_clip_for_facing(&b, anim, FacingDir::Down) {
                    let fps = if clip.fps > 0.0 {
                        clip.fps
                    } else {
                        30.0
                    };
                    if !clip.frames.is_empty() {
                        return Some((clip.frames.len(), fps));
                    }
                }
            }
        }
        None
    }

    /// Resolves the authoritative clip duration (in seconds) for a live bank/build/anim,
    /// matching `eval_live_anim`'s bank resolution rules.
    pub fn clip_duration_sec(&mut self, bank: &str, build: &str, anim: &str) -> Option<f32> {
        let (frames, fps) = self.clip_frame_info(bank, build, anim)?;
        Some(frames as f32 / fps)
    }

    fn record_missing_zip(&mut self, norm: String) {
        if self.missing_zips.contains(&norm) {
            return;
        }
        while self.missing_zips.len() >= MAX_NEGATIVE_LOOKUPS {
            if let Some(evicted) = self.missing_order.pop_front() {
                self.missing_zips.remove(&evicted);
            } else {
                break;
            }
        }
        self.missing_order.push_back(norm.clone());
        self.missing_zips.insert(norm);
    }

    fn insert_bank_bounded(&mut self, norm: String, bank: Arc<KleiAnimBank>) {
        if !self.bank_cache.contains_key(&norm) {
            while self.bank_cache.len() >= MAX_CACHED_BANKS {
                if let Some(evicted) = self.bank_lru.pop_front() {
                    self.bank_cache.remove(&evicted);
                } else {
                    break;
                }
            }
            self.bank_lru.push_back(norm.clone());
        }
        self.bank_cache.insert(norm, bank);
    }

    fn evict_one_dynamic_build(&mut self, protected: &[BuildAssetId]) -> bool {
        let len = self.dynamic_build_lru.len();
        for _ in 0..len {
            let Some((key, id)) = self.dynamic_build_lru.pop_front() else {
                return false;
            };
            let is_ui_pinned = !self.pinned_ui_tex_ids.is_empty()
                && self
                    .builds
                    .get(id.0 as usize)
                    .and_then(|s| s.as_ref())
                    .is_some_and(|b| {
                        b.atlas_texture_ids
                            .iter()
                            .any(|tid| self.pinned_ui_tex_ids.contains(tid))
                    });
            if protected.contains(&id) || self.pinned_build_ids.contains(&id) || is_ui_pinned {
                self.dynamic_build_lru.push_back((key, id));
                continue;
            }
            self.build_ids_by_zip.remove(&key);
            if let Some(slot) = self.builds.get_mut(id.0 as usize) {
                if let Some(evicted) = slot.take() {
                    for tex_id in evicted.atlas_texture_ids {
                        let before = self.pending_textures.len();
                        self.pending_textures.retain(|up| up.id != tex_id);
                        if self.pending_textures.len() == before {
                            self.pending_evicted_textures.push(tex_id);
                        }
                    }
                    self.live_build_count = self.live_build_count.saturating_sub(1);
                    self.free_build_slots.push(id.0);
                    return true;
                }
            }
        }
        false
    }

    fn insert_build_internal(
        &mut self,
        key: impl Into<String>,
        build: KleiBuild,
        atlas_texture_ids: Vec<u32>,
        pinned: bool,
        protected: &[BuildAssetId],
    ) -> BuildAssetId {
        let key_owned = key.into();
        let norm = key_owned.to_ascii_lowercase();
        if !pinned {
            while self.live_build_count >= MAX_CACHED_BUILDS {
                if !self.evict_one_dynamic_build(protected) {
                    break;
                }
            }
        }
        let id = if let Some(slot_idx) = self.free_build_slots.pop() {
            BuildAssetId(slot_idx)
        } else {
            let idx = self.builds.len() as u32;
            self.builds.push(None);
            BuildAssetId(idx)
        };
        let cached = CachedBuild::new(id, key_owned, build, atlas_texture_ids);
        let was_empty = self.builds[id.0 as usize].is_none();
        self.builds[id.0 as usize] = Some(cached);
        if was_empty {
            self.live_build_count = self.live_build_count.saturating_add(1);
        }
        self.build_ids_by_zip.insert(norm.clone(), id);
        if pinned {
            self.pinned_build_ids.insert(id);
        } else {
            self.dynamic_build_lru.push_back((norm, id));
        }
        id
    }

    /// Insert an already-parsed build into the cache and return its stable [`BuildAssetId`].
    pub fn insert_build(
        &mut self,
        key: impl Into<String>,
        build: KleiBuild,
        atlas_texture_ids: Vec<u32>,
    ) -> BuildAssetId {
        self.insert_build_internal(key, build, atlas_texture_ids, true, &[])
    }

    pub fn get_build(&self, id: BuildAssetId) -> Option<&CachedBuild> {
        self.builds.get(id.0 as usize).and_then(|slot| slot.as_ref())
    }

    pub fn get_package(&self, key: &str) -> Option<&AnimPackage> {
        self.packages.get(key)
    }

    /// Load and cache a `BILD` (and optional `ANIM` bank) from a Steam DST `anim/*.zip`.
    pub fn load_build_zip(&mut self, zip_name: &str) -> Option<BuildAssetId> {
        self.load_build_zip_inner(zip_name, true, &[])
    }

    fn load_build_zip_inner(
        &mut self,
        zip_name: &str,
        pinned: bool,
        protected: &[BuildAssetId],
    ) -> Option<BuildAssetId> {
        let norm = zip_name.to_ascii_lowercase();
        let neg_key = format!("build:{norm}");
        if let Some(&id) = self.build_ids_by_zip.get(&norm) {
            if pinned {
                self.pinned_build_ids.insert(id);
            }
            return Some(id);
        }
        if self.missing_zips.contains(&neg_key) {
            return None;
        }
        let vfs = self.vfs.clone()?;
        let Ok(bytes) = vfs.read_anim_zip(zip_name) else {
            self.record_missing_zip(neg_key);
            return None;
        };
        let Ok(loaded) = load_anim_zip(&bytes) else {
            self.record_missing_zip(neg_key);
            return None;
        };
        if let Some(bank) = loaded.bank {
            self.insert_bank_bounded(norm.clone(), Arc::new(bank));
        }
        let Some(build) = loaded.build else {
            self.record_missing_zip(neg_key);
            return None;
        };
        let mut atlas_texture_ids = Vec::with_capacity(loaded.textures.len());
        for (idx, tex) in loaded.textures.into_iter().enumerate() {
            let id = self.next_tex_id;
            self.next_tex_id = self.next_tex_id.saturating_add(1);
            self.pending_textures.push(TextureUpload {
                id,
                label: format!("skeleton:{norm}:atlas{idx}"),
                width: tex.width,
                height: tex.height,
                rgba: tex.rgba,
            });
            atlas_texture_ids.push(id);
        }
        Some(self.insert_build_internal(norm, build, atlas_texture_ids, pinned, protected))
    }

    fn load_dyn_build_inner(
        &mut self,
        stem: &str,
        protected: &[BuildAssetId],
    ) -> Option<BuildAssetId> {
        let cache_key = format!("dyn:{stem}");
        if let Some(&id) = self.build_ids_by_zip.get(&cache_key) {
            return Some(id);
        }
        if self.missing_zips.contains(&cache_key) {
            return None;
        }
        let vfs = self.vfs.clone()?;
        let dyn_bytes = vfs
            .read_file(&format!("anim/dynamic/{stem}.dyn"))
            .or_else(|_| vfs.read_anim_dynamic_zip(stem))
            .ok();
        let Some(bytes) = dyn_bytes else {
            self.record_missing_zip(cache_key);
            return None;
        };
        // Validate with M4.0's zip-bomb-safe `DynAnimPackage` parser first.
        let Ok(dyn_pkg) = DynAnimPackage::parse_zip(&bytes) else {
            self.record_missing_zip(cache_key);
            return None;
        };
        let mut atlas_texture_ids = Vec::new();
        if !dyn_pkg.atlas_headers.is_empty() {
            let Ok(loaded) = load_anim_zip(&bytes) else {
                self.record_missing_zip(cache_key);
                return None;
            };
            if loaded.textures.is_empty() {
                self.record_missing_zip(cache_key);
                return None;
            }
            atlas_texture_ids.reserve(loaded.textures.len());
            for (idx, tex) in loaded.textures.into_iter().enumerate() {
                let id = self.next_tex_id;
                self.next_tex_id = self.next_tex_id.saturating_add(1);
                self.pending_textures.push(TextureUpload {
                    id,
                    label: format!("skeleton:{cache_key}:atlas{idx}"),
                    width: tex.width,
                    height: tex.height,
                    rgba: tex.rgba,
                });
                atlas_texture_ids.push(id);
            }
            if let Some(bank) = loaded.bank {
                self.insert_bank_bounded(cache_key.clone(), Arc::new(bank));
            }
        }
        Some(self.insert_build_internal(cache_key, dyn_pkg.build, atlas_texture_ids, false, protected))
    }

    fn load_bank_zip(&mut self, zip_name: &str, protected: &[BuildAssetId]) -> Option<Arc<KleiAnimBank>> {
        let norm = zip_name.to_ascii_lowercase();
        let neg_key = format!("bank:{norm}");
        if let Some(bank) = self.bank_cache.get(&norm) {
            return Some(Arc::clone(bank));
        }
        if self.missing_zips.contains(&neg_key) {
            return None;
        }
        let vfs = self.vfs.clone()?;
        let Ok(bytes) = vfs.read_anim_zip(zip_name) else {
            self.record_missing_zip(neg_key);
            return None;
        };
        if self.meta_only {
            use std::io::Read;
            let cursor = std::io::Cursor::new(bytes.as_slice());
            let Ok(mut archive) = zip::ZipArchive::new(cursor) else {
                self.record_missing_zip(neg_key);
                return None;
            };
            let mut anim_bytes: Option<Vec<u8>> = None;
            for idx in 0..archive.len() {
                if let Ok(mut entry) = archive.by_index(idx) {
                    if entry.name().eq_ignore_ascii_case("anim.bin") {
                        let mut buf = Vec::with_capacity(entry.size() as usize);
                        if entry.read_to_end(&mut buf).is_ok() {
                            anim_bytes = Some(buf);
                        }
                        break;
                    }
                }
            }
            let Some(abuf) = anim_bytes else {
                self.record_missing_zip(neg_key);
                return None;
            };
            let Ok(raw_bank) = parse_anim_bin(&abuf) else {
                self.record_missing_zip(neg_key);
                return None;
            };
            let bank = Arc::new(raw_bank);
            self.insert_bank_bounded(norm, Arc::clone(&bank));
            return Some(bank);
        }
        let Ok(loaded) = load_anim_zip(&bytes) else {
            self.record_missing_zip(neg_key);
            return None;
        };
        if let Some(build) = loaded.build {
            if !self.build_ids_by_zip.contains_key(&norm) {
                let mut atlas_texture_ids = Vec::with_capacity(loaded.textures.len());
                for (idx, tex) in loaded.textures.into_iter().enumerate() {
                    let id = self.next_tex_id;
                    self.next_tex_id = self.next_tex_id.saturating_add(1);
                    self.pending_textures.push(TextureUpload {
                        id,
                        label: format!("skeleton:{norm}:atlas{idx}"),
                        width: tex.width,
                        height: tex.height,
                        rgba: tex.rgba,
                    });
                    atlas_texture_ids.push(id);
                }
                self.insert_build_internal(norm.clone(), build, atlas_texture_ids, false, protected);
            }
        }
        let Some(raw_bank) = loaded.bank else {
            self.record_missing_zip(neg_key);
            return None;
        };
        let bank = Arc::new(raw_bank);
        self.insert_bank_bounded(norm, Arc::clone(&bank));
        Some(bank)
    }

    fn normalize_asset_stem(name: &str) -> String {
        let mut s = name.trim().replace('\\', "/").to_ascii_lowercase();
        if let Some(rest) = s.strip_prefix("data/") {
            s = rest.to_string();
        }
        if let Some(rest) = s.strip_prefix("anim/dynamic/") {
            s = rest.to_string();
        } else if let Some(rest) = s.strip_prefix("anim/") {
            s = rest.to_string();
        }
        if let Some(rest) = s.strip_suffix(".zip") {
            s = rest.to_string();
        } else if let Some(rest) = s.strip_suffix(".dyn") {
            s = rest.to_string();
        }
        s
    }

    fn resolve_live_build(
        &mut self,
        name: &str,
        protected: &[BuildAssetId],
    ) -> Option<BuildAssetId> {
        let stem = Self::normalize_asset_stem(name);
        if stem.is_empty() {
            return None;
        }
        let zip_name = format!("{stem}.zip");
        if let Some(id) = self.load_build_zip_inner(&zip_name, false, protected) {
            return Some(id);
        }
        if let Some(id) = self.load_dyn_build_inner(&stem, protected) {
            return Some(id);
        }
        if let Some(spec) = entity_skeleton_spec(&stem) {
            if let Some(id) = self.load_build_zip_inner(spec.build_zip, false, protected) {
                return Some(id);
            }
            if let Some(fb) = spec.fallback_build_zip {
                if let Some(id) = self.load_build_zip_inner(fb, false, protected) {
                    return Some(id);
                }
            }
        }
        if let Some(char_id) = character_id_by_key(&stem) {
            let (_, char_zip) = character_build_spec(char_id);
            if let Some(id) = self.load_build_zip_inner(char_zip, false, protected) {
                return Some(id);
            }
            if let Some(id) = self.load_build_zip_inner("wilson.zip", false, protected) {
                return Some(id);
            }
        }
        None
    }

    /// Dynamically evaluates any official DST entity's live `AnimState` across `anim/*.zip`,
    /// `anim/dynamic/*.dyn` / `anim_dynamic.zip`, and registered character/entity specs with
    /// bounded build/bank/negative caches, live `override_symbols`, and hidden symbol/layer masks.
    ///
    /// Returns `(EvaluatedSkeleton, override_swaps_applied)` on success.
    #[allow(clippy::too_many_arguments)]
    pub fn eval_live_anim(
        &mut self,
        evaluator: &SkeletonEvaluator,
        prefab: &str,
        bank: &str,
        build: &str,
        skin_build: Option<&str>,
        anim: &str,
        time_sec: f32,
        looping: bool,
        facing: FacingDir,
        override_symbols: &[(Arc<str>, Arc<str>, Arc<str>)],
        hidden_symbols: &[Arc<str>],
        hidden_layers: &[Arc<str>],
        tint: [f32; 4],
    ) -> Option<(EvaluatedSkeleton, u32)> {
        self.eval_live_anim_detailed(
            evaluator,
            prefab,
            bank,
            build,
            skin_build,
            anim,
            time_sec,
            looping,
            facing,
            override_symbols,
            hidden_symbols,
            hidden_layers,
            tint,
        )
        .map(|(ev, swaps, _kind)| (ev, swaps))
    }

    /// Evaluates a live animation returning `(EvaluatedSkeleton, swaps, ClipResolutionKind)`.
    #[allow(clippy::too_many_arguments)]
    pub fn eval_live_anim_detailed(
        &mut self,
        evaluator: &SkeletonEvaluator,
        prefab: &str,
        bank: &str,
        build: &str,
        skin_build: Option<&str>,
        anim: &str,
        time_sec: f32,
        looping: bool,
        facing: FacingDir,
        override_symbols: &[(Arc<str>, Arc<str>, Arc<str>)],
        hidden_symbols: &[Arc<str>],
        hidden_layers: &[Arc<str>],
        tint: [f32; 4],
    ) -> Option<(EvaluatedSkeleton, u32, ClipResolutionKind)> {
        let base_build_id = skin_build
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| self.resolve_live_build(s, &[]))
            .or_else(|| (!build.trim().is_empty()).then(|| self.resolve_live_build(build, &[])).flatten())
            .or_else(|| (!prefab.trim().is_empty()).then(|| self.resolve_live_build(prefab, &[])).flatten())?;

        // Build ordered bank zip candidate list without duplicates.
        let mut bank_candidates: Vec<String> = Vec::with_capacity(8);
        let mut push_bank = |raw: &str| {
            let stem = Self::normalize_asset_stem(raw);
            if stem.is_empty() {
                return;
            }
            let z = format!("{stem}.zip");
            if !bank_candidates.iter().any(|c| c == &z) {
                bank_candidates.push(z);
            }
        };
        if !bank.trim().is_empty() {
            push_bank(bank);
        }
        if !build.trim().is_empty() {
            push_bank(build);
        }
        if let Some(spec) = entity_skeleton_spec(prefab) {
            for z in spec.bank_zips {
                push_bank(z);
            }
        }
        if character_id_by_key(prefab).is_some() || bank.eq_ignore_ascii_case("wilson") {
            for z in PLAYER_BANKS {
                push_bank(z);
            }
        }
        if let Some(spec) = entity_skeleton_spec(build) {
            for z in spec.bank_zips {
                push_bank(z);
            }
        }

        let mut loaded_banks: Vec<Arc<KleiAnimBank>> = Vec::with_capacity(bank_candidates.len());
        let mut chosen: Option<(Arc<KleiAnimBank>, String, ClipResolutionKind)> = None;
        let requested_anim = anim.trim();
        let req_loop = format!("{requested_anim}_loop");

        let bank_protected = [base_build_id];
        for zip_name in &bank_candidates {
            let Some(bank_arc) = self.load_bank_zip(zip_name, &bank_protected) else {
                continue;
            };
            if !requested_anim.is_empty() {
                if let Some((clip, _)) = find_clip_for_facing(&bank_arc, requested_anim, facing) {
                    let clip_name = clip.name.clone();
                    let kind = classify_clip_resolution(requested_anim, &clip_name);
                    chosen = Some((bank_arc, clip_name, kind));
                    break;
                }
                if let Some((clip, _)) = find_clip_for_facing(&bank_arc, &req_loop, facing) {
                    let clip_name = clip.name.clone();
                    chosen = Some((bank_arc, clip_name, ClipResolutionKind::SemanticFallback));
                    break;
                }
            }
            loaded_banks.push(bank_arc);
        }

        if chosen.is_none() {
            for fallback_clip in ["idle_loop", "idle"] {
                for bank_arc in &loaded_banks {
                    if let Some((clip, _)) = find_clip_for_facing(bank_arc, fallback_clip, facing) {
                        chosen = Some((
                            Arc::clone(bank_arc),
                            clip.name.clone(),
                            ClipResolutionKind::SemanticFallback,
                        ));
                        break;
                    }
                }
                if chosen.is_some() {
                    break;
                }
            }
        }

        // Fall back to first available clip in bank when anim name uses a dynamic state alias.
        if chosen.is_none() {
            if let Some(bank_arc) = loaded_banks.first() {
                if let Some(clip) = bank_arc.clips.first() {
                    chosen = Some((
                        Arc::clone(bank_arc),
                        clip.name.clone(),
                        ClipResolutionKind::SemanticFallback,
                    ));
                }
            }
        }

        let (bank_arc, clip_name, resolution_kind) = chosen?;
        let clip = bank_arc.clips.iter().find(|c| c.name == clip_name)?;

        let mut overrides = SymbolOverrideMap::new();
        let mut protected_ids = Vec::with_capacity(1 + override_symbols.len());
        protected_ids.push(base_build_id);
        let mut swaps_applied = 0u32;
        for (target_symbol, swap_build, swap_symbol) in override_symbols {
            if let Some(ov_build_id) = self.resolve_live_build(swap_build, &protected_ids) {
                protected_ids.push(ov_build_id);
                let has_sym = self
                    .get_build(ov_build_id)
                    .is_some_and(|b| b.has_symbol(swap_symbol));
                overrides.set_override_name(target_symbol, ov_build_id, swap_symbol, 0);
                if has_sym {
                    swaps_applied = swaps_applied.saturating_add(1);
                }
            }
        }
        for sym in hidden_symbols {
            overrides.hide_symbol_name(sym);
        }
        for layer in hidden_layers {
            overrides.hide_layer_name(layer);
        }

        let evaluated = evaluator.evaluate(
            self,
            base_build_id,
            clip,
            time_sec,
            looping,
            facing,
            &overrides,
            tint,
        );
        Some((evaluated, swaps_applied, resolution_kind))
    }

    /// Resolves authoritative build texture IDs owned by `build` / `bank` so callers can pin
    /// textures incrementally before loading the next build (P1-07).
    pub fn pin_build_textures_for_eval(&mut self, tex_id: u32) {
        self.pinned_ui_tex_ids.insert(tex_id);
    }

    /// Load a complete [`AnimPackage`] pairing one build zip with one or more animation bank zips.
    /// Missing secondary bank zips are skipped cleanly.
    pub fn load_package(
        &mut self,
        key: impl Into<String>,
        build_zip: &str,
        anim_zips: &[&str],
    ) -> Option<&AnimPackage> {
        let key_owned = key.into();
        if self.packages.contains_key(&key_owned) {
            return self.packages.get(&key_owned);
        }
        let build_id = self.load_build_zip(build_zip);
        let atlas_texture_ids = build_id
            .and_then(|id| self.get_build(id))
            .map(|b| b.atlas_texture_ids.clone())
            .unwrap_or_default();
        let mut banks = Vec::new();
        let build_norm = build_zip.to_ascii_lowercase();
        if anim_zips.is_empty() {
            if let Some(bank) = self.bank_cache.get(&build_norm) {
                banks.push((**bank).clone());
            }
        } else {
            for zip_name in anim_zips {
                let prot = build_id.into_iter().collect::<Vec<_>>();
                if let Some(bank) = self.load_bank_zip(zip_name, &prot) {
                    banks.push((*bank).clone());
                }
            }
            if banks.is_empty() {
                if let Some(bank) = self.bank_cache.get(&build_norm) {
                    banks.push((**bank).clone());
                }
            }
        }
        if build_id.is_none() && banks.is_empty() {
            return None;
        }
        self.packages.insert(
            key_owned.clone(),
            AnimPackage {
                key: key_owned.clone(),
                build_id,
                banks,
                atlas_texture_ids,
            },
        );
        self.packages.get(&key_owned)
    }

    /// Load a playable DST character build (`0..=17`) paired with shared player banks,
    /// falling back to `wilson.zip` when DLC character builds are stored in `.dyn` bundles.
    pub fn load_character_package(&mut self, character_id: u8) -> Option<&AnimPackage> {
        let (key, build_zip) = character_build_spec(character_id);
        if self.packages.contains_key(key) {
            return self.packages.get(key);
        }
        if self.failed_packages.contains(key) {
            return None;
        }
        let fallback = (build_zip != "wilson.zip").then_some("wilson.zip");
        self.load_package_with_fallback(key, build_zip, PLAYER_BANKS, fallback)
    }

    /// Load a playable DST character package by prefab key or alias (`"maxwell"`, `"wigfrid"`).
    pub fn load_character_by_key(&mut self, key: &str) -> Option<&AnimPackage> {
        let id = character_id_by_key(key)?;
        self.load_character_package(id)
    }

    /// Load any registered character, boss, mob, boat, or structure skeleton package by prefab key.
    pub fn load_entity_package(&mut self, key: &str) -> Option<&AnimPackage> {
        let spec = entity_skeleton_spec(key)?;
        if self.packages.contains_key(spec.key) {
            return self.packages.get(spec.key);
        }
        if self.failed_packages.contains(spec.key) {
            return None;
        }
        self.load_package_with_fallback(
            spec.key,
            spec.build_zip,
            spec.bank_zips,
            spec.fallback_build_zip,
        )
    }

    /// Load common DST mob, boss, tree, boat, or structure skeletal packages by canonical prefab key.
    pub fn load_mob_package(&mut self, mob_key: &str) -> Option<&AnimPackage> {
        self.load_entity_package(mob_key)
    }

    fn load_package_with_fallback(
        &mut self,
        key: &str,
        build_zip: &str,
        anim_zips: &[&str],
        fallback_build_zip: Option<&str>,
    ) -> Option<&AnimPackage> {
        let mut build_id = self.load_build_zip(build_zip);
        if build_id.is_none() {
            if let Some(fb) = fallback_build_zip {
                build_id = self.load_build_zip(fb);
            }
        }
        let atlas_texture_ids = build_id
            .and_then(|id| self.get_build(id))
            .map(|b| b.atlas_texture_ids.clone())
            .unwrap_or_default();
        let mut banks = Vec::new();
        let build_norm = build_zip.to_ascii_lowercase();
        if anim_zips.is_empty() {
            if let Some(bank) = self.bank_cache.get(&build_norm) {
                banks.push((**bank).clone());
            }
        } else {
            for zip_name in anim_zips {
                let prot = build_id.into_iter().collect::<Vec<_>>();
                if let Some(bank) = self.load_bank_zip(zip_name, &prot) {
                    banks.push((*bank).clone());
                }
            }
            if banks.is_empty() {
                if let Some(bank) = self.bank_cache.get(&build_norm) {
                    banks.push((**bank).clone());
                }
            }
        }
        if build_id.is_none() && banks.is_empty() {
            self.failed_packages.insert(key.to_string());
            return None;
        }
        self.packages.insert(
            key.to_string(),
            AnimPackage {
                key: key.to_string(),
                build_id,
                banks,
                atlas_texture_ids,
            },
        );
        self.packages.get(key)
    }
}

/// Evaluate a Klei 2x3 affine matrix `(m_a, m_b, m_c, m_d, m_tx, m_ty)` on local point `(x, y)`
/// into Y-up billboard coordinates, optionally mirroring horizontally for `SideLeft`.
#[inline]
pub fn transform_affine_2x3(
    m_a: f32,
    m_b: f32,
    m_c: f32,
    m_d: f32,
    m_tx: f32,
    m_ty: f32,
    x: f32,
    y: f32,
    flip_x: bool,
) -> [f32; 2] {
    let lx = m_a * x + m_b * y + m_tx;
    let ly = -(m_c * x + m_d * y + m_ty);
    [if flip_x { -lx } else { lx }, ly]
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Classifies whether `resolved` is an exact match, a facing suffix variant,
/// or a semantic fallback for `requested` (P2-04).
pub fn classify_clip_resolution(requested: &str, resolved: &str) -> ClipResolutionKind {
    let req = requested.trim().to_ascii_lowercase();
    let res = resolved.trim().to_ascii_lowercase();
    if req == res {
        return ClipResolutionKind::Exact;
    }
    for sfx in ["_down", "_up", "_side", "_left", "_right"] {
        if res == format!("{req}{sfx}") {
            return ClipResolutionKind::FacingVariant;
        }
    }
    ClipResolutionKind::SemanticFallback
}

/// Select the best matching clip in `bank` for `requested_name` and `facing`, returning
/// `(clip, needs_horizontal_flip)`.
pub fn find_clip_for_facing<'a>(
    bank: &'a KleiAnimBank,
    requested_name: &str,
    facing: FacingDir,
) -> Option<(&'a AnimClip, bool)> {
    let mask = facing.klei_facing_mask();
    let diag = facing.diagonal_fallback_mask();

    let mut candidates = Vec::<String>::with_capacity(16);
    let mut push_unique = |name: String| {
        if !candidates.iter().any(|c| c == &name) {
            candidates.push(name);
        }
    };

    let req = requested_name.trim();
    push_unique(req.to_string());
    push_unique(format!("{req}{}", facing.bank_suffix()));
    for sfx in ["_down", "_up", "_side"] {
        push_unique(format!("{req}{sfx}"));
    }

    // Strip or append common Klei clip state suffixes (`_loop`, `_pst`, `_pre`).
    let stem = req
        .strip_suffix("_loop")
        .or_else(|| req.strip_suffix("_pst"))
        .or_else(|| req.strip_suffix("_pre"))
        .unwrap_or(req);
    if stem != req {
        push_unique(stem.to_string());
    }
    push_unique(format!("{stem}_loop"));
    push_unique(format!("{stem}_pst"));
    for sfx in ["_down", "_up", "_side"] {
        push_unique(format!("{stem}_loop{sfx}"));
        push_unique(format!("{stem}_pst{sfx}"));
    }

    // Semantic aliases matching `scene.rs` / DST state naming.
    match stem {
        "attack" => {
            push_unique("atk".to_string());
            push_unique("atk_pre".to_string());
            push_unique("attack_loop".to_string());
        }
        "atk" => {
            push_unique("attack".to_string());
            push_unique("attack_loop".to_string());
        }
        "walk" => {
            push_unique("run_loop".to_string());
            push_unique("run".to_string());
        }
        "run" => {
            push_unique("walk_loop".to_string());
            push_unique("walk".to_string());
        }
        "idle" => {
            push_unique("idle_loop".to_string());
            push_unique("idle_short".to_string());
            push_unique("sway1_loop_short".to_string());
            push_unique("fly_loop".to_string());
        }
        "chop" => {
            push_unique("chop_loop".to_string());
            push_unique("chop_short".to_string());
        }
        "mine" => {
            push_unique("mine_loop".to_string());
        }
        "sleep" => {
            push_unique("sleep_loop".to_string());
        }
        _ => {}
    }

    // Pass 1: exact cardinal facing bit match.
    for cand in &candidates {
        if let Some(clip) = bank
            .clips
            .iter()
            .find(|c| c.name == *cand && (c.facing_byte & mask != 0) && c.facing_byte != facing_bits::ALL)
        {
            return Some((clip, facing.needs_flip_x(clip.facing_byte)));
        }
    }
    // Pass 2: omnidirectional (0xff) match.
    for cand in &candidates {
        if let Some(clip) = bank
            .clips
            .iter()
            .find(|c| c.name == *cand && c.facing_byte == facing_bits::ALL)
        {
            return Some((clip, facing.needs_flip_x(clip.facing_byte)));
        }
    }
    // Pass 3: diagonal facing fallback.
    for cand in &candidates {
        if let Some(clip) = bank
            .clips
            .iter()
            .find(|c| c.name == *cand && (c.facing_byte & diag != 0))
        {
            return Some((clip, facing.needs_flip_x(clip.facing_byte)));
        }
    }
    // Pass 4: any facing for a candidate name.
    for cand in &candidates {
        if let Some(clip) = bank.clips.iter().find(|c| c.name == *cand) {
            return Some((clip, facing.needs_flip_x(clip.facing_byte)));
        }
    }
    None
}

/// Multi-layer Klei `BILD`/`ANIM` skeletal evaluator with paperdoll overrides and optional
/// subframe affine interpolation.
#[derive(Debug, Clone)]
pub struct SkeletonEvaluator {
    pub subframe_blend: bool,
    pub default_fps: f32,
}

impl Default for SkeletonEvaluator {
    fn default() -> Self {
        Self {
            subframe_blend: true,
            default_fps: 30.0,
        }
    }
}

impl SkeletonEvaluator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_subframe_blend(mut self, enabled: bool) -> Self {
        self.subframe_blend = enabled;
        self
    }

    pub fn with_default_fps(mut self, fps: f32) -> Self {
        self.default_fps = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            30.0
        };
        self
    }

    /// Evaluate `clip` at continuous `time_sec`, returning layer quads in back-to-front Klei z order.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &self,
        cache: &SkeletonCache,
        base_build_id: BuildAssetId,
        clip: &AnimClip,
        time_sec: f32,
        looping: bool,
        facing: FacingDir,
        overrides: &SymbolOverrideMap,
        tint: [f32; 4],
    ) -> EvaluatedSkeleton {
        let flip_x = facing.needs_flip_x(clip.facing_byte);
        let Some(base_build) = cache.get_build(base_build_id) else {
            return EvaluatedSkeleton {
                layers: Vec::new(),
                bounds: SkeletonBounds::default().normalized(),
                clip_name: clip.name.clone(),
                frame_index: 0,
                next_frame_index: 0,
                blend_alpha: 0.0,
                flipped_x: flip_x,
            };
        };
        if clip.frames.is_empty() {
            return EvaluatedSkeleton {
                layers: Vec::new(),
                bounds: SkeletonBounds::default().normalized(),
                clip_name: clip.name.clone(),
                frame_index: 0,
                next_frame_index: 0,
                blend_alpha: 0.0,
                flipped_x: flip_x,
            };
        }

        let fps = if clip.fps.is_finite() && clip.fps > 0.0 {
            clip.fps
        } else {
            self.default_fps
        };
        let frame_count = clip.frames.len();
        let safe_time = if time_sec.is_finite() && time_sec > 0.0 {
            time_sec
        } else {
            0.0
        };
        let (frame_index, next_frame_index, blend_alpha) =
            compute_frame_sample(frame_count, fps, safe_time, looping);

        let frame0 = &clip.frames[frame_index];
        let frame1 = &clip.frames[next_frame_index];
        let do_blend = self.subframe_blend && blend_alpha > 1e-4 && frame_index != next_frame_index;

        let mut sorted_elems: Vec<(usize, &AnimElement)> =
            frame0.elements.iter().enumerate().collect();
        // Deterministic painter's order back-to-front: descending Klei z, then source layer order.
        sorted_elems.sort_by(|(ia, a), (ib, b)| b.z.total_cmp(&a.z).then_with(|| ia.cmp(ib)));

        let next_lookup = if do_blend {
            Some(build_next_frame_index(frame1))
        } else {
            None
        };
        let mut used_next = HashSet::<usize>::new();

        let has_hat = overrides.has_hat_override();
        let hat_hides_hair = has_hat && overrides.hat_hides_hair();
        let has_headbase_hat = has_hat && base_build.has_symbol(symbols::HEADBASE_HAT);

        let headbase_hash = klei_hash(symbols::HEADBASE);
        let headbase_hat_hash = klei_hash(symbols::HEADBASE_HAT);
        let hair_hash = klei_hash(symbols::HAIR);
        let hair_hat_hash = klei_hash(symbols::HAIR_HAT);

        let mut layers = Vec::with_capacity(sorted_elems.len());
        let mut bounds = SkeletonBounds::empty();

        for (_, elem0) in sorted_elems {
            if overrides.is_hidden(elem0.symbol_hash)
                || overrides.is_layer_hidden(elem0.folder_hash)
                || overrides.is_layer_hidden(elem0.symbol_hash)
            {
                continue;
            }
            if is_default_hidden_element(
                elem0.symbol_hash,
                has_hat,
                hat_hides_hair,
                has_headbase_hat,
                headbase_hash,
                headbase_hat_hash,
                hair_hash,
                hair_hat_hash,
                overrides,
            ) {
                continue;
            }

            // Resolve override build/symbol with graceful fallback to base build.
            let resolved = resolve_symbol(cache, base_build, elem0, overrides);
            let Some((target_build, symbol, sym_frame)) = resolved else {
                continue;
            };

            // Optional linear matrix interpolation across matching continuous elements.
            let (m_a, m_b, m_c, m_d, m_tx, m_ty) = if let Some(ref lookup) = next_lookup {
                if let Some(elem1) = find_matching_next_element(elem0, frame1, lookup, &mut used_next)
                {
                    if elem1.frame_num == elem0.frame_num {
                        (
                            lerp_f32(elem0.m_a, elem1.m_a, blend_alpha),
                            lerp_f32(elem0.m_b, elem1.m_b, blend_alpha),
                            lerp_f32(elem0.m_c, elem1.m_c, blend_alpha),
                            lerp_f32(elem0.m_d, elem1.m_d, blend_alpha),
                            lerp_f32(elem0.m_tx, elem1.m_tx, blend_alpha),
                            lerp_f32(elem0.m_ty, elem1.m_ty, blend_alpha),
                        )
                    } else {
                        (
                            elem0.m_a, elem0.m_b, elem0.m_c, elem0.m_d, elem0.m_tx, elem0.m_ty,
                        )
                    }
                } else {
                    (
                        elem0.m_a, elem0.m_b, elem0.m_c, elem0.m_d, elem0.m_tx, elem0.m_ty,
                    )
                }
            } else {
                (
                    elem0.m_a, elem0.m_b, elem0.m_c, elem0.m_d, elem0.m_tx, elem0.m_ty,
                )
            };

            // Ignore hidden symbol check if resolved symbol itself is a default-hidden helper.
            if overrides.get(elem0.symbol_hash).is_none()
                && DEFAULT_HIDDEN_SYMBOLS.contains(&symbol.name.as_str())
            {
                continue;
            }

            let start = sym_frame.vb_start as usize;
            let Some(end) = start.checked_add(sym_frame.num_verts as usize) else {
                continue;
            };
            let Some(verts) = target_build.build.vertices.get(start..end) else {
                continue;
            };
            if verts.len() < 3 {
                continue;
            }

            emit_symbol_quads(
                target_build,
                verts,
                (m_a, m_b, m_c, m_d, m_tx, m_ty),
                flip_x,
                tint,
                &mut layers,
                &mut bounds,
            );
        }

        EvaluatedSkeleton {
            layers,
            bounds: bounds.normalized(),
            clip_name: clip.name.clone(),
            frame_index,
            next_frame_index,
            blend_alpha: if do_blend { blend_alpha } else { 0.0 },
            flipped_x: flip_x,
        }
    }

    /// Evaluate a StateGraph state code (`0=Idle..=8=Attack`) using ordered per-entity clip fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_sg_state(
        &self,
        cache: &SkeletonCache,
        package: &AnimPackage,
        sg_state: u8,
        time_sec: f32,
        facing: FacingDir,
        overrides: &SymbolOverrideMap,
        tint: [f32; 4],
    ) -> Option<EvaluatedSkeleton> {
        let base_build_id = package.build_id?;
        let (clip, _) = resolve_sg_clip(package, sg_state, facing)?;
        let looping = SgAnimState::from_sg_code(sg_state).is_looping();
        Some(self.evaluate(
            cache,
            base_build_id,
            clip,
            time_sec,
            looping,
            facing,
            overrides,
            tint,
        ))
    }

    /// Convenience helper resolving `clip_name` inside an [`AnimPackage`] and evaluating it.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_named(
        &self,
        cache: &SkeletonCache,
        package: &AnimPackage,
        clip_name: &str,
        time_sec: f32,
        looping: bool,
        facing: FacingDir,
        overrides: &SymbolOverrideMap,
        tint: [f32; 4],
    ) -> Option<EvaluatedSkeleton> {
        let base_build_id = package.build_id?;
        let (clip, _) = package.find_clip(clip_name, facing)?;
        Some(self.evaluate(
            cache,
            base_build_id,
            clip,
            time_sec,
            looping,
            facing,
            overrides,
            tint,
        ))
    }
}

/// Convert evaluated local-space billboard layer quads into world-space [`SpriteVertex`]
/// triangles grouped into contiguous [`SpriteBatch`] draw ranges by `texture_id`.
#[allow(clippy::too_many_arguments)]
pub fn emit_sprite_vertices(
    world_pos: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    scale: f32,
    tint: [f32; 4],
    layers: &[EvaluatedLayerQuad],
    out_vertices: &mut Vec<SpriteVertex>,
    out_batches: &mut Vec<SpriteBatch>,
) {
    for layer in layers {
        let color = [
            layer.color[0] * tint[0],
            layer.color[1] * tint[1],
            layer.color[2] * tint[2],
            layer.color[3] * tint[3],
        ];
        let to_vertex = |idx: usize| -> SpriteVertex {
            let local = layer.corners_local[idx];
            let p = world_pos + cam_right * (local[0] * scale) + cam_up * (local[1] * scale);
            SpriteVertex {
                pos: [p.x, p.y, p.z],
                uv: layer.uvs[idx],
                color,
            }
        };

        let is_triangle = layer.corners_local[2] == layer.corners_local[3]
            && layer.uvs[2] == layer.uvs[3];
        let vstart = out_vertices.len() as u32;
        out_vertices.push(to_vertex(0));
        out_vertices.push(to_vertex(1));
        out_vertices.push(to_vertex(2));
        let added = if is_triangle {
            3u32
        } else {
            out_vertices.push(to_vertex(0));
            out_vertices.push(to_vertex(2));
            out_vertices.push(to_vertex(3));
            6u32
        };

        if let Some(last) = out_batches.last_mut() {
            if last.texture_id == layer.texture_id
                && last.vertex_start + last.vertex_count == vstart
            {
                last.vertex_count += added;
                continue;
            }
        }
        out_batches.push(SpriteBatch {
            texture_id: layer.texture_id,
            vertex_start: vstart,
            vertex_count: added,
        });
    }
}

fn compute_frame_sample(
    frame_count: usize,
    fps: f32,
    time_sec: f32,
    looping: bool,
) -> (usize, usize, f32) {
    if frame_count <= 1 {
        return (0, 0, 0.0);
    }
    let raw = time_sec * fps;
    if looping {
        let wrapped = raw.rem_euclid(frame_count as f32);
        let f0 = wrapped.floor() as usize % frame_count;
        let f1 = (f0 + 1) % frame_count;
        let alpha = (wrapped - wrapped.floor()).clamp(0.0, 1.0);
        (f0, f1, alpha)
    } else {
        let clamped = raw.clamp(0.0, (frame_count - 1) as f32);
        let f0 = clamped.floor() as usize;
        let f1 = (f0 + 1).min(frame_count - 1);
        let alpha = (clamped - clamped.floor()).clamp(0.0, 1.0);
        (f0, f1, alpha)
    }
}

#[allow(clippy::too_many_arguments)]
fn is_default_hidden_element(
    symbol_hash: u32,
    has_hat: bool,
    hat_hides_hair: bool,
    has_headbase_hat: bool,
    headbase_hash: u32,
    headbase_hat_hash: u32,
    hair_hash: u32,
    hair_hat_hash: u32,
    overrides: &SymbolOverrideMap,
) -> bool {
    if overrides.get(symbol_hash).is_some() {
        return false;
    }
    if has_hat {
        if hat_hides_hair && (symbol_hash == hair_hash || symbol_hash == hair_hat_hash) {
            return true;
        }
        if has_headbase_hat && symbol_hash == headbase_hash {
            return true;
        }
        if !hat_hides_hair && symbol_hash == hair_hash && has_headbase_hat {
            return true;
        }
        false
    } else {
        symbol_hash == headbase_hat_hash || symbol_hash == hair_hat_hash
    }
}

fn select_symbol_frame<'a>(
    symbol: &'a BuildSymbol,
    anim_frame_num: u32,
    allow_first_fallback: bool,
) -> Option<&'a BuildSymbolFrame> {
    symbol
        .frames
        .iter()
        .find(|candidate| {
            let duration = candidate.duration.max(1);
            candidate.frame_num <= anim_frame_num
                && anim_frame_num < candidate.frame_num.saturating_add(duration)
        })
        .or_else(|| {
            if allow_first_fallback {
                symbol.frames.first()
            } else {
                None
            }
        })
}

fn resolve_symbol<'a>(
    cache: &'a SkeletonCache,
    base_build: &'a CachedBuild,
    elem: &AnimElement,
    overrides: &SymbolOverrideMap,
) -> Option<(&'a CachedBuild, &'a BuildSymbol, &'a BuildSymbolFrame)> {
    if let Some(ov) = overrides.get(elem.symbol_hash) {
        if let Some(ov_build) = cache.get_build(ov.build_id) {
            if let Some(ov_sym) = ov_build.find_symbol(ov.symbol_hash) {
                let target_frame = (elem.frame_num as i64 + ov.frame_offset as i64).max(0) as u32;
                if let Some(frame) = select_symbol_frame(ov_sym, target_frame, true) {
                    return Some((ov_build, ov_sym, frame));
                }
            }
        }
    }
    let sym = base_build.find_symbol(elem.symbol_hash)?;
    // Klei C++ BILD semantics: if an animation frame index (e.g. status_meter empty frame 160)
    // is absent from a base symbol's frame spans, that symbol is intentionally invisible on this frame.
    let frame = select_symbol_frame(sym, elem.frame_num, false)?;
    Some((base_build, sym, frame))
}

fn build_next_frame_index(frame: &AnimFrame) -> HashMap<(u32, u32), Vec<usize>> {
    let mut map: HashMap<(u32, u32), Vec<usize>> = HashMap::with_capacity(frame.elements.len());
    for (idx, elem) in frame.elements.iter().enumerate() {
        map.entry((elem.symbol_hash, elem.folder_hash))
            .or_default()
            .push(idx);
    }
    map
}

fn find_matching_next_element<'a>(
    elem0: &AnimElement,
    frame1: &'a AnimFrame,
    lookup: &HashMap<(u32, u32), Vec<usize>>,
    used: &mut HashSet<usize>,
) -> Option<&'a AnimElement> {
    let indices = lookup.get(&(elem0.symbol_hash, elem0.folder_hash))?;
    let mut best: Option<(usize, f32)> = None;
    for &idx in indices {
        if used.contains(&idx) {
            continue;
        }
        let candidate = &frame1.elements[idx];
        let dx = candidate.m_tx - elem0.m_tx;
        let dy = candidate.m_ty - elem0.m_ty;
        let dist2 = dx * dx + dy * dy;
        if best.is_none_or(|(_, best_d2)| dist2 < best_d2) {
            best = Some((idx, dist2));
        }
    }
    let (idx, _) = best?;
    used.insert(idx);
    Some(&frame1.elements[idx])
}

#[allow(clippy::too_many_arguments)]
fn emit_symbol_quads(
    build: &CachedBuild,
    verts: &[opendst_formats::anim::BuildVertex],
    mat: (f32, f32, f32, f32, f32, f32),
    flip_x: bool,
    tint: [f32; 4],
    layers: &mut Vec<EvaluatedLayerQuad>,
    bounds: &mut SkeletonBounds,
) {
    let (m_a, m_b, m_c, m_d, m_tx, m_ty) = mat;
    let mut xform = |v: &opendst_formats::anim::BuildVertex| -> ([f32; 2], [f32; 2], u32) {
        let p = transform_affine_2x3(m_a, m_b, m_c, m_d, m_tx, m_ty, v.x, v.y, flip_x);
        bounds.expand_point(p[0], p[1]);
        (p, [v.u, 1.0 - v.v], v.w.max(0.0).round() as u32)
    };

    if verts.len() == 4 {
        let (p0, uv0, a0) = xform(&verts[0]);
        let (p1, uv1, _) = xform(&verts[1]);
        let (p2, uv2, _) = xform(&verts[2]);
        let (p3, uv3, _) = xform(&verts[3]);
        let layer_idx = layers.len();
        // Preserve triangle winding orientation under horizontal mirror flip by swapping (1, 3).
        let (corners_local, uvs) = if flip_x {
            ([p0, p3, p2, p1], [uv0, uv3, uv2, uv1])
        } else {
            ([p0, p1, p2, p3], [uv0, uv1, uv2, uv3])
        };
        layers.push(EvaluatedLayerQuad {
            texture_id: build.texture_id_for_atlas(a0),
            corners_local,
            uvs,
            color: tint,
            layer_idx,
        });
        return;
    }

    let tri_count = verts.len() / 3;
    let mut t = 0usize;
    while t < tri_count {
        let a = &verts[t * 3];
        let b = &verts[t * 3 + 1];
        let c = &verts[t * 3 + 2];
        // Pair standard Klei 6-vertex quads `[0,1,2] + [0,2,3]` into one clean quad.
        if t + 1 < tri_count {
            let d = &verts[(t + 1) * 3];
            let e = &verts[(t + 1) * 3 + 1];
            let f = &verts[(t + 1) * 3 + 2];
            // DST terrain/character atlases commonly store a quad as
            // `[A,B,C] + [B,D,C]`, sharing the diagonal B-C.
            if same_build_vert(b, d) && same_build_vert(c, f) {
                let (p0, uv0, a0) = xform(a);
                let (p1, uv1, _) = xform(b);
                let (p2, uv2, _) = xform(e);
                let (p3, uv3, _) = xform(c);
                let layer_idx = layers.len();
                let (corners_local, uvs) = if flip_x {
                    ([p0, p3, p2, p1], [uv0, uv3, uv2, uv1])
                } else {
                    ([p0, p1, p2, p3], [uv0, uv1, uv2, uv3])
                };
                layers.push(EvaluatedLayerQuad {
                    texture_id: build.texture_id_for_atlas(a0),
                    corners_local,
                    uvs,
                    color: tint,
                    layer_idx,
                });
                t += 2;
                continue;
            }
            if same_build_vert(a, d) && same_build_vert(c, e) {
                let (p0, uv0, a0) = xform(a);
                let (p1, uv1, _) = xform(b);
                let (p2, uv2, _) = xform(c);
                let (p3, uv3, _) = xform(f);
                let layer_idx = layers.len();
                let (corners_local, uvs) = if flip_x {
                    ([p0, p3, p2, p1], [uv0, uv3, uv2, uv1])
                } else {
                    ([p0, p1, p2, p3], [uv0, uv1, uv2, uv3])
                };
                layers.push(EvaluatedLayerQuad {
                    texture_id: build.texture_id_for_atlas(a0),
                    corners_local,
                    uvs,
                    color: tint,
                    layer_idx,
                });
                t += 2;
                continue;
            }
            if same_build_vert(a, d) && same_build_vert(b, f) {
                let (p0, uv0, a0) = xform(a);
                let (p1, uv1, _) = xform(e);
                let (p2, uv2, _) = xform(b);
                let (p3, uv3, _) = xform(c);
                let layer_idx = layers.len();
                let (corners_local, uvs) = if flip_x {
                    ([p0, p3, p2, p1], [uv0, uv3, uv2, uv1])
                } else {
                    ([p0, p1, p2, p3], [uv0, uv1, uv2, uv3])
                };
                layers.push(EvaluatedLayerQuad {
                    texture_id: build.texture_id_for_atlas(a0),
                    corners_local,
                    uvs,
                    color: tint,
                    layer_idx,
                });
                t += 2;
                continue;
            }
        }
        let (p0, uv0, a0) = xform(a);
        let (p1, uv1, _) = xform(b);
        let (p2, uv2, _) = xform(c);
        let layer_idx = layers.len();
        let (corners_local, uvs) = if flip_x {
            ([p0, p2, p1, p1], [uv0, uv2, uv1, uv1])
        } else {
            ([p0, p1, p2, p2], [uv0, uv1, uv2, uv2])
        };
        layers.push(EvaluatedLayerQuad {
            texture_id: build.texture_id_for_atlas(a0),
            corners_local,
            uvs,
            color: tint,
            layer_idx,
        });
        t += 1;
    }
}

#[inline]
fn same_build_vert(
    a: &opendst_formats::anim::BuildVertex,
    b: &opendst_formats::anim::BuildVertex,
) -> bool {
    (a.x - b.x).abs() < 1e-4
        && (a.y - b.y).abs() < 1e-4
        && (a.u - b.u).abs() < 1e-5
        && (a.v - b.v).abs() < 1e-5
        && (a.w - b.w).abs() < 1e-3
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_formats::anim::BuildVertex;
    use opendst_vfs::DstInstallation;

    fn make_quad_verts(w: f32, h: f32, atlas: f32) -> Vec<BuildVertex> {
        let hw = w * 0.5;
        let hh = h * 0.5;
        let v0 = BuildVertex { x: -hw, y: -hh, z: 0.0, u: 0.0, v: 0.0, w: atlas };
        let v1 = BuildVertex { x: hw, y: -hh, z: 0.0, u: 1.0, v: 0.0, w: atlas };
        let v2 = BuildVertex { x: hw, y: hh, z: 0.0, u: 1.0, v: 1.0, w: atlas };
        let v3 = BuildVertex { x: -hw, y: hh, z: 0.0, u: 0.0, v: 1.0, w: atlas };
        vec![v0, v1, v2, v0, v2, v3]
    }

    fn make_test_build(name: &str, symbol_name: &str, w: f32, h: f32, atlas: f32) -> KleiBuild {
        KleiBuild {
            version: 6,
            name: name.into(),
            atlases: vec![format!("{name}.tex")],
            symbols: vec![BuildSymbol {
                name: symbol_name.into(),
                hash: klei_hash(symbol_name),
                frames: vec![BuildSymbolFrame {
                    frame_num: 0,
                    duration: 10,
                    x: 0.0,
                    y: 0.0,
                    width: w,
                    height: h,
                    vb_start: 0,
                    num_verts: 6,
                }],
            }],
            vertices: make_quad_verts(w, h, atlas),
        }
    }

    fn make_multi_symbol_build(name: &str, names: &[(&str, f32, f32)]) -> KleiBuild {
        let mut vertices = Vec::new();
        let mut symbols = Vec::new();
        for (sym_name, w, h) in names {
            let start = vertices.len() as u32;
            vertices.extend(make_quad_verts(*w, *h, 0.0));
            symbols.push(BuildSymbol {
                name: (*sym_name).into(),
                hash: klei_hash(sym_name),
                frames: vec![BuildSymbolFrame {
                    frame_num: 0,
                    duration: 10,
                    x: 0.0,
                    y: 0.0,
                    width: *w,
                    height: *h,
                    vb_start: start,
                    num_verts: 6,
                }],
            });
        }
        KleiBuild {
            version: 6,
            name: name.into(),
            atlases: vec![format!("{name}.tex")],
            symbols,
            vertices,
        }
    }

    fn elem(name: &str, frame_num: u32, a: f32, b: f32, c: f32, d: f32, tx: f32, ty: f32, z: f32) -> AnimElement {
        AnimElement {
            symbol_hash: klei_hash(name),
            frame_num,
            folder_hash: 0,
            m_a: a,
            m_b: b,
            m_c: c,
            m_d: d,
            m_tx: tx,
            m_ty: ty,
            z,
        }
    }

    #[test]
    fn affine_2x3_transform_and_side_flip_invariants() {
        // p = (2, 3), matrix = [[2, -1, 10], [0.5, 3, -4]]
        // lx = 2*2 + (-1)*3 + 10 = 11
        // ly = -(0.5*2 + 3*3 + (-4)) = -6
        let right = transform_affine_2x3(2.0, -1.0, 0.5, 3.0, 10.0, -4.0, 2.0, 3.0, false);
        let left = transform_affine_2x3(2.0, -1.0, 0.5, 3.0, 10.0, -4.0, 2.0, 3.0, true);
        assert!((right[0] - 11.0).abs() < 1e-5);
        assert!((right[1] + 6.0).abs() < 1e-5);
        assert!((left[0] + right[0]).abs() < 1e-5);
        assert!((left[1] - right[1]).abs() < 1e-5);

        let mut cache = SkeletonCache::empty();
        let build_id = cache.insert_build("actor", make_test_build("actor", "torso", 10.0, 20.0, 0.0), vec![42]);
        let clip = AnimClip {
            name: "run_loop".into(),
            facing_byte: facing_bits::SIDE,
            root_hash: 0,
            fps: 30.0,
            frames: vec![AnimFrame {
                bbox: [0.0; 4],
                events: vec![],
                elements: vec![elem("torso", 0, 1.0, 0.0, 0.0, 1.0, 15.0, -5.0, 0.0)],
            }],
        };
        let eval = SkeletonEvaluator::new();
        let r = eval.evaluate(&cache, build_id, &clip, 0.0, true, FacingDir::SideRight, &SymbolOverrideMap::new(), [1.0; 4]);
        let l = eval.evaluate(&cache, build_id, &clip, 0.0, true, FacingDir::SideLeft, &SymbolOverrideMap::new(), [1.0; 4]);
        assert!(!r.flipped_x && l.flipped_x);
        assert_eq!(r.layers.len(), 1);
        assert_eq!(l.layers.len(), 1);
        assert!((r.bounds.min_x - 10.0).abs() < 1e-4);
        assert!((r.bounds.max_x - 20.0).abs() < 1e-4);
        assert!((l.bounds.min_x + 20.0).abs() < 1e-4);
        assert!((l.bounds.max_x + 10.0).abs() < 1e-4);
        assert!((l.bounds.min_y - r.bounds.min_y).abs() < 1e-4);
        assert!((l.bounds.max_y - r.bounds.max_y).abs() < 1e-4);
        assert_eq!(l.bounds.width(), r.bounds.width());
        assert_eq!(l.bounds.height(), r.bounds.height());
        assert!(r.bounds.contains_point(15.0, 5.0));
        assert!(l.bounds.contains_point(-15.0, 5.0));
    }

    #[test]
    fn symbol_overrides_swap_slots_and_gracefully_fallback_when_missing() {
        let mut cache = SkeletonCache::empty();
        let base_id = cache.insert_build(
            "wilson",
            make_multi_symbol_build(
                "wilson",
                &[
                    ("headbase", 10.0, 10.0),
                    ("hair", 10.0, 8.0),
                    ("headbase_hat", 10.0, 9.0),
                    ("hair_hat", 8.0, 6.0),
                    ("torso", 12.0, 16.0),
                    ("swap_object", 4.0, 12.0),
                    ("swap_body", 12.0, 14.0),
                ],
            ),
            vec![101],
        );
        let spear_id = cache.insert_build("swap_spear", make_test_build("swap_spear", "swap_spear", 6.0, 30.0, 0.0), vec![201]);
        let armor_id = cache.insert_build("armor_wood", make_test_build("armor_wood", "swap_body", 16.0, 18.0, 0.0), vec![202]);
        let hat_id = cache.insert_build("hat_winter", make_test_build("hat_winter", "swap_hat", 14.0, 12.0, 0.0), vec![203]);

        let clip = AnimClip {
            name: "idle_loop".into(),
            facing_byte: facing_bits::DOWN,
            root_hash: 0,
            fps: 30.0,
            frames: vec![AnimFrame {
                bbox: [0.0; 4],
                events: vec![],
                elements: vec![
                    elem("torso", 0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 5.0),
                    elem("swap_body", 0, 1.0, 0.0, 0.0, 1.0, 0.0, -2.0, 3.0),
                    elem("headbase", 0, 1.0, 0.0, 0.0, 1.0, 0.0, -14.0, 2.0),
                    elem("headbase_hat", 0, 1.0, 0.0, 0.0, 1.0, 0.0, -14.0, 1.9),
                    elem("hair", 0, 1.0, 0.0, 0.0, 1.0, 0.0, -16.0, 1.8),
                    elem("hair_hat", 0, 1.0, 0.0, 0.0, 1.0, 0.0, -16.0, 1.7),
                    elem("swap_hat", 0, 1.0, 0.0, 0.0, 1.0, 0.0, -20.0, 1.0),
                    elem("swap_object", 0, 1.0, 0.0, 0.0, 1.0, 12.0, -4.0, 0.0),
                ],
            }],
        };

        let mut ov = SymbolOverrideMap::new();
        ov.set_override_name(symbols::SWAP_OBJECT, spear_id, "swap_spear", 0);
        ov.set_override_name(symbols::SWAP_BODY, armor_id, "swap_body", 0);
        ov.set_override_name(symbols::SWAP_HAT, hat_id, "swap_hat", 0);
        ov.set_hat_hides_hair(true);

        let eval = SkeletonEvaluator::new();
        let res = eval.evaluate(&cache, base_id, &clip, 0.0, true, FacingDir::Down, &ov, [1.0; 4]);
        let tex_ids: Vec<u32> = res.layers.iter().map(|l| l.texture_id).collect();
        // Order: torso(101), swap_body(202), headbase_hat(101), swap_hat(203), swap_object(201).
        // headbase, hair, hair_hat are hidden because hat is equipped with hides_hair=true.
        assert_eq!(tex_ids, vec![101, 202, 101, 203, 201]);

        // Missing override symbol gracefully falls back to base build texture 101.
        let mut bad_ov = SymbolOverrideMap::new();
        bad_ov.set_override_name(symbols::SWAP_OBJECT, spear_id, "nonexistent_symbol", 0);
        bad_ov.set_override_name(symbols::SWAP_BODY, BuildAssetId(9999), "missing", 0);
        let fallback_res = eval.evaluate(&cache, base_id, &clip, 0.0, true, FacingDir::Down, &bad_ov, [1.0; 4]);
        assert!(fallback_res.layers.iter().all(|l| l.texture_id == 101));
        assert_eq!(fallback_res.layers.len(), 5); // torso, swap_body, headbase, hair, swap_object
    }

    #[test]
    fn frame_progression_and_subframe_blend_skip_discontinuous_swaps() {
        let mut cache = SkeletonCache::empty();
        let build_id = cache.insert_build("actor", make_multi_symbol_build("actor", &[("body", 10.0, 10.0)]), vec![77]);
        let make_clip = |name: &str, dx: f32, frame_num_1: u32| AnimClip {
            name: name.into(),
            facing_byte: facing_bits::DOWN,
            root_hash: 0,
            fps: 10.0,
            frames: vec![
                AnimFrame { bbox: [0.0; 4], events: vec![], elements: vec![elem("body", 0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0)] },
                AnimFrame { bbox: [0.0; 4], events: vec![], elements: vec![elem("body", frame_num_1, 1.0, 0.0, 0.0, 1.0, dx, 2.0, 1.0)] },
                AnimFrame { bbox: [0.0; 4], events: vec![], elements: vec![elem("body", 0, 1.0, 0.0, 0.0, 1.0, dx * 2.0, 4.0, 1.0)] },
            ],
        };
        let eval_blend = SkeletonEvaluator::new().with_subframe_blend(true);
        let eval_snap = SkeletonEvaluator::new().with_subframe_blend(false);

        for (clip_name, looping, dx) in [
            ("idle", true, 2.0),
            ("run", true, 8.0),
            ("chop", false, 12.0),
            ("attack", false, 16.0),
            ("sleep", true, 1.5),
        ] {
            let clip = make_clip(clip_name, dx, 0);
            let s0 = eval_snap.evaluate(&cache, build_id, &clip, 0.0, looping, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4]);
            let s1 = eval_snap.evaluate(&cache, build_id, &clip, 0.11, looping, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4]);
            let s2 = eval_snap.evaluate(&cache, build_id, &clip, 0.21, looping, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4]);
            assert_ne!(s0.frame_index, s1.frame_index, "{clip_name}");
            assert_ne!(s1.frame_index, s2.frame_index, "{clip_name}");
            assert!((s1.layers[0].corners_local[0][0] - s0.layers[0].corners_local[0][0] - dx).abs() < 1e-4);

            // Halfway between frame 0 and frame 1 blends tx from 0 to dx/2.
            let mid = eval_blend.evaluate(&cache, build_id, &clip, 0.05, looping, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4]);
            assert!((mid.blend_alpha - 0.5).abs() < 1e-3);
            let expected_x0 = -5.0 + dx * 0.5;
            assert!((mid.layers[0].corners_local[0][0] - expected_x0).abs() < 1e-3);

            // Clamp check for non-looping clips.
            if !looping {
                let end = eval_snap.evaluate(&cache, build_id, &clip, 5.0, false, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4]);
                assert_eq!(end.frame_index, 2);
            }
        }

        // Discontinuous frame_num swap skips matrix interpolation.
        let swap_clip = make_clip("swap", 40.0, 5);
        let mid_swap = eval_blend.evaluate(&cache, build_id, &swap_clip, 0.05, true, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4]);
        assert!((mid_swap.layers[0].corners_local[0][0] + 5.0).abs() < 1e-4);
    }

    #[test]
    fn paperdoll_spec_maps_expected_items_and_emit_batches_merge() {
        let spec = EquipmentPaperdollSpec::from_equipment(0, 15, 16, 33).with_beard_stage(2);
        assert_eq!(spec.character_build_zip, "wilson.zip");
        let zips: Vec<&str> = spec.overrides().iter().map(|s| s.zip_name).collect();
        assert_eq!(zips, vec!["swap_spear.zip", "armor_wood.zip", "hat_winter.zip", "beard.zip"]);
        assert_eq!(head_override_by_key("eyebrellahat").unwrap().zip_name, "hat_eyebrella.zip");
        assert_eq!(hand_override_for_item(69).unwrap().zip_name, "swap_ham_bat.zip");
        assert_eq!(hand_override_for_item(71).unwrap().zip_name, "swap_nightmaresword.zip");
        assert_eq!(body_override_for_item(41).unwrap().zip_name, "swap_backpack.zip");

        let layers = vec![
            EvaluatedLayerQuad { texture_id: 1, corners_local: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], color: [1.0; 4], layer_idx: 0 },
            EvaluatedLayerQuad { texture_id: 1, corners_local: [[2.0, 0.0], [3.0, 0.0], [3.0, 1.0], [2.0, 1.0]], uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], color: [1.0; 4], layer_idx: 1 },
            EvaluatedLayerQuad { texture_id: 2, corners_local: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [1.0, 1.0]], uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [1.0, 1.0]], color: [0.5, 1.0, 1.0, 1.0], layer_idx: 2 },
        ];
        let mut verts = Vec::new();
        let mut batches = Vec::new();
        emit_sprite_vertices(Vec3::new(10.0, 0.0, 20.0), Vec3::X, Vec3::Y, 2.0, [1.0, 0.5, 1.0, 1.0], &layers, &mut verts, &mut batches);
        assert_eq!(batches.len(), 2);
        assert_eq!((batches[0].texture_id, batches[0].vertex_start, batches[0].vertex_count), (1, 0, 12));
        assert_eq!((batches[1].texture_id, batches[1].vertex_start, batches[1].vertex_count), (2, 12, 3));
        assert_eq!(verts[1].pos, [12.0, 0.0, 20.0]);
        assert!((verts[12].color[0] - 0.5).abs() < 1e-5 && (verts[12].color[1] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn steam_vfs_multilayer_wilson_paperdoll_and_deerclops() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("Steam DST not installed; skipping real VFS skeleton integration test");
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            eprintln!("Failed to open Steam VirtualFs; skipping real VFS skeleton integration test");
            return;
        };
        let mut cache = SkeletonCache::new(Arc::new(vfs));
        let wilson = cache
            .load_character_package(0)
            .expect("load wilson character package")
            .clone();
        let paperdoll = EquipmentPaperdollSpec::from_equipment(0, 15, 16, 33); // spear + armor_wood + hat_winter
        let ov = paperdoll.build_override_map(&mut cache);
        assert!(ov.get_by_name(symbols::SWAP_OBJECT).is_some(), "swap_spear loaded");
        assert!(ov.get_by_name(symbols::SWAP_BODY).is_some(), "armor_wood loaded");
        assert!(ov.get_by_name(symbols::SWAP_HAT).is_some(), "hat_winter loaded");

        let evaluator = SkeletonEvaluator::new();
        let w_t0 = evaluator
            .evaluate_named(&cache, &wilson, "run_loop", 0.0, true, FacingDir::SideRight, &ov, [1.0; 4])
            .expect("evaluate wilson run_loop t=0");
        let w_t1 = evaluator
            .evaluate_named(&cache, &wilson, "run_loop", 0.25, true, FacingDir::SideRight, &ov, [1.0; 4])
            .expect("evaluate wilson run_loop t=0.25");
        let w_left = evaluator
            .evaluate_named(&cache, &wilson, "run_loop", 0.0, true, FacingDir::SideLeft, &ov, [1.0; 4])
            .expect("evaluate wilson run_loop left");
        assert!(w_t0.layers.len() > 5, "wilson layers={}", w_t0.layers.len());
        assert_ne!(w_t0.layers[0].corners_local, w_t1.layers[0].corners_local);
        assert!(w_left.flipped_x && !w_t0.flipped_x);

        let w_tex_set: HashSet<u32> = w_t0.layers.iter().map(|l| l.texture_id).collect();
        assert!(w_tex_set.len() >= 3, "expected base + equipped override textures, got {w_tex_set:?}");

        let deerclops = cache
            .load_mob_package("deerclops")
            .expect("load deerclops package")
            .clone();
        let d_t0 = evaluator
            .evaluate_named(&cache, &deerclops, "walk_loop", 0.0, true, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4])
            .expect("evaluate deerclops walk_loop t=0");
        let d_t1 = evaluator
            .evaluate_named(&cache, &deerclops, "walk_loop", 0.5, true, FacingDir::Down, &SymbolOverrideMap::new(), [1.0; 4])
            .expect("evaluate deerclops walk_loop t=0.5");
        assert!(d_t0.layers.len() > 5, "deerclops layers={}", d_t0.layers.len());
        assert_ne!(d_t0.bounds, d_t1.bounds, "deerclops frame bounds should evolve across walk_loop");

        let mut verts = Vec::new();
        let mut batches = Vec::new();
        emit_sprite_vertices(Vec3::ZERO, Vec3::X, Vec3::Y, 1.0 / 150.0, [1.0; 4], &w_t0.layers, &mut verts, &mut batches);
        assert!(!verts.is_empty() && !batches.is_empty());
        let uploaded = cache.drain_pending_textures();
        assert!(uploaded.len() >= 5, "expected decoded atlas uploads, got {}", uploaded.len());
        eprintln!(
            "SKELETON_STEAM_OK wilson_layers={} wilson_tex_ids={} deerclops_layers={} uploads={} wilson_bounds={:?} deerclops_bounds={:?}",
            w_t0.layers.len(),
            w_tex_set.len(),
            d_t0.layers.len(),
            uploaded.len(),
            w_t0.bounds,
            d_t0.bounds
        );
    }

    #[test]
    fn steam_bird_idle_hop_and_flight_geometry_is_cohesive() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("Steam DST not installed; skipping real bird archive verification");
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            eprintln!("Failed to open Steam VirtualFs; skipping real bird archive verification");
            return;
        };
        let bird_graph = String::from_utf8(vfs.read_file("scripts/stategraphs/SGbird.lua").expect("read SGbird.lua"))
            .expect("SGbird.lua UTF-8");
        for state in ["idle", "hop", "peck", "caw", "glide", "flyaway"] {
            assert!(bird_graph.contains(&format!("name = \"{state}\"")), "SGbird state {state}");
        }
        let mut cache = SkeletonCache::new(Arc::new(vfs));
        let evaluator = SkeletonEvaluator::new();
        let empty = SymbolOverrideMap::new();

        for (key, expected_build) in [("robin", "robin_build.zip"), ("crow", "crow_build.zip")] {
            let spec = entity_skeleton_spec(key).expect("registered bird skeleton");
            assert_eq!(spec.build_zip, expected_build);
            assert!(spec.bank_zips.contains(&"crow.zip"));
            let package = cache.load_entity_package(key).expect("load bird package").clone();
            let build_id = package.build_id.expect("bird package build");
            let build = cache.get_build(build_id).expect("bird BILD");
            assert_eq!(build.name, expected_build);
            let bank = package.banks.iter().find(|bank| bank.clips.iter().any(|clip| clip.name == "idle"))
                .expect("crow.zip animation bank");
            for expected_clip in ["idle", "hop", "peck", "caw", "sleep_loop", "glide", "takeoff_vertical_pre", "takeoff_vertical_loop", "takeoff_diagonal_pre", "takeoff_diagonal_loop"] {
                assert!(bank.clips.iter().any(|clip| clip.name == expected_clip), "{key}: crow.zip is missing clip {expected_clip}");
            }
            for required_symbol in ["crow_body", "crow_wing", "crow_leg", "crow_beak", "crow_eye", "tail_feather"] {
                assert!(build.has_symbol(required_symbol), "{key}: missing required bird symbol {required_symbol}");
            }
            for (requested, archived_clip) in [("idle", "idle"), ("hop", "hop"), ("fly", "glide")] {
                let (clip, _) = package.find_clip(archived_clip, FacingDir::Down).unwrap_or_else(|| panic!("{key} missing {archived_clip} clip"));
                assert!(!clip.frames.is_empty());
                for elem in &clip.frames[0].elements {
                    let Some(symbol) = build.find_symbol(elem.symbol_hash) else { continue };
                    let Some(frame) = select_symbol_frame(symbol, elem.frame_num, false) else { continue };
                    let end = frame.vb_start.checked_add(frame.num_verts).expect("bird vertex range overflow");
                    assert!(end as usize <= build.build.vertices.len(), "{key}: {} vb_start={} num_verts={}", symbol.name, frame.vb_start, frame.num_verts);
                    if matches!(symbol.name.as_str(), "crow_wing" | "crow_body") && frame.num_verts >= 6 {
                        let verts = &build.build.vertices[frame.vb_start as usize..end as usize];
                        let first_quad = &verts[..6];
                        assert!(same_build_vert(&first_quad[1], &first_quad[3]) && same_build_vert(&first_quad[2], &first_quad[5]),
                            "{key}: {} must use verified Klei (A,B,C)+(B,D,C) triangle pair", symbol.name);
                    }
                }
                let evaluated = evaluator.evaluate(&cache, build_id, clip, 0.0, true, FacingDir::Down, &empty, [1.0; 4]);
                let bounds = evaluated.bounds;
                assert!(bounds.is_valid(), "{key}:{requested} invalid bounds {bounds:?}");
                assert!(bounds.width() > 100.0 && bounds.width() < 460.0, "{key}:{requested} width={} bounds={bounds:?}", bounds.width());
                assert!(bounds.height() > 100.0 && bounds.height() < 260.0, "{key}:{requested} height={} bounds={bounds:?}", bounds.height());
                assert!((12..=20).contains(&evaluated.layers.len()), "{key}:{requested} exploded/empty symbol layers={}", evaluated.layers.len());
                assert!(evaluated.layers.iter().flat_map(|layer| layer.corners_local).all(|p| {
                    p[0].is_finite() && p[1].is_finite()
                        && p[0] >= bounds.min_x - 0.01 && p[0] <= bounds.max_x + 0.01
                        && p[1] >= bounds.min_y - 0.01 && p[1] <= bounds.max_y + 0.01
                }), "{key}:{requested} geometry escaped its cohesive bounds");
                for (li, layer) in evaluated.layers.iter().enumerate() {
                    let c = layer.corners_local;
                    let tri1 = ((c[1][0] - c[0][0]) * (c[2][1] - c[0][1])
                        - (c[1][1] - c[0][1]) * (c[2][0] - c[0][0]))
                        .abs();
                    let tri2 = ((c[2][0] - c[0][0]) * (c[3][1] - c[0][1])
                        - (c[2][1] - c[0][1]) * (c[3][0] - c[0][0]))
                        .abs();
                    assert!(
                        tri1 > 0.01 || tri2 > 0.01,
                        "{key}:{requested} layer {li} has degenerate zero-area quad: {c:?}"
                    );
                    for i in 0..4 {
                        for j in (i + 1)..4 {
                            let dx = c[i][0] - c[j][0];
                            let dy = c[i][1] - c[j][1];
                            assert!(
                                dx * dx + dy * dy > 1e-4,
                                "{key}:{requested} layer {li} has collapsed corners {i}/{j}: {c:?}"
                            );
                        }
                    }
                }
                if archived_clip == "idle" {
                    assert!(clip.frames[0].elements.iter().any(|elem| elem.m_b.abs() > 0.1 && elem.m_c.abs() > 0.1),
                        "{key}: idle must cover actual rotated leg matrices");
                    let side_left = evaluator.evaluate(&cache, build_id, clip, 0.0, true, FacingDir::SideLeft, &empty, [1.0; 4]);
                    assert!(side_left.flipped_x, "{key}: horizontal left-facing mirror should be active");
                    assert!((side_left.bounds.width() - bounds.width()).abs() < 0.01, "{key}: facing mirror changed bird width");
                }
                eprintln!("BIRD_GEOMETRY {key}:{requested} -> {} layers, bounds={bounds:?}", evaluated.layers.len());
            }
            let (live_idle, _, _) = cache.eval_live_anim_detailed(
                &evaluator,
                key,
                "crow",
                key,
                None,
                "idle",
                0.0,
                true,
                FacingDir::Down,
                &[],
                &[],
                &[],
                [1.0; 4],
            ).expect("live build stem resolves through the registered bird spec");
            assert_eq!(live_idle.clip_name, "idle");
            assert!(live_idle.bounds.is_valid() && (12..=20).contains(&live_idle.layers.len()));
        }
        assert_eq!(entity_skeleton_spec("robin_winter").map(|spec| spec.build_zip), Some("robin_winter_build.zip"));
    }

    #[test]
    fn stage15b_registry_sg_states_winding_and_equipment_keys() {
        // All 18 playable characters registered uniquely.
        assert_eq!(PLAYER_CHARACTER_KEYS.len(), 18);
        for id in 0u8..18 {
            let (key, zip) = character_build_spec(id);
            assert_eq!(key, PLAYER_CHARACTER_KEYS[id as usize]);
            assert!(zip.ends_with(".zip"));
            assert_eq!(character_id_by_key(key), Some(id));
            assert!(entity_skeleton_spec(key).is_some());
        }
        assert_eq!(character_id_by_key("maxwell"), Some(8));
        assert_eq!(character_id_by_key("wigfrid"), Some(9));
        assert!(entity_skeleton_spec("goosemoose").is_some());
        assert!(entity_skeleton_spec("boat").is_some());

        // Facing SG codes: 0=Down, 1=Up, 2=Left, 3=Right.
        assert_eq!(FacingDir::from_sg_facing(0), FacingDir::Down);
        assert_eq!(FacingDir::from_sg_facing(1), FacingDir::Up);
        assert_eq!(FacingDir::from_sg_facing(2), FacingDir::SideLeft);
        assert_eq!(FacingDir::from_sg_facing(3), FacingDir::SideRight);

        // StateGraph clip fallback chains.
        assert!(!SgAnimState::Death.is_looping());
        assert!(!SgAnimState::Hit.is_looping());
        assert!(SgAnimState::Run.is_looping());
        assert_eq!(sg_clip_candidates(8)[0], "atk");
        assert!(sg_clip_candidates(8).contains(&"attack"));
        assert!(sg_clip_candidates(8).contains(&"idle_loop"));
        assert_eq!(sg_clip_candidates(6)[0], "death");
        assert_eq!(SgAnimState::from_state_name("cook"), SgAnimState::Work);

        // Expanded hand/head/body paperdoll key mappings.
        for hand in [
            "axe", "goldenaxe", "pickaxe", "goldenpickaxe", "shovel", "spear",
            "hambat", "nightsword", "tentaclespike", "torch", "lantern", "cane",
            "staff", "fishingrod",
        ] {
            assert_eq!(hand_override_by_key(hand).map(|s| s.slot_name), Some(symbols::SWAP_OBJECT), "hand={hand}");
        }
        for head in [
            "strawhat", "footballhelm", "winterhat", "beefalohat", "tophat",
            "minerhat", "eyerbrellahat", "ruins_hat", "hivehat", "alterguardianhat",
        ] {
            assert_eq!(head_override_by_key(head).map(|s| s.slot_name), Some(symbols::SWAP_HAT), "head={head}");
        }
        for body in [
            "armorgrass", "armorwood", "armormarble", "armorruins", "backpack", "krampus_sack",
        ] {
            assert_eq!(body_override_by_key(body).map(|s| s.slot_name), Some(symbols::SWAP_BODY), "body={body}");
        }
        let pd = PaperdollEquipment::from_keys("wanda", Some("tentaclespike"), Some("krampus_sack"), Some("alterguardianhat"));
        assert_eq!(pd.overrides().len(), 3);
        assert_eq!(pd.character_key, "wanda");
        assert!(equipment_override_by_key("unknown_widget").is_none());

        // Horizontal flip preserves signed 2D winding area sign!
        let mut cache = SkeletonCache::empty();
        let build_id = cache.insert_build("quad", make_test_build("quad", "body", 20.0, 30.0, 0.0), vec![1]);
        let clip = AnimClip {
            name: "idle_loop".into(),
            facing_byte: facing_bits::RIGHT,
            root_hash: 0,
            fps: 30.0,
            frames: vec![AnimFrame {
                bbox: [0.0; 4],
                events: vec![],
                elements: vec![elem("body", 0, 1.0, 0.0, 0.0, 1.0, 5.0, 0.0, 0.0)],
            }],
        };
        let eval = SkeletonEvaluator::new();
        let right = eval.evaluate(&cache, build_id, &clip, 0.0, true, FacingDir::SideRight, &SymbolOverrideMap::new(), [1.0; 4]);
        let left = eval.evaluate(&cache, build_id, &clip, 0.0, true, FacingDir::SideLeft, &SymbolOverrideMap::new(), [1.0; 4]);
        let signed_area = |q: &EvaluatedLayerQuad| {
            let [a, b, c, _] = q.corners_local;
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        assert!(signed_area(&right.layers[0]).signum() == signed_area(&left.layers[0]).signum());
        assert_eq!(left.layers[0].uvs[1], right.layers[0].uvs[3]);
    }

    #[test]
    fn steam_vfs_all_stage15b_entities_and_equipment() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("Steam DST not installed; skipping Stage 15B real zip test");
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            eprintln!("Failed to open Steam VirtualFs; skipping Stage 15B real zip test");
            return;
        };
        let mut cache = SkeletonCache::new(Arc::new(vfs));
        let evaluator = SkeletonEvaluator::new();
        let empty = SymbolOverrideMap::new();

        let mut chars_ok = 0usize;
        for id in 0u8..18 {
            if let Some(pkg) = cache.load_character_package(id).cloned() {
                if let Some(ev) = evaluator.evaluate_sg_state(&cache, &pkg, 0, 0.0, FacingDir::Down, &empty, [1.0; 4]) {
                    if !ev.layers.is_empty() {
                        chars_ok += 1;
                    }
                }
            }
        }

        let bosses = [
            "deerclops", "bearger", "dragonfly", "moose", "antlion", "beequeen",
            "klaus", "toadstool", "malbatross", "stalker_atrium", "alterguardian_phase1", "minotaur",
        ];
        let mobs = [
            "spider", "hound", "pigman", "beefalo", "bunnyman", "knight",
            "bishop", "rook", "tallbird", "walrus", "tentacle", "merm", "bat",
        ];
        let structures = [
            "boat_player", "cookpot", "researchlab", "researchlab2", "researchlab4",
            "campfire", "firepit", "treasurechest", "icebox", "tent", "beebox",
        ];
        let mut bosses_ok = 0usize;
        let mut mobs_ok = 0usize;
        let mut structs_ok = 0usize;
        let mut total_layers = 0usize;
        let mut failures = Vec::new();

        for (group_name, list, counter) in [
            ("boss", &bosses[..], &mut bosses_ok),
            ("mob", &mobs[..], &mut mobs_ok),
            ("struct", &structures[..], &mut structs_ok),
        ] {
            for &key in list {
                let loaded = cache.load_entity_package(key).cloned();
                // In vanilla Klei DST, `tentacle` clip `idle` intentionally references
                // omitted build frame 29 (underground hidden); verify emerged `sg_state=8`.
                let eval_sg = if key == "tentacle" {
                    let hidden = loaded.as_ref().and_then(|pkg| {
                        evaluator.evaluate_sg_state(&cache, pkg, 0, 0.0, FacingDir::Down, &empty, [1.0; 4])
                    });
                    assert!(
                        hidden.as_ref().is_some_and(|e| e.layers.is_empty()),
                        "tentacle idle must stay underground-hidden (omitted BILD frame 29)"
                    );
                    8
                } else {
                    0
                };
                let ev = loaded.as_ref().and_then(|pkg| {
                    evaluator.evaluate_sg_state(&cache, pkg, eval_sg, 0.0, FacingDir::Down, &empty, [1.0; 4])
                });
                match ev {
                    Some(e) if !e.layers.is_empty() => {
                        *counter += 1;
                        total_layers += e.layers.len();
                        let atk_clip = loaded
                            .as_ref()
                            .and_then(|pkg| resolve_sg_clip(pkg, 8, FacingDir::SideRight))
                            .map(|(c, _)| c.name.as_str())
                            .unwrap_or("none");
                        eprintln!("STAGE15B_ENT {group_name}:{key} layers={} idle_clip={} atk_clip={atk_clip}", e.layers.len(), e.clip_name);
                    }
                    _ => failures.push(format!("{group_name}:{key}")),
                }
            }
        }

        // Verify ALL requested paperdoll equipment zips and target symbols resolve in real Steam archives!
        let hand_keys = [
            "axe", "goldenaxe", "pickaxe", "goldenpickaxe", "shovel", "spear",
            "hambat", "nightsword", "tentaclespike", "torch", "lantern", "cane",
            "staff", "fishingrod",
        ];
        let head_keys = [
            "strawhat", "footballhelm", "winterhat", "beefalohat", "tophat",
            "minerhat", "eyerbrellahat", "ruins_hat", "hivehat", "alterguardianhat",
        ];
        let body_keys = [
            "armorgrass", "armorwood", "armormarble", "armorruins", "backpack", "krampus_sack",
        ];
        let mut gear_ok = 0usize;
        let mut gear_miss = Vec::new();
        for k in hand_keys.into_iter().chain(head_keys).chain(body_keys) {
            let Some(spec) = equipment_override_by_key(k) else {
                gear_miss.push(k);
                continue;
            };
            let ov = PaperdollEquipment::from_keys("wilson", None, None, None)
                .with_override(spec)
                .apply_equipment_swaps(&mut cache);
            if ov.get_by_name(spec.slot_name).is_some() {
                gear_ok += 1;
            } else {
                gear_miss.push(k);
            }
        }

        let total_gear = hand_keys.len() + head_keys.len() + body_keys.len();
        eprintln!(
            "STAGE15B_STEAM_SUMMARY chars={chars_ok}/18 bosses={bosses_ok}/{} mobs={mobs_ok}/{} structs={structs_ok}/{} gear={gear_ok}/{total_gear} total_layers={total_layers} failures={failures:?} gear_miss={gear_miss:?}",
            bosses.len(),
            mobs.len(),
            structures.len(),
        );
        assert_eq!(chars_ok, 18, "all 18 chars should evaluate (DLC fallback to wilson.zip)");
        assert_eq!(bosses_ok, bosses.len(), "missing bosses: {failures:?}");
        assert_eq!(mobs_ok, mobs.len(), "missing mobs: {failures:?}");
        assert_eq!(structs_ok, structures.len(), "missing structures: {failures:?}");
        assert_eq!(gear_ok, total_gear, "missing gear: {gear_miss:?}");
    }

    #[test]
    fn negative_caches_namespace_build_and_bank_without_cross_poisoning() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("Steam DST not installed; skipping negative-cache namespace test");
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            eprintln!("Failed to open Steam VirtualFs; skipping negative-cache namespace test");
            return;
        };
        let mut cache = SkeletonCache::new(Arc::new(vfs));

        // Build-only zip (`wilson.zip`): bank lookup records `bank:wilson.zip` and must NOT block build lookup.
        assert!(cache.load_bank_zip("wilson.zip", &[]).is_none());
        assert!(cache.missing_zips.contains("bank:wilson.zip"));
        assert!(cache.load_build_zip("wilson.zip").is_some(), "bank negative cache must not poison build lookup");

        // Bank-only zip (`player_basic.zip`): build lookup records `build:player_basic.zip` and must NOT block bank lookup.
        assert!(cache.load_build_zip("player_basic.zip").is_none());
        assert!(cache.missing_zips.contains("build:player_basic.zip"));
        assert!(cache.load_bank_zip("player_basic.zip", &[]).is_some(), "build negative cache must not poison bank lookup");

        // Warmed repeated eval_live_anim("wilson", "wilson", "wilson", ...) must hit negative cache and stay sub-ms.
        let eval = SkeletonEvaluator::new();
        let sw = vec![(Arc::from("swap_object"), Arc::from("swap_axe"), Arc::from("swap_axe"))];
        let _ = cache.eval_live_anim(&eval, "wilson", "wilson", "wilson", None, "run_loop", 0.1, true, FacingDir::Down, &sw, &[], &[], [1.0; 4]);
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            let res = cache.eval_live_anim(&eval, "wilson", "wilson", "wilson", None, "run_loop", 0.1, true, FacingDir::Down, &sw, &[], &[], [1.0; 4]);
            assert!(res.is_some());
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(elapsed_ms < 25.0, "expected 20 cached wilson/wilson evals < 25ms, got {elapsed_ms:.2}ms");
    }

    #[test]
    fn protected_base_build_survives_dynamic_eviction_and_drains_evicted_tex_ids() {
        let mut cache = SkeletonCache::empty();
        let dummy = KleiBuild {
            version: 6,
            name: "dummy".to_string(),
            atlases: Vec::new(),
            symbols: Vec::new(),
            vertices: Vec::new(),
        };
        let base_id = cache.insert_build_internal("base_protected.zip", dummy.clone(), vec![777], false, &[]);
        for i in 1..MAX_CACHED_BUILDS {
            let tex_id = 1000 + i as u32;
            cache.insert_build_internal(format!("dyn_{i}.zip"), dummy.clone(), vec![tex_id], false, &[base_id]);
        }
        assert_eq!(cache.build_count(), MAX_CACHED_BUILDS);

        // Inserting one more dynamic build with base_id protected must evict dyn_1 (tex 1001), NOT base_id (tex 777).
        let extra_id = cache.insert_build_internal("extra.zip", dummy, vec![9999], false, &[base_id]);
        assert_ne!(extra_id, base_id);
        let kept = cache.get_build(base_id).expect("protected base_build_id must remain resident");
        assert_eq!(kept.name, "base_protected.zip");
        assert_eq!(kept.atlas_texture_ids, vec![777]);

        let evicted = cache.drain_evicted_textures();
        assert_eq!(evicted, vec![1001]);
        assert!(cache.drain_evicted_textures().is_empty());
    }

    #[test]
    fn same_frame_eviction_cancels_pending_upload_without_queueing_removal() {
        let mut cache = SkeletonCache::empty();
        let dummy = KleiBuild {
            version: 6,
            name: "dummy".to_string(),
            atlases: Vec::new(),
            symbols: Vec::new(),
            vertices: Vec::new(),
        };
        let pending_tex_id = 5000u32;
        cache.pending_textures.push(TextureUpload {
            id: pending_tex_id,
            label: "pending_evict".to_string(),
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        });
        cache.insert_build_internal("first_pending.zip", dummy.clone(), vec![pending_tex_id], false, &[]);
        for i in 1..MAX_CACHED_BUILDS {
            cache.insert_build_internal(format!("fill_{i}.zip"), dummy.clone(), vec![6000 + i as u32], false, &[]);
        }
        // Trigger eviction of `first_pending.zip` before its texture was ever drained/uploaded.
        cache.insert_build_internal("overflow.zip", dummy, vec![7777], false, &[]);
        assert!(
            cache.pending_textures.iter().all(|up| up.id != pending_tex_id),
            "evicted un-uploaded texture must be removed from pending_textures"
        );
        assert!(
            !cache.drain_evicted_textures().contains(&pending_tex_id),
            "un-uploaded texture must NOT be queued into pending_evicted_textures"
        );
    }
}
