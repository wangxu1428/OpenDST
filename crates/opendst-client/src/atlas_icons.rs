use std::collections::HashMap;

use opendst_formats::atlas::parse_atlas_xml;
use opendst_formats::ktex::decode_mip0;
use opendst_sim::survival::{CraftRecipe, ItemKind};
use opendst_vfs::VirtualFs;

use crate::inventory_icon_gen::{find_vanilla_icon, icon_uv_tuple, VanillaIconSpec, ORACLE_ICON_COUNT, VANILLA_ICONS};
use crate::types::TextureUpload;

const ITEM_ICON_COUNT: usize = 80;
const RECIPE_ICON_COUNT: usize = 36;
const FALLBACK_TEXTURE_ID: u32 = 0;
const FALLBACK_COLUMNS: u32 = 12;
const FALLBACK_TILE_SIZE: u32 = 16;
const ATLAS_XML_PATHS: [&str; 4] = [
    "images/inventoryimages1.xml",
    "images/inventoryimages2.xml",
    "images/inventoryimages3.xml",
    "images/hud.xml",
];

/// Atlas coordinates and a color for rendering when an icon texture is absent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconUvRect {
    pub texture_id: u32,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    pub fallback_rgba: [u8; 4],
}

/// Decoded atlas textures and icon coordinates keyed by simulation wire code.
pub struct IconAtlasCatalog {
    texture_uploads: Vec<TextureUpload>,
    item_icons: [IconUvRect; ITEM_ICON_COUNT],
    recipe_icons: [IconUvRect; RECIPE_ICON_COUNT],
    named_icons: HashMap<String, IconUvRect>,
}

impl IconAtlasCatalog {
    /// Loads the four standard icon atlases. Missing or malformed files fall
    /// back per icon to the built-in procedural texture.
    pub fn load(vfs: &VirtualFs) -> Self {
        let mut catalog = Self::procedural_fallback();
        let mut texture_ids = HashMap::<String, u32>::new();
        let mut named_icons = HashMap::<String, IconUvRect>::new();

        for xml_path in ATLAS_XML_PATHS {
            let Ok(xml_bytes) = vfs.read_file(xml_path) else {
                continue;
            };
            let Ok(xml) = String::from_utf8(xml_bytes) else {
                continue;
            };
            let Ok(atlas) = parse_atlas_xml(&xml) else {
                continue;
            };

            let texture_key = normalize_path(&atlas.texture_filename);
            let texture_id = if let Some(&texture_id) = texture_ids.get(&texture_key) {
                texture_id
            } else {
                let Ok(texture_bytes) = vfs.read_file(&atlas.texture_filename) else {
                    continue;
                };
                let Ok((image, _)) = decode_mip0(&texture_bytes, true) else {
                    continue;
                };
                if image.width == 0 || image.height == 0 {
                    continue;
                }
                let texture_id = catalog.texture_uploads.len() as u32;
                catalog.texture_uploads.push(TextureUpload {
                    id: texture_id,
                    label: atlas.texture_filename.clone(),
                    width: image.width,
                    height: image.height,
                    rgba: image.rgba,
                });
                texture_ids.insert(texture_key, texture_id);
                texture_id
            };

            for (name, element) in atlas.elements {
                let key = normalize_icon_name(&name);
                if key.is_empty() {
                    continue;
                }
                named_icons.entry(key).or_insert(IconUvRect {
                    texture_id,
                    u0: element.u1,
                    v0: element.v1,
                    u1: element.u2,
                    v1: element.v2,
                    fallback_rgba: [255, 255, 255, 255],
                });
            }
        }

        for code in 1..ITEM_ICON_COUNT {
            let prefab = ItemKind::from_u8(code as u8).prefab_name();
            if let Some(icon) = find_named_icon(&named_icons, prefab) {
                let mut icon = *icon;
                icon.fallback_rgba = catalog.item_icons[code].fallback_rgba;
                catalog.item_icons[code] = icon;
            }
        }
        for code in 1..=RECIPE_ICON_COUNT {
            let Some(name) = CraftRecipe::canonical_name_for_code(code as u8) else {
                continue;
            };
            if let Some(icon) = find_named_icon(&named_icons, name) {
                let mut icon = *icon;
                icon.fallback_rgba = catalog.recipe_icons[code - 1].fallback_rgba;
                catalog.recipe_icons[code - 1] = icon;
            }
        }

        catalog.named_icons = named_icons;
        catalog
    }

    /// Creates all item and recipe slots backed by a small generated atlas.
    pub fn procedural_fallback() -> Self {
        let fallback = fallback_texture();
        let item_icons = std::array::from_fn(|code| fallback_rect(code));
        let recipe_icons = std::array::from_fn(|index| fallback_rect(ITEM_ICON_COUNT + index));
        Self {
            texture_uploads: vec![fallback],
            item_icons,
            recipe_icons,
            named_icons: HashMap::new(),
        }
    }

    /// Returns the icon for item wire codes 0 through 79.
    pub fn item_icon(&self, code: u8) -> Option<IconUvRect> {
        self.item_icons.get(code as usize).copied()
    }

