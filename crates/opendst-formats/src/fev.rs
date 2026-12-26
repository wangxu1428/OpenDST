//! Pure-Rust FMOD Designer `.fev` (RIFF/FEV v4.5) parser and event index.
//!
//! Parses DST sound metadata projects (`RIFF....FEV ` containers with `FMT `
//! version `0x0045_0000` and `LIST`/`PROJ` subchunks) into wavebank references,
//! event hierarchies, sound definitions, and sample lookups that bridge directly
//! to [`crate::fsb5::Fsb5Bank`].
//!
//! License: LicenseRef-Freeware-Non-Commercial

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use crate::fsb5::{Fsb5Bank, Fsb5Sample};
use crate::FormatError;

/// FMOD Designer FEV binary version used by Don't Starve Together (`00 00 45 00` LE).
pub const FEV_VERSION_4_5: u32 = 0x0045_0000;

const MAX_FEV_BYTES: usize = 64 * 1024 * 1024;
const MAX_WAVEBANKS: usize = 4_096;
const MAX_CATEGORIES: usize = 8_192;
const MAX_GROUPS: usize = 32_768;
const MAX_GROUP_DEPTH: usize = 64;
const MAX_EVENTS: usize = 131_072;
const MAX_LAYERS: usize = 256;
const MAX_INSTANCES_PER_LAYER: usize = 4_096;
const MAX_ENVELOPES_PER_LAYER: usize = 4_096;
const MAX_ENVELOPE_POINTS: usize = 65_536;
const MAX_PARAMS_PER_EVENT: usize = 1_024;
const MAX_USER_PROPS: usize = 4_096;
const MAX_EVENT_CATEGORIES: usize = 64;
const MAX_SOUNDDEF_PROPS: usize = 65_536;
const MAX_SOUNDDEFS: usize = 131_072;
const MAX_SOUND_ENTRIES: usize = 131_072;
const MAX_STRINGS: usize = 262_144;
const MAX_REVERBS: usize = 4_096;
const MAX_LANGUAGES: usize = 256;
const MAX_STRING_LEN: usize = 16_384;
const MAX_TOTAL_STRR_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_PATH_BYTES: usize = 32 * 1024 * 1024;
const MAX_EXPANDED_SAMPLE_REFS: usize = 1_048_576;
const MAX_EXPANDED_WAVEBANK_REFS: usize = 262_144;
const MAX_UNIQUE_WAVEBANK_BYTES: usize = 32 * 1024 * 1024;
const MAX_UNIQUE_RESOLVED_SAMPLES: usize = 1_048_576;
const MAX_RESOLVED_SOUNDDEFS_PER_EVENT: usize = 4_096;
const MAX_INITIAL_CAP: usize = 4_096;

const EVENT_TYPE_COMPLEX: u32 = 0x08;
const EVENT_TYPE_SIMPLE: u32 = 0x10;
const EVENT_FIXED_HEADER_TAIL_BYTES: usize = 104;
const SOUND_INSTANCE_BYTES: usize = 58;
const PARAM_BYTES: usize = 32;
const SOUNDDEF_PROP_BYTES: usize = 74;
const REVERB_BODY_BYTES: usize = 132;
const EVENT_MODE_3D_FLAG: u16 = 0x0010;

/// Wavebank entry referenced by a `.fev` project (corresponds to `<name>.fsb`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FevWavebank {
    /// Logical bank name as stored in the `.fev` (without `.fsb` extension).
    pub name: Arc<str>,
    /// Expected FSB5 filename (`format!("{name}.fsb")`).
    pub fsb_filename: Arc<str>,
    /// Raw FMOD wavebank flags/type word.
    pub bank_type: u32,
    /// Maximum concurrent streams configured for this bank.
    pub max_streams: u32,
    /// 64-bit FMOD wavebank hash.
    pub hash: u64,
}

/// Payload variant of a single sound definition entry.
#[derive(Debug, Clone, PartialEq)]
pub enum FevSoundEntryKind {
    /// Sample stored inside one of the project's `.fsb` wavebanks.
    Wave {
        source_path: String,
        wavebank_index: u32,
        wavebank_name: Option<Arc<str>>,
        sample_index: u32,
        length_ms: u32,
    },
    /// Built-in FMOD oscillator generator entry.
    Oscillator { osc_type: u32, frequency_hz: f32 },
    /// Silence / null entry.
    Silence,
}

/// Weighted entry inside a [`FevSoundRef`].
#[derive(Debug, Clone, PartialEq)]
pub struct FevSoundEntry {
    pub weight: u32,
    pub kind: FevSoundEntryKind,
}

/// Sound definition referenced by one or more events.
#[derive(Debug, Clone, PartialEq)]
pub struct FevSoundRef {
    pub name: String,
    pub props_index: u32,
    pub play_mode: u32,
    pub entries: Vec<FevSoundEntry>,
}

/// Event entry in the `.fev` event-group hierarchy.
#[derive(Debug, Clone, PartialEq)]
pub struct FevEvent {
    /// Leaf event name.
    pub name: String,
    /// Full DST event path (`<project>/<group>/<event>`).
    pub path: String,
    /// Path relative to the project (`<group>/<event>`).
    pub relative_path: String,
    /// `true` for simple single-sounddef events (`0x10`), `false` for layered (`0x08`).
    pub is_simple: bool,
    pub volume: f32,
    pub pitch: f32,
    pub pitch_rand: f32,
    pub volume_rand: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub is_3d: bool,
    pub looping: bool,
    pub priority: u32,
    pub max_playbacks: u32,
    pub categories: Vec<String>,
    pub sound_def_indices: Vec<u16>,
}

/// Parsed FMOD Designer `.fev` project file.
#[derive(Debug, Clone, PartialEq)]
pub struct FevFile {
    pub version: u32,
    pub project_name: String,
    pub wavebanks: Vec<FevWavebank>,
    pub events: Vec<FevEvent>,
    pub sound_defs: Vec<FevSoundRef>,
    pub categories: Vec<String>,
    pub languages: Vec<String>,
}

/// Resolved wave sample reference pointing into a `.fsb` bank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FevResolvedSample {
    pub wavebank_name: Arc<str>,
    pub fsb_filename: Arc<str>,
    pub sample_index: u32,
    pub source_path: String,
    pub length_ms: u32,
    pub weight: u32,
}

/// Pre-resolved event entry returned by [`FevIndex::resolve_event`].
#[derive(Debug, Clone, PartialEq)]
pub struct FevResolvedEvent {
    pub path: String,
    pub project_name: String,
    pub volume: f32,
    pub pitch: f32,
    pub pitch_rand: f32,
    pub volume_rand: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub is_3d: bool,
    pub looping: bool,
    pub categories: Vec<String>,
    /// Deduplicated shared logical wavebank names referenced by this event's sound definitions.
    pub wavebanks: Arc<[Arc<str>]>,
    /// Shared per-sounddef wave sample slices referenced by this event.
    /// Multiple events referencing the same sound definition share these allocations in O(1) memory.
    pub sample_groups: Vec<Arc<[FevResolvedSample]>>,
}

impl FevResolvedEvent {
    /// Total number of wave sample references across all referenced sound definitions.
    pub fn sample_count(&self) -> usize {
        self.sample_groups.iter().map(|g| g.len()).sum()
    }

    /// Returns `true` if this event references no wave samples.
    pub fn is_samples_empty(&self) -> bool {
        self.sample_groups.iter().all(|g| g.is_empty())
    }

    /// Returns the `index`-th resolved wave sample across all sound definition groups.
    pub fn sample(&self, mut index: usize) -> Option<&FevResolvedSample> {
        for group in &self.sample_groups {
            if index < group.len() {
                return Some(&group[index]);
            }
            index -= group.len();
        }
        None
    }

    /// Iterate over all resolved wave samples across all sound definition groups.
    pub fn iter_samples(&self) -> impl Iterator<Item = &FevResolvedSample> {
        self.sample_groups.iter().flat_map(|g| g.iter())
    }
}

/// Multi-file index aggregating parsed `.fev` projects for fast event lookup.
#[derive(Debug, Clone, Default)]
pub struct FevIndex {
    events: HashMap<String, FevResolvedEvent>,
    lower_lookup: HashMap<String, String>,
    wavebanks: HashSet<Arc<str>>,
    file_count: usize,
    total_unique_samples: usize,
    total_sample_group_refs: usize,
    total_wavebank_refs: usize,
    total_unique_wavebank_bytes: usize,
}

#[derive(Clone)]
struct CachedSoundDef {
    wavebanks: Arc<[Arc<str>]>,
    samples: Arc<[FevResolvedSample]>,
}

