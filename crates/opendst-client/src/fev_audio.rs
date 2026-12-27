//! Live FMOD Designer `.fev` event router bridging official DST sound event paths
//! through lazy FSB5 Vorbis/PCM decoding and bounded LRU caches into [`AudioEngine`].
//!
//! License: LicenseRef-Freeware-Non-Commercial

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use opendst_formats::fev::{FevFile, FevSoundEntryKind};
use opendst_formats::fsb5::{Fsb5Bank, Fsb5Codec};
use opendst_vfs::VirtualFs;
use serde::{Deserialize, Serialize};

use crate::audio::{resample_to_44k_stereo, AudioEngine};

pub const DEFAULT_MAX_FSB_BANK_CACHE: usize = 64;
pub const DEFAULT_MAX_PCM_CLIPS: usize = 512;
pub const DEFAULT_MAX_PCM_BYTES: usize = 128 * 1024 * 1024;

const MAX_FSB_HEADER_BYTES: usize = 4 * 1024 * 1024;
const MAX_SAMPLE_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
const MAX_FULL_BANK_FALLBACK_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECENT_RESOLVED_SAMPLES: usize = 16;

/// Honest, serializable runtime counters for [`FevAudioRouter`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FevAudioStats {
    pub fev_files_loaded: usize,
    pub fev_events_indexed: usize,
    pub fsb_banks_indexed: usize,
    pub events_received: u64,
    pub events_resolved_fev: u64,
    pub events_unresolved: u64,
    pub kill_events: u64,
    pub pcm_decoded_new: u64,
    pub pcm_cache_hits: u64,
    pub voices_started: u64,
    pub decode_errors: u64,
    pub last_resolved_samples: Vec<String>,
}

impl FevAudioStats {
    fn push_recent_sample(&mut self, sample_desc: String) {
        if let Some(pos) = self
            .last_resolved_samples
            .iter()
            .position(|existing| existing == &sample_desc)
        {
            self.last_resolved_samples.remove(pos);
        }
        if self.last_resolved_samples.len() >= MAX_RECENT_RESOLVED_SAMPLES {
            self.last_resolved_samples.remove(0);
        }
        self.last_resolved_samples.push(sample_desc);
    }
}

/// Decoded stereo PCM clip returned by [`FevAudioRouter::resolve_and_decode`].
#[derive(Debug, Clone)]
pub struct ResolvedFevClip {
    /// Interleaved 44.1 kHz stereo `f32` PCM (`L, R`).
    pub samples_stereo: Arc<[f32]>,
    pub event_path: String,
    pub wavebank_name: Arc<str>,
    pub sample_index: u32,
    pub is_vorbis: bool,
    pub event_volume: f32,
    pub is_3d: bool,
    pub looping: bool,
}

#[derive(Debug, Clone)]
struct WeightedWaveCandidate {
    wavebank_name: Arc<str>,
    sample_index: u32,
    weight: u32,
}

#[derive(Debug, Clone)]
struct IndexedFevEvent {
    canonical_path: String,
    candidates: Vec<Arc<[WeightedWaveCandidate]>>,
    volume: f32,
    is_3d: bool,
    looping: bool,
}

impl IndexedFevEvent {
    fn pick_weighted(&self, seed: u64) -> Option<&WeightedWaveCandidate> {
        let mut total_explicit = 0u64;
        let mut total_count = 0u64;
        for group in &self.candidates {
            for c in group.iter() {
                total_explicit = total_explicit.saturating_add(u64::from(c.weight));
                total_count = total_count.saturating_add(1);
            }
        }
        if total_count == 0 {
            return None;
        }
        let use_uniform = total_explicit == 0;
        let total_weight = if use_uniform {
            total_count
        } else {
            total_explicit
        };
        let mut target = splitmix64(seed) % total_weight;
        for group in &self.candidates {
            for c in group.iter() {
                let w = if use_uniform { 1u64 } else { u64::from(c.weight) };
                if w == 0 {
                    continue;
                }
                if target < w {
                    return Some(c);
                }
                target -= w;
            }
        }
        self.candidates.first().and_then(|g| g.first())
    }
}

struct CachedFsbBank {
    path: PathBuf,
    bank: Fsb5Bank,
    last_used: u64,
}

struct FsbBankLru {
    entries: HashMap<Arc<str>, CachedFsbBank>,
    clock: u64,
    max_entries: usize,
}

impl FsbBankLru {
    fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            max_entries,
        }
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut CachedFsbBank> {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.last_used = self.clock;
        Some(entry)
    }

    fn insert(&mut self, key: Arc<str>, path: PathBuf, bank: Fsb5Bank) -> Option<&mut CachedFsbBank> {
        if self.max_entries == 0 {
            return None;
        }
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= self.max_entries {
                let victim = self
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.last_used)
                    .map(|(k, _)| Arc::clone(k));
                let Some(victim_key) = victim else {
                    break;
                };
                self.entries.remove(&victim_key);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        self.entries.insert(
            Arc::clone(&key),
            CachedFsbBank {
                path,
                bank,
                last_used: stamp,
            },
        );
        self.entries.get_mut(&key)
    }

    fn remove(&mut self, key: &Arc<str>) {
        self.entries.remove(key);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Clone)]
struct CachedPcmClip {
    samples_stereo: Arc<[f32]>,
    is_vorbis: bool,
    last_used: u64,
}

impl CachedPcmClip {
    fn byte_size(&self) -> usize {
        self.samples_stereo.len() * std::mem::size_of::<f32>()
    }
}

type PcmCacheKey = (Arc<str>, u32);

struct FevPcmLru {
    entries: HashMap<PcmCacheKey, CachedPcmClip>,
    total_bytes: usize,
    clock: u64,
    max_clips: usize,
    max_bytes: usize,
}

