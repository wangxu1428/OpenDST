//! Pure Rust parser and PCM/IMA-ADPCM decoder for FMOD `FSB5` sound banks.
//!
//! Supports:
//! - Container versions `0` and `1` (64-byte and 60-byte headers).
//! - Packed 64-bit sample headers and variable-length metadata chunks
//!   (channels, frequency override, loop points, peak volume, Vorbis CRC32 + seek table).
//! - Optional UTF-8 name table with strict bounds checking.
//! - Direct decoding of `Pcm8`, `Pcm16`, `Pcm24`, `Pcm32`, `PcmFloat`, and `ImaAdpcm`
//!   samples into interleaved `i16` or normalized `f32` PCM.
//! - Structured `VorbisSampleMeta` inspection for Vorbis-encoded samples without
//!   requiring any external C codec dependency.

use std::ops::Range;

use crate::vorbis_dec::{decode_vorbis_packets_f32, DecodedPcm};
use crate::FormatError;

pub const FSB5_MAGIC: &[u8; 4] = b"FSB5";
pub const FSB5_HEADER_SIZE_V0: usize = 64;
pub const FSB5_HEADER_SIZE_V1: usize = 60;

const CHUNK_CHANNELS: u8 = 1;
const CHUNK_FREQUENCY: u8 = 2;
const CHUNK_LOOP: u8 = 3;
const CHUNK_VORBIS_DATA: u8 = 11;
const CHUNK_PEAK_VOLUME: u8 = 13;
const MAX_FSB5_SAMPLE_NAME_BYTES: usize = 1024;
const MAX_FSB5_TOTAL_NAME_BYTES: usize = 8 * 1024 * 1024;

/// FMOD FSB5 audio sample encoding format (`mode` field in container header).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fsb5Codec {
    None,
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    PcmFloat,
    GcAdpcm,
    ImaAdpcm,
    Vorbis,
    Fadpcm,
    Unknown(u32),
}

impl Fsb5Codec {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::None,
            1 => Self::Pcm8,
            2 => Self::Pcm16,
            3 => Self::Pcm24,
            4 => Self::Pcm32,
            5 => Self::PcmFloat,
            6 => Self::GcAdpcm,
            7 => Self::ImaAdpcm,
            15 => Self::Vorbis,
            16 => Self::Fadpcm,
            other => Self::Unknown(other),
        }
    }

    pub fn raw(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Pcm8 => 1,
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Pcm32 => 4,
            Self::PcmFloat => 5,
            Self::GcAdpcm => 6,
            Self::ImaAdpcm => 7,
            Self::Vorbis => 15,
            Self::Fadpcm => 16,
            Self::Unknown(v) => v,
        }
    }

    pub fn is_directly_decodable(self) -> bool {
        matches!(
            self,
            Self::Pcm8
                | Self::Pcm16
                | Self::Pcm24
                | Self::Pcm32
                | Self::PcmFloat
                | Self::ImaAdpcm
        ) || (cfg!(feature = "vorbis") && self == Self::Vorbis)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pcm8 => "pcm8",
            Self::Pcm16 => "pcm16",
            Self::Pcm24 => "pcm24",
            Self::Pcm32 => "pcm32",
            Self::PcmFloat => "pcmfloat",
            Self::GcAdpcm => "gcadpcm",
            Self::ImaAdpcm => "imaadpcm",
            Self::Vorbis => "vorbis",
            Self::Fadpcm => "fadpcm",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// Parsed FSB5 container header and section offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fsb5Header {
    pub version: u32,
    pub num_samples: u32,
    pub sample_header_size: u32,
    pub name_table_size: u32,
    pub data_size: u32,
    pub codec: Fsb5Codec,
    pub flags: u32,
    pub hash: [u8; 16],
    pub header_size: usize,
    pub sample_headers_offset: usize,
    pub name_table_offset: usize,
    pub data_offset: usize,
}

/// Optional sample loop range in decoded frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fsb5LoopPoints {
    pub start_sample: u32,
    pub end_sample: u32,
}

/// Metadata extracted for Vorbis-encoded FSB5 samples.
///
/// `data_range` is relative to the start of the FSB5 `data` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisSampleMeta {
    pub crc32: u32,
    pub seek_table_len: u32,
    pub data_range: Range<usize>,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_count: u32,
}

/// Parsed metadata for a single sample within an FSB5 bank.
///
/// `data_range` is relative to `header.data_offset` (i.e. inside `0..header.data_size`).
#[derive(Debug, Clone, PartialEq)]
pub struct Fsb5Sample {
    pub index: usize,
    pub name: Option<String>,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_count: u32,
    pub data_range: Range<usize>,
    pub loop_points: Option<Fsb5LoopPoints>,
    pub peak_volume: Option<f32>,
    pub vorbis: Option<VorbisSampleMeta>,
}

/// Parsed FSB5 bank index (header, sample descriptors, optional names).
#[derive(Debug, Clone, PartialEq)]
pub struct Fsb5Bank {
    pub header: Fsb5Header,
    pub samples: Vec<Fsb5Sample>,
}