impl FevIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of `.fev` files merged into this index.
    pub fn file_count(&self) -> usize {
        self.file_count
    }

    /// Number of indexed event paths.
    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    /// Distinct logical wavebank names registered across all merged `.fev` files.
    pub fn wavebanks(&self) -> &HashSet<Arc<str>> {
        &self.wavebanks
    }

    /// Merge all wavebanks and events from a parsed [`FevFile`], sharing resolved samples
    /// and wavebank names per sound definition while enforcing explicit expansion budgets.
    pub fn add_fev(&mut self, fev: &FevFile) -> Result<(), FormatError> {
        let mut sdef_cache: HashMap<u16, CachedSoundDef> = HashMap::new();
        let mut seen_sdefs: HashSet<u16> = HashSet::new();
        let mut staged_wb_intern: HashMap<Arc<str>, Arc<str>> = HashMap::new();
        let mut fsb_cache: HashMap<Arc<str>, Arc<str>> = HashMap::new();
        let mut resolved_events = Vec::with_capacity(fev.events.len().min(MAX_INITIAL_CAP));

        let mut added_unique_samples = 0usize;
        let mut added_group_refs = 0usize;
        let mut added_wb_refs = 0usize;
        let mut added_wb_bytes = 0usize;

        for wb in &fev.wavebanks {
            let shared = intern_wavebank_name(
                &wb.name,
                &self.wavebanks,
                &mut staged_wb_intern,
                self.total_unique_wavebank_bytes,
                &mut added_wb_bytes,
            )?;
            fsb_cache
                .entry(shared)
                .or_insert_with(|| Arc::clone(&wb.fsb_filename));
        }

        for ev in &fev.events {
            let resolved = build_resolved_event(
                fev,
                ev,
                &mut sdef_cache,
                &mut seen_sdefs,
                &self.wavebanks,
                &mut staged_wb_intern,
                &mut fsb_cache,
                self.total_unique_samples,
                &mut added_unique_samples,
                self.total_sample_group_refs,
                &mut added_group_refs,
                self.total_wavebank_refs,
                &mut added_wb_refs,
                self.total_unique_wavebank_bytes,
                &mut added_wb_bytes,
            )?;
            resolved_events.push(resolved);
        }

        self.total_unique_samples += added_unique_samples;
        self.total_sample_group_refs += added_group_refs;
        self.total_wavebank_refs += added_wb_refs;
        self.total_unique_wavebank_bytes += added_wb_bytes;
        self.file_count += 1;
        for shared_wb in staged_wb_intern.into_values() {
            self.wavebanks.insert(shared_wb);
        }
        for resolved in resolved_events {
            let lower = resolved.path.to_ascii_lowercase();
            self.lower_lookup.insert(lower, resolved.path.clone());
            self.events.insert(resolved.path.clone(), resolved);
        }
        Ok(())
    }

    /// Parse and aggregate every `*.fev` file directly inside `dir` (sorted by name).
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self, FormatError> {
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(dir.as_ref())? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("fev"))
            {
                paths.push(path);
            }
        }
        paths.sort();

        let mut index = Self::new();
        for path in paths {
            let fev = FevFile::from_path(&path)?;
            index.add_fev(&fev)?;
        }
        Ok(index)
    }

    /// Resolve a full DST event path (exact match first, ASCII case-insensitive fallback).
    pub fn resolve_event(&self, path: &str) -> Option<&FevResolvedEvent> {
        if let Some(ev) = self.events.get(path) {
            return Some(ev);
        }
        let lower = path.to_ascii_lowercase();
        let canonical = self.lower_lookup.get(&lower)?;
        self.events.get(canonical)
    }

    /// Iterate over all indexed resolved events.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &FevResolvedEvent)> {
        self.events.iter().map(|(k, v)| (k.as_str(), v))
    }
}

/// Resolve a [`FevResolvedSample`] against a parsed [`Fsb5Bank`], returning the matching sample.
pub fn resolve_fsb_sample<'a>(
    sample: &FevResolvedSample,
    bank: &'a Fsb5Bank,
) -> Option<&'a Fsb5Sample> {
    bank.samples.get(sample.sample_index as usize)
}

fn intern_wavebank_name(
    wb_name: &Arc<str>,
    existing_wbs: &HashSet<Arc<str>>,
    staged_wbs: &mut HashMap<Arc<str>, Arc<str>>,
    base_wb_bytes: usize,
    added_wb_bytes: &mut usize,
) -> Result<Arc<str>, FormatError> {
    if let Some(existing) = existing_wbs.get(wb_name) {
        return Ok(Arc::clone(existing));
    }
    if let Some(staged) = staged_wbs.get(wb_name) {
        return Ok(Arc::clone(staged));
    }
    let next_bytes = base_wb_bytes
        .checked_add(*added_wb_bytes)
        .and_then(|n| n.checked_add(wb_name.len()))
        .ok_or_else(|| FormatError::Invalid("FEV index unique wavebank bytes overflow".into()))?;
    if next_bytes > MAX_UNIQUE_WAVEBANK_BYTES {
        return Err(FormatError::Invalid(format!(
            "FEV index unique wavebank bytes exceed limit {MAX_UNIQUE_WAVEBANK_BYTES}"
        )));
    }
    *added_wb_bytes += wb_name.len();
    let shared = Arc::clone(wb_name);
    staged_wbs.insert(Arc::clone(&shared), Arc::clone(&shared));
    Ok(shared)
}

#[allow(clippy::too_many_arguments)]
fn resolve_sounddef(
    fev: &FevFile,
    sdef_idx: u16,
    existing_wbs: &HashSet<Arc<str>>,
    staged_wbs: &mut HashMap<Arc<str>, Arc<str>>,
    fsb_cache: &mut HashMap<Arc<str>, Arc<str>>,
    base_unique_samples: usize,
    added_unique_samples: &mut usize,
    base_wb_bytes: usize,
    added_wb_bytes: &mut usize,
) -> Result<CachedSoundDef, FormatError> {
    let Some(sdef) = fev.sound_defs.get(sdef_idx as usize) else {
        return Ok(CachedSoundDef {
            wavebanks: Arc::from([]),
            samples: Arc::from([]),
        });
    };

    let mut wavebanks: Vec<Arc<str>> = Vec::new();
    let mut seen_banks: HashSet<Arc<str>> = HashSet::new();
    let mut samples = Vec::new();

    for entry in &sdef.entries {
        if let FevSoundEntryKind::Wave {
            source_path,
            wavebank_name,
            sample_index,
            length_ms,
            ..
        } = &entry.kind
        {
            let Some(wb_name) = wavebank_name else {
                continue;
            };
            let next_unique = base_unique_samples
                .checked_add(*added_unique_samples)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(|| {
                    FormatError::Invalid("FEV index unique sample count overflow".into())
                })?;
            if next_unique > MAX_UNIQUE_RESOLVED_SAMPLES {
                return Err(FormatError::Invalid(format!(
                    "FEV index unique resolved samples exceed limit {MAX_UNIQUE_RESOLVED_SAMPLES}"
                )));
            }
            *added_unique_samples += 1;

            let shared_wb = intern_wavebank_name(
                wb_name,
                existing_wbs,
                staged_wbs,
                base_wb_bytes,
                added_wb_bytes,
            )?;
            let fsb_filename = match fsb_cache.get(&shared_wb) {
                Some(cached) => Arc::clone(cached),
                None => {
                    let built: Arc<str> = Arc::from(format!("{shared_wb}.fsb"));
                    fsb_cache.insert(Arc::clone(&shared_wb), Arc::clone(&built));
                    built
                }
            };
            if seen_banks.insert(Arc::clone(&shared_wb)) {
                wavebanks.push(Arc::clone(&shared_wb));
            }
            samples.push(FevResolvedSample {
                wavebank_name: shared_wb,
                fsb_filename,
                sample_index: *sample_index,
                source_path: source_path.clone(),
                length_ms: *length_ms,
                weight: entry.weight,
            });
        }
    }

    Ok(CachedSoundDef {
        wavebanks: Arc::from(wavebanks),
        samples: Arc::from(samples),
    })
}

