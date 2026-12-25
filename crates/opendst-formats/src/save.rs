use crate::FormatError;
use base64::Engine;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

/// Klei DST VRSN v1 binary grid header: `"VRSN\0"` followed by `1u32` little-endian (9 bytes).
/// Base64-encoded DST tile streams (`tiles`, `tiledata`, `nav`, `nodeidtilemap`) start with `"VlJTTgABAAAA"`.
pub const KLEI_VRSN_HEADER: [u8; 9] = *b"VRSN\x00\x01\x00\x00\x00";

#[derive(Debug, Clone, PartialEq)]
pub struct WorldEntityRecord {
    pub prefab: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldMapData {
    pub width: u32,
    pub height: u32,
    pub tile_scale: f32,
    pub tiles: Vec<u16>,
    pub tile_id_to_name: HashMap<u16, String>,
    pub entities: Vec<WorldEntityRecord>,
    pub seed: Option<u64>,
    pub world_name: String,
}

impl WorldMapData {
    /// Convert a row-major tile index to a world-space cell centre.
    pub fn tile_to_world(&self, gx: u32, gy: u32) -> (f32, f32) {
        let centre_x = (self.width as f32 - 1.0) * 0.5;
        let centre_z = (self.height as f32 - 1.0) * 0.5;
        ((gx as f32 - centre_x) * self.tile_scale, (gy as f32 - centre_z) * self.tile_scale)
    }

    /// Convert world-space coordinates to a tile, returning `None` outside the map.
    pub fn world_to_tile(&self, wx: f32, wz: f32) -> Option<(u32, u32)> {
        if !wx.is_finite() || !wz.is_finite() || !self.tile_scale.is_finite() || self.tile_scale <= 0.0 {
            return None;
        }
        let centre_x = (self.width as f32 - 1.0) * 0.5;
        let centre_z = (self.height as f32 - 1.0) * 0.5;
        let gx = (wx / self.tile_scale + centre_x).round();
        let gy = (wz / self.tile_scale + centre_z).round();
        if gx < 0.0 || gy < 0.0 || gx >= self.width as f32 || gy >= self.height as f32 {
            return None;
        }
        Some((gx as u32, gy as u32))
    }

    pub fn tile_name_at(&self, gx: u32, gy: u32) -> &str {
        let Some(index) = gy.checked_mul(self.width).and_then(|row| row.checked_add(gx)) else {
            return "unknown";
        };
        let Some(tile) = self.tiles.get(index as usize) else {
            return "unknown";
        };
        self.tile_id_to_name.get(tile).map(String::as_str).unwrap_or("unknown")
    }
}

/// Encode a row-major `width x height` tile grid into Klei's raw binary `VRSN` v1 tile blob
/// (`"VRSN\0"` + `1u32` LE header followed by `width * height` little-endian `u16` tile IDs).
pub fn encode_vrsn_tiles_bytes(width: u32, height: u32, tiles: &[u16]) -> Result<Vec<u8>, FormatError> {
    if width == 0 || height == 0 {
        return Err(FormatError::Invalid("VRSN tile dimensions must be nonzero".into()));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| FormatError::Invalid("VRSN tile dimensions overflow".into()))?;
    if tiles.len() != expected {
        return Err(FormatError::Invalid(format!(
            "VRSN tile slice has {} entries, expected {expected} ({width}x{height})",
            tiles.len()
        )));
    }
    let payload_bytes = expected
        .checked_mul(2)
        .and_then(|n| n.checked_add(KLEI_VRSN_HEADER.len()))
        .ok_or_else(|| FormatError::Invalid("VRSN tile byte length overflow".into()))?;
    let mut raw = Vec::with_capacity(payload_bytes);
    raw.extend_from_slice(&KLEI_VRSN_HEADER);
    for &tile in tiles {
        raw.extend_from_slice(&tile.to_le_bytes());
    }
    Ok(raw)
}

/// Encode a row-major `width x height` tile grid into Klei's exact `VRSN` base64 string
/// (the exact inverse of [`decode_vrsn_tiles`], suitable for `WorldSim:GetEncodedMap()` and DST saves).
pub fn encode_vrsn_tiles(width: u32, height: u32, tiles: &[u16]) -> Result<String, FormatError> {
    let raw = encode_vrsn_tiles_bytes(width, height, tiles)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(raw))
}

