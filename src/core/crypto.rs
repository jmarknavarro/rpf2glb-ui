//! RPF7 encryption handling.
//!
//! Unencrypted archives (`0x00000000` and `OPEN` / `0x4E45504F`, which is what most modding
//! tools write) work out of the box. Rockstar-encrypted archives need key material that is
//! **not** shipped with this tool; supply it through a [`Decryptor`]. [`GtaKeys`] loads the
//! commonly used key files from a folder:
//!
//! * `gtav_aes_key.dat`            – 32 byte AES-256 key (AES archives, `0x0FFFFFF9`)
//! * `gtav_ng_key.dat`             – 101 × 272 byte NG keys (NG archives, `0x0FEFFFFF`)
//! * `gtav_ng_decrypt_tables.dat`  – 17 × 16 × 256 u32 NG decrypt tables

use std::path::Path;

use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, BlockEncryptMut, KeyInit};

use super::error::{CoreError, Result};
use super::hash::joaat;

pub const ENC_NONE: u32 = 0x0000_0000;
pub const ENC_OPEN: u32 = 0x4E45_504F;
pub const ENC_AES: u32 = 0x0FFF_FFF9;
pub const ENC_NG: u32 = 0x0FEF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    None,
    Open,
    Aes,
    Ng,
    Unknown(u32),
}

impl Encryption {
    pub fn from_u32(v: u32) -> Self {
        match v {
            ENC_NONE => Encryption::None,
            ENC_OPEN => Encryption::Open,
            ENC_AES => Encryption::Aes,
            ENC_NG => Encryption::Ng,
            other => Encryption::Unknown(other),
        }
    }
    pub fn to_u32(self) -> u32 {
        match self {
            Encryption::None => ENC_NONE,
            Encryption::Open => ENC_OPEN,
            Encryption::Aes => ENC_AES,
            Encryption::Ng => ENC_NG,
            Encryption::Unknown(v) => v,
        }
    }
    pub fn is_encrypted(self) -> bool {
        !matches!(self, Encryption::None | Encryption::Open)
    }
    pub fn label(self) -> String {
        match self {
            Encryption::None => "none".into(),
            Encryption::Open => "OPEN".into(),
            Encryption::Aes => "AES".into(),
            Encryption::Ng => "NG".into(),
            Encryption::Unknown(v) => format!("unknown {v:#010x}"),
        }
    }
}

/// Decrypts archive tables and file data in place.
///
/// `name` is the lower-case file name (archive name for TOC data) and `length` the
/// size used by NG key selection (archive size for TOC data, uncompressed size for binary
/// files, on-disk size for resources).
pub trait Decryptor: Send + Sync {
    fn decrypt(&self, enc: Encryption, data: &mut [u8], name: &str, length: u32) -> Result<()>;
    fn describe(&self) -> String;
}

/// Default decryptor: only accepts unencrypted data.
pub struct NoDecryptor;

impl Decryptor for NoDecryptor {
    fn decrypt(&self, enc: Encryption, _data: &mut [u8], _name: &str, _length: u32) -> Result<()> {
        match enc {
            Encryption::None | Encryption::Open => Ok(()),
            Encryption::Aes => Err(CoreError::NeedKeys("AES")),
            Encryption::Ng => Err(CoreError::NeedKeys("NG")),
            Encryption::Unknown(_) => Err(CoreError::NeedKeys("unknown scheme")),
        }
    }
    fn describe(&self) -> String {
        "no keys (unencrypted / OPEN archives only)".into()
    }
}

const NG_KEY_COUNT: usize = 101;
const NG_KEY_BYTES: usize = 272; // 17 round keys * 4 u32
const NG_TABLE_U32S: usize = 17 * 16 * 256;

/// User-supplied GTA V key material.
#[derive(Default)]
pub struct GtaKeys {
    aes_key: Option<[u8; 32]>,
    ng_keys: Option<Vec<[u32; 68]>>,
    ng_tables: Option<Vec<u32>>,
}