#[allow(clippy::too_many_arguments)]
fn build_resolved_event(
    fev: &FevFile,
    ev: &FevEvent,
    sdef_cache: &mut HashMap<u16, CachedSoundDef>,
    seen_sdefs: &mut HashSet<u16>,
    existing_wbs: &HashSet<Arc<str>>,
    staged_wbs: &mut HashMap<Arc<str>, Arc<str>>,
    fsb_cache: &mut HashMap<Arc<str>, Arc<str>>,
    base_unique_samples: usize,
    added_unique_samples: &mut usize,
    base_group_refs: usize,
    added_group_refs: &mut usize,
    base_wb_refs: usize,
    added_wb_refs: &mut usize,
    base_wb_bytes: usize,
    added_wb_bytes: &mut usize,
) -> Result<FevResolvedEvent, FormatError> {
    seen_sdefs.clear();
    let mut unique_sdefs: Vec<u16> = Vec::with_capacity(ev.sound_def_indices.len().min(16));
    for &sdef_idx in &ev.sound_def_indices {
        if seen_sdefs.insert(sdef_idx) {
            if unique_sdefs.len() >= MAX_RESOLVED_SOUNDDEFS_PER_EVENT {
                return Err(FormatError::Invalid(format!(
                    "event '{}' references more than {MAX_RESOLVED_SOUNDDEFS_PER_EVENT} unique sounddefs",
                    ev.path
                )));
            }
            unique_sdefs.push(sdef_idx);
        }
    }

    for &sdef_idx in &unique_sdefs {
        if !sdef_cache.contains_key(&sdef_idx) {
            let cached = resolve_sounddef(
                fev,
                sdef_idx,
                existing_wbs,
                staged_wbs,
                fsb_cache,
                base_unique_samples,
                added_unique_samples,
                base_wb_bytes,
                added_wb_bytes,
            )?;
            sdef_cache.insert(sdef_idx, cached);
        }
    }

    let mut sample_groups = Vec::with_capacity(unique_sdefs.len().min(16));
    let wavebanks: Arc<[Arc<str>]> = if unique_sdefs.len() == 1 {
        let entry = &sdef_cache[&unique_sdefs[0]];
        if !entry.samples.is_empty() {
            let next_refs = base_group_refs
                .checked_add(*added_group_refs)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(|| {
                    FormatError::Invalid("FEV index sample group ref count overflow".into())
                })?;
            if next_refs > MAX_EXPANDED_SAMPLE_REFS {
                return Err(FormatError::Invalid(format!(
                    "FEV index expanded sample refs exceed limit {MAX_EXPANDED_SAMPLE_REFS}"
                )));
            }
            *added_group_refs += 1;
            sample_groups.push(Arc::clone(&entry.samples));
        }
        Arc::clone(&entry.wavebanks)
    } else if unique_sdefs.is_empty() {
        Arc::from([])
    } else {
        let mut seen_banks: HashSet<&str> = HashSet::new();
        let mut merged_banks: Vec<Arc<str>> = Vec::new();
        for &sdef_idx in &unique_sdefs {
            let entry = &sdef_cache[&sdef_idx];
            if !entry.samples.is_empty() {
                let next_refs = base_group_refs
                    .checked_add(*added_group_refs)
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| {
                        FormatError::Invalid("FEV index sample group ref count overflow".into())
                    })?;
                if next_refs > MAX_EXPANDED_SAMPLE_REFS {
                    return Err(FormatError::Invalid(format!(
                        "FEV index expanded sample refs exceed limit {MAX_EXPANDED_SAMPLE_REFS}"
                    )));
                }
                *added_group_refs += 1;
                sample_groups.push(Arc::clone(&entry.samples));
            }
            for wb in entry.wavebanks.iter() {
                if seen_banks.insert(wb.as_ref()) {
                    let next_wb_refs = base_wb_refs
                        .checked_add(*added_wb_refs)
                        .and_then(|n| n.checked_add(1))
                        .ok_or_else(|| {
                            FormatError::Invalid("FEV index wavebank ref count overflow".into())
                        })?;
                    if next_wb_refs > MAX_EXPANDED_WAVEBANK_REFS {
                        return Err(FormatError::Invalid(format!(
                            "FEV index expanded wavebank refs exceed limit {MAX_EXPANDED_WAVEBANK_REFS}"
                        )));
                    }
                    *added_wb_refs += 1;
                    merged_banks.push(Arc::clone(wb));
                }
            }
        }
        Arc::from(merged_banks)
    };

    Ok(FevResolvedEvent {
        path: ev.path.clone(),
        project_name: fev.project_name.clone(),
        volume: ev.volume,
        pitch: ev.pitch,
        pitch_rand: ev.pitch_rand,
        volume_rand: ev.volume_rand,
        min_distance: ev.min_distance,
        max_distance: ev.max_distance,
        is_3d: ev.is_3d,
        looping: ev.looping,
        categories: ev.categories.clone(),
        wavebanks,
        sample_groups,
    })
}

impl FevFile {
    /// Load and parse a `.fev` file from disk, enforcing [`MAX_FEV_BYTES`].
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, FormatError> {
        let path = path.as_ref();
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_FEV_BYTES as u64 {
            return Err(FormatError::Invalid(format!(
                "FEV file {} exceeds {MAX_FEV_BYTES} bytes",
                path.display()
            )));
        }
        let bytes = std::fs::read(path)?;
        Self::parse(&bytes)
    }

    /// Parse a raw RIFF/FEV byte slice with strict bounds and count validation.
    pub fn parse(data: &[u8]) -> Result<Self, FormatError> {
        if data.len() > MAX_FEV_BYTES {
            return Err(FormatError::Invalid(format!(
                "FEV input length {} exceeds cap {MAX_FEV_BYTES}",
                data.len()
            )));
        }
        if data.len() < 12 {
            return Err(FormatError::UnexpectedEof("RIFF/FEV header"));
        }
        if &data[..4] != b"RIFF" || &data[8..12] != b"FEV " {
            return Err(FormatError::Invalid("missing RIFF/FEV magic".into()));
        }
        let riff_size = read_u32_le(data, 4)? as usize;
        let riff_end = 8usize
            .checked_add(riff_size)
            .ok_or_else(|| FormatError::Invalid("RIFF chunk size overflow".into()))?;
        if riff_end > data.len() || riff_end < 12 {
            return Err(FormatError::Invalid(format!(
                "RIFF chunk size {riff_size} exceeds input length {}",
                data.len()
            )));
        }

        let mut fmt_chunk: Option<&[u8]> = None;
        let mut proj_chunks = ProjChunks::default();

        let mut pos = 12usize;
        while pos < riff_end {
            let (tag, body, next) = read_riff_chunk(data, pos, riff_end)?;
            pos = next;
            match &tag {
                b"FMT " => fmt_chunk = Some(body),
                b"LIST" => {
                    if body.len() < 4 {
                        return Err(FormatError::UnexpectedEof("LIST form type"));
                    }
                    if &body[..4] == b"PROJ" {
                        proj_chunks = parse_proj_list(&body[4..])?;
                    }
                }
                _ => {}
            }
        }

        let fmt_bytes = fmt_chunk.ok_or_else(|| FormatError::Invalid("missing FMT chunk".into()))?;
        if fmt_bytes.len() < 4 {
            return Err(FormatError::UnexpectedEof("FEV FMT version"));
        }
        let version = read_u32_le(fmt_bytes, 0)?;
        if version != FEV_VERSION_4_5 {
            return Err(FormatError::Unsupported(format!(
                "unsupported FEV version 0x{version:08X}"
            )));
        }

        let strr_bytes =
            proj_chunks.strr.ok_or_else(|| FormatError::Invalid("missing STRR chunk".into()))?;
        let lgcy_bytes =
            proj_chunks.lgcy.ok_or_else(|| FormatError::Invalid("missing LGCY chunk".into()))?;

        let strings = parse_strr(strr_bytes)?;
        let languages = match proj_chunks.lang {
            Some(lang_bytes) => parse_lang(lang_bytes)?,
            None => Vec::new(),
        };
        let prop_name = match proj_chunks.prop {
            Some(prop_bytes) if prop_bytes.len() >= 4 => {
                let mut r = Reader::new(prop_bytes);
                Some(r.len_string("PROP project name")?)
            }
            _ => None,
        };

        let mut r = Reader::new(lgcy_bytes);
        let _header_w0 = r.u32("LGCY header w0")?;
        let _header_w1 = r.u32("LGCY header w1")?;
        let lgcy_proj_name = r.len_string("LGCY project name")?;
        let project_name = if !lgcy_proj_name.is_empty() {
            lgcy_proj_name
        } else {
            prop_name.unwrap_or_default()
        };

        let wb_count = r.count("FEV wavebank count", MAX_WAVEBANKS, 24)?;
        let _wb_global_flags = r.u32("FEV wavebank global flags")?;
        let mut wavebanks = Vec::with_capacity(wb_count.min(MAX_INITIAL_CAP));
        for _ in 0..wb_count {
            let bank_type = r.u32("FEV wavebank type")?;
            let max_streams = r.u32("FEV wavebank max_streams")?;
            let hash = r.u64("FEV wavebank hash")?;
            let _reserved = r.u32("FEV wavebank reserved")?;
            let raw_name = r.len_string("FEV wavebank name")?;
            let fsb_filename: Arc<str> = Arc::from(format!("{raw_name}.fsb"));
            let name: Arc<str> = Arc::from(raw_name);
            wavebanks.push(FevWavebank {
                name,
                fsb_filename,
                bank_type,
                max_streams,
                hash,
            });
        }

        let mut categories = Vec::new();
        let mut cat_budget = MAX_CATEGORIES;
        let mut path_byte_budget = MAX_TOTAL_PATH_BYTES;
        let mut cat_path_buf = String::new();
        parse_category(
            &mut r,
            &mut cat_path_buf,
            &mut categories,
            &mut cat_budget,
            &mut path_byte_budget,
            0,
        )?;

        let root_group_count = r.count("FEV root group count", MAX_GROUPS, 16)?;
        let mut events = Vec::new();
        let mut group_budget = MAX_GROUPS;
        let mut event_budget = MAX_EVENTS;
        let mut group_path_buf = String::new();
        for _ in 0..root_group_count {
            parse_event_group(
                &mut r,
                &strings,
                &project_name,
                &mut group_path_buf,
                &mut events,
                &mut group_budget,
                &mut event_budget,
                &mut path_byte_budget,
                0,
            )?;
        }

        let sdp_count = r.count("FEV sounddef property count", MAX_SOUNDDEF_PROPS, SOUNDDEF_PROP_BYTES)?;
        let mut sounddef_play_modes = Vec::with_capacity(sdp_count.min(MAX_INITIAL_CAP));
        for _ in 0..sdp_count {
            let block = r.take(SOUNDDEF_PROP_BYTES, "FEV sounddef property")?;
            let play_mode = read_u32_le(block, 0)?;
            sounddef_play_modes.push(play_mode);
        }

        let sdef_count = r.count("FEV sounddef count", MAX_SOUNDDEFS, 12)?;
        let mut sound_defs = Vec::with_capacity(sdef_count.min(MAX_INITIAL_CAP));
        let mut total_entries = 0usize;
        for _ in 0..sdef_count {
            let name_idx = r.u32("FEV sounddef name index")?;
            let name = get_string(&strings, name_idx, "sounddef name")?.to_owned();
            let props_index = r.u32("FEV sounddef props index")?;
            let play_mode = sounddef_play_modes
                .get(props_index as usize)
                .copied()
                .unwrap_or(0);
            let entry_count = r.count("FEV sounddef entry count", MAX_SOUND_ENTRIES, 8)?;
            total_entries = total_entries
                .checked_add(entry_count)
                .ok_or_else(|| FormatError::Invalid("FEV sound entry count overflow".into()))?;
            if total_entries > MAX_SOUND_ENTRIES * 4 {
                return Err(FormatError::Invalid("FEV total sound entries exceed limit".into()));
            }
            let mut entries = Vec::with_capacity(entry_count.min(MAX_INITIAL_CAP));
            for _ in 0..entry_count {
                let entry_type = r.u32("FEV sound entry type")?;
                let weight = r.u32("FEV sound entry weight")?;
                let kind = match entry_type {
                    0 => {
                        let source_path = r.len_string("FEV wave source path")?;
                        let wavebank_index = r.u32("FEV wave bank index")?;
                        let sample_index = r.u32("FEV wave sample index")?;
                        let length_ms = r.u32("FEV wave length ms")?;
                        let wavebank_name = wavebanks
                            .get(wavebank_index as usize)
                            .map(|wb| Arc::clone(&wb.name));
                        FevSoundEntryKind::Wave {
                            source_path,
                            wavebank_index,
                            wavebank_name,
                            sample_index,
                            length_ms,
                        }
                    }
                    1 => {
                        let osc_type = r.u32("FEV oscillator type")?;
                        let frequency_hz = sanitize_f32(r.f32("FEV oscillator frequency")?);
                        FevSoundEntryKind::Oscillator {
                            osc_type,
                            frequency_hz,
                        }
                    }
                    2 => FevSoundEntryKind::Silence,
                    other => {
                        return Err(FormatError::Unsupported(format!(
                            "unsupported FEV sound entry type {other}"
                        )));
                    }
                };
                entries.push(FevSoundEntry { weight, kind });
            }
            sound_defs.push(FevSoundRef {
                name,
                props_index,
                play_mode,
                entries,
            });
        }

        // Validate event -> sounddef cross-references.
        for ev in &events {
            for &idx in &ev.sound_def_indices {
                if (idx as usize) >= sound_defs.len() {
                    return Err(FormatError::Invalid(format!(
                        "event '{}' references out-of-range sounddef index {idx} (len {})",
                        ev.path,
                        sound_defs.len()
                    )));
                }
            }
        }

        // Validate reverb definitions table without failing on trailing 8-byte LGCY marker.
        if r.remaining() >= 4 {
            let reverb_count = r.count("FEV reverb count", MAX_REVERBS, REVERB_BODY_BYTES + 4)?;
            for _ in 0..reverb_count {
                let _reverb_name = r.len_string("FEV reverb name")?;
                let _reverb_body = r.take(REVERB_BODY_BYTES, "FEV reverb body")?;
            }
        }

        Ok(Self {
            version,
            project_name,
            wavebanks,
            events,
            sound_defs,
            categories,
            languages,
        })
    }

