//! zlib packet compression (after Set Compression), via the pure-Rust miniz_oxide.

use miniz_oxide::inflate::{TINFLStatus, decompress_slice_iter_to_slice};

/// zlib level for outgoing packets: cheap on CPU, still most of the size win.
const LEVEL: u8 = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum CompressionError {
    /// The declared uncompressed size is not what the data inflates to.
    WrongLength,
    Corrupt(TINFLStatus),
}

impl std::fmt::Display for CompressionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompressionError::WrongLength => {
                f.write_str("compressed packet has the wrong declared size")
            }
            CompressionError::Corrupt(s) => write!(f, "corrupt compressed packet ({s:?})"),
        }
    }
}

impl std::error::Error for CompressionError {}

pub fn compress(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, LEVEL)
}

/// Inflates `data` into `out`, which is resized to exactly `len` bytes and reused
/// across packets. Data that inflates to more or fewer bytes than `len` is rejected,
/// so a client cannot make us allocate more than it declared (and the caller caps that).
pub fn decompress_into(data: &[u8], len: usize, out: &mut Vec<u8>) -> Result<(), CompressionError> {
    out.clear();
    out.resize(len, 0);
    match decompress_slice_iter_to_slice(out, std::iter::once(data), true, false) {
        Ok(n) if n == len => Ok(()),
        Ok(_) | Err(TINFLStatus::HasMoreOutput) => Err(CompressionError::WrongLength),
        Err(e) => Err(CompressionError::Corrupt(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let data: Vec<u8> = (0..2000u32).map(|i| (i % 7) as u8).collect();
        let packed = compress(&data);
        assert!(packed.len() < data.len() / 4);
        let mut out = Vec::new();
        decompress_into(&packed, data.len(), &mut out).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn rejects_lies_and_garbage() {
        let data = vec![1u8; 500];
        let packed = compress(&data);
        let mut out = Vec::new();
        assert_eq!(
            decompress_into(&packed, 499, &mut out),
            Err(CompressionError::WrongLength)
        );
        assert_eq!(
            decompress_into(&packed, 501, &mut out),
            Err(CompressionError::WrongLength)
        );
        assert!(decompress_into(&[0xde, 0xad, 0xbe, 0xef], 10, &mut out).is_err());
        assert!(decompress_into(&packed[..packed.len() / 2], 500, &mut out).is_err());
        assert!(decompress_into(&[], 1, &mut out).is_err());
    }
}
