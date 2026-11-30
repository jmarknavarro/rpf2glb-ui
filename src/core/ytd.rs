//! YTD (`pgDictionary<grcTexturePC>`) parsing and mip-0 surface decoding to RGBA8.
//!
//! TextureDictionary (0x40): `+0x20` hash list `{ptr,count}`, `+0x30` texture pointer list.
//! Texture (0x90): `+0x28` name ptr, `+0x50` width, `+0x52` height, `+0x56` stride,
//! `+0x58` format, `+0x5D` mip levels, `+0x70` pixel data ptr (graphics segment).

use super::error::{CoreError, Result};
use super::hash::joaat;
use super::rsc7::{Resource, VirtualReader, SYSTEM_BASE};

const fn fourcc(s: &[u8; 4]) -> u32 {
    (s[0] as u32) | (s[1] as u32) << 8 | (s[2] as u32) << 16 | (s[3] as u32) << 24
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexFormat {
    Dxt1,
    Dxt3,
    Dxt5,
    Bc4,
    Bc5,
    Bc7,
    /// D3DFMT_A8R8G8B8: bytes in memory are B, G, R, A.
    Bgra8,
    /// D3DFMT_X8R8G8B8
    Bgrx8,
    /// D3DFMT_A8B8G8R8: bytes in memory are R, G, B, A.
    Rgba8,
    A1R5G5B5,
    A8,
    L8,
    Unknown(u32),
}

impl TexFormat {
    pub const DXT1: u32 = fourcc(b"DXT1");
    pub const DXT3: u32 = fourcc(b"DXT3");
    pub const DXT5: u32 = fourcc(b"DXT5");
    pub const ATI1: u32 = fourcc(b"ATI1");
    pub const ATI2: u32 = fourcc(b"ATI2");
    pub const BC7: u32 = fourcc(b"BC7 ");

    pub fn from_u32(v: u32) -> Self {
        match v {
            Self::DXT1 => TexFormat::Dxt1,
            Self::DXT3 => TexFormat::Dxt3,
            Self::DXT5 => TexFormat::Dxt5,
            Self::ATI1 => TexFormat::Bc4,
            Self::ATI2 => TexFormat::Bc5,
            Self::BC7 => TexFormat::Bc7,
            21 => TexFormat::Bgra8,
            22 => TexFormat::Bgrx8,
            25 => TexFormat::A1R5G5B5,
            28 => TexFormat::A8,
            32 => TexFormat::Rgba8,
            50 => TexFormat::L8,
            other => TexFormat::Unknown(other),
        }
    }

    pub fn to_u32(self) -> u32 {
        match self {
            TexFormat::Dxt1 => Self::DXT1,
            TexFormat::Dxt3 => Self::DXT3,
            TexFormat::Dxt5 => Self::DXT5,
            TexFormat::Bc4 => Self::ATI1,
            TexFormat::Bc5 => Self::ATI2,
            TexFormat::Bc7 => Self::BC7,
            TexFormat::Bgra8 => 21,
            TexFormat::Bgrx8 => 22,
            TexFormat::A1R5G5B5 => 25,
            TexFormat::A8 => 28,
            TexFormat::Rgba8 => 32,
            TexFormat::L8 => 50,
            TexFormat::Unknown(v) => v,
        }
    }

    pub fn label(self) -> String {
        match self {
            TexFormat::Dxt1 => "DXT1".into(),
            TexFormat::Dxt3 => "DXT3".into(),
            TexFormat::Dxt5 => "DXT5".into(),
            TexFormat::Bc4 => "BC4/ATI1".into(),
            TexFormat::Bc5 => "BC5/ATI2".into(),
            TexFormat::Bc7 => "BC7".into(),
            TexFormat::Bgra8 => "A8R8G8B8".into(),
            TexFormat::Bgrx8 => "X8R8G8B8".into(),
            TexFormat::Rgba8 => "A8B8G8R8".into(),
            TexFormat::A1R5G5B5 => "A1R5G5B5".into(),
            TexFormat::A8 => "A8".into(),
            TexFormat::L8 => "L8".into(),
            TexFormat::Unknown(v) => format!("unknown({v:#x})"),
        }
    }

    fn block_bytes(self) -> Option<usize> {
        match self {
            TexFormat::Dxt1 | TexFormat::Bc4 => Some(8),
            TexFormat::Dxt3 | TexFormat::Dxt5 | TexFormat::Bc5 | TexFormat::Bc7 => Some(16),
            _ => None,
        }
    }

    fn pixel_bytes(self) -> Option<usize> {
        match self {
            TexFormat::Bgra8 | TexFormat::Bgrx8 | TexFormat::Rgba8 => Some(4),
            TexFormat::A1R5G5B5 => Some(2),
            TexFormat::A8 | TexFormat::L8 => Some(1),
            _ => None,
        }
    }
}

/// Byte size of the top mip level.
pub fn mip0_size(format: TexFormat, width: u32, height: u32) -> Option<usize> {
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    if let Some(bb) = format.block_bytes() {
        Some(w.div_ceil(4) * h.div_ceil(4) * bb)
    } else {
        format.pixel_bytes().map(|pb| w * h * pb)
    }
}

/// A decoded texture (mip 0, RGBA8, rows top-to-bottom).
#[derive(Debug, Clone)]
pub struct DecodedTexture {
    pub name: String,
    pub hash: u32,
    pub width: u32,
    pub height: u32,
    pub levels: u8,
    pub format: TexFormat,
    pub rgba: Vec<u8>,
}

/// Decode one mip surface into tightly packed RGBA8.
pub fn decode_surface(format: TexFormat, width: u32, height: u32, data: &[u8]) -> Result<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(CoreError::Format(format!("bad texture size {w}x{h}")));
    }
    let need = mip0_size(format, width, height)
        .ok_or_else(|| CoreError::Unsupported(format!("texture format {}", format.label())))?;
    if data.len() < need {
        return Err(CoreError::Format(format!("texture data truncated ({} < {need} bytes)", data.len())));
    }
    let data = &data[..need];
    let mut out = vec![0u8; w * h * 4];

    match format {
        TexFormat::Dxt1 | TexFormat::Dxt3 | TexFormat::Dxt5 | TexFormat::Bc4 | TexFormat::Bc5 => {
            // bcndecode works on whole blocks; decode a block-padded image then crop.
            let (pw, ph) = (w.div_ceil(4) * 4, h.div_ceil(4) * 4);
            let enc = match format {
                TexFormat::Dxt1 => bcndecode::BcnEncoding::Bc1,
                TexFormat::Dxt3 => bcndecode::BcnEncoding::Bc2,
                TexFormat::Dxt5 => bcndecode::BcnEncoding::Bc3,
                TexFormat::Bc4 => bcndecode::BcnEncoding::Bc4,
                _ => bcndecode::BcnEncoding::Bc5,
            };
            let fmt = if format == TexFormat::Bc4 { bcndecode::BcnDecoderFormat::LUM } else { bcndecode::BcnDecoderFormat::RGBA };
            let dec = bcndecode::decode(data, pw, ph, enc, fmt)
                .map_err(|e| CoreError::Format(format!("BCn decode failed: {e:?}")))?;
            let bpp = if format == TexFormat::Bc4 { 1 } else { 4 };
            for y in 0..h {
                for x in 0..w {
                    let s = (y * pw + x) * bpp;
                    let d = (y * w + x) * 4;
                    if bpp == 1 {
                        let l = dec[s];
                        out[d..d + 4].copy_from_slice(&[l, l, l, 255]);
                    } else {
                        out[d..d + 4].copy_from_slice(&dec[s..s + 4]);
                        if format == TexFormat::Bc5 {
                            // Two-channel normal map: reconstruct Z, force opaque.
                            let nx = out[d] as f32 / 127.5 - 1.0;
                            let ny = out[d + 1] as f32 / 127.5 - 1.0;
                            let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
                            out[d + 2] = ((nz * 0.5 + 0.5) * 255.0) as u8;
                            out[d + 3] = 255;
                        }
                    }
                }
            }
        }
        TexFormat::Bc7 => {
            let bw = w.div_ceil(4);
            let mut block = [0u8; 64];
            for by in 0..h.div_ceil(4) {
                for bx in 0..bw {
                    let src = &data[(by * bw + bx) * 16..][..16];
                    bcdec_rs::bc7(src, &mut block, 16);
                    for py in 0..4 {
                        for px in 0..4 {
                            let (x, y) = (bx * 4 + px, by * 4 + py);
                            if x < w && y < h {
                                let s = py * 16 + px * 4;
                                out[(y * w + x) * 4..][..4].copy_from_slice(&block[s..s + 4]);
                            }
                        }
                    }
                }
            }
        }
        TexFormat::Bgra8 | TexFormat::Bgrx8 => {
            for (o, i) in out.chunks_exact_mut(4).zip(data.chunks_exact(4)) {
                let a = if format == TexFormat::Bgrx8 { 255 } else { i[3] };
                o.copy_from_slice(&[i[2], i[1], i[0], a]);
            }
        }
        TexFormat::Rgba8 => out.copy_from_slice(data),
        TexFormat::A1R5G5B5 => {
            for (o, i) in out.chunks_exact_mut(4).zip(data.chunks_exact(2)) {
                let v = u16::from_le_bytes([i[0], i[1]]);
                let c5 = |s: u16| (((v >> s) & 31) as u32 * 255 / 31) as u8;
                o.copy_from_slice(&[c5(10), c5(5), c5(0), if v & 0x8000 != 0 { 255 } else { 0 }]);
            }
        }
        TexFormat::A8 => {
            for (o, &a) in out.chunks_exact_mut(4).zip(data) {
                o.copy_from_slice(&[255, 255, 255, a]);
            }
        }
        TexFormat::L8 => {
            for (o, &l) in out.chunks_exact_mut(4).zip(data) {
                o.copy_from_slice(&[l, l, l, 255]);
            }
        }
        TexFormat::Unknown(v) => return Err(CoreError::Unsupported(format!("texture format {v:#x}"))),
    }
    Ok(out)
}