    /// Look up an event inside this project by full or relative path.
    pub fn event_by_path(&self, path: &str) -> Option<&FevEvent> {
        self.events
            .iter()
            .find(|ev| ev.path == path || ev.relative_path == path)
    }
}

#[derive(Default)]
struct ProjChunks<'a> {
    prop: Option<&'a [u8]>,
    lgcy: Option<&'a [u8]>,
    strr: Option<&'a [u8]>,
    lang: Option<&'a [u8]>,
}

fn parse_proj_list(data: &[u8]) -> Result<ProjChunks<'_>, FormatError> {
    let mut chunks = ProjChunks::default();
    let mut pos = 0usize;
    while pos < data.len() {
        let (tag, body, next) = read_riff_chunk(data, pos, data.len())?;
        pos = next;
        match &tag {
            b"PROP" => chunks.prop = Some(body),
            b"LGCY" => chunks.lgcy = Some(body),
            b"STRR" => chunks.strr = Some(body),
            b"LANG" => chunks.lang = Some(body),
            _ => {}
        }
    }
    Ok(chunks)
}

fn read_riff_chunk(
    data: &[u8],
    offset: usize,
    limit: usize,
) -> Result<([u8; 4], &[u8], usize), FormatError> {
    if offset.checked_add(8).is_none_or(|end| end > limit) {
        return Err(FormatError::UnexpectedEof("RIFF chunk header"));
    }
    let tag: [u8; 4] = data[offset..offset + 4]
        .try_into()
        .expect("slice length checked");
    let size = read_u32_le(data, offset + 4)? as usize;
    let body_start = offset + 8;
    let body_end = body_start
        .checked_add(size)
        .ok_or_else(|| FormatError::Invalid("RIFF subchunk size overflow".into()))?;
    if body_end > limit {
        return Err(FormatError::Invalid(format!(
            "RIFF subchunk {:?} size {size} exceeds container bound",
            String::from_utf8_lossy(&tag)
        )));
    }
    let padded_end = body_end.checked_add(size & 1).ok_or_else(|| {
        FormatError::Invalid("RIFF subchunk padding overflow".into())
    })?;
    let next = padded_end.min(limit);
    Ok((tag, &data[body_start..body_end], next))
}

fn parse_strr(data: &[u8]) -> Result<Vec<Arc<str>>, FormatError> {
    let mut r = Reader::new(data);
    let count = r.count("STRR count", MAX_STRINGS, 4)?;
    let mut offsets = Vec::with_capacity(count.min(MAX_INITIAL_CAP));
    for _ in 0..count {
        offsets.push(r.u32("STRR offset")? as usize);
    }
    let base = r.offset;
    let pool = &data[base..];
    let mut cache: HashMap<usize, Arc<str>> = HashMap::with_capacity(count.min(MAX_INITIAL_CAP));
    let mut total_unique_bytes = 0usize;
    let mut strings = Vec::with_capacity(count.min(MAX_INITIAL_CAP));
    for rel in offsets {
        if let Some(cached) = cache.get(&rel) {
            strings.push(Arc::clone(cached));
            continue;
        }
        if rel >= pool.len() {
            return Err(FormatError::Invalid(format!(
                "STRR offset {rel} out of bounds ({})",
                pool.len()
            )));
        }
        let max_end = rel.saturating_add(MAX_STRING_LEN + 1).min(pool.len());
        let slice = &pool[rel..max_end];
        let nul = slice
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| FormatError::Invalid("unterminated STRR string".into()))?;
        let text = std::str::from_utf8(&slice[..nul])
            .map_err(|_| FormatError::Invalid("invalid UTF-8 in STRR table".into()))?;
        total_unique_bytes = total_unique_bytes
            .checked_add(text.len())
            .filter(|&b| b <= MAX_TOTAL_STRR_BYTES)
            .ok_or_else(|| FormatError::Invalid("STRR unique string bytes exceed limit".into()))?;
        let shared: Arc<str> = Arc::from(text);
        cache.insert(rel, Arc::clone(&shared));
        strings.push(shared);
    }
    Ok(strings)
}

fn parse_lang(data: &[u8]) -> Result<Vec<String>, FormatError> {
    let mut r = Reader::new(data);
    let count = r.count("LANG count", MAX_LANGUAGES, 4)?;
    let mut langs = Vec::with_capacity(count.min(MAX_INITIAL_CAP));
    for _ in 0..count {
        langs.push(r.len_string("LANG name")?);
    }
    Ok(langs)
}

fn parse_category(
    r: &mut Reader<'_>,
    path_buf: &mut String,
    out: &mut Vec<String>,
    budget: &mut usize,
    path_byte_budget: &mut usize,
    depth: usize,
) -> Result<(), FormatError> {
    if depth > MAX_GROUP_DEPTH {
        return Err(FormatError::Invalid("FEV category nesting too deep".into()));
    }
    if *budget == 0 {
        return Err(FormatError::Invalid("FEV category count exceeds limit".into()));
    }
    *budget -= 1;

    let name = r.len_string("FEV category name")?;
    let _body = r.take(16, "FEV category properties")?;
    let full_len = joined_path_len(path_buf, &name)?;
    charge_path_bytes(path_byte_budget, full_len)?;
    let prev_len = push_path_segment(path_buf, &name);
    out.push(path_buf.clone());

    let sub_count = r.count("FEV subcategory count", MAX_CATEGORIES, 20)?;
    for _ in 0..sub_count {
        parse_category(r, path_buf, out, budget, path_byte_budget, depth + 1)?;
    }
    path_buf.truncate(prev_len);
    Ok(())
}

