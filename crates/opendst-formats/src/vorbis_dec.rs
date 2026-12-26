//! Pure-Rust Vorbis I packet decoder for FMOD FSB5 Mode-15 audio samples.
//!
//! Reconstructs standard Vorbis I identification, comment, and setup packets
//! from FSB5 metadata and feeds raw length-prefixed audio packets directly
//! into `lewton` without requiring Ogg framing or any C library.
//!
//! License: LicenseRef-Freeware-Non-Commercial

use crate::FormatError;

/// Maximum decoded float samples permitted for a single FSB5 Vorbis sample (256 MiB).
#[cfg(feature = "vorbis")]
const MAX_DECODED_SAMPLES: usize = 64 * 1024 * 1024;

/// Decoded interleaved floating-point PCM buffer produced from an FSB5 sample.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedPcm {
    /// Interleaved normalized samples clamped to `[-1.0, 1.0]`.
    pub samples_f32: Vec<f32>,
    /// Output sample rate in Hz.
    pub sample_rate: u32,
    /// Interleaved channel count.
    pub channels: u16,
    /// Number of complete multi-channel frames (`samples_f32.len() / channels`).
    pub frames: usize,
}

impl DecodedPcm {
    /// Convert normalized `f32` PCM samples into clamped `i16` PCM samples.
    pub fn to_i16(&self) -> Vec<i16> {
        self.samples_f32
            .iter()
            .map(|&s| {
                let v = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
                (v * 32_767.0).round() as i16
            })
            .collect()
    }
}

/// Compute a safe, bounded initial capacity for decoded PCM samples so an
/// untrusted `expected_frames` header can never trigger an OOM pre-allocation.
#[cfg(feature = "vorbis")]
fn compute_initial_pcm_capacity(
    packet_count: usize,
    out_channels: usize,
    expected_values: Option<usize>,
) -> usize {
    let target_values = expected_values.unwrap_or(MAX_DECODED_SAMPLES);
    packet_count
        .saturating_mul(2048)
        .saturating_mul(out_channels)
        .min(64 * 1024)
        .min(target_values)
}

/// Reconstruct Vorbis I headers and decode length-prefixed FSB5 Mode-15 packets.
#[cfg(feature = "vorbis")]
pub fn decode_vorbis_packets_f32(
    crc32: u32,
    channels: u16,
    sample_rate: u32,
    expected_frames: u32,
    raw_payload: &[u8],
) -> Result<DecodedPcm, FormatError> {
    use lewton::audio::{read_audio_packet_generic, PreviousWindowRight};
    use lewton::header::{read_header_comment, read_header_ident, read_header_setup};
    use lewton::samples::InterleavedSamples;

    use crate::vorbis_headers::{
        build_comment_packet, build_id_packet, lookup_setup_header, unpack_fsb5_vorbis_packets,
    };

    let setup_bytes = lookup_setup_header(crc32).ok_or_else(|| {
        FormatError::Unsupported(format!(
            "unknown FSB5 Vorbis setup header CRC32 0x{crc32:08X}"
        ))
    })?;
    let id_pkt = build_id_packet(channels, sample_rate)?;
    let comment_pkt = build_comment_packet();

    let ident = read_header_ident(&id_pkt)
        .map_err(|e| FormatError::Invalid(format!("invalid Vorbis ident header: {e:?}")))?;
    let _comment = read_header_comment(&comment_pkt)
        .map_err(|e| FormatError::Invalid(format!("invalid Vorbis comment header: {e:?}")))?;
    let setup = read_header_setup(
        setup_bytes,
        ident.audio_channels,
        (ident.blocksize_0, ident.blocksize_1),
    )
    .map_err(|e| {
        FormatError::Invalid(format!(
            "invalid Vorbis setup header (CRC32 0x{crc32:08X}): {e:?}"
        ))
    })?;

    let packets = unpack_fsb5_vorbis_packets(raw_payload)?;
    if packets.is_empty() {
        return Err(FormatError::Invalid(
            "FSB5 Vorbis sample contains no audio packets".into(),
        ));
    }

    let out_channels = usize::from(ident.audio_channels.max(1));
    let expected_values = (expected_frames as usize).checked_mul(out_channels);
    // Avoid pre-allocating untrusted `expected_frames` (up to 256 MiB); grow lazily
    // during packet decoding while enforcing `MAX_DECODED_SAMPLES` as the hard ceiling.
    let initial_cap = compute_initial_pcm_capacity(packets.len(), out_channels, expected_values);
    let mut out = Vec::with_capacity(initial_cap);
    let mut pwr = PreviousWindowRight::new();

    for pkt in packets {
        let decoded = read_audio_packet_generic::<InterleavedSamples<f32>>(
            &ident, &setup, pkt, &mut pwr,
        )
        .map_err(|e| FormatError::Invalid(format!("Vorbis packet decode error: {e:?}")))?;

        let remaining = MAX_DECODED_SAMPLES.saturating_sub(out.len());
        if decoded.samples.len() > remaining {
            return Err(FormatError::Invalid(
                "decoded Vorbis PCM exceeds maximum allowed buffer size".into(),
            ));
        }

        for s in decoded.samples {
            out.push(if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            });
        }

        if let Some(target) = expected_values {
            if target > 0 && out.len() >= target {
                out.truncate(target);
                break;
            }
        }
    }

    if let Some(target) = expected_values {
        if target > 0 && out.len() > target {
            out.truncate(target);
        }
    }

    let frames = out.len() / out_channels;
    out.truncate(frames * out_channels);

    Ok(DecodedPcm {
        samples_f32: out,
        sample_rate: ident.audio_sample_rate,
        channels: u16::from(ident.audio_channels),
        frames,
    })
}

/// Fallback stub when `opendst-formats` is compiled without the `vorbis` feature.
#[cfg(not(feature = "vorbis"))]
pub fn decode_vorbis_packets_f32(
    crc32: u32,
    _channels: u16,
    _sample_rate: u32,
    _expected_frames: u32,
    _raw_payload: &[u8],
) -> Result<DecodedPcm, FormatError> {
    Err(FormatError::Unsupported(format!(
        "FSB5 Vorbis decoding (CRC32 0x{crc32:08X}) requires feature 'vorbis'"
    )))
}

#[cfg(all(test, feature = "vorbis"))]
mod tests {
    use super::*;
    use crate::vorbis_headers::KNOWN_SETUP_CRCS;

    #[test]
    fn huge_expected_frames_uses_bounded_initial_capacity_without_oom() {
        let crc = KNOWN_SETUP_CRCS[0];
        let max_expected = (u32::MAX as usize).checked_mul(2);
        assert_eq!(compute_initial_pcm_capacity(1, 2, max_expected), 4096);
        assert_eq!(compute_initial_pcm_capacity(10_000, 2, None), 64 * 1024);
        assert_eq!(compute_initial_pcm_capacity(100, 1, Some(512)), 512);
        assert!(compute_initial_pcm_capacity(1, 1, Some(0)) == 0);

        // Single corrupt length-prefixed packet claiming u32::MAX frames must fail cleanly.
        let single_corrupt_packet = [4u8, 0, 0xFF, 0xFF, 0xFF, 0xFF];
        let err = decode_vorbis_packets_f32(crc, 1, 44_100, u32::MAX, &single_corrupt_packet);
        assert!(err.is_err(), "corrupt single packet with u32::MAX frames must fail cleanly");
    }
}