impl GtaKeys {
    pub fn from_bytes(aes: Option<&[u8]>, ng_keys: Option<&[u8]>, ng_tables: Option<&[u8]>) -> Result<Self> {
        let mut k = GtaKeys::default();
        if let Some(a) = aes {
            let key: [u8; 32] = a
                .get(..32)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| CoreError::Format("AES key must be 32 bytes".into()))?;
            k.aes_key = Some(key);
        }
        if let Some(n) = ng_keys {
            if n.len() < NG_KEY_COUNT * NG_KEY_BYTES {
                return Err(CoreError::Format(format!(
                    "NG key file too small ({} bytes, need {})",
                    n.len(),
                    NG_KEY_COUNT * NG_KEY_BYTES
                )));
            }
            let keys = (0..NG_KEY_COUNT)
                .map(|i| {
                    let mut out = [0u32; 68];
                    let chunk = &n[i * NG_KEY_BYTES..(i + 1) * NG_KEY_BYTES];
                    for (j, w) in out.iter_mut().enumerate() {
                        *w = u32::from_le_bytes(chunk[j * 4..j * 4 + 4].try_into().unwrap());
                    }
                    out
                })
                .collect();
            k.ng_keys = Some(keys);
        }
        if let Some(t) = ng_tables {
            if t.len() < NG_TABLE_U32S * 4 {
                return Err(CoreError::Format(format!(
                    "NG decrypt table file too small ({} bytes, need {})",
                    t.len(),
                    NG_TABLE_U32S * 4
                )));
            }
            k.ng_tables = Some(
                t[..NG_TABLE_U32S * 4]
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                    .collect(),
            );
        }
        Ok(k)
    }

    /// Load whichever of the standard key files exist in `dir`.
    pub fn load_dir(dir: &Path) -> Result<Self> {
        let read = |n: &str| std::fs::read(dir.join(n)).ok();
        let aes = read("gtav_aes_key.dat");
        let ng = read("gtav_ng_key.dat");
        let tables = read("gtav_ng_decrypt_tables.dat");
        if aes.is_none() && ng.is_none() {
            return Err(CoreError::Format(format!(
                "no key files found in {} (expected gtav_aes_key.dat and/or gtav_ng_key.dat + gtav_ng_decrypt_tables.dat)",
                dir.display()
            )));
        }
        Self::from_bytes(aes.as_deref(), ng.as_deref(), tables.as_deref())
    }

    pub fn has_aes(&self) -> bool {
        self.aes_key.is_some()
    }
    pub fn has_ng(&self) -> bool {
        self.ng_keys.is_some() && self.ng_tables.is_some()
    }

    fn decrypt_ng(&self, data: &mut [u8], name: &str, length: u32) -> Result<()> {
        let (keys, tables) = match (&self.ng_keys, &self.ng_tables) {
            (Some(k), Some(t)) => (k, t),
            _ => return Err(CoreError::NeedKeys("NG")),
        };
        let idx = (joaat(name).wrapping_add(length).wrapping_add(101 - 40) % 0x65) as usize;
        let key = &keys[idx];
        for block in data.chunks_exact_mut(16) {
            ng_decrypt_block(block, key, tables);
        }
        Ok(())
    }
}

