//! Dynamic character and skin animation package loader (`anim_dynamic.zip`).
//!
//! DST stores dynamic character builds and 3,500+ skin/item archives inside
//! `data/databundles/anim_dynamic.zip` as nested ZIP files (`anim/dynamic/<name>.zip`)
//! containing `build.bin` (and optionally `atlas-*.tex` for modded or bundled archives).
//! This module reuses [`crate::anim::parse_build_bin`] and [`crate::ktex::KtexHeader::parse`]
//! with strict entry-size caps to prevent zip-bomb OOMs.
//!
//! License: LicenseRef-Freeware-Non-Commercial

use std::collections::HashMap;
use std::io::{Cursor, Read};

use zip::ZipArchive;

use crate::anim::{klei_hash, parse_build_bin, BuildSymbol, BuildVertex, KleiBuild};
use crate::ktex::{KtexHeader, PixelFormat};
use crate::FormatError;

/// Maximum permitted raw input ZIP byte length (64 MiB).
pub const MAX_INNER_ZIP_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of entries inspected inside a dynamic animation ZIP.
pub const MAX_ZIP_ENTRIES: usize = 128;
/// Maximum uncompressed size of `build.bin` (32 MiB).
pub const MAX_BUILD_BIN_BYTES: usize = 32 * 1024 * 1024;
/// Maximum uncompressed size of a single `atlas-*.tex` entry (64 MiB).
pub const MAX_ATLAS_BYTES: usize = 64 * 1024 * 1024;
/// Maximum combined uncompressed bytes read across all entries (128 MiB).
pub const MAX_TOTAL_UNCOMPRESSED_BYTES: usize = 128 * 1024 * 1024;

/// Metadata extracted from a KTEX atlas header bundled inside a dynamic animation ZIP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynAtlasInfo {
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub mip_count: usize,
    pub pixel_format: PixelFormat,
}

/// Self-contained symbol override with frame vertex ranges rebased to `0`.
#[derive(Debug, Clone, PartialEq)]
pub struct DynSymbolOverride {
    pub name: String,
    pub hash: u32,
    pub symbol: BuildSymbol,
    pub vertices: Vec<BuildVertex>,
}

/// Parsed dynamic character or skin animation package (`anim/dynamic/<name>.zip`).
#[derive(Debug, Clone, PartialEq)]
pub struct DynAnimPackage {
    pub build: KleiBuild,
    pub atlas_headers: Vec<DynAtlasInfo>,
    symbol_indices: HashMap<u32, usize>,
}

impl DynAnimPackage {
    /// Parse a nested dynamic animation ZIP archive with strict zip-bomb size caps.
    pub fn parse_zip(bytes: &[u8]) -> Result<Self, FormatError> {
        if bytes.len() > MAX_INNER_ZIP_BYTES {
            return Err(FormatError::Invalid(format!(
                "dynamic anim ZIP length {} exceeds cap {MAX_INNER_ZIP_BYTES}",
                bytes.len()
            )));
        }

        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        if archive.len() > MAX_ZIP_ENTRIES {
            return Err(FormatError::Invalid(format!(
                "dynamic anim ZIP has {} entries (cap {MAX_ZIP_ENTRIES})",
                archive.len()
            )));
        }

        let mut total_read = 0usize;
        let mut build_bytes: Option<Vec<u8>> = None;
        let mut atlas_headers = Vec::new();

        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            if file.is_dir() {
                continue;
            }
            let entry_name = file.name().to_owned();
            if entry_name.contains("..") || entry_name.starts_with('/') || entry_name.starts_with('\\') {
                return Err(FormatError::Invalid(format!(
                    "unsafe path in dynamic anim ZIP: {entry_name}"
                )));
            }

            let base = entry_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&entry_name);

