//! Client-only real-time audio mixer, FSB5 sound bank catalog, and Windows `winmm` output.
//!
//! Keeps zero audio dependencies in `opendst-server` and `opendst-sim`. When `muted` is true,
//! on non-Windows targets, or when no audio device is available (e.g. headless E2E runners),
//! mixing runs cleanly in silent headless mode without failing.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_4, TAU};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use opendst_formats::fsb5::{Fsb5Bank, Fsb5Codec};
use opendst_formats::FormatError;
use opendst_sim::{AudioEvent, AudioEventKind};
use opendst_vfs::VirtualFs;

pub const SAMPLE_RATE: u32 = 44_100;
pub const CHANNELS: u16 = 2;
pub const MAX_VOICES: usize = 32;

const MAX_AUDIBLE_DIST: f32 = 64.0;
const DIST_HALF_SCALE: f32 = 12.0;
const PAN_SCALE: f32 = 18.0;
const MAX_DECODED_PCM_BANK_BYTES: u64 = 3 * 1024 * 1024;
const MAX_DECODED_SAMPLES_PER_BANK: usize = 16;
const MAX_LRU_CLIPS: usize = 64;
const MAX_LRU_PCM_BYTES: usize = 16 * 1024 * 1024;
const MAX_VORBIS_SAMPLE_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

/// Client-side Foley categories tuned to *Don't Starve Together* sound design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FoleyKind {
    Footstep,
    Chop,
    Mine,
    WeaponSwing,
    HitImpact,
    Hurt,
    Eat,
    Craft,
    Deploy,
    CampfireIgnite,
    CookFinish,
    PhaseChange,
    Thunder,
    BossRoar,
    PortalHum,
    Prototype,
    PerkProc,
    UiClick,
}

impl FoleyKind {
    pub fn from_sim_kind(kind: AudioEventKind) -> Self {
        match kind {
            AudioEventKind::Swing => Self::WeaponSwing,
            AudioEventKind::Hit => Self::HitImpact,
            AudioEventKind::Chop => Self::Chop,
            AudioEventKind::Mine => Self::Mine,
            AudioEventKind::Prototype => Self::Prototype,
            AudioEventKind::CookFinish => Self::CookFinish,
            AudioEventKind::PhaseChange => Self::PhaseChange,
            AudioEventKind::Thunder => Self::Thunder,
            AudioEventKind::BossRoar => Self::BossRoar,
            AudioEventKind::PerkProc => Self::PerkProc,
        }
    }

    pub fn from_raw_u8(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::WeaponSwing),
            2 => Some(Self::HitImpact),
            3 => Some(Self::Chop),
            4 => Some(Self::Mine),
            5 => Some(Self::Prototype),
            6 => Some(Self::CookFinish),
            7 => Some(Self::PhaseChange),
            8 => Some(Self::Thunder),
            9 => Some(Self::BossRoar),
            10 => Some(Self::PerkProc),
            _ => None,
        }
    }
}

/// Looping procedural ambient soundscape bed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AmbientBed {
    #[default]
    DayBreeze,
    DuskCrickets,
    NightCrickets,
    FireCrackle,
    RainPatter,
    CaveDrip,
    None,
}

/// Independent gain controls (`0.0..=1.5`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeControls {
    pub master: f32,
    pub sfx: f32,
    pub ambient: f32,
}

impl Default for VolumeControls {
    fn default() -> Self {
        Self {
            master: 0.75,
            sfx: 0.90,
            ambient: 0.35,
        }
    }
}

/// Lock-free runtime audio telemetry snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioTelemetry {
    pub backend_active: bool,
    pub muted: bool,
    pub fsb_banks_indexed: u32,
    pub fsb_samples_indexed: u32,
    pub voices_played: u64,
    pub samples_mixed: u64,
    pub active_voices: usize,
    /// Number of played voices backed by real decoded FSB5 Mode-15 Vorbis PCM.
    pub vorbis_decoded_real_count: u64,
    /// Number of played voices that honestly fell back to procedural Foley synthesis.
    pub foley_fallback_count: u64,
}

/// Indexed metadata for a mounted FSB5 bank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioCatalogEntry {
    pub bank_name: String,
    pub codec: Fsb5Codec,
    pub sample_count: u32,
    pub sample_names: Vec<String>,
}

#[derive(Clone)]
struct DecodedClip {
    /// Interleaved stereo `f32` PCM already resampled to `SAMPLE_RATE` (44.1 kHz).
    samples_stereo: Arc<[f32]>,
    is_vorbis: bool,
}

impl DecodedClip {
    fn byte_size(&self) -> usize {
        self.samples_stereo.len() * std::mem::size_of::<f32>()
    }
}

struct LruEntry {
    clip: DecodedClip,
    last_used: u64,
}

struct PcmLruCache {
    entries: HashMap<String, LruEntry>,
    total_bytes: usize,
    clock: u64,
    max_clips: usize,
    max_bytes: usize,
}

impl PcmLruCache {
    fn new(max_clips: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            clock: 0,
            max_clips,
            max_bytes,
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    fn get(&mut self, key: &str) -> Option<DecodedClip> {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.last_used = self.clock;
        Some(entry.clip.clone())
    }

    fn insert(&mut self, key: String, clip: DecodedClip) {
        let new_bytes = clip.byte_size();
        if self.max_clips == 0 || new_bytes > self.max_bytes {
            return;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.clip.byte_size());
        }
        while self.entries.len() >= self.max_clips
            || self.total_bytes.saturating_add(new_bytes) > self.max_bytes
        {
            let oldest_key = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = oldest_key else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.clip.byte_size());
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(new_bytes);
        self.entries.insert(
            key,
            LruEntry {
                clip,
                last_used: self.clock,
            },
        );
    }

    fn find_contains(&mut self, needle: &str) -> Option<DecodedClip> {
        let key = self
            .entries
            .keys()
            .find(|k| k.contains(needle))
            .cloned()?;
        self.get(&key)
    }
}

struct BankIndexEntry {
    path: PathBuf,
    bank: Fsb5Bank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpawnOutcome {
    Culled,
    Vorbis,
    Pcm,
    FoleyFallback,
}

const MIXER_CMD_CHANNEL_CAPACITY: usize = 256;

#[inline]
fn pack_xz(pos: (f32, f32)) -> u64 {
    (pos.0.to_bits() as u64) | ((pos.1.to_bits() as u64) << 32)
}

#[inline]
fn unpack_xz(bits: u64) -> (f32, f32) {
    (
        f32::from_bits(bits as u32),
        f32::from_bits((bits >> 32) as u32),
    )
}

enum MixerCmd {
    PlayFoley {
        kind: FoleyKind,
        world_xz: (f32, f32),
        listener_xz: (f32, f32),
        gain: f32,
        clip: Option<DecodedClip>,
    },
    PlayPcmClip {
        clip: Arc<[f32]>,
        volume: f32,
        source_xz: (f32, f32),
        named_key: Option<(u32, String)>,
        is_3d: bool,
        is_vorbis: bool,
    },
    StopNamedVoice {
        guid: u32,
        name: String,
    },
    SetMuted(bool),
    SetVolumes(VolumeControls),
    SetAmbient(AmbientBed, f32),
    Shutdown,
}

struct SharedTelemetry {
    backend_active: AtomicBool,
    muted: AtomicBool,
    shutdown: AtomicBool,
    listener_xz_bits: AtomicU64,
    fsb_banks_indexed: AtomicU32,
    fsb_samples_indexed: AtomicU32,
    voices_played: AtomicU64,
    samples_mixed: AtomicU64,
    active_voices: AtomicUsize,
    vorbis_decoded_real_count: AtomicU64,
    foley_fallback_count: AtomicU64,
}

impl SharedTelemetry {
    fn new(muted: bool) -> Self {
        Self {
            backend_active: AtomicBool::new(false),
            muted: AtomicBool::new(muted),
            shutdown: AtomicBool::new(false),
            listener_xz_bits: AtomicU64::new(pack_xz((0.0, 0.0))),
            fsb_banks_indexed: AtomicU32::new(0),
            fsb_samples_indexed: AtomicU32::new(0),
            voices_played: AtomicU64::new(0),
            samples_mixed: AtomicU64::new(0),
            active_voices: AtomicUsize::new(0),
            vorbis_decoded_real_count: AtomicU64::new(0),
            foley_fallback_count: AtomicU64::new(0),
        }
    }