/// Header information for one texture (no pixel decode).
#[derive(Debug, Clone)]
pub struct TextureHeader {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub levels: u8,
    pub format: TexFormat,
    pub data_ptr: Option<u64>,
}

/// Read a `grcTexture` header at `ptr`.
pub fn read_texture_header(vr: &VirtualReader, ptr: u64) -> Result<TextureHeader> {
    let name = match vr.ptr(ptr, 0x28)? {
        Some(p) => vr.cstring(p)?,
        None => String::new(),
    };
    Ok(TextureHeader {
        name,
        width: vr.u16(ptr, 0x50)? as u32,
        height: vr.u16(ptr, 0x52)? as u32,
        stride: vr.u16(ptr, 0x56)? as u32,
        format: TexFormat::from_u32(vr.u32(ptr, 0x58)?),
        levels: vr.u8(ptr, 0x5D)?,
        data_ptr: vr.ptr(ptr, 0x70)?,
    })
}

/// Read and decode the texture at `ptr`.
pub fn read_texture(vr: &VirtualReader, ptr: u64) -> Result<DecodedTexture> {
    let h = read_texture_header(vr, ptr)?;
    let data_ptr = h.data_ptr.ok_or(CoreError::NullPointer("texture data"))?;
    let size = mip0_size(h.format, h.width, h.height)
        .ok_or_else(|| CoreError::Unsupported(format!("texture format {}", h.format.label())))?;
    let data = vr.slice(data_ptr, size)?;
    let rgba = decode_surface(h.format, h.width, h.height, data)?;
    Ok(DecodedTexture {
        hash: joaat(&h.name),
        name: h.name,
        width: h.width,
        height: h.height,
        levels: h.levels,
        format: h.format,
        rgba,
    })
}

