//! RSC7 resource container and bounds-checked virtual pointer reader.
//!
//! A resource is a 16-byte header (`RSC7`, version, system flags, graphics flags) followed by
//! raw-deflate data that inflates to the system ("virtual") segment immediately followed by the
//! graphics ("physical") segment. In-resource pointers are `0x5xxxxxxx` (system) or
//! `0x6xxxxxxx` (graphics) with the low 28 bits as segment offset.

use super::error::{CoreError, Result};
use super::rpf::inflate_raw;

pub const RSC7_MAGIC: u32 = 0x3743_5352;
pub const SYSTEM_BASE: u64 = 0x5000_0000;
pub const GRAPHICS_BASE: u64 = 0x6000_0000;

/// Decode a page-flags word into a byte size.
pub fn size_from_flags(flags: u32) -> usize {
    let s0 = ((flags >> 27) & 0x1) as usize;
    let s1 = ((flags >> 26) & 0x1) as usize;
    let s2 = ((flags >> 25) & 0x1) as usize;
    let s3 = ((flags >> 24) & 0x1) as usize;
    let s4 = ((flags >> 17) & 0x7F) as usize;
    let s5 = ((flags >> 11) & 0x3F) as usize;
    let s6 = ((flags >> 7) & 0xF) as usize;
    let s7 = ((flags >> 5) & 0x3) as usize;
    let s8 = ((flags >> 4) & 0x1) as usize;
    let base = 0x200usize << (flags & 0xF);
    base * (s0 + s1 * 2 + s2 * 4 + s3 * 8 + s4 * 16 + s5 * 32 + s6 * 64 + s7 * 128 + s8 * 256)
}

/// Resource version encoded in the top nibbles of the two flag words.
pub fn version_from_flags(system_flags: u32, graphics_flags: u32) -> u32 {
    ((system_flags >> 28) & 0xF) << 4 | ((graphics_flags >> 28) & 0xF)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rsc7Header {
    pub version: u32,
    pub system_flags: u32,
    pub graphics_flags: u32,
}

impl Rsc7Header {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 16 {
            return Err(CoreError::OutOfBounds { offset: 0, len: 16, size: bytes.len() as u64 });
        }
        let r = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
        let magic = r(0);
        if magic != RSC7_MAGIC {
            return Err(CoreError::BadMagic { expected: RSC7_MAGIC, found: magic });
        }
        Ok(Self { version: r(4), system_flags: r(8), graphics_flags: r(12) })
    }
    pub fn system_size(&self) -> usize {
        size_from_flags(self.system_flags)
    }
    pub fn graphics_size(&self) -> usize {
        size_from_flags(self.graphics_flags)
    }
}

/// A decompressed resource split into its two segments.
#[derive(Debug, Clone)]
pub struct Resource {
    pub header: Rsc7Header,
    pub system: Vec<u8>,
    pub graphics: Vec<u8>,
    pub warnings: Vec<String>,
}

impl Resource {
    /// Parse a resource file as stored in an RPF (header + compressed payload).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let header = Rsc7Header::parse(bytes)?;
        let sys_size = header.system_size();
        let gfx_size = header.graphics_size();
        let total = sys_size + gfx_size;
        let payload = &bytes[16..];
        let mut warnings = Vec::new();
        let mut data = match inflate_raw(payload, total) {
            Ok(d) => d,
            Err(_) if payload.len() >= total => {
                warnings.push("payload is not deflated; treating as stored".into());
                payload[..total].to_vec()
            }
            Err(e) => return Err(e),
        };
        if data.len() < total {
            warnings.push(format!("resource inflated to {} bytes, flags say {total}; zero padding", data.len()));
            data.resize(total, 0);
        }
        let graphics = data[sys_size..total].to_vec();
        data.truncate(sys_size);
        Ok(Self { header, system: data, graphics, warnings })
    }

    pub fn reader(&self) -> VirtualReader<'_> {
        VirtualReader::new(&self.system, &self.graphics)
    }
}

/// Bounds-checked reader translating RAGE virtual pointers into segment slices.
#[derive(Clone, Copy)]
pub struct VirtualReader<'a> {
    system: &'a [u8],
    graphics: &'a [u8],
}

impl<'a> VirtualReader<'a> {
    pub fn new(system: &'a [u8], graphics: &'a [u8]) -> Self {
        Self { system, graphics }
    }