    /// Returns the icon for recipe wire codes 1 through 36.
    pub fn recipe_icon(&self, code: u8) -> Option<IconUvRect> {
        code.checked_sub(1)
            .and_then(|index| self.recipe_icons.get(index as usize))
            .copied()
    }

    /// Returns a named atlas icon such as `wilson.tex`, when available.
    pub fn named_icon(&self, tex_name: &str) -> Option<IconUvRect> {
        self.named_icons.get(&normalize_icon_name(tex_name)).copied()
    }

    /// Counts item slots resolved to a decoded game atlas texture.
    pub fn resolved_item_count(&self) -> usize {
        self.item_icons
            .iter()
            .filter(|icon| icon.texture_id != FALLBACK_TEXTURE_ID)
            .count()
    }

    /// Counts recipe slots resolved to a decoded game atlas texture.
    pub fn resolved_recipe_count(&self) -> usize {
        self.recipe_icons
            .iter()
            .filter(|icon| icon.texture_id != FALLBACK_TEXTURE_ID)
            .count()
    }

    /// Provides all GPU texture uploads, including the procedural fallback.
    pub fn texture_uploads(&self) -> &[TextureUpload] {
        &self.texture_uploads
    }

    /// Takes ownership of all GPU texture uploads.
    pub fn into_texture_uploads(self) -> Vec<TextureUpload> {
        self.texture_uploads
    }
}

/// Returns the total count of verified Steam inventory icon UV entries compiled from the oracle.
pub fn generated_icon_count() -> usize {
    debug_assert_eq!(VANILLA_ICONS.len(), ORACLE_ICON_COUNT);
    VANILLA_ICONS.len()
}

/// Looks up a generated Steam inventory icon specification by item or `.tex` element name.
pub fn lookup_generated_icon_spec(name: &str) -> Option<&'static VanillaIconSpec> {
    let key = name.rsplit(['/', '\\']).next().unwrap_or(name);
    find_vanilla_icon(key).or_else(|| {
        if key.bytes().any(|b| b.is_ascii_uppercase()) {
            find_vanilla_icon(&key.to_ascii_lowercase())
        } else {
            None
        }
    })
}

/// Looks up `(atlas_file, element_name, u1, u2, v1, v2)` from the generated oracle icon table.
pub fn lookup_generated_icon_uv(
    name: &str,
) -> Option<(&'static str, &'static str, f32, f32, f32, f32)> {
    let key = name.rsplit(['/', '\\']).next().unwrap_or(name);
    icon_uv_tuple(key).or_else(|| {
        if key.bytes().any(|b| b.is_ascii_uppercase()) {
            icon_uv_tuple(&key.to_ascii_lowercase())
        } else {
            None
        }
    })
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

fn normalize_icon_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn find_named_icon<'a>(
    named_icons: &'a HashMap<String, IconUvRect>,
    canonical_name: &str,
) -> Option<&'a IconUvRect> {
    named_icons
        .get(&format!("{canonical_name}.tex"))
        .or_else(|| {
            icon_aliases(canonical_name)
                .iter()
                .find_map(|alias| named_icons.get(*alias))
        })
}

fn icon_aliases(canonical_name: &str) -> &'static [&'static str] {
    match canonical_name {
        "electricaldoodad" => &["transistor.tex"],
        "armorsanity" => &["armor_sanity.tex"],
        "bookhorticulture" => &["book_horticulture.tex"],
        "farmplot" => &["farm_plot.tex"],
        _ => &[],
    }
}

fn fallback_rect(index: usize) -> IconUvRect {
    let rows = (ITEM_ICON_COUNT + RECIPE_ICON_COUNT).div_ceil(FALLBACK_COLUMNS as usize) as u32;
    let width = FALLBACK_COLUMNS * FALLBACK_TILE_SIZE;
    let height = rows * FALLBACK_TILE_SIZE;
    let x = (index as u32 % FALLBACK_COLUMNS) * FALLBACK_TILE_SIZE;
    let y = (index as u32 / FALLBACK_COLUMNS) * FALLBACK_TILE_SIZE;
    IconUvRect {
        texture_id: FALLBACK_TEXTURE_ID,
        u0: x as f32 / width as f32,
        v0: y as f32 / height as f32,
        u1: (x + FALLBACK_TILE_SIZE) as f32 / width as f32,
        v1: (y + FALLBACK_TILE_SIZE) as f32 / height as f32,
        fallback_rgba: fallback_color(index),
    }
}

fn fallback_color(index: usize) -> [u8; 4] {
    let value = index as u32;
    [
        72 + ((value * 67 + 29) % 144) as u8,
        72 + ((value * 97 + 53) % 144) as u8,
        72 + ((value * 131 + 83) % 144) as u8,
        255,
    ]
}

