//! NBT, the format of every file in a world: a tree of named values.

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use std::io;

/// Nested deeper than this is refused, like the game does.
const MAX_DEPTH: usize = 512;
/// Files are small; anything that unpacks to more than this is broken.
const MAX_SIZE: usize = 128 << 20;

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Bytes(Vec<u8>),
    String(String),
    List(Vec<Tag>),
    Compound(Compound),
    Ints(Vec<i32>),
    Longs(Vec<u64>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compound(Vec<(String, Tag)>);

macro_rules! from {
    ($($t:ty => $v:ident),*) => {
        $(impl From<$t> for Tag {
            fn from(v: $t) -> Self {
                Tag::$v(v)
            }
        })*
    };
}
from!(i8 => Byte, i16 => Short, i32 => Int, i64 => Long, f32 => Float, f64 => Double,
    String => String, Vec<Tag> => List, Compound => Compound, Vec<i32> => Ints, Vec<u64> => Longs);

impl From<&str> for Tag {
    fn from(v: &str) -> Self {
        Tag::String(v.to_owned())
    }
}

impl From<bool> for Tag {
    fn from(v: bool) -> Self {
        Tag::Byte(v as i8)
    }
}

impl Tag {
    fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::Bytes(_) => 7,
            Tag::String(_) => 8,
            Tag::List(_) => 9,
            Tag::Compound(_) => 10,
            Tag::Ints(_) => 11,
            Tag::Longs(_) => 12,
        }
    }

    /// Any number as a whole one.
    /// Whether it is what an element of a mixed list is put into.
    fn is_wrapped(&self) -> bool {
        matches!(self, Tag::Compound(Compound(c)) if matches!(&c[..], [(name, _)] if name.is_empty()))
    }

    pub fn int(&self) -> Option<i64> {
        Some(match self {
            Tag::Byte(v) => *v as i64,
            Tag::Short(v) => *v as i64,
            Tag::Int(v) => *v as i64,
            Tag::Long(v) => *v,
            Tag::Float(v) => *v as i64,
            Tag::Double(v) => *v as i64,
            _ => return None,
        })
    }

    /// Any number.
    pub fn number(&self) -> Option<f64> {
        Some(match self {
            Tag::Float(v) => *v as f64,
            Tag::Double(v) => *v,
            other => other.int()? as f64,
        })
    }

    pub fn str(&self) -> Option<&str> {
        match self {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn list(&self) -> Option<&[Tag]> {
        match self {
            Tag::List(l) => Some(l),
            _ => None,
        }
    }

    /// The way packets have it: without a name.
    pub fn to_network(&self) -> Vec<u8> {
        let mut out = vec![self.id()];
        self.write(&mut out);
        out
    }

    pub fn compound(&self) -> Option<&Compound> {
        match self {
            Tag::Compound(c) => Some(c),
            _ => None,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let len = |n: usize, out: &mut Vec<u8>| out.extend_from_slice(&(n as i32).to_be_bytes());
        match self {
            Tag::Byte(v) => out.push(*v as u8),
            Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Bytes(v) => {
                len(v.len(), out);
                out.extend_from_slice(v);
            }
            Tag::String(v) => string(v, out),
            Tag::List(v) => write_list(v, out),
            Tag::Compound(v) => v.write(out),
            Tag::Ints(v) => {
                len(v.len(), out);
                v.iter()
                    .for_each(|i| out.extend_from_slice(&i.to_be_bytes()));
            }
            Tag::Longs(v) => {
                len(v.len(), out);
                v.iter()
                    .for_each(|i| out.extend_from_slice(&i.to_be_bytes()));
            }
        }
    }
}

/// A list holds one kind of tag. The game puts the elements of a mixed one into
/// compounds under an empty name, and so do we.
fn write_list(v: &[Tag], out: &mut Vec<u8>) {
    let id = v.first().map_or(0, Tag::id);
    let mixed = v.iter().any(|t| t.id() != id);
    out.push(if mixed { 10 } else { id });
    out.extend_from_slice(&(v.len() as i32).to_be_bytes());
    for t in v {
        match t {
            t if t.is_wrapped() || mixed && !matches!(t, Tag::Compound(_)) => {
                out.push(t.id());
                string("", out);
                t.write(out);
                out.push(0);
            }
            t => t.write(out),
        }
    }
}

/// A length and the text as Java's "modified UTF-8": NUL as two bytes, characters
/// beyond the first 65536 as surrogate pairs.
fn string(s: &str, out: &mut Vec<u8>) {
    let at = out.len();
    out.extend_from_slice(&[0, 0]);
    for c in s.chars() {
        let before = out.len();
        let mut units = [0u16; 2];
        match c {
            '\0' => out.extend_from_slice(&[0xC0, 0x80]),
            c if (c as u32) < 0x10000 => {
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            c => c.encode_utf16(&mut units).iter().for_each(|&u| {
                out.extend_from_slice(&[
                    0xE0 | (u >> 12) as u8,
                    0x80 | (u >> 6 & 0x3F) as u8,
                    0x80 | (u & 0x3F) as u8,
                ]);
            }),
        }
        if out.len() - at - 2 > u16::MAX as usize {
            out.truncate(before);
            break;
        }
    }
    let n = (out.len() - at - 2) as u16;
    out[at..at + 2].copy_from_slice(&n.to_be_bytes());
}

fn java_string(b: &[u8]) -> Option<String> {
    if let Ok(s) = std::str::from_utf8(b) {
        return Some(s.to_owned());
    }
    let mut units = Vec::with_capacity(b.len());
    let mut it = b.iter().map(|&b| b as u16);
    while let Some(a) = it.next() {
        units.push(match a {
            0..0x80 => a,
            0xC0..0xE0 => (a & 0x1F) << 6 | it.next()? & 0x3F,
            0xE0..0xF0 => (a & 0x0F) << 12 | (it.next()? & 0x3F) << 6 | it.next()? & 0x3F,
            _ => return None,
        });
    }
    Some(String::from_utf16_lossy(&units))
}

impl Compound {
    pub fn get(&self, name: &str) -> Option<&Tag> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    /// Replaces or adds a value.
    pub fn set(&mut self, name: &str, value: impl Into<Tag>) {
        let value = value.into();
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, t)) => *t = value,
            None => self.0.push((name.to_owned(), value)),
        }
    }

    pub fn with(mut self, name: &str, value: impl Into<Tag>) -> Self {
        self.set(name, value);
        self
    }

    pub fn remove(&mut self, name: &str) -> Option<Tag> {
        let i = self.0.iter().position(|(n, _)| n == name)?;
        Some(self.0.remove(i).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Tag)> {
        self.0.iter().map(|(n, t)| (n.as_str(), t))
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        self.get(name)?.int()
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.number()
    }

    pub fn str(&self, name: &str) -> Option<&str> {
        self.get(name)?.str()
    }

    pub fn list(&self, name: &str) -> Option<&[Tag]> {
        self.get(name)?.list()
    }

    pub fn compound(&self, name: &str) -> Option<&Compound> {
        self.get(name)?.compound()
    }

    fn write(&self, out: &mut Vec<u8>) {
        for (name, t) in &self.0 {
            out.push(t.id());
            string(name, out);
            t.write(out);
        }
        out.push(0);
    }

    /// As the nameless root of a file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![10, 0, 0];
        self.write(&mut out);
        out
    }

    pub fn from_bytes(b: &[u8]) -> io::Result<Self> {
        let mut r = Reader(b);
        let root = (|| {
            if r.u8()? != 10 {
                return None;
            }
            r.string()?;
            r.compound(0)
        })();
        root.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "broken NBT"))
    }

    /// Packed with gzip, as the files outside of regions are.
    pub fn to_gzip(&self) -> Vec<u8> {
        let raw = self.to_bytes();
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        out.extend_from_slice(&compress_to_vec(&raw, 6));
        out.extend_from_slice(&crc32(&raw).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out
    }

    pub fn from_gzip(b: &[u8]) -> io::Result<Self> {
        Self::from_bytes(&gunzip(b)?)
    }
}

