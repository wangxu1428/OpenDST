use std::collections::HashMap;
use std::sync::Arc;

use opendst_formats::anim::{self, EvaluatedVertex, LoadedAnimZip};
use opendst_formats::ktex;
use opendst_vfs::VirtualFs;

use crate::types::TextureUpload;

#[derive(Clone, Copy, Debug)]
pub struct PrefabSpec {
    pub key: &'static str,
    pub build_zip: &'static str,
    pub extra_build_zip: Option<&'static str>,
    pub anim_zip: &'static str,
    pub clip: &'static str,
    pub symbol_override: Option<(&'static str, &'static str)>,
    pub preferred_facing: u8,
    pub scale: f32,
    pub light: Option<(f32, [f32; 3], f32)>,
}

macro_rules! spec {
    ($key:literal, $build:literal, $anim:literal, $clip:literal, $scale:literal) => {
        PrefabSpec {
            key: $key,
            build_zip: $build,
            extra_build_zip: None,
            anim_zip: $anim,
            clip: $clip,
            symbol_override: None,
            preferred_facing: 0x04,
            scale: $scale,
            light: None,
        }
    };
}

macro_rules! food_spec {
    ($key:literal, $symbol:literal) => {
        PrefabSpec {
            key: $key,
            build_zip: "cook_pot_food.zip",
            extra_build_zip: None,
            anim_zip: "cook_pot_food.zip",
            clip: "idle",
            symbol_override: Some(("swap_food", $symbol)),
            preferred_facing: 0xFF,
            scale: 0.8,
            light: None,
        }
    };
}