impl Fsb5Bank {
    /// Parse only the FSB5 container header without reading sample headers or audio data.
    pub fn parse_header(bytes: &[u8]) -> Result<Fsb5Header, FormatError> {
        if bytes.len() < 28 {
            return Err(FormatError::UnexpectedEof("FSB5 header prefix"));
        }
        if &bytes[0..4] != FSB5_MAGIC {
            return Err(FormatError::Invalid("missing FSB5 magic".into()));
        }
        let version = read_u32_le(bytes, 4)?;
        let header_size = match version {
            0 => FSB5_HEADER_SIZE_V0,
            1 => FSB5_HEADER_SIZE_V1,
            other => {
                return Err(FormatError::Unsupported(format!(
                    "unsupported FSB5 version {other}"
                )));
            }
        };
        if bytes.len() < header_size {
            return Err(FormatError::UnexpectedEof("FSB5 full header"));
        }

        let num_samples = read_u32_le(bytes, 8)?;
        let sample_header_size = read_u32_le(bytes, 12)?;
        let name_table_size = read_u32_le(bytes, 16)?;
        let data_size = read_u32_le(bytes, 20)?;
        let codec = Fsb5Codec::from_raw(read_u32_le(bytes, 24)?);

        // Version 0 has an extra 4-byte reserved field after flags before hash (64B total).
        let flags = read_u32_le(bytes, 32)?;
        let hash_off = if version == 0 { 40usize } else { 36usize };
        let mut hash = [0u8; 16];
        hash.copy_from_slice(&bytes[hash_off..hash_off + 16]);

        let sample_headers_offset = header_size;
        let name_table_offset = sample_headers_offset
            .checked_add(sample_header_size as usize)
            .ok_or_else(|| FormatError::Invalid("FSB5 sample_header_size overflow".into()))?;
        let data_offset = name_table_offset
            .checked_add(name_table_size as usize)
            .ok_or_else(|| FormatError::Invalid("FSB5 name_table_size overflow".into()))?;
        let _total = data_offset
            .checked_add(data_size as usize)
            .ok_or_else(|| FormatError::Invalid("FSB5 data_size overflow".into()))?;

        Ok(Fsb5Header {
            version,
            num_samples,
            sample_header_size,
            name_table_size,
            data_size,
            codec,
            flags,
            hash,
            header_size,
            sample_headers_offset,
            name_table_offset,
            data_offset,
        })
    }

    /// Parse header, sample headers, and name table from a full file or header prefix buffer.
    ///
    /// Does not require the audio payload bytes to be present in `bytes`, making it fast
    /// for cataloging large sound banks on disk.
    pub fn parse_header_only(bytes: &[u8]) -> Result<Self, FormatError> {
        let header = Self::parse_header(bytes)?;
        if bytes.len() < header.data_offset {
            return Err(FormatError::UnexpectedEof("FSB5 sample headers/name table"));
        }

        let mut cursor = header.sample_headers_offset;
        let sample_end = header.name_table_offset;
        let data_size = header.data_size as usize;

        struct RawSample {
            sample_rate: u32,
            channels: u16,
            sample_count: u32,
            offset_in_data: usize,
            loop_points: Option<Fsb5LoopPoints>,
            peak_volume: Option<f32>,
            vorbis_crc32: Option<u32>,
            vorbis_seek_len: u32,
        }

        let count = header.num_samples as usize;
        // Guard against absurdly huge bogus counts on corrupted buffers.
        let min_bytes = count
            .checked_mul(8)
            .ok_or_else(|| FormatError::Invalid("FSB5 num_samples overflow".into()))?;
        if min_bytes > header.sample_header_size as usize {
            return Err(FormatError::Invalid(format!(
                "FSB5 num_samples ({count}) exceeds sample_header_size ({})",
                header.sample_header_size
            )));
        }

        let mut raw_samples = Vec::with_capacity(count);
        for _ in 0..count {
            let next_cursor = cursor
                .checked_add(8)
                .ok_or_else(|| FormatError::Invalid("FSB5 sample cursor overflow".into()))?;
            if next_cursor > sample_end {
                return Err(FormatError::UnexpectedEof("FSB5 sample header entry"));
            }
            let packed = read_u64_le(bytes, cursor)?;
            cursor = next_cursor;

            let mut has_next = (packed & 1) != 0;
            let freq_idx = ((packed >> 1) & 0x0F) as u8;
            let mut channels: u16 = if ((packed >> 5) & 1) != 0 { 2 } else { 1 };
            let mut sample_rate = frequency_from_index(freq_idx);
            let offset_units = ((packed >> 6) & 0x0FFF_FFFF) as usize;
            let offset_in_data = offset_units
                .checked_mul(16)
                .ok_or_else(|| FormatError::Invalid("FSB5 sample data offset overflow".into()))?;
            if offset_in_data > data_size {
                return Err(FormatError::Invalid(format!(
                    "FSB5 sample offset {offset_in_data} exceeds data_size {data_size}"
                )));
            }
            let sample_count = (packed >> 34) as u32;

            let mut loop_points = None;
            let mut peak_volume = None;
            let mut vorbis_crc32 = None;
            let mut vorbis_seek_len = 0u32;

            while has_next {
                let chunk_hdr_end = cursor
                    .checked_add(4)
                    .ok_or_else(|| FormatError::Invalid("FSB5 chunk header overflow".into()))?;
                if chunk_hdr_end > sample_end {
                    return Err(FormatError::UnexpectedEof("FSB5 extra chunk header"));
                }
                let chdr = read_u32_le(bytes, cursor)?;
                cursor = chunk_hdr_end;

                has_next = (chdr & 1) != 0;
                let chunk_size = ((chdr >> 1) & 0x00FF_FFFF) as usize;
                let chunk_type = ((chdr >> 25) & 0x7F) as u8;

                let chunk_end = cursor
                    .checked_add(chunk_size)
                    .ok_or_else(|| FormatError::Invalid("FSB5 chunk payload overflow".into()))?;
                if chunk_end > sample_end {
                    return Err(FormatError::UnexpectedEof("FSB5 extra chunk payload"));
                }
                let payload = &bytes[cursor..chunk_end];
                cursor = chunk_end;

                match chunk_type {
                    CHUNK_CHANNELS => {
                        if let Some(&ch) = payload.first() {
                            if ch > 0 {
                                channels = u16::from(ch);
                            }
                        }
                    }
                    CHUNK_FREQUENCY => {
                        if payload.len() >= 4 {
                            let hz = read_u32_le(payload, 0)?;
                            if hz > 0 {
                                sample_rate = hz;
                            }
                        }
                    }
                    CHUNK_LOOP => {
                        if payload.len() >= 8 {
                            loop_points = Some(Fsb5LoopPoints {
                                start_sample: read_u32_le(payload, 0)?,
                                end_sample: read_u32_le(payload, 4)?,
                            });
                        }
                    }
                    CHUNK_VORBIS_DATA => {
                        if payload.len() >= 4 {
                            vorbis_crc32 = Some(read_u32_le(payload, 0)?);
                        }
                        if payload.len() >= 8 {
                            vorbis_seek_len = read_u32_le(payload, 4)?;
                        }
                    }
                    CHUNK_PEAK_VOLUME => {
                        if payload.len() >= 4 {
                            peak_volume = Some(f32::from_le_bytes([
                                payload[0], payload[1], payload[2], payload[3],
                            ]));
                        }
                    }
                    _ => {}
                }
            }

            raw_samples.push(RawSample {
                sample_rate,
                channels,
                sample_count,
                offset_in_data,
                loop_points,
                peak_volume,
                vorbis_crc32,
                vorbis_seek_len,
            });
        }

        let names = parse_name_table(
            bytes,
            header.name_table_offset,
            header.name_table_size as usize,
            count,
        )?;

        let mut samples = Vec::with_capacity(count);
        for (i, raw) in raw_samples.iter().enumerate() {
            let start = raw.offset_in_data;
            let end = raw_samples
                .get(i + 1)
                .map(|next| next.offset_in_data)
                .unwrap_or(data_size);
            if end < start || end > data_size {
                return Err(FormatError::Invalid(format!(
                    "FSB5 sample {i} has invalid range {start}..{end} (data_size={data_size})"
                )));
            }
            let data_range = start..end;
            let vorbis = if header.codec == Fsb5Codec::Vorbis {
                Some(VorbisSampleMeta {
                    crc32: raw.vorbis_crc32.unwrap_or(0),
                    seek_table_len: raw.vorbis_seek_len,
                    data_range: data_range.clone(),
                    sample_rate: raw.sample_rate,
                    channels: raw.channels,
                    sample_count: raw.sample_count,
                })
            } else {
                None
            };

            samples.push(Fsb5Sample {
                index: i,
                name: names.get(i).and_then(Clone::clone),
                sample_rate: raw.sample_rate,
                channels: raw.channels,
                sample_count: raw.sample_count,
                data_range,
                loop_points: raw.loop_points,
                peak_volume: raw.peak_volume,
                vorbis,
            });
        }

        Ok(Self { header, samples })
    }