/// Parse a texture dictionary at `ptr`. Textures that fail to decode are reported in
/// `warnings` instead of aborting the whole dictionary.
pub fn read_texture_dictionary(vr: &VirtualReader, ptr: u64, warnings: &mut Vec<String>) -> Result<Vec<DecodedTexture>> {
    let (tex_list, count) = vr.list(ptr, 0x30)?;
    let Some(list) = tex_list else { return Ok(Vec::new()) };
    let ptrs = vr.ptr_array(list, count as usize)?;
    let mut out = Vec::with_capacity(ptrs.len());
    for (i, p) in ptrs.into_iter().enumerate() {
        if p == 0 {
            continue;
        }
        match read_texture(vr, p) {
            Ok(t) => out.push(t),
            Err(e) => {
                let name = read_texture_header(vr, p).map(|h| h.name).unwrap_or_else(|_| format!("#{i}"));
                warnings.push(format!("texture {name}: {e}"));
            }
        }
    }
    Ok(out)
}

/// A parsed `.ytd` file.
#[derive(Debug, Clone, Default)]
pub struct TextureDictionary {
    pub textures: Vec<DecodedTexture>,
    pub warnings: Vec<String>,
}

impl TextureDictionary {
    pub fn find(&self, name: &str) -> Option<&DecodedTexture> {
        let h = joaat(name);
        self.textures.iter().find(|t| t.hash == h)
    }
}

/// Parse a `.ytd` from its RSC7 resource (root block at `0x50000000`).
pub fn parse_ytd(res: &Resource) -> Result<TextureDictionary> {
    let vr = res.reader();
    let mut warnings = res.warnings.clone();
    let textures = read_texture_dictionary(&vr, SYSTEM_BASE, &mut warnings)?;
    Ok(TextureDictionary { textures, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxt1_solid_red_with_crop() {
        // color0 = pure red (565), color1 = black, all indices 0.
        let block = [0x00, 0xF8, 0x00, 0x00, 0, 0, 0, 0];
        let data: Vec<u8> = block.iter().copied().cycle().take(8 * 4).collect(); // 2x2 blocks
        let out = decode_surface(TexFormat::Dxt1, 6, 5, &data).unwrap();
        assert_eq!(out.len(), 6 * 5 * 4);
        assert!(out.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));
    }

    #[test]
    fn bgra_swizzle() {
        let out = decode_surface(TexFormat::Bgra8, 1, 1, &[1, 2, 3, 4]).unwrap();
        assert_eq!(out, vec![3, 2, 1, 4]);
    }

    #[test]
    fn truncated_data_errors() {
        assert!(decode_surface(TexFormat::Dxt5, 8, 8, &[0; 10]).is_err());
    }
}