pub fn gunzip(b: &[u8]) -> io::Result<Vec<u8>> {
    let broken = || io::Error::new(io::ErrorKind::InvalidData, "broken gzip file");
    let inner = || {
        let flags = *b.get(3).filter(|_| b.starts_with(&[0x1f, 0x8b, 8]))?;
        let mut at = 10;
        if flags & 4 != 0 {
            at += 2 + u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]) as usize;
        }
        for name_or_comment in [8, 16] {
            if flags & name_or_comment != 0 {
                at += b.get(at..)?.iter().position(|&b| b == 0)? + 1;
            }
        }
        at += (flags & 2) as usize; // a 2-byte checksum of the header
        let data = b.get(at..b.len().checked_sub(8)?)?;
        let out = decompress_to_vec_with_limit(data, MAX_SIZE).ok()?;
        let sum = u32::from_le_bytes(b[b.len() - 8..b.len() - 4].try_into().ok()?);
        (crc32(&out) == sum).then_some(out)
    };
    inner().ok_or_else(broken)
}

fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let (mut c, mut k) = (i as u32, 0);
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ c >> 1
                } else {
                    c >> 1
                };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    !data
        .iter()
        .fold(!0, |c, &b| TABLE[(c as u8 ^ b) as usize] ^ c >> 8)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    fn len(&mut self) -> Option<usize> {
        usize::try_from(i32::from_be_bytes(self.array()?)).ok()
    }

    fn string(&mut self) -> Option<String> {
        let n = u16::from_be_bytes(self.array()?) as usize;
        java_string(self.bytes(n)?)
    }

    fn compound(&mut self, depth: usize) -> Option<Compound> {
        let mut out = Vec::new();
        loop {
            let id = self.u8()?;
            if id == 0 {
                return Some(Compound(out));
            }
            let name = self.string()?;
            out.push((name, self.tag(id, depth + 1)?));
        }
    }

    fn tag(&mut self, id: u8, depth: usize) -> Option<Tag> {
        if depth > MAX_DEPTH {
            return None;
        }
        Some(match id {
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(i16::from_be_bytes(self.array()?)),
            3 => Tag::Int(i32::from_be_bytes(self.array()?)),
            4 => Tag::Long(i64::from_be_bytes(self.array()?)),
            5 => Tag::Float(f32::from_be_bytes(self.array()?)),
            6 => Tag::Double(f64::from_be_bytes(self.array()?)),
            7 => {
                let n = self.len()?;
                Tag::Bytes(self.bytes(n)?.to_vec())
            }
            8 => Tag::String(self.string()?),
            9 => {
                let id = self.u8()?;
                let n = self.len()?;
                if id == 0 {
                    return (n == 0).then(|| Tag::List(Vec::new()));
                }
                // Every element takes a byte at least, so a wrong length ends early.
                let mut out = Vec::with_capacity(n.min(self.0.len()).min(4096));
                for _ in 0..n {
                    let mut tag = self.tag(id, depth + 1)?;
                    if tag.is_wrapped()
                        && let Tag::Compound(Compound(inner)) = &mut tag
                    {
                        tag = inner.pop()?.1;
                    }
                    out.push(tag);
                }
                Tag::List(out)
            }
            10 => Tag::Compound(self.compound(depth)?),
            11 => {
                let n = self.len()?;
                let b = self.bytes(n.checked_mul(4)?)?.as_chunks::<4>().0;
                Tag::Ints(b.iter().map(|b| i32::from_be_bytes(*b)).collect())
            }
            12 => {
                let n = self.len()?;
                let b = self.bytes(n.checked_mul(8)?)?.as_chunks::<8>().0;
                Tag::Longs(b.iter().map(|b| u64::from_be_bytes(*b)).collect())
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Compound {
        let inner = Compound::default()
            .with("text", "ciao \0 è 😀")
            .with("none", Vec::<Tag>::new());
        Compound::default()
            .with("byte", -3i8)
            .with("short", 300i16)
            .with("int", -70_000)
            .with("long", i64::MIN)
            .with("float", 1.5f32)
            .with("double", -0.1f64)
            .with("bytes", Tag::Bytes(vec![1, 2, 255]))
            .with("ints", vec![1, -1])
            .with("longs", vec![u64::MAX, 7])
            .with(
                "list",
                vec![Tag::Compound(inner.clone()), Tag::Compound(inner)],
            )
    }

    #[test]
    fn what_is_written_is_read() {
        let c = sample();
        assert_eq!(Compound::from_bytes(&c.to_bytes()).unwrap(), c);
        assert_eq!(Compound::from_gzip(&c.to_gzip()).unwrap(), c);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn mixed_lists_are_wrapped() {
        let c = Compound::default().with("l", vec![Tag::Int(1), Tag::from("a")]);
        let back = Compound::from_bytes(&c.to_bytes()).unwrap();
        let l = back.list("l").unwrap();
        assert_eq!(l, [Tag::Int(1), Tag::from("a")]);
        // In the file they are in compounds.
        let wrapped = |t: Tag| Compound::default().with("", t);
        for inner in [wrapped(Tag::Int(1)), wrapped(Tag::from("a"))] {
            let mut plain = Vec::new();
            inner.write(&mut plain);
            assert!(c.to_bytes().windows(plain.len()).any(|w| w == plain));
        }
    }

    #[test]
    fn broken_files_are_errors() {
        let bytes = sample().to_bytes();
        for n in 0..bytes.len() {
            assert!(Compound::from_bytes(&bytes[..n]).is_err(), "{n}");
        }
        let mut zip = sample().to_gzip();
        zip[20] ^= 0x55;
        assert!(Compound::from_gzip(&zip).is_err());
        assert!(Compound::from_gzip(&[]).is_err());
        // Lists in lists without end.
        let mut deep = vec![10, 0, 0, 9, 0, 0];
        deep.extend([9, 0, 0, 0, 1].repeat(100_000));
        assert!(Compound::from_bytes(&deep).is_err());
        // A length far beyond the file.
        assert!(Compound::from_bytes(&[10, 0, 0, 12, 0, 0, 127, 255, 255, 255]).is_err());
    }
}