    /// Parse and validate a complete FSB5 file buffer including payload bounds.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let bank = Self::parse_header_only(bytes)?;
        let required_end = bank
            .header
            .data_offset
            .checked_add(bank.header.data_size as usize)
            .ok_or_else(|| FormatError::Invalid("FSB5 total size overflow".into()))?;
        if bytes.len() < required_end {
            return Err(FormatError::UnexpectedEof("FSB5 audio data payload"));
        }
        Ok(bank)
    }

    /// Return the exact raw payload slice for sample `index`.
    pub fn sample_bytes<'a>(&self, bank_bytes: &'a [u8], index: usize) -> Result<&'a [u8], FormatError> {
        let sample = self
            .samples
            .get(index)
            .ok_or_else(|| FormatError::Invalid(format!("FSB5 sample index {index} out of range")))?;
        let abs_start = self
            .header
            .data_offset
            .checked_add(sample.data_range.start)
            .ok_or_else(|| FormatError::Invalid("FSB5 sample start overflow".into()))?;
        let abs_end = self
            .header
            .data_offset
            .checked_add(sample.data_range.end)
            .ok_or_else(|| FormatError::Invalid("FSB5 sample end overflow".into()))?;
        if abs_end > bank_bytes.len() || abs_end < abs_start {
            return Err(FormatError::UnexpectedEof("FSB5 sample payload bytes"));
        }
        Ok(&bank_bytes[abs_start..abs_end])
    }

    /// Lookup a sample index by case-insensitive name.
    pub fn find_sample_index(&self, name: &str) -> Option<usize> {
        self.samples
            .iter()
            .position(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }

    /// Return Vorbis metadata for sample `index` if this bank uses Vorbis encoding.
    pub fn vorbis_meta(&self, index: usize) -> Option<&VorbisSampleMeta> {
        self.samples.get(index).and_then(|s| s.vorbis.as_ref())
    }

    /// Decode a Mode-15 Vorbis sample directly from an isolated sample payload slice.
    ///
    /// Allows streaming callers to seek and read only `sample.data_range` without
    /// loading an entire FSB5 bank into memory.
    pub fn decode_vorbis_sample_payload(
        &self,
        index: usize,
        sample_payload: &[u8],
    ) -> Result<DecodedPcm, FormatError> {
        if self.header.codec != Fsb5Codec::Vorbis {
            return Err(FormatError::Unsupported(format!(
                "FSB5 codec '{}' ({}) is not Vorbis (mode 15)",
                self.header.codec.name(),
                self.header.codec.raw()
            )));
        }
        let meta = self.vorbis_meta(index).ok_or_else(|| {
            FormatError::Invalid(format!(
                "FSB5 sample index {index} missing Vorbis metadata"
            ))
        })?;
        decode_vorbis_packets_f32(
            meta.crc32,
            meta.channels,
            meta.sample_rate,
            meta.sample_count,
            sample_payload,
        )
    }

    /// Decode a Mode-15 Vorbis sample from a full FSB5 bank buffer into normalized `f32` PCM.
    pub fn decode_sample_vorbis_f32(
        &self,
        bank_bytes: &[u8],
        index: usize,
    ) -> Result<DecodedPcm, FormatError> {
        let raw = self.sample_bytes(bank_bytes, index)?;
        self.decode_vorbis_sample_payload(index, raw)
    }

    /// Decode sample `index` into interleaved `i16` PCM.
    pub fn decode_sample_i16(&self, bank_bytes: &[u8], index: usize) -> Result<Vec<i16>, FormatError> {
        let sample = self
            .samples
            .get(index)
            .ok_or_else(|| FormatError::Invalid(format!("FSB5 sample index {index} out of range")))?;
        let raw = self.sample_bytes(bank_bytes, index)?;
        let ch = usize::from(sample.channels.max(1));
        let max_values = (sample.sample_count as usize).checked_mul(ch);

        match self.header.codec {
            Fsb5Codec::Pcm8 => {
                let len = max_values.map(|m| m.min(raw.len())).unwrap_or(raw.len());
                Ok(raw[..len]
                    .iter()
                    .map(|&b| ((i16::from(b)) - 128) << 8)
                    .collect())
            }
            Fsb5Codec::Pcm16 => {
                let avail = raw.len() / 2;
                let len = max_values.map(|m| m.min(avail)).unwrap_or(avail);
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    out.push(i16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]));
                }
                Ok(out)
            }
            Fsb5Codec::Pcm24 => {
                let avail = raw.len() / 3;
                let len = max_values.map(|m| m.min(avail)).unwrap_or(avail);
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    let b0 = raw[i * 3];
                    let b1 = raw[i * 3 + 1];
                    let b2 = raw[i * 3 + 2];
                    let s24 = ((i32::from(b2) << 24) | (i32::from(b1) << 16) | (i32::from(b0) << 8)) >> 8;
                    out.push((s24 >> 8).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
                }
                Ok(out)
            }
            Fsb5Codec::Pcm32 => {
                let avail = raw.len() / 4;
                let len = max_values.map(|m| m.min(avail)).unwrap_or(avail);
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    let v = i32::from_le_bytes([
                        raw[i * 4],
                        raw[i * 4 + 1],
                        raw[i * 4 + 2],
                        raw[i * 4 + 3],
                    ]);
                    out.push((v >> 16) as i16);
                }
                Ok(out)
            }
            Fsb5Codec::PcmFloat => {
                let avail = raw.len() / 4;
                let len = max_values.map(|m| m.min(avail)).unwrap_or(avail);
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    let f = f32::from_le_bytes([
                        raw[i * 4],
                        raw[i * 4 + 1],
                        raw[i * 4 + 2],
                        raw[i * 4 + 3],
                    ]);
                    let s = if f.is_finite() { f.clamp(-1.0, 1.0) } else { 0.0 };
                    out.push((s * 32767.0).round() as i16);
                }
                Ok(out)
            }
            Fsb5Codec::ImaAdpcm => decode_ima_adpcm(raw, sample.channels, sample.sample_count),
            Fsb5Codec::Vorbis => self
                .decode_vorbis_sample_payload(index, raw)
                .map(|decoded| decoded.to_i16()),
            other => Err(FormatError::Unsupported(format!(
                "FSB5 codec '{}' ({}) requires metadata inspection or fallback synth",
                other.name(),
                other.raw()
            ))),
        }
    }

    /// Decode sample `index` into interleaved normalized `f32` PCM (`[-1.0, 1.0]`).
    pub fn decode_sample_f32(&self, bank_bytes: &[u8], index: usize) -> Result<Vec<f32>, FormatError> {
        let sample = self
            .samples
            .get(index)
            .ok_or_else(|| FormatError::Invalid(format!("FSB5 sample index {index} out of range")))?;
        if self.header.codec == Fsb5Codec::PcmFloat {
            let raw = self.sample_bytes(bank_bytes, index)?;
            let ch = usize::from(sample.channels.max(1));
            let avail = raw.len() / 4;
            let len = (sample.sample_count as usize)
                .checked_mul(ch)
                .map(|m| m.min(avail))
                .unwrap_or(avail);
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let f = f32::from_le_bytes([
                    raw[i * 4],
                    raw[i * 4 + 1],
                    raw[i * 4 + 2],
                    raw[i * 4 + 3],
                ]);
                out.push(if f.is_finite() { f.clamp(-1.0, 1.0) } else { 0.0 });
            }
            return Ok(out);
        }
        if self.header.codec == Fsb5Codec::Vorbis {
            return self
                .decode_sample_vorbis_f32(bank_bytes, index)
                .map(|decoded| decoded.samples_f32);
        }
        let pcm = self.decode_sample_i16(bank_bytes, index)?;
        Ok(pcm.into_iter().map(|s| f32::from(s) / 32768.0).collect())
    }
}

