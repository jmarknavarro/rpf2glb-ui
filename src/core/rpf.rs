//! RPF7 archive parser with recursive nested `.rpf` traversal.
//!
//! Layout (little endian):
//! ```text
//! 0x00 u32 magic 'RPF7' (0x52504637)
//! 0x04 u32 entry count
//! 0x08 u32 names length
//! 0x0C u32 encryption (0 / OPEN / AES / NG)
//! 0x10 entries[count] (16 bytes each), then the names block
//! ```
//! File data offsets are in 512-byte blocks relative to the start of the archive.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use flate2::read::DeflateDecoder;

use super::crypto::{Decryptor, Encryption};
use super::error::{CoreError, Result};
use super::source::{FileSource, MemSource, Source, SubSource};

pub const RPF7_MAGIC: u32 = 0x5250_4637;
pub const BLOCK_SIZE: u64 = 512;
const DIR_MARKER: u32 = 0x7FFF_FF00;
const MAX_NESTING: usize = 8;
const MAX_ENTRIES: u32 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Directory {
        first: u32,
        count: u32,
    },
    Binary {
        /// Offset in 512-byte blocks.
        offset: u32,
        /// Stored (compressed) size; 0 means stored uncompressed.
        size: u32,
        uncompressed_size: u32,
        encrypted: bool,
    },
    Resource {
        offset: u32,
        size: u32,
        system_flags: u32,
        graphics_flags: u32,
    },
}

#[derive(Debug, Clone)]
pub struct RpfEntry {
    pub name: String,
    pub name_offset: u32,
    pub kind: EntryKind,
}

impl RpfEntry {
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, EntryKind::Directory { .. })
    }
}

/// A single parsed RPF7 archive (one level).
pub struct RpfArchive {
    pub name: String,
    /// Virtual path of this archive, e.g. `dlc.rpf/x64/vehicles.rpf`.
    pub path: String,
    pub source: Source,
    pub encryption: Encryption,
    pub entries: Vec<RpfEntry>,
    /// (entry index, path relative to archive root) for every file.
    pub files: Vec<(usize, String)>,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl RpfArchive {
    /// Parse the archive header, entry table and names.
    pub fn parse(name: &str, path: &str, source: Source, decryptor: &dyn Decryptor) -> Result<Self> {
        let header = source.read_vec(0, 16)?;
        let magic = u32_at(&header, 0);
        if magic != RPF7_MAGIC {
            return Err(CoreError::BadMagic { expected: RPF7_MAGIC, found: magic });
        }
        let count = u32_at(&header, 4);
        let names_len = u32_at(&header, 8);
        let encryption = Encryption::from_u32(u32_at(&header, 12));
        if count == 0 || count > MAX_ENTRIES {
            return Err(CoreError::Format(format!("implausible RPF entry count {count}")));
        }
        let entries_len = count as usize * 16;
        let mut entries_data = source.read_vec(16, entries_len)?;
        let mut names_data = source.read_vec(16 + entries_len as u64, names_len as usize)?;
        if encryption.is_encrypted() {
            let lname = name.to_ascii_lowercase();
            let size = source.len() as u32;
            decryptor.decrypt(encryption, &mut entries_data, &lname, size)?;
            decryptor.decrypt(encryption, &mut names_data, &lname, size)?;
        }

        let mut entries = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let e = &entries_data[i * 16..i * 16 + 16];
            let w0 = u32_at(e, 0);
            let w1 = u32_at(e, 4);
            let (name_offset, kind) = if w1 == DIR_MARKER {
                (w0, EntryKind::Directory { first: u32_at(e, 8), count: u32_at(e, 12) })
            } else if w1 & 0x8000_0000 == 0 {
                let buf = u64::from_le_bytes(e[0..8].try_into().unwrap());
                (
                    (buf & 0xFFFF) as u32,
                    EntryKind::Binary {
                        size: ((buf >> 16) & 0xFF_FFFF) as u32,
                        offset: ((buf >> 40) & 0xFF_FFFF) as u32,
                        uncompressed_size: u32_at(e, 8),
                        encrypted: u32_at(e, 12) == 1,
                    },
                )
            } else {
                let name_offset = u16::from_le_bytes([e[0], e[1]]) as u32;
                let mut size = e[2] as u32 | (e[3] as u32) << 8 | (e[4] as u32) << 16;
                let offset = (e[5] as u32 | (e[6] as u32) << 8 | (e[7] as u32) << 16) & 0x7F_FFFF;
                if size == 0xFF_FFFF {
                    // Real size is stored inside the RSC7 header of the resource.
                    if let Ok(h) = source.read_vec(offset as u64 * BLOCK_SIZE, 16) {
                        size = h[7] as u32 | (h[14] as u32) << 8 | (h[5] as u32) << 16 | (h[2] as u32) << 24;
                    }
                }
                (
                    name_offset,
                    EntryKind::Resource { offset, size, system_flags: u32_at(e, 8), graphics_flags: u32_at(e, 12) },
                )
            };
            let name = read_name(&names_data, name_offset as usize);
            entries.push(RpfEntry { name, name_offset, kind });
        }

        let mut archive = RpfArchive {
            name: name.to_string(),
            path: path.to_string(),
            source,
            encryption,
            entries,
            files: Vec::new(),
        };
        archive.build_paths();
        Ok(archive)
    }

