//! Zero-copy cursor over a packet body plus a small packet writer.

use super::varint;
use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    UnexpectedEof,
    /// A fixed-layout packet with bytes left over.
    TrailingBytes(usize),
    BadVarInt(varint::VarIntError),
    StringTooLong {
        max_chars: usize,
        got: usize,
    },
    InvalidUtf8,
    Negative(&'static str),
    TooLong {
        what: &'static str,
        max: usize,
        got: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::UnexpectedEof => f.write_str("unexpected end of packet"),
            DecodeError::TrailingBytes(n) => {
                write!(f, "{n} unexpected bytes at the end of the packet")
            }
            DecodeError::BadVarInt(e) => write!(f, "{e}"),
            DecodeError::StringTooLong { max_chars, got } => {
                write!(f, "string too long: {got} > {max_chars}")
            }
            DecodeError::InvalidUtf8 => f.write_str("invalid UTF-8 in string"),
            DecodeError::Negative(what) => write!(f, "negative {what}"),
            DecodeError::TooLong { what, max, got } => write!(f, "{what} too long: {got} > {max}"),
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

    pub fn remaining(&self) -> usize {
        self.buf.len()
    }

    /// Everything not read yet.
    pub fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.buf)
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

    #[cfg(test)]
    pub fn bool(&mut self) -> Result<bool, DecodeError> {
        Ok(self.take(1)?[0] != 0)
    }

    pub fn uuid(&mut self) -> Result<u128, DecodeError> {
        let b = self.take(16)?;
        let mut a = [0u8; 16];
        a.copy_from_slice(b);
        Ok(u128::from_be_bytes(a))
    }

    /// VarInt-length-prefixed byte array of at most `max` bytes. Borrowed.
    pub fn prefixed(&mut self, what: &'static str, max: usize) -> Result<&'a [u8], DecodeError> {
        let len = self.varint()?;
        if len < 0 {
            return Err(DecodeError::Negative(what));
        }
        let len = len as usize;
        if len > max {
            return Err(DecodeError::TooLong {
                what,
                max,
                got: len,
            });
        }
        self.take(len)
    }

    pub fn i64(&mut self) -> Result<i64, DecodeError> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes(b.try_into().unwrap()))
    }

    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// The next `n` bytes, borrowed.
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        self.take(n)
    }

    #[cfg(test)]
    pub fn i32(&mut self) -> Result<i32, DecodeError> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes(b.try_into().unwrap()))
    }

    #[cfg(test)]
    pub fn i16(&mut self) -> Result<i16, DecodeError> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    pub fn f32(&mut self) -> Result<f32, DecodeError> {
        let b = self.take(4)?;
        Ok(f32::from_be_bytes(b.try_into().unwrap()))
    }

    pub fn f64(&mut self) -> Result<f64, DecodeError> {
        let b = self.take(8)?;
        Ok(f64::from_be_bytes(b.try_into().unwrap()))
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

    #[cfg(test)]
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

/// Reusable buffer for one packet body (`[VarInt id][fields]`), without the frame
/// length: framing, compression and encryption happen in [`super::conn::Conn`].
#[derive(Default)]
pub struct Body {
    buf: Vec<u8>,
}

impl Body {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buf: Vec::with_capacity(capacity),
        }
    }

    /// Clears the buffer and writes the packet id.
    pub fn start(&mut self, id: i32) -> &mut Self {
        self.buf.clear();
        varint::encode(id, &mut self.buf);
        self
    }

    pub fn varint(&mut self, v: i32) -> &mut Self {
        varint::encode(v, &mut self.buf);
        self
    }

    pub fn varlong(&mut self, v: i64) -> &mut Self {
        let mut v = v as u64;
        while v > 0x7f {
            self.buf.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
        self
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.buf.push(v as u8);
        self
    }

    pub fn uuid(&mut self, v: u128) -> &mut Self {
        self.buf.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.buf.push(v);
        self
    }

    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn i64(&mut self, v: i64) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn f64(&mut self, v: f64) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(b);
        self
    }

    /// VarInt length + bytes.
    pub fn prefixed(&mut self, b: &[u8]) -> &mut Self {
        self.varint(b.len() as i32);
        self.bytes(b)
    }

    pub fn string(&mut self, s: &str) -> &mut Self {
        self.prefixed(s.as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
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
    fn body_fields_roundtrip() {
        let mut b = Body::default();
        b.start(0x02)
            .uuid(0x0123_4567_89ab_cdef_0011_2233_4455_6677)
            .string("Notch")
            .bool(true)
            .prefixed(&[1, 2, 3]);
        let mut r = Reader::new(b.as_bytes());
        assert_eq!(r.varint().unwrap(), 0x02);
        assert_eq!(r.uuid().unwrap(), 0x0123_4567_89ab_cdef_0011_2233_4455_6677);
        assert_eq!(r.string(16).unwrap(), "Notch");
        assert!(r.bool().unwrap());
        assert_eq!(r.prefixed("x", 3).unwrap(), &[1, 2, 3]);
        assert_eq!(r.remaining(), 0);

        b.start(0).prefixed(&[0; 9]);
        let mut r = Reader::new(&b.as_bytes()[1..]);
        assert!(matches!(
            r.prefixed("x", 8),
            Err(DecodeError::TooLong { .. })
        ));
        let mut r = Reader::new(&[0x7f]); // claims 127 bytes, has none
        assert!(matches!(
            r.prefixed("x", 200),
            Err(DecodeError::UnexpectedEof)
        ));
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0xff, 0x0f]); // -1
        assert!(matches!(r.prefixed("x", 8), Err(DecodeError::Negative(_))));
    }

    #[test]
    fn eof() {
        let mut r = Reader::new(&[0x01]);
        assert!(matches!(r.u16(), Err(DecodeError::UnexpectedEof)));
    }
}