fn skip_user_props(r: &mut Reader<'_>, ctx: &'static str) -> Result<(), FormatError> {
    let count = r.count(ctx, MAX_USER_PROPS, 8)?;
    for _ in 0..count {
        let _name = r.len_string("FEV user property name")?;
        let prop_type = r.u32("FEV user property type")?;
        match prop_type {
            0 | 1 => {
                let _ = r.take(4, "FEV user property scalar")?;
            }
            2 => {
                let _ = r.len_string("FEV user property string")?;
            }
            other => {
                return Err(FormatError::Unsupported(format!(
                    "unsupported FEV user property type {other}"
                )));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_event_group(
    r: &mut Reader<'_>,
    strings: &[Arc<str>],
    project_name: &str,
    rel_prefix_buf: &mut String,
    out: &mut Vec<FevEvent>,
    group_budget: &mut usize,
    event_budget: &mut usize,
    path_byte_budget: &mut usize,
    depth: usize,
) -> Result<(), FormatError> {
    if depth > MAX_GROUP_DEPTH {
        return Err(FormatError::Invalid("FEV event group nesting too deep".into()));
    }
    if *group_budget == 0 {
        return Err(FormatError::Invalid("FEV event group count exceeds limit".into()));
    }
    *group_budget -= 1;

    let name_idx = r.u32("FEV group name index")?;
    let group_name = get_string(strings, name_idx, "group name")?;
    let rel_len = joined_path_len(rel_prefix_buf, group_name)?;
    charge_path_bytes(path_byte_budget, rel_len)?;
    let prev_len = push_path_segment(rel_prefix_buf, group_name);

    skip_user_props(r, "FEV group user property count")?;

    let subgroup_count = r.count("FEV subgroup count", MAX_GROUPS, 16)?;
    let event_count = r.count("FEV group event count", MAX_EVENTS, 64)?;

    for _ in 0..subgroup_count {
        parse_event_group(
            r,
            strings,
            project_name,
            rel_prefix_buf,
            out,
            group_budget,
            event_budget,
            path_byte_budget,
            depth + 1,
        )?;
    }

    for _ in 0..event_count {
        if *event_budget == 0 {
            return Err(FormatError::Invalid("FEV total event count exceeds limit".into()));
        }
        *event_budget -= 1;
        out.push(parse_event(
            r,
            strings,
            project_name,
            rel_prefix_buf,
            path_byte_budget,
        )?);
    }

    rel_prefix_buf.truncate(prev_len);
    Ok(())
}

fn parse_event(
    r: &mut Reader<'_>,
    strings: &[Arc<str>],
    project_name: &str,
    rel_prefix: &str,
    path_byte_budget: &mut usize,
) -> Result<FevEvent, FormatError> {
    let ev_type = r.u32("FEV event type")?;
    if ev_type != EVENT_TYPE_SIMPLE && ev_type != EVENT_TYPE_COMPLEX {
        return Err(FormatError::Unsupported(format!(
            "unsupported FEV event type 0x{ev_type:X}"
        )));
    }
    let name_idx = r.u32("FEV event name index")?;
    let name = get_string(strings, name_idx, "event name")?.to_owned();
    let _guid = r.take(16, "FEV event GUID")?;
    let volume = sanitize_f32(r.f32("FEV event volume")?);
    let pitch = sanitize_f32(r.f32("FEV event pitch")?);
    let pitch_rand = sanitize_f32(r.f32("FEV event pitch_rand")?);
    let volume_rand = sanitize_f32(r.f32("FEV event volume_rand")?);
    let priority = r.u32("FEV event priority")?;
    let max_playbacks = r.u32("FEV event max_playbacks")?;
    let _steal_priority = r.u32("FEV event steal_priority")?;
    let mode_flags = r.u16("FEV event mode flags")?;
    let _rolloff_flags = r.u16("FEV event rolloff flags")?;
    let min_distance = sanitize_f32(r.f32("FEV event min_distance")?);
    let max_distance = sanitize_f32(r.f32("FEV event max_distance")?);
    let _header_tail = r.take(EVENT_FIXED_HEADER_TAIL_BYTES, "FEV event header tail")?;

    let is_3d = (mode_flags & EVENT_MODE_3D_FLAG) != 0;
    let is_simple = ev_type == EVENT_TYPE_SIMPLE;
    let mut sound_def_indices = Vec::new();
    let mut looping = false;

    if is_simple {
        let oneshot_flag = r.u32("FEV simple event oneshot flag")?;
        if oneshot_flag > 1 {
            return Err(FormatError::Invalid(format!(
                "invalid simple event oneshot flag {oneshot_flag}"
            )));
        }
        looping = oneshot_flag == 0;
        let sdef_idx = r.u16("FEV simple event sounddef index")?;
        let _inst_tail = r.take(SOUND_INSTANCE_BYTES - 2, "FEV simple sound instance")?;
        sound_def_indices.push(sdef_idx);
    } else {
        let layer_count = r.count("FEV layer count", MAX_LAYERS, 10)?;
        for _ in 0..layer_count {
            let tag = r.u16("FEV layer tag")?;
            if tag != 0 && tag != 2 {
                return Err(FormatError::Invalid(format!(
                    "unexpected FEV layer tag 0x{tag:X}"
                )));
            }
            let _pri = r.i16("FEV layer priority")?;
            let _ctrl_param = r.i16("FEV layer control param")?;
            let inst_count = usize::from(r.u16("FEV layer instance count")?);
            let env_count = usize::from(r.u16("FEV layer envelope count")?);
            if inst_count > MAX_INSTANCES_PER_LAYER {
                return Err(FormatError::Invalid(format!(
                    "FEV layer instance count {inst_count} exceeds cap"
                )));
            }
            if env_count > MAX_ENVELOPES_PER_LAYER {
                return Err(FormatError::Invalid(format!(
                    "FEV layer envelope count {env_count} exceeds cap"
                )));
            }
            let needed_inst = inst_count
                .checked_mul(SOUND_INSTANCE_BYTES)
                .ok_or_else(|| FormatError::Invalid("FEV layer instance size overflow".into()))?;
            if needed_inst > r.remaining() {
                return Err(FormatError::UnexpectedEof("FEV layer sound instances"));
            }
            for _ in 0..inst_count {
                let sdef_idx = r.u16("FEV instance sounddef index")?;
                let inst_body = r.take(SOUND_INSTANCE_BYTES - 2, "FEV sound instance body")?;
                // loop_count sits after start(f32), length(f32), start_mode(u32) = byte offset 12.
                let loop_count = read_i32_le(inst_body, 12)?;
                if loop_count == 0 {
                    looping = true;
                }
                sound_def_indices.push(sdef_idx);
            }
            for _ in 0..env_count {
                skip_envelope(r)?;
            }
        }
        let param_count = r.count("FEV event parameter count", MAX_PARAMS_PER_EVENT, PARAM_BYTES)?;
        let _params = r.take(param_count * PARAM_BYTES, "FEV event parameters")?;
        skip_user_props(r, "FEV event user property count")?;
    }

    let cat_count = r.count("FEV event category count", MAX_EVENT_CATEGORIES, 4)?;
    let mut categories = Vec::with_capacity(cat_count);
    for _ in 0..cat_count {
        categories.push(r.len_string("FEV event category")?);
    }

    let rel_len = joined_path_len(rel_prefix, &name)?;
    let full_len = if rel_len == 0 {
        project_name.len()
    } else if project_name.is_empty() {
        rel_len
    } else {
        project_name
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_add(rel_len))
            .ok_or_else(|| FormatError::Invalid("FEV event path length overflow".into()))?
    };
    let pair_len = rel_len
        .checked_add(full_len)
        .ok_or_else(|| FormatError::Invalid("FEV event path length overflow".into()))?;
    charge_path_bytes(path_byte_budget, pair_len)?;

    let relative_path = join_path(rel_prefix, &name);
    let path = join_path(project_name, &relative_path);

    Ok(FevEvent {
        name,
        path,
        relative_path,
        is_simple,
        volume,
        pitch,
        pitch_rand,
        volume_rand,
        min_distance,
        max_distance,
        is_3d,
        looping,
        priority,
        max_playbacks,
        categories,
        sound_def_indices,
    })
}

fn skip_envelope(r: &mut Reader<'_>) -> Result<(), FormatError> {
    let _parent_idx = r.i32("FEV envelope parent")?;
    let _dsp_name = r.len_string("FEV envelope DSP name")?;
    let _unk0 = r.u32("FEV envelope unk0")?;
    let _ex_flags = r.u32("FEV envelope ex_flags")?;
    let _flags = r.u32("FEV envelope flags")?;
    let point_count = r.count("FEV envelope point count", MAX_ENVELOPE_POINTS, 4)?;
    let _points = r.take(point_count * 4, "FEV envelope point indices")?;
    let _unk1 = r.u32("FEV envelope unk1")?;
    let _ref_param = r.u32("FEV envelope ref_param")?;
    Ok(())
}

fn charge_path_bytes(budget: &mut usize, bytes: usize) -> Result<(), FormatError> {
    *budget = budget
        .checked_sub(bytes)
        .ok_or_else(|| FormatError::Invalid("FEV cumulative path bytes exceed limit".into()))?;
    Ok(())
}

fn joined_path_len(prefix: &str, leaf: &str) -> Result<usize, FormatError> {
    if prefix.is_empty() {
        Ok(leaf.len())
    } else if leaf.is_empty() {
        Ok(prefix.len())
    } else {
        prefix
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_add(leaf.len()))
            .ok_or_else(|| FormatError::Invalid("FEV path length overflow".into()))
    }
}

fn push_path_segment(buf: &mut String, leaf: &str) -> usize {
    let prev_len = buf.len();
    if !leaf.is_empty() {
        if !buf.is_empty() {
            buf.push('/');
        }
        buf.push_str(leaf);
    }
    prev_len
}

fn join_path(prefix: &str, leaf: &str) -> String {
    if prefix.is_empty() {
        leaf.to_owned()
    } else if leaf.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}/{leaf}")
    }
}