    /// Walk the directory structure from the root (entry 0) and record file paths.
    fn build_paths(&mut self) {
        let mut visited = vec![false; self.entries.len()];
        let mut stack: Vec<(usize, String)> = vec![(0, String::new())];
        let mut files = Vec::new();
        while let Some((idx, prefix)) = stack.pop() {
            if idx >= self.entries.len() || visited[idx] {
                continue;
            }
            visited[idx] = true;
            match &self.entries[idx].kind {
                EntryKind::Directory { first, count } => {
                    let start = *first as usize;
                    let end = start.saturating_add(*count as usize).min(self.entries.len());
                    for child in (start..end).rev() {
                        let child_name = &self.entries[child].name;
                        let p = if prefix.is_empty() { child_name.clone() } else { format!("{prefix}/{child_name}") };
                        stack.push((child, p));
                    }
                }
                _ => files.push((idx, prefix)),
            }
        }
        files.sort_by(|a, b| a.1.cmp(&b.1));
        self.files = files;
    }

    /// Extract a file entry. Binary files are decrypted + inflated. Resources are returned
    /// as stored (16-byte RSC7 header followed by the compressed payload).
    pub fn extract(&self, entry_index: usize, decryptor: &dyn Decryptor) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(entry_index)
            .ok_or_else(|| CoreError::Format(format!("entry index {entry_index} out of range")))?;
        match entry.kind {
            EntryKind::Directory { .. } => Err(CoreError::Format(format!("{} is a directory", entry.name))),
            EntryKind::Binary { offset, size, uncompressed_size, encrypted } => {
                let stored = if size == 0 { uncompressed_size } else { size };
                let mut data = self.source.read_vec(offset as u64 * BLOCK_SIZE, stored as usize)?;
                if encrypted && self.encryption.is_encrypted() {
                    decryptor.decrypt(self.encryption, &mut data, &entry.name.to_ascii_lowercase(), uncompressed_size)?;
                }
                if size == 0 {
                    Ok(data)
                } else {
                    inflate_raw(&data, uncompressed_size as usize)
                }
            }
            EntryKind::Resource { offset, size, .. } => {
                let mut data = self.source.read_vec(offset as u64 * BLOCK_SIZE, size as usize)?;
                if self.encryption.is_encrypted() && entry.name.to_ascii_lowercase().ends_with(".ysc") && data.len() > 16 {
                    decryptor.decrypt(self.encryption, &mut data[16..], &entry.name.to_ascii_lowercase(), size)?;
                }
                Ok(data)
            }
        }
    }

    /// If the entry is stored raw (unencrypted, uncompressed binary), return its byte range.
    fn raw_range(&self, entry_index: usize) -> Option<(u64, u64)> {
        match self.entries.get(entry_index)?.kind {
            EntryKind::Binary { offset, size: 0, uncompressed_size, encrypted } if !encrypted || !self.encryption.is_encrypted() => {
                Some((offset as u64 * BLOCK_SIZE, uncompressed_size as u64))
            }
            _ => None,
        }
    }
}

fn read_name(names: &[u8], offset: usize) -> String {
    let Some(rest) = names.get(offset..) else {
        return format!("<bad name @{offset:#x}>");
    };
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    String::from_utf8_lossy(&rest[..end]).into_owned()
}

/// Inflate raw deflate data (no zlib header), falling back to zlib for odd mod tools.
pub fn inflate_raw(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected);
    match DeflateDecoder::new(data).read_to_end(&mut out) {
        Ok(_) => Ok(out),
        Err(e) => {
            let mut z = Vec::with_capacity(expected);
            if flate2::read::ZlibDecoder::new(data).read_to_end(&mut z).is_ok() {
                Ok(z)
            } else {
                Err(CoreError::Decompress(e.to_string()))
            }
        }
    }
}

