//! Random-access byte sources so large archives are read on demand instead of loaded whole.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::error::{CoreError, Result};

/// A thread-safe random-access data source.
pub trait ReadAt: Send + Sync {
    fn len(&self) -> u64;
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<()>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn read_vec(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let end = offset.checked_add(len as u64);
        if end.is_none_or(|e| e > self.len()) {
            return Err(CoreError::OutOfBounds { offset, len, size: self.len() });
        }
        let mut v = vec![0u8; len];
        self.read_exact_at(offset, &mut v)?;
        Ok(v)
    }
}

pub type Source = Arc<dyn ReadAt>;

/// File-backed source (seek + read under a mutex; portable across platforms).
pub struct FileSource {
    file: Mutex<File>,
    len: u64,
}

impl FileSource {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file: Mutex::new(file), len })
    }
}

impl ReadAt for FileSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if offset.saturating_add(buf.len() as u64) > self.len {
            return Err(CoreError::OutOfBounds { offset, len: buf.len(), size: self.len });
        }
        let mut f = self.file.lock().map_err(|_| CoreError::Format("file lock poisoned".into()))?;
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(buf)?;
        Ok(())
    }
}

/// In-memory source.
pub struct MemSource(pub Vec<u8>);

impl ReadAt for MemSource {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let start = usize::try_from(offset).map_err(|_| CoreError::OutOfBounds {
            offset,
            len: buf.len(),
            size: self.len(),
        })?;
        let src = start
            .checked_add(buf.len())
            .and_then(|end| self.0.get(start..end))
            .ok_or(CoreError::OutOfBounds { offset, len: buf.len(), size: self.len() })?;
        buf.copy_from_slice(src);
        Ok(())
    }
}

/// A window into another source (used for uncompressed nested `.rpf` archives: zero copy).
pub struct SubSource {
    parent: Source,
    offset: u64,
    len: u64,
}

impl SubSource {
    pub fn new(parent: Source, offset: u64, len: u64) -> Result<Self> {
        if offset.saturating_add(len) > parent.len() {
            return Err(CoreError::OutOfBounds { offset, len: len as usize, size: parent.len() });
        }
        Ok(Self { parent, offset, len })
    }
}

impl ReadAt for SubSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if offset.saturating_add(buf.len() as u64) > self.len {
            return Err(CoreError::OutOfBounds { offset, len: buf.len(), size: self.len });
        }
        self.parent.read_exact_at(self.offset + offset, buf)
    }
}
