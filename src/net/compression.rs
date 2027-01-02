//! zlib packet compression (after Set Compression), via the pure-Rust miniz_oxide.

use miniz_oxide::inflate::{TINFLStatus, decompress_slice_iter_to_slice};

/// zlib level for outgoing packets. Nearly all of them are chunks, which are compressed
/// once for everyone; higher levels take much longer and save less than 1%.
const LEVEL: u8 = 6;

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

/// A packet made of a small head that changes on every send (such as chunk
/// coordinates) and a large tail that never does. The tail is deflated once, at
/// level 9, and shared: each send writes the head as a stored deflate block, copies
/// the deflated tail and combines the two Adler-32 checksums. Sending a chunk then
/// costs a memcpy of its compressed form instead of compressing it again.
pub struct Prebuilt {
    tail: Box<[u8]>,
    deflated: Box<[u8]>,
    adler: u32,
}

impl Prebuilt {
    pub fn new(tail: Vec<u8>) -> Self {
        let deflated = miniz_oxide::deflate::compress_to_vec(&tail, 9).into_boxed_slice();
        Self {
            adler: adler32(&tail),
            deflated,
            tail: tail.into_boxed_slice(),
        }
    }

    pub fn tail(&self) -> &[u8] {
        &self.tail
    }

    /// Bytes [`Self::write_zlib`] writes for a head of `head_len` bytes.
    pub fn zlib_len(&self, head_len: usize) -> usize {
        2 + 5 + head_len + self.deflated.len() + 4
    }

    /// Writes the zlib stream of `head ++ tail`. `head` is at most 65535 bytes.
    pub fn write_zlib(&self, head: &[u8], out: &mut Vec<u8>) {
        debug_assert!(head.len() <= u16::MAX as usize);
        out.extend_from_slice(&[0x78, 0x9c]);
        // Stored block, not final: header bits 000 padded to a byte, then LEN, NLEN.
        let len = head.len() as u16;
        out.push(0);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(head);
        out.extend_from_slice(&self.deflated);
        let adler = adler32_combine(adler32(head), self.adler, self.tail.len() as u64);
        out.extend_from_slice(&adler.to_be_bytes());
    }
}

const ADLER_BASE: u64 = 65521;

pub fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u64, 0u64);
    // 5552 bytes is the most that can be summed before the u32-sized sums could
    // overflow in zlib's reference; with u64 a larger block is still safe.
    for block in data.chunks(5552) {
        for &x in block {
            a += x as u64;
            b += a;
        }
        a %= ADLER_BASE;
        b %= ADLER_BASE;
    }
    ((b << 16) | a) as u32
}

/// The Adler-32 of `A ++ B` from the checksums of `A` and of `B` (`len_b` bytes).
pub fn adler32_combine(adler_a: u32, adler_b: u32, len_b: u64) -> u32 {
    let rem = len_b % ADLER_BASE;
    let a1 = (adler_a & 0xffff) as u64;
    let b1 = (adler_a >> 16) as u64;
    let a2 = (adler_b & 0xffff) as u64;
    let b2 = (adler_b >> 16) as u64;
    let a = (a1 + a2 + ADLER_BASE - 1) % ADLER_BASE;
    let b = (rem * a1 % ADLER_BASE + b1 + b2 + ADLER_BASE - rem) % ADLER_BASE;
    ((b << 16) | a) as u32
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
    fn adler_matches_zlib() {
        // zlib's own trailer is the reference.
        for data in [&b""[..], b"a", b"Wikipedia", &[0xffu8; 100_000][..]] {
            let z = miniz_oxide::deflate::compress_to_vec_zlib(data, 1);
            let want = u32::from_be_bytes(z[z.len() - 4..].try_into().unwrap());
            assert_eq!(adler32(data), want);
        }
        let (a, b) = (b"hello, ".as_slice(), [7u8; 70_000]);
        let whole: Vec<u8> = a.iter().chain(b.iter()).copied().collect();
        assert_eq!(
            adler32_combine(adler32(a), adler32(&b), b.len() as u64),
            adler32(&whole)
        );
    }

    #[test]
    fn prebuilt_inflates_to_head_and_tail() {
        let tail: Vec<u8> = (0..50_000u32).map(|i| (i / 300) as u8).collect();
        let p = Prebuilt::new(tail.clone());
        for head in [&[][..], &[1, 2, 3, 4, 5, 6, 7, 8, 9][..]] {
            let mut z = Vec::new();
            p.write_zlib(head, &mut z);
            assert_eq!(z.len(), p.zlib_len(head.len()));
            assert!(z.len() < 2000, "tail is compressed ({} bytes)", z.len());
            let mut out = Vec::new();
            decompress_into(&z, head.len() + tail.len(), &mut out).unwrap();
            assert_eq!(&out[..head.len()], head);
            assert_eq!(&out[head.len()..], &tail[..]);
            // The checksum is verified by the zlib reader used by clients too.
            let got = miniz_oxide::inflate::decompress_to_vec_zlib(&z).unwrap();
            assert_eq!(got, out);
        }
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