const IMA_INDEX_TABLE: [i8; 16] = [
    -1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8,
];

const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];

fn ima_step(nibble: u8, predictor: &mut i32, step_index: &mut i32) -> i16 {
    let step = IMA_STEP_TABLE[(*step_index).clamp(0, 88) as usize];
    let mut diff = step >> 3;
    if (nibble & 1) != 0 {
        diff += step >> 2;
    }
    if (nibble & 2) != 0 {
        diff += step >> 1;
    }
    if (nibble & 4) != 0 {
        diff += step;
    }
    if (nibble & 8) != 0 {
        *predictor -= diff;
    } else {
        *predictor += diff;
    }
    *predictor = (*predictor).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
    *step_index = (*step_index + i32::from(IMA_INDEX_TABLE[(nibble & 0x0F) as usize])).clamp(0, 88);
    *predictor as i16
}

/// Decodes FMOD FSB5 interleaved IMA-ADPCM (`36 * channels` bytes per block, 65 frames per block).
fn decode_ima_adpcm(raw: &[u8], channels: u16, sample_count: u32) -> Result<Vec<i16>, FormatError> {
    let ch = usize::from(channels.max(1));
    let block_bytes = ch
        .checked_mul(36)
        .ok_or_else(|| FormatError::Invalid("IMA-ADPCM block size overflow".into()))?;
    if block_bytes == 0 || raw.is_empty() {
        return Ok(Vec::new());
    }
    let target_frames = if sample_count == 0 {
        (raw.len() / block_bytes) * 65
    } else {
        sample_count as usize
    };
    let mut out = Vec::with_capacity(target_frames.saturating_mul(ch));
    let mut frames_written = 0usize;
    let mut offset = 0usize;

    while offset + block_bytes <= raw.len() && frames_written < target_frames {
        let mut predictors = vec![0i32; ch];
        let mut step_indices = vec![0i32; ch];
        for c in 0..ch {
            let hdr_off = offset + c * 4;
            predictors[c] = i32::from(i16::from_le_bytes([raw[hdr_off], raw[hdr_off + 1]]));
            step_indices[c] = i32::from(raw[hdr_off + 2]).clamp(0, 88);
            out.push(predictors[c] as i16);
        }
        frames_written += 1;

        let data_start = offset + ch * 4;
        // Each block holds 32 bytes (64 nibbles) per channel, interleaved 2 bytes (4 samples) or
        // 1 byte per channel. FMOD FSB5 packs 32 bytes per channel sequentially in 2-byte words.
        for byte_idx in 0..32usize {
            if frames_written >= target_frames {
                break;
            }
            for c in 0..ch {
                let b = raw[data_start + byte_idx * ch + c];
                out.push(ima_step(b & 0x0F, &mut predictors[c], &mut step_indices[c]));
            }
            frames_written += 1;
            if frames_written >= target_frames {
                break;
            }
            for c in 0..ch {
                let b = raw[data_start + byte_idx * ch + c];
                out.push(ima_step((b >> 4) & 0x0F, &mut predictors[c], &mut step_indices[c]));
            }
            frames_written += 1;
        }

        offset += block_bytes;
    }

    out.truncate(target_frames.saturating_mul(ch));
    Ok(out)
}