            if base.eq_ignore_ascii_case("build.bin") {
                if build_bytes.is_some() {
                    return Err(FormatError::Invalid(
                        "dynamic anim ZIP contains duplicate build.bin entries".into(),
                    ));
                }
                let raw = read_entry_capped(&mut file, MAX_BUILD_BIN_BYTES, &mut total_read, "build.bin")?;
                build_bytes = Some(raw);
            } else if base.to_ascii_lowercase().ends_with(".tex") {
                let raw = read_entry_capped(&mut file, MAX_ATLAS_BYTES, &mut total_read, "atlas .tex")?;
                let (header, _) = KtexHeader::parse(&raw)?;
                let (width, height) = header
                    .mips
                    .first()
                    .map(|m| (m.width, m.height))
                    .unwrap_or((0, 0));
                atlas_headers.push(DynAtlasInfo {
                    name: entry_name,
                    width,
                    height,
                    mip_count: header.mips.len(),
                    pixel_format: header.pixel_format,
                });
            }
        }

        let raw_build = build_bytes.ok_or_else(|| {
            FormatError::Invalid("dynamic anim ZIP is missing required build.bin".into())
        })?;
        let build = parse_build_bin(&raw_build)?;

        let mut symbol_indices = HashMap::with_capacity(build.symbols.len());
        for (idx, sym) in build.symbols.iter().enumerate() {
            symbol_indices.insert(sym.hash, idx);
        }

        Ok(Self {
            build,
            atlas_headers,
            symbol_indices,
        })
    }

    /// Names of all symbols defined in `build.bin` (empty string if unnamed in the hash table).
    pub fn symbol_names(&self) -> Vec<&str> {
        self.build.symbols.iter().map(|s| s.name.as_str()).collect()
    }

    /// Map from Klei lowercase sdbm symbol hash to symbol name.
    pub fn symbol_hash_map(&self) -> HashMap<u32, &str> {
        self.build
            .symbols
            .iter()
            .map(|s| (s.hash, s.name.as_str()))
            .collect()
    }

    /// Extract a self-contained symbol override by symbol name (case-insensitive Klei hash).
    pub fn extract_symbol_override(&self, symbol_name: &str) -> Option<DynSymbolOverride> {
        self.extract_symbol_override_by_hash(klei_hash(symbol_name))
    }

    /// Extract a self-contained symbol override by Klei sdbm symbol hash.
    pub fn extract_symbol_override_by_hash(&self, hash: u32) -> Option<DynSymbolOverride> {
        let &sym_idx = self.symbol_indices.get(&hash)?;
        let src_sym = &self.build.symbols[sym_idx];

        let mut vertices = Vec::new();
        let mut frames = Vec::with_capacity(src_sym.frames.len());
        for frame in &src_sym.frames {
            let start = usize::try_from(frame.vb_start).ok()?;
            let count = usize::try_from(frame.num_verts).ok()?;
            let end = start.checked_add(count)?;
            let slice = self.build.vertices.get(start..end)?;
            let rebased_start = u32::try_from(vertices.len()).ok()?;
            vertices.extend_from_slice(slice);

            let mut rebased = frame.clone();
            rebased.vb_start = rebased_start;
            frames.push(rebased);
        }

        Some(DynSymbolOverride {
            name: src_sym.name.clone(),
            hash: src_sym.hash,
            symbol: BuildSymbol {
                name: src_sym.name.clone(),
                hash: src_sym.hash,
                frames,
            },
            vertices,
        })
    }
}

