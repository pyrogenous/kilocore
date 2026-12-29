//! Length-prefixed frame reading (uncompressed, unencrypted: pre-login states).

use super::varint::{self, VarIntError};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt};

/// Reads whole frames from a stream into one reusable buffer.
pub struct FrameReader {
    buf: Vec<u8>,
    max_len: usize,
}

impl FrameReader {
    pub fn new(max_len: usize) -> Self {
        Self {
            buf: Vec::with_capacity(256),
            max_len,
        }
    }

    /// Reads the VarInt length prefix, given its first byte has already been read.
    async fn read_len<R: AsyncRead + Unpin>(&self, r: &mut R, first: u8) -> io::Result<usize> {
        let mut raw = [0u8; varint::MAX_VARINT_LEN];
        raw[0] = first;
        let mut n = 1;
        loop {
            match varint::decode(&raw[..n]) {
                Ok((len, _)) => {
                    if len < 0 || len as usize > self.max_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("frame length {len} out of range (max {})", self.max_len),
                        ));
                    }
                    return Ok(len as usize);
                }
                Err(VarIntError::Incomplete) => {
                    raw[n] = r.read_u8().await?;
                    n += 1;
                }
                Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e)),
            }
        }
    }

    /// Reads one frame whose first length byte is `first`. Returns the frame body
    /// (packet id + payload), borrowed from the internal buffer.
    pub async fn read_with_first<R: AsyncRead + Unpin>(
        &mut self,
        r: &mut R,
        first: u8,
    ) -> io::Result<&[u8]> {
        let len = self.read_len(r, first).await?;
        self.buf.clear();
        self.buf.resize(len, 0);
        r.read_exact(&mut self.buf).await?;
        Ok(&self.buf)
    }

    /// Reads one frame. Returns `Ok(None)` on a clean EOF before any byte.
    pub async fn read<R: AsyncRead + Unpin>(&mut self, r: &mut R) -> io::Result<Option<&[u8]>> {
        let mut first = [0u8; 1];
        if r.read(&mut first).await? == 0 {
            return Ok(None);
        }
        self.read_with_first(r, first[0]).await.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_frames_and_rejects_oversized() {
        // two frames: [len=2][0x00 0x01] [len=1][0x02]
        let data: &[u8] = &[0x02, 0x00, 0x01, 0x01, 0x02];
        let mut r = data;
        let mut fr = FrameReader::new(16);
        assert_eq!(fr.read(&mut r).await.unwrap().unwrap(), &[0x00, 0x01]);
        assert_eq!(fr.read(&mut r).await.unwrap().unwrap(), &[0x02]);
        assert!(fr.read(&mut r).await.unwrap().is_none());

        let big: &[u8] = &[0x20, 0x00];
        let mut r = big;
        assert!(fr.read(&mut r).await.is_err());
    }
}
