//! Minimal server-list-ping client: handshake, status, ping/pong. It works against
//! any Java Edition server, so vanilla or Paper can be measured the same way.

use std::io::{Error, ErrorKind, Result};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_FRAME: usize = 2 << 20;

#[derive(Debug, Clone)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub protocol: i32,
    /// Close with a normal FIN like a real client. Otherwise RST, so that neither side
    /// keeps the connection in TIME_WAIT: 100k connections would fill the TCP table
    /// and the benchmark would measure that instead of the server.
    pub graceful: bool,
}

/// Durations in ms.
#[derive(Debug, Clone)]
pub struct Ping {
    pub status: String,
    pub total: f64,
    pub connect: f64,
    pub status_ms: f64,
    pub rtt: f64,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

pub fn bad(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, what.into())
}

pub fn varint(v: i32, out: &mut Vec<u8>) {
    let mut v = v as u32;
    while v > 0x7f {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Value and length; `None` while incomplete.
pub fn read_varint(buf: &[u8]) -> Result<Option<(i32, usize)>> {
    let mut v = 0u32;
    for (i, &b) in buf.iter().take(5).enumerate() {
        v |= ((b & 0x7f) as u32) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(Some((v as i32, i + 1)));
        }
    }
    if buf.len() >= 5 {
        return Err(bad("VarInt too long"));
    }
    Ok(None)
}

pub fn frame(body: &[u8], out: &mut Vec<u8>) {
    varint(body.len() as i32, out);
    out.extend_from_slice(body);
}

pub struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    payload: i64,
}

impl Client {
    pub async fn connect(t: &Target) -> Result<Self> {
        let stream = TcpStream::connect((t.host.as_str(), t.port)).await?;
        stream.set_nodelay(true)?;
        if !t.graceful {
            stream.set_zero_linger()?;
        }
        Ok(Self {
            stream,
            buf: Vec::with_capacity(4096),
            payload: 0,
        })
    }

    /// Handshake and status request; returns the status JSON.
    pub async fn status(&mut self, t: &Target) -> Result<String> {
        let mut body = vec![0];
        varint(t.protocol, &mut body);
        varint(t.host.len() as i32, &mut body);
        body.extend_from_slice(t.host.as_bytes());
        body.extend_from_slice(&t.port.to_be_bytes());
        varint(1, &mut body);
        let mut out = Vec::with_capacity(64);
        frame(&body, &mut out);
        frame(&[0], &mut out);
        self.stream.write_all(&out).await?;
        let reply = self.read_frame(0).await?;
        let (len, at) = read_varint(&reply)?.ok_or_else(|| bad("empty status"))?;
        if len as usize != reply.len() - at {
            return Err(bad("status length does not match the packet"));
        }
        String::from_utf8(reply[at..].to_vec()).map_err(|_| bad("status is not UTF-8"))
    }

    /// One ping/pong round trip.
    pub async fn ping(&mut self) -> Result<()> {
        self.payload += 1;
        let mut out = [9, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        out[2..].copy_from_slice(&self.payload.to_be_bytes());
        self.stream.write_all(&out).await?;
        if self.read_frame(1).await? != out[2..] {
            return Err(bad("bad pong"));
        }
        Ok(())
    }

    /// The body of the next packet, which must have this id.
    async fn read_frame(&mut self, id: u8) -> Result<Vec<u8>> {
        loop {
            if let Some((len, at)) = read_varint(&self.buf)? {
                let len = usize::try_from(len).map_err(|_| bad("negative length"))?;
                if len == 0 || len > MAX_FRAME {
                    return Err(bad(format!("frame of {len} bytes")));
                }
                if self.buf.len() >= at + len {
                    if self.buf[at] != id {
                        return Err(bad(format!("unexpected packet 0x{:02x}", self.buf[at])));
                    }
                    let body = self.buf[at + 1..at + len].to_vec();
                    self.buf.drain(..at + len);
                    return Ok(body);
                }
            }
            if self.stream.read_buf(&mut self.buf).await? == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

/// A full server-list ping on a fresh connection, closed after the pong.
pub async fn ping(t: &Target) -> Result<Ping> {
    let t0 = Instant::now();
    let mut c = Client::connect(t).await?;
    let t1 = Instant::now();
    let status = c.status(t).await?;
    let t2 = Instant::now();
    c.ping().await?;
    let t3 = Instant::now();
    Ok(Ping {
        status,
        total: ms(t3 - t0),
        connect: ms(t1 - t0),
        status_ms: ms(t2 - t1),
        rtt: ms(t3 - t2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints() {
        for (v, bytes) in [
            (0, &[0u8][..]),
            (300, &[0xac, 2]),
            (-1, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
        ] {
            let mut out = Vec::new();
            varint(v, &mut out);
            assert_eq!(out, bytes);
            assert_eq!(read_varint(bytes).unwrap(), Some((v, bytes.len())));
        }
        assert_eq!(read_varint(&[0x80]).unwrap(), None);
        assert!(read_varint(&[0x80; 5]).is_err());
    }
}