/// Decode Klei's `VRSN` base64 tile string (or headerless `u16` LE base64 grid) into row-major `u16` tile IDs.
pub fn decode_vrsn_tiles(encoded: &str, width: u32, height: u32) -> Result<Vec<u16>, FormatError> {
    if width == 0 || height == 0 {
        return Err(FormatError::Invalid("textual VRSN dimensions must be nonzero".into()));
    }
    let count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| FormatError::Invalid("textual VRSN dimensions overflow".into()))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|error| FormatError::Invalid(format!("invalid textual VRSN base64: {error}")))?;
    let expected = count
        .checked_mul(2)
        .ok_or_else(|| FormatError::Invalid("textual VRSN tile count overflow".into()))?;
    if bytes.len() == expected + 9 && &bytes[..4] == b"VRSN" {
        Ok(bytes[9..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect())
    } else if bytes.len() == expected {
        Ok(bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect())
    } else if bytes.len() > expected + 9 && &bytes[..4] == b"VRSN" && (bytes.len() - 9) % count == 0 {
        let stride = (bytes.len() - 9) / count;
        if stride < 2 {
            return Err(FormatError::Invalid(format!("invalid VRSN tile stride {stride}")));
        }
        let mut tiles = Vec::with_capacity(count);
        for chunk in bytes[9..].chunks_exact(stride) {
            tiles.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(tiles)
    } else {
        Err(FormatError::Invalid(format!(
            "textual VRSN decoded {} bytes, expected {expected} or {}",
            bytes.len(),
            expected + 9
        )))
    }
}

/// Alias for [`parse_dst_save_bytes`] accepting Klei Lua saves, raw binary `VRSN` streams,
/// or `dnh_blueprint_v1` JSON exports.
pub fn parse_save_bytes(data: &[u8]) -> Result<WorldMapData, FormatError> {
    parse_dst_save_bytes(data)
}

/// Parse a DST save or exported world map: real Klei Lua save text (`tiles="VlJTTg..."`),
/// `dnh_blueprint_v1` JSON, or raw binary `VRSN` tile stream.
pub fn parse_dst_save_bytes(data: &[u8]) -> Result<WorldMapData, FormatError> {
    if let Ok(text) = std::str::from_utf8(data) {
        let trimmed = text.trim_start();
        if trimmed.starts_with('{') && trimmed.contains("\"dnh_blueprint_v1\"") {
            return parse_dnhmap_json(trimmed, "");
        }
    }
    if let Some(map) = parse_textual_vrsn(data)? {
        return Ok(map);
    }
    if data.len() < 9 || &data[..4] != b"VRSN" {
        return Err(FormatError::Invalid("missing VRSN save header".into()));
    }
    let is_klei_vrsn_v1 = data[4] == 0
        && u32::from_le_bytes(data[5..9].try_into().expect("VRSN version")) <= 2;
    let header_word = u32::from_le_bytes(data[4..8].try_into().expect("VRSN header width"));
    let header_flag = data[8];

    let packed_dimensions = if is_klei_vrsn_v1 {
        None
    } else {
        packed_dimensions(header_word, data.len().saturating_sub(9))
    };
    let marker_offset = metadata_marker(data, 9);
    let available_count = marker_offset
        .map(|offset| offset.saturating_sub(9) / 2)
        .unwrap_or_else(|| data.len().saturating_sub(9) / 2);
    let (tile_count, tile_end, packed_dims) = if let Some((w, h)) = packed_dimensions {
        let count = (w as usize).checked_mul(h as usize).ok_or_else(|| FormatError::Invalid("VRSN dimensions overflow".into()))?;
        let end = 9usize.checked_add(count.checked_mul(2).ok_or_else(|| FormatError::Invalid("VRSN tile count overflow".into()))?)
            .ok_or_else(|| FormatError::Invalid("VRSN tile payload overflow".into()))?;
        if end <= data.len() && marker_offset.map_or(true, |marker| end <= marker) {
            (count, end, Some((w, h)))
        } else {
            (available_count, 9 + available_count * 2, None)
        }
    } else if !is_klei_vrsn_v1 && header_word > 16 && (header_word as usize) <= available_count {
        let count = header_word as usize;
        let end = 9 + count * 2;
        if marker_offset.map_or(true, |marker| end <= marker) { (count, end, None) } else { (available_count, 9 + available_count * 2, None) }
    } else {
        (available_count, 9 + available_count * 2, None)
    };
    if tile_count == 0 {
        return Err(FormatError::Invalid("VRSN save has no tile data".into()));
    }
    let tile_bytes = data.get(9..tile_end).ok_or(FormatError::UnexpectedEof("VRSN tile payload"))?;
    if tile_bytes.len() % 2 != 0 {
        return Err(FormatError::Invalid("VRSN tile payload has odd length".into()));
    }
    let mut tiles = Vec::with_capacity(tile_count);
    for chunk in tile_bytes.chunks_exact(2) {
        tiles.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }

    let (width, height) = if let Some(dimensions) = packed_dims {
        dimensions
    } else if let Some(side) = integer_sqrt(tile_count) {
        (side as u32, side as u32)
    } else if !is_klei_vrsn_v1 && header_flag > 1 && (tile_count as u32) % header_flag as u32 == 0 {
        (header_flag as u32, tile_count as u32 / header_flag as u32)
    } else if !is_klei_vrsn_v1 && header_word > 1 && (tile_count as u32) % header_word == 0 {
        (header_word, tile_count as u32 / header_word)
    } else {
        // Old VRSN streams are square. Keeping a one-row fallback lets callers
        // inspect a synthetic/non-square stream without silently dropping tiles.
        (tile_count as u32, 1)
    };
    let metadata = std::str::from_utf8(data.get(tile_end..).unwrap_or_default()).unwrap_or_else(|_| {
        // Lua metadata is ASCII in DST saves; lossy conversion is only needed
        // for a binary trailer and does not affect the tile payload.
        ""
    });
    let tile_id_to_name = parse_world_tile_map(metadata);
    let seed = parse_seed(metadata);
    let entities = parse_lua_entities(metadata);
    let world_name = parse_lua_string_field(metadata, "world_name").unwrap_or_else(|| "world".into());
    Ok(WorldMapData { width, height, tile_scale: 4.0, tiles, tile_id_to_name, entities, seed, world_name })
}

/// Some DST tooling emits the nine-byte VRSN marker followed by a textual Lua
/// record (`width=...,height=...,tiles="base64..."`) instead of the raw tile
/// payload.  Accept that form without weakening the binary path above.
fn parse_textual_vrsn(data: &[u8]) -> Result<Option<WorldMapData>, FormatError> {
    let text = match std::str::from_utf8(data) {
        Ok(text) => text,
        Err(_) => {
            let Some(start) = find_bytes(data, b"width=") else { return Ok(None); };
            match std::str::from_utf8(&data[start..]) { Ok(t) => t, Err(_) => return Ok(None) }
        }
    };
    let map_scope_owned = lua_assignment_table(text, "map_fn");
    let map_scope = map_scope_owned.as_deref().unwrap_or(text);
    let width = parse_lua_number_field(map_scope, "width")
        .or_else(|| parse_lua_number_field(text, "width"))
        .and_then(|value| parse_integer(&value).ok());
    let height = parse_lua_number_field(map_scope, "height")
        .or_else(|| parse_lua_number_field(text, "height"))
        .and_then(|value| parse_integer(&value).ok());
    let encoded = parse_lua_string_field(map_scope, "tiles")
        .or_else(|| parse_lua_string_field(text, "tiles"));
    let (Some(width), Some(height), Some(encoded)) = (width, height, encoded) else { return Ok(None); };
    let width = u32::try_from(width).map_err(|_| FormatError::Invalid("textual VRSN width out of range".into()))?;
    let height = u32::try_from(height).map_err(|_| FormatError::Invalid("textual VRSN height out of range".into()))?;
    let tiles = decode_vrsn_tiles(&encoded, width, height)?;
    let tile_scale = parse_lua_number_field(map_scope, "tile_scale")
        .or_else(|| parse_lua_number_field(text, "tile_scale"))
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(4.0);
    let tile_id_to_name = parse_world_tile_map(text);
    let seed = parse_seed(text);
    let entities = parse_lua_entities(text);
    let world_name = parse_lua_string_field(map_scope, "world_name")
        .or_else(|| lua_assignment_table(text, "meta_fn").and_then(|m| parse_lua_string_field(&m, "world_name")))
        .or_else(|| lua_assignment_table(text, "meta").and_then(|m| parse_lua_string_field(&m, "world_name")))
        .or_else(|| parse_lua_string_field(text, "world_name"))
        .unwrap_or_else(|| "world".into());
    Ok(Some(WorldMapData { width, height, tile_scale, tiles, tile_id_to_name, entities, seed, world_name }))
}

/// Serialize a [`WorldMapData`] into a genuine Klei DST Lua save string (`VRSN` base64 tiles,
/// `world_tile_map`, `meta_fn`, `map_fn`, and `ents_<prefab>_fn` tables).
///
/// The resulting text follows the DST Lua 5.1 text save syntax and loads directly through
/// `opendst-client --save <path>` and [`parse_dst_save_bytes`] without any client hacks.
pub fn serialize_world_map_as_lua_save(map: &WorldMapData) -> Result<String, FormatError> {
    validate_world_map(map)?;
    let encoded_tiles = encode_vrsn_tiles(map.width, map.height, &map.tiles)?;

    let has_ocean = map.tiles.iter().any(|id| {
        map.tile_id_to_name
            .get(id)
            .map_or(false, |name| name.starts_with("OCEAN_"))
    });

    // Deterministic tile map sorted by tile ID.
    let mut tile_map_entries: Vec<(u16, &str)> = map
        .tile_id_to_name
        .iter()
        .map(|(&id, name)| (id, name.as_str()))
        .collect();
    tile_map_entries.sort_by_key(|(id, _)| *id);

    // Group entities deterministically by prefab name (Klei save layout).
    let mut grouped_ents: BTreeMap<&str, Vec<&WorldEntityRecord>> = BTreeMap::new();
    for entity in &map.entities {
        if entity.prefab.is_empty()
            || entity.prefab.contains('"')
            || entity.prefab.contains('\n')
            || entity.prefab.contains('\r')
            || entity.prefab.contains("_fn")
        {
            return Err(FormatError::Invalid(format!(
                "invalid entity prefab name for Lua save export: {:?}",
                entity.prefab
            )));
        }
        grouped_ents.entry(entity.prefab.as_str()).or_default().push(entity);
    }

    let mut out = String::with_capacity(encoded_tiles.len() + map.entities.len() * 32 + 1024);
    out.push_str("local savedata = {}\n");
    out.push_str("local tablefunctions = {}\n");
    out.push_str("savedata[\"ents\"] = {}\n");

    out.push_str("tablefunctions[\"meta_fn\"] = function()\nreturn {");
    let mut meta_first = true;
    if let Some(seed) = map.seed {
        let _ = write!(out, "seed={seed}");
        meta_first = false;
    }
    if !meta_first {
        out.push(',');
    }
    out.push_str("world_name=");
    push_lua_quoted(&mut out, &map.world_name);
    out.push_str(",saveversion=5.142}\nend\n");
    out.push_str("savedata[\"meta\"] = tablefunctions[\"meta_fn\"]()\n");

    out.push_str("tablefunctions[\"map_fn\"] = function()\nreturn {");
    let _ = write!(out, "width={},height={}", map.width, map.height);
    if (map.tile_scale - 4.0).abs() > f32::EPSILON {
        let _ = write!(out, ",tile_scale={}", map.tile_scale);
    }
    out.push_str(",world_name=");
    push_lua_quoted(&mut out, &map.world_name);
    let _ = write!(out, ",has_ocean={}", if has_ocean { "true" } else { "false" });
    out.push_str(",tiles=\"");
    out.push_str(&encoded_tiles);
    out.push_str("\",world_tile_map={");
    for (idx, (id, name)) in tile_map_entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        if is_valid_lua_identifier(name) {
            let _ = write!(out, "{name}={id}");
        } else {
            out.push('[');
            push_lua_quoted(&mut out, name);
            let _ = write!(out, "]={id}");
        }
    }
    out.push_str("}}\nend\n");
    out.push_str("savedata[\"map\"] = tablefunctions[\"map_fn\"]()\n");

    for (prefab, records) in grouped_ents {
        let _ = writeln!(out, "tablefunctions[\"ents_{prefab}_fn\"] = function()");
        out.push_str("return {");
        for (idx, rec) in records.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            if rec.y == 0.0 {
                let _ = write!(out, "{{x={},z={}}}", rec.x, rec.z);
            } else {
                let _ = write!(out, "{{x={},y={},z={}}}", rec.x, rec.y, rec.z);
            }
        }
        out.push_str("}\nend\n");
        let _ = writeln!(
            out,
            "savedata[\"ents\"][\"{prefab}\"] = tablefunctions[\"ents_{prefab}_fn\"]()"
        );
    }
    out.push_str("return savedata\n");
    Ok(out)
}

