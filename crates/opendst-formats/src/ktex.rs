use crate::FormatError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PixelFormat {
    Dxt1 = 0,
    Dxt3 = 1,
    Dxt5 = 2,
    Rgba8 = 4,
    Rgb8 = 5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KtexMip {
    pub width: u16,
    pub height: u16,
    pub pitch: u16,
    pub data_size: u32,
    pub flags: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KtexHeader {
    pub platform: u8,
    pub pixel_format: PixelFormat,
    pub texture_type: u8,
    pub num_mips: u8,
    pub flags: u16,
    pub mips: Vec<KtexMip>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16, FormatError> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or(FormatError::UnexpectedEof("u16"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, FormatError> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or(FormatError::UnexpectedEof("u32"))?;
    Ok(u32::from_le_bytes(bytes.try_into().expect("slice length checked")))
}

impl KtexHeader {
    /// Parses the fixed header and all 10-byte mip descriptors, returning the
    /// byte offset at which mip payload data begins.  Klei's on-disk mip
    /// descriptor is `(width:u16, height:u16, pitch:u16, size:u32)`; the
    /// historical `flags` field is retained as zero for API compatibility.
    pub fn parse(data: &[u8]) -> Result<(Self, usize), FormatError> {
        if data.get(..4) != Some(b"KTEX") {
            return Err(FormatError::Invalid("missing KTEX magic".into()));
        }
        let packed = read_u32(data, 4)?;
        // KTEX packs the small enum fields first, followed by mip count/flags.
        let platform = (packed & 0x0f) as u8;
        let pixel_format_raw = ((packed >> 4) & 0x0f) as u8;
        let texture_type = ((packed >> 8) & 0x0f) as u8;
        let declared_num_mips = ((packed >> 12) & 0x0f) as u8;
        let flags = ((packed >> 20) & 0x0fff) as u16;
        let pixel_format = match pixel_format_raw {
            0 => PixelFormat::Dxt1,
            1 => PixelFormat::Dxt3,
            2 => PixelFormat::Dxt5,
            4 => PixelFormat::Rgba8,
            5 => PixelFormat::Rgb8,
            value => return Err(FormatError::Unsupported(format!("KTEX pixel format {value}"))),
        };
        // Prefer the native layout and determine the descriptor count by an
        // exact payload-size equation.  This also handles native files whose
        // packed count nibble is a producer-specific flag rather than a count.
        let mut chosen = None;
        for count in 1..=64usize {
            let descriptor_end = 8usize.checked_add(count.checked_mul(10).ok_or_else(|| FormatError::Invalid("KTEX descriptor overflow".into()))?).ok_or_else(|| FormatError::Invalid("KTEX descriptor overflow".into()))?;
            if descriptor_end > data.len() { break; }
            let mut mips = Vec::with_capacity(count);
            let mut payload_size = 0usize;
            let mut valid = true;
            for i in 0..count {
                let offset = 8 + i * 10;
                let width = read_u16(data, offset)?;
                let height = read_u16(data, offset + 2)?;
                let pitch = read_u16(data, offset + 4)?;
                let data_size = read_u32(data, offset + 6)?;
                if width == 0 || height == 0 || data_size == 0 {
                    valid = false;
                    break;
                }
                payload_size = match payload_size.checked_add(data_size as usize) {
                    Some(size) => size,
                    None => { valid = false; break; }
                };
                mips.push(KtexMip { width, height, pitch, data_size, flags: 0 });
            }
            if valid && descriptor_end.checked_add(payload_size) == Some(data.len()) {
                chosen = Some((mips, descriptor_end));
                break;
            }
        }
        // Keep a small compatibility path for synthetic streams using the
        // older `(width,height,size:u32,flags:u16)` convention.
        if chosen.is_none() {
            let count = usize::from(declared_num_mips.max(1));
            let descriptor_end = 8usize.checked_add(count.checked_mul(10).ok_or_else(|| FormatError::Invalid("KTEX descriptor overflow".into()))?).ok_or_else(|| FormatError::Invalid("KTEX descriptor overflow".into()))?;
            if descriptor_end > data.len() { return Err(FormatError::UnexpectedEof("KTEX mip descriptors")); }
            let mut mips = Vec::with_capacity(count);
            for i in 0..count {
                let offset = 8 + i * 10;
                let width = read_u16(data, offset)?;
                let height = read_u16(data, offset + 2)?;
                let data_size = read_u32(data, offset + 4)?;
                let mip_flags = read_u16(data, offset + 8)?;
                mips.push(KtexMip { width, height, pitch: 0, data_size, flags: mip_flags });
            }
            chosen = Some((mips, descriptor_end));
        }
        let (mips, offset) = chosen.ok_or_else(|| FormatError::Invalid("KTEX has no mip levels".into()))?;
        let num_mips = u8::try_from(mips.len()).map_err(|_| FormatError::Invalid("too many KTEX mip levels".into()))?;
        Ok((Self { platform, pixel_format, texture_type, num_mips, flags, mips }, offset))
    }
}

fn rgb565(value: u16) -> [u8; 3] {
    let r = ((value >> 11) & 31) as u8;
    let g = ((value >> 5) & 63) as u8;
    let b = (value & 31) as u8;
    [(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]
}

fn color_table(c0: u16, c1: u16, dxt1: bool) -> [[u8; 4]; 4] {
    let a = rgb565(c0);
    let b = rgb565(c1);
    let mut table = [[0; 4]; 4];
    table[0] = [a[0], a[1], a[2], 255];
    table[1] = [b[0], b[1], b[2], 255];
    if c0 > c1 || !dxt1 {
        for channel in 0..3 {
            table[2][channel] = ((2 * a[channel] as u16 + b[channel] as u16) / 3) as u8;
            table[3][channel] = ((a[channel] as u16 + 2 * b[channel] as u16) / 3) as u8;
        }
        table[2][3] = 255;
        table[3][3] = 255;
    } else {
        for channel in 0..3 {
            table[2][channel] = ((a[channel] as u16 + b[channel] as u16) / 2) as u8;
        }
        table[2][3] = 255;
        table[3] = [0, 0, 0, 0];
    }
    table
}

fn decode_color_block(data: &[u8], dxt1: bool, pixels: &mut [[u8; 4]; 16]) {
    let c0 = u16::from_le_bytes([data[0], data[1]]);
    let c1 = u16::from_le_bytes([data[2], data[3]]);
    let table = color_table(c0, c1, dxt1);
    let indices = u32::from_le_bytes(data[4..8].try_into().expect("DXT color index width"));
    for (i, pixel) in pixels.iter_mut().enumerate() {
        *pixel = table[((indices >> (i * 2)) & 3) as usize];
    }
}

fn decode_block(format: PixelFormat, data: &[u8]) -> [[u8; 4]; 16] {
    let mut pixels = [[0; 4]; 16];
    match format {
        PixelFormat::Dxt1 => decode_color_block(data, true, &mut pixels),
        PixelFormat::Dxt3 => {
            decode_color_block(&data[8..16], false, &mut pixels);
            for (i, pixel) in pixels.iter_mut().enumerate() {
                let nibble = (data[i / 2] >> (4 * (i & 1))) & 0x0f;
                pixel[3] = nibble * 17;
            }
        }
        PixelFormat::Dxt5 => {
            decode_color_block(&data[8..16], false, &mut pixels);
            let a0 = data[0];
            let a1 = data[1];
            let mut alpha = [0; 8];
            alpha[0] = a0;
            alpha[1] = a1;
            if a0 > a1 {
                for i in 1..=6 {
                    alpha[i + 1] = (((7 - i) as u16 * a0 as u16 + i as u16 * a1 as u16) / 7) as u8;
                }
            } else {
                for i in 1..=4 {
                    alpha[i + 1] = (((5 - i) as u16 * a0 as u16 + i as u16 * a1 as u16) / 5) as u8;
                }
                alpha[6] = 0;
                alpha[7] = 255;
            }
            let mut indices = 0u64;
            for i in 0..6 {
                indices |= (data[2 + i] as u64) << (8 * i);
            }
            for (i, pixel) in pixels.iter_mut().enumerate() {
                pixel[3] = alpha[((indices >> (i * 3)) & 7) as usize];
            }
        }
        PixelFormat::Rgba8 | PixelFormat::Rgb8 => unreachable!("uncompressed formats have no blocks"),
    }
    pixels
}

pub fn decode_mip0(data: &[u8], flip_vertical: bool) -> Result<(DecodedImage, KtexHeader), FormatError> {
    let (header, payload_offset) = KtexHeader::parse(data)?;
    let mip = &header.mips[0];
    let width = mip.width as usize;
    let height = mip.height as usize;
    let pixel_count = width.checked_mul(height).ok_or_else(|| FormatError::Invalid("image dimensions overflow".into()))?;
    let payload_end = payload_offset.checked_add(mip.data_size as usize).ok_or_else(|| FormatError::Invalid("mip size overflow".into()))?;
    let source = data.get(payload_offset..payload_end).ok_or(FormatError::UnexpectedEof("mip payload"))?;
    let mut rgba = vec![0; pixel_count.checked_mul(4).ok_or_else(|| FormatError::Invalid("image byte count overflow".into()))?];

    match header.pixel_format {
        PixelFormat::Rgba8 | PixelFormat::Rgb8 => {
            let channels = if header.pixel_format == PixelFormat::Rgba8 { 4 } else { 3 };
            let expected = pixel_count.checked_mul(channels).ok_or_else(|| FormatError::Invalid("image byte count overflow".into()))?;
            if source.len() < expected { return Err(FormatError::Invalid(format!("mip has {} bytes, expected at least {expected}", source.len()))); }
            for i in 0..pixel_count {
                rgba[i * 4..i * 4 + 3].copy_from_slice(&source[i * channels..i * channels + 3]);
                rgba[i * 4 + 3] = if channels == 4 { source[i * 4 + 3] } else { 255 };
            }
        }
        format => {
            let block_size = if format == PixelFormat::Dxt1 { 8 } else { 16 };
            let blocks_x = width.div_ceil(4);
            let blocks_y = height.div_ceil(4);
            let expected = blocks_x.checked_mul(blocks_y).and_then(|n| n.checked_mul(block_size)).ok_or_else(|| FormatError::Invalid("compressed size overflow".into()))?;
            if source.len() < expected { return Err(FormatError::Invalid(format!("compressed mip has {} bytes, expected at least {expected}", source.len()))); }
            for by in 0..blocks_y {
                for bx in 0..blocks_x {
                    let block_index = by * blocks_x + bx;
                    let block = &source[block_index * block_size..(block_index + 1) * block_size];
                    let decoded = decode_block(format, block);
                    for y in 0..4 {
                        for x in 0..4 {
                            let px = bx * 4 + x;
                            let py = by * 4 + y;
                            if px < width && py < height {
                                let dest = (py * width + px) * 4;
                                rgba[dest..dest + 4].copy_from_slice(&decoded[y * 4 + x]);
                            }
                        }
                    }
                }
            }
        }
    }

    if flip_vertical {
        let row_bytes = width * 4;
        for y in 0..height / 2 {
            let opposite = height - 1 - y;
            for x in 0..row_bytes { rgba.swap(y * row_bytes + x, opposite * row_bytes + x); }
        }
    }
    Ok((DecodedImage { width: width as u32, height: height as u32, rgba }, header))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ktex(format: u8, width: u16, height: u16, payload: &[u8]) -> Vec<u8> {
        let packed = ((format as u32) << 4) | (1 << 12);
        let mut bytes = b"KTEX".to_vec();
        bytes.extend_from_slice(&packed.to_le_bytes());
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn decodes_rgba_and_flips_rows() {
        let payload = [255, 0, 0, 255, 0, 255, 0, 128];
        let (image, _) = decode_mip0(&make_ktex(4, 1, 2, &payload), true).unwrap();
        assert_eq!(&image.rgba, &[0, 255, 0, 128, 255, 0, 0, 255]);
    }

    #[test]
    fn decodes_dxt1_and_crops_partial_block() {
        // red endpoint, index 0 for every texel; the 1x1 output crops the rest.
        let mut block = vec![0u8; 8];
        block[0..2].copy_from_slice(&0xf800u16.to_le_bytes());
        block[2..4].copy_from_slice(&0x07e0u16.to_le_bytes());
        let (image, _) = decode_mip0(&make_ktex(0, 1, 1, &block), false).unwrap();
        assert_eq!(image.rgba, [255, 0, 0, 255]);
    }

    #[test]
    fn decodes_dxt5_alpha_palette() {
        let mut block = vec![0u8; 16];
        block[0] = 255;
        block[1] = 0;
        block[8..10].copy_from_slice(&0xf800u16.to_le_bytes());
        block[10..12].copy_from_slice(&0x07e0u16.to_le_bytes());
        // First texel uses endpoint alpha 0; second uses alpha index 1.
        block[2] = 1 << 3;
        let (image, _) = decode_mip0(&make_ktex(2, 2, 1, &block), false).unwrap();
        assert_eq!(image.rgba[3], 255);
        assert_eq!(image.rgba[7], 0);
    }

    #[test]
    fn decodes_installed_tile_textures_when_available() {
        let root = std::path::Path::new(r"D:\steam\steamapps\common\Don't Starve Together\data");
        if !root.is_dir() {
            return;
        }
        for name in ["grass", "forest", "carpet"] {
            let path = root.join("levels").join("tiles").join(format!("{name}.tex"));
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let (image, _) = decode_mip0(&bytes, true).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            // Current PC data ships grass/forest at 2048x1024 while carpet is
            // 1024x1024; both are valid KTEX mip-0 dimensions.
            let expected = if name == "carpet" { (1024, 1024) } else { (2048, 1024) };
            assert_eq!((image.width, image.height), expected, "{}", path.display());
            assert!(image.rgba.chunks_exact(4).any(|p| p[0] != 0 || p[1] != 0 || p[2] != 0), "{} is all black", path.display());
            assert!(image.rgba.chunks_exact(4).any(|p| p[3] != 0), "{} is fully transparent", path.display());
        }
    }
}
