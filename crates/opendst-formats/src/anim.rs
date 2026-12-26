use std::collections::HashMap;
use std::io::{Cursor, Read};

use crate::{ktex, FormatError};

/// Lowercase-ASCII sdbm hash used by Klei asset tables.
pub fn klei_hash(value: &str) -> u32 {
    value.bytes().fold(0u32, |hash, byte| {
        let c = byte.to_ascii_lowercase() as u32;
        c.wrapping_add(hash.wrapping_shl(6))
            .wrapping_add(hash.wrapping_shl(16))
            .wrapping_sub(hash)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BuildVertex {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub u: f32,
    pub v: f32,
    /// Atlas index is stored in the sixth vertex component in BILD v6.
    pub w: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuildSymbolFrame {
    pub frame_num: u32,
    pub duration: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub vb_start: u32,
    pub num_verts: u32,
}

/// Compatibility name for callers that used the shorter frame type.
pub type BuildFrame = BuildSymbolFrame;

#[derive(Debug, Clone, PartialEq)]
pub struct BuildSymbol {
    pub name: String,
    pub hash: u32,
    pub frames: Vec<BuildSymbolFrame>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KleiBuild {
    pub version: u32,
    pub symbols: Vec<BuildSymbol>,
    pub vertices: Vec<BuildVertex>,
    pub atlases: Vec<String>,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AnimElement {
    pub symbol_hash: u32,
    pub frame_num: u32,
    pub folder_hash: u32,
    pub m_a: f32,
    pub m_b: f32,
    pub m_c: f32,
    pub m_d: f32,
    pub m_tx: f32,
    pub m_ty: f32,
    /// Painter depth order (`z`), final f32 in Klei's 40-byte ANIM v4 element record.
    pub z: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnimFrame {
    pub bbox: [f32; 4],
    /// Event hashes; names can be resolved through `KleiAnimBank::hash_strings`.
    pub events: Vec<u32>,
    pub elements: Vec<AnimElement>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimClip {
    pub name: String,
    pub facing_byte: u8,
    pub root_hash: u32,
    pub fps: f32,
    pub frames: Vec<AnimFrame>,
}

pub type KleiAnimClip = AnimClip;

#[derive(Debug, Clone, PartialEq)]
pub struct KleiAnimBank {
    pub version: u32,
    pub clips: Vec<AnimClip>,
    pub hash_strings: HashMap<u32, String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedVertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub atlas_index: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadedAnimZip {
    pub build: Option<KleiBuild>,
    pub bank: Option<KleiAnimBank>,
    pub textures: Vec<ktex::DecodedImage>,
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self { Self { data, offset: 0 } }
    fn remaining(&self) -> usize { self.data.len().saturating_sub(self.offset) }
    fn take(&mut self, size: usize, what: &'static str) -> Result<&'a [u8], FormatError> {
        let end = self.offset.checked_add(size).ok_or_else(|| FormatError::Invalid("binary offset overflow".into()))?;
        let bytes = self.data.get(self.offset..end).ok_or(FormatError::UnexpectedEof(what))?;
        self.offset = end;
        Ok(bytes)
    }
    fn u8(&mut self, what: &'static str) -> Result<u8, FormatError> { Ok(self.take(1, what)?[0]) }
    fn u32(&mut self, what: &'static str) -> Result<u32, FormatError> { Ok(u32::from_le_bytes(self.take(4, what)?.try_into().expect("checked length"))) }
    fn f32(&mut self, what: &'static str) -> Result<f32, FormatError> { Ok(f32::from_le_bytes(self.take(4, what)?.try_into().expect("checked length"))) }
    fn string(&mut self) -> Result<String, FormatError> {
        let length = self.u32("string length")? as usize;
        let bytes = self.take(length, "string bytes")?;
        String::from_utf8(bytes.to_vec()).map_err(|_| FormatError::Invalid("non-UTF-8 asset string".into()))
    }
    fn count(&mut self, what: &'static str, minimum_record: usize) -> Result<usize, FormatError> {
        let count = self.u32(what)? as usize;
        if minimum_record != 0 && count > self.remaining() / minimum_record {
            return Err(FormatError::Invalid(format!("impossible {what}")));
        }
        Ok(count)
    }
}

fn finite(values: &[f32], what: &str) -> Result<(), FormatError> {
    if values.iter().all(|value| value.is_finite()) { Ok(()) } else { Err(FormatError::Invalid(format!("non-finite {what}"))) }
}

/// Parse the actual BILD v6 stream layout: symbol/frame tables, 24-byte
/// vertices, then a hash/string table.  The second header word is retained as
/// the producer's total-frame counter and is intentionally not used for trust.
pub fn parse_build_bin(data: &[u8]) -> Result<KleiBuild, FormatError> {
    let mut reader = Reader::new(data);
    if reader.take(4, "BILD magic")? != b"BILD" { return Err(FormatError::Invalid("missing BILD magic".into())); }
    let version = reader.u32("BILD version")?;
    if version != 6 { return Err(FormatError::Unsupported(format!("BILD version {version}"))); }
    let symbol_count = reader.count("BILD symbol count", 8)?;
    let _total_frames = reader.u32("BILD total frame count")?;
    let name = reader.string()?;
    let atlas_count = reader.count("BILD atlas count", 4)?;
    let mut atlases = Vec::with_capacity(atlas_count);
    for _ in 0..atlas_count { atlases.push(reader.string()?); }

    let mut symbols = Vec::with_capacity(symbol_count);
    for _ in 0..symbol_count {
        let hash = reader.u32("BILD symbol hash")?;
        let frame_count = reader.count("BILD symbol frame count", 32)?;
        let mut frames = Vec::with_capacity(frame_count);
        for _ in 0..frame_count {
            let frame = BuildSymbolFrame {
                frame_num: reader.u32("BILD frame number")?,
                duration: reader.u32("BILD frame duration")?,
                x: reader.f32("BILD frame x")?,
                y: reader.f32("BILD frame y")?,
                width: reader.f32("BILD frame width")?,
                height: reader.f32("BILD frame height")?,
                vb_start: reader.u32("BILD vertex-buffer start")?,
                num_verts: reader.u32("BILD vertex count")?,
            };
            finite(&[frame.x, frame.y, frame.width, frame.height], "BILD frame")?;
            let end = (frame.vb_start as usize).checked_add(frame.num_verts as usize).ok_or_else(|| FormatError::Invalid("BILD vertex range overflow".into()))?;
            if end > 100_000_000 { return Err(FormatError::Invalid("BILD vertex range is unreasonable".into())); }
            frames.push(frame);
        }
        symbols.push(BuildSymbol { name: String::new(), hash, frames });
    }

    let vertex_count = reader.count("BILD vertex count", 24)?;
    let mut vertices = Vec::with_capacity(vertex_count);
    for _ in 0..vertex_count {
        let vertex = BuildVertex { x: reader.f32("BILD vertex x")?, y: reader.f32("BILD vertex y")?, z: reader.f32("BILD vertex z")?, u: reader.f32("BILD vertex u")?, v: reader.f32("BILD vertex v")?, w: reader.f32("BILD vertex atlas")? };
        finite(&[vertex.x, vertex.y, vertex.z, vertex.u, vertex.v, vertex.w], "BILD vertex")?;
        vertices.push(vertex);
    }

    let hash_count = reader.count("BILD hash table count", 8)?;
    let mut names = HashMap::with_capacity(hash_count);
    for _ in 0..hash_count {
        let hash = reader.u32("BILD hash")?;
        let value = reader.string()?;
        names.insert(hash, value);
    }
    if reader.offset != data.len() { return Err(FormatError::Invalid("trailing BILD bytes".into())); }
    for symbol in &mut symbols {
        if let Some(value) = names.get(&symbol.hash) { symbol.name = value.clone(); }
    }
    Ok(KleiBuild { version, symbols, vertices, atlases, name })
}

/// Parse ANIM v4: global counters, inline clip names, bbox/event lists, fixed
/// 40-byte element records, and a trailing hash/string table.
pub fn parse_anim_bin(data: &[u8]) -> Result<KleiAnimBank, FormatError> {
    let mut reader = Reader::new(data);
    if reader.take(4, "ANIM magic")? != b"ANIM" { return Err(FormatError::Invalid("missing ANIM magic".into())); }
    let version = reader.u32("ANIM version")?;
    if version != 4 { return Err(FormatError::Unsupported(format!("ANIM version {version}"))); }
    let _total_frames = reader.u32("ANIM total frame count")?;
    let _total_elements = reader.u32("ANIM total element count")?;
    let _reserved = reader.u32("ANIM reserved header")?;
    let clip_count = reader.count("ANIM clip count", 17)?;
    let mut clips = Vec::with_capacity(clip_count);
    for _ in 0..clip_count {
        let name = reader.string()?;
        let facing_byte = reader.u8("ANIM facing")?;
        let root_hash = reader.u32("ANIM root hash")?;
        let fps = reader.f32("ANIM fps")?;
        finite(&[fps], "ANIM fps")?;
        let frame_count = reader.count("ANIM frame count", 24)?;
        let mut frames = Vec::with_capacity(frame_count);
        for _ in 0..frame_count {
            let bbox = [reader.f32("ANIM bbox x1")?, reader.f32("ANIM bbox y1")?, reader.f32("ANIM bbox x2")?, reader.f32("ANIM bbox y2")?];
            finite(&bbox, "ANIM bbox")?;
            let event_count = reader.count("ANIM event count", 4)?;
            let mut events = Vec::with_capacity(event_count);
            for _ in 0..event_count { events.push(reader.u32("ANIM event hash")?); }
            let element_count = reader.count("ANIM element count", 40)?;
            let mut elements = Vec::with_capacity(element_count);
            for _ in 0..element_count {
                let symbol_hash = reader.u32("ANIM element symbol hash")?;
                let frame_num = reader.u32("ANIM element frame number")?;
                let folder_hash = reader.u32("ANIM element folder hash")?;
                let m_a = reader.f32("ANIM matrix a")?;
                let m_b = reader.f32("ANIM matrix b")?;
                let m_c = reader.f32("ANIM matrix c")?;
                let m_d = reader.f32("ANIM matrix d")?;
                let m_tx = reader.f32("ANIM matrix tx")?;
                let m_ty = reader.f32("ANIM matrix ty")?;
                let z = reader.f32("ANIM element z")?;
                elements.push(AnimElement { symbol_hash, frame_num, folder_hash, m_a, m_b, m_c, m_d, m_tx, m_ty, z });
            }
            frames.push(AnimFrame { bbox, events, elements });
        }
        clips.push(AnimClip { name, facing_byte, root_hash, fps, frames });
    }
    let hash_count = reader.count("ANIM hash table count", 8)?;
    let mut hash_strings = HashMap::with_capacity(hash_count);
    for _ in 0..hash_count {
        let hash = reader.u32("ANIM hash")?;
        let value = reader.string()?;
        hash_strings.insert(hash, value);
    }
    if reader.offset != data.len() { return Err(FormatError::Invalid("trailing ANIM bytes".into())); }
    Ok(KleiAnimBank { version, clips, hash_strings })
}

pub fn find_clip<'a>(bank: &'a KleiAnimBank, name: &str, preferred_facing: u8) -> Option<&'a KleiAnimClip> {
    bank.clips.iter().find(|clip| clip.name == name && (preferred_facing == 0xff || clip.facing_byte & preferred_facing != 0))
        .or_else(|| bank.clips.iter().find(|clip| clip.name == name))
}

/// Evaluate one ANIM frame into a flat vertex list, sorted back-to-front by Klei z (descending: larger z = back, smaller z = front).
pub fn evaluate_frame(clip: &AnimClip, frame_idx: usize, build: &KleiBuild, symbol_overrides: &[(u32, String)]) -> Vec<EvaluatedVertex> {
    if clip.frames.is_empty() { return Vec::new(); }
    let frame = &clip.frames[frame_idx % clip.frames.len()];
    let mut elements = frame.elements.iter().collect::<Vec<_>>();
    elements.sort_by(|left, right| right.z.total_cmp(&left.z));
    let mut output = Vec::new();
    for element in elements {
        let symbol = symbol_overrides.iter().find(|(hash, _)| *hash == element.symbol_hash)
            .and_then(|(_, name)| build.symbols.iter().find(|symbol| symbol.name == *name))
            .or_else(|| build.symbols.iter().find(|symbol| symbol.hash == element.symbol_hash));
        let Some(symbol) = symbol else { continue; };
        // Skip Klei default-hidden layers (hat-squished head/hair, mouseover masks, baked static snow/shadow)
        if matches!(
            symbol.name.as_str(),
            "headbase_hat" | "hair_hat" | "snow" | "mouseover" | "legs_mouseover" | "shadow"
        ) {
            continue;
        }
        let symbol_frame = symbol.frames.iter().find(|candidate| {
            let duration = candidate.duration.max(1);
            candidate.frame_num <= element.frame_num && element.frame_num < candidate.frame_num.saturating_add(duration)
        }).or_else(|| symbol.frames.first());
        let Some(symbol_frame) = symbol_frame else { continue; };
        let start = symbol_frame.vb_start as usize;
        let end = start.checked_add(symbol_frame.num_verts as usize);
        let Some(end) = end else { continue; };
        let Some(vertices) = build.vertices.get(start..end) else { continue; };
        for vertex in vertices {
            output.push(EvaluatedVertex {
                x: element.m_a * vertex.x + element.m_b * vertex.y + element.m_tx,
                y: -(element.m_c * vertex.x + element.m_d * vertex.y + element.m_ty),
                u: vertex.u,
                v: 1.0 - vertex.v,
                atlas_index: vertex.w.max(0.0).round() as u32,
            });
        }
    }
    output
}

pub const MAX_ANIM_ZIP_ENTRIES: usize = 64;
pub const MAX_ANIM_ZIP_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_ANIM_ZIP_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

pub fn load_anim_zip(data: &[u8]) -> Result<LoadedAnimZip, FormatError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data))?;
    if archive.len() > MAX_ANIM_ZIP_ENTRIES {
        return Err(FormatError::Invalid(format!(
            "anim zip entry count {} exceeds limit {MAX_ANIM_ZIP_ENTRIES}",
            archive.len()
        )));
    }
    let mut entries = HashMap::<String, Vec<u8>>::new();
    let mut total_bytes = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        if entry.size() > MAX_ANIM_ZIP_ENTRY_BYTES {
            return Err(FormatError::Invalid(format!(
                "anim zip entry '{}' declared size {} exceeds limit {MAX_ANIM_ZIP_ENTRY_BYTES}",
                entry.name(),
                entry.size()
            )));
        }
        let key = entry.name().rsplit('/').next().unwrap_or(entry.name()).to_ascii_lowercase();
        let mut bytes = Vec::new();
        entry
            .take(MAX_ANIM_ZIP_ENTRY_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_ANIM_ZIP_ENTRY_BYTES {
            return Err(FormatError::Invalid(format!(
                "anim zip entry '{key}' decompressed size exceeds limit {MAX_ANIM_ZIP_ENTRY_BYTES}"
            )));
        }
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > MAX_ANIM_ZIP_TOTAL_BYTES {
            return Err(FormatError::Invalid(format!(
                "anim zip total decompressed size {total_bytes} exceeds limit {MAX_ANIM_ZIP_TOTAL_BYTES}"
            )));
        }
        entries.insert(key, bytes);
    }
    let build = entries.iter().find(|(name, _)| name.as_str() == "build.bin").map(|(_, bytes)| parse_build_bin(bytes)).transpose()?;
    let bank = entries.iter().find(|(name, _)| name.as_str() == "anim.bin").map(|(_, bytes)| parse_anim_bin(bytes)).transpose()?;
    let mut textures = Vec::new();
    if let Some(build) = &build {
        for atlas in &build.atlases {
            let basename = atlas.rsplit('/').next().unwrap_or(atlas).to_ascii_lowercase();
            let key = if basename.ends_with(".tex") { basename } else { format!("{basename}.tex") };
            if let Some(bytes) = entries.get(&key) { textures.push(ktex::decode_mip0(bytes, true)?.0); }
        }
    }
    Ok(LoadedAnimZip { build, bank, textures })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn sdbm_hash_lowercases_ascii() {
        assert_eq!(klei_hash("ABC"), klei_hash("abc"));
        assert_eq!(klei_hash("abc"), 807_794_786);
    }

    #[test]
    fn clip_selection_prefers_facing_then_falls_back() {
        let clip = |facing| AnimClip { name: "idle".into(), facing_byte: facing, root_hash: 0, fps: 30.0, frames: vec![] };
        let bank = KleiAnimBank { version: 4, clips: vec![clip(1), clip(2)], hash_strings: HashMap::new() };
        assert_eq!(find_clip(&bank, "idle", 2).unwrap().facing_byte, 2);
        assert_eq!(find_clip(&bank, "idle", 0xff).unwrap().facing_byte, 1);
        assert_eq!(find_clip(&bank, "idle", 4).unwrap().facing_byte, 1);
    }

    #[test]
    fn evaluates_z_order_frame_range_and_flip() {
        let build = KleiBuild { version: 6, name: "x".into(), atlases: vec![], symbols: vec![BuildSymbol { name: "body".into(), hash: 7, frames: vec![BuildSymbolFrame { frame_num: 4, duration: 0, x: 0.0, y: 0.0, width: 1.0, height: 1.0, vb_start: 0, num_verts: 3 }] }], vertices: vec![BuildVertex { x: 2.0, y: 3.0, z: 0.0, u: 0.25, v: 0.4, w: 1.6 }; 3] };
        let clip = AnimClip { name: "idle".into(), facing_byte: 1, root_hash: 0, fps: 30.0, frames: vec![AnimFrame { bbox: [0.0; 4], events: vec![], elements: vec![AnimElement { symbol_hash: 7, frame_num: 8, folder_hash: 0, m_a: 1.0, m_b: 0.0, m_c: 0.0, m_d: 1.0, m_tx: 4.0, m_ty: 5.0, z: 2.0 }] }] };
        let output = evaluate_frame(&clip, 9, &build, &[]);
        assert_eq!(output.len(), 3);
        assert_eq!(output[0], EvaluatedVertex { x: 6.0, y: -8.0, u: 0.25, v: 0.6, atlas_index: 2 });
    }

    #[test]
    fn load_anim_zip_rejects_oversized_entry() {
        use std::io::Write;
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("build.bin", opts).expect("start_file");
            let chunk = vec![0u8; 64 * 1024];
            let target = (MAX_ANIM_ZIP_ENTRY_BYTES as usize) + 1024;
            let mut written = 0usize;
            while written < target {
                let n = (target - written).min(chunk.len());
                zw.write_all(&chunk[..n]).expect("write chunk");
                written += n;
            }
            zw.finish().expect("finish zip");
        }
        let err = load_anim_zip(buf.get_ref()).expect_err("oversized anim zip entry must fail");
        assert!(matches!(err, FormatError::Invalid(_)), "unexpected error: {err:?}");
    }

    fn collect_zip_files(dir: &Path, output: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() { collect_zip_files(&path, output)?; }
            else if path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("zip")) { output.push(path); }
        }
        Ok(())
    }

    #[test]
    fn local_animation_archives_when_available() {
        const ROOT: &str = r"D:\steam\steamapps\common\Don't Starve Together\data\anim";
        const REQUIRED: [&str; 10] = ["wilson.zip", "player_basic.zip", "evergreen_new.zip", "firepit.zip", "pig_build.zip", "ds_pig_basic.zip", "beefalo_basic.zip", "sapling.zip", "berrybush.zip", "grass.zip"];
        let root = Path::new(ROOT);
        if !root.is_dir() { eprintln!("local animation archive test skipped: {ROOT} is not present"); return; }
        let mut archives = Vec::new();
        collect_zip_files(root, &mut archives).expect("enumerate local animation archives");
        archives.sort();
        assert!(archives.len() >= 50, "expected at least 50 ZIP files, found {}", archives.len());
        let mut sample = Vec::new();
        for required in REQUIRED {
            let p = archives.iter().find(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case(required)))
                .unwrap_or_else(|| panic!("missing required archive {required}"));
            sample.push(p.clone());
        }
        for path in &archives {
            if sample.len() >= 60 { break; }
            if !sample.contains(path) { sample.push(path.clone()); }
        }
        let mut parsed_builds = 0usize;
        let mut parsed_banks = 0usize;
        for path in &sample {
            let bytes = std::fs::read(path).expect("read local ZIP");
            let loaded = load_anim_zip(&bytes).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            assert!(loaded.build.is_some() || loaded.bank.is_some(), "{} has neither BILD nor ANIM", path.display());
            if let Some(build) = &loaded.build { assert_eq!(build.version, 6); parsed_builds += 1; }
            if let Some(bank) = &loaded.bank { assert_eq!(bank.version, 4); parsed_banks += 1; }
            if let (Some(build), Some(bank)) = (&loaded.build, &loaded.bank) {
                for clip in bank.clips.iter().filter(|clip| !clip.frames.is_empty()).take(3) { let _ = evaluate_frame(clip, 0, build, &[]); }
            }
        }
        // Pair wilson.zip (build) + player_basic.zip (anim) + self-contained firepit/berrybush/sapling
        let read_zip = |name: &str| {
            let p = archives.iter().find(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name))).unwrap();
            load_anim_zip(&std::fs::read(p).unwrap()).unwrap()
        };
        let wilson = read_zip("wilson.zip");
        let player_basic = read_zip("player_basic.zip");
        let w_clip = find_clip(player_basic.bank.as_ref().unwrap(), "run_loop", 0x05).expect("player_basic run_loop");
        let w_verts = evaluate_frame(w_clip, 0, wilson.build.as_ref().unwrap(), &[]);
        assert!(!w_verts.is_empty() && w_verts.len() % 3 == 0);
        assert!(w_verts.iter().all(|v| (0.0..=1.0).contains(&v.u) && (0.0..=1.0).contains(&v.v)));
        for required in ["firepit.zip", "berrybush.zip", "sapling.zip"] {
            let loaded = read_zip(required);
            let (Some(build), Some(bank)) = (loaded.build.as_ref(), loaded.bank.as_ref()) else { panic!("{required} lacks build/anim"); };
            let clip = bank.clips.iter().find(|clip| !clip.frames.is_empty()).unwrap_or_else(|| panic!("{required} has no frames"));
            let vertices = evaluate_frame(clip, 0, build, &[]);
            assert!(!vertices.is_empty() && vertices.len() % 3 == 0, "{required} vertex count");
            assert!(vertices.iter().all(|vertex| (0.0..=1.0).contains(&vertex.u) && (0.0..=1.0).contains(&vertex.v)), "{required} UV out of range");
        }
        eprintln!("ANIM 实测通过: total_zips={}, tested={}, builds={}, banks={}, wilson_verts={}", archives.len(), sample.len(), parsed_builds, parsed_banks, w_verts.len());
    }
}