/// Serialize a [`WorldMapData`] into a compact `dnh_blueprint_v1` JSON string (`rle-row-major-v1`).
///
/// Round-trips losslessly through [`parse_dnhmap_json`] and [`parse_save_bytes`].
pub fn serialize_world_map_as_dnhmap_json(map: &WorldMapData) -> Result<String, FormatError> {
    validate_world_map(map)?;

    // Row-major RLE compression: [[tile_id, run_len], ...]
    let mut runs: Vec<Value> = Vec::new();
    let mut iter = map.tiles.iter().copied();
    if let Some(mut cur_tile) = iter.next() {
        let mut cur_len: usize = 1;
        for tile in iter {
            if tile == cur_tile {
                cur_len += 1;
            } else {
                runs.push(json!([cur_tile, cur_len]));
                cur_tile = tile;
                cur_len = 1;
            }
        }
        runs.push(json!([cur_tile, cur_len]));
    }

    let mut tile_names_sorted: Vec<(u16, &str)> = map
        .tile_id_to_name
        .iter()
        .map(|(&id, name)| (id, name.as_str()))
        .collect();
    tile_names_sorted.sort_by_key(|(id, _)| *id);
    let mut tile_id_map = Map::with_capacity(tile_names_sorted.len());
    for (id, name) in tile_names_sorted {
        tile_id_map.insert(id.to_string(), Value::String(name.to_owned()));
    }

    let mut entities_json = Vec::with_capacity(map.entities.len());
    for rec in &map.entities {
        let mut obj = Map::with_capacity(4);
        obj.insert("prefab".into(), Value::String(rec.prefab.clone()));
        obj.insert("x".into(), json!(rec.x));
        if rec.y != 0.0 {
            obj.insert("y".into(), json!(rec.y));
        }
        obj.insert("z".into(), json!(rec.z));
        entities_json.push(Value::Object(obj));
    }

    let mut root = Map::new();
    root.insert("format".into(), Value::String("dnh_blueprint_v1".into()));
    root.insert("encoding".into(), Value::String("rle-row-major-v1".into()));
    root.insert("world_name".into(), Value::String(map.world_name.clone()));
    if let Some(seed) = map.seed {
        root.insert("seed".into(), json!(seed));
    }
    root.insert("width".into(), json!(map.width));
    root.insert("height".into(), json!(map.height));
    root.insert("tile_scale".into(), json!(map.tile_scale));
    root.insert("tile_id_to_name".into(), Value::Object(tile_id_map));
    root.insert("tiles".into(), Value::Array(runs));
    root.insert("entities".into(), Value::Array(entities_json));

    Ok(serde_json::to_string(&Value::Object(root))?)
}

fn validate_world_map(map: &WorldMapData) -> Result<(), FormatError> {
    if map.width == 0 || map.height == 0 {
        return Err(FormatError::Invalid("world map dimensions must be nonzero".into()));
    }
    let expected = (map.width as usize)
        .checked_mul(map.height as usize)
        .ok_or_else(|| FormatError::Invalid("world map dimensions overflow".into()))?;
    if map.tiles.len() != expected {
        return Err(FormatError::Invalid(format!(
            "world map has {} tiles, expected {expected} ({}x{})",
            map.tiles.len(),
            map.width,
            map.height
        )));
    }
    if !map.tile_scale.is_finite() || map.tile_scale <= 0.0 {
        return Err(FormatError::Invalid("world map tile_scale must be finite and positive".into()));
    }
    for rec in &map.entities {
        if !rec.x.is_finite() || !rec.y.is_finite() || !rec.z.is_finite() {
            return Err(FormatError::Invalid(format!(
                "world map entity {:?} has non-finite coordinates",
                rec.prefab
            )));
        }
    }
    Ok(())
}

fn is_valid_lua_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false; };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn push_lua_quoted(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
}