    fn record_spawn(&self, outcome: SpawnOutcome) {
        match outcome {
            SpawnOutcome::Culled => {}
            SpawnOutcome::Vorbis => {
                self.voices_played.fetch_add(1, Ordering::Relaxed);
                self.vorbis_decoded_real_count.fetch_add(1, Ordering::Relaxed);
            }
            SpawnOutcome::Pcm => {
                self.voices_played.fetch_add(1, Ordering::Relaxed);
            }
            SpawnOutcome::FoleyFallback => {
                self.voices_played.fetch_add(1, Ordering::Relaxed);
                self.foley_fallback_count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn snapshot(&self) -> AudioTelemetry {
        AudioTelemetry {
            backend_active: self.backend_active.load(Ordering::Relaxed),
            muted: self.muted.load(Ordering::Relaxed),
            fsb_banks_indexed: self.fsb_banks_indexed.load(Ordering::Relaxed),
            fsb_samples_indexed: self.fsb_samples_indexed.load(Ordering::Relaxed),
            voices_played: self.voices_played.load(Ordering::Relaxed),
            samples_mixed: self.samples_mixed.load(Ordering::Relaxed),
            active_voices: self.active_voices.load(Ordering::Relaxed),
            vorbis_decoded_real_count: self.vorbis_decoded_real_count.load(Ordering::Relaxed),
            foley_fallback_count: self.foley_fallback_count.load(Ordering::Relaxed),
        }
    }
}

enum VoiceSource {
    Synth(FoleyKind),
    PcmStereo {
        samples_stereo: Arc<[f32]>,
        frame_cursor: usize,
    },
}

struct Voice {
    source: VoiceSource,
    named_key: Option<(u32, String)>,
    age_samples: u32,
    max_samples: u32,
    gain_l: f32,
    gain_r: f32,
    phase: f32,
    rng: u64,
}

struct MixerCore {
    voices: Vec<Voice>,
    volumes: VolumeControls,
    muted: bool,
    listener_xz: (f32, f32),
    ambient_bed: AmbientBed,
    ambient_intensity: f32,
    ambient_phase: f32,
    rng: u64,
    next_seed: u64,
}

impl MixerCore {
    fn new(muted: bool) -> Self {
        Self {
            voices: Vec::with_capacity(MAX_VOICES),
            volumes: VolumeControls::default(),
            muted,
            listener_xz: (0.0, 0.0),
            ambient_bed: AmbientBed::DayBreeze,
            ambient_intensity: 0.4,
            ambient_phase: 0.0,
            rng: 0x9E37_79B9_7F4A_7C15,
            next_seed: 1,
        }
    }

    fn spawn_voice(
        &mut self,
        kind: FoleyKind,
        world_xz: (f32, f32),
        listener_xz: (f32, f32),
        gain: f32,
        clip: Option<DecodedClip>,
    ) -> SpawnOutcome {
        let (gain_l, gain_r) = compute_pan_gains(world_xz, listener_xz, gain);
        if gain_l + gain_r <= 0.001 {
            return SpawnOutcome::Culled;
        }
        let seed = self
            .next_seed
            .wrapping_mul(0xD134_2543_DE82_EF95)
            .wrapping_add(0x1405_7B7E_F767_814F);
        self.next_seed = self.next_seed.wrapping_add(1);

        let (source, max_samples, outcome) = if let Some(c) = clip {
            let frames = (c.samples_stereo.len() / 2)
                .max(1)
                .min((SAMPLE_RATE * 6) as usize) as u32;
            let outcome = if c.is_vorbis {
                SpawnOutcome::Vorbis
            } else {
                SpawnOutcome::Pcm
            };
            (
                VoiceSource::PcmStereo {
                    samples_stereo: c.samples_stereo,
                    frame_cursor: 0,
                },
                frames,
                outcome,
            )
        } else {
            (
                VoiceSource::Synth(kind),
                foley_duration_samples(kind),
                SpawnOutcome::FoleyFallback,
            )
        };

        let voice = Voice {
            source,
            named_key: None,
            age_samples: 0,
            max_samples,
            gain_l,
            gain_r,
            phase: 0.0,
            rng: seed | 1,
        };

        if self.voices.len() >= MAX_VOICES {
            // Steal the oldest voice to preserve polyphony ceiling deterministically.
            if let Some((idx, _)) = self
                .voices
                .iter()
                .enumerate()
                .max_by_key(|(_, v)| v.age_samples)
            {
                self.voices.swap_remove(idx);
            }
        }
        self.voices.push(voice);
        outcome
    }

    fn spawn_pcm_clip(
        &mut self,
        clip: Arc<[f32]>,
        volume: f32,
        source_xz: (f32, f32),
        named_key: Option<(u32, String)>,
        is_3d: bool,
        is_vorbis: bool,
    ) -> SpawnOutcome {
        if clip.len() < 2 {
            return SpawnOutcome::Culled;
        }
        let safe_vol = if volume.is_finite() {
            volume.clamp(0.0, 2.0)
        } else {
            return SpawnOutcome::Culled;
        };
        if safe_vol <= 0.0 {
            return SpawnOutcome::Culled;
        }
        let (gain_l, gain_r) = if is_3d {
            let safe_listener = sanitize_xz(self.listener_xz, (0.0, 0.0));
            let safe_source = sanitize_xz(source_xz, safe_listener);
            compute_pan_gains(safe_source, safe_listener, safe_vol)
        } else {
            // 2D / non-spatial events bypass distance falloff and pan (atten=1.0, center pan=0.0).
            (FRAC_PI_4.cos() * safe_vol, FRAC_PI_4.sin() * safe_vol)
        };
        if !gain_l.is_finite() || !gain_r.is_finite() || gain_l + gain_r <= 0.001 {
            return SpawnOutcome::Culled;
        }

        if let Some(ref key) = named_key {
            self.voices.retain(|v| v.named_key.as_ref() != Some(key));
        }

        let seed = self
            .next_seed
            .wrapping_mul(0xD134_2543_DE82_EF95)
            .wrapping_add(0x1405_7B7E_F767_814F);
        self.next_seed = self.next_seed.wrapping_add(1);

        let frames = (clip.len() / 2)
            .max(1)
            .min((SAMPLE_RATE as usize).saturating_mul(30)) as u32;
        let voice = Voice {
            source: VoiceSource::PcmStereo {
                samples_stereo: clip,
                frame_cursor: 0,
            },
            named_key,
            age_samples: 0,
            max_samples: frames,
            gain_l,
            gain_r,
            phase: 0.0,
            rng: seed | 1,
        };

        if self.voices.len() >= MAX_VOICES {
            if let Some((idx, _)) = self
                .voices
                .iter()
                .enumerate()
                .max_by_key(|(_, v)| v.age_samples)
            {
                self.voices.swap_remove(idx);
            }
        }
        self.voices.push(voice);
        if is_vorbis {
            SpawnOutcome::Vorbis
        } else {
            SpawnOutcome::Pcm
        }
    }

    fn stop_named_voice(&mut self, guid: u32, name: &str) -> bool {
        let before = self.voices.len();
        self.voices.retain(|v| {
            !v.named_key
                .as_ref()
                .is_some_and(|(g, n)| *g == guid && n == name)
        });
        self.voices.len() < before
    }

    fn mix_into(&mut self, out_interleaved: &mut [i16]) -> (u64, usize) {
        let frames = out_interleaved.len() / 2;
        if self.muted {
            out_interleaved.fill(0);
            // Advance & expire voices silently so telemetry/lifecycle stay consistent.
            for v in &mut self.voices {
                v.age_samples = v.age_samples.saturating_add(frames as u32);
            }
            self.voices.retain(|v| v.age_samples < v.max_samples);
            return (frames as u64, self.voices.len());
        }

        let master = self.volumes.master.clamp(0.0, 1.5);
        let sfx_gain = self.volumes.sfx.clamp(0.0, 1.5) * master;
        let amb_gain = self.volumes.ambient.clamp(0.0, 1.5) * self.ambient_intensity.clamp(0.0, 1.0) * master;

        for frame in 0..frames {
            let mut l = 0.0f32;
            let mut r = 0.0f32;

            if amb_gain > 0.001 && self.ambient_bed != AmbientBed::None {
                let a = synth_ambient(self.ambient_bed, &mut self.ambient_phase, &mut self.rng);
                l += a.0 * amb_gain;
                r += a.1 * amb_gain;
            }

            for v in &mut self.voices {
                if v.age_samples >= v.max_samples {
                    continue;
                }
                let (sl, sr) = match &mut v.source {
                    VoiceSource::Synth(kind) => {
                        let s = synth_foley(
                            *kind,
                            v.age_samples,
                            v.max_samples,
                            &mut v.phase,
                            &mut v.rng,
                        );
                        (s, s)
                    }
                    VoiceSource::PcmStereo {
                        samples_stereo,
                        frame_cursor,
                    } => {
                        let idx = (*frame_cursor).saturating_mul(2);
                        *frame_cursor = frame_cursor.saturating_add(1);
                        let vl = samples_stereo.get(idx).copied().unwrap_or(0.0);
                        let vr = samples_stereo.get(idx + 1).copied().unwrap_or(vl);
                        (vl, vr)
                    }
                };
                v.age_samples = v.age_samples.saturating_add(1);
                l += sl * v.gain_l * sfx_gain;
                r += sr * v.gain_r * sfx_gain;
            }

            // Soft limiter prevents harsh digital clipping when stacking 32 voices.
            let sl = soft_limit(l);
            let sr = soft_limit(r);
            out_interleaved[frame * 2] = (sl * 32767.0).round() as i16;
            out_interleaved[frame * 2 + 1] = (sr * 32767.0).round() as i16;
        }

        self.voices.retain(|v| v.age_samples < v.max_samples);
        (frames as u64, self.voices.len())
    }
}

pub use crate::fev_audio::FevAudioStats;

/// Real-time client audio engine with optional WinMM playback and deterministic headless mixing.
pub struct AudioEngine {
    shared: Arc<SharedTelemetry>,
    tx: Option<SyncSender<MixerCmd>>,
    worker: Option<JoinHandle<()>>,
    offline_core: Option<MixerCore>,
    catalog: Vec<AudioCatalogEntry>,
    decoded_clips: PcmLruCache,
    bank_index: HashMap<String, BankIndexEntry>,
    fev_stats: Option<FevAudioStats>,
    listener_xz: (f32, f32),
    muted: bool,
}

impl AudioEngine {
    /// Create a live audio engine spawning a dedicated mixer thread.
    ///
    /// On Windows with `muted == false`, attempts to open `winmm.dll` waveOut stereo 44.1kHz PCM.
    /// If opening fails (e.g. headless VM), gracefully runs silent mixing with `backend_active = false`.
    pub fn new(muted: bool) -> Self {
        let shared = Arc::new(SharedTelemetry::new(muted));
        let (tx, rx) = mpsc::sync_channel(MIXER_CMD_CHANNEL_CAPACITY);
        let thread_shared = Arc::clone(&shared);
        let (tx, worker) = match thread::Builder::new()
            .name("opendst-audio".into())
            .spawn(move || mixer_thread_main(rx, thread_shared, muted))
        {
            Ok(handle) => (Some(tx), Some(handle)),
            Err(_) => (None, None),
        };

        Self {
            shared,
            tx,
            worker,
            offline_core: None,
            catalog: Vec::new(),
            decoded_clips: PcmLruCache::new(MAX_LRU_CLIPS, MAX_LRU_PCM_BYTES),
            bank_index: HashMap::new(),
            fev_stats: None,
            listener_xz: (0.0, 0.0),
            muted,
        }
    }

    /// Create a deterministic synchronous headless audio engine (no background thread / OS device).
    pub fn new_headless(muted: bool) -> Self {
        Self {
            shared: Arc::new(SharedTelemetry::new(muted)),
            tx: None,
            worker: None,
            offline_core: Some(MixerCore::new(muted)),
            catalog: Vec::new(),
            decoded_clips: PcmLruCache::new(MAX_LRU_CLIPS, MAX_LRU_PCM_BYTES),
            bank_index: HashMap::new(),
            fev_stats: None,
            listener_xz: (0.0, 0.0),
            muted,
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.shared.muted.store(muted, Ordering::Relaxed);
        if let Some(core) = &mut self.offline_core {
            core.muted = muted;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(MixerCmd::SetMuted(muted));
        }
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn set_volumes(&mut self, volumes: VolumeControls) {
        if let Some(core) = &mut self.offline_core {
            core.volumes = volumes;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(MixerCmd::SetVolumes(volumes));
        }
    }

    pub fn set_listener(&mut self, listener_xz: (f32, f32)) {
        self.listener_xz = listener_xz;
        self.shared
            .listener_xz_bits
            .store(pack_xz(listener_xz), Ordering::Relaxed);
        if let Some(core) = &mut self.offline_core {
            core.listener_xz = listener_xz;
        }
    }

    pub fn set_ambient(&mut self, bed: AmbientBed, intensity: f32) {
        if let Some(core) = &mut self.offline_core {
            core.ambient_bed = bed;
            core.ambient_intensity = intensity.clamp(0.0, 1.0);
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(MixerCmd::SetAmbient(bed, intensity.clamp(0.0, 1.0)));
        }
    }

    /// Mount and catalog all `data/sound/*.fsb` headers via `VirtualFs`.
    ///
    /// Only reads header/sample-header/name-table prefixes for indexing speed, and selectively
    /// decodes up to a few small `Pcm16` banks into memory for direct playback.
    pub fn mount_vfs(&mut self, vfs: &VirtualFs) -> usize {
        let sound_dir = vfs.install().data_dir.join("sound");
        if !sound_dir.is_dir() {
            return 0;
        }
        let Ok(read_dir) = std::fs::read_dir(&sound_dir) else {
            return 0;
        };

        let mut paths: Vec<_> = read_dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("fsb"))
            })
            .collect();
        paths.sort();

        let mut mounted = 0usize;
        for path in paths {
            let bank_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned();
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let Ok(mut file) = File::open(&path) else {
                continue;
            };

            let mut hdr_buf = [0u8; 64];
            if file.read_exact(&mut hdr_buf).is_err() {
                continue;
            }
            let Ok(header) = Fsb5Bank::parse_header(&hdr_buf) else {
                continue;
            };
            if header.data_offset > 4 * 1024 * 1024 {
                continue;
            }

            let mut prefix = vec![0u8; header.data_offset];
            prefix[..64].copy_from_slice(&hdr_buf);
            if header.data_offset > 64 && file.read_exact(&mut prefix[64..]).is_err() {
                continue;
            }

            let Ok(bank) = Fsb5Bank::parse_header_only(&prefix) else {
                continue;
            };
            self.record_catalog(&bank_name, &bank);
            mounted += 1;

            if bank.header.codec == Fsb5Codec::Vorbis {
                self.bank_index.insert(
                    bank_name.to_ascii_lowercase(),
                    BankIndexEntry { path, bank },
                );
                continue;
            }

            // Opportunistically decode small PCM16 banks for authentic decoded samples.
            if bank.header.codec == Fsb5Codec::Pcm16
                && meta.len() <= MAX_DECODED_PCM_BANK_BYTES
                && self.decoded_clips.len() < MAX_LRU_CLIPS
            {
                if let Ok(full_bytes) = std::fs::read(&path) {
                    self.cache_decoded_samples(&bank_name, &bank, &full_bytes);
                }
            }
        }
        mounted
    }

    /// Index an in-memory FSB5 bank (and cache decoded PCM/ADPCM samples when supported).
    pub fn index_fsb_bytes(&mut self, bank_name: &str, bytes: &[u8]) -> Result<usize, FormatError> {
        let bank = Fsb5Bank::parse_header_only(bytes)?;
        let count = bank.samples.len();
        self.record_catalog(bank_name, &bank);
        if bank.header.codec.is_directly_decodable()
            && bytes.len() >= bank.header.data_offset + bank.header.data_size as usize
        {
            self.cache_decoded_samples(bank_name, &bank, bytes);
        }
        Ok(count)
    }

    pub fn catalog(&self) -> &[AudioCatalogEntry] {
        &self.catalog
    }

    pub fn decoded_clip_count(&self) -> usize {
        self.decoded_clips.len()
    }

    /// Trigger a spatialized Foley sound effect (or real decoded FSB5 PCM clip when matched).
    pub fn play_foley(
        &mut self,
        kind: FoleyKind,
        world_xz: (f32, f32),
        listener_xz: (f32, f32),
        gain: f32,
    ) {
        self.listener_xz = listener_xz;
        self.shared
            .listener_xz_bits
            .store(pack_xz(listener_xz), Ordering::Relaxed);
        let clip = self.lookup_or_decode_clip_for_foley(kind);
        if let Some(core) = &mut self.offline_core {
            let outcome = core.spawn_voice(kind, world_xz, listener_xz, gain, clip);
            self.shared.record_spawn(outcome);
            self.shared
                .active_voices
                .store(core.voices.len(), Ordering::Relaxed);
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(MixerCmd::PlayFoley {
                kind,
                world_xz,
                listener_xz,
                gain,
                clip,
            });
        }
    }

    pub fn play_ui_click(&mut self) {
        self.play_foley(FoleyKind::UiClick, self.listener_xz, self.listener_xz, 0.7);
    }

    /// Queue a decoded 44.1 kHz interleaved stereo PCM clip with spatial panning and
    /// an optional `(entity_guid, sound_name)` handle for targeted stopping.
    ///
    /// Delegates to [`Self::play_decoded_pcm_spatial_ex`] with `is_3d = true, is_vorbis = false`.
    pub fn play_decoded_pcm_spatial(
        &mut self,
        clip: Arc<[f32]>,
        volume: f32,
        source_xz: (f32, f32),
        named_key: Option<(u32, String)>,
    ) -> bool {
        self.play_decoded_pcm_spatial_ex(clip, volume, source_xz, named_key, true, false)
    }

    /// Queue a decoded 44.1 kHz interleaved stereo PCM clip with explicit 3D spatialization
    /// and Vorbis telemetry attribution.
    ///
    /// When `is_3d` is `false`, distance attenuation and stereo panning are bypassed
    /// (unity attenuation, center pan). Works identically in both live threaded (`winmm`)
    /// and synchronous `new_headless` modes.
    pub fn play_decoded_pcm_spatial_ex(
        &mut self,
        clip: Arc<[f32]>,
        volume: f32,
        source_xz: (f32, f32),
        named_key: Option<(u32, String)>,
        is_3d: bool,
        is_vorbis: bool,
    ) -> bool {
        if clip.len() < 2 || !volume.is_finite() {
            return false;
        }
        let safe_vol = volume.clamp(0.0, 2.0);
        if safe_vol <= 0.0 {
            return false;
        }
        let safe_listener = sanitize_xz(self.listener_xz, (0.0, 0.0));
        let safe_source = sanitize_xz(source_xz, safe_listener);

        if let Some(core) = &mut self.offline_core {
            let outcome =
                core.spawn_pcm_clip(clip, safe_vol, safe_source, named_key, is_3d, is_vorbis);
            self.shared.record_spawn(outcome);
            self.shared
                .active_voices
                .store(core.voices.len(), Ordering::Relaxed);
            return outcome != SpawnOutcome::Culled;
        }
        if let Some(tx) = &self.tx {
            if is_3d {
                let (gl, gr) = compute_pan_gains(safe_source, safe_listener, safe_vol);
                if !gl.is_finite() || !gr.is_finite() || gl + gr <= 0.001 {
                    return false;
                }
            }
            return tx
                .try_send(MixerCmd::PlayPcmClip {
                    clip,
                    volume: safe_vol,
                    source_xz: safe_source,
                    named_key,
                    is_3d,
                    is_vorbis,
                })
                .is_ok();
        }
        false
    }

    /// Stop any active voice associated with `(guid, name)`.
    ///
    /// Returns `true` if a voice was stopped synchronously (headless mode) or the stop command
    /// was enqueued (live threaded mode).
    pub fn stop_named_voice(&mut self, guid: u32, name: &str) -> bool {
        if let Some(core) = &mut self.offline_core {
            let stopped = core.stop_named_voice(guid, name);
            self.shared
                .active_voices
                .store(core.voices.len(), Ordering::Relaxed);
            return stopped;
        }
        if let Some(tx) = &self.tx {
            return tx
                .try_send(MixerCmd::StopNamedVoice {
                    guid,
                    name: name.to_owned(),
                })
                .is_ok();
        }
        false
    }

    /// Attach or refresh a snapshot of `.fev` event router statistics for HUD/telemetry hooks.
    pub fn set_fev_audio_stats(&mut self, stats: FevAudioStats) {
        self.fev_stats = Some(stats);
    }

    /// Latest attached `.fev` event router statistics snapshot, if any.
    pub fn fev_audio_stats(&self) -> Option<&FevAudioStats> {
        self.fev_stats.as_ref()
    }

    /// Ingest simulation `AudioEvent` hooks (emitted deterministically by `opendst_sim`).
    pub fn ingest_net_events(&mut self, listener_xz: (f32, f32), events: &[AudioEvent]) {
        for ev in events {
            let kind = FoleyKind::from_sim_kind(ev.kind);
            self.play_foley(kind, (ev.x, ev.z), listener_xz, 1.0);
        }
    }

    /// Bridge `V10ParitySnapshot` audio counter deltas into live Foley triggers.
    pub fn ingest_v10_delta(
        &mut self,
        prev_emitted: u32,
        curr_emitted: u32,
        last_kind: u8,
        listener_xz: (f32, f32),
    ) {
        if curr_emitted > prev_emitted {
            let kind = FoleyKind::from_raw_u8(last_kind).unwrap_or(FoleyKind::UiClick);
            self.play_foley(kind, listener_xz, listener_xz, 0.9);
        }
    }

    /// Synchronously mix `frames` stereo samples (`frames * 2` interleaved `i16` values)
    /// for deterministic unit testing and offline inspection.
    pub fn mix_block_for_test(&mut self, frames: usize) -> Vec<i16> {
        let mut out = vec![0i16; frames.saturating_mul(2)];
        let core = self
            .offline_core
            .get_or_insert_with(|| MixerCore::new(self.muted));
        let (mixed, active) = core.mix_into(&mut out);
        self.shared.samples_mixed.fetch_add(mixed, Ordering::Relaxed);
        self.shared.active_voices.store(active, Ordering::Relaxed);
        out
    }

    pub fn telemetry(&self) -> AudioTelemetry {
        self.shared.snapshot()
    }

    fn record_catalog(&mut self, bank_name: &str, bank: &Fsb5Bank) {
        let names: Vec<String> = bank
            .samples
            .iter()
            .filter_map(|s| s.name.clone())
            .collect();
        self.catalog.push(AudioCatalogEntry {
            bank_name: bank_name.to_owned(),
            codec: bank.header.codec,
            sample_count: bank.header.num_samples,
            sample_names: names,
        });
        self.shared.fsb_banks_indexed.fetch_add(1, Ordering::Relaxed);
        self.shared
            .fsb_samples_indexed
            .fetch_add(bank.header.num_samples, Ordering::Relaxed);
    }

    fn cache_decoded_samples(&mut self, bank_name: &str, bank: &Fsb5Bank, full_bytes: &[u8]) {
        let is_vorbis = bank.header.codec == Fsb5Codec::Vorbis;
        for (i, sample) in bank.samples.iter().take(MAX_DECODED_SAMPLES_PER_BANK).enumerate() {
            if let Ok(pcm) = bank.decode_sample_f32(full_bytes, i) {
                let stereo = resample_to_44k_stereo(&pcm, sample.channels, sample.sample_rate);
                if stereo.is_empty() {
                    continue;
                }
                let key = format!(
                    "{}/{}",
                    bank_name.to_ascii_lowercase(),
                    sample
                        .name
                        .as_deref()
                        .unwrap_or(&format!("sample_{i}"))
                        .to_ascii_lowercase()
                );
                self.decoded_clips.insert(
                    key,
                    DecodedClip {
                        samples_stereo: Arc::from(stereo),
                        is_vorbis,
                    },
                );
            }
        }
    }

    fn decode_vorbis_from_disk(&mut self, bank_name: &str, sample_name: &str) -> Option<DecodedClip> {
        let bank_key = bank_name.to_ascii_lowercase();
        let cache_key = format!("{bank_key}/{}", sample_name.to_ascii_lowercase());
        if let Some(hit) = self.decoded_clips.get(&cache_key) {
            return Some(hit);
        }
        let entry = self.bank_index.get(&bank_key)?;
        let sample_idx = entry.bank.find_sample_index(sample_name)?;
        let sample = entry.bank.samples.get(sample_idx)?;
        let payload_len = sample.data_range.len();
        if payload_len == 0 || payload_len > MAX_VORBIS_SAMPLE_PAYLOAD_BYTES {
            return None;
        }
        let abs_start = entry
            .bank
            .header
            .data_offset
            .checked_add(sample.data_range.start)?;
        let mut file = File::open(&entry.path).ok()?;
        file.seek(SeekFrom::Start(abs_start as u64)).ok()?;
        let mut payload = vec![0u8; payload_len];
        file.read_exact(&mut payload).ok()?;
        let decoded = entry
            .bank
            .decode_vorbis_sample_payload(sample_idx, &payload)
            .ok()?;
        let stereo = resample_to_44k_stereo(
            &decoded.samples_f32,
            decoded.channels,
            decoded.sample_rate,
        );
        if stereo.is_empty() {
            return None;
        }
        let clip = DecodedClip {
            samples_stereo: Arc::from(stereo),
            is_vorbis: true,
        };
        self.decoded_clips.insert(cache_key, clip.clone());
        Some(clip)
    }

    fn lookup_or_decode_clip_for_foley(&mut self, kind: FoleyKind) -> Option<DecodedClip> {
        for &(bank_name, sample_name) in foley_vorbis_candidates(kind) {
            if let Some(clip) = self.decode_vorbis_from_disk(bank_name, sample_name) {
                return Some(clip);
            }
        }
        let needle = match kind {
            FoleyKind::UiClick => "ui",
            FoleyKind::Prototype => "proto",
            _ => return None,
        };
        self.decoded_clips.find_contains(needle)
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(MixerCmd::Shutdown);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn foley_vorbis_candidates(kind: FoleyKind) -> &'static [(&'static str, &'static str)] {
    match kind {
        FoleyKind::Footstep => &[("together", "Clay_Stone_footstep_01")],
        FoleyKind::Chop => &[("common", "chop_tree_1")],
        FoleyKind::Mine => &[("wilson", "pickaxe_hitrock_v2")],
        FoleyKind::WeaponSwing => &[("grotto_sfx", "Torch_swing_1")],
        FoleyKind::HitImpact => &[("common", "nightarmour_hit_1")],
        FoleyKind::Hurt => &[("wilson", "WilsonVoice_hurt_1")],
        FoleyKind::Eat => &[("wilson", "eat_1")],
        FoleyKind::Craft => &[("common", "ancient_crafttable_craft")],
        FoleyKind::Deploy => &[
            ("together", "dragonfly_furnace_place"),
            ("common", "shrine_click_1"),
        ],
        FoleyKind::CampfireIgnite => &[("common", "Fire_addFuelFlare")],
        FoleyKind::CookFinish => &[("common", "Cookingpot_rattle_1")],
        FoleyKind::Thunder => &[("forest_stream", "thunder_close_1")],
        FoleyKind::BossRoar => &[
            ("together", "Staker_Roar_01"),
            ("deerclops", "deerclops_attack_1"),
        ],
        FoleyKind::PortalHum => &[("common", "SpawnPortal_armmove_1")],
        FoleyKind::Prototype => &[("common", "Research_unlock_v2")],
        FoleyKind::UiClick => &[
            ("WX_rework", "toolclick_UI_DST"),
            ("common", "shrine_click_1"),
        ],
        FoleyKind::PhaseChange | FoleyKind::PerkProc => &[],
    }
}

fn sanitize_pcm_sample(s: f32) -> f32 {
    if s.is_finite() {
        s.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Resample interleaved `f32` PCM into 44.1 kHz interleaved stereo (`L, R`).
pub(crate) fn resample_to_44k_stereo(pcm: &[f32], src_channels: u16, src_rate: u32) -> Vec<f32> {
    let ch = usize::from(src_channels);
    if ch == 0 || src_rate == 0 || pcm.is_empty() {
        return Vec::new();
    }
    let src_frames = pcm.len() / ch;
    if src_frames == 0 {
        return Vec::new();
    }

    let frame_lr = |f: usize| -> (f32, f32) {
        let base = f * ch;
        let l = sanitize_pcm_sample(pcm[base]);
        let r = if ch >= 2 {
            sanitize_pcm_sample(pcm[base + 1])
        } else {
            l
        };
        (l, r)
    };

    let max_frames = (SAMPLE_RATE as usize).saturating_mul(30);
    if src_rate == SAMPLE_RATE {
        let dst_frames = src_frames.min(max_frames);
        let mut out = Vec::with_capacity(dst_frames.saturating_mul(2));
        for f in 0..dst_frames {
            let (l, r) = frame_lr(f);
            out.push(l);
            out.push(r);
        }
        return out;
    }

    let dst_frames_f = (src_frames as f64) * (SAMPLE_RATE as f64) / (src_rate as f64);
    let dst_frames = (dst_frames_f.round() as usize).clamp(1, max_frames);
    let ratio = (src_rate as f64) / (SAMPLE_RATE as f64);

    let mut out = Vec::with_capacity(dst_frames.saturating_mul(2));
    let last_frame = src_frames - 1;
    for i in 0..dst_frames {
        let pos = (i as f64) * ratio;
        let idx = (pos.floor() as usize).min(last_frame);
        let next = (idx + 1).min(last_frame);
        let frac = (pos - idx as f64).clamp(0.0, 1.0) as f32;
        let (l0, r0) = frame_lr(idx);
        let (l1, r1) = frame_lr(next);
        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
    }
    out
}

fn sanitize_xz(xz: (f32, f32), fallback: (f32, f32)) -> (f32, f32) {
    if xz.0.is_finite() && xz.1.is_finite() {
        xz
    } else if fallback.0.is_finite() && fallback.1.is_finite() {
        fallback
    } else {
        (0.0, 0.0)
    }
}

fn compute_pan_gains(world_xz: (f32, f32), listener_xz: (f32, f32), gain: f32) -> (f32, f32) {
    let dx = world_xz.0 - listener_xz.0;
    let dz = world_xz.1 - listener_xz.1;
    let dist = (dx * dx + dz * dz).sqrt();
    if !dist.is_finite() || dist > MAX_AUDIBLE_DIST {
        return (0.0, 0.0);
    }
    let atten = (1.0 / (1.0 + (dist / DIST_HALF_SCALE).powi(2))) * gain.clamp(0.0, 2.0);
    let pan = (dx / PAN_SCALE).clamp(-1.0, 1.0);
    let theta = (pan + 1.0) * FRAC_PI_4;
    (theta.cos() * atten, theta.sin() * atten)
}

fn soft_limit(x: f32) -> f32 {
    x / (1.0 + x.abs() * 0.75)
}

fn next_noise(rng: &mut u64) -> f32 {
    let mut x = *rng;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *rng = x;
    ((x as i32) as f32) / (i32::MAX as f32)
}

fn foley_duration_samples(kind: FoleyKind) -> u32 {
    let ms = match kind {
        FoleyKind::UiClick => 35,
        FoleyKind::Footstep => 90,
        FoleyKind::Chop => 160,
        FoleyKind::Mine => 210,
        FoleyKind::WeaponSwing => 180,
        FoleyKind::HitImpact => 140,
        FoleyKind::Hurt => 280,
        FoleyKind::Eat => 260,
        FoleyKind::Craft => 240,
        FoleyKind::Deploy => 200,
        FoleyKind::CampfireIgnite => 320,
        FoleyKind::CookFinish => 420,
        FoleyKind::PhaseChange => 650,
        FoleyKind::Thunder => 1100,
        FoleyKind::BossRoar => 900,
        FoleyKind::PortalHum => 550,
        FoleyKind::Prototype => 480,
        FoleyKind::PerkProc => 260,
    };
    (SAMPLE_RATE * ms) / 1000
}

fn synth_foley(kind: FoleyKind, age: u32, max: u32, phase: &mut f32, rng: &mut u64) -> f32 {
    let t = (age as f32) / (max.max(1) as f32);
    let env = (1.0 - t).powf(1.8);
    let sr = SAMPLE_RATE as f32;
    let noise = next_noise(rng);

    match kind {
        FoleyKind::Footstep => {
            *phase += TAU * (95.0 - 40.0 * t) / sr;
            ((*phase).sin() * 0.45 + noise * 0.25) * env * 0.45
        }
        FoleyKind::Chop => {
            *phase += TAU * (180.0 - 95.0 * t) / sr;
            ((*phase).sin() * 0.65 + noise * 0.55) * (1.0 - t).powf(2.6) * 0.8
        }
        FoleyKind::Mine => {
            *phase += TAU * (1420.0 - 180.0 * t) / sr;
            let ring = (*phase).sin() + ((*phase * 2.41).sin() * 0.45);
            (ring * 0.45 + noise * 0.25) * (1.0 - t).powf(2.0) * 0.75
        }
        FoleyKind::WeaponSwing => {
            let swoosh = (t * std::f32::consts::PI).sin();
            noise * swoosh * 0.55
        }
        FoleyKind::HitImpact => {
            *phase += TAU * (140.0 - 80.0 * t) / sr;
            ((*phase).sin() * 0.8 + noise * 0.45) * (1.0 - t).powf(2.8) * 0.85
        }
        FoleyKind::Hurt => {
            *phase += TAU * (260.0 - 120.0 * t) / sr;
            ((*phase).sin() + (*phase * 1.49).sin() * 0.5) * env * 0.5
        }
        FoleyKind::Eat => {
            let pulse = ((t * 18.0).sin().max(0.0)).powf(2.0);
            noise * pulse * (1.0 - t * 0.5) * 0.55
        }
        FoleyKind::Craft => {
            *phase += TAU * (520.0 + 260.0 * t) / sr;
            ((*phase).sin() * 0.6 + noise * 0.15) * env * 0.55
        }
        FoleyKind::Deploy => {
            *phase += TAU * (130.0 - 50.0 * t) / sr;
            ((*phase).sin() * 0.75 + noise * 0.2) * env * 0.7
        }
        FoleyKind::CampfireIgnite => {
            let swell = (t * 4.0).min(1.0) * (1.0 - t);
            noise * swell * 0.85
        }
        FoleyKind::CookFinish => {
            let freq = if t < 0.45 { 587.33 } else { 880.0 };
            *phase += TAU * freq / sr;
            (*phase).sin() * (1.0 - (t % 0.45) * 1.6).max(0.0) * 0.55
        }
        FoleyKind::PhaseChange => {
            *phase += TAU * (220.0 + 55.0 * (1.0 - t)) / sr;
            ((*phase).sin() * 0.5 + (*phase * 1.5).sin() * 0.3) * (t * std::f32::consts::PI).sin() * 0.4
        }
        FoleyKind::Thunder => {
            *phase += TAU * (58.0 - 22.0 * t) / sr;
            let rumble = (*phase).sin() * 0.4 + noise * 0.65;
            rumble * (1.0 - t).powf(1.2) * 0.9
        }
        FoleyKind::BossRoar => {
            *phase += TAU * (110.0 - 45.0 * t) / sr;
            let growl = (*phase).sin() + (*phase * 1.98).sin() * 0.45 + noise * 0.35;
            growl * (t * 6.0).min(1.0) * (1.0 - t) * 0.75
        }
        FoleyKind::PortalHum => {
            *phase += TAU * (164.81 + 8.0 * (t * TAU * 3.0).sin()) / sr;
            ((*phase).sin() * 0.6 + (*phase * 2.0).sin() * 0.25) * (t * std::f32::consts::PI).sin() * 0.45
        }
        FoleyKind::Prototype => {
            let step = (t * 4.0) as usize;
            let freq = match step {
                0 => 440.0,
                1 => 554.37,
                2 => 659.25,
                _ => 880.0,
            };
            *phase += TAU * freq / sr;
            (*phase).sin() * env * 0.55
        }
        FoleyKind::PerkProc => {
            *phase += TAU * (740.0 + 440.0 * t) / sr;
            (*phase).sin() * env * 0.45
        }
        FoleyKind::UiClick => {
            *phase += TAU * 1120.0 / sr;
            (*phase).sin() * (1.0 - t).powf(3.0) * 0.4
        }
    }
}

fn synth_ambient(bed: AmbientBed, phase: &mut f32, rng: &mut u64) -> (f32, f32) {
    let sr = SAMPLE_RATE as f32;
    let n = next_noise(rng);
    match bed {
        AmbientBed::DayBreeze => {
            *phase += TAU * 0.25 / sr;
            let swell = 0.5 + 0.5 * (*phase).sin();
            let v = n * 0.04 * swell;
            (v, v * 0.92)
        }
        AmbientBed::DuskCrickets | AmbientBed::NightCrickets => {
            *phase += TAU * 3.2 / sr;
            let gate = ((*phase).sin() > 0.72) as u8 as f32;
            let v = (n * 0.02 + (*phase * 920.0).sin() * 0.03 * gate) * 0.8;
            (v * 0.85, v)
        }
        AmbientBed::FireCrackle => {
            let crack = if n.abs() > 0.985 { n * 0.28 } else { n * 0.025 };
            (crack, crack * 0.95)
        }
        AmbientBed::RainPatter => {
            let v = n * 0.075;
            (v, v * 0.98)
        }
        AmbientBed::CaveDrip => {
            *phase += TAU * 0.4 / sr;
            let drip = if (*phase).sin() > 0.995 {
                (*phase * 300.0).sin() * 0.14
            } else {
                0.0
            };
            (drip + n * 0.012, drip + n * 0.012)
        }
        AmbientBed::None => (0.0, 0.0),
    }
}

fn mixer_thread_main(rx: Receiver<MixerCmd>, shared: Arc<SharedTelemetry>, initial_muted: bool) {
    let mut core = MixerCore::new(initial_muted);
    let mut sink = AudioOutputSink::open_if_allowed(!initial_muted);
    shared
        .backend_active
        .store(sink.is_active(), Ordering::Relaxed);

    let mut scratch = vec![0i16; 1024 * 2];

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        core.listener_xz = unpack_xz(shared.listener_xz_bits.load(Ordering::Relaxed));
        let mut shutdown = false;
        loop {
            if shared.shutdown.load(Ordering::Acquire) {
                shutdown = true;
                break;
            }
            match rx.try_recv() {
                Ok(MixerCmd::PlayFoley {
                    kind,
                    world_xz,
                    listener_xz,
                    gain,
                    clip,
                }) => {
                    let outcome = core.spawn_voice(kind, world_xz, listener_xz, gain, clip);
                    shared.record_spawn(outcome);
                    shared
                        .active_voices
                        .store(core.voices.len(), Ordering::Relaxed);
                }
                Ok(MixerCmd::PlayPcmClip {
                    clip,
                    volume,
                    source_xz,
                    named_key,
                    is_3d,
                    is_vorbis,
                }) => {
                    let outcome =
                        core.spawn_pcm_clip(clip, volume, source_xz, named_key, is_3d, is_vorbis);
                    shared.record_spawn(outcome);
                    shared
                        .active_voices
                        .store(core.voices.len(), Ordering::Relaxed);
                }
                Ok(MixerCmd::StopNamedVoice { guid, name }) => {
                    core.stop_named_voice(guid, &name);
                    shared
                        .active_voices
                        .store(core.voices.len(), Ordering::Relaxed);
                }
                Ok(MixerCmd::SetMuted(m)) => {
                    core.muted = m;
                    if m {
                        sink.close();
                    } else if !sink.is_active() {
                        sink = AudioOutputSink::open_if_allowed(true);
                    }
                    shared
                        .backend_active
                        .store(sink.is_active(), Ordering::Relaxed);
                }
                Ok(MixerCmd::SetVolumes(v)) => core.volumes = v,
                Ok(MixerCmd::SetAmbient(bed, intensity)) => {
                    core.ambient_bed = bed;
                    core.ambient_intensity = intensity;
                }
                Ok(MixerCmd::Shutdown) | Err(TryRecvError::Disconnected) => {
                    shutdown = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if shutdown {
            break;
        }

        if sink.is_active() {
            if let Some(frames_written) = sink.try_write(|buf| core.mix_into(buf)) {
                shared
                    .samples_mixed
                    .fetch_add(frames_written.0, Ordering::Relaxed);
                shared
                    .active_voices
                    .store(frames_written.1, Ordering::Relaxed);
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        } else {
            let (mixed, active) = core.mix_into(&mut scratch);
            shared.samples_mixed.fetch_add(mixed, Ordering::Relaxed);
            shared.active_voices.store(active, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(20));
        }
    }

    sink.close();
    shared.backend_active.store(false, Ordering::Relaxed);
}

#[cfg(target_os = "windows")]
mod winmm_sink {
    use std::ffi::c_void;
    use std::ptr;

    use super::{CHANNELS, SAMPLE_RATE};

    const WAVE_MAPPER: u32 = u32::MAX;
    const WAVE_FORMAT_PCM: u16 = 1;
    const MMSYSERR_NOERROR: u32 = 0;
    const WHDR_DONE: u32 = 0x0000_0001;
    const WHDR_PREPARED: u32 = 0x0000_0002;
    const CALLBACK_NULL: u32 = 0;

    const RING_BUFFERS: usize = 4;
    const BUFFER_FRAMES: usize = 1024;
    const BUFFER_SAMPLES: usize = BUFFER_FRAMES * 2;

    #[repr(C)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    #[repr(C)]
    struct WaveHdr {
        lp_data: *mut u8,
        dw_buffer_length: u32,
        dw_bytes_recorded: u32,
        dw_user: usize,
        dw_flags: u32,
        dw_loops: u32,
        lp_next: *mut WaveHdr,
        reserved: usize,
    }

    #[link(name = "winmm")]
    extern "system" {
        fn waveOutOpen(
            phwo: *mut isize,
            u_device_id: u32,
            pwfx: *const WaveFormatEx,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn waveOutPrepareHeader(hwo: isize, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutWrite(hwo: isize, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutUnprepareHeader(hwo: isize, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutReset(hwo: isize) -> u32;
        fn waveOutClose(hwo: isize) -> u32;
    }

    struct RingSlot {
        data: Box<[i16; BUFFER_SAMPLES]>,
        hdr: std::pin::Pin<Box<std::cell::UnsafeCell<WaveHdr>>>,
        in_flight: bool,
    }

    impl RingSlot {
        fn hdr_ptr(&self) -> *mut WaveHdr {
            self.hdr.get()
        }

        /// # Safety
        /// `hdr_ptr` must point to a live, properly aligned `WaveHdr` owned by this `RingSlot`.
        unsafe fn read_dw_flags(hdr_ptr: *const WaveHdr) -> u32 {
            std::ptr::addr_of!((*hdr_ptr).dw_flags).read_volatile()
        }

        /// # Safety
        /// `hdr_ptr` must point to a live `WaveHdr` that is NOT currently in-flight in the driver.
        unsafe fn prepare_fields(hdr_ptr: *mut WaveHdr, lp_data: *mut u8, buffer_len: u32) {
            std::ptr::addr_of_mut!((*hdr_ptr).dw_flags).write_volatile(0);
            std::ptr::addr_of_mut!((*hdr_ptr).lp_data).write(lp_data);
            std::ptr::addr_of_mut!((*hdr_ptr).dw_buffer_length).write(buffer_len);
        }
    }

    pub struct AudioOutputSink {
        handle: isize,
        slots: Vec<RingSlot>,
    }

    impl AudioOutputSink {
        pub fn open_if_allowed(allowed: bool) -> Self {
            if !allowed {
                return Self {
                    handle: 0,
                    slots: Vec::new(),
                };
            }
            let block_align = CHANNELS * 2;
            let fmt = WaveFormatEx {
                w_format_tag: WAVE_FORMAT_PCM,
                n_channels: CHANNELS,
                n_samples_per_sec: SAMPLE_RATE,
                n_avg_bytes_per_sec: SAMPLE_RATE * u32::from(block_align),
                n_block_align: block_align,
                w_bits_per_sample: 16,
                cb_size: 0,
            };
            let mut handle: isize = 0;
            // SAFETY: Valid stack pointer to `handle` and `WaveFormatEx` with `CALLBACK_NULL`.
            let rc = unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) };
            if rc != MMSYSERR_NOERROR || handle == 0 {
                return Self {
                    handle: 0,
                    slots: Vec::new(),
                };
            }

            let mut slots = Vec::with_capacity(RING_BUFFERS);
            for _ in 0..RING_BUFFERS {
                let mut data = Box::new([0i16; BUFFER_SAMPLES]);
                let hdr = Box::pin(std::cell::UnsafeCell::new(WaveHdr {
                    lp_data: data.as_mut_ptr().cast::<u8>(),
                    dw_buffer_length: (BUFFER_SAMPLES * 2) as u32,
                    dw_bytes_recorded: 0,
                    dw_user: 0,
                    dw_flags: 0,
                    dw_loops: 0,
                    lp_next: ptr::null_mut(),
                    reserved: 0,
                }));
                slots.push(RingSlot {
                    data,
                    hdr,
                    in_flight: false,
                });
            }
            let _ = std::mem::size_of::<*mut c_void>();
            Self { handle, slots }
        }

        pub fn is_active(&self) -> bool {
            self.handle != 0
        }

        pub fn try_write<F>(&mut self, mut fill: F) -> Option<(u64, usize)>
        where
            F: FnMut(&mut [i16]) -> (u64, usize),
        {
            if self.handle == 0 {
                return None;
            }
            let hdr_size = std::mem::size_of::<WaveHdr>() as u32;
            for slot in &mut self.slots {
                let hdr_ptr = slot.hdr_ptr();
                if slot.in_flight {
                    // SAFETY: `hdr_ptr` is pinned and alive; read `dw_flags` transiently via volatile
                    // load so the driver's completion write is always observed without forming `&WaveHdr`.
                    let flags = unsafe { RingSlot::read_dw_flags(hdr_ptr) };
                    if (flags & WHDR_DONE) == 0 {
                        continue;
                    }
                    // SAFETY: Buffer finished playback (`WHDR_DONE` is set); safe to unprepare.
                    unsafe {
                        waveOutUnprepareHeader(self.handle, hdr_ptr, hdr_size);
                    }
                    slot.in_flight = false;
                }

                let stats = fill(&mut slot.data[..]);
                let lp_data = slot.data.as_mut_ptr().cast::<u8>();
                let buffer_len = (BUFFER_SAMPLES * 2) as u32;

                // SAFETY: `slot.in_flight` is false, so the driver does not own `hdr_ptr`.
                // Both `slot.data` and pinned `slot.hdr` stay alive until `WHDR_DONE` or
                // `waveOutReset` + `waveOutUnprepareHeader` in `close`. No `&mut WaveHdr` is formed.
                unsafe {
                    RingSlot::prepare_fields(hdr_ptr, lp_data, buffer_len);
                    if waveOutPrepareHeader(self.handle, hdr_ptr, hdr_size) != MMSYSERR_NOERROR {
                        return None;
                    }
                    if waveOutWrite(self.handle, hdr_ptr, hdr_size) != MMSYSERR_NOERROR {
                        let flags = RingSlot::read_dw_flags(hdr_ptr);
                        if (flags & WHDR_PREPARED) != 0 {
                            waveOutUnprepareHeader(self.handle, hdr_ptr, hdr_size);
                        }
                        return None;
                    }
                }
                slot.in_flight = true;
                return Some(stats);
            }
            None
        }

        pub fn close(&mut self) {
            if self.handle == 0 {
                return;
            }
            let hdr_size = std::mem::size_of::<WaveHdr>() as u32;
            // SAFETY: Reset stops all pending playback so headers can be safely unprepared.
            unsafe {
                waveOutReset(self.handle);
                for slot in &mut self.slots {
                    let hdr_ptr = slot.hdr_ptr();
                    let flags = RingSlot::read_dw_flags(hdr_ptr);
                    if slot.in_flight || (flags & WHDR_PREPARED) != 0 {
                        waveOutUnprepareHeader(self.handle, hdr_ptr, hdr_size);
                        slot.in_flight = false;
                    }
                }
                waveOutClose(self.handle);
            }
            self.slots.clear();
            self.handle = 0;
        }
    }

    impl Drop for AudioOutputSink {
        fn drop(&mut self) {
            self.close();
        }
    }

    #[cfg(test)]
    mod winmm_tests {
        use super::*;

        #[test]
        fn pinned_wavehdr_pointer_stays_stable_and_volatile_flags_roundtrip() {
            let mut data = Box::new([0i16; BUFFER_SAMPLES]);
            let hdr = Box::pin(std::cell::UnsafeCell::new(WaveHdr {
                lp_data: data.as_mut_ptr().cast::<u8>(),
                dw_buffer_length: (BUFFER_SAMPLES * 2) as u32,
                dw_bytes_recorded: 0,
                dw_user: 0,
                dw_flags: WHDR_DONE,
                dw_loops: 0,
                lp_next: ptr::null_mut(),
                reserved: 0,
            }));
            let slot = RingSlot { data, hdr, in_flight: false };
            let ptr_before = slot.hdr_ptr();
            let mut slots = Vec::new();
            slots.push(slot);
            assert_eq!(slots[0].hdr_ptr(), ptr_before);
            unsafe {
                assert_eq!(RingSlot::read_dw_flags(ptr_before), WHDR_DONE);
                let lp = slots[0].data.as_mut_ptr().cast::<u8>();
                RingSlot::prepare_fields(ptr_before, lp, 64);
                assert_eq!(RingSlot::read_dw_flags(ptr_before), 0);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod winmm_sink {
    pub struct AudioOutputSink;

    impl AudioOutputSink {
        pub fn open_if_allowed(_allowed: bool) -> Self {
            Self
        }
        pub fn is_active(&self) -> bool {
            false
        }
        pub fn try_write<F>(&mut self, _fill: F) -> Option<(u64, usize)>
        where
            F: FnMut(&mut [i16]) -> (u64, usize),
        {
            None
        }
        pub fn close(&mut self) {}
    }
}

use winmm_sink::AudioOutputSink;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_mixer_produces_nonzero_foley_and_updates_telemetry() {
        let mut engine = AudioEngine::new_headless(false);
        engine.set_ambient(AmbientBed::None, 0.0);
        engine.play_foley(FoleyKind::Chop, (2.0, 0.0), (0.0, 0.0), 1.0);
        engine.play_foley(FoleyKind::Mine, (-2.0, 1.0), (0.0, 0.0), 0.9);

        let block = engine.mix_block_for_test(2048);
        assert_eq!(block.len(), 4096);
        assert!(block.iter().any(|&s| s.abs() > 200));

        let tel = engine.telemetry();
        assert_eq!(tel.voices_played, 2);
        assert_eq!(tel.samples_mixed, 2048);
        assert!(!tel.backend_active);
    }

    #[test]
    fn mute_silences_output_and_caps_polyphony() {
        let mut engine = AudioEngine::new_headless(false);
        engine.set_ambient(AmbientBed::None, 0.0);
        for i in 0..48 {
            engine.play_foley(FoleyKind::Thunder, (i as f32 * 0.1, 0.0), (0.0, 0.0), 1.0);
        }
        assert!(engine.telemetry().active_voices <= MAX_VOICES);

        engine.set_muted(true);
        let muted_block = engine.mix_block_for_test(512);
        assert!(muted_block.iter().all(|&s| s == 0));
    }

    #[test]
    fn stereo_panning_attenuates_by_direction_and_distance() {
        let (l_left, r_left) = compute_pan_gains((-12.0, 0.0), (0.0, 0.0), 1.0);
        let (l_right, r_right) = compute_pan_gains((12.0, 0.0), (0.0, 0.0), 1.0);
        let (l_far, r_far) = compute_pan_gains((100.0, 0.0), (0.0, 0.0), 1.0);

        assert!(l_left > r_left);
        assert!(r_right > l_right);
        assert_eq!((l_far, r_far), (0.0, 0.0));
    }

    #[test]
    fn ingests_sim_audio_events_and_v10_deltas() {
        let mut engine = AudioEngine::new_headless(false);
        let events = [
            AudioEvent {
                tick: 10,
                kind: AudioEventKind::Swing,
                entity_id: 1,
                x: 1.0,
                z: 0.0,
            },
            AudioEvent {
                tick: 11,
                kind: AudioEventKind::BossRoar,
                entity_id: 2,
                x: -4.0,
                z: 3.0,
            },
        ];
        engine.ingest_net_events((0.0, 0.0), &events);
        engine.ingest_v10_delta(2, 5, 8, (0.0, 0.0)); // Thunder
        assert_eq!(engine.telemetry().voices_played, 3);
    }

    #[test]
    fn mounts_local_steam_sound_banks_if_present() {
        let Ok(install) = opendst_vfs::DstInstallation::discover() else {
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            return;
        };
        let mut engine = AudioEngine::new_headless(true);
        let count = engine.mount_vfs(&vfs);
        assert!(count > 50, "expected >50 FSB5 banks in local Steam DST, got {count}");
        let tel = engine.telemetry();
        assert_eq!(tel.fsb_banks_indexed as usize, count);
        assert!(tel.fsb_samples_indexed > 500);
    }

    #[test]
    fn resampler_converts_mono_and_stereo_to_44k_stereo_safely() {
        assert!(resample_to_44k_stereo(&[], 1, 44_100).is_empty());
        assert!(resample_to_44k_stereo(&[0.5], 0, 44_100).is_empty());
        assert!(resample_to_44k_stereo(&[0.5], 1, 0).is_empty());

        let mono = [0.25f32, f32::NAN, -2.0, 0.5];
        let out_same = resample_to_44k_stereo(&mono, 1, SAMPLE_RATE);
        assert_eq!(out_same, vec![0.25, 0.25, 0.0, 0.0, -1.0, -1.0, 0.5, 0.5]);

        let stereo_22k = [0.0f32, 1.0, 1.0, 0.0];
        let out_up = resample_to_44k_stereo(&stereo_22k, 2, 22_050);
        assert_eq!(out_up.len(), 8); // 2 frames @ 22.05k -> 4 stereo frames @ 44.1k
        assert!((out_up[0] - 0.0).abs() < 1e-4 && (out_up[1] - 1.0).abs() < 1e-4);
        assert!((out_up[2] - 0.5).abs() < 1e-4 && (out_up[3] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn lru_cache_evicts_oldest_and_respects_bounds() {
        let mut cache = PcmLruCache::new(2, 16); // max 2 clips, 16 bytes (4 f32s)
        let mk = |v: f32| DecodedClip {
            samples_stereo: Arc::from(vec![v, v]), // 8 bytes
            is_vorbis: true,
        };
        cache.insert("a".into(), mk(0.1));
        cache.insert("b".into(), mk(0.2));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 16);
        assert!(cache.get("a").is_some()); // touch "a", so "b" is oldest
        cache.insert("c".into(), mk(0.3));
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());
        assert!(cache.get("b").is_none());
        assert!(cache.total_bytes() <= 16);

        // Oversized single entry must be ignored safely.
        cache.insert(
            "huge".into(),
            DecodedClip {
                samples_stereo: Arc::from(vec![0.0; 10]),
                is_vorbis: true,
            },
        );
        assert!(cache.get("huge").is_none());
    }

    #[test]
    fn plays_real_steam_vorbis_audio_with_honest_telemetry_if_present() {
        let Ok(install) = opendst_vfs::DstInstallation::discover() else {
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            return;
        };
        let mut engine = AudioEngine::new_headless(false);
        engine.set_ambient(AmbientBed::None, 0.0);
        let mounted = engine.mount_vfs(&vfs);
        assert!(mounted > 50);

        let vorbis_kinds = [
            FoleyKind::Chop,
            FoleyKind::Mine,
            FoleyKind::WeaponSwing,
            FoleyKind::HitImpact,
            FoleyKind::Hurt,
            FoleyKind::Eat,
            FoleyKind::Craft,
            FoleyKind::Deploy,
            FoleyKind::CampfireIgnite,
            FoleyKind::CookFinish,
            FoleyKind::Thunder,
            FoleyKind::BossRoar,
            FoleyKind::PortalHum,
            FoleyKind::Prototype,
            FoleyKind::UiClick,
            FoleyKind::Footstep,
        ];
        for kind in vorbis_kinds {
            engine.play_foley(kind, (0.0, 0.0), (0.0, 0.0), 1.0);
        }
        // These two intentionally have no mapped sample and must fall back honestly.
        engine.play_foley(FoleyKind::PhaseChange, (0.0, 0.0), (0.0, 0.0), 1.0);
        engine.play_foley(FoleyKind::PerkProc, (0.0, 0.0), (0.0, 0.0), 1.0);

        let mixed = engine.mix_block_for_test(4096);
        let sum_sq: f64 = mixed
            .iter()
            .map(|&s| {
                let n = f64::from(s) / 32768.0;
                n * n
            })
            .sum();
        let rms = (sum_sq / mixed.len() as f64).sqrt();
        let tel = engine.telemetry();
        eprintln!(
            "AudioEngine real-Steam report: voices={}, vorbis_real={}, foley_fallback={}, rms={rms:.4}, lru_clips={}",
            tel.voices_played,
            tel.vorbis_decoded_real_count,
            tel.foley_fallback_count,
            engine.decoded_clip_count()
        );
        assert_eq!(tel.voices_played, (vorbis_kinds.len() + 2) as u64);
        assert!(tel.vorbis_decoded_real_count >= 12);
        assert!(tel.foley_fallback_count >= 2);
        assert_eq!(
            tel.vorbis_decoded_real_count + tel.foley_fallback_count,
            tel.voices_played
        );
        assert!(rms > 0.01);
    }

    #[test]
    fn resampler_caps_44k_fast_path_at_thirty_seconds() {
        let over_30s = vec![0.25f32; (SAMPLE_RATE as usize) * 32];
        let out = resample_to_44k_stereo(&over_30s, 1, SAMPLE_RATE);
        let expected_samples = (SAMPLE_RATE as usize) * 30 * 2;
        assert_eq!(out.len(), expected_samples);
    }

    #[test]
    fn play_decoded_pcm_spatial_ex_tracks_vorbis_and_bypasses_3d_for_2d() {
        let clip: Arc<[f32]> = Arc::from(vec![0.5f32; 512 * 2]);

        let mut engine_3d = AudioEngine::new_headless(false);
        engine_3d.set_ambient(AmbientBed::None, 0.0);
        // Far away 3D voice is culled cleanly.
        assert!(!engine_3d.play_decoded_pcm_spatial_ex(
            Arc::clone(&clip),
            1.0,
            (500.0, 0.0),
            None,
            true,
            true,
        ));
        assert_eq!(engine_3d.telemetry().vorbis_decoded_real_count, 0);

        let mut engine_2d = AudioEngine::new_headless(false);
        engine_2d.set_ambient(AmbientBed::None, 0.0);
        // Far away 2D voice ignores distance attenuation and stereo pan.
        assert!(engine_2d.play_decoded_pcm_spatial_ex(
            Arc::clone(&clip),
            1.0,
            (500.0, 0.0),
            None,
            false,
            true,
        ));
        let pcm = engine_2d.mix_block_for_test(64);
        assert!(pcm.iter().any(|&s| s.abs() > 1000));
        // Equal L/R verifies center pan (no right-only panning at x = +500).
        assert_eq!(pcm[0], pcm[1]);
        assert_eq!(engine_2d.telemetry().vorbis_decoded_real_count, 1);
    }
}