/// One file visible in the merged virtual file system.
#[derive(Debug, Clone)]
pub struct FileRef {
    pub archive: usize,
    pub entry: usize,
    /// Full virtual path, e.g. `dlc.rpf/x64/levels/gta5/vehicles.rpf/adder.yft`.
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_resource: bool,
}

impl FileRef {
    pub fn extension(&self) -> String {
        self.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
    }
    pub fn stem(&self) -> String {
        self.name.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.name.clone())
    }
}

/// A root archive plus every nested archive, flattened into one file list.
pub struct RpfFileSystem {
    pub archives: Vec<RpfArchive>,
    pub files: Vec<FileRef>,
    pub warnings: Vec<String>,
    decryptor: Arc<dyn Decryptor>,
}

impl RpfFileSystem {
    pub fn open(path: &Path, decryptor: Arc<dyn Decryptor>) -> Result<Self> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "archive.rpf".into());
        let source: Source = Arc::new(FileSource::open(path)?);
        Self::open_source(&name, source, decryptor)
    }

    pub fn open_bytes(name: &str, bytes: Vec<u8>, decryptor: Arc<dyn Decryptor>) -> Result<Self> {
        Self::open_source(name, Arc::new(MemSource(bytes)), decryptor)
    }

    pub fn open_source(name: &str, source: Source, decryptor: Arc<dyn Decryptor>) -> Result<Self> {
        let root = RpfArchive::parse(name, name, source, decryptor.as_ref())?;
        let mut fs = RpfFileSystem { archives: Vec::new(), files: Vec::new(), warnings: Vec::new(), decryptor };
        fs.add_archive(root, 0);
        Ok(fs)
    }

    pub fn decryptor(&self) -> &dyn Decryptor {
        self.decryptor.as_ref()
    }

    fn add_archive(&mut self, archive: RpfArchive, depth: usize) {
        let ai = self.archives.len();
        let base = archive.path.clone();
        let mut nested = Vec::new();
        for (ei, rel) in &archive.files {
            let e = &archive.entries[*ei];
            let (size, is_resource) = match e.kind {
                EntryKind::Binary { uncompressed_size, .. } => (uncompressed_size as u64, false),
                EntryKind::Resource { size, .. } => (size as u64, true),
                EntryKind::Directory { .. } => continue,
            };
            let path = format!("{base}/{rel}");
            if !is_resource && e.name.to_ascii_lowercase().ends_with(".rpf") {
                nested.push((*ei, path.clone(), e.name.clone()));
            }
            self.files.push(FileRef { archive: ai, entry: *ei, path, name: e.name.clone(), size, is_resource });
        }
        self.archives.push(archive);

        if depth >= MAX_NESTING {
            if !nested.is_empty() {
                self.warnings.push(format!("{base}: nesting limit reached, skipping {} nested archive(s)", nested.len()));
            }
            return;
        }
        for (ei, path, name) in nested {
            match self.open_nested(ai, ei, &path, &name) {
                Ok(child) => self.add_archive(child, depth + 1),
                Err(e) => self.warnings.push(format!("{path}: could not open nested archive: {e}")),
            }
        }
    }

    fn open_nested(&self, ai: usize, ei: usize, path: &str, name: &str) -> Result<RpfArchive> {
        let parent = &self.archives[ai];
        let source: Source = match parent.raw_range(ei) {
            Some((off, len)) => Arc::new(SubSource::new(parent.source.clone(), off, len)?),
            None => Arc::new(MemSource(parent.extract(ei, self.decryptor.as_ref())?)),
        };
        RpfArchive::parse(name, path, source, self.decryptor.as_ref())
    }

    /// Extract a file by index into [`Self::files`].
    pub fn extract(&self, file: usize) -> Result<Vec<u8>> {
        let f = self.files.get(file).ok_or_else(|| CoreError::Format(format!("file index {file} out of range")))?;
        self.archives[f.archive].extract(f.entry, self.decryptor.as_ref())
    }

    /// Resource page flags `(system, graphics)` for a resource file.
    pub fn resource_flags(&self, file: usize) -> Option<(u32, u32)> {
        let f = self.files.get(file)?;
        match self.archives[f.archive].entries[f.entry].kind {
            EntryKind::Resource { system_flags, graphics_flags, .. } => Some((system_flags, graphics_flags)),
            _ => None,
        }
    }

    pub fn find_by_name(&self, name: &str) -> Option<usize> {
        self.files.iter().position(|f| f.name.eq_ignore_ascii_case(name))
    }
}