fn fallback_texture() -> TextureUpload {
    let rows = (ITEM_ICON_COUNT + RECIPE_ICON_COUNT).div_ceil(FALLBACK_COLUMNS as usize) as u32;
    let width = FALLBACK_COLUMNS * FALLBACK_TILE_SIZE;
    let height = rows * FALLBACK_TILE_SIZE;
    let mut rgba = vec![0; (width * height * 4) as usize];
    for index in 0..(ITEM_ICON_COUNT + RECIPE_ICON_COUNT) {
        let x0 = (index as u32 % FALLBACK_COLUMNS) * FALLBACK_TILE_SIZE;
        let y0 = (index as u32 / FALLBACK_COLUMNS) * FALLBACK_TILE_SIZE;
        let color = fallback_color(index);
        for y in 0..FALLBACK_TILE_SIZE {
            for x in 0..FALLBACK_TILE_SIZE {
                let is_border =
                    x == 0 || y == 0 || x + 1 == FALLBACK_TILE_SIZE || y + 1 == FALLBACK_TILE_SIZE;
                let pixel = if is_border {
                    [32, 38, 48, 255]
                } else {
                    color
                };
                let offset = (((y0 + y) * width + x0 + x) * 4) as usize;
                rgba[offset..offset + 4].copy_from_slice(&pixel);
            }
        }
    }
    TextureUpload {
        id: FALLBACK_TEXTURE_ID,
        label: "procedural_icon_fallback".to_string(),
        width,
        height,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_vfs::DstInstallation;

    #[test]
    fn procedural_fallback_covers_all_item_and_recipe_codes() {
        let catalog = IconAtlasCatalog::procedural_fallback();
        for code in 0..=79 {
            let icon = catalog.item_icon(code).expect("defined item code");
            assert_eq!(icon.texture_id, FALLBACK_TEXTURE_ID);
            assert!(icon.u0 < icon.u1 && icon.v0 < icon.v1);
        }
        for code in 1..=36 {
            let icon = catalog.recipe_icon(code).expect("defined recipe code");
            assert_eq!(icon.texture_id, FALLBACK_TEXTURE_ID);
            assert!(icon.u0 < icon.u1 && icon.v0 < icon.v1);
        }
        assert!(catalog.item_icon(80).is_none());
        assert!(catalog.recipe_icon(0).is_none());
        assert!(catalog.recipe_icon(37).is_none());
        assert_eq!(catalog.texture_uploads().len(), 1);
        assert_eq!(catalog.texture_uploads()[0].rgba.len(), 192 * 160 * 4);
        assert_eq!(catalog.resolved_item_count(), 0);
        assert_eq!(catalog.resolved_recipe_count(), 0);
    }

    #[test]
    fn resolves_common_dst_atlas_name_aliases() {
        let icon = IconUvRect {
            texture_id: 1,
            u0: 0.0,
            v0: 0.0,
            u1: 1.0,
            v1: 1.0,
            fallback_rgba: [255; 4],
        };
        let names = HashMap::from([
            ("transistor.tex".to_string(), icon),
            ("armor_sanity.tex".to_string(), icon),
            ("book_horticulture.tex".to_string(), icon),
            ("farm_plot.tex".to_string(), icon),
        ]);
        for canonical in [
            "electricaldoodad",
            "armorsanity",
            "bookhorticulture",
            "farmplot",
        ] {
            assert_eq!(find_named_icon(&names, canonical), Some(&icon));
        }
    }

    #[test]
    fn loads_local_steam_icons_when_available() {
        let Ok(installation) = DstInstallation::discover() else {
            return;
        };
        let Ok(vfs) = VirtualFs::open(installation) else {
            return;
        };
        let catalog = IconAtlasCatalog::load(&vfs);
        println!("Steam atlas icons resolved: items={}/80 recipes={}/36", catalog.resolved_item_count(), catalog.resolved_recipe_count());
        assert!(
            catalog.texture_uploads().len() > 1,
            "expected at least one decoded game atlas"
        );
        assert!(
            catalog.resolved_item_count() > 0,
            "expected resolved item icons"
        );
        assert!(
            catalog.resolved_recipe_count() > 0,
            "expected resolved recipe icons"
        );
        for code in 0..=79 {
            assert!(catalog.item_icon(code).is_some());
        }
        for code in 1..=36 {
            assert!(catalog.recipe_icon(code).is_some());
        }
    }

    #[test]
    fn generated_oracle_icon_table_lookup_covers_all_entries() {
        assert_eq!(generated_icon_count(), 3662);
        let (atlas, elem, u1, u2, v1, v2) =
            lookup_generated_icon_uv("images/abigail_flower.tex").expect("abigail_flower icon");
        assert!(!atlas.is_empty());
        assert_eq!(elem, "abigail_flower.tex");
        assert!((0.0..=1.0).contains(&u1) && (0.0..=1.0).contains(&u2));
        assert!((0.0..=1.0).contains(&v1) && (0.0..=1.0).contains(&v2));
        assert!(lookup_generated_icon_spec("ABIGAIL_FLOWER.TEX").is_some());
        assert!(lookup_generated_icon_uv("__missing_oracle_icon__").is_none());
    }
}