fn parse_name_table(
    bytes: &[u8],
    offset: usize,
    size: usize,
    num_samples: usize,
) -> Result<Vec<Option<String>>, FormatError> {
    if size == 0 {
        return Ok(vec![None; num_samples]);
    }
    let table_end = offset
        .checked_add(size)
        .ok_or_else(|| FormatError::Invalid("FSB5 name table overflow".into()))?;
    if table_end > bytes.len() {
        return Err(FormatError::UnexpectedEof("FSB5 name table"));
    }
    let table = &bytes[offset..table_end];
    let min_offsets = num_samples
        .checked_mul(4)
        .ok_or_else(|| FormatError::Invalid("FSB5 name offset table overflow".into()))?;
    if min_offsets > table.len() {
        return Err(FormatError::UnexpectedEof("FSB5 name table offsets"));
    }

    let mut names = Vec::with_capacity(num_samples);
    let mut total_name_bytes = 0usize;
    for i in 0..num_samples {
        let rel = read_u32_le(table, i * 4)? as usize;
        if rel >= table.len() {
            return Err(FormatError::Invalid(format!(
                "FSB5 name offset {rel} exceeds name_table_size {}",
                table.len()
            )));
        }
        let scan_limit = table
            .len()
            .min(rel.saturating_add(MAX_FSB5_SAMPLE_NAME_BYTES + 1));
        let end = match table[rel..scan_limit].iter().position(|&b| b == 0) {
            Some(p) => rel + p,
            None if scan_limit - rel > MAX_FSB5_SAMPLE_NAME_BYTES => {
                return Err(FormatError::Invalid(format!(
                    "FSB5 sample name length exceeds cap {MAX_FSB5_SAMPLE_NAME_BYTES}"
                )));
            }
            None => scan_limit,
        };
        let name_len = end - rel;
        total_name_bytes = total_name_bytes
            .checked_add(name_len)
            .ok_or_else(|| FormatError::Invalid("FSB5 total name bytes overflow".into()))?;
        if total_name_bytes > MAX_FSB5_TOTAL_NAME_BYTES {
            return Err(FormatError::Invalid(format!(
                "FSB5 cumulative sample name bytes exceed cap {MAX_FSB5_TOTAL_NAME_BYTES}"
            )));
        }
        let name = String::from_utf8_lossy(&table[rel..end]).into_owned();
        names.push(Some(name));
    }
    Ok(names)
}