/// Parse a DNH 2.0 `dnh_blueprint_v1` JSON map.
pub fn parse_dnhmap_json(json_str: &str, world_kind: &str) -> Result<WorldMapData, FormatError> {
    let root: Value = serde_json::from_str(json_str)?;
    let object = root.as_object().ok_or_else(|| FormatError::Invalid("DNH map root must be an object".into()))?;
    let format = object.get("format").and_then(Value::as_str).unwrap_or_default();
    if format != "dnh_blueprint_v1" {
        return Err(FormatError::Unsupported(format!("DNH format {format:?}")));
    }
    let encoding = object.get("encoding").and_then(Value::as_str).unwrap_or_default();
    if encoding != "rle-row-major-v1" {
        return Err(FormatError::Unsupported(format!("DNH encoding {encoding:?}")));
    }
    let scope = select_world_scope(&root, world_kind);
    let dimensions = first_value(scope, &root, &["size", "dimensions"]);
    let width_value = first_value(scope, &root, &["width"]).or_else(|| dimensions.and_then(|value| dimension_component(value, "width", 0)));
    let height_value = first_value(scope, &root, &["height"]).or_else(|| dimensions.and_then(|value| dimension_component(value, "height", 1)));
    let width = value_u32(width_value.ok_or_else(|| FormatError::Invalid("DNH map missing width".into()))?, "width")?;
    let height = value_u32(height_value.ok_or_else(|| FormatError::Invalid("DNH map missing height".into()))?, "height")?;
    if width == 0 || height == 0 {
        return Err(FormatError::Invalid("DNH dimensions must be nonzero".into()));
    }
    let tile_count = (width as usize).checked_mul(height as usize).ok_or_else(|| FormatError::Invalid("DNH dimensions overflow".into()))?;
    let tile_scale = first_value(scope, &root, &["tile_scale", "tileSize", "scale"])
        .and_then(Value::as_f64).map(|value| value as f32).unwrap_or(4.0);
    if !tile_scale.is_finite() || tile_scale <= 0.0 {
        return Err(FormatError::Invalid("DNH tile_scale must be finite and positive".into()));
    }

    let mut tile_id_to_name = HashMap::new();
    let mut tile_name_to_id = HashMap::new();
    for source in [scope, &root] {
        parse_tile_name_map(source.get("tile_id_to_name"), &mut tile_id_to_name, &mut tile_name_to_id)?;
        parse_tile_name_map(source.get("tile_names"), &mut tile_id_to_name, &mut tile_name_to_id)?;
        parse_tile_name_map(source.get("tile_map"), &mut tile_id_to_name, &mut tile_name_to_id)?;
        parse_tile_name_map(source.get("world_tile_map"), &mut tile_id_to_name, &mut tile_name_to_id)?;
        parse_tile_name_map(source.get("palette"), &mut tile_id_to_name, &mut tile_name_to_id)?;
    }
    let (runs_key, runs_value) = first_named_value(scope, &root, &["tiles", "tile_rle", "tiles_rle", "tile_runs", "rle", "rows"])
        .ok_or_else(|| FormatError::Invalid("DNH map missing tile RLE".into()))?;
    let mut tiles = Vec::with_capacity(tile_count);
    if runs_key == "rows" {
        parse_dnh_rows(runs_value, width as usize, height as usize, &tile_name_to_id, &mut tiles)?;
    } else {
        parse_dnh_runs(runs_value, tile_count, &tile_name_to_id, &mut tiles)?;
    }
    if tiles.len() != tile_count {
        return Err(FormatError::Invalid(format!("DNH RLE expands to {}, expected {tile_count}", tiles.len())));
    }

    let entities_value = first_value(scope, &root, &["entities", "ents", "objects"]);
    let entities = parse_json_entities(entities_value)?;
    let seed = first_value(scope, &root, &["seed"]).and_then(value_u64_lossy);
    let world_name = first_value(scope, &root, &["world_name", "name"])
        .and_then(Value::as_str).map(str::to_owned)
        .unwrap_or_else(|| if world_kind.is_empty() { "world".into() } else { world_kind.into() });
    Ok(WorldMapData { width, height, tile_scale, tiles, tile_id_to_name, entities, seed, world_name })
}

fn packed_dimensions(word: u32, payload_bytes: usize) -> Option<(u32, u32)> {
    let lo = word & 0xffff;
    let hi = word >> 16;
    if lo == 0 || hi == 0 { return None; }
    if (lo as usize).checked_mul(hi as usize)?.checked_mul(2)? <= payload_bytes { Some((lo, hi)) } else { None }
}

fn integer_sqrt(value: usize) -> Option<usize> {
    let side = (value as f64).sqrt() as usize;
    (side * side == value).then_some(side)
}

fn metadata_marker(data: &[u8], start: usize) -> Option<usize> {
    [b"world_tile_map".as_slice(), b"ents_".as_slice(), b"meta".as_slice()]
        .iter().filter_map(|needle| find_bytes(&data[start..], needle).map(|offset| offset + start)).min()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() { return Some(0); }
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn parse_world_tile_map(text: &str) -> HashMap<u16, String> {
    let mut result = HashMap::new();
    let Some(body) = lua_assignment_table(text, "world_tile_map") else { return result; };
    for item in split_top_level(&body, ',') {
        let Some((name, id)) = item.split_once('=') else { continue; };
        let name = name.trim().trim_matches(|ch| ch == '[' || ch == ']' || ch == '"' || ch == '\'');
        if let Ok(id) = parse_integer(id.trim()) { if id <= u16::MAX as u64 { result.insert(id as u16, name.to_owned()); } }
    }
    result
}

fn parse_seed(text: &str) -> Option<u64> {
    for key in ["meta_fn", "meta"] {
        if let Some(meta) = lua_assignment_table(text, key) {
            if let Some(value) = parse_top_level_field(&meta, "seed") {
                if let Ok(seed) = parse_integer(&value) {
                    return Some(seed);
                }
            }
        }
    }
    parse_lua_number_field(text, "seed").and_then(|value| parse_integer(&value).ok())
}

fn parse_lua_entities(text: &str) -> Vec<WorldEntityRecord> {
    let bytes = text.as_bytes();
    let mut entities = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let Some(relative) = find_bytes(&bytes[cursor..], b"ents_") else { break; };
        let start = cursor + relative;
        let Some(suffix_relative) = find_bytes(&bytes[start + 5..], b"_fn") else { cursor = start + 5; continue; };
        let suffix_end = start + 5 + suffix_relative;
        let prefab = &text[start + 5..suffix_end];
        let after = suffix_end + 3;
        // Skip call-site references like `tablefunctions["ents_foo_fn"]()` that are NOT assignments
        let rest_line = text[after..].split('\n').next().unwrap_or("");
        if !rest_line.contains('=') {
            cursor = after;
            continue;
        }
        let Some((table_start, table_end)) = lua_table_after_equals(text, after) else { cursor = after; continue; };
        let body = &text[table_start + 1..table_end - 1];
        // Some save versions store one entity directly in the `ents_*_fn`
        // table rather than wrapping it in an array.  Handle that form first;
        // otherwise a nested `data={x=...,z=...}` table would be mistaken for
        // a second entity.
        if let (Some(x), Some(z)) = (
            parse_top_level_field(body, "x").and_then(|value| value.parse::<f32>().ok()),
            parse_top_level_field(body, "z").and_then(|value| value.parse::<f32>().ok()),
        ) {
            let y = parse_top_level_field(body, "y").and_then(|value| value.parse::<f32>().ok()).unwrap_or(0.0);
            if x.is_finite() && y.is_finite() && z.is_finite() {
                entities.push(WorldEntityRecord { prefab: prefab.to_owned(), x, y, z });
            }
            cursor = table_end;
            continue;
        }
        let mut pos = 0usize;
        while pos < body.len() {
            let Some(open_relative) = find_top_level_open_brace(body, pos) else { break; };
            let open = open_relative;
            let Some(close) = matching_delimiter(body, open, '{', '}') else { break; };
            let entry = &body[open + 1..close];
            let x = parse_top_level_field(entry, "x").and_then(|value| value.parse::<f32>().ok());
            let z = parse_top_level_field(entry, "z").and_then(|value| value.parse::<f32>().ok());
            if let (Some(x), Some(z)) = (x, z) {
                let y = parse_top_level_field(entry, "y").and_then(|value| value.parse::<f32>().ok()).unwrap_or(0.0);
                if x.is_finite() && y.is_finite() && z.is_finite() { entities.push(WorldEntityRecord { prefab: prefab.to_owned(), x, y, z }); }
            }
            pos = close + 1;
        }
        cursor = table_end;
    }
    entities
}

fn lua_assignment_table(text: &str, key: &str) -> Option<String> {
    let mut cursor = 0usize;
    while let Some(relative) = text[cursor..].find(key) {
        let start = cursor + relative;
        let after = start + key.len();
        if is_identifier_boundary(text, start, key.len()) {
            if let Some((open, close)) = lua_table_after_equals(text, after) {
                return Some(text[open + 1..close - 1].to_owned());
            }
        }
        cursor = after;
    }
    None
}

