use thiserror::Error;

/// Errors produced by the core parsers. Parsers never panic on malformed input;
/// every out-of-range read is reported through one of these variants.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("bad magic: expected {expected:#010x}, found {found:#010x}")]
    BadMagic { expected: u32, found: u32 },

    #[error("pointer {ptr:#x} (+{len} bytes) is outside the resource segment")]
    BadPointer { ptr: u64, len: usize },

    #[error("null pointer while reading {0}")]
    NullPointer(&'static str),

    #[error("read of {len} bytes at offset {offset:#x} exceeds data length {size:#x}")]
    OutOfBounds { offset: u64, len: usize, size: u64 },

    #[error("decompression failed: {0}")]
    Decompress(String),

    #[error("archive is encrypted ({0}); load GTA V keys first")]
    NeedKeys(&'static str),

    #[error("invalid data: {0}")]
    Format(String),

    #[error("unsupported: {0}")]
    Unsupported(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
