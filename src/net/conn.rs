//! A connection past the handshake: framing with optional zlib compression and
//! AES/CFB8 encryption, over reusable buffers (no allocation per packet once the
//! buffers have grown to the connection's largest packet).

use super::compression::{self, Prebuilt, decompress_into};
use super::crypto::Cfb8;
use super::varint::{self, VarIntError};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Largest frame accepted from a client during login and configuration. Vanilla
/// clients send a few hundred bytes; modded ones may register many plugin channels.
pub const MAX_FRAME: usize = 64 * 1024;
/// Largest uncompressed packet accepted from a client.
pub const MAX_PACKET: usize = 256 * 1024;
const READ_CHUNK: usize = 1024;
/// Capacity the send buffer keeps between flushes.
const KEEP_WBUF: usize = 8 * 1024;

fn invalid(msg: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// Appends the packet to `out` as it goes on the wire before encryption: length
/// prefix and, with a compression threshold, the compressed format.
pub fn frame(body: &[u8], compression: Option<usize>, out: &mut Vec<u8>) {
    match compression {
        None => {
            varint::encode(body.len() as i32, out);
            out.extend_from_slice(body);
        }
        Some(t) if body.len() >= t => {
            let packed = compression::compress(body);
            let data_len = body.len() as i32;
            varint::encode((varint::encoded_len(data_len) + packed.len()) as i32, out);
            varint::encode(data_len, out);
            out.extend_from_slice(&packed);
        }
        Some(_) => {
            varint::encode(body.len() as i32 + 1, out);
            out.push(0); // Data Length 0: not compressed
            out.extend_from_slice(body);
        }
    }
}

pub struct Conn {
    stream: TcpStream,
    /// Bytes received (already decrypted); `pos..` is not consumed yet.
    rbuf: Vec<u8>,
    pos: usize,
    /// Inflated packet of the last `read_packet`, when it was compressed.
    inflated: Vec<u8>,
    /// Outgoing bytes, already framed and encrypted.
    wbuf: Vec<u8>,
    /// Bytes of `wbuf` already written to the socket.
    written: usize,
    decrypt: Option<Cfb8>,
    encrypt: Option<Cfb8>,
    /// Set Compression threshold, once sent.
    compression: Option<usize>,
}

impl Conn {
    /// Takes over a stream from the handshake reader, keeping any bytes it buffered.
    pub fn new(reader: BufReader<TcpStream>) -> Self {
        let rbuf = reader.buffer().to_vec();
        Self {
            stream: reader.into_inner(),
            rbuf,
            pos: 0,
            inflated: Vec::new(),
            wbuf: Vec::with_capacity(512),
            written: 0,
            decrypt: None,
            encrypt: None,
            compression: None,
        }
    }

    #[cfg(test)]
    pub fn from_stream(stream: TcpStream) -> Self {
        Self::new(BufReader::new(stream))
    }

    /// Reads more bytes, decrypting them as they arrive. Returns 0 on EOF.
    async fn fill(&mut self) -> io::Result<usize> {
        if self.pos > 0 {
            self.rbuf.drain(..self.pos);
            self.pos = 0;
        }
        self.rbuf.reserve(READ_CHUNK);
        let start = self.rbuf.len();
        let n = self.stream.read_buf(&mut self.rbuf).await?;
        if let Some(c) = &mut self.decrypt {
            c.decrypt(&mut self.rbuf[start..]);
        }
        Ok(n)
    }

    /// Reads one packet (`[VarInt id][fields]`), inflated if needed. `Ok(None)` on a
    /// clean EOF between packets. The slice is valid until the next read.
    pub async fn read_packet(&mut self) -> io::Result<Option<&[u8]>> {
        let (start, end) = loop {
            let avail = &self.rbuf[self.pos..];
            match varint::decode(avail) {
                Ok((len, n)) => {
                    if len <= 0 || len as usize > MAX_FRAME {
                        return Err(invalid(format!("frame length {len} out of range")));
                    }
                    let len = len as usize;
                    if avail.len() >= n + len {
                        let start = self.pos + n;
                        break (start, start + len);
                    }
                }
                Err(VarIntError::Incomplete) => {}
                Err(e) => return Err(invalid(e)),
            }
            if self.fill().await? == 0 {
                return if self.pos == self.rbuf.len() {
                    Ok(None)
                } else {
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
            }
        };
        self.pos = end;

        let Some(threshold) = self.compression else {
            return Ok(Some(&self.rbuf[start..end]));
        };
        let frame = &self.rbuf[start..end];
        let (data_len, n) = varint::decode(frame).map_err(invalid)?;
        let body = &frame[n..];
        if data_len == 0 {
            if body.is_empty() {
                return Err(invalid("empty packet"));
            }
            return Ok(Some(&self.rbuf[start + n..end]));
        }
        if data_len < 0 || (data_len as usize) < threshold || data_len as usize > MAX_PACKET {
            return Err(invalid(format!(
                "bad compressed packet size {data_len} (threshold {threshold}, max {MAX_PACKET})"
            )));
        }
        decompress_into(body, data_len as usize, &mut self.inflated).map_err(invalid)?;
        Ok(Some(&self.inflated))
    }

    /// Frames (and compresses, encrypts) a packet into the send buffer.
    pub fn queue(&mut self, body: &[u8]) {
        let start = self.wbuf.len();
        frame(body, self.compression, &mut self.wbuf);
        if let Some(c) = &mut self.encrypt {
            c.encrypt(&mut self.wbuf[start..]);
        }
    }

    /// Queues packets that [`frame`] already framed with this connection's threshold.
    pub fn queue_framed(&mut self, framed: &[u8]) {
        let start = self.wbuf.len();
        self.wbuf.extend_from_slice(framed);
        if let Some(c) = &mut self.encrypt {
            c.encrypt(&mut self.wbuf[start..]);
        }
    }

    /// Queues the packet `head ++ p.tail()` without compressing the tail again (see
    /// [`Prebuilt`]). Used for chunks: same bytes on the wire as [`Self::queue`].
    pub fn queue_prebuilt(&mut self, head: &[u8], p: &Prebuilt) {
        let start = self.wbuf.len();
        let len = head.len() + p.tail().len();
        match self.compression {
            Some(t) if len >= t => {
                let data_len = len as i32;
                let frame = varint::encoded_len(data_len) + p.zlib_len(head.len());
                varint::encode(frame as i32, &mut self.wbuf);
                varint::encode(data_len, &mut self.wbuf);
                p.write_zlib(head, &mut self.wbuf);
            }
            Some(_) => {
                varint::encode(len as i32 + 1, &mut self.wbuf);
                self.wbuf.push(0);
                self.wbuf.extend_from_slice(head);
                self.wbuf.extend_from_slice(p.tail());
            }
            None => {
                varint::encode(len as i32, &mut self.wbuf);
                self.wbuf.extend_from_slice(head);
                self.wbuf.extend_from_slice(p.tail());
            }
        }
        if let Some(c) = &mut self.encrypt {
            c.encrypt(&mut self.wbuf[start..]);
        }
    }

    /// Bytes queued but not yet flushed.
    pub fn pending(&self) -> usize {
        self.wbuf.len() - self.written
    }

    /// Writes what is queued. Can be cancelled: the next flush goes on from there.
    pub async fn flush(&mut self) -> io::Result<()> {
        while self.written < self.wbuf.len() {
            let n = self.stream.write(&self.wbuf[self.written..]).await?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            self.written += n;
        }
        self.wbuf.clear();
        self.written = 0;
        // Joining needs a large buffer once; do not keep it for the whole session.
        self.wbuf.shrink_to(KEEP_WBUF);
        Ok(())
    }

    pub async fn send(&mut self, body: &[u8]) -> io::Result<()> {
        self.queue(body);
        self.flush().await
    }

    /// Turns on encryption both ways. Bytes received but not yet read were sent
    /// after the Encryption Response, so they are encrypted too.
    pub fn enable_encryption(&mut self, secret: &[u8; 16]) {
        debug_assert!(self.wbuf.is_empty(), "flush before enabling encryption");
        let mut dec = Cfb8::new(secret);
        dec.decrypt(&mut self.rbuf[self.pos..]);
        self.decrypt = Some(dec);
        self.encrypt = Some(Cfb8::new(secret));
    }

    /// Call right after queueing Set Compression: later packets use the new format.
    pub fn enable_compression(&mut self, threshold: usize) {
        self.compression = Some(threshold);
    }

    /// Sends what is queued, closes our side and waits briefly for the client to
    /// close. Closing with unread data would make the OS send a reset, which can
    /// discard the disconnect message before the client reads it.
    pub async fn close(mut self) -> io::Result<()> {
        self.flush().await?;
        self.stream.shutdown().await?;
        let mut sink = [0u8; 256];
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while matches!(self.stream.read(&mut sink).await, Ok(n) if n > 0) {}
        })
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn pair() -> (Conn, Conn) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let (a, b) = tokio::join!(TcpStream::connect(addr), l.accept());
        (
            Conn::from_stream(a.unwrap()),
            Conn::from_stream(b.unwrap().0),
        )
    }

    #[tokio::test]
    async fn plain_compressed_and_encrypted_roundtrip() {
        let (mut a, mut b) = pair().await;
        let big: Vec<u8> = (0..5000u32).map(|i| (i % 13) as u8).collect();

        a.send(&[0x00, 1, 2, 3]).await.unwrap();
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &[0x00, 1, 2, 3]);

        a.enable_compression(256);
        b.enable_compression(256);
        a.queue(&[0x01, 9]);
        a.queue(&big);
        a.flush().await.unwrap();
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &[0x01, 9]);
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &big[..]);

        // A plain packet followed at once by encrypted ones: the reader pulls them all
        // into its buffer with the plain one, and must decrypt the rest when enabled.
        let secret = [3u8; 16];
        a.send(&[0x05]).await.unwrap();
        a.enable_encryption(&secret);
        a.queue(&[0x02, 42]);
        a.queue(&big);
        a.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &[0x05]);
        assert!(b.rbuf.len() > b.pos, "encrypted bytes already buffered");
        b.enable_encryption(&secret);
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &[0x02, 42]);
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &big[..]);

        drop(a);
        assert!(b.read_packet().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn prebuilt_packets_read_like_normal_ones() {
        let tail: Vec<u8> = (0..20_000u32).map(|i| (i / 100) as u8).collect();
        let p = Prebuilt::new(tail.clone());
        let head = [0x2e, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xfe];
        let mut want = head.to_vec();
        want.extend_from_slice(&tail);

        let (mut a, mut b) = pair().await;
        a.queue_prebuilt(&head, &p);
        a.flush().await.unwrap();
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &want[..]);

        a.enable_compression(256);
        b.enable_compression(256);
        a.enable_encryption(&[9; 16]);
        b.enable_encryption(&[9; 16]);
        a.queue_prebuilt(&head, &p);
        let small = Prebuilt::new(vec![1, 2, 3]);
        a.queue_prebuilt(&[0x07], &small);
        a.flush().await.unwrap();
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &want[..]);
        assert_eq!(b.read_packet().await.unwrap().unwrap(), &[0x07, 1, 2, 3]);
    }

    #[tokio::test]
    async fn rejects_malformed_frames() {
        for bad in [
            &[0x00][..],                           // zero length
            &[0xff, 0xff, 0xff, 0xff, 0x0f],       // negative length
            &[0xff, 0xff, 0xff, 0xff, 0xff, 0x01], // VarInt too long
            &[0x80, 0x80, 0x40],                   // over MAX_FRAME
            &[0x05, 0x00],                         // truncated, then EOF
        ] {
            let (mut a, mut b) = pair().await;
            a.stream.write_all(bad).await.unwrap();
            drop(a);
            assert!(b.read_packet().await.is_err(), "{bad:?}");
        }

        // Compressed format: declared size below the threshold, and garbage data.
        for bad in [
            &[0x03, 0x0a, 0x78, 0x9c][..],
            &[0x04, 0x80, 0x02, 0xde, 0xad],
        ] {
            let (mut a, mut b) = pair().await;
            b.enable_compression(256);
            a.stream.write_all(bad).await.unwrap();
            drop(a);
            assert!(b.read_packet().await.is_err(), "{bad:?}");
        }
    }
}