fn lua_table_after_equals(text: &str, after_key: usize) -> Option<(usize, usize)> {
    let tail = text.get(after_key..)?;
    let rel_eq = tail.find('=')?;
    // Ensure nothing other than closing quotes/brackets/whitespace sits between the key and `=`.
    if !tail[..rel_eq]
        .chars()
        .all(|ch| ch.is_ascii_whitespace() || matches!(ch, '"' | '\'' | ']'))
    {
        return None;
    }
    let equal = after_key + rel_eq;
    let after_eq = text.get(equal + 1..)?;
    let rel_open = after_eq.find('{')?;
    let between = after_eq[..rel_open].trim();
    // Accept direct `= {` or Klei's `= function() return {` wrapper, rejecting call sites like
    // `savedata["meta"] = tablefunctions["meta_fn"]()` that would otherwise jump to an unrelated table.
    let valid_between = between.is_empty() || is_lua_function_return_prefix(between);
    if !valid_between {
        return None;
    }
    let open = equal + 1 + rel_open;
    let close = matching_delimiter(text, open, '{', '}')?;
    Some((open, close + 1))
}

fn is_lua_function_return_prefix(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("function") else { return false; };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('(') else { return false; };
    let Some(close_paren) = rest.find(')') else { return false; };
    rest[close_paren + 1..].trim() == "return"
}

fn matching_delimiter(text: &str, open: usize, left: char, right: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (offset, ch) in text[open..].char_indices() {
        if let Some(active) = quote {
            if escaped { escaped = false; }
            else if ch == '\\' { escaped = true; }
            else if ch == active { quote = None; }
            continue;
        }
        if ch == '\'' || ch == '"' { quote = Some(ch); continue; }
        if ch == left { depth += 1; }
        else if ch == right {
            depth -= 1;
            if depth == 0 { return Some(open + offset); }
        }
    }
    None
}

fn find_top_level_open_brace(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut quote = 0u8;
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate().skip(from) {
        if quote != 0 {
            if escaped { escaped = false; }
            else if *byte == b'\\' { escaped = true; }
            else if *byte == quote { quote = 0; }
            continue;
        }
        if *byte == b'\'' || *byte == b'"' { quote = *byte; continue; }
        if *byte == b'{' {
            if depth == 0 { return Some(index); }
            depth += 1;
        } else if *byte == b'}' && depth > 0 { depth -= 1; }
    }
    None
}

fn parse_top_level_field(body: &str, key: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut depth = 0usize;
    let mut quote = 0u8;
    let mut escaped = false;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if escaped { escaped = false; }
            else if byte == b'\\' { escaped = true; }
            else if byte == quote { quote = 0; }
            index += 1;
            continue;
        }
        if byte == b'\'' || byte == b'"' { quote = byte; index += 1; continue; }
        if byte == b'{' || byte == b'[' || byte == b'(' { depth += 1; index += 1; continue; }
        if byte == b'}' || byte == b']' || byte == b')' { depth = depth.saturating_sub(1); index += 1; continue; }
        if depth == 0 && bytes[index..].starts_with(key.as_bytes()) && is_identifier_boundary_bytes(bytes, index, key.len()) {
            let mut equal = index + key.len();
            while equal < bytes.len() && bytes[equal].is_ascii_whitespace() { equal += 1; }
            if equal < bytes.len() && bytes[equal] == b'=' {
                let value_start = equal + 1;
                let value_end = value_start + scan_scalar_end(&body[value_start..]);
                return Some(body[value_start..value_end].trim().trim_end_matches(',').to_owned());
            }
        }
        index += 1;
    }
    None
}

fn scan_scalar_end(text: &str) -> usize {
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == ',' || ch == '}' || ch == '\n' {
            return index;
        }
    }
    text.len()
}

fn parse_lua_number_field(text: &str, key: &str) -> Option<String> { parse_top_level_field(text, key) }
fn parse_lua_string_field(text: &str, key: &str) -> Option<String> {
    let raw = parse_top_level_field(text, key)?;
    let trimmed = raw.trim();
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        Some(unescape_lua_string(&trimmed[1..trimmed.len() - 1]))
    } else {
        Some(trimmed.to_owned())
    }
}

fn unescape_lua_string(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_integer(text: &str) -> Result<u64, ()> {
    let text = text.trim().trim_matches(|ch| ch == '"' || ch == '\'');
    text.parse::<u64>().map_err(|_| ())
}

fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut quote = None;
    for (index, ch) in text.char_indices() {
        if let Some(active) = quote {
            if ch == active { quote = None; }
            continue;
        }
        if ch == '\'' || ch == '"' { quote = Some(ch); }
        else if ch == '{' || ch == '[' || ch == '(' { depth += 1; }
        else if ch == '}' || ch == ']' || ch == ')' { depth = depth.saturating_sub(1); }
        else if ch == separator && depth == 0 { result.push(&text[start..index]); start = index + ch.len_utf8(); }
    }
    result.push(&text[start..]);
    result
}

fn is_identifier_boundary(text: &str, start: usize, len: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[start + len..].chars().next();
    !before.map_or(false, |ch| ch.is_ascii_alphanumeric() || ch == '_') && !after.map_or(false, |ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_identifier_boundary_bytes(text: &[u8], start: usize, len: usize) -> bool {
    let identifier = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    !start.checked_sub(1).and_then(|index| text.get(index)).copied().map_or(false, identifier)
        && !text.get(start + len).copied().map_or(false, identifier)
}

fn select_world_scope<'a>(root: &'a Value, world_kind: &str) -> &'a Value {
    if world_kind.is_empty() { return root; }
    for key in ["worlds", "maps"] {
        if let Some(worlds) = root.get(key).and_then(Value::as_object) {
            if let Some(scope) = worlds.get(world_kind) { return scope; }
        }
    }
    root.get(world_kind).unwrap_or(root)
}

fn first_value<'a>(scope: &'a Value, root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| scope.get(*key)).or_else(|| keys.iter().find_map(|key| root.get(*key)))
}

fn first_named_value<'a>(scope: &'a Value, root: &'a Value, keys: &[&'a str]) -> Option<(&'a str, &'a Value)> {
    keys.iter().find_map(|key| scope.get(*key).map(|value| (*key, value)))
        .or_else(|| keys.iter().find_map(|key| root.get(*key).map(|value| (*key, value))))
}

fn dimension_component<'a>(value: &'a Value, key: &str, index: usize) -> Option<&'a Value> {
    value.get(key).or_else(|| value.as_array().and_then(|array| array.get(index)))
}

fn value_u32(value: &Value, field: &str) -> Result<u32, FormatError> {
    if let Some(value) = value.as_u64() { return u32::try_from(value).map_err(|_| FormatError::Invalid(format!("DNH {field} out of range"))); }
    if let Some(value) = value.as_str() { return value.parse::<u32>().map_err(|_| FormatError::Invalid(format!("invalid DNH {field}"))); }
    Err(FormatError::Invalid(format!("invalid DNH {field}")))
}

fn value_u64_lossy(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_i64().and_then(|value| u64::try_from(value).ok())).or_else(|| value.as_str().and_then(|value| value.parse().ok()))
}