fn ng_round(data: &[u8; 16], key: &[u32], tables: &[u32], round: usize, b_layout: bool) -> [u8; 16] {
    let t = |ti: usize, byte: u8| tables[round * 4096 + ti * 256 + byte as usize];
    let (x1, x2, x3, x4) = if !b_layout {
        (
            t(0, data[0]) ^ t(1, data[1]) ^ t(2, data[2]) ^ t(3, data[3]) ^ key[0],
            t(4, data[4]) ^ t(5, data[5]) ^ t(6, data[6]) ^ t(7, data[7]) ^ key[1],
            t(8, data[8]) ^ t(9, data[9]) ^ t(10, data[10]) ^ t(11, data[11]) ^ key[2],
            t(12, data[12]) ^ t(13, data[13]) ^ t(14, data[14]) ^ t(15, data[15]) ^ key[3],
        )
    } else {
        (
            t(0, data[0]) ^ t(7, data[7]) ^ t(10, data[10]) ^ t(13, data[13]) ^ key[0],
            t(1, data[1]) ^ t(4, data[4]) ^ t(11, data[11]) ^ t(14, data[14]) ^ key[1],
            t(2, data[2]) ^ t(5, data[5]) ^ t(8, data[8]) ^ t(15, data[15]) ^ key[2],
            t(3, data[3]) ^ t(6, data[6]) ^ t(9, data[9]) ^ t(12, data[12]) ^ key[3],
        )
    };
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&x1.to_le_bytes());
    out[4..8].copy_from_slice(&x2.to_le_bytes());
    out[8..12].copy_from_slice(&x3.to_le_bytes());
    out[12..16].copy_from_slice(&x4.to_le_bytes());
    out
}

fn ng_decrypt_block(block: &mut [u8], key: &[u32; 68], tables: &[u32]) {
    let mut buf: [u8; 16] = block.try_into().unwrap();
    for round in 0..17 {
        let sub = &key[round * 4..round * 4 + 4];
        let b_layout = (2..=15).contains(&round);
        buf = ng_round(&buf, sub, tables, round, b_layout);
    }
    block.copy_from_slice(&buf);
}

/// AES-256-ECB decrypt of all whole 16-byte blocks (trailing bytes are left untouched).
pub fn aes_decrypt_in_place(key: &[u8; 32], data: &mut [u8]) {
    let n = data.len() & !15;
    if n == 0 {
        return;
    }
    let dec = ecb::Decryptor::<aes::Aes256>::new(key.into());
    // NoPadding on a block-multiple slice cannot fail.
    let _ = dec.decrypt_padded_mut::<NoPadding>(&mut data[..n]);
}

/// AES-256-ECB encrypt (used to build test fixtures).
pub fn aes_encrypt_in_place(key: &[u8; 32], data: &mut [u8]) {
    let n = data.len() & !15;
    if n == 0 {
        return;
    }
    let enc = ecb::Encryptor::<aes::Aes256>::new(key.into());
    let _ = enc.encrypt_padded_mut::<NoPadding>(&mut data[..n], n);
}

impl Decryptor for GtaKeys {
    fn decrypt(&self, enc: Encryption, data: &mut [u8], name: &str, length: u32) -> Result<()> {
        match enc {
            Encryption::None | Encryption::Open => Ok(()),
            Encryption::Aes => {
                let key = self.aes_key.as_ref().ok_or(CoreError::NeedKeys("AES"))?;
                aes_decrypt_in_place(key, data);
                Ok(())
            }
            Encryption::Ng => self.decrypt_ng(data, &name.to_ascii_lowercase(), length),
            Encryption::Unknown(_) => Err(CoreError::NeedKeys("unknown scheme")),
        }
    }
    fn describe(&self) -> String {
        format!(
            "GTA V keys (AES: {}, NG: {})",
            if self.has_aes() { "yes" } else { "no" },
            if self.has_ng() { "yes" } else { "no" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_roundtrip_leaves_tail() {
        let key = [7u8; 32];
        let orig: Vec<u8> = (0..40u8).collect();
        let mut d = orig.clone();
        aes_encrypt_in_place(&key, &mut d);
        assert_ne!(&d[..32], &orig[..32]);
        assert_eq!(&d[32..], &orig[32..]);
        aes_decrypt_in_place(&key, &mut d);
        assert_eq!(d, orig);
    }

    #[test]
    fn no_decryptor_rejects_encrypted() {
        let mut d = [0u8; 16];
        assert!(NoDecryptor.decrypt(Encryption::Open, &mut d, "x", 0).is_ok());
        assert!(matches!(
            NoDecryptor.decrypt(Encryption::Aes, &mut d, "x", 0),
            Err(CoreError::NeedKeys(_))
        ));
    }
}