fn get_string<'a>(
    strings: &'a [Arc<str>],
    index: u32,
    ctx: &'static str,
) -> Result<&'a str, FormatError> {
    strings
        .get(index as usize)
        .map(Arc::as_ref)
        .ok_or_else(|| FormatError::Invalid(format!("FEV {ctx} index {index} out of bounds")))
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn read_u32_le(data: &[u8], offset: usize) -> Result<u32, FormatError> {
    let slice = data
        .get(offset..offset + 4)
        .ok_or(FormatError::UnexpectedEof("u32"))?;
    Ok(u32::from_le_bytes(slice.try_into().expect("len checked")))
}

fn read_i32_le(data: &[u8], offset: usize) -> Result<i32, FormatError> {
    let slice = data
        .get(offset..offset + 4)
        .ok_or(FormatError::UnexpectedEof("i32"))?;
    Ok(i32::from_le_bytes(slice.try_into().expect("len checked")))
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    fn take(&mut self, len: usize, ctx: &'static str) -> Result<&'a [u8], FormatError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| FormatError::Invalid(format!("{ctx} offset overflow")))?;
        if end > self.data.len() {
            return Err(FormatError::UnexpectedEof(ctx));
        }
        let slice = &self.data[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn u16(&mut self, ctx: &'static str) -> Result<u16, FormatError> {
        let b = self.take(2, ctx)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn i16(&mut self, ctx: &'static str) -> Result<i16, FormatError> {
        let b = self.take(2, ctx)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, ctx: &'static str) -> Result<u32, FormatError> {
        let b = self.take(4, ctx)?;
        Ok(u32::from_le_bytes(b.try_into().expect("len checked")))
    }

    fn i32(&mut self, ctx: &'static str) -> Result<i32, FormatError> {
        let b = self.take(4, ctx)?;
        Ok(i32::from_le_bytes(b.try_into().expect("len checked")))
    }

    fn u64(&mut self, ctx: &'static str) -> Result<u64, FormatError> {
        let b = self.take(8, ctx)?;
        Ok(u64::from_le_bytes(b.try_into().expect("len checked")))
    }

    fn f32(&mut self, ctx: &'static str) -> Result<f32, FormatError> {
        let b = self.take(4, ctx)?;
        Ok(f32::from_le_bytes(b.try_into().expect("len checked")))
    }

    fn count(
        &mut self,
        ctx: &'static str,
        max_count: usize,
        min_item_bytes: usize,
    ) -> Result<usize, FormatError> {
        let count = self.u32(ctx)? as usize;
        if count > max_count {
            return Err(FormatError::Invalid(format!(
                "{ctx} {count} exceeds cap {max_count}"
            )));
        }
        let needed = count
            .checked_mul(min_item_bytes)
            .ok_or_else(|| FormatError::Invalid(format!("{ctx} byte size overflow")))?;
        if needed > self.remaining() {
            return Err(FormatError::UnexpectedEof(ctx));
        }
        Ok(count)
    }

    fn len_string(&mut self, ctx: &'static str) -> Result<String, FormatError> {
        let len = self.u32(ctx)? as usize;
        if len > MAX_STRING_LEN {
            return Err(FormatError::Invalid(format!(
                "{ctx} length {len} exceeds cap {MAX_STRING_LEN}"
            )));
        }
        let raw = self.take(len, ctx)?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let text = std::str::from_utf8(&raw[..end])
            .map_err(|_| FormatError::Invalid(format!("invalid UTF-8 in {ctx}")))?;
        Ok(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_lstr(out: &mut Vec<u8>, s: &str) {
        let bytes = s.as_bytes();
        out.extend_from_slice(&((bytes.len() + 1) as u32).to_le_bytes());
        out.extend_from_slice(bytes);
        out.push(0);
    }

    fn build_chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len() + (body.len() & 1));
        out.extend_from_slice(tag);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() & 1 == 1 {
            out.push(0);
        }
        out
    }

    fn build_strr(strings: &[&str]) -> Vec<u8> {
        let mut pool = Vec::new();
        let mut offsets = Vec::with_capacity(strings.len());
        for s in strings {
            offsets.push(pool.len() as u32);
            pool.extend_from_slice(s.as_bytes());
            pool.push(0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        for off in offsets {
            out.extend_from_slice(&off.to_le_bytes());
        }
        out.extend_from_slice(&pool);
        out
    }

    fn build_synthetic_fev() -> Vec<u8> {
        let strings = ["hero", "attack", "sfx_attack"];
        let strr = build_strr(&strings);

        let mut lgcy = Vec::new();
        lgcy.extend_from_slice(&0xA8u32.to_le_bytes());
        lgcy.extend_from_slice(&0xE0u32.to_le_bytes());
        push_lstr(&mut lgcy, "synth");
        // Wavebanks: 1 bank
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        lgcy.extend_from_slice(&0x200u32.to_le_bytes());
        lgcy.extend_from_slice(&30u32.to_le_bytes());
        lgcy.extend_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        push_lstr(&mut lgcy, "synth_bank");
        // Master category (0 children)
        push_lstr(&mut lgcy, "master");
        lgcy.extend_from_slice(&1.0f32.to_le_bytes());
        lgcy.extend_from_slice(&[0u8; 12]);
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        // 1 root group ("hero") with 1 simple event ("attack")
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // group name idx = "hero"
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // 0 user props
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // 0 subgroups
        lgcy.extend_from_slice(&1u32.to_le_bytes()); // 1 event
        // Simple event
        lgcy.extend_from_slice(&EVENT_TYPE_SIMPLE.to_le_bytes());
        lgcy.extend_from_slice(&1u32.to_le_bytes()); // "attack"
        lgcy.extend_from_slice(&[0x11u8; 16]); // guid
        lgcy.extend_from_slice(&0.75f32.to_le_bytes()); // vol
        lgcy.extend_from_slice(&(-0.25f32).to_le_bytes()); // pitch
        lgcy.extend_from_slice(&0.05f32.to_le_bytes()); // pitch_rand
        lgcy.extend_from_slice(&0.1f32.to_le_bytes()); // vol_rand
        lgcy.extend_from_slice(&128u32.to_le_bytes()); // priority
        lgcy.extend_from_slice(&4u32.to_le_bytes()); // max_playbacks
        lgcy.extend_from_slice(&10000u32.to_le_bytes()); // steal_pri
        lgcy.extend_from_slice(&EVENT_MODE_3D_FLAG.to_le_bytes()); // 3D
        lgcy.extend_from_slice(&0x0028u16.to_le_bytes()); // rolloff
        lgcy.extend_from_slice(&3.0f32.to_le_bytes()); // min_dist
        lgcy.extend_from_slice(&30.0f32.to_le_bytes()); // max_dist
        lgcy.extend_from_slice(&[0u8; EVENT_FIXED_HEADER_TAIL_BYTES]);
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // oneshot = 0 => looping
        lgcy.extend_from_slice(&0u16.to_le_bytes()); // sdef_idx = 0
        lgcy.extend_from_slice(&[0u8; SOUND_INSTANCE_BYTES - 2]);
        lgcy.extend_from_slice(&1u32.to_le_bytes()); // 1 category
        push_lstr(&mut lgcy, "set_sfx/sfx");
        // 1 sounddef property (play_mode = 2)
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        let mut sdp = [0u8; SOUNDDEF_PROP_BYTES];
        sdp[..4].copy_from_slice(&2u32.to_le_bytes());
        lgcy.extend_from_slice(&sdp);
        // 1 sounddef with wave + osc + silence
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        lgcy.extend_from_slice(&2u32.to_le_bytes()); // "sfx_attack"
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // props_idx = 0
        lgcy.extend_from_slice(&3u32.to_le_bytes()); // 3 entries
        // Wave entry
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        lgcy.extend_from_slice(&100u32.to_le_bytes());
        push_lstr(&mut lgcy, "sfx/attack.wav");
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // bank idx
        lgcy.extend_from_slice(&2u32.to_le_bytes()); // sample idx
        lgcy.extend_from_slice(&450u32.to_le_bytes()); // duration ms
        // Oscillator entry
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        lgcy.extend_from_slice(&50u32.to_le_bytes());
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        lgcy.extend_from_slice(&440.0f32.to_le_bytes());
        // Silence entry
        lgcy.extend_from_slice(&2u32.to_le_bytes());
        lgcy.extend_from_slice(&25u32.to_le_bytes());
        // 0 reverbs + 8-byte trailer
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        lgcy.extend_from_slice(&[8, 0, 0, 0, b'c', b'o', b'm', b'p']);

        let mut lang = Vec::new();
        lang.extend_from_slice(&1u32.to_le_bytes());
        push_lstr(&mut lang, "default");

        let mut prop = Vec::new();
        push_lstr(&mut prop, "synth");

        let mut proj = Vec::from(&b"PROJ"[..]);
        proj.extend_from_slice(&build_chunk(b"PROP", &prop));
        proj.extend_from_slice(&build_chunk(b"LGCY", &lgcy));
        proj.extend_from_slice(&build_chunk(b"STRR", &strr));
        proj.extend_from_slice(&build_chunk(b"LANG", &lang));

        let mut riff_body = Vec::from(&b"FEV "[..]);
        riff_body.extend_from_slice(&build_chunk(b"FMT ", &FEV_VERSION_4_5.to_le_bytes()));
        riff_body.extend_from_slice(&build_chunk(b"LIST", &proj));

        let mut file = Vec::new();
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(riff_body.len() as u32).to_le_bytes());
        file.extend_from_slice(&riff_body);
        file
    }

    #[test]
    fn parses_synthetic_fev_and_resolves_index() {
        let raw = build_synthetic_fev();
        let fev = FevFile::parse(&raw).expect("synthetic FEV should parse");
        assert_eq!(fev.version, FEV_VERSION_4_5);
        assert_eq!(fev.project_name, "synth");
        assert_eq!(fev.wavebanks.len(), 1);
        assert_eq!(fev.wavebanks[0].fsb_filename.as_ref(), "synth_bank.fsb");
        assert_eq!(fev.events.len(), 1);
        assert_eq!(fev.languages, vec!["default"]);

        let ev = fev.event_by_path("synth/hero/attack").expect("event present");
        assert!(ev.is_simple);
        assert!(ev.is_3d);
        assert!(ev.looping);
        assert!((ev.volume - 0.75).abs() < 1e-6);
        assert!((ev.pitch + 0.25).abs() < 1e-6);
        assert_eq!(fev.sound_defs[0].play_mode, 2);

        let mut index = FevIndex::new();
        index.add_fev(&fev).expect("synthetic FEV should index");
        let resolved = index
            .resolve_event("SYNTH/HERO/ATTACK")
            .expect("case-insensitive lookup");
        let wb_names: Vec<&str> = resolved.wavebanks.iter().map(Arc::as_ref).collect();
        assert_eq!(wb_names, ["synth_bank"]);
        assert_eq!(resolved.sample_count(), 1);
        let first_sample = resolved.sample(0).expect("sample present");
        assert_eq!(first_sample.sample_index, 2);
        assert_eq!(first_sample.length_ms, 450);
    }

    #[test]
    fn high_fanout_events_share_sounddef_samples_in_constant_memory() {
        let entries: Vec<FevSoundEntry> = (0..512u32)
            .map(|i| FevSoundEntry {
                weight: 100,
                kind: FevSoundEntryKind::Wave {
                    source_path: format!("sfx/shared_{i}.wav"),
                    wavebank_index: 0,
                    wavebank_name: Some("shared_bank".into()),
                    sample_index: i,
                    length_ms: 250,
                },
            })
            .collect();
        let events: Vec<FevEvent> = (0..4_000u32)
            .map(|i| FevEvent {
                name: format!("ev_{i}"),
                path: format!("fanout/g/ev_{i}"),
                relative_path: format!("g/ev_{i}"),
                is_simple: true,
                volume: 1.0,
                pitch: 0.0,
                pitch_rand: 0.0,
                volume_rand: 0.0,
                min_distance: 1.0,
                max_distance: 20.0,
                is_3d: true,
                looping: false,
                priority: 128,
                max_playbacks: 4,
                categories: Vec::new(),
                sound_def_indices: vec![0, 0, 0],
            })
            .collect();
        let fev = FevFile {
            version: FEV_VERSION_4_5,
            project_name: "fanout".into(),
            wavebanks: vec![FevWavebank {
                name: "shared_bank".into(),
                fsb_filename: "shared_bank.fsb".into(),
                bank_type: 0,
                max_streams: 8,
                hash: 1,
            }],
            events,
            sound_defs: vec![FevSoundRef {
                name: "shared_sdef".into(),
                props_index: 0,
                play_mode: 0,
                entries,
            }],
            categories: vec!["master".into()],
            languages: vec!["default".into()],
        };

        let mut index = FevIndex::new();
        index.add_fev(&fev).expect("high-fanout FEV should share samples cleanly");
        assert_eq!(index.event_count(), 4_000);
        assert_eq!(index.total_unique_samples, 512);
        assert_eq!(index.total_sample_group_refs, 4_000);

        let ev0 = index.resolve_event("fanout/g/ev_0").expect("ev_0 present");
        let ev1 = index.resolve_event("fanout/g/ev_3999").expect("ev_3999 present");
        assert_eq!(ev0.sample_groups.len(), 1);
        assert_eq!(ev0.sample_count(), 512);
        assert!(Arc::ptr_eq(&ev0.sample_groups[0], &ev1.sample_groups[0]));
        assert!(Arc::ptr_eq(&ev0.wavebanks, &ev1.wavebanks));
    }

    #[test]
    fn multi_sounddef_events_share_large_wavebank_names_without_cloning() {
        let wb_names: Vec<Arc<str>> = (0..4usize)
            .map(|i| {
                let mut s = format!("wb{i}_");
                s.push_str(&"x".repeat(MAX_STRING_LEN - s.len()));
                Arc::from(s)
            })
            .collect();
        let wavebanks: Vec<FevWavebank> = wb_names
            .iter()
            .enumerate()
            .map(|(i, name)| FevWavebank {
                name: Arc::clone(name),
                fsb_filename: Arc::from(format!("{name}.fsb")),
                bank_type: 0,
                max_streams: 8,
                hash: i as u64,
            })
            .collect();
        let sound_defs = vec![
            FevSoundRef {
                name: "sdef_a".into(),
                props_index: 0,
                play_mode: 0,
                entries: vec![0usize, 1usize]
                    .into_iter()
                    .map(|idx| FevSoundEntry {
                        weight: 100,
                        kind: FevSoundEntryKind::Wave {
                            source_path: format!("sfx/a_{idx}.wav"),
                            wavebank_index: idx as u32,
                            wavebank_name: Some(Arc::clone(&wb_names[idx])),
                            sample_index: 0,
                            length_ms: 100,
                        },
                    })
                    .collect(),
            },
            FevSoundRef {
                name: "sdef_b".into(),
                props_index: 0,
                play_mode: 0,
                entries: vec![2usize, 3usize]
                    .into_iter()
                    .map(|idx| FevSoundEntry {
                        weight: 100,
                        kind: FevSoundEntryKind::Wave {
                            source_path: format!("sfx/b_{idx}.wav"),
                            wavebank_index: idx as u32,
                            wavebank_name: Some(Arc::clone(&wb_names[idx])),
                            sample_index: 0,
                            length_ms: 100,
                        },
                    })
                    .collect(),
            },
        ];
        let event_count = 4_000u32;
        let events: Vec<FevEvent> = (0..event_count)
            .map(|i| FevEvent {
                name: format!("ev_{i}"),
                path: format!("multi/g/ev_{i}"),
                relative_path: format!("g/ev_{i}"),
                is_simple: false,
                volume: 1.0,
                pitch: 0.0,
                pitch_rand: 0.0,
                volume_rand: 0.0,
                min_distance: 1.0,
                max_distance: 20.0,
                is_3d: true,
                looping: false,
                priority: 128,
                max_playbacks: 4,
                categories: Vec::new(),
                sound_def_indices: vec![0, 1],
            })
            .collect();
        let fev = FevFile {
            version: FEV_VERSION_4_5,
            project_name: "multi".into(),
            wavebanks,
            events,
            sound_defs,
            categories: vec!["master".into()],
            languages: vec!["default".into()],
        };

        let mut index = FevIndex::new();
        index
            .add_fev(&fev)
            .expect("multi-sounddef events must share 16 KiB wavebank names");
        assert_eq!(index.event_count(), event_count as usize);
        assert_eq!(index.total_unique_wavebank_bytes, 4 * MAX_STRING_LEN);
        assert_eq!(index.total_wavebank_refs, (event_count as usize) * 4);

        let ev0 = index.resolve_event("multi/g/ev_0").expect("ev_0 present");
        let ev_last = index
            .resolve_event("multi/g/ev_3999")
            .expect("ev_3999 present");
        assert_eq!(ev0.wavebanks.len(), 4);
        assert_eq!(ev_last.wavebanks.len(), 4);
        for k in 0..4 {
            assert!(Arc::ptr_eq(&ev0.wavebanks[k], &wb_names[k]));
            assert!(Arc::ptr_eq(&ev0.wavebanks[k], &ev_last.wavebanks[k]));
            assert!(Arc::ptr_eq(
                &ev0.sample(k).expect("sample present").wavebank_name,
                &wb_names[k]
            ));
        }

        // Verify wavebank-ref budget rejects extreme multi-sounddef wavebank fanout cleanly.
        let overflow_events: Vec<FevEvent> = (0..1_024u32)
            .map(|i| FevEvent {
                name: format!("ov_{i}"),
                path: format!("ov/g/ov_{i}"),
                relative_path: format!("g/ov_{i}"),
                is_simple: false,
                volume: 1.0,
                pitch: 0.0,
                pitch_rand: 0.0,
                volume_rand: 0.0,
                min_distance: 1.0,
                max_distance: 20.0,
                is_3d: true,
                looping: false,
                priority: 128,
                max_playbacks: 4,
                categories: Vec::new(),
                sound_def_indices: vec![0, 1],
            })
            .collect();
        let mut tiny_index = FevIndex::new();
        tiny_index.total_wavebank_refs = MAX_EXPANDED_WAVEBANK_REFS - 4;
        let overflow_fev = FevFile {
            events: overflow_events,
            ..fev
        };
        assert!(matches!(
            tiny_index.add_fev(&overflow_fev),
            Err(FormatError::Invalid(_))
        ));
    }

    #[test]
    fn strr_deduplicates_repeated_offsets_to_single_allocation() {
        let large = "a".repeat(MAX_STRING_LEN);
        let repeat_count = 4_096u32;
        let mut strr = Vec::with_capacity(4 + (repeat_count as usize) * 4 + large.len() + 1);
        strr.extend_from_slice(&repeat_count.to_le_bytes());
        for _ in 0..repeat_count {
            strr.extend_from_slice(&0u32.to_le_bytes());
        }
        strr.extend_from_slice(large.as_bytes());
        strr.push(0);

        let parsed = parse_strr(&strr).expect("repeated STRR offsets should deduplicate");
        assert_eq!(parsed.len(), repeat_count as usize);
        assert_eq!(parsed[0].len(), MAX_STRING_LEN);
        for s in &parsed[1..] {
            assert!(Arc::ptr_eq(&parsed[0], s));
        }
    }

    #[test]
    fn rejects_excessive_cumulative_category_and_group_paths() {
        let long_name = "c".repeat(MAX_STRING_LEN);
        let depth = MAX_GROUP_DEPTH + 1;

        // Category chain of depth 65 with 16 KiB segment names exceeds MAX_TOTAL_PATH_BYTES.
        let mut cat_bytes = Vec::new();
        for d in 0..depth {
            push_lstr(&mut cat_bytes, &long_name);
            cat_bytes.extend_from_slice(&[0u8; 16]);
            let sub_count = if d + 1 < depth { 1u32 } else { 0u32 };
            cat_bytes.extend_from_slice(&sub_count.to_le_bytes());
        }
        let mut cat_reader = Reader::new(&cat_bytes);
        let mut categories = Vec::new();
        let mut cat_budget = MAX_CATEGORIES;
        let mut path_budget = MAX_TOTAL_PATH_BYTES;
        let mut path_buf = String::new();
        let cat_err = parse_category(
            &mut cat_reader,
            &mut path_buf,
            &mut categories,
            &mut cat_budget,
            &mut path_budget,
            0,
        )
        .expect_err("deep long category chain must be rejected");
        assert!(matches!(cat_err, FormatError::Invalid(_)));

        // Event group chain of depth 65 referencing a single 16 KiB STRR string exceeds MAX_TOTAL_PATH_BYTES.
        let strings: Vec<Arc<str>> = vec![Arc::from(long_name.as_str())];
        let mut grp_bytes = Vec::new();
        for d in 0..depth {
            grp_bytes.extend_from_slice(&0u32.to_le_bytes()); // name idx 0
            grp_bytes.extend_from_slice(&0u32.to_le_bytes()); // 0 user props
            let sub_count = if d + 1 < depth { 1u32 } else { 0u32 };
            grp_bytes.extend_from_slice(&sub_count.to_le_bytes());
            grp_bytes.extend_from_slice(&0u32.to_le_bytes()); // 0 events
        }
        let mut grp_reader = Reader::new(&grp_bytes);
        let mut events = Vec::new();
        let mut group_budget = MAX_GROUPS;
        let mut event_budget = MAX_EVENTS;
        let mut path_budget = MAX_TOTAL_PATH_BYTES;
        let mut rel_buf = String::new();
        let grp_err = parse_event_group(
            &mut grp_reader,
            &strings,
            "proj",
            &mut rel_buf,
            &mut events,
            &mut group_budget,
            &mut event_budget,
            &mut path_budget,
            0,
        )
        .expect_err("deep long event group chain must be rejected");
        assert!(matches!(grp_err, FormatError::Invalid(_)));
    }

    #[test]
    fn rejects_truncated_corrupt_and_dos_lengths() {
        let valid = build_synthetic_fev();
        for len in [0, 4, 11, 20, valid.len() / 2, valid.len() - 5] {
            assert!(FevFile::parse(&valid[..len]).is_err(), "len={len} should fail");
        }

        // Wrong RIFF magic
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(FevFile::parse(&bad_magic).is_err());

        // Unsupported version
        let mut bad_ver = valid.clone();
        bad_ver[20..24].copy_from_slice(&0x0044_0000u32.to_le_bytes());
        assert!(FevFile::parse(&bad_ver).is_err());

        // Huge RIFF chunk size DoS
        let mut dos_riff = valid.clone();
        dos_riff[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(FevFile::parse(&dos_riff).is_err());

        // Huge STRR count DoS without OOM allocation
        let mut strr = Vec::new();
        strr.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_strr(&strr).is_err());

        // Huge wavebank count in LGCY without OOM allocation
        let mut lgcy_reader = Reader::new(&[0xFF, 0xFF, 0xFF, 0x7F, 0, 0, 0, 0]);
        assert!(lgcy_reader.count("wb", MAX_WAVEBANKS, 24).is_err());
    }

    #[test]
    fn parses_all_real_steam_dst_fev_files_and_resolves_wavebanks() {
        let sound_dir = Path::new(r"D:\steam\steamapps\common\Don't Starve Together\data\sound");
        if !sound_dir.is_dir() {
            return;
        }
        let mut fev_paths = Vec::new();
        for entry in std::fs::read_dir(sound_dir).expect("read sound dir") {
            let path = entry.expect("dir entry").path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("fev"))
            {
                fev_paths.push(path);
            }
        }
        fev_paths.sort();
        assert_eq!(fev_paths.len(), 59, "expected all 59 DST .fev files");

        let mut fsb_stems = HashSet::new();
        for entry in std::fs::read_dir(sound_dir).expect("read sound dir") {
            let path = entry.expect("dir entry").path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("fsb"))
            {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    fsb_stems.insert(stem.to_ascii_lowercase());
                }
            }
        }

        let index = FevIndex::from_dir(sound_dir).expect("all 59 real .fev files must parse");
        assert_eq!(index.file_count(), 59);

        let mut total_wb_refs = 0usize;
        let mut resolved_wb_refs = 0usize;
        let mut total_events = 0usize;
        for path in &fev_paths {
            let fev = FevFile::from_path(path).expect("re-parse individual fev");
            total_events += fev.events.len();
            for wb in &fev.wavebanks {
                total_wb_refs += 1;
                if fsb_stems.contains(&wb.name.to_ascii_lowercase()) {
                    resolved_wb_refs += 1;
                }
            }
        }
        assert!(total_events >= 6000, "unexpectedly low event count: {total_events}");
        assert!(resolved_wb_refs >= 150, "unexpectedly low FSB match count: {resolved_wb_refs}");

        // Verify canonical DST event paths resolve to existing .fsb wavebanks.
        for canonical in [
            "dontstarve/characters/wilson/hurt",
            "dontstarve/characters/wilson/talk_LP",
            "WX_rework/scanner/telemetry_lp",
            "wanda1/wanda/portal_entrance_pre",
            "wilson_rework/ui/xp_gain",
        ] {
            let ev = index
                .resolve_event(canonical)
                .unwrap_or_else(|| panic!("canonical event missing: {canonical}"));
            assert!(!ev.is_samples_empty(), "event {canonical} should have wave samples");
            for wb in ev.wavebanks.iter() {
                assert!(
                    fsb_stems.contains(&wb.to_ascii_lowercase()),
                    "event {canonical} references missing FSB '{wb}.fsb'"
                );
            }
        }

        // Cross-check wanda1 sample index against real wanda1.fsb via fsb5.rs.
        let wanda_fsb_bytes = std::fs::read(sound_dir.join("wanda1.fsb")).expect("read wanda1.fsb");
        let wanda_bank = Fsb5Bank::parse_header_only(&wanda_fsb_bytes).expect("parse wanda1.fsb");
        let wanda_ev = index
            .resolve_event("wanda1/wanda/portal_entrance_pre")
            .expect("wanda1 event");
        let first_wanda_sample = wanda_ev.sample(0).expect("wanda1 sample present");
        let sample = resolve_fsb_sample(first_wanda_sample, &wanda_bank)
            .expect("wanda1 sample index must exist in wanda1.fsb");
        assert_eq!(sample.index, first_wanda_sample.sample_index as usize);
        println!(
            "FEV_STATS files=59 events={total_events} unique_events={} wb_refs={total_wb_refs} wb_resolved={resolved_wb_refs}",
            index.event_count()
        );
    }
}