pub fn prefab_spec(key: &str) -> Option<PrefabSpec> {
    Some(match key {
        // Playable characters (v0.1 + v1.0)
        "wilson" => spec!("wilson", "wilson.zip", "player_idles.zip", "idle_loop", 1.0),
        "wilson_run" => spec!("wilson_run", "wilson.zip", "player_basic.zip", "run_loop", 1.0),
        "willow" => spec!("willow", "willow.zip", "player_idles.zip", "idle_loop", 1.0),
        "wolfgang" => spec!("wolfgang", "wolfgang.zip", "player_idles.zip", "idle_loop", 1.0),
        "wendy" => spec!("wendy", "wendy.zip", "player_idles.zip", "idle_loop", 1.0),
        "wx78" => spec!("wx78", "wx78.zip", "player_idles.zip", "idle_loop", 1.0),
        "wickerbottom" => spec!("wickerbottom", "wickerbottom.zip", "player_idles.zip", "idle_loop", 1.0),
        // Flora, boulders & terrain structures
        "evergreen" => spec!("evergreen", "evergreen_new.zip", "evergreen_tall_old.zip", "sway1_loop_tall", 1.08),
        "evergreen_sparse" => spec!("evergreen_sparse", "evergreen_new.zip", "evergreen_short_normal.zip", "sway1_loop_short", 0.95),
        "deciduoustree" => PrefabSpec {
            key: "deciduoustree",
            build_zip: "tree_leaf_trunk_build.zip",
            extra_build_zip: Some("tree_leaf_green_build.zip"),
            anim_zip: "tree_leaf_short.zip",
            clip: "sway1_loop_short",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: None,
        },
        "twiggytree" => spec!("twiggytree", "twiggy_build.zip", "twiggy_short_normal.zip", "sway1_loop_short", 0.95),
        "grass" => spec!("grass", "grass1.zip", "grass.zip", "idle", 0.95),
        "sapling" => spec!("sapling", "sapling.zip", "sapling.zip", "sway", 0.95),
        "berrybush" => spec!("berrybush", "berrybush.zip", "berrybush.zip", "idle", 0.95),
        "berrybush2" => spec!("berrybush2", "berrybush2.zip", "berrybush2.zip", "idle", 0.95),
        "berrybush_juicy" => spec!("berrybush_juicy", "berrybush_juicy.zip", "berrybush_juicy.zip", "idle", 0.95),
        "flower" | "flower_evil" => spec!("flower", "flowers.zip", "flowers.zip", "f1", 0.85),
        "rock1" => spec!("rock1", "rock.zip", "rock.zip", "full", 1.0),
        "rock2" => spec!("rock2", "rock2.zip", "rock2.zip", "full", 1.0),
        "rock_flintless" | "rock_moon" => spec!("rock_flintless", "rock_flintless.zip", "rock_flintless.zip", "full", 1.0),
        "firepit" => PrefabSpec {
            key: "firepit",
            build_zip: "firepit.zip",
            extra_build_zip: None,
            anim_zip: "firepit.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: Some((15.0, [1.0, 0.62, 0.24], 1.75)),
        },
        "campfire" => PrefabSpec {
            key: "campfire",
            build_zip: "campfire.zip",
            extra_build_zip: None,
            anim_zip: "campfire.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: Some((12.0, [1.0, 0.56, 0.20], 1.5)),
        },
        "campfire_fire" => spec!("campfire_fire", "campfire_fire.zip", "campfire_fire.zip", "level3", 0.9),
        "pigman" => spec!("pigman", "pig_build.zip", "ds_pig_basic.zip", "idle_loop", 1.0),
        "pighouse" => spec!("pighouse", "pig_house.zip", "pig_house.zip", "idle", 1.0),
        "beefalo" => spec!("beefalo", "beefalo_build.zip", "beefalo_basic.zip", "idle_loop", 1.05),
        "cookpot" => spec!("cookpot", "cook_pot.zip", "cook_pot.zip", "idle_empty", 1.0),
        "icebox" => spec!("icebox", "ice_box.zip", "ice_box.zip", "closed", 1.0),
        "chester" => spec!("chester", "chester_build.zip", "chester.zip", "idle_loop", 0.95),
        "tent" => PrefabSpec {
            key: "tent",
            build_zip: "tent.zip",
            extra_build_zip: None,
            anim_zip: "tent.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: None,
        },
        "researchlab" => spec!("researchlab", "researchlab.zip", "researchlab.zip", "idle", 1.0),
        "researchlab2" => PrefabSpec {
            key: "researchlab2",
            build_zip: "researchlab2.zip",
            extra_build_zip: None,
            anim_zip: "researchlab2.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.05,
            light: Some((6.0, [0.48, 0.86, 1.0], 0.45)),
        },
        "researchlab4" => PrefabSpec {
            key: "researchlab4",
            build_zip: "researchlab4.zip",
            extra_build_zip: None,
            anim_zip: "researchlab4.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.05,
            light: Some((6.5, [0.72, 0.48, 1.0], 0.55)),
        },
        "treasurechest" => spec!("treasurechest", "treasure_chest.zip", "treasure_chest.zip", "closed", 1.0),
        "slow_farmplot" | "farm_plot" | "fast_farmplot" => spec!("slow_farmplot", "farmplot.zip", "farmplot.zip", "full", 1.0),
        "resurrectionstone" => spec!("resurrectionstone", "resurrection_stone.zip", "resurrection_stone.zip", "idle_activate", 1.05),
        "multiplayer_portal" | "multiplayer_portal_moonrock" => spec!("multiplayer_portal", "portal_stone.zip", "portal_stone.zip", "idle_loop", 1.05),
        "wormhole" => spec!("wormhole", "teleporter_worm_build.zip", "teleporter_worm.zip", "idle_loop", 1.0),
        "moonglass" | "moonglass_rock" | "moon_altar_rock_glass" => PrefabSpec {
            key: "moonglass",
            build_zip: "moonglass_rock.zip",
            extra_build_zip: None,
            anim_zip: "moonglass_rock.zip",
            clip: "full",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: Some((6.5, [0.45, 0.78, 1.0], 0.65)),
        },
        "spiderden" => spec!("spiderden", "spider_cocoon.zip", "spider_cocoon.zip", "cocoon_medium", 1.0),
        "beehive" => spec!("beehive", "beehive.zip", "beehive.zip", "cocoon_small", 1.0),
        "fireflies" => PrefabSpec {
            key: "fireflies",
            build_zip: "fireflies.zip",
            extra_build_zip: None,
            anim_zip: "fireflies.zip",
            clip: "swarm_loop",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.85,
            light: Some((5.5, [0.95, 0.92, 0.45], 0.85)),
        },
        // Caves & subterranean structures (v0.9)
        "cave_entrance" => spec!("cave_entrance", "cave_entrance.zip", "cave_entrance.zip", "open", 1.1),
        "cave_exit" => PrefabSpec {
            key: "cave_exit",
            build_zip: "cave_exit_rope.zip",
            extra_build_zip: None,
            anim_zip: "cave_exit_rope.zip",
            clip: "idle_loop",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: Some((9.5, [0.58, 0.78, 1.0], 1.05)),
        },
        "flower_cave" => PrefabSpec {
            key: "flower_cave",
            build_zip: "bulb_plant_double.zip",
            extra_build_zip: None,
            anim_zip: "bulb_plant_double.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: Some((8.0, [0.85, 0.96, 0.56], 1.15)),
        },
        "batcave" => PrefabSpec {
            key: "batcave",
            build_zip: "batcave.zip",
            extra_build_zip: None,
            anim_zip: "batcave.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.1,
            light: None,
        },
        "cavein_boulder" => PrefabSpec {
            key: "cavein_boulder",
            build_zip: "swap_cavein_boulder.zip",
            extra_build_zip: None,
            anim_zip: "cavein_boulder.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.0,
            light: None,
        },
        "quake_falling_debris" => PrefabSpec {
            key: "quake_falling_debris",
            build_zip: "cavein_debris_fx.zip",
            extra_build_zip: None,
            anim_zip: "cavein_debris_fx.zip",
            clip: "anim",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.95,
            light: None,
        },
        "stalagmite" => spec!("stalagmite", "rock_stalagmite.zip", "rock_stalagmite.zip", "full", 1.05),
        "mushtree_tall" => PrefabSpec {
            key: "mushtree_tall",
            build_zip: "mushroom_tree_tall.zip",
            extra_build_zip: None,
            anim_zip: "mushroom_tree_tall.zip",
            clip: "idle_loop",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 1.1,
            light: Some((7.5, [0.45, 0.68, 1.0], 0.75)),
        },
        // Portable resources & food items (verified Steam DST asset names)
        "log" => spec!("log", "log.zip", "log.zip", "idle", 0.8),
        "twigs" => spec!("twigs", "twigs.zip", "twigs.zip", "idle", 0.8),
        "cutgrass" => spec!("cutgrass", "cutgrass.zip", "cutgrass.zip", "idle", 0.8),
        "flint" => spec!("flint", "flint.zip", "flint.zip", "idle", 0.8),
        "rocks" => spec!("rocks", "rocks.zip", "rocks.zip", "f1", 0.8),
        "goldnugget" => spec!("goldnugget", "gold_nugget.zip", "gold_nugget.zip", "idle", 0.8),
        "berries" => spec!("berries", "berries.zip", "berries.zip", "idle", 0.8),
        "berries_cooked" => spec!("berries_cooked", "berries.zip", "berries.zip", "cooked", 0.8),
        "carrot" => spec!("carrot", "carrot.zip", "carrot.zip", "idle", 0.8),
        "carrot_cooked" => spec!("carrot_cooked", "carrot.zip", "carrot.zip", "cooked", 0.8),
        "seeds" => spec!("seeds", "seeds.zip", "seeds.zip", "idle", 0.75),
        "poop" => spec!("poop", "poop.zip", "poop.zip", "dump", 0.78),
        "beefalowool" => spec!("beefalowool", "beefalo_wool.zip", "beefalo_wool.zip", "idle", 0.82),
        "pigskin" => spec!("pigskin", "pigskin.zip", "pigskin.zip", "idle", 0.82),
        "corn" => spec!("corn", "corn.zip", "corn.zip", "idle", 0.8),
        "dragonfruit" => spec!("dragonfruit", "dragonfruit.zip", "dragonfruit.zip", "idle", 0.8),
        "pinecone" => spec!("pinecone", "pinecone.zip", "pinecone.zip", "idle", 0.75),
        "meat" => spec!("meat", "meat.zip", "meat.zip", "raw", 0.8),
        "cookedmeat" => spec!("cookedmeat", "meat.zip", "meat.zip", "cooked", 0.8),
        "monstermeat" => spec!("monstermeat", "meat_monster.zip", "meat_monster.zip", "idle", 0.8),
        "cookedmonstermeat" => spec!("cookedmonstermeat", "meat_monster.zip", "meat_monster.zip", "cooked", 0.8),
        // Crock Pot prepared foods share cook_pot_food.zip and override swap_food symbol.
        "meatballs" => food_spec!("meatballs", "meatballs"),
        "meaty_stew" | "bonestew" => food_spec!("meaty_stew", "bonestew"),
        "ratatouille" => food_spec!("ratatouille", "ratatouille"),
        "fistful_of_jam" | "jammypreserves" => food_spec!("fistful_of_jam", "jammypreserves"),
        "monsterlasagna" => food_spec!("monsterlasagna", "monsterlasagna"),
        "wetgoop" => food_spec!("wetgoop", "wetgoop"),
        "spoiled_food" => spec!("spoiled_food", "spoiled_food.zip", "spoiled_food.zip", "idle", 0.8),
        "ash" => spec!("ash", "ash.zip", "ash.zip", "idle", 0.8),
        "charcoal" => spec!("charcoal", "charcoal.zip", "charcoal.zip", "idle", 0.8),
        "rope" => spec!("rope", "rope.zip", "rope.zip", "idle", 0.8),
        "boards" => spec!("boards", "boards.zip", "boards.zip", "idle", 0.8),
        "cutstone" => spec!("cutstone", "cutstone.zip", "cutstone.zip", "idle", 0.8),
        "spidergland" => spec!("spidergland", "spider_gland.zip", "spider_gland.zip", "idle", 0.8),
        "silk" => spec!("silk", "silk.zip", "silk.zip", "idle", 0.8),
        "houndstooth" => spec!("houndstooth", "hounds_tooth.zip", "hounds_tooth.zip", "idle", 0.82),
        "deerclops_eyeball" => spec!("deerclops_eyeball", "deerclops_eyeball.zip", "deerclops_eyeball.zip", "idle", 0.9),
        "bearger_fur" => spec!("bearger_fur", "bearger_fur.zip", "bearger_fur.zip", "idle", 0.85),
        "reviver" | "telltaleheart" => spec!("reviver", "bloodpump.zip", "bloodpump.zip", "idle", 0.85),
        "redgem" => spec!("redgem", "gems.zip", "gems.zip", "redgem_idle", 0.82),
        "bluegem" => spec!("bluegem", "gems.zip", "gems.zip", "bluegem_idle", 0.82),
        "ghost_player" => PrefabSpec {
            key: "ghost_player",
            build_zip: "ghost_wilson_build.zip",
            extra_build_zip: None,
            anim_zip: "player_ghost_withhat.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0x04,
            scale: 1.0,
            light: Some((5.0, [0.70, 0.90, 1.0], 0.55)),
        },
        "lightbulb" => PrefabSpec {
            key: "lightbulb",
            build_zip: "bulb.zip",
            extra_build_zip: None,
            anim_zip: "bulb.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.8,
            light: Some((5.0, [0.85, 0.95, 0.65], 0.65)),
        },
        "batwing" => PrefabSpec {
            key: "batwing",
            build_zip: "batwing.zip",
            extra_build_zip: None,
            anim_zip: "batwing.zip",
            clip: "raw",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        "guano" => PrefabSpec {
            key: "guano",
            build_zip: "guano.zip",
            extra_build_zip: None,
            anim_zip: "guano.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.78,
            light: None,
        },
        "wormlight" => PrefabSpec {
            key: "wormlight",
            build_zip: "worm_light.zip",
            extra_build_zip: None,
            anim_zip: "worm_light.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: Some((6.0, [0.95, 0.96, 0.58], 0.95)),
        },
        "nitre" => PrefabSpec {
            key: "nitre",
            build_zip: "nitre.zip",
            extra_build_zip: None,
            anim_zip: "nitre.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.80,
            light: None,
        },
        "marble" => PrefabSpec {
            key: "marble",
            build_zip: "marble.zip",
            extra_build_zip: None,
            anim_zip: "marble.zip",
            clip: "anim",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        // Tools, armor, clothing & survival gear
        "axe" => spec!("axe", "axe.zip", "axe.zip", "idle", 0.9),
        "pickaxe" => spec!("pickaxe", "pickaxe.zip", "pickaxe.zip", "idle", 0.9),
        "torch" => PrefabSpec {
            key: "torch",
            build_zip: "swap_torch.zip",
            extra_build_zip: None,
            anim_zip: "torch.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.9,
            light: Some((7.0, [1.0, 0.70, 0.28], 0.8)),
        },
        "lantern" | "ground_lantern" => PrefabSpec {
            key: "lantern",
            build_zip: "lantern.zip",
            extra_build_zip: None,
            anim_zip: "lantern.zip",
            clip: "idle_on",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.9,
            light: Some((12.0, [1.0, 0.88, 0.50], 1.65)),
        },
        "minerhat" => PrefabSpec {
            key: "minerhat",
            build_zip: "hat_miner.zip",
            extra_build_zip: None,
            anim_zip: "hat_miner.zip",
            clip: "anim",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.9,
            light: Some((11.0, [1.0, 0.94, 0.72], 1.5)),
        },
        "spear" => spec!("spear", "swap_spear.zip", "spear.zip", "idle", 0.9),
        "armorwood" | "logsuit" => spec!("armorwood", "armor_wood.zip", "armor_wood.zip", "anim", 0.9),
        "armorgrass" => spec!("armorgrass", "armor_grass.zip", "armor_grass.zip", "anim", 0.9),
        "footballhat" => spec!("footballhat", "hat_football.zip", "hat_football.zip", "anim", 0.9),
        "winterhat" => spec!("winterhat", "hat_winter.zip", "hat_winter.zip", "anim", 0.9),
        "beefalohat" => spec!("beefalohat", "hat_beefalo.zip", "hat_beefalo.zip", "anim", 0.9),
        "earmuffshat" => spec!("earmuffshat", "hat_earmuffs.zip", "hat_earmuffs.zip", "anim", 0.9),
        "strawhat" => spec!("strawhat", "hat_straw.zip", "hat_straw.zip", "anim", 0.9),
        "umbrella" => spec!("umbrella", "umbrella.zip", "umbrella.zip", "idle", 0.9),
        "rainhat" => spec!("rainhat", "hat_rain.zip", "hat_rain.zip", "anim", 0.9),
        "raincoat" => spec!("raincoat", "torso_rain.zip", "torso_rain.zip", "anim", 0.9),
        "heatrock" => spec!("heatrock", "heat_rock.zip", "heat_rock.zip", "3", 0.85),
        "backpack" => spec!("backpack", "swap_backpack.zip", "backpack.zip", "anim", 0.95),
        // Stage 6 (v1.0) character signature items, Alchemy/Magic gear & spectral ally
        "lighter" => PrefabSpec {
            key: "lighter",
            build_zip: "lighter.zip",
            extra_build_zip: None,
            anim_zip: "lighter.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: Some((7.0, [1.0, 0.65, 0.25], 0.85)),
        },
        "abigail_flower" => PrefabSpec {
            key: "abigail_flower",
            build_zip: "abigail_flower.zip",
            extra_build_zip: None,
            anim_zip: "abigail_flower.zip",
            clip: "idle_1",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: Some((5.0, [0.85, 0.72, 1.0], 0.55)),
        },
        "gears" => PrefabSpec {
            key: "gears",
            build_zip: "gears.zip",
            extra_build_zip: None,
            anim_zip: "gears.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        "book_horticulture" => PrefabSpec {
            key: "book_horticulture",
            build_zip: "books.zip",
            extra_build_zip: None,
            anim_zip: "books.zip",
            clip: "book_horticulture",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.85,
            light: None,
        },
        "transistor" => PrefabSpec {
            key: "transistor",
            build_zip: "transistor.zip",
            extra_build_zip: None,
            anim_zip: "transistor.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        "tophat" => PrefabSpec {
            key: "tophat",
            build_zip: "hat_top.zip",
            extra_build_zip: None,
            anim_zip: "hat_top.zip",
            clip: "anim",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.88,
            light: None,
        },
        "hambat" => PrefabSpec {
            key: "hambat",
            build_zip: "ham_bat.zip",
            extra_build_zip: None,
            anim_zip: "ham_bat.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.88,
            light: None,
        },
        "armormarble" => PrefabSpec {
            key: "armormarble",
            build_zip: "armor_marble.zip",
            extra_build_zip: None,
            anim_zip: "armor_marble.zip",
            clip: "anim",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.90,
            light: None,
        },
        "nightsword" => PrefabSpec {
            key: "nightsword",
            build_zip: "nightmaresword.zip",
            extra_build_zip: None,
            anim_zip: "nightmaresword.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.90,
            light: Some((5.0, [0.45, 0.30, 0.75], 0.45)),
        },
        "armorsanity" => PrefabSpec {
            key: "armorsanity",
            build_zip: "armor_sanity.zip",
            extra_build_zip: None,
            anim_zip: "armor_sanity.zip",
            clip: "anim",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.90,
            light: None,
        },
        "panflute" => PrefabSpec {
            key: "panflute",
            build_zip: "pan_flute.zip",
            extra_build_zip: None,
            anim_zip: "pan_flute.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.85,
            light: None,
        },
        "livinglog" => PrefabSpec {
            key: "livinglog",
            build_zip: "livinglog.zip",
            extra_build_zip: None,
            anim_zip: "livinglog.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        "nightmarefuel" => PrefabSpec {
            key: "nightmarefuel",
            build_zip: "nightmarefuel.zip",
            extra_build_zip: None,
            anim_zip: "nightmarefuel.zip",
            clip: "idle_loop",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: Some((4.5, [0.55, 0.32, 0.85], 0.40)),
        },
        "papyrus" => PrefabSpec {
            key: "papyrus",
            build_zip: "papyrus.zip",
            extra_build_zip: None,
            anim_zip: "papyrus.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        "cutreeds" => PrefabSpec {
            key: "cutreeds",
            build_zip: "cutreeds.zip",
            extra_build_zip: None,
            anim_zip: "cutreeds.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.82,
            light: None,
        },
        "mandrake" => PrefabSpec {
            key: "mandrake",
            build_zip: "mandrake.zip",
            extra_build_zip: None,
            anim_zip: "mandrake.zip",
            clip: "ground",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.85,
            light: None,
        },
        "abigail" => PrefabSpec {
            key: "abigail",
            build_zip: "ghost_abigail_build.zip",
            extra_build_zip: None,
            anim_zip: "ghost_abigail.zip",
            clip: "idle_custom",
            symbol_override: None,
            preferred_facing: 0xFF,
            scale: 0.95,
            light: Some((7.0, [0.78, 0.72, 1.0], 0.85)),
        },
        // Creatures & bosses
        "spider" => spec!("spider", "spider_build.zip", "ds_spider_basic.zip", "idle", 1.0),
        "deerclops" => spec!("deerclops", "deerclops_build.zip", "deerclops_basic.zip", "idle_loop", 1.45),
        "bearger" => spec!("bearger", "bearger_build.zip", "bearger_basic.zip", "idle_loop", 1.45),
        "dragonfly" => spec!("dragonfly", "dragonfly_build.zip", "dragonfly_basic.zip", "idle", 1.25),
        "hound" => spec!("hound", "hound.zip", "hound_basic.zip", "idle", 1.0),
        "firehound" => spec!("firehound", "hound_red_ocean.zip", "hound_basic.zip", "idle", 1.0),
        "icehound" => spec!("icehound", "hound_ice_ocean.zip", "hound_basic.zip", "idle", 1.0),
        "tentacle" => spec!("tentacle", "tentacle.zip", "tentacle.zip", "idle", 1.0),
        "rabbit" => spec!("rabbit", "rabbit_build.zip", "ds_rabbit_basic.zip", "idle", 0.75),
        "rabbithole" => spec!("rabbithole", "rabbit_hole.zip", "rabbit_hole.zip", "idle", 0.95),
        "bat" => spec!("bat", "bat_basic.zip", "bat_basic.zip", "fly_loop", 0.95),
        "worm" => spec!("worm", "worm.zip", "worm.zip", "idle_loop", 1.0),
        "monkey" => PrefabSpec {
            key: "monkey",
            build_zip: "monkey_small.zip",
            extra_build_zip: None,
            anim_zip: "monkey_small.zip",
            clip: "idle",
            symbol_override: None,
            preferred_facing: 0x05,
            scale: 0.95,
            light: None,
        },
        "crow" => spec!("crow", "crow_build.zip", "crow.zip", "idle", 0.72),
        "robin" => spec!("robin", "robin_build.zip", "crow.zip", "idle", 0.72),
        "robin_winter" => spec!("robin_winter", "robin_winter_build.zip", "crow.zip", "idle", 0.72),
        _ => return None,
    })
}

/// Maps an ECS state to a conventional Klei animation clip name.
/// `select_best_clip` checks the base clip and available bank for asset-specific fallbacks.
pub fn clip_name_for_state(base_clip: &str, state_name: &str) -> &'static str {
    let state = state_name.trim().to_ascii_lowercase();
    match state.as_str() {
        "idle" => {
            if base_clip == "idle" || base_clip == "full" || base_clip == "closed" {
                "idle"
            } else {
                "idle_loop"
            }
        }
        "run" => {
            if base_clip == "run" { "run" } else { "run_loop" }
        }
        "attack" => "atk",
        "chop" => "chop",
        "mine" => "mine",
        "pick" => "pick",
        "cook" => "cooking_loop",
        "sleep" => "sleep_loop",
        "hit" => "hit",
        "death" => "death",
        _ => "idle",
    }
}

/// Selects the mapped clip when present, then the prefab's base clip, known state aliases,
/// and finally the first available clip so sparse banks remain safe to render.
pub fn select_best_clip(available_clips: &[String], base_clip: &str, state_name: &str) -> Option<String> {
    if available_clips.is_empty() {
        return None;
    }

    let state = state_name.trim().to_ascii_lowercase();
    let mut candidates = vec![clip_name_for_state(base_clip, &state), base_clip];
    let aliases: &[&str] = match state.as_str() {
        "idle" => &["idle_loop", "idle", "idle_custom", "idle_loop_01"],
        "run" => &["run_loop", "run", "walk_loop"],
        "attack" => &["atk", "attack", "attack_loop", "attack_pst"],
        "chop" => &["chop_loop", "chop"],
        "mine" => &["mine", "mine_loop"],
        "pick" => &["pick", "pick_loop"],
        "cook" => &["cooking_loop", "research", "use", "proximity_loop"],
        "sleep" => &["sleep_loop", "sleep", "enter"],
        "hit" => &["hit", "hit_loop"],
        "death" => &["death", "death_loop"],
        _ => &[],
    };
    candidates.extend_from_slice(aliases);

    for candidate in &candidates {
        if let Some(clip) = available_clips.iter().find(|clip| clip.as_str() == *candidate) {
            return Some(clip.clone());
        }
    }
    for candidate in &candidates {
        if let Some(clip) = available_clips.iter().find(|clip| clip.eq_ignore_ascii_case(candidate)) {
            return Some(clip.clone());
        }
    }
    available_clips.first().cloned()
}

#[derive(Clone, Copy, Debug)]
struct TileTextureSpec {
    tile: &'static str,
    diffuse: &'static str,
    noise: &'static str,
}

/// Ground image and noise names resolved by `GroundImage` / `GroundNoise` in vanilla
/// `scripts/tilemanager.lua`, paired with tile IDs in `scripts/tiledefs.lua`.
const TILE_TEXTURE_SPECS: &[TileTextureSpec] = &[
    TileTextureSpec { tile: "GRASS", diffuse: "grass", noise: "Ground_noise" },
    TileTextureSpec { tile: "FOREST", diffuse: "forest", noise: "Ground_noise" },
    TileTextureSpec { tile: "SAVANNA", diffuse: "yellowgrass", noise: "Ground_noise_grass_detail" },
    TileTextureSpec { tile: "MARSH", diffuse: "marsh", noise: "Ground_noise_marsh" },
    TileTextureSpec { tile: "ROCKY", diffuse: "rocky", noise: "noise_rocky" },
    TileTextureSpec { tile: "DIRT", diffuse: "dirt", noise: "Ground_noise_dirt" },
    TileTextureSpec { tile: "DESERT_DIRT", diffuse: "desert_dirt", noise: "Ground_noise_dirt" },
    TileTextureSpec { tile: "DECIDUOUS", diffuse: "deciduous", noise: "Ground_noise_deciduous" },
    TileTextureSpec { tile: "ROAD", diffuse: "cobblestone", noise: "images/square.tex" },
    TileTextureSpec { tile: "WOODFLOOR", diffuse: "blocky", noise: "noise_woodfloor" },
    TileTextureSpec { tile: "CARPET", diffuse: "carpet", noise: "noise_carpet" },
    TileTextureSpec { tile: "CARPET2", diffuse: "carpet", noise: "noise_carpet2" },
    TileTextureSpec { tile: "CHECKER", diffuse: "blocky", noise: "noise_checker" },
    TileTextureSpec { tile: "MUD", diffuse: "cave", noise: "noise_mud" },
    TileTextureSpec { tile: "FUNGUS", diffuse: "cave", noise: "noise_fungus" },
    TileTextureSpec { tile: "FUNGUSRED", diffuse: "cave", noise: "noise_fungus_red" },
    TileTextureSpec { tile: "FUNGUSGREEN", diffuse: "cave", noise: "noise_fungus_green" },
    TileTextureSpec { tile: "FUNGUSMOON", diffuse: "cave", noise: "Ground_noise_moon_fungus" },
    TileTextureSpec { tile: "SINKHOLE", diffuse: "cave", noise: "noise_sinkhole" },
    TileTextureSpec { tile: "UNDERROCK", diffuse: "cave", noise: "noise_rock" },
    TileTextureSpec { tile: "CAVE", diffuse: "cave", noise: "noise_cave" },
    TileTextureSpec { tile: "SCALE", diffuse: "cave", noise: "Ground_noise_dragonfly" },
    TileTextureSpec { tile: "PEBBLEBEACH", diffuse: "rocky", noise: "noise_pebblebeach" },
    TileTextureSpec { tile: "METEOR", diffuse: "meteor", noise: "noise_meteor" },
    TileTextureSpec { tile: "SHELLBEACH", diffuse: "cave", noise: "ground_noise_shellbeach" },
    TileTextureSpec { tile: "ARCHIVE", diffuse: "blocky", noise: "Ground_noise_archive" },
    TileTextureSpec { tile: "MONKEY_GROUND", diffuse: "cave", noise: "ground_noise_monkeyisland" },
    TileTextureSpec { tile: "MONKEY_DOCK", diffuse: "cave", noise: "ground_noise_dock" },
    TileTextureSpec { tile: "FARMING_SOIL", diffuse: "farmsoil", noise: "quagmire_soil_noise" },
    TileTextureSpec { tile: "OCEAN_COASTAL_SHORE", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_BRINEPOOL_SHORE", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_COASTAL", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_WATERLOG", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_BRINEPOOL", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_SWELL", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_ROUGH", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "OCEAN_HAZARDOUS", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "ICE_FLOE", diffuse: "ocean_ice", noise: "noise_oceanice" },
    TileTextureSpec { tile: "WEB", diffuse: "web", noise: "web_noise" },
    TileTextureSpec { tile: "BRICK", diffuse: "cave", noise: "noise_ruinsbrickglow" },
    TileTextureSpec { tile: "BRICK_GLOW", diffuse: "cave", noise: "noise_ruinsbrick" },
    TileTextureSpec { tile: "TILES", diffuse: "cave", noise: "noise_ruinstileglow" },
    TileTextureSpec { tile: "TILES_GLOW", diffuse: "cave", noise: "noise_ruinstile" },
    TileTextureSpec { tile: "TRIM", diffuse: "cave", noise: "noise_ruinstrimglow" },
    TileTextureSpec { tile: "TRIM_GLOW", diffuse: "cave", noise: "noise_ruinstrim" },
    TileTextureSpec { tile: "MOSAIC_GREY", diffuse: "blocky", noise: "noise_mosaictiles_grey" },
    TileTextureSpec { tile: "MOSAIC_RED", diffuse: "blocky", noise: "noise_mosaictiles_red" },
    TileTextureSpec { tile: "MOSAIC_BLUE", diffuse: "blocky", noise: "noise_mosaictiles_blue" },
    TileTextureSpec { tile: "QUAGMIRE_GATEWAY", diffuse: "grass3", noise: "quagmire_gateway_noise" },
    TileTextureSpec { tile: "QUAGMIRE_CITYSTONE", diffuse: "cave", noise: "quagmire_citystone_noise" },
    TileTextureSpec { tile: "QUAGMIRE_PARKFIELD", diffuse: "deciduous", noise: "quagmire_parkfield_noise" },
    TileTextureSpec { tile: "QUAGMIRE_PARKSTONE", diffuse: "cave", noise: "quagmire_parkstone_noise" },
    TileTextureSpec { tile: "QUAGMIRE_PEATFOREST", diffuse: "grass2", noise: "quagmire_peatforest_noise" },
    TileTextureSpec { tile: "QUAGMIRE_SOIL", diffuse: "carpet", noise: "quagmire_soil_noise" },
    TileTextureSpec { tile: "COTL_BRICK", diffuse: "blocky", noise: "ground_noise_cotl_brick" },
    TileTextureSpec { tile: "COTL_GOLD", diffuse: "blocky", noise: "ground_noise_cotl_gold" },
    TileTextureSpec { tile: "VENT_FLOORING", diffuse: "cave", noise: "ground_noise_fumarole" },
    TileTextureSpec { tile: "VAULT", diffuse: "blocky", noise: "Ground_noise_vault" },
    TileTextureSpec { tile: "VAULT_CLEAN", diffuse: "blocky", noise: "Ground_noise_vault_clean" },
    TileTextureSpec { tile: "ROPE_BRIDGE", diffuse: "blocky", noise: "noise_woodfloor" },
    TileTextureSpec { tile: "WAGSTAFF_FLOOR", diffuse: "blocky", noise: "ground_noise_wagstaff_floor" },
    TileTextureSpec { tile: "LAVAARENA_TRIM", diffuse: "lavaarena_trim_ms", noise: "lavaarena_trim_noise" },
    TileTextureSpec { tile: "LAVAARENA_FLOOR", diffuse: "lavaarena_floor_ms", noise: "lavaarena_floor_noise" },
    TileTextureSpec { tile: "LUNAR_RIFT", diffuse: "meteor", noise: "ground_noise_lunarrift" },
    TileTextureSpec { tile: "IMPASSABLE", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "INVALID", diffuse: "cave", noise: "ocean_noise" },
    TileTextureSpec { tile: "GROUND_NOISE", diffuse: "grass", noise: "Ground_noise" },
    TileTextureSpec { tile: "DIRT_NOISE", diffuse: "dirt", noise: "Ground_noise_dirt" },
    TileTextureSpec { tile: "FUNGUS_NOISE", diffuse: "cave", noise: "noise_fungus" },
    TileTextureSpec { tile: "FUNGUSMOON_NOISE", diffuse: "cave", noise: "Ground_noise_moon_fungus" },
    TileTextureSpec { tile: "METEORMINE_NOISE", diffuse: "meteor", noise: "noise_meteor" },
    TileTextureSpec { tile: "METEORCOAST_NOISE", diffuse: "meteor", noise: "noise_meteor" },
    TileTextureSpec { tile: "CAVE_NOISE", diffuse: "cave", noise: "noise_cave" },
    TileTextureSpec { tile: "WALL_ROCKY", diffuse: "rocky", noise: "noise_rocky" },
    TileTextureSpec { tile: "WALL_MUD", diffuse: "cave", noise: "noise_mud" },
    TileTextureSpec { tile: "WALL_MARSH", diffuse: "marsh", noise: "Ground_noise_marsh" },
    TileTextureSpec { tile: "WALL_SINKHOLE", diffuse: "cave", noise: "noise_sinkhole" },
];

#[derive(Clone, Debug, Default)]
pub struct GroundTextures {
    pub diffuse: Vec<TextureUpload>,
    pub noise: Vec<TextureUpload>,
}

pub fn tile_texture_assets(name: &str) -> (&'static str, &'static str) {
    if name.to_ascii_uppercase().starts_with("OCEAN_") {
        return ("cave", "ocean_noise");
    }
    if name.eq_ignore_ascii_case("MOON_FUNGUS") {
        return ("cave", "Ground_noise_moon_fungus");
    }
    TILE_TEXTURE_SPECS
        .iter()
        .find(|spec| spec.tile.eq_ignore_ascii_case(name))
        .map(|spec| (spec.diffuse, spec.noise))
        .unwrap_or(("grass", "Ground_noise"))
}

pub fn tile_texture_layer(name: &str) -> u32 {
    if name.to_ascii_uppercase().starts_with("OCEAN_") {
        return TILE_TEXTURE_SPECS.iter().position(|spec| spec.tile == "OCEAN_COASTAL").unwrap_or(0) as u32;
    }
    if name.eq_ignore_ascii_case("MOON_FUNGUS") {
        return TILE_TEXTURE_SPECS.iter().position(|spec| spec.tile == "FUNGUSMOON").unwrap_or(0) as u32;
    }
    TILE_TEXTURE_SPECS
        .iter()
        .position(|spec| spec.tile.eq_ignore_ascii_case(name))
        .unwrap_or(0) as u32
}

pub fn tile_visual(name: &str) -> ([f32; 4], u32) {
    let n = name.to_ascii_uppercase();
    let (rgb, land) = match n.as_str() {
        "GRASS" => ([0.424, 0.549, 0.259], true),
        "FOREST" => ([0.286, 0.396, 0.204], true),
        "SAVANNA" => ([0.725, 0.588, 0.282], true),
        "DECIDUOUS" => ([0.651, 0.408, 0.220], true),
        "MARSH" => ([0.333, 0.329, 0.392], true),
        "ROCKY" => ([0.510, 0.502, 0.471], true),
        "DIRT" | "DESERT_DIRT" => ([0.588, 0.439, 0.290], true),
        "DIRT_NOISE" => ([0.588, 0.439, 0.290], true),
        "ROAD" => ([0.745, 0.648, 0.468], true),
        "FARMING_SOIL" => ([0.345, 0.235, 0.145], true),
        "METEOR" => ([0.388, 0.365, 0.361], true),
        "PEBBLEBEACH" | "SHELLBEACH" => ([0.690, 0.580, 0.424], true),
        "MONKEY_GROUND" => ([0.365, 0.333, 0.251], true),
        "MONKEY_DOCK" => ([0.388, 0.333, 0.255], true),
        "MOON_FUNGUS" | "FUNGUSMOON" | "FUNGUSMOON_NOISE" => ([0.439, 0.482, 0.420], true),
        "WOODFLOOR" => ([0.565, 0.369, 0.220], true),
        "CARPET" | "CARPET2" => ([0.533, 0.286, 0.259], true),
        "CHECKER" => ([0.447, 0.431, 0.380], true),
        "CAVE" => ([0.345, 0.315, 0.285], true),
        "CAVE_NOISE" => ([0.345, 0.315, 0.285], true),
        "FUNGUS" | "FUNGUS_NOISE" => ([0.310, 0.415, 0.425], true),
        "FUNGUSRED" => ([0.465, 0.255, 0.245], true),
        "FUNGUSGREEN" => ([0.275, 0.445, 0.275], true),
        "MUD" => ([0.365, 0.295, 0.230], true),
        "UNDERROCK" => ([0.275, 0.265, 0.280], true),
        "WALL_ROCKY" => ([0.510, 0.502, 0.471], true),
        "WALL_MUD" => ([0.365, 0.295, 0.230], true),
        "WALL_MARSH" => ([0.333, 0.329, 0.392], true),
        "WALL_SINKHOLE" => ([0.305, 0.365, 0.265], true),
        "METEORMINE_NOISE" | "METEORCOAST_NOISE" => ([0.388, 0.365, 0.361], true),
        "SINKHOLE" => ([0.305, 0.365, 0.265], true),
        "IMPASSABLE" | "INVALID" => ([0.110, 0.125, 0.155], false),
        "OCEAN_COASTAL_SHORE" => ([0.205, 0.515, 0.595], false),
        "OCEAN_COASTAL" | "OCEAN_WATERLOG" => ([0.135, 0.415, 0.505], false),
        "OCEAN_SWELL" => ([0.068, 0.265, 0.360], false),
        "OCEAN_ROUGH" => ([0.048, 0.185, 0.280], false),
        "OCEAN_HAZARDOUS" => ([0.032, 0.098, 0.165], false),
        "OCEAN_BRINEPOOL" | "OCEAN_BRINEPOOL_SHORE" => ([0.122, 0.365, 0.365], false),
        _ if n.starts_with("OCEAN_") => ([0.075, 0.255, 0.355], false),
        _ if n.contains("BRICK") || n.contains("TILES") || n.contains("FLOOR") => ([0.48, 0.42, 0.34], true),
        _ => ([0.424, 0.549, 0.259], true),
    };
    ([rgb[0], rgb[1], rgb[2], if land { 1.0 } else { 0.0 }], tile_texture_layer(&n))
}

pub fn load_ground_textures(vfs: &VirtualFs) -> GroundTextures {
    let mut tex_cache = HashMap::<String, ktex::DecodedImage>::new();
    let mut load_opaque_surface = |idx: usize, noise: &str| -> ktex::DecodedImage {
        let path = if noise.contains('/') {
            noise.to_string()
        } else {
            format!("levels/textures/{noise}.tex")
        };
        tex_cache
            .entry(path.clone())
            .or_insert_with(|| {
                load_ground_image(vfs, &path)
                    .filter(|img| is_mostly_opaque(img))
                    .or_else(|| {
                        load_ground_image(vfs, "levels/textures/Ground_noise.tex")
                            .filter(|img| is_mostly_opaque(img))
                    })
                    .unwrap_or_else(|| noise_image(idx as u32))
            })
            .clone()
    };
    let mut diffuse = Vec::with_capacity(TILE_TEXTURE_SPECS.len());
    let mut noise = Vec::with_capacity(TILE_TEXTURE_SPECS.len());
    for (idx, spec) in TILE_TEXTURE_SPECS.iter().enumerate() {
        // Use the opaque full-surface vanilla KTEX under `levels/textures/*` instead of
        // `levels/tiles/*.tex`, which are marching-squares edge-cutout masks (30-64% opaque).
        let image = load_opaque_surface(idx, spec.noise);
        let surface_label = if spec.noise.contains('/') {
            spec.noise.to_string()
        } else {
            format!("levels/textures/{}.tex", spec.noise)
        };
        diffuse.push(TextureUpload {
            id: idx as u32,
            label: format!("terrain_diffuse:{}:{}", spec.tile, surface_label),
            width: image.width,
            height: image.height,
            rgba: image.rgba.clone(),
        });
        noise.push(TextureUpload {
            id: idx as u32,
            label: format!("terrain_noise:{}:{}", spec.tile, surface_label),
            width: image.width,
            height: image.height,
            rgba: image.rgba,
        });
    }
    GroundTextures { diffuse, noise }
}

fn is_mostly_opaque(image: &ktex::DecodedImage) -> bool {
    let total = image.rgba.len() / 4;
    if total == 0 {
        return false;
    }
    let opaque = image.rgba.chunks_exact(4).filter(|p| p[3] >= 250).count();
    opaque * 100 >= total * 98
}

pub fn fallback_ground_textures() -> GroundTextures {
    let diffuse = TILE_TEXTURE_SPECS
        .iter()
        .enumerate()
        .map(|(idx, spec)| {
            let image = noise_image(idx as u32);
            TextureUpload {
                id: idx as u32,
                label: format!("fallback_diffuse:{}", spec.tile),
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            }
        })
        .collect();
    let noise = TILE_TEXTURE_SPECS
        .iter()
        .enumerate()
        .map(|(idx, spec)| {
            let image = noise_image(idx as u32 + 97);
            TextureUpload {
                id: idx as u32,
                label: format!("fallback_noise:{}", spec.tile),
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            }
        })
        .collect();
    GroundTextures { diffuse, noise }
}

fn load_ground_image(vfs: &VirtualFs, path: &str) -> Option<ktex::DecodedImage> {
    let bytes = vfs.read_file(path).ok()?;
    Some(ktex::decode_mip0(&bytes, true).ok()?.0)
}

fn noise_image(seed: u32) -> ktex::DecodedImage {
    let (width, height) = (64u32, 64u32);
    let rgba = (0..width * height)
        .flat_map(|i| {
            let x = i % width;
            let y = i / width;
            let v = (((x * 17 + y * 31 + seed * 43) ^ (x * y + seed * 7)) & 31) as u8 + 112;
            [v, v, v, 255]
        })
        .collect();
    ktex::DecodedImage { width, height, rgba }
}

#[derive(Debug, Clone)]
pub struct CachedPrefabAnim {
    pub spec: PrefabSpec,
    pub fps: f32,
    pub atlas_texture_ids: Vec<u32>,
    pub frames: Vec<Vec<EvaluatedVertex>>,
    pub max_height_px: f32,
    pub half_width_px: f32,
}

pub struct SpriteLibrary {
    vfs: Option<Arc<VirtualFs>>,
    zips: HashMap<String, Option<LoadedAnimZip>>,
    cached: HashMap<String, Option<CachedPrefabAnim>>,
    build_texture_ids: HashMap<(String, usize), u32>,
    pending_uploads: Vec<TextureUpload>,
    next_tex_id: u32,
}

impl SpriteLibrary {
    pub fn new(vfs: Arc<VirtualFs>) -> Self {
        Self {
            vfs: Some(vfs),
            zips: HashMap::new(),
            cached: HashMap::new(),
            build_texture_ids: HashMap::new(),
            pending_uploads: Vec::new(),
            next_tex_id: 10,
        }
    }

    pub fn fallback() -> Self {
        Self {
            vfs: None,
            zips: HashMap::new(),
            cached: HashMap::new(),
            build_texture_ids: HashMap::new(),
            pending_uploads: Vec::new(),
            next_tex_id: 10,
        }
    }

    fn load_zip_cached(&mut self, name: &str) -> Option<&LoadedAnimZip> {
        if !self.zips.contains_key(name) {
            let loaded = self
                .vfs
                .as_ref()?
                .read_anim_zip(name)
                .ok()
                .and_then(|bytes| anim::load_anim_zip(&bytes).ok());
            self.zips.insert(name.to_string(), loaded);
        }
        self.zips.get(name).and_then(Option::as_ref)
    }

    pub fn get_or_load(&mut self, prefab_key: &str) -> Option<&CachedPrefabAnim> {
        let spec = prefab_spec(prefab_key)?;
        if !self.cached.contains_key(spec.key) {
            let built = self.build_cached_entry(spec).or_else(|| Some(fallback_cached_entry(spec)));
            self.cached.insert(spec.key.to_string(), built);
        }
        self.cached.get(spec.key).and_then(Option::as_ref)
    }

    /// Resolves a state-driven BILD/ANIM clip (`idle`, `run`, `chop`, `attack`, `cook`, `sleep`)
    /// for `prefab_key`, caching evaluated clips per `(prefab, state)` while sharing build textures.
    /// Falls back cleanly to the base idle clip or placeholder quad if Steam DST assets are absent.
    pub fn get_or_load_for_state(
        &mut self,
        prefab_key: &str,
        state_name: &str,
    ) -> Option<&CachedPrefabAnim> {
        let state = state_name.trim();
        if state.is_empty() || state.eq_ignore_ascii_case("idle") {
            return self.get_or_load(prefab_key);
        }
        let base_spec = prefab_spec(prefab_key)?;
        let cache_key = format!("{}::{}", base_spec.key, state.to_ascii_lowercase());
        if !self.cached.contains_key(&cache_key) {
            let mut state_spec = base_spec;
            let is_playable_char = matches!(
                base_spec.key,
                "wilson" | "willow" | "wolfgang" | "wendy" | "wx78" | "wickerbottom"
            );
            let mut matched_override = false;
            if is_playable_char {
                match state.to_ascii_lowercase().as_str() {
                    "run" => {
                        state_spec.anim_zip = "player_basic.zip";
                        state_spec.clip = "run_loop";
                        state_spec.preferred_facing = 0x05;
                        matched_override = true;
                    }
                    "chop" => {
                        state_spec.anim_zip = "player_actions_axe.zip";
                        state_spec.clip = "chop_loop";
                        state_spec.preferred_facing = 0x05;
                        matched_override = true;
                    }
                    "attack" => {
                        state_spec.anim_zip = "player_attacks.zip";
                        state_spec.clip = "atk";
                        state_spec.preferred_facing = 0x05;
                        matched_override = true;
                    }
                    "sleep" => {
                        state_spec.anim_zip = "player_actions.zip";
                        state_spec.clip = "sleep";
                        state_spec.preferred_facing = 0xFF;
                        matched_override = true;
                    }
                    "cook" => {
                        state_spec.anim_zip = "player_actions.zip";
                        state_spec.clip = "research";
                        state_spec.preferred_facing = 0xFF;
                        matched_override = true;
                    }
                    _ => {}
                }
            }
            let built = if matched_override {
                self.build_cached_entry(state_spec)
                    .or_else(|| self.build_cached_entry(base_spec))
                    .or_else(|| Some(fallback_cached_entry(base_spec)))
            } else {
                self.build_cached_entry_for_state(base_spec, state)
                    .or_else(|| self.build_cached_entry(base_spec))
                    .or_else(|| Some(fallback_cached_entry(base_spec)))
            };
            self.cached.insert(cache_key.clone(), built);
        }
        self.cached.get(&cache_key).and_then(Option::as_ref)
    }

    fn build_cached_entry_for_state(
        &mut self,
        spec: PrefabSpec,
        state_name: &str,
    ) -> Option<CachedPrefabAnim> {
        let anim_zip = self.load_zip_cached(spec.anim_zip)?.clone();
        let bank = anim_zip.bank.as_ref()?;
        let available: Vec<String> = bank.clips.iter().map(|c| c.name.clone()).collect();
        let chosen = select_best_clip(&available, spec.clip, state_name)?;
        if chosen == spec.clip {
            return self.build_cached_entry(spec);
        }
        let build_zip = self.load_zip_cached(spec.build_zip)?.clone();
        let build = build_zip.build.clone()?;
        let clip = anim::find_clip(bank, &chosen, spec.preferred_facing)?;
        if clip.frames.is_empty() {
            return None;
        }
        let atlas_count = build.atlases.len().max(build_zip.textures.len()).max(1);
        let mut atlas_texture_ids = Vec::with_capacity(atlas_count);
        for atlas_idx in 0..atlas_count {
            let key = (spec.build_zip.to_string(), atlas_idx);
            let tex_id = if let Some(&existing) = self.build_texture_ids.get(&key) {
                existing
            } else {
                let id = self.next_tex_id;
                self.next_tex_id += 1;
                self.build_texture_ids.insert(key, id);
                let img = build_zip
                    .textures
                    .get(atlas_idx)
                    .or_else(|| anim_zip.textures.get(atlas_idx))
                    .cloned()
                    .unwrap_or_else(|| noise_image(id));
                self.pending_uploads.push(TextureUpload {
                    id,
                    label: format!("{}#atlas{}", spec.build_zip, atlas_idx),
                    width: img.width,
                    height: img.height,
                    rgba: img.rgba,
                });
                id
            };
            atlas_texture_ids.push(tex_id);
        }
        let symbol_overrides: Vec<(u32, String)> = spec
            .symbol_override
            .map(|(from, to)| vec![(anim::klei_hash(from), to.to_string())])
            .unwrap_or_default();
        let mut frames = Vec::with_capacity(clip.frames.len());
        let mut max_h = 80.0f32;
        let mut max_w = 40.0f32;
        for fidx in 0..clip.frames.len() {
            let verts = anim::evaluate_frame(clip, fidx, &build, &symbol_overrides);
            if fidx == 0 {
                for v in &verts {
                    if v.y > max_h {
                        max_h = v.y;
                    }
                    if v.x.abs() > max_w {
                        max_w = v.x.abs();
                    }
                }
            }
            frames.push(verts);
        }
        if frames.iter().all(|f| f.is_empty()) {
            return None;
        }
        Some(CachedPrefabAnim {
            spec,
            fps: if clip.fps > 1.0 { clip.fps } else { 30.0 },
            atlas_texture_ids,
            frames,
            max_height_px: max_h.clamp(40.0, 900.0),
            half_width_px: max_w.clamp(25.0, 450.0),
        })
    }

    fn build_cached_entry(&mut self, spec: PrefabSpec) -> Option<CachedPrefabAnim> {
        let build_zip = self.load_zip_cached(spec.build_zip)?.clone();
        let mut build = build_zip.build.clone()?;
        let anim_zip = if spec.anim_zip == spec.build_zip {
            build_zip.clone()
        } else {
            self.load_zip_cached(spec.anim_zip)?.clone()
        };
        let bank = anim_zip.bank.as_ref()?;
        let clip = anim::find_clip(bank, spec.clip, spec.preferred_facing)
            .or_else(|| bank.clips.iter().find(|c| !c.frames.is_empty()))?;
        if clip.frames.is_empty() {
            return None;
        }

        // CRITICAL: Atlas textures come from `build_zip` (e.g. wilson.zip), NOT `anim_zip` (player_idles.zip)!
        let atlas_count = build.atlases.len().max(build_zip.textures.len()).max(1);
        let mut atlas_texture_ids = Vec::with_capacity(atlas_count);
        for atlas_idx in 0..atlas_count {
            let key = (spec.build_zip.to_string(), atlas_idx);
            let tex_id = if let Some(&existing) = self.build_texture_ids.get(&key) {
                existing
            } else {
                let id = self.next_tex_id;
                self.next_tex_id += 1;
                self.build_texture_ids.insert(key, id);
                let img = build_zip
                    .textures
                    .get(atlas_idx)
                    .or_else(|| anim_zip.textures.get(atlas_idx))
                    .cloned()
                    .unwrap_or_else(|| noise_image(id));
                self.pending_uploads.push(TextureUpload {
                    id,
                    label: format!("{}#atlas{}", spec.build_zip, atlas_idx),
                    width: img.width,
                    height: img.height,
                    rgba: img.rgba,
                });
                id
            };
            atlas_texture_ids.push(tex_id);
        }

        // Optional secondary symbol donor build (e.g. tree_leaf_green_build.zip for deciduoustree canopy)
        if let Some(extra_name) = spec.extra_build_zip {
            if let Some(extra_zip) = self.load_zip_cached(extra_name).cloned() {
                if let Some(extra_build) = extra_zip.build {
                    let base_atlas_offset = atlas_texture_ids.len();
                    let extra_atlases = extra_build.atlases.len().max(extra_zip.textures.len()).max(1);
                    for aidx in 0..extra_atlases {
                        let key = (extra_name.to_string(), aidx);
                        let tex_id = if let Some(&existing) = self.build_texture_ids.get(&key) {
                            existing
                        } else {
                            let id = self.next_tex_id;
                            self.next_tex_id += 1;
                            self.build_texture_ids.insert(key, id);
                            let img = extra_zip.textures.get(aidx).cloned().unwrap_or_else(|| noise_image(id));
                            self.pending_uploads.push(TextureUpload {
                                id,
                                label: format!("{}#atlas{}", extra_name, aidx),
                                width: img.width,
                                height: img.height,
                                rgba: img.rgba,
                            });
                            id
                        };
                        atlas_texture_ids.push(tex_id);
                    }
                    let vb_offset = build.vertices.len() as u32;
                    for mut v in extra_build.vertices {
                        v.w += base_atlas_offset as f32;
                        build.vertices.push(v);
                    }
                    for mut sym in extra_build.symbols {
                        for f in &mut sym.frames {
                            f.vb_start += vb_offset;
                        }
                        if !build.symbols.iter().any(|s| s.hash == sym.hash) {
                            build.symbols.push(sym);
                        }
                    }
                }
            }
        }

        let symbol_overrides: Vec<(u32, String)> = spec
            .symbol_override
            .map(|(from, to)| vec![(anim::klei_hash(from), to.to_string())])
            .unwrap_or_default();

        let mut frames = Vec::with_capacity(clip.frames.len());
        let mut max_h = 80.0f32;
        let mut max_w = 40.0f32;
        for fidx in 0..clip.frames.len() {
            let verts = anim::evaluate_frame(clip, fidx, &build, &symbol_overrides);
            if fidx == 0 {
                for v in &verts {
                    if v.y > max_h {
                        max_h = v.y;
                    }
                    if v.x.abs() > max_w {
                        max_w = v.x.abs();
                    }
                }
            }
            frames.push(verts);
        }

        if frames.iter().all(|f| f.is_empty()) {
            return None;
        }

        Some(CachedPrefabAnim {
            spec,
            fps: if clip.fps > 1.0 { clip.fps } else { 30.0 },
            atlas_texture_ids,
            frames,
            max_height_px: max_h.clamp(40.0, 900.0),
            half_width_px: max_w.clamp(25.0, 450.0),
        })
    }

    pub fn drain_pending_textures(&mut self) -> Vec<TextureUpload> {
        std::mem::take(&mut self.pending_uploads)
    }
}

fn fallback_cached_entry(spec: PrefabSpec) -> CachedPrefabAnim {
    let (half_width, height) = match spec.key {
        "wilson" | "willow" | "wolfgang" | "wendy" | "wx78" | "wickerbottom" => (48.0, 118.0),
        "ghost_player" | "abigail" => (46.0, 124.0),
        "researchlab" | "researchlab2" | "researchlab4" => (68.0, 146.0),
        "tent" => (82.0, 110.0),
        "deerclops" | "bearger" => (128.0, 290.0),
        "hound" | "firehound" | "icehound" => (56.0, 74.0),
        "resurrectionstone" => (64.0, 112.0),
        "cave_entrance" | "cave_exit" => (78.0, 118.0),
        "flower_cave" => (46.0, 96.0),
        "batcave" => (86.0, 140.0),
        "cavein_boulder" => (62.0, 88.0),
        "bat" => (50.0, 72.0),
        "worm" => (68.0, 92.0),
        "monkey" => (48.0, 86.0),
        "lantern" => (34.0, 56.0),
        "quake_falling_debris" => (44.0, 52.0),
        "evergreen" => (88.0, 210.0),
        "sapling" | "grass" | "berrybush" => (52.0, 76.0),
        "campfire" | "firepit" => (56.0, 50.0),
        _ => (38.0, 36.0),
    };
    let vertices = vec![
        EvaluatedVertex { x: -half_width, y: 0.0, u: 0.0, v: 1.0, atlas_index: 0 },
        EvaluatedVertex { x: half_width, y: 0.0, u: 1.0, v: 1.0, atlas_index: 0 },
        EvaluatedVertex { x: half_width, y: height, u: 1.0, v: 0.0, atlas_index: 0 },
        EvaluatedVertex { x: -half_width, y: 0.0, u: 0.0, v: 1.0, atlas_index: 0 },
        EvaluatedVertex { x: half_width, y: height, u: 1.0, v: 0.0, atlas_index: 0 },
        EvaluatedVertex { x: -half_width, y: height, u: 0.0, v: 0.0, atlas_index: 0 },
    ];
    CachedPrefabAnim {
        spec,
        fps: 1.0,
        atlas_texture_ids: vec![u32::MAX],
        frames: vec![vertices],
        max_height_px: height,
        half_width_px: half_width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_vfs::DstInstallation;

    const V06_TO_V10_KEYS: &[&str] = &[
        // v0.6
        "armorwood",
        "logsuit",
        "armorgrass",
        "spidergland",
        "silk",
        "berries_cooked",
        "cookedmonstermeat",
        "meaty_stew",
        "bonestew",
        "ratatouille",
        "fistful_of_jam",
        "jammypreserves",
        "monsterlasagna",
        "wetgoop",
        "cookpot",
        "researchlab",
        "firepit",
        "rock1",
        "rock2",
        "charcoal",
        // v0.7
        "winterhat",
        "beefalohat",
        "umbrella",
        "heatrock",
        "backpack",
        "treasurechest",
        "slow_farmplot",
        "farm_plot",
        "fast_farmplot",
        "carrot",
        "corn",
        "dragonfruit",
        // v0.8
        "bearger",
        "firehound",
        "icehound",
        "houndstooth",
        "deerclops_eyeball",
        "bearger_fur",
        "reviver",
        "telltaleheart",
        "redgem",
        "bluegem",
        "resurrectionstone",
        "ghost_player",
        // v0.9
        "cave_entrance",
        "cave_exit",
        "flower_cave",
        "batcave",
        "cavein_boulder",
        "quake_falling_debris",
        "lantern",
        "ground_lantern",
        "minerhat",
        "lightbulb",
        "batwing",
        "guano",
        "wormlight",
        "nitre",
        "marble",
        "bat",
        "worm",
        "monkey",
        "crow",
        "robin",
        "robin_winter",
        "stalagmite",
        "mushtree_tall",
        // v1.0
        "willow",
        "wolfgang",
        "wendy",
        "wx78",
        "wickerbottom",
        "researchlab2",
        "researchlab4",
        "tent",
        "abigail",
        "lighter",
        "abigail_flower",
        "gears",
        "book_horticulture",
        "transistor",
        "tophat",
        "hambat",
        "armormarble",
        "nightsword",
        "armorsanity",
        "panflute",
        "livinglog",
        "nightmarefuel",
        "papyrus",
        "cutreeds",
        "mandrake",
    ];

    const ALL_CATALOG_KEYS: &[&str] = &[
        // Core & v0.1-v0.5
        "wilson",
        "wilson_run",
        "evergreen",
        "evergreen_sparse",
        "deciduoustree",
        "twiggytree",
        "grass",
        "sapling",
        "berrybush",
        "berrybush2",
        "berrybush_juicy",
        "flower",
        "flower_evil",
        "rock1",
        "rock2",
        "rock_flintless",
        "rock_moon",
        "firepit",
        "campfire",
        "campfire_fire",
        "pigman",
        "pighouse",
        "beefalo",
        "cookpot",
        "icebox",
        "chester",
        "tent",
        "researchlab",
        "researchlab2",
        "multiplayer_portal",
        "multiplayer_portal_moonrock",
        "wormhole",
        "moonglass",
        "moonglass_rock",
        "moon_altar_rock_glass",
        "spiderden",
        "beehive",
        "fireflies",
        "log",
        "twigs",
        "cutgrass",
        "flint",
        "rocks",
        "goldnugget",
        "berries",
        "pinecone",
        "meat",
        "cookedmeat",
        "monstermeat",
        "meatballs",
        "spoiled_food",
        "ash",
        "charcoal",
        "rope",
        "boards",
        "cutstone",
        "axe",
        "pickaxe",
        "torch",
        "spear",
        "footballhat",
        "spider",
        "deerclops",
        "dragonfly",
        "hound",
        "tentacle",
        "rabbit",
        "rabbithole",
        // v0.6-v1.0
        "armorwood",
        "logsuit",
        "armorgrass",
        "spidergland",
        "silk",
        "berries_cooked",
        "cookedmonstermeat",
        "meaty_stew",
        "bonestew",
        "ratatouille",
        "fistful_of_jam",
        "jammypreserves",
        "monsterlasagna",
        "wetgoop",
        "winterhat",
        "beefalohat",
        "umbrella",
        "heatrock",
        "backpack",
        "treasurechest",
        "slow_farmplot",
        "farm_plot",
        "fast_farmplot",
        "carrot",
        "corn",
        "dragonfruit",
        "bearger",
        "firehound",
        "icehound",
        "houndstooth",
        "deerclops_eyeball",
        "bearger_fur",
        "reviver",
        "telltaleheart",
        "redgem",
        "bluegem",
        "resurrectionstone",
        "ghost_player",
        "cave_entrance",
        "cave_exit",
        "flower_cave",
        "batcave",
        "cavein_boulder",
        "quake_falling_debris",
        "lantern",
        "ground_lantern",
        "minerhat",
        "lightbulb",
        "batwing",
        "guano",
        "wormlight",
        "nitre",
        "marble",
        "bat",
        "worm",
        "monkey",
        "stalagmite",
        "mushtree_tall",
        "willow",
        "wolfgang",
        "wendy",
        "wx78",
        "wickerbottom",
        "researchlab4",
        "abigail",
        "lighter",
        "abigail_flower",
        "gears",
        "book_horticulture",
        "transistor",
        "tophat",
        "hambat",
        "armormarble",
        "nightsword",
        "armorsanity",
        "panflute",
        "livinglog",
        "nightmarefuel",
        "papyrus",
        "cutreeds",
        "mandrake",
    ];

    #[test]
    fn biomes_and_ocean_alpha() {
        assert_eq!(tile_visual("GRASS").0, [0.424, 0.549, 0.259, 1.0]);
        assert_eq!(tile_visual("OCEAN_HAZARDOUS").0[3], 0.0);
        assert_eq!(tile_visual("OCEAN_WATERLOG").0[3], 0.0);
        assert_eq!(tile_visual("OCEAN_ROUGH").1, tile_visual("OCEAN_COASTAL").1);
        assert_eq!(tile_texture_assets("GRASS"), ("grass", "Ground_noise"));
        assert_eq!(tile_texture_assets("ROAD"), ("cobblestone", "images/square.tex"));
        assert_eq!(tile_texture_assets("OCEAN_ROUGH"), ("cave", "ocean_noise"));
    }

    #[test]
    fn top_prefabs_have_known_mappings() {
        for k in ["wilson", "wilson_run", "evergreen", "firepit", "pigman", "beefalo", "campfire_fire", "rabbithole", "crow", "robin", "robin_winter"] {
            assert!(prefab_spec(k).is_some(), "{k}");
        }
    }

    #[test]
    fn steam_ground_assets_decode_vanilla_atlases_and_noise_layers() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("skipping Steam DST ground texture verification: local DST installation not found");
            return;
        };
        let vfs = VirtualFs::open(install).expect("open VirtualFs for terrain texture verification");
        let textures = load_ground_textures(&vfs);
        assert_eq!(textures.diffuse.len(), TILE_TEXTURE_SPECS.len());
        assert_eq!(textures.noise.len(), TILE_TEXTURE_SPECS.len());
        for tile in [
            "GRASS", "FOREST", "SAVANNA", "MARSH", "ROCKY", "DIRT", "DESERT_DIRT", "DECIDUOUS", "ROAD",
            "WOODFLOOR", "CARPET", "CARPET2", "CHECKER", "MUD", "FUNGUS", "FUNGUSRED", "FUNGUSGREEN",
            "SINKHOLE", "UNDERROCK", "CAVE", "SCALE", "PEBBLEBEACH", "METEOR", "SHELLBEACH", "ARCHIVE",
            "MONKEY_GROUND", "OCEAN_COASTAL", "OCEAN_ROUGH",
        ] {
            let (diffuse, noise) = tile_texture_assets(tile);
            let diffuse_path = if diffuse.contains('/') { diffuse.to_owned() } else { format!("levels/tiles/{diffuse}.tex") };
            let noise_path = if noise.contains('/') { noise.to_owned() } else { format!("levels/textures/{noise}.tex") };
            assert!(vfs.read_file(&diffuse_path).is_ok(), "{tile} vanilla diffuse {diffuse_path}");
            assert!(vfs.read_file(&noise_path).is_ok(), "{tile} vanilla noise {noise_path}");
        }
        for tile in ["GRASS", "FOREST", "SAVANNA", "MARSH", "ROAD", "WOODFLOOR", "CAVE", "FUNGUSRED", "OCEAN_ROUGH"] {
            let layer = tile_texture_layer(tile) as usize;
            let d = &textures.diffuse[layer];
            let n = &textures.noise[layer];
            assert!(d.width > 0 && d.height > 0, "{tile} diffuse");
            assert!(n.width > 0 && n.height > 0, "{tile} noise");
            let stats = |rgba: &[u8]| -> (f32, f32, f32, f32, f32) {
                let px = (rgba.len() / 4).max(1) as f32;
                let (mut r, mut g, mut b, mut oq) = (0.0f32, 0.0f32, 0.0f32, 0usize);
                for p in rgba.chunks_exact(4) {
                    r += p[0] as f32 / 255.0;
                    g += p[1] as f32 / 255.0;
                    b += p[2] as f32 / 255.0;
                    if p[3] >= 250 { oq += 1; }
                }
                let (mr, mg, mb) = (r / px, g / px, b / px);
                let luma = 0.299 * mr + 0.587 * mg + 0.114 * mb;
                (oq as f32 / px, mr, mg, mb, luma)
            };
            let (doq, dr, dg, db, dl) = stats(&d.rgba);
            let (noq, nr, ng, nb, nl) = stats(&n.rgba);
            eprintln!(
                "DST_TERRAIN {tile}: diff={} {}x{} oq={:.3} rgb=({:.2},{:.2},{:.2}) luma={:.2} | noise={} {}x{} oq={:.3} rgb=({:.2},{:.2},{:.2}) luma={:.2}",
                d.label, d.width, d.height, doq, dr, dg, db, dl,
                n.label, n.width, n.height, noq, nr, ng, nb, nl
            );
            assert!(
                doq >= 0.98,
                "{tile} diffuse must be >=98% opaque (got {:.1}%)",
                doq * 100.0
            );
            assert!(
                dl > 0.12,
                "{tile} diffuse average luma must be > 0.12 (got {:.3})",
                dl
            );
            assert!(n.rgba.chunks_exact(4).any(|p| p[0] != p[1] || p[1] != p[2] || p[0] != 0), "{tile} noise pixels");
        }
        assert!(
            textures.diffuse[tile_texture_layer("GRASS") as usize].width >= 256,
            "GRASS diffuse should use opaque full-surface Ground_noise.tex"
        );
        for path in ["levels/tiles/grass.tex", "levels/textures/Ground_noise.tex"] {
            let bytes = vfs.read_file(path).unwrap_or_else(|err| panic!("missing vanilla KTEX {path}: {err}"));
            let (image, header) = ktex::decode_mip0(&bytes, true).expect("decode vanilla terrain KTEX");
            let nontransparent = image.rgba.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
            eprintln!("DST_KTEX {path}: {}x{} {:?}, nontransparent={}/{}", image.width, image.height, header.pixel_format, nontransparent, image.width * image.height);
        }
        assert!(vfs.read_file("levels/textures/noise_grass.tex").is_err(), "the vanilla grass noise key is Ground_noise, not noise_grass");
    }

    #[test]
    fn all_v06_to_v10_prefabs_resolve() {
        for &key in V06_TO_V10_KEYS {
            let spec = prefab_spec(key).unwrap_or_else(|| panic!("missing PrefabSpec for `{key}`"));
            assert!(!spec.build_zip.is_empty(), "{key}: empty build_zip");
            assert!(!spec.anim_zip.is_empty(), "{key}: empty anim_zip");
            assert!(!spec.clip.is_empty(), "{key}: empty clip");
        }
    }

    #[test]
    fn all_catalog_specs_exist_and_parse_in_local_steam_dst() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("skipping Steam DST catalog verification: local DST installation not found");
            return;
        };
        let vfs = Arc::new(VirtualFs::open(install).expect("open VirtualFs for local Steam DST"));
        let mut parsed_zips: HashMap<&'static str, LoadedAnimZip> = HashMap::new();
        let mut library = SpriteLibrary::new(Arc::clone(&vfs));

        for &key in ALL_CATALOG_KEYS {
            let spec = prefab_spec(key).unwrap_or_else(|| panic!("missing PrefabSpec for `{key}`"));

            // 1. Verify build_zip, optional extra_build_zip, and anim_zip physically exist in VFS and parse cleanly.
            for zip_name in [Some(spec.build_zip), spec.extra_build_zip, Some(spec.anim_zip)]
                .into_iter()
                .flatten()
            {
                if !parsed_zips.contains_key(zip_name) {
                    let bytes = vfs
                        .read_anim_zip(zip_name)
                        .unwrap_or_else(|err| panic!("prefab `{key}` missing `{zip_name}` in Steam DST VFS: {err}"));
                    let loaded = anim::load_anim_zip(&bytes)
                        .unwrap_or_else(|err| panic!("prefab `{key}` failed to parse `{zip_name}`: {err}"));
                    parsed_zips.insert(zip_name, loaded);
                }
            }

            let build_loaded = &parsed_zips[spec.build_zip];
            assert!(
                build_loaded.build.is_some(),
                "prefab `{key}` build_zip `{}` has no build.bin",
                spec.build_zip
            );
            assert!(
                !build_loaded.textures.is_empty(),
                "prefab `{key}` build_zip `{}` has no decoded atlas textures",
                spec.build_zip
            );

            if let Some(extra_name) = spec.extra_build_zip {
                let extra_loaded = &parsed_zips[extra_name];
                assert!(
                    extra_loaded.build.is_some(),
                    "prefab `{key}` extra_build_zip `{extra_name}` has no build.bin"
                );
            }

            let anim_loaded = &parsed_zips[spec.anim_zip];
            let bank = anim_loaded.bank.as_ref().unwrap_or_else(|| {
                panic!("prefab `{key}` anim_zip `{}` has no anim.bin", spec.anim_zip)
            });
            let clip = anim::find_clip(bank, spec.clip, spec.preferred_facing).unwrap_or_else(|| {
                let names: Vec<&str> = bank.clips.iter().take(12).map(|c| c.name.as_str()).collect();
                panic!(
                    "prefab `{key}` missing exact clip `{}` in `{}` (sample clips: {:?})",
                    spec.clip, spec.anim_zip, names
                )
            });
            assert!(
                !clip.frames.is_empty(),
                "prefab `{key}` clip `{}` in `{}` has 0 frames",
                spec.clip,
                spec.anim_zip
            );

            // 2. Verify full SpriteLibrary evaluation produces real geometry (not fallback quad).
            let cached = library
                .get_or_load(key)
                .unwrap_or_else(|| panic!("SpriteLibrary::get_or_load failed for `{key}`"));
            assert_ne!(
                cached.atlas_texture_ids.first().copied(),
                Some(u32::MAX),
                "prefab `{key}` fell back to placeholder quad instead of real Steam DST geometry"
            );
            assert!(
                cached.frames.iter().any(|verts| !verts.is_empty() && verts.len() % 3 == 0),
                "prefab `{key}` produced empty or non-triangle geometry"
            );
        }
    }
}
