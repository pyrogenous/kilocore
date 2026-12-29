//! Zero-copy cursor over a packet body plus a small packet writer.

use super::varint;
use std::fmt;

#[derive(Debug)]
pub enum DecodeError {
    UnexpectedEof,
    BadVarInt(varint::VarIntError),
    StringTooLong { max_chars: usize, got: usize },
    InvalidUtf8,
    Negative(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::UnexpectedEof => f.write_str("unexpected end of packet"),
            DecodeError::BadVarInt(e) => write!(f, "{e}"),
            DecodeError::StringTooLong { max_chars, got } => {
                write!(f, "string too long: {got} > {max_chars}")
            }
            DecodeError::InvalidUtf8 => f.write_str("invalid UTF-8 in string"),
            DecodeError::Negative(what) => write!(f, "negative {what}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Read cursor over a borrowed packet body.
pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    #[cfg(test)]
    pub fn remaining(&self) -> usize {
        self.buf.len()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.buf.len() < n {
            return Err(DecodeError::UnexpectedEof);
        }
        let (head, tail) = self.buf.split_at(n);
        self.buf = tail;
        Ok(head)
    }

    pub fn varint(&mut self) -> Result<i32, DecodeError> {
        let (v, n) = varint::decode(self.buf).map_err(DecodeError::BadVarInt)?;
        self.buf = &self.buf[n..];
        Ok(v)
    }

    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn i64(&mut self) -> Result<i64, DecodeError> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes(b.try_into().unwrap()))
    }

    /// Protocol `String(max_chars)`: VarInt byte length + UTF-8. Borrowed, no allocation.
    pub fn string(&mut self, max_chars: usize) -> Result<&'a str, DecodeError> {
        let len = self.varint()?;
        if len < 0 {
            return Err(DecodeError::Negative("string length"));
        }
        let len = len as usize;
        // A UTF-16 code unit is at most 3 UTF-8 bytes.
        if len > max_chars * 3 {
            return Err(DecodeError::StringTooLong {
                max_chars,
                got: len,
            });
        }
        let s = std::str::from_utf8(self.take(len)?).map_err(|_| DecodeError::InvalidUtf8)?;
        let chars = s.encode_utf16().count();
        if chars > max_chars {
            return Err(DecodeError::StringTooLong {
                max_chars,
                got: chars,
            });
        }
        Ok(s)
    }
}

/// Builds one length-prefixed packet: `[VarInt len][VarInt id][body]`.
pub struct PacketWriter {
    body: Vec<u8>,
}

impl PacketWriter {
    pub fn new(id: i32, capacity: usize) -> Self {
        let mut body = Vec::with_capacity(capacity + varint::MAX_VARINT_LEN);
        varint::encode(id, &mut body);
        Self { body }
    }

    pub fn varint(&mut self, v: i32) -> &mut Self {
        varint::encode(v, &mut self.body);
        self
    }

    pub fn i64(&mut self, v: i64) -> &mut Self {
        self.body.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.body.extend_from_slice(b);
        self
    }

    pub fn string(&mut self, s: &str) -> &mut Self {
        self.varint(s.len() as i32);
        self.bytes(s.as_bytes())
    }

    /// Finishes the packet, writing the length prefix.
    pub fn finish(self) -> Vec<u8> {
        let len = self.body.len() as i32;
        let mut out = Vec::with_capacity(varint::encoded_len(len) + self.body.len());
        varint::encode(len, &mut out);
        out.extend_from_slice(&self.body);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_roundtrip_and_limits() {
        let mut w = PacketWriter::new(0, 16);
        w.string("héllo");
        let pkt = w.finish();
        // skip length + id
        let mut r = Reader::new(&pkt[2..]);
        assert_eq!(r.string(16).unwrap(), "héllo");
        assert_eq!(r.remaining(), 0);

        let mut r = Reader::new(&pkt[2..]);
        assert!(matches!(
            r.string(3),
            Err(DecodeError::StringTooLong { .. })
        ));
    }

    #[test]
    fn eof() {
        let mut r = Reader::new(&[0x01]);
        assert!(matches!(r.u16(), Err(DecodeError::UnexpectedEof)));
    }
}