fn frequency_from_index(idx: u8) -> u32 {
    match idx {
        0 => 0,
        1 => 8_000,
        2 => 11_000,
        3 => 11_025,
        4 => 16_000,
        5 => 22_050,
        6 => 24_000,
        7 => 32_000,
        8 => 44_100,
        9 => 48_000,
        10 => 96_000,
        _ => 44_100,
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, FormatError> {
    let end = offset
        .checked_add(4)
        .ok_or(FormatError::UnexpectedEof("u32"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or(FormatError::UnexpectedEof("u32"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, FormatError> {
    let end = offset
        .checked_add(8)
        .ok_or(FormatError::UnexpectedEof("u64"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or(FormatError::UnexpectedEof("u64"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn pack_sample_header(
        has_next: bool,
        freq_idx: u8,
        stereo: bool,
        offset_bytes: usize,
        sample_count: u32,
    ) -> u64 {
        assert_eq!(offset_bytes % 16, 0);
        let mut h = 0u64;
        if has_next {
            h |= 1;
        }
        h |= u64::from(freq_idx & 0x0F) << 1;
        if stereo {
            h |= 1u64 << 5;
        }
        h |= ((offset_bytes / 16) as u64 & 0x0FFF_FFFF) << 6;
        h |= u64::from(sample_count) << 34;
        h
    }

    fn build_synthetic_fsb5(
        version: u32,
        codec: Fsb5Codec,
        sample_headers: &[u8],
        names: &[&str],
        data: &[u8],
    ) -> Vec<u8> {
        let mut name_table = Vec::new();
        if !names.is_empty() {
            let mut offsets = vec![0u32; names.len()];
            let mut strings = Vec::new();
            let base = names.len() * 4;
            for (i, name) in names.iter().enumerate() {
                offsets[i] = (base + strings.len()) as u32;
                strings.extend_from_slice(name.as_bytes());
                strings.push(0);
            }
            for off in offsets {
                name_table.extend_from_slice(&off.to_le_bytes());
            }
            name_table.extend_from_slice(&strings);
        }

        let mut out = Vec::new();
        out.extend_from_slice(FSB5_MAGIC);
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(names.len().max(1) as u32).to_le_bytes());
        out.extend_from_slice(&(sample_headers.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_table.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&codec.raw().to_le_bytes());
        // zero + flags (+ v0 extra reserved u32 before hash)
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if version == 0 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        // hash (16 bytes) + dummy (8 bytes)
        out.extend_from_slice(&[0xAB; 16]);
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(sample_headers);
        out.extend_from_slice(&name_table);
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn parses_and_decodes_synthetic_pcm16() {
        let pcm_in: [i16; 8] = [0, 1000, -1000, 16384, -16384, 32767, -32768, 42];
        let mut data = Vec::new();
        for s in pcm_in {
            data.extend_from_slice(&s.to_le_bytes());
        }
        // Pad to 16-byte FSB5 alignment.
        while data.len() % 16 != 0 {
            data.push(0);
        }
        let shdr = pack_sample_header(false, 8, false, 0, pcm_in.len() as u32).to_le_bytes();
        let buf = build_synthetic_fsb5(1, Fsb5Codec::Pcm16, &shdr, &["test_beep"], &data);

        let bank = Fsb5Bank::parse(&buf).expect("valid synthetic PCM16 FSB5");
        assert_eq!(bank.header.codec, Fsb5Codec::Pcm16);
        assert_eq!(bank.samples.len(), 1);
        assert_eq!(bank.samples[0].name.as_deref(), Some("test_beep"));
        assert_eq!(bank.samples[0].sample_rate, 44_100);
        assert_eq!(bank.find_sample_index("TEST_BEEP"), Some(0));

        let decoded = bank.decode_sample_i16(&buf, 0).expect("decode pcm16");
        assert_eq!(decoded, pcm_in);
    }

    #[test]
    fn parses_and_decodes_synthetic_pcm_float_v0() {
        let floats: [f32; 4] = [0.0, 0.5, -0.5, 1.0];
        let mut data = Vec::new();
        for f in floats {
            data.extend_from_slice(&f.to_le_bytes());
        }
        let shdr = pack_sample_header(false, 9, true, 0, 2).to_le_bytes();
        let buf = build_synthetic_fsb5(0, Fsb5Codec::PcmFloat, &shdr, &["stereo_tone"], &data);

        let bank = Fsb5Bank::parse(&buf).expect("valid v0 PCMFloat FSB5");
        assert_eq!(bank.header.version, 0);
        assert_eq!(bank.header.header_size, FSB5_HEADER_SIZE_V0);
        assert_eq!(bank.samples[0].channels, 2);
        assert_eq!(bank.samples[0].sample_rate, 48_000);

        let f32_out = bank.decode_sample_f32(&buf, 0).expect("decode f32");
        assert_eq!(f32_out, floats);
    }

    #[test]
    fn decodes_synthetic_ima_adpcm_mono() {
        // 1 mono block = 4 byte header + 32 bytes payload = 36 bytes (padded to 48 bytes).
        let mut data = vec![0u8; 48];
        // predictor = 1200, step_index = 10
        data[0..2].copy_from_slice(&1200i16.to_le_bytes());
        data[2] = 10;
        data[3] = 0;
        // Fill alternating nibbles so signal moves measurably.
        for b in &mut data[4..36] {
            *b = 0x3A;
        }
        let shdr = pack_sample_header(false, 8, false, 0, 65).to_le_bytes();
        let buf = build_synthetic_fsb5(1, Fsb5Codec::ImaAdpcm, &shdr, &["adpcm_hit"], &data);

        let bank = Fsb5Bank::parse(&buf).expect("valid IMA-ADPCM FSB5");
        let pcm = bank.decode_sample_i16(&buf, 0).expect("decode adpcm");
        assert_eq!(pcm.len(), 65);
        assert_eq!(pcm[0], 1200);
        assert!(pcm.iter().any(|&s| s != 1200));
    }

    #[test]
    fn extracts_vorbis_metadata_and_loop_chunks() {
        let mut shdr = Vec::new();
        shdr.extend_from_slice(&pack_sample_header(true, 8, false, 0, 44100).to_le_bytes());
        // Chunk 1: loop (type=3, size=8, has_next=true)
        let ch1 = 1u32 | (8u32 << 1) | (u32::from(CHUNK_LOOP) << 25);
        shdr.extend_from_slice(&ch1.to_le_bytes());
        shdr.extend_from_slice(&100u32.to_le_bytes());
        shdr.extend_from_slice(&2000u32.to_le_bytes());
        // Chunk 2: vorbis data (type=11, size=8, has_next=false)
        let ch2 = (8u32 << 1) | (u32::from(CHUNK_VORBIS_DATA) << 25);
        shdr.extend_from_slice(&ch2.to_le_bytes());
        shdr.extend_from_slice(&0xDEADBEEFu32.to_le_bytes());
        shdr.extend_from_slice(&12u32.to_le_bytes());

        let data = vec![0xAAu8; 64];
        let buf = build_synthetic_fsb5(1, Fsb5Codec::Vorbis, &shdr, &["loop_voice"], &data);

        let bank = Fsb5Bank::parse(&buf).expect("valid vorbis FSB5");
        let meta = bank.vorbis_meta(0).expect("vorbis metadata present");
        assert_eq!(meta.crc32, 0xDEADBEEF);
        assert_eq!(meta.seek_table_len, 12);
        assert_eq!(meta.data_range, 0..64);
        assert_eq!(meta.sample_rate, 44_100);
        assert_eq!(
            bank.samples[0].loop_points,
            Some(Fsb5LoopPoints {
                start_sample: 100,
                end_sample: 2000,
            })
        );
        assert!(bank.decode_sample_i16(&buf, 0).is_err());
    }

    #[test]
    fn rejects_corrupted_and_truncated_buffers_without_panicking() {
        assert!(Fsb5Bank::parse(&[]).is_err());
        assert!(Fsb5Bank::parse(b"NOT_FSB5_DATA_AT_ALL_1234567890").is_err());

        let shdr = pack_sample_header(false, 8, false, 0, 100).to_le_bytes();
        let valid = build_synthetic_fsb5(1, Fsb5Codec::Pcm16, &shdr, &["x"], &vec![0u8; 32]);
        assert!(Fsb5Bank::parse(&valid[..valid.len() - 1]).is_err());
        assert!(Fsb5Bank::parse_header_only(&valid[..20]).is_err());

        // Bogus huge num_samples should be rejected safely.
        let mut bogus = valid.clone();
        bogus[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Fsb5Bank::parse_header_only(&bogus).is_err());
    }

    #[test]
    fn parses_real_steam_beefalo_fsb_if_present() {
        let path = Path::new(r"D:\steam\steamapps\common\Don't Starve Together\data\sound\beefalo.fsb");
        if !path.is_file() {
            return;
        }
        let bytes = std::fs::read(path).expect("read beefalo.fsb");
        let bank = Fsb5Bank::parse(&bytes).expect("parse real beefalo.fsb");
        assert_eq!(bank.header.codec, Fsb5Codec::Vorbis);
        assert!(bank.samples.len() > 50);
        assert!(bank.vorbis_meta(0).is_some());
        assert!(bank.samples[0].name.is_some());
    }

    #[test]
    fn vorbis_header_lookup_and_packet_unpack_safety() {
        use crate::vorbis_headers::{
            build_comment_packet, build_id_packet, lookup_setup_header,
            unpack_fsb5_vorbis_packets, FSB5_VORBIS_HEADER_COUNT, KNOWN_SETUP_CRCS,
        };

        assert_eq!(KNOWN_SETUP_CRCS.len(), FSB5_VORBIS_HEADER_COUNT);
        for &crc in &KNOWN_SETUP_CRCS {
            let hdr = lookup_setup_header(crc).expect("known CRC must resolve");
            assert!(hdr.starts_with(b"\x05vorbis"));
        }
        assert!(lookup_setup_header(0xDEAD_BEEF).is_none());

        let id = build_id_packet(2, 44_100).expect("valid id packet");
        assert_eq!(id[0], 0x01);
        assert_eq!(&id[1..7], b"vorbis");
        assert_eq!(id[11], 2);
        assert_eq!(id[28], 0xB8);
        assert_eq!(id[29], 0x01);
        assert!(build_id_packet(0, 44_100).is_err());
        assert!(build_id_packet(1, 0).is_err());

        let comment = build_comment_packet();
        assert_eq!(comment[0], 0x03);
        assert_eq!(&comment[1..7], b"vorbis");
        assert_eq!(comment[15], 0x01);

        // Normal packet stream ending in zero terminator.
        let mut buf = Vec::new();
        buf.extend_from_slice(&3u16.to_le_bytes());
        buf.extend_from_slice(&[1, 2, 3]);
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&[4, 5]);
        buf.extend_from_slice(&0u16.to_le_bytes());
        let pkts = unpack_fsb5_vorbis_packets(&buf).expect("valid packets");
        assert_eq!(pkts, vec![&[1u8, 2, 3][..], &[4u8, 5][..]]);

        // 0xFFFF padding terminator and single trailing alignment byte.
        let mut padded = Vec::new();
        padded.extend_from_slice(&2u16.to_le_bytes());
        padded.extend_from_slice(&[9, 8]);
        padded.extend_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(
            unpack_fsb5_vorbis_packets(&padded).expect("0xFFFF stop"),
            vec![&[9u8, 8][..]]
        );
        assert!(unpack_fsb5_vorbis_packets(&[0x00]).expect("trailing byte").is_empty());

        // Truncated payload must return Err without panicking.
        let trunc = [10u8, 0, 1, 2, 3];
        assert!(unpack_fsb5_vorbis_packets(&trunc).is_err());
    }

    #[cfg(feature = "vorbis")]
    #[test]
    fn corrupt_vorbis_payload_returns_error_without_panicking() {
        use crate::vorbis_dec::decode_vorbis_packets_f32;
        use crate::vorbis_headers::KNOWN_SETUP_CRCS;

        let crc = KNOWN_SETUP_CRCS[0];
        assert!(decode_vorbis_packets_f32(0x1234_5678, 1, 44_100, 100, &[]).is_err());
        assert!(decode_vorbis_packets_f32(crc, 1, 44_100, 100, &[]).is_err());
        assert!(decode_vorbis_packets_f32(crc, 1, 44_100, 100, &[0x00, 0x00]).is_err());
        let bogus = [4u8, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0];
        assert!(decode_vorbis_packets_f32(crc, 1, 44_100, 100, &bogus).is_err());
        let trunc = [0x40u8, 0, 0x11, 0x22];
        assert!(decode_vorbis_packets_f32(crc, 1, 44_100, 100, &trunc).is_err());
    }

    #[cfg(feature = "vorbis")]
    #[test]
    fn decodes_real_steam_vorbis_banks_if_present() {
        use std::collections::{BTreeSet, HashSet};
        use crate::vorbis_headers::lookup_setup_header;

        let sound_dir = Path::new(r"D:\steam\steamapps\common\Don't Starve Together\data\sound");
        if !sound_dir.is_dir() {
            return;
        }
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(sound_dir).expect("read sound dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("fsb")) {
                paths.push(path);
            }
        }
        paths.sort();

        let mut vorbis_banks = 0usize;
        let mut total_vorbis_samples = 0usize;
        let mut unique_crcs = BTreeSet::new();
        let mut matched_crcs = BTreeSet::new();
        let mut decoded_combos: HashSet<(u32, u16, u32)> = HashSet::new();
        let mut all_combos: HashSet<(u32, u16, u32)> = HashSet::new();
        let mut banks_decoded = 0usize;
        let mut total_frames_decoded = 0usize;
        let mut nonzero_rms_count = 0usize;
        let mut samples_decoded = 0usize;
        let mut max_rms = 0.0f64;

        for path in paths {
            let bytes = std::fs::read(&path).expect("read fsb");
            let Ok(bank) = Fsb5Bank::parse(&bytes) else {
                continue;
            };
            if bank.header.codec != Fsb5Codec::Vorbis {
                continue;
            }
            vorbis_banks += 1;
            let mut bank_ok = false;

            for (idx, sample) in bank.samples.iter().enumerate() {
                total_vorbis_samples += 1;
                let meta = sample.vorbis.as_ref().expect("vorbis meta");
                unique_crcs.insert(meta.crc32);
                if lookup_setup_header(meta.crc32).is_some() {
                    matched_crcs.insert(meta.crc32);
                }
                let combo = (meta.crc32, meta.channels, meta.sample_rate);
                all_combos.insert(combo);

                let need_combo = !decoded_combos.contains(&combo);
                let need_bank = !bank_ok;
                if !need_combo && !need_bank {
                    continue;
                }

                let decoded = bank
                    .decode_sample_vorbis_f32(&bytes, idx)
                    .unwrap_or_else(|e| panic!("failed decoding {:?} sample {idx}: {e}", path));
                assert!(!decoded.samples_f32.is_empty(), "empty PCM for {:?}", path);
                assert_eq!(decoded.channels, meta.channels);
                assert_eq!(decoded.sample_rate, meta.sample_rate);
                assert!(
                    decoded.samples_f32.iter().all(|s| s.is_finite() && s.abs() <= 1.0),
                    "non-finite or out-of-range PCM in {:?}",
                    path
                );
                let sum_sq: f64 = decoded
                    .samples_f32
                    .iter()
                    .map(|&s| {
                        let d = f64::from(s);
                        d * d
                    })
                    .sum();
                let rms = (sum_sq / decoded.samples_f32.len() as f64).sqrt();
                assert!(rms.is_finite());
                if rms > max_rms {
                    max_rms = rms;
                }
                if rms > 1e-5 {
                    nonzero_rms_count += 1;
                }
                total_frames_decoded += decoded.frames;
                samples_decoded += 1;
                decoded_combos.insert(combo);
                bank_ok = true;
            }
            if bank_ok {
                banks_decoded += 1;
            }
        }

        eprintln!(
            "FSB5 Vorbis real-Steam report: banks={banks_decoded}/{vorbis_banks}, total_samples={total_vorbis_samples}, crcs_matched={}/{}, combos_decoded={}/{}, samples_decoded={samples_decoded}, nonzero_rms={nonzero_rms_count}/{samples_decoded}, frames={total_frames_decoded}, max_rms={max_rms:.4}",
            matched_crcs.len(),
            unique_crcs.len(),
            decoded_combos.len(),
            all_combos.len()
        );
        assert!(vorbis_banks >= 100);
        assert_eq!(matched_crcs.len(), unique_crcs.len());
        assert_eq!(banks_decoded, vorbis_banks);
        assert_eq!(decoded_combos.len(), all_combos.len());
        assert!(nonzero_rms_count > 0);
        assert!(max_rms > 0.01);
    }

    #[test]
    fn name_table_rejects_oversized_and_quadratic_duplicate_names() {
        // 1) Duplicate offsets pointing to a single name > MAX_FSB5_SAMPLE_NAME_BYTES.
        let num_a = 8usize;
        let str_off_a = (num_a * 4) as u32;
        let mut table_a = Vec::with_capacity(num_a * 4 + MAX_FSB5_SAMPLE_NAME_BYTES + 16);
        for _ in 0..num_a {
            table_a.extend_from_slice(&str_off_a.to_le_bytes());
        }
        table_a.extend(std::iter::repeat_n(b'a', MAX_FSB5_SAMPLE_NAME_BYTES + 8));
        table_a.push(0);
        let err_a = parse_name_table(&table_a, 0, table_a.len(), num_a)
            .expect_err("oversized sample name must be rejected");
        assert!(matches!(err_a, FormatError::Invalid(_)));

        // 2) Many duplicate offsets pointing to a valid 1000-byte name -> > 8 MiB cumulative cap.
        let name_len = 1000usize;
        let num_b = (MAX_FSB5_TOTAL_NAME_BYTES / name_len) + 100;
        let str_off_b = (num_b * 4) as u32;
        let mut table_b = Vec::with_capacity(num_b * 4 + name_len + 1);
        for _ in 0..num_b {
            table_b.extend_from_slice(&str_off_b.to_le_bytes());
        }
        table_b.extend(std::iter::repeat_n(b'b', name_len));
        table_b.push(0);
        let err_b = parse_name_table(&table_b, 0, table_b.len(), num_b)
            .expect_err("quadratic duplicate name amplification must be rejected");
        assert!(matches!(err_b, FormatError::Invalid(_)));
    }
}