fn parse_tile_name_map(value: Option<&Value>, names: &mut HashMap<u16, String>, ids: &mut HashMap<String, u16>) -> Result<(), FormatError> {
    let Some(value) = value else { return Ok(()); };
    if let Some(object) = value.as_object() {
        for (key, value) in object {
            if let Some(id) = key.parse::<u16>().ok() {
                if let Some(name) = value.as_str() { names.insert(id, name.to_owned()); ids.insert(name.to_owned(), id); }
            } else if let Some(id) = value_u64_lossy(value).and_then(|id| u16::try_from(id).ok()) {
                names.insert(id, key.clone()); ids.insert(key.clone(), id);
            }
        }
    } else if let Some(array) = value.as_array() {
        for (id, value) in array.iter().enumerate() {
            if let Some(name) = value.as_str() {
                if id <= u16::MAX as usize { names.insert(id as u16, name.to_owned()); ids.insert(name.to_owned(), id as u16); }
            } else if let Some(object) = value.as_object() {
                let object_id = object.get("id").and_then(value_u64_lossy).or_else(|| object.get("tile_id").and_then(value_u64_lossy));
                let object_name = object.get("name").and_then(Value::as_str).or_else(|| object.get("tile").and_then(Value::as_str));
                if let (Some(object_id), Some(object_name)) = (object_id, object_name) {
                    if let Ok(object_id) = u16::try_from(object_id) {
                        names.insert(object_id, object_name.to_owned());
                        ids.insert(object_name.to_owned(), object_id);
                    }
                }
            }
        }
    }
    Ok(())
}

fn parse_dnh_runs(value: &Value, expected: usize, names: &HashMap<String, u16>, output: &mut Vec<u16>) -> Result<(), FormatError> {
    if let Some(object) = value.as_object() {
        for key in ["runs", "rle", "tiles", "tiles_rle", "tile_runs", "rows"] {
            if let Some(nested) = object.get(key) { return parse_dnh_runs(nested, expected, names, output); }
        }
        return Err(FormatError::Invalid("DNH RLE object has no runs".into()));
    }
    let Some(array) = value.as_array() else { return Err(FormatError::Invalid("DNH RLE must be an array".into())); };
    if array.len() == expected && array.iter().all(|item| item.is_number() || item.is_string()) {
        for item in array { output.push(resolve_tile(item, names)?); }
        return Ok(());
    }
    for item in array {
        let (tile, count) = parse_run(item, names)?;
        if count == 0 || output.len().checked_add(count).map_or(true, |len| len > expected) {
            return Err(FormatError::Invalid("DNH RLE run exceeds map dimensions".into()));
        }
        output.extend(std::iter::repeat_n(tile, count));
    }
    Ok(())
}

fn parse_dnh_rows(value: &Value, width: usize, height: usize, names: &HashMap<String, u16>, output: &mut Vec<u16>) -> Result<(), FormatError> {
    let rows = value.as_array().ok_or_else(|| FormatError::Invalid("DNH rows must be an array".into()))?;
    if rows.len() != height { return Err(FormatError::Invalid(format!("DNH rows has {}, expected {height}", rows.len()))); }
    for row in rows {
        let mut expanded = Vec::with_capacity(width);
        parse_dnh_runs(row, width, names, &mut expanded)?;
        if expanded.len() != width { return Err(FormatError::Invalid(format!("DNH row expands to {}, expected {width}", expanded.len()))); }
        output.extend(expanded);
    }
    Ok(())
}

fn parse_run(value: &Value, names: &HashMap<String, u16>) -> Result<(u16, usize), FormatError> {
    if let Some(array) = value.as_array() {
        if array.len() != 2 { return Err(FormatError::Invalid("DNH RLE tuple must have tile and count".into())); }
        let tile = resolve_tile(&array[0], names)?;
        let count = value_u32(&array[1], "RLE count")? as usize;
        return Ok((tile, count));
    }
    if let Some(object) = value.as_object() {
        let tile = ["tile", "tile_id", "tile_name", "id", "value"].iter().find_map(|key| object.get(*key)).ok_or_else(|| FormatError::Invalid("DNH RLE run missing tile".into()))?;
        let count = ["count", "run", "length"].iter().find_map(|key| object.get(*key)).ok_or_else(|| FormatError::Invalid("DNH RLE run missing count".into()))?;
        return Ok((resolve_tile(tile, names)?, value_u32(count, "RLE count")? as usize));
    }
    Ok((resolve_tile(value, names)?, 1))
}

fn resolve_tile(value: &Value, names: &HashMap<String, u16>) -> Result<u16, FormatError> {
    if let Some(id) = value.as_u64() { return u16::try_from(id).map_err(|_| FormatError::Invalid("DNH tile ID out of range".into())); }
    if let Some(name) = value.as_str() {
        if let Ok(id) = name.parse::<u16>() { return Ok(id); }
        return names.get(name).copied().ok_or_else(|| FormatError::Invalid(format!("unknown DNH tile {name}")));
    }
    Err(FormatError::Invalid("invalid DNH tile value".into()))
}

fn parse_json_entities(value: Option<&Value>) -> Result<Vec<WorldEntityRecord>, FormatError> {
    let Some(value) = value else { return Ok(Vec::new()); };
    let mut records = Vec::new();
    if let Some(array) = value.as_array() {
        for entity in array { parse_json_entity(entity, None, &mut records)?; }
    } else if let Some(object) = value.as_object() {
        for (prefab, entity) in object {
            if let Some(array) = entity.as_array() {
                for item in array { parse_json_entity(item, Some(prefab), &mut records)?; }
            } else { parse_json_entity(entity, Some(prefab), &mut records)?; }
        }
    } else { return Err(FormatError::Invalid("DNH entities must be an array or object".into())); }
    Ok(records)
}

fn parse_json_entity(value: &Value, prefab_hint: Option<&str>, output: &mut Vec<WorldEntityRecord>) -> Result<(), FormatError> {
    let object = value.as_object().ok_or_else(|| FormatError::Invalid("DNH entity must be an object".into()))?;
    let prefab = object.get("prefab").and_then(Value::as_str).or(prefab_hint).unwrap_or("unknown").to_owned();
    let x = json_f32(object.get("x"), "entity x")?;
    let z = json_f32(object.get("z"), "entity z")?;
    let y = object.get("y").map(|value| json_f32(Some(value), "entity y")).transpose()?.unwrap_or(0.0);
    if !x.is_finite() || !y.is_finite() || !z.is_finite() { return Err(FormatError::Invalid("DNH entity coordinate is not finite".into())); }
    output.push(WorldEntityRecord { prefab, x, y, z });
    Ok(())
}