    /// True if `ptr` looks like a valid (non-null) system or graphics pointer.
    pub fn is_ptr(ptr: u64) -> bool {
        ptr >> 32 == 0 && matches!((ptr >> 28) & 0xF, 5 | 6)
    }

    /// Translate a pointer to `(segment, offset)`.
    pub fn translate(&self, ptr: u64) -> Result<(&'a [u8], usize)> {
        if ptr == 0 {
            return Err(CoreError::NullPointer("pointer"));
        }
        if ptr >> 32 != 0 {
            return Err(CoreError::BadPointer { ptr, len: 0 });
        }
        let off = (ptr & 0x0FFF_FFFF) as usize;
        match (ptr >> 28) & 0xF {
            5 => Ok((self.system, off)),
            6 => Ok((self.graphics, off)),
            _ => Err(CoreError::BadPointer { ptr, len: 0 }),
        }
    }

    /// Borrow `len` bytes at `ptr`.
    pub fn slice(&self, ptr: u64, len: usize) -> Result<&'a [u8]> {
        let (seg, off) = self.translate(ptr)?;
        off.checked_add(len)
            .and_then(|end| seg.get(off..end))
            .ok_or(CoreError::BadPointer { ptr, len })
    }

    fn arr<const N: usize>(&self, ptr: u64, off: u64) -> Result<[u8; N]> {
        let p = ptr.checked_add(off).ok_or(CoreError::BadPointer { ptr, len: N })?;
        Ok(self.slice(p, N)?.try_into().unwrap())
    }

    pub fn u8(&self, ptr: u64, off: u64) -> Result<u8> {
        Ok(self.arr::<1>(ptr, off)?[0])
    }
    pub fn u16(&self, ptr: u64, off: u64) -> Result<u16> {
        Ok(u16::from_le_bytes(self.arr(ptr, off)?))
    }
    pub fn i16(&self, ptr: u64, off: u64) -> Result<i16> {
        Ok(i16::from_le_bytes(self.arr(ptr, off)?))
    }
    pub fn u32(&self, ptr: u64, off: u64) -> Result<u32> {
        Ok(u32::from_le_bytes(self.arr(ptr, off)?))
    }
    pub fn u64(&self, ptr: u64, off: u64) -> Result<u64> {
        Ok(u64::from_le_bytes(self.arr(ptr, off)?))
    }
    pub fn f32(&self, ptr: u64, off: u64) -> Result<f32> {
        Ok(f32::from_le_bytes(self.arr(ptr, off)?))
    }
    pub fn vec3(&self, ptr: u64, off: u64) -> Result<[f32; 3]> {
        Ok([self.f32(ptr, off)?, self.f32(ptr, off + 4)?, self.f32(ptr, off + 8)?])
    }
    pub fn vec4(&self, ptr: u64, off: u64) -> Result<[f32; 4]> {
        Ok([self.f32(ptr, off)?, self.f32(ptr, off + 4)?, self.f32(ptr, off + 8)?, self.f32(ptr, off + 12)?])
    }

    /// Read a pointer field; returns `None` for null.
    pub fn ptr(&self, ptr: u64, off: u64) -> Result<Option<u64>> {
        let p = self.u64(ptr, off)?;
        Ok(if p == 0 { None } else { Some(p) })
    }

    /// Read a NUL-terminated string at `ptr` (max 512 bytes).
    pub fn cstring(&self, ptr: u64) -> Result<String> {
        let (seg, off) = self.translate(ptr)?;
        let rest = seg.get(off..).ok_or(CoreError::BadPointer { ptr, len: 1 })?;
        let rest = &rest[..rest.len().min(512)];
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
    }

    /// Read a `pgObjectArray`-style list header `{ u64 ptr, u16 count, u16 capacity }`.
    pub fn list(&self, ptr: u64, off: u64) -> Result<(Option<u64>, u16)> {
        Ok((self.ptr(ptr, off)?, self.u16(ptr, off + 8)?))
    }

    /// Read an array of `count` pointers stored at `ptr`.
    pub fn ptr_array(&self, ptr: u64, count: usize) -> Result<Vec<u64>> {
        (0..count as u64).map(|i| self.u64(ptr, i * 8)).collect()
    }
}