impl FevPcmLru {
    fn new(max_clips: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            clock: 0,
            max_clips,
            max_bytes,
        }
    }

    fn get(&mut self, key: &PcmCacheKey) -> Option<(Arc<[f32]>, bool)> {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.last_used = self.clock;
        Some((Arc::clone(&entry.samples_stereo), entry.is_vorbis))
    }

    fn insert(&mut self, key: PcmCacheKey, samples_stereo: Arc<[f32]>, is_vorbis: bool) {
        let new_bytes = samples_stereo.len().saturating_mul(std::mem::size_of::<f32>());
        if self.max_clips == 0 || new_bytes > self.max_bytes {
            return;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.byte_size());
        }
        while self.entries.len() >= self.max_clips
            || self.total_bytes.saturating_add(new_bytes) > self.max_bytes
        {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim_key) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size());
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(new_bytes);
        self.entries.insert(
            key,
            CachedPcmClip {
                samples_stereo,
                is_vorbis,
                last_used: self.clock,
            },
        );
    }

    fn remove_bank(&mut self, bank_key: &Arc<str>) {
        let mut removed_bytes = 0usize;
        self.entries.retain(|(bk, _), entry| {
            if bk == bank_key {
                removed_bytes = removed_bytes.saturating_add(entry.byte_size());
                false
            } else {
                true
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

/// Live router mapping official DST Lua `SoundEmitter` event paths to `.fev` wave entries,
/// lazily decoding referenced `.fsb` Vorbis/PCM samples with bounded LRU caches.
pub struct FevAudioRouter {
    events: HashMap<String, IndexedFevEvent>,
    relative_events: HashMap<String, IndexedFevEvent>,
    fsb_paths: HashMap<Arc<str>, PathBuf>,
    bank_intern: HashMap<String, Arc<str>>,
    bank_cache: FsbBankLru,
    pcm_cache: FevPcmLru,
    stats: FevAudioStats,
    skipped_fev_files: usize,
    dir_errors: usize,
}

impl Default for FevAudioRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl FevAudioRouter {
    pub fn new() -> Self {
        Self::with_cache_limits(
            DEFAULT_MAX_FSB_BANK_CACHE,
            DEFAULT_MAX_PCM_CLIPS,
            DEFAULT_MAX_PCM_BYTES,
        )
    }

    pub fn with_cache_limits(
        max_bank_cache: usize,
        max_pcm_clips: usize,
        max_pcm_bytes: usize,
    ) -> Self {
        Self {
            events: HashMap::new(),
            relative_events: HashMap::new(),
            fsb_paths: HashMap::new(),
            bank_intern: HashMap::new(),
            bank_cache: FsbBankLru::new(max_bank_cache),
            pcm_cache: FevPcmLru::new(max_pcm_clips, max_pcm_bytes),
            stats: FevAudioStats::default(),
            skipped_fev_files: 0,
            dir_errors: 0,
        }
    }

    /// Mount all `data/sound/*.fev` projects and index all `data/sound/*.fsb` files from `vfs`.
    pub fn mount_vfs(&mut self, vfs: &VirtualFs) -> usize {
        let sound_dir = vfs.install().data_dir.join("sound");
        self.mount_sound_dir(&sound_dir)
    }

    /// Mount all `*.fev` projects and index all `*.fsb` banks directly inside `sound_dir`.
    ///
    /// Non-`.fev`/`.fsb` files and corrupted `.fev` files are skipped without panicking.
    /// Replacing an already-indexed bank invalidates its cached header and decoded PCM entries.
    pub fn mount_sound_dir(&mut self, sound_dir: &Path) -> usize {
        if !sound_dir.exists() {
            return 0;
        }
        let read_dir = match std::fs::read_dir(sound_dir) {
            Ok(rd) => rd,
            Err(err) => {
                self.dir_errors += 1;
                log::warn!("failed to read sound dir '{}': {err}", sound_dir.display());
                return 0;
            }
        };

        let mut fev_paths = Vec::new();
        let mut fsb_paths = Vec::new();
        for entry_res in read_dir {
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    self.dir_errors += 1;
                    log::warn!("failed to read entry in '{}': {err}", sound_dir.display());
                    continue;
                }
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if ext.eq_ignore_ascii_case("fev") {
                fev_paths.push(path);
            } else if ext.eq_ignore_ascii_case("fsb") {
                fsb_paths.push(path);
            }
        }
        fev_paths.sort();
        fsb_paths.sort();

        for path in fsb_paths {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let key = self.intern_bank_lower(stem);
            if self.fsb_paths.insert(Arc::clone(&key), path).is_some() {
                self.invalidate_bank_cache(&key);
            }
        }
        self.stats.fsb_banks_indexed = self.fsb_paths.len();

        let mut loaded_here = 0usize;
        for path in fev_paths {
            match FevFile::from_path(&path) {
                Ok(fev) => {
                    self.index_fev(&fev);
                    self.stats.fev_files_loaded += 1;
                    loaded_here += 1;
                }
                Err(_) => {
                    self.skipped_fev_files += 1;
                }
            }
        }
        self.stats.fev_events_indexed = self.events.len();
        loaded_here
    }

    /// Parse and index an in-memory `.fev` buffer directly (useful for unit tests and VFS overlays).
    pub fn index_fev_bytes(&mut self, bytes: &[u8]) -> Result<usize, opendst_formats::FormatError> {
        let fev = FevFile::parse(bytes)?;
        let count = fev.events.len();
        self.index_fev(&fev);
        self.stats.fev_files_loaded += 1;
        self.stats.fev_events_indexed = self.events.len();
        Ok(count)
    }

    /// Register or replace a single `.fsb` path under a case-insensitive bank stem.
    ///
    /// Replacing an existing bank stem evicts any cached header and decoded PCM entries
    /// for that bank so stale audio is never served.
    pub fn register_fsb_path(&mut self, bank_stem: &str, path: PathBuf) {
        let key = self.intern_bank_lower(bank_stem);
        if self.fsb_paths.insert(Arc::clone(&key), path).is_some() {
            self.invalidate_bank_cache(&key);
        }
        self.stats.fsb_banks_indexed = self.fsb_paths.len();
    }

    fn invalidate_bank_cache(&mut self, bank_key: &Arc<str>) {
        self.bank_cache.remove(bank_key);
        self.pcm_cache.remove_bank(bank_key);
    }

    /// Current router statistics snapshot.
    pub fn stats(&self) -> &FevAudioStats {
        &self.stats
    }

    /// Number of `.fev` files that failed to parse and were safely skipped.
    pub fn skipped_fev_files(&self) -> usize {
        self.skipped_fev_files
    }

    /// Number of directory or directory-entry I/O errors encountered in `mount_sound_dir`.
    pub fn skipped_dir_errors(&self) -> usize {
        self.dir_errors
    }

    /// Resolve a DST event path via `.fev` metadata, deterministically pick a weighted wave
    /// entry, lazily decode the target `.fsb` sample to 44.1 kHz stereo PCM (LRU cached).
    pub fn resolve_and_decode(
        &mut self,
        event_path: &str,
        deterministic_seed: u64,
    ) -> Option<ResolvedFevClip> {
        let norm = normalize_event_path(event_path);
        if norm.is_empty() {
            self.stats.events_unresolved += 1;
            return None;
        }

        let Some(ev) = self
            .events
            .get(&norm)
            .or_else(|| self.relative_events.get(&norm))
            .cloned()
        else {
            self.stats.events_unresolved += 1;
            return None;
        };

        let Some(candidate) = ev.pick_weighted(deterministic_seed) else {
            self.stats.events_unresolved += 1;
            return None;
        };

        let bank_key = Arc::clone(&candidate.wavebank_name);
        let sample_index = candidate.sample_index;
        let cache_key = (Arc::clone(&bank_key), sample_index);

        let (samples_stereo, is_vorbis) = if let Some(hit) = self.pcm_cache.get(&cache_key) {
            self.stats.pcm_cache_hits += 1;
            hit
        } else {
            match self.decode_fsb_sample(&bank_key, sample_index) {
                Some((stereo, vorbis)) => {
                    let arc_stereo: Arc<[f32]> = Arc::from(stereo);
                    self.pcm_cache
                        .insert(cache_key, Arc::clone(&arc_stereo), vorbis);
                    self.stats.pcm_decoded_new += 1;
                    (arc_stereo, vorbis)
                }
                None => {
                    self.stats.decode_errors += 1;
                    self.stats.events_unresolved += 1;
                    return None;
                }
            }
        };

        self.stats.events_resolved_fev += 1;
        self.stats
            .push_recent_sample(format!("{}:{sample_index}", bank_key));

        Some(ResolvedFevClip {
            samples_stereo,
            event_path: ev.canonical_path,
            wavebank_name: bank_key,
            sample_index,
            is_vorbis,
            event_volume: ev.volume,
            is_3d: ev.is_3d,
            looping: ev.looping,
        })
    }

    /// Ingest a live DST `SoundEmitter` event (play or kill) and dispatch decoded stereo PCM
    /// into [`AudioEngine`].
    ///
    /// Applies the event's pre-converted linear `.fev` `event_volume` (clamped to `[0.0, 2.0]`)
    /// multiplied with the caller `volume`, propagates `is_3d` and `is_vorbis` to the mixer,
    /// and preserves `clip.looping` on [`ResolvedFevClip`] (note: `AudioEngine` currently plays
    /// decoded clips one-shot up to its 30 s mixer cap).
    #[allow(clippy::too_many_arguments)]
    pub fn ingest_sound_event(
        &mut self,
        audio: &mut AudioEngine,
        guid: u32,
        event_path: &str,
        name: Option<&str>,
        volume: f32,
        pos_xz: (f32, f32),
        is_kill: bool,
    ) -> bool {
        self.stats.events_received += 1;
        if is_kill {
            self.stats.kill_events += 1;
            if let Some(voice_name) = name.filter(|n| !n.is_empty()) {
                return audio.stop_named_voice(guid, voice_name);
            }
            return false;
        }

        if !volume.is_finite() {
            return false;
        }
        let caller_vol = volume.clamp(0.0, 2.0);
        if caller_vol <= 0.0 {
            return false;
        }

        let seed = derive_event_seed(guid, event_path, name, self.stats.events_received);
        let Some(clip) = self.resolve_and_decode(event_path, seed) else {
            return false;
        };
        let event_vol = if clip.event_volume.is_finite() {
            clip.event_volume.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let effective_vol = (caller_vol * event_vol).clamp(0.0, 2.0);
        if effective_vol <= 0.0 {
            return false;
        }
        let named_key = name.filter(|n| !n.is_empty()).map(|n| (guid, n.to_owned()));
        let started = audio.play_decoded_pcm_spatial_ex(
            Arc::clone(&clip.samples_stereo),
            effective_vol,
            pos_xz,
            named_key,
            clip.is_3d,
            clip.is_vorbis,
        );
        if started {
            self.stats.voices_started += 1;
        }
        started
    }

    fn intern_bank_lower(&mut self, raw: &str) -> Arc<str> {
        let lower = raw.to_ascii_lowercase();
        if let Some(existing) = self.bank_intern.get(&lower) {
            return Arc::clone(existing);
        }
        let shared: Arc<str> = Arc::from(lower.as_str());
        self.bank_intern.insert(lower, Arc::clone(&shared));
        shared
    }

    fn index_fev(&mut self, fev: &FevFile) {
        let mut sdef_cache: HashMap<u16, Arc<[WeightedWaveCandidate]>> = HashMap::new();
        let mut seen_sdefs: HashSet<u16> = HashSet::new();

        for ev in &fev.events {
            seen_sdefs.clear();
            let mut groups: Vec<Arc<[WeightedWaveCandidate]>> =
                Vec::with_capacity(ev.sound_def_indices.len().min(8));
            for &sdef_idx in &ev.sound_def_indices {
                if !seen_sdefs.insert(sdef_idx) {
                    continue;
                }
                let group = if let Some(cached) = sdef_cache.get(&sdef_idx) {
                    Arc::clone(cached)
                } else {
                    let mut list = Vec::new();
                    if let Some(sdef) = fev.sound_defs.get(sdef_idx as usize) {
                        for entry in &sdef.entries {
                            if let FevSoundEntryKind::Wave {
                                wavebank_name: Some(wb_name),
                                sample_index,
                                ..
                            } = &entry.kind
                            {
                                let shared_wb = self.intern_bank_lower(wb_name);
                                list.push(WeightedWaveCandidate {
                                    wavebank_name: shared_wb,
                                    sample_index: *sample_index,
                                    weight: entry.weight,
                                });
                            }
                        }
                    }
                    let built: Arc<[WeightedWaveCandidate]> = Arc::from(list);
                    sdef_cache.insert(sdef_idx, Arc::clone(&built));
                    built
                };
                if !group.is_empty() {
                    groups.push(group);
                }
            }

            let indexed = IndexedFevEvent {
                canonical_path: ev.path.clone(),
                candidates: groups,
                volume: ev.volume,
                is_3d: ev.is_3d,
                looping: ev.looping,
            };

            let norm_path = normalize_event_path(&ev.path);
            if !norm_path.is_empty() {
                self.events.insert(norm_path, indexed.clone());
            }
            let norm_rel = normalize_event_path(&ev.relative_path);
            if !norm_rel.is_empty() {
                self.relative_events.entry(norm_rel).or_insert(indexed);
            }
        }
    }

    fn ensure_fsb_bank_loaded(&mut self, bank_key: &Arc<str>) -> Option<&mut CachedFsbBank> {
        if self.bank_cache.entries.contains_key(bank_key) {
            return self.bank_cache.get_mut(bank_key.as_ref());
        }
        let path = self.fsb_paths.get(bank_key)?.clone();
        let bank = load_fsb_header_only(&path)?;
        self.bank_cache.insert(Arc::clone(bank_key), path, bank)
    }

    fn decode_fsb_sample(&mut self, bank_key: &Arc<str>, sample_index: u32) -> Option<(Vec<f32>, bool)> {
        let cached = self.ensure_fsb_bank_loaded(bank_key)?;
        let idx = sample_index as usize;
        let sample = cached.bank.samples.get(idx)?;
        let payload_len = sample.data_range.len();
        if payload_len == 0 || payload_len > MAX_SAMPLE_PAYLOAD_BYTES {
            return None;
        }
        let abs_start = cached
            .bank
            .header
            .data_offset
            .checked_add(sample.data_range.start)?;
        let codec = cached.bank.header.codec;
        let channels = sample.channels;
        let sample_rate = sample.sample_rate;
        let sample_count = sample.sample_count;
        let path = cached.path.clone();

        let (pcm_f32, is_vorbis) = match codec {
            Fsb5Codec::Vorbis => {
                let mut payload = vec![0u8; payload_len];
                let mut file = File::open(&path).ok()?;
                file.seek(SeekFrom::Start(abs_start as u64)).ok()?;
                file.read_exact(&mut payload).ok()?;
                let decoded = cached.bank.decode_vorbis_sample_payload(idx, &payload).ok()?;
                let stereo = resample_to_44k_stereo(
                    &decoded.samples_f32,
                    decoded.channels,
                    decoded.sample_rate,
                );
                return (!stereo.is_empty()).then_some((stereo, true));
            }
            Fsb5Codec::Pcm16 => {
                let mut payload = vec![0u8; payload_len];
                let mut file = File::open(&path).ok()?;
                file.seek(SeekFrom::Start(abs_start as u64)).ok()?;
                file.read_exact(&mut payload).ok()?;
                let avail = payload.len() / 2;
                let max_vals = (sample_count as usize)
                    .checked_mul(usize::from(channels.max(1)))
                    .map(|m| m.min(avail))
                    .unwrap_or(avail);
                let mut out = Vec::with_capacity(max_vals);
                for i in 0..max_vals {
                    let s = i16::from_le_bytes([payload[i * 2], payload[i * 2 + 1]]);
                    out.push(f32::from(s) / 32768.0);
                }
                (out, false)
            }
            Fsb5Codec::Pcm8 => {
                let mut payload = vec![0u8; payload_len];
                let mut file = File::open(&path).ok()?;
                file.seek(SeekFrom::Start(abs_start as u64)).ok()?;
                file.read_exact(&mut payload).ok()?;
                let max_vals = (sample_count as usize)
                    .checked_mul(usize::from(channels.max(1)))
                    .map(|m| m.min(payload.len()))
                    .unwrap_or(payload.len());
                let out = payload[..max_vals]
                    .iter()
                    .map(|&b| ((i16::from(b) - 128) << 8) as f32 / 32768.0)
                    .collect();
                (out, false)
            }
            Fsb5Codec::PcmFloat => {
                let mut payload = vec![0u8; payload_len];
                let mut file = File::open(&path).ok()?;
                file.seek(SeekFrom::Start(abs_start as u64)).ok()?;
                file.read_exact(&mut payload).ok()?;
                let avail = payload.len() / 4;
                let max_vals = (sample_count as usize)
                    .checked_mul(usize::from(channels.max(1)))
                    .map(|m| m.min(avail))
                    .unwrap_or(avail);
                let mut out = Vec::with_capacity(max_vals);
                for i in 0..max_vals {
                    let f = f32::from_le_bytes([
                        payload[i * 4],
                        payload[i * 4 + 1],
                        payload[i * 4 + 2],
                        payload[i * 4 + 3],
                    ]);
                    out.push(if f.is_finite() { f.clamp(-1.0, 1.0) } else { 0.0 });
                }
                (out, false)
            }
            _ => {
                let meta = std::fs::metadata(&path).ok()?;
                if meta.len() > MAX_FULL_BANK_FALLBACK_BYTES {
                    return None;
                }
                let full_bytes = std::fs::read(&path).ok()?;
                let out = cached.bank.decode_sample_f32(&full_bytes, idx).ok()?;
                (out, false)
            }
        };

        let stereo = resample_to_44k_stereo(&pcm_f32, channels, sample_rate);
        (!stereo.is_empty()).then_some((stereo, is_vorbis))
    }

    /// Read-only cache telemetry: `(bank_entries, pcm_clips, pcm_bytes, pcm_decoded_new)`.
    pub fn cache_diag(&self) -> (usize, usize, usize, u64) {
        (
            self.bank_cache.entries.len(),
            self.pcm_cache.entries.len(),
            self.pcm_cache.total_bytes,
            self.stats.pcm_decoded_new,
        )
    }

    #[cfg(test)]
    fn cache_lens(&self) -> (usize, usize) {
        (self.bank_cache.len(), self.pcm_cache.len())
    }
}

/// Normalize official DST Lua `SoundEmitter:PlaySound(...)` paths for `.fev` lookup.
///
/// Strips leading/trailing slashes, converts backslashes to `/`, collapses duplicate `/`,
/// and lowercases ASCII characters.
pub fn normalize_event_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_slash = true;
    for ch in trimmed.chars() {
        let mapped = if ch == '\\' {
            '/'
        } else {
            ch.to_ascii_lowercase()
        };
        if mapped == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(mapped);
            prev_slash = false;
        }
    }
    while out.ends_with('/') {
        out.pop();
    }
    out
}

fn load_fsb_header_only(path: &Path) -> Option<Fsb5Bank> {
    let mut file = File::open(path).ok()?;
    let mut hdr_buf = [0u8; 64];
    file.read_exact(&mut hdr_buf).ok()?;
    let header = Fsb5Bank::parse_header(&hdr_buf).ok()?;
    if header.data_offset < header.header_size || header.data_offset > MAX_FSB_HEADER_BYTES {
        return None;
    }
    let mut prefix = vec![0u8; header.data_offset];
    let copy_len = header.data_offset.min(hdr_buf.len());
    prefix[..copy_len].copy_from_slice(&hdr_buf[..copy_len]);
    if header.data_offset > hdr_buf.len() {
        file.read_exact(&mut prefix[hdr_buf.len()..]).ok()?;
    }
    Fsb5Bank::parse_header_only(&prefix).ok()
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn derive_event_seed(guid: u32, event_path: &str, name: Option<&str>, seq: u64) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mut mix_bytes = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    };
    mix_bytes(&guid.to_le_bytes());
    mix_bytes(event_path.as_bytes());
    if let Some(n) = name {
        mix_bytes(&[0xFF]);
        mix_bytes(n.as_bytes());
    }
    mix_bytes(&seq.to_le_bytes());
    splitmix64(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use std::sync::atomic::{AtomicU64, Ordering};

    use opendst_formats::fev::FEV_VERSION_4_5;

    use crate::audio::{AmbientBed, MAX_VOICES};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn make_temp_dir(tag: &str) -> PathBuf {
        let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "opendst_fev_audio_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn push_lstr(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn build_chunk(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len() + 1);
        out.extend_from_slice(tag);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn build_strr(strings: &[&str]) -> (Vec<u8>, Vec<u32>) {
        let mut offsets = Vec::with_capacity(strings.len());
        let mut blob = Vec::new();
        for s in strings {
            offsets.push(blob.len() as u32);
            blob.extend_from_slice(s.as_bytes());
            blob.push(0);
        }
        let mut payload = Vec::new();
        payload.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        for off in &offsets {
            payload.extend_from_slice(&off.to_le_bytes());
        }
        payload.extend_from_slice(&blob);
        (build_chunk(b"STRR", &payload), offsets)
    }

    fn build_synthetic_fev(
        project_name: &str,
        wavebanks: &[&str],
        group_name: &str,
        events: &[(&str, u16)],
        sound_defs: &[(&str, &[(u32, u32, u32)])], // (name, &[(weight, wb_idx, sample_idx)])
    ) -> Vec<u8> {
        let params: Vec<(f32, bool)> = vec![(0.75, true); events.len()];
        build_synthetic_fev_ex(project_name, wavebanks, group_name, events, &params, sound_defs)
    }

    fn build_synthetic_fev_ex(
        project_name: &str,
        wavebanks: &[&str],
        group_name: &str,
        events: &[(&str, u16)],
        event_params: &[(f32, bool)], // (volume, is_3d)
        sound_defs: &[(&str, &[(u32, u32, u32)])], // (name, &[(weight, wb_idx, sample_idx)])
    ) -> Vec<u8> {
        let mut strings: Vec<String> = vec![group_name.into()];
        let mut ev_name_idxs = Vec::new();
        for (ev_name, _) in events {
            ev_name_idxs.push(strings.len() as u32);
            strings.push((*ev_name).into());
        }
        let mut sdef_name_idxs = Vec::new();
        for (sdef_name, _) in sound_defs {
            sdef_name_idxs.push(strings.len() as u32);
            strings.push((*sdef_name).into());
        }
        let str_refs: Vec<&str> = strings.iter().map(String::as_str).collect();
        let (strr_chunk, _) = build_strr(&str_refs);

        let mut lgcy = Vec::new();
        lgcy.extend_from_slice(&0xA8u32.to_le_bytes());
        lgcy.extend_from_slice(&0xE0u32.to_le_bytes());
        push_lstr(&mut lgcy, project_name);
        // Wavebanks.
        lgcy.extend_from_slice(&(wavebanks.len() as u32).to_le_bytes());
        lgcy.extend_from_slice(&1u32.to_le_bytes()); // global wavebank flags
        for (wi, wb) in wavebanks.iter().enumerate() {
            lgcy.extend_from_slice(&0x200u32.to_le_bytes());
            lgcy.extend_from_slice(&30u32.to_le_bytes());
            lgcy.extend_from_slice(&(0x0102_0304_0506_0708u64 + wi as u64).to_le_bytes());
            lgcy.extend_from_slice(&0u32.to_le_bytes());
            push_lstr(&mut lgcy, wb);
        }
        // Master category (0 children).
        push_lstr(&mut lgcy, "master");
        lgcy.extend_from_slice(&1.0f32.to_le_bytes());
        lgcy.extend_from_slice(&[0u8; 12]);
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        // 1 root group with simple events.
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // group name idx = group_name
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // 0 user props
        lgcy.extend_from_slice(&0u32.to_le_bytes()); // 0 subgroups
        lgcy.extend_from_slice(&(events.len() as u32).to_le_bytes());

        for (i, &(_, sdef_idx)) in events.iter().enumerate() {
            let (ev_vol, ev_is_3d) = event_params.get(i).copied().unwrap_or((0.75, true));
            let mode_flags: u16 = if ev_is_3d { 0x0010 } else { 0x0000 };
            lgcy.extend_from_slice(&0x10u32.to_le_bytes()); // EVENT_TYPE_SIMPLE
            lgcy.extend_from_slice(&ev_name_idxs[i].to_le_bytes());
            lgcy.extend_from_slice(&[0x11u8; 16]); // guid
            lgcy.extend_from_slice(&ev_vol.to_le_bytes()); // volume
            lgcy.extend_from_slice(&0.0f32.to_le_bytes()); // pitch
            lgcy.extend_from_slice(&0.0f32.to_le_bytes()); // pitch_rand
            lgcy.extend_from_slice(&0.0f32.to_le_bytes()); // vol_rand
            lgcy.extend_from_slice(&128u32.to_le_bytes()); // priority
            lgcy.extend_from_slice(&4u32.to_le_bytes()); // max_playbacks
            lgcy.extend_from_slice(&10_000u32.to_le_bytes()); // steal_priority
            lgcy.extend_from_slice(&mode_flags.to_le_bytes()); // 3D flag
            lgcy.extend_from_slice(&0x0028u16.to_le_bytes()); // rolloff
            lgcy.extend_from_slice(&3.0f32.to_le_bytes()); // min_dist
            lgcy.extend_from_slice(&30.0f32.to_le_bytes()); // max_dist
            lgcy.extend_from_slice(&[0u8; 104]); // fixed header tail
            lgcy.extend_from_slice(&1u32.to_le_bytes()); // oneshot = 1
            lgcy.extend_from_slice(&sdef_idx.to_le_bytes());
            lgcy.extend_from_slice(&[0u8; 56]); // sound instance tail
            lgcy.extend_from_slice(&1u32.to_le_bytes()); // 1 category
            push_lstr(&mut lgcy, "set_sfx/sfx");
        }

        // 1 sounddef property block (74 bytes).
        lgcy.extend_from_slice(&1u32.to_le_bytes());
        let mut sdp = [0u8; 74];
        sdp[..4].copy_from_slice(&2u32.to_le_bytes());
        lgcy.extend_from_slice(&sdp);

        // SoundDefs.
        lgcy.extend_from_slice(&(sound_defs.len() as u32).to_le_bytes());
        for (si, &(_, entries)) in sound_defs.iter().enumerate() {
            lgcy.extend_from_slice(&sdef_name_idxs[si].to_le_bytes());
            lgcy.extend_from_slice(&0u32.to_le_bytes()); // props_idx
            lgcy.extend_from_slice(&(entries.len() as u32).to_le_bytes());
            for (ei, &(weight, wb_idx, sample_idx)) in entries.iter().enumerate() {
                lgcy.extend_from_slice(&0u32.to_le_bytes()); // wave entry kind
                lgcy.extend_from_slice(&weight.to_le_bytes());
                push_lstr(&mut lgcy, &format!("sfx/src_{ei}.wav"));
                lgcy.extend_from_slice(&wb_idx.to_le_bytes());
                lgcy.extend_from_slice(&sample_idx.to_le_bytes());
                lgcy.extend_from_slice(&450u32.to_le_bytes()); // duration ms
            }
        }
        // 0 reverbs + 8-byte trailer.
        lgcy.extend_from_slice(&0u32.to_le_bytes());
        lgcy.extend_from_slice(&[8, 0, 0, 0, b'c', b'o', b'm', b'p']);

        let mut lang = Vec::new();
        lang.extend_from_slice(&1u32.to_le_bytes());
        push_lstr(&mut lang, "default");

        let mut prop = Vec::new();
        push_lstr(&mut prop, project_name);

        let mut proj_body = Vec::from(&b"PROJ"[..]);
        proj_body.extend_from_slice(&build_chunk(b"PROP", &prop));
        proj_body.extend_from_slice(&build_chunk(b"LGCY", &lgcy));
        proj_body.extend_from_slice(&strr_chunk);
        proj_body.extend_from_slice(&build_chunk(b"LANG", &lang));

        let mut riff_body = Vec::from(&b"FEV "[..]);
        riff_body.extend_from_slice(&build_chunk(b"FMT ", &FEV_VERSION_4_5.to_le_bytes()));
        riff_body.extend_from_slice(&build_chunk(b"LIST", &proj_body));
        build_chunk(b"RIFF", &riff_body)
    }

    fn build_synthetic_fsb5_pcm16(freqs_hz: &[f32], sample_rate: u32, frames: usize) -> Vec<u8> {
        let mut sample_headers = Vec::new();
        let mut data = Vec::new();
        let freq_idx = if sample_rate == 44_100 { 8u64 } else { 5u64 };
        for &freq in freqs_hz {
            let offset_units = (data.len() / 16) as u64;
            let raw_header = (freq_idx << 1)
                | ((offset_units & 0x0FFF_FFFF) << 6)
                | ((frames as u64) << 34);
            sample_headers.extend_from_slice(&raw_header.to_le_bytes());
            for f in 0..frames {
                let t = f as f32 / sample_rate as f32;
                let s = ((t * freq * TAU).sin() * 16_000.0) as i16;
                data.extend_from_slice(&s.to_le_bytes());
            }
            while data.len() % 16 != 0 {
                data.push(0);
            }
        }
        let mut out = Vec::with_capacity(60 + sample_headers.len() + data.len());
        out.extend_from_slice(b"FSB5");
        out.extend_from_slice(&1u32.to_le_bytes()); // version 1
        out.extend_from_slice(&(freqs_hz.len() as u32).to_le_bytes());
        out.extend_from_slice(&(sample_headers.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // name_size
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&Fsb5Codec::Pcm16.raw().to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // zero
        out.extend_from_slice(&0u32.to_le_bytes()); // flags
        out.extend_from_slice(&[0u8; 16]); // hash
        out.extend_from_slice(&[0u8; 8]); // dummy
        out.extend_from_slice(&sample_headers);
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn normalize_event_path_handles_slashes_backslashes_and_case() {
        assert_eq!(
            normalize_event_path("///DontStarve\\Wilson//Attack_Whoosh/"),
            "dontstarve/wilson/attack_whoosh"
        );
        assert_eq!(
            normalize_event_path("  turnoftides\\common\\boat_sink  "),
            "turnoftides/common/boat_sink"
        );
        assert_eq!(normalize_event_path("///"), "");
    }

    #[test]
    fn synthetic_router_weights_lru_named_kill_and_headless_mix() {
        let dir = make_temp_dir("pipeline");
        let fsb_a = build_synthetic_fsb5_pcm16(&[440.0, 880.0], 44_100, 2_048);
        let fsb_b = build_synthetic_fsb5_pcm16(&[330.0], 44_100, 2_048);
        let fsb_c = build_synthetic_fsb5_pcm16(&[550.0], 44_100, 2_048);
        std::fs::write(dir.join("synth_a.fsb"), fsb_a).expect("write fsb_a");
        std::fs::write(dir.join("synth_b.fsb"), fsb_b).expect("write fsb_b");
        std::fs::write(dir.join("synth_c.fsb"), fsb_c).expect("write fsb_c");
        std::fs::write(dir.join("corrupt.fev"), b"NOT_A_RIFF_FEV").expect("write corrupt fev");
        std::fs::write(dir.join("notes.txt"), b"ignore me").expect("write txt");

        let fev = build_synthetic_fev(
            "SynthProj",
            &["synth_a", "synth_b", "synth_c"],
            "combat",
            &[
                ("attack_whoosh", 0),
                ("alt_b", 1),
                ("alt_c", 2),
            ],
            &[
                ("s_weighted", &[(9, 0, 0), (1, 0, 1)]),
                ("s_b", &[(1, 1, 0)]),
                ("s_c", &[(1, 2, 0)]),
            ],
        );
        std::fs::write(dir.join("synth.fev"), fev).expect("write synth fev");

        let mut router = FevAudioRouter::with_cache_limits(2, 2, 1024 * 1024);
        let loaded = router.mount_sound_dir(&dir);
        assert_eq!(loaded, 1);
        assert_eq!(router.skipped_fev_files(), 1);
        assert_eq!(router.stats().fev_files_loaded, 1);
        assert_eq!(router.stats().fev_events_indexed, 3);
        assert_eq!(router.stats().fsb_banks_indexed, 3);

        // Path normalization + relative fallback + deterministic weighted selection.
        let mut seen0 = 0usize;
        let mut seen1 = 0usize;
        for seed in 0..80u64 {
            let clip = router
                .resolve_and_decode("\\SynthProj//Combat\\Attack_Whoosh/", seed)
                .expect("resolve full normalized path");
            assert_eq!(clip.event_path, "SynthProj/combat/attack_whoosh");
            assert!(!clip.is_vorbis);
            if clip.sample_index == 0 {
                seen0 += 1;
            } else {
                seen1 += 1;
            }
        }
        assert!(seen0 > seen1 && seen1 > 0, "expected weighted split, got {seen0}/{seen1}");
        let rel = router
            .resolve_and_decode("combat/attack_whoosh", 42)
            .expect("relative fallback path");
        assert_eq!(rel.event_path, "SynthProj/combat/attack_whoosh");
        let hits_before = router.stats().pcm_cache_hits;
        assert!(hits_before > 0);
        let _ = router
            .resolve_and_decode("synthproj/combat/attack_whoosh", 42)
            .expect("deterministic repeat hit");
        assert_eq!(router.stats().pcm_cache_hits, hits_before + 1);

        // Bounded bank & PCM LRU eviction verification (max 2 banks, max 2 clips).
        let _ = router.resolve_and_decode("synthproj/combat/alt_b", 1).expect("alt_b");
        let _ = router.resolve_and_decode("synthproj/combat/alt_c", 1).expect("alt_c");
        let (banks_cached, clips_cached) = router.cache_lens();
        assert!(banks_cached <= 2 && clips_cached <= 2);
        let decoded_before = router.stats().pcm_decoded_new;
        let _ = router.resolve_and_decode("synthproj/combat/alt_b", 1).expect("alt_b still cached");
        assert_eq!(router.stats().pcm_decoded_new, decoded_before);

        // Named voice playback + kill + mute + polyphony cap + NaN safety.
        let mut engine = AudioEngine::new_headless(false);
        engine.set_ambient(AmbientBed::None, 0.0);
        assert!(router.ingest_sound_event(
            &mut engine,
            7,
            "synthproj/combat/alt_b",
            Some("loop_a"),
            1.0,
            (1.0, 0.0),
            false,
        ));
        let active_pcm = engine.mix_block_for_test(256);
        assert!(active_pcm.iter().any(|&s| s.abs() > 100));

        // Kill stops the active named voice immediately.
        assert!(router.ingest_sound_event(
            &mut engine,
            7,
            "synthproj/combat/alt_b",
            Some("loop_a"),
            0.0,
            (0.0, 0.0),
            true,
        ));
        let stopped_pcm = engine.mix_block_for_test(256);
        assert!(stopped_pcm.iter().all(|&s| s == 0));
        assert_eq!(router.stats().kill_events, 1);

        // Non-finite volume rejected; non-finite coords fall back safely without NaN.
        assert!(!router.ingest_sound_event(
            &mut engine,
            9,
            "synthproj/combat/alt_b",
            None,
            f32::NAN,
            (0.0, 0.0),
            false,
        ));
        assert!(router.ingest_sound_event(
            &mut engine,
            9,
            "synthproj/combat/alt_b",
            None,
            1.0,
            (f32::INFINITY, f32::NAN),
            false,
        ));

        // Polyphony cap + mute enforcement.
        for i in 0..48u32 {
            let _ = router.ingest_sound_event(
                &mut engine,
                100 + i,
                "synthproj/combat/alt_c",
                None,
                1.0,
                (0.0, 0.0),
                false,
            );
        }
        assert!(engine.telemetry().active_voices <= MAX_VOICES);
        engine.set_muted(true);
        let muted = engine.mix_block_for_test(256);
        assert!(muted.iter().all(|&s| s == 0));

        // Unresolved event honesty + serde stats round-trip + recent cap <= 16.
        assert!(!router.ingest_sound_event(
            &mut engine,
            1,
            "nonexistent/missing/sound",
            None,
            1.0,
            (0.0, 0.0),
            false,
        ));
        assert!(router.stats().events_unresolved >= 1);
        assert!(router.stats().last_resolved_samples.len() <= MAX_RECENT_RESOLVED_SAMPLES);
        let json = serde_json::to_string(router.stats()).expect("serialize stats");
        let parsed: FevAudioStats = serde_json::from_str(&json).expect("deserialize stats");
        assert_eq!(&parsed, router.stats());
        engine.set_fev_audio_stats(parsed);
        assert_eq!(engine.fev_audio_stats(), Some(router.stats()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mounts_real_steam_fev_and_decodes_official_events_if_present() {
        let Ok(install) = opendst_vfs::DstInstallation::discover() else {
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            return;
        };
        let mut router = FevAudioRouter::new();
        let loaded = router.mount_vfs(&vfs);
        assert!(loaded >= 50, "expected >= 50 real .fev files, got {loaded}");
        assert!(
            router.stats().fev_events_indexed >= 5000,
            "expected >= 5000 real .fev events, got {}",
            router.stats().fev_events_indexed
        );
        assert!(
            router.stats().fsb_banks_indexed >= 50,
            "expected >= 50 real .fsb banks, got {}",
            router.stats().fsb_banks_indexed
        );

        let mut engine = AudioEngine::new_headless(false);
        engine.set_ambient(AmbientBed::None, 0.0);

        let candidates = [
            "dontstarve/wilson/attack_whoosh",
            "dontstarve/common/fireAddFuel",
            "dontstarve/common/cookingpot_open",
            "dontstarve/forest/treeCrumble",
            "dontstarve/characters/wilson/hurt",
            "wanda1/wanda/portal_entrance_pre",
        ];
        let mut resolved_ok = Vec::new();
        for ev in candidates {
            if router.ingest_sound_event(&mut engine, 42, ev, None, 1.0, (0.5, -0.5), false) {
                resolved_ok.push(ev);
            }
        }
        assert!(
            resolved_ok.len() >= 4,
            "expected >= 4 real DST events to resolve & decode, resolved={resolved_ok:?}, stats={:?}",
            router.stats()
        );

        let mixed = engine.mix_block_for_test(4096);
        let sum_sq: f64 = mixed
            .iter()
            .map(|&s| {
                let v = f64::from(s) / 32768.0;
                v * v
            })
            .sum();
        let rms = (sum_sq / mixed.len() as f64).sqrt();
        eprintln!(
            "FevAudioRouter real-Steam report: loaded={}, events={}, fsb_banks={}, resolved={resolved_ok:?}, pcm_new={}, pcm_hits={}, decode_err={}, rms={rms:.4}",
            router.stats().fev_files_loaded,
            router.stats().fev_events_indexed,
            router.stats().fsb_banks_indexed,
            router.stats().pcm_decoded_new,
            router.stats().pcm_cache_hits,
            router.stats().decode_errors,
        );
        assert!(rms.is_finite() && rms > 0.005, "expected non-silent real Vorbis RMS, got {rms}");
        assert!(
            engine.telemetry().vorbis_decoded_real_count >= 4,
            "expected honest real Vorbis telemetry, got {:?}",
            engine.telemetry()
        );
    }

    #[test]
    fn load_fsb_header_only_handles_60_byte_v1_header_without_panic() {
        let dir = make_temp_dir("fsb_hdr60");
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(b"FSB5");
        bytes.extend_from_slice(&1u32.to_le_bytes()); // version 1 (60-byte header)
        bytes.extend_from_slice(&0u32.to_le_bytes()); // num_samples = 0
        bytes.extend_from_slice(&0u32.to_le_bytes()); // sample_header_size = 0
        bytes.extend_from_slice(&0u32.to_le_bytes()); // name_table_size = 0
        bytes.extend_from_slice(&0u32.to_le_bytes()); // data_size = 0
        bytes.extend_from_slice(&Fsb5Codec::Pcm16.raw().to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes()); // zero
        bytes.extend_from_slice(&0u32.to_le_bytes()); // flags
        bytes.extend_from_slice(&[0u8; 16]); // hash
        bytes.extend_from_slice(&[0u8; 8]); // dummy
        assert_eq!(bytes.len(), 60);
        bytes.extend_from_slice(&[0u8; 4]); // total file len = 64 >= hdr_buf.len()
        let path = dir.join("empty_v1.fsb");
        std::fs::write(&path, &bytes).expect("write 60-byte header fsb");

        let bank = load_fsb_header_only(&path).expect("60-byte v1 FSB5 header must load cleanly");
        assert_eq!(bank.header.header_size, 60);
        assert_eq!(bank.header.data_offset, 60);
        assert_eq!(bank.header.num_samples, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn router_applies_event_volume_and_bypasses_3d_for_2d_events() {
        let dir = make_temp_dir("vol_and_2d");
        let fsb = build_synthetic_fsb5_pcm16(&[440.0], 44_100, 1_024);
        std::fs::write(dir.join("tone.fsb"), fsb).expect("write tone.fsb");
        let fev = build_synthetic_fev_ex(
            "VolProj",
            &["tone"],
            "fx",
            &[
                ("loud_3d", 0),
                ("quiet_3d", 0),
                ("ui_2d", 0),
            ],
            &[
                (1.0, true),
                (0.25, true),
                (1.0, false),
            ],
            &[("s_tone", &[(1, 0, 0)])],
        );
        std::fs::write(dir.join("vol.fev"), fev).expect("write vol.fev");

        let mut router = FevAudioRouter::new();
        assert_eq!(router.mount_sound_dir(&dir), 1);

        let measure_rms = |samples: &[i16]| -> f64 {
            let sum_sq: f64 = samples
                .iter()
                .map(|&s| {
                    let v = f64::from(s) / 32768.0;
                    v * v
                })
                .sum();
            (sum_sq / samples.len() as f64).sqrt()
        };

        let mut eng_loud = AudioEngine::new_headless(false);
        eng_loud.set_ambient(AmbientBed::None, 0.0);
        assert!(router.ingest_sound_event(&mut eng_loud, 1, "volproj/fx/loud_3d", None, 1.0, (0.0, 0.0), false));
        let rms_loud = measure_rms(&eng_loud.mix_block_for_test(512));

        let mut eng_quiet = AudioEngine::new_headless(false);
        eng_quiet.set_ambient(AmbientBed::None, 0.0);
        assert!(router.ingest_sound_event(&mut eng_quiet, 2, "volproj/fx/quiet_3d", None, 1.0, (0.0, 0.0), false));
        let rms_quiet = measure_rms(&eng_quiet.mix_block_for_test(512));

        let ratio = rms_quiet / rms_loud;
        assert!(
            rms_loud > 0.05 && (0.20..=0.35).contains(&ratio),
            "expected ~0.25 event_volume scaling, got loud={rms_loud:.4}, quiet={rms_quiet:.4}, ratio={ratio:.4}"
        );

        // 2D event ignores distance > MAX_AUDIBLE_DIST and keeps center pan.
        let mut eng_2d = AudioEngine::new_headless(false);
        eng_2d.set_ambient(AmbientBed::None, 0.0);
        assert!(router.ingest_sound_event(&mut eng_2d, 3, "volproj/fx/ui_2d", None, 1.0, (500.0, 0.0), false));
        let pcm_2d = eng_2d.mix_block_for_test(512);
        let rms_2d = measure_rms(&pcm_2d);
        assert!((rms_2d - rms_loud).abs() < 0.01, "expected 2D rms ({rms_2d:.4}) to match origin ({rms_loud:.4})");
        assert_eq!(pcm_2d[10], pcm_2d[11], "expected center pan for 2D event");

        // 3D event at (500, 0) is culled.
        assert!(!router.ingest_sound_event(&mut eng_2d, 4, "volproj/fx/loud_3d", None, 1.0, (500.0, 0.0), false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn register_fsb_path_and_remount_invalidate_stale_cache_and_track_dir_errors() {
        let dir = make_temp_dir("invalidate");
        let path_v1 = dir.join("swap.fsb");
        let path_v2 = dir.join("swap_v2.fsb");
        std::fs::write(&path_v1, build_synthetic_fsb5_pcm16(&[440.0], 44_100, 512))
            .expect("write v1 fsb");
        std::fs::write(&path_v2, build_synthetic_fsb5_pcm16(&[880.0], 44_100, 1_024))
            .expect("write v2 fsb");
        let fev = build_synthetic_fev(
            "SwapProj",
            &["swap"],
            "fx",
            &[("ping", 0)],
            &[("s_ping", &[(1, 0, 0)])],
        );
        std::fs::write(dir.join("swap.fev"), fev).expect("write swap.fev");

        let mut router = FevAudioRouter::new();
        assert_eq!(router.mount_sound_dir(&dir), 1);
        assert_eq!(router.skipped_dir_errors(), 0);

        let clip1 = router
            .resolve_and_decode("swapproj/fx/ping", 1)
            .expect("decode v1");
        assert_eq!(clip1.samples_stereo.len(), 512 * 2);
        assert_eq!(router.cache_lens(), (1, 1));
        assert!(router.pcm_cache.total_bytes() > 0);
        let decoded_after_v1 = router.stats().pcm_decoded_new;

        // Replacing bank path evicts both bank header and PCM cache entries.
        router.register_fsb_path("SWAP", path_v2);
        assert_eq!(router.cache_lens(), (0, 0));
        assert_eq!(router.pcm_cache.total_bytes(), 0);

        let clip2 = router
            .resolve_and_decode("swapproj/fx/ping", 1)
            .expect("decode v2");
        assert_eq!(clip2.samples_stereo.len(), 1_024 * 2);
        assert_eq!(router.stats().pcm_decoded_new, decoded_after_v1 + 1);

        // Remounting overwrites swap.fsb and invalidates cached v2 audio.
        assert_eq!(router.mount_sound_dir(&dir), 1);
        assert_eq!(router.cache_lens(), (0, 0));
        assert_eq!(router.pcm_cache.total_bytes(), 0);
        let clip3 = router
            .resolve_and_decode("swapproj/fx/ping", 1)
            .expect("decode remounted v1");
        assert_eq!(clip3.samples_stereo.len(), 512 * 2);

        // Passing a regular file to mount_sound_dir records a dir error instead of swallowing it.
        assert_eq!(router.mount_sound_dir(&path_v1), 0);
        assert_eq!(router.skipped_dir_errors(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