fn read_entry_capped<R: Read>(
    reader: &mut R,
    entry_cap: usize,
    total_read: &mut usize,
    label: &str,
) -> Result<Vec<u8>, FormatError> {
    let remaining_total = MAX_TOTAL_UNCOMPRESSED_BYTES.saturating_sub(*total_read);
    let effective_cap = entry_cap.min(remaining_total);
    let mut buf = Vec::new();
    let take_limit = (effective_cap as u64).saturating_add(1);
    reader.take(take_limit).read_to_end(&mut buf)?;
    if buf.len() > entry_cap {
        return Err(FormatError::Invalid(format!(
            "dynamic anim {label} exceeds entry size cap of {entry_cap} bytes"
        )));
    }
    if buf.len() > remaining_total {
        return Err(FormatError::Invalid(format!(
            "dynamic anim ZIP exceeds total uncompressed cap of {MAX_TOTAL_UNCOMPRESSED_BYTES} bytes"
        )));
    }
    *total_read += buf.len();
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::CompressionMethod;

    fn write_lstr(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn make_synthetic_build(build_name: &str, symbol_name: &str) -> Vec<u8> {
        let hash = klei_hash(symbol_name);
        let mut out = Vec::new();
        out.extend_from_slice(b"BILD");
        out.extend_from_slice(&6u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // symbol count
        out.extend_from_slice(&1u32.to_le_bytes()); // total frames
        write_lstr(&mut out, build_name);
        out.extend_from_slice(&1u32.to_le_bytes()); // atlas count
        write_lstr(&mut out, "atlas-0.tex");
        // Symbol 0
        out.extend_from_slice(&hash.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // frame count
        // Frame 0
        out.extend_from_slice(&0u32.to_le_bytes()); // frame_num
        out.extend_from_slice(&1u32.to_le_bytes()); // duration
        out.extend_from_slice(&0.0f32.to_le_bytes()); // x
        out.extend_from_slice(&0.0f32.to_le_bytes()); // y
        out.extend_from_slice(&16.0f32.to_le_bytes()); // width
        out.extend_from_slice(&16.0f32.to_le_bytes()); // height
        out.extend_from_slice(&0u32.to_le_bytes()); // vb_start
        out.extend_from_slice(&3u32.to_le_bytes()); // num_verts
        // 3 vertices (24B each)
        out.extend_from_slice(&3u32.to_le_bytes());
        for (x, y, u, v) in [(0.0f32, 0.0f32, 0.0f32, 0.0f32), (1.0, 0.0, 1.0, 0.0), (0.0, 1.0, 0.0, 1.0)] {
            for val in [x, y, 0.0, u, v, 0.0] {
                out.extend_from_slice(&val.to_le_bytes());
            }
        }
        // Hash table
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&hash.to_le_bytes());
        write_lstr(&mut out, symbol_name);
        out
    }

    fn make_synthetic_ktex_rgba(width: u16, height: u16) -> Vec<u8> {
        let pixel_bytes = usize::from(width) * usize::from(height) * 4;
        let mut out = Vec::with_capacity(18 + pixel_bytes);
        out.extend_from_slice(b"KTEX");
        let packed = (4u32 << 4) | (1u32 << 12); // Rgba8, 1 mip
        out.extend_from_slice(&packed.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&(width * 4).to_le_bytes());
        out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
        out.resize(18 + pixel_bytes, 0xFF);
        out
    }

    fn make_zip(entries: &[(&str, Vec<u8>, CompressionMethod)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, bytes, method) in entries {
                let opts = SimpleFileOptions::default().compression_method(*method);
                writer.start_file(*name, opts).expect("start zip entry");
                writer.write_all(bytes).expect("write zip entry");
            }
            writer.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    #[test]
    fn parses_synthetic_dyn_zip_and_extracts_override() {
        let build = make_synthetic_build("wilson_test", "headbase");
        let tex = make_synthetic_ktex_rgba(4, 4);
        let zip_bytes = make_zip(&[
            ("build.bin", build, CompressionMethod::Stored),
            ("atlas-0.tex", tex, CompressionMethod::Deflated),
        ]);

        let pkg = DynAnimPackage::parse_zip(&zip_bytes).expect("parse synthetic dyn zip");
        assert_eq!(pkg.build.name, "wilson_test");
        assert_eq!(pkg.symbol_names(), vec!["headbase"]);
        assert_eq!(pkg.symbol_hash_map().get(&klei_hash("headbase")), Some(&"headbase"));
        assert_eq!(pkg.atlas_headers.len(), 1);
        assert_eq!(pkg.atlas_headers[0].width, 4);
        assert_eq!(pkg.atlas_headers[0].height, 4);
        assert_eq!(pkg.atlas_headers[0].mip_count, 1);
        assert_eq!(pkg.atlas_headers[0].pixel_format, PixelFormat::Rgba8);

        let ov = pkg
            .extract_symbol_override("HEADBASE")
            .expect("case-insensitive override");
        assert_eq!(ov.name, "headbase");
        assert_eq!(ov.symbol.frames[0].vb_start, 0);
        assert_eq!(ov.vertices.len(), 3);
        assert!(pkg.extract_symbol_override("nonexistent").is_none());
    }

    #[test]
    fn rejects_corrupt_missing_build_traversal_and_oversized_entries() {
        // Invalid zip bytes
        assert!(DynAnimPackage::parse_zip(b"not a zip").is_err());

        // Missing build.bin
        let no_build = make_zip(&[("readme.txt", b"hi".to_vec(), CompressionMethod::Stored)]);
        assert!(DynAnimPackage::parse_zip(&no_build).is_err());

        // Path traversal entry
        let traversal = make_zip(&[("../build.bin", b"BILD".to_vec(), CompressionMethod::Stored)]);
        assert!(DynAnimPackage::parse_zip(&traversal).is_err());

        // Bounded reader rejects oversized stream without allocating unbounded memory
        let mut big = Cursor::new(vec![0u8; 256]);
        let mut total = 0usize;
        assert!(read_entry_capped(&mut big, 64, &mut total, "test").is_err());
        assert_eq!(total, 0);
    }

    #[test]
    fn parses_all_18_real_dst_characters_from_anim_dynamic_zip() {
        let bundle_path = std::path::Path::new(
            r"D:\steam\steamapps\common\Don't Starve Together\data\databundles\anim_dynamic.zip",
        );
        if !bundle_path.is_file() {
            return;
        }
        let file = std::fs::File::open(bundle_path).expect("open anim_dynamic.zip");
        let mut outer = ZipArchive::new(file).expect("read outer anim_dynamic.zip");

        const CHARACTERS: [&str; 18] = [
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

        let mut total_symbols = 0usize;
        let mut total_vertices = 0usize;
        for character in CHARACTERS {
            let entry_name = format!("anim/dynamic/{character}.zip");
            let mut inner_entry = outer
                .by_name(&entry_name)
                .unwrap_or_else(|_| panic!("missing character archive {entry_name}"));
            let mut total_read = 0usize;
            let raw_zip =
                read_entry_capped(&mut inner_entry, MAX_INNER_ZIP_BYTES, &mut total_read, &entry_name)
                    .expect("read inner zip");
            let pkg = DynAnimPackage::parse_zip(&raw_zip)
                .unwrap_or_else(|e| panic!("failed to parse {entry_name}: {e}"));
            assert!(!pkg.build.symbols.is_empty(), "{character} has no symbols");
            let first_name = pkg
                .symbol_names()
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| panic!("{character} has no named symbols"));
            let ov = pkg
                .extract_symbol_override(first_name)
                .unwrap_or_else(|| panic!("{character} override failed for {first_name}"));
            assert_eq!(ov.name, first_name);
            total_symbols += pkg.build.symbols.len();
            total_vertices += pkg.build.vertices.len();
        }
        println!(
            "DYN_ANIM_STATS bundle_entries={} chars=18/18 total_symbols={total_symbols} total_vertices={total_vertices}",
            outer.len()
        );
    }
}