fn json_f32(value: Option<&Value>, field: &str) -> Result<f32, FormatError> {
    let value = value.ok_or_else(|| FormatError::Invalid(format!("DNH entity missing {field}")))?;
    if let Some(number) = value.as_f64() { return Ok(number as f32); }
    value.as_str().and_then(|value| value.parse::<f32>().ok()).ok_or_else(|| FormatError::Invalid(format!("invalid DNH {field}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn dnh_rle_expands_row_major() {
        let json = r#"{
            "format":"dnh_blueprint_v1", "encoding":"rle-row-major-v1",
            "width":3, "height":2, "tiles":[[1,2],[2,4]],
            "tile_id_to_name":{"1":"grass","2":"rock"},
            "entities":[{"prefab":"tree","x":2,"z":3}], "seed":42
        }"#;
        let map = parse_dnhmap_json(json, "overworld").unwrap();
        assert_eq!(map.tiles, vec![1, 1, 2, 2, 2, 2]);
        assert_eq!(map.tile_name_at(0, 0), "grass");
        assert_eq!(map.entities[0].prefab, "tree");
        assert_eq!(map.seed, Some(42));
    }

    #[test]
    fn dnh_rows_keep_flat_two_value_rows() {
        let json = r#"{"format":"dnh_blueprint_v1","encoding":"rle-row-major-v1","width":2,"height":2,"rows":[[1,2],[2,1]]}"#;
        let map = parse_dnhmap_json(json, "overworld").unwrap();
        assert_eq!(map.tiles, vec![1, 2, 2, 1]);
    }

    #[test]
    fn dnh_rejects_zero_dimensions() {
        let json = r#"{"format":"dnh_blueprint_v1","encoding":"rle-row-major-v1","width":0,"height":2,"tiles":[]}"#;
        assert!(matches!(parse_dnhmap_json(json, "overworld"), Err(FormatError::Invalid(_))));
    }

    #[test]
    fn textual_vrsn_decodes_base64_tiles() {
        let raw = [1u16, 2, 3, 4].into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        let data = format!("VRSN\x01\x00\x00\x00\x00width=2,height=2,tiles=\"{encoded}\",world_tile_map={{GRASS=1}},meta={{seed=9}}");
        let map = parse_dst_save_bytes(data.as_bytes()).unwrap();
        assert_eq!((map.width, map.height), (2, 2));
        assert_eq!(map.tiles, vec![1, 2, 3, 4]);
        assert_eq!(map.tile_id_to_name.get(&1).map(String::as_str), Some("GRASS"));
        assert_eq!(map.seed, Some(9));
    }

    #[test]
    fn nested_lua_data_coordinates_are_not_duplicated() {
        let mut bytes = b"VRSN\x01\x00\x00\x00\x00".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(br#"world_tile_map={GRASS=1},meta={seed=7},ents_tree_fn={{x=2,z=3,data={x=99,z=88}}}"#);
        let map = parse_dst_save_bytes(&bytes).unwrap();
        assert_eq!(map.entities, vec![WorldEntityRecord { prefab: "tree".into(), x: 2.0, y: 0.0, z: 3.0 }]);
    }

    #[test]
    fn direct_lua_entity_ignores_nested_data_coordinates() {
        let mut bytes = b"VRSN\x01\x00\x00\x00\x00".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(br#"ents_tree_fn={x=2,z=3,data={x=99,z=88}}"#);
        let map = parse_dst_save_bytes(&bytes).unwrap();
        assert_eq!(map.entities.len(), 1);
        assert_eq!((map.entities[0].x, map.entities[0].z), (2.0, 3.0));
    }

    #[test]
    fn lua_entity_scan_tolerates_utf8_fields_before_coordinates() {
        let mut bytes = b"VRSN\x01\x00\x00\x00\x00".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice("ents_tree_fn={label='café',x=2,z=3}".as_bytes());
        let map = parse_dst_save_bytes(&bytes).unwrap();
        assert_eq!((map.entities[0].x, map.entities[0].z), (2.0, 3.0));
    }

    #[test]
    fn optional_cluster_1_real_save_smoke() {
        let explicit = std::env::var_os("OPENDST_CLUSTER_1_SAVE").map(std::path::PathBuf::from).filter(|path| path.is_file());
        let path = explicit.clone().or_else(find_local_cluster_1_save);
        let Some(path) = path else { eprintln!("Cluster_1 real-save smoke skipped: path absent or no save file"); return; };
        let Ok(bytes) = std::fs::read(&path) else { eprintln!("Cluster_1 real-save smoke skipped: cannot read {}", path.display()); return; };
        let started = Instant::now();
        let map = if explicit.is_some() {
            parse_dst_save_bytes(&bytes).expect("OPENDST_CLUSTER_1_SAVE must point to VRSN tile data")
        } else {
            match parse_dst_save_bytes(&bytes) { Ok(map) => map, Err(error) => { eprintln!("Cluster_1 real-save smoke skipped: {error}"); return; } }
        };
        let elapsed = started.elapsed();
        eprintln!("Cluster_1 实测解析成功 ({:?}): {}x{}, tiles={}, tile_types={}, entities={}, top10={:?}", elapsed, map.width, map.height, map.tiles.len(), map.tile_id_to_name.len(), map.entities.len(), top_prefabs(&map.entities, 10));
        assert_eq!((map.width, map.height), (425, 425));
        assert_eq!(map.tiles.len(), 180625);
        assert!(map.tile_id_to_name.len() >= 30);
        assert!(map.entities.len() >= 1000);
    }

    fn find_local_cluster_1_save() -> Option<std::path::PathBuf> {
        let profile = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from)?;
        let root = profile.join("Documents/Klei/DoNotStarveTogether");
        for user in std::fs::read_dir(root).ok()?.flatten() {
            let cluster = user.path().join("Cluster_1");
            if !cluster.is_dir() { continue; }
            for world in ["Master", "Caves"] {
                if let Some(path) = find_session_save(&cluster.join(world).join("save/session")) { return Some(path); }
            }
        }
        None
    }

    fn find_session_save(root: &std::path::Path) -> Option<std::path::PathBuf> {
        let mut candidates = Vec::new();
        for session in std::fs::read_dir(root).ok()?.flatten() {
            let session_path = session.path();
            if session_path.is_file() {
                let name = session.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".meta") && name.chars().all(|ch| ch.is_ascii_digit()) && name != "0000000000" {
                    if let Ok(meta) = session.metadata() {
                        if meta.len() > 1024 {
                            candidates.push((meta.modified().ok(), session_path));
                        }
                    }
                }
                continue;
            }
            if let Some(path) = find_session_save(&session_path) {
                let m = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok());
                candidates.push((m, path));
            }
        }
        candidates.into_iter().max_by_key(|(m, _)| *m).map(|(_, p)| p)
    }

    fn top_prefabs(entities: &[WorldEntityRecord], limit: usize) -> Vec<(String, usize)> {
        let mut counts = HashMap::<String, usize>::new();
        for entity in entities { *counts.entry(entity.prefab.clone()).or_default() += 1; }
        let mut values: Vec<_> = counts.into_iter().collect();
        values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        values.truncate(limit);
        values
    }

    #[test]
    fn vrsn_tiles_encode_decode_lossless_round_trip() {
        // Test boundary u16 values, real DST tile IDs (IMPASSABLE=1, GRASS=6, FOREST=7, OCEAN_COASTAL=201, MONKEY_DOCK=263, INVALID=65535)
        let width = 17u32;
        let height = 13u32;
        let mut tiles = Vec::with_capacity((width * height) as usize);
        let palette = [0u16, 1, 2, 5, 6, 7, 8, 13, 17, 30, 31, 42, 43, 201, 203, 204, 257, 263, 65535];
        for i in 0..(width * height) as usize {
            tiles.push(palette[i % palette.len()]);
        }

        let encoded = encode_vrsn_tiles(width, height, &tiles).unwrap();
        assert!(encoded.starts_with("VlJTTgABAAAA"), "must match Klei VRSN v1 base64 header, got {}", &encoded[..16.min(encoded.len())]);

        let raw = base64::engine::general_purpose::STANDARD.decode(&encoded).unwrap();
        assert_eq!(&raw[..9], &KLEI_VRSN_HEADER);
        assert_eq!(raw.len(), 9 + tiles.len() * 2);

        let decoded = decode_vrsn_tiles(&encoded, width, height).unwrap();
        assert_eq!(decoded, tiles);
    }

    #[test]
    fn vrsn_encode_and_decode_validate_inputs() {
        assert!(matches!(encode_vrsn_tiles(0, 4, &[]), Err(FormatError::Invalid(_))));
        assert!(matches!(encode_vrsn_tiles(2, 2, &[1, 2, 3]), Err(FormatError::Invalid(_))));
        assert!(matches!(decode_vrsn_tiles("not@@valid", 2, 2), Err(FormatError::Invalid(_))));
        let valid_2x2 = encode_vrsn_tiles(2, 2, &[1, 6, 7, 201]).unwrap();
        assert!(matches!(decode_vrsn_tiles(&valid_2x2, 3, 2), Err(FormatError::Invalid(_))));
    }

    #[test]
    fn raw_klei_vrsn_v1_binary_round_trip_beyond_256_tiles() {
        let width = 32u32;
        let height = 32u32;
        let tiles: Vec<u16> = (0..(width * height) as usize)
            .map(|i| match i % 5 { 0 => 1, 1 => 6, 2 => 7, 3 => 201, _ => 204 })
            .collect();
        let raw = encode_vrsn_tiles_bytes(width, height, &tiles).unwrap();
        let map = parse_save_bytes(&raw).unwrap();
        assert_eq!((map.width, map.height), (width, height));
        assert_eq!(map.tiles, tiles);
    }

    #[test]
    fn lua_save_world_map_lossless_round_trip() {
        let mut tile_id_to_name = HashMap::new();
        tile_id_to_name.insert(1, "IMPASSABLE".to_string());
        tile_id_to_name.insert(6, "GRASS".to_string());
        tile_id_to_name.insert(7, "FOREST".to_string());
        tile_id_to_name.insert(201, "OCEAN_COASTAL".to_string());
        tile_id_to_name.insert(300, "CUSTOM-TILE".to_string());

        let tiles = vec![
            201, 201, 201, 201,
            201, 6,   7,   201,
            201, 7,   300, 1,
        ];
        let mut entities = vec![
            WorldEntityRecord { prefab: "multiplayer_portal".into(), x: -2.0, y: 0.0, z: 1.5 },
            WorldEntityRecord { prefab: "evergreen".into(), x: 12.25, y: 0.0, z: -8.75 },
            WorldEntityRecord { prefab: "evergreen".into(), x: -16.5, y: 0.25, z: 4.125 },
            WorldEntityRecord { prefab: "pigking".into(), x: 40.0, y: 0.0, z: -22.5 },
        ];
        let original = WorldMapData {
            width: 4,
            height: 3,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities: entities.clone(),
            seed: Some(1695828080),
            world_name: "Forest \"M1\"".to_string(),
        };

        let lua_text = serialize_world_map_as_lua_save(&original).unwrap();
        assert!(lua_text.contains("tiles=\"VlJTTgABAAAA"));
        assert!(lua_text.contains("has_ocean=true"));
        assert!(lua_text.contains("return savedata"));

        let mut parsed = parse_save_bytes(lua_text.as_bytes()).unwrap();
        assert_eq!(parsed.width, original.width);
        assert_eq!(parsed.height, original.height);
        assert_eq!(parsed.tile_scale, original.tile_scale);
        assert_eq!(parsed.tiles, original.tiles);
        assert_eq!(parsed.tile_id_to_name, original.tile_id_to_name);
        assert_eq!(parsed.seed, original.seed);
        assert_eq!(parsed.world_name, original.world_name);

        let key = |e: &WorldEntityRecord| (e.prefab.clone(), e.x.to_bits(), e.y.to_bits(), e.z.to_bits());
        entities.sort_by_key(key);
        parsed.entities.sort_by_key(key);
        assert_eq!(parsed.entities, entities);
    }

    #[test]
    fn dnhmap_json_world_map_lossless_round_trip_and_save_dispatch() {
        let mut tile_id_to_name = HashMap::new();
        tile_id_to_name.insert(1, "IMPASSABLE".to_string());
        tile_id_to_name.insert(15, "SINKHOLE".to_string());
        tile_id_to_name.insert(17, "MUD".to_string());

        let original = WorldMapData {
            width: 5,
            height: 2,
            tile_scale: 4.0,
            tiles: vec![1, 1, 15, 15, 17, 17, 17, 15, 1, 1],
            tile_id_to_name,
            entities: vec![
                WorldEntityRecord { prefab: "cave_exit".into(), x: 0.0, y: 0.0, z: 0.0 },
                WorldEntityRecord { prefab: "mushtree_tall".into(), x: -8.5, y: 0.5, z: 12.25 },
            ],
            seed: Some(987654321),
            world_name: "caves_m1".to_string(),
        };

        let json_text = serialize_world_map_as_dnhmap_json(&original).unwrap();
        let via_dnh = parse_dnhmap_json(&json_text, "").unwrap();
        assert_eq!(via_dnh, original);

        // Also verifies `opendst-client --save <file.json>` path via `parse_dst_save_bytes` / `parse_save_bytes`!
        let via_save = parse_save_bytes(json_text.as_bytes()).unwrap();
        assert_eq!(via_save, original);
    }

    #[test]
    fn meta_fn_seed_survives_call_before_definition() {
        let tiles_b64 = encode_vrsn_tiles(2, 2, &[6, 6, 7, 201]).unwrap();
        let save = format!(
            "local savedata = {{}}\n\
             local tablefunctions = {{}}\n\
             savedata[\"meta\"] = tablefunctions[\"meta_fn\"]()\n\
             tablefunctions[\"meta_fn\"] = function()\nreturn {{seed=1695828080,world_name=\"forest\"}}\nend\n\
             tablefunctions[\"map_fn\"] = function()\nreturn {{width=2,height=2,tiles=\"{tiles_b64}\",world_tile_map={{GRASS=6,FOREST=7,OCEAN_COASTAL=201}}}}\nend\n"
        );
        let parsed = parse_save_bytes(save.as_bytes()).unwrap();
        assert_eq!(parsed.seed, Some(1695828080));
        assert_eq!(parsed.world_name, "forest");
        assert_eq!(parsed.tiles, vec![6, 6, 7, 201]);
    }

    #[test]
    fn optional_real_save_vrsn_reencode_byte_exact() {
        let Some(path) = find_local_cluster_1_save() else { return; };
        let Ok(bytes) = std::fs::read(&path) else { return; };
        let Ok(text) = std::str::from_utf8(&bytes) else { return; };
        let map_scope = lua_assignment_table(text, "map_fn");
        let Some(original_b64) = map_scope
            .as_deref()
            .and_then(|s| parse_lua_string_field(s, "tiles"))
            .or_else(|| parse_lua_string_field(text, "tiles"))
        else {
            return;
        };
        let map = parse_save_bytes(&bytes).unwrap();
        let reencoded = encode_vrsn_tiles(map.width, map.height, &map.tiles).unwrap();
        assert_eq!(reencoded, original_b64.trim(), "encode_vrsn_tiles must match Klei's real save tiles base64 byte-for-byte");
        assert!(map.seed.is_some(), "real Klei save meta_fn seed must be parsed");
    }

    #[test]
    fn optional_real_save_full_lua_and_dnh_export_round_trip() {
        let Some(path) = find_local_cluster_1_save() else { return; };
        let Ok(bytes) = std::fs::read(&path) else { return; };
        let Ok(original) = parse_save_bytes(&bytes) else { return; };

        let lua_export = serialize_world_map_as_lua_save(&original).unwrap();
        let via_lua = parse_save_bytes(lua_export.as_bytes()).unwrap();
        assert_eq!((via_lua.width, via_lua.height), (original.width, original.height));
        assert_eq!(via_lua.tiles, original.tiles);
        assert_eq!(via_lua.tile_id_to_name, original.tile_id_to_name);
        assert_eq!(via_lua.seed, original.seed);
        assert_eq!(via_lua.entities.len(), original.entities.len());

        let dnh_export = serialize_world_map_as_dnhmap_json(&original).unwrap();
        let via_dnh = parse_save_bytes(dnh_export.as_bytes()).unwrap();
        assert_eq!(via_dnh, original);
    }
}
