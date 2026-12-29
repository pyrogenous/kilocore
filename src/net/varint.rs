//! Minecraft VarInt / VarLong encoding (LEB128-style, little-endian groups of 7 bits).

use std::fmt;

/// Maximum encoded size of a VarInt (32-bit).
pub const MAX_VARINT_LEN: usize = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum VarIntError {
    /// Input ended before the VarInt terminated.
    Incomplete,
    /// More than 5 bytes were used.
    TooLong,
}

impl fmt::Display for VarIntError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VarIntError::Incomplete => f.write_str("incomplete VarInt"),
            VarIntError::TooLong => f.write_str("VarInt longer than 5 bytes"),
        }
    }
}

impl std::error::Error for VarIntError {}

/// Decodes a VarInt from the start of `buf`. Returns the value and the number of bytes consumed.
pub fn decode(buf: &[u8]) -> Result<(i32, usize), VarIntError> {
    let mut value: u32 = 0;
    for (i, &byte) in buf.iter().enumerate() {
        if i >= MAX_VARINT_LEN {
            return Err(VarIntError::TooLong);
        }
        value |= u32::from(byte & 0x7F) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok((value as i32, i + 1));
        }
    }
    if buf.len() >= MAX_VARINT_LEN {
        Err(VarIntError::TooLong)
    } else {
        Err(VarIntError::Incomplete)
    }
}

/// Appends the VarInt encoding of `value` to `out`.
pub fn encode(value: i32, out: &mut Vec<u8>) {
    let mut v = value as u32;
    loop {
        if v & !0x7F == 0 {
            out.push(v as u8);
            return;
        }
        out.push(((v & 0x7F) | 0x80) as u8);
        v >>= 7;
    }
}

/// Number of bytes `value` takes when VarInt-encoded.
pub fn encoded_len(value: i32) -> usize {
    let v = value as u32;
    match v {
        0..=0x7F => 1,
        0x80..=0x3FFF => 2,
        0x4000..=0x1F_FFFF => 3,
        0x20_0000..=0xFFF_FFFF => 4,
        _ => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference vectors from the protocol documentation.
    const CASES: &[(i32, &[u8])] = &[
        (0, &[0x00]),
        (1, &[0x01]),
        (2, &[0x02]),
        (127, &[0x7f]),
        (128, &[0x80, 0x01]),
        (255, &[0xff, 0x01]),
        (25565, &[0xdd, 0xc7, 0x01]),
        (2097151, &[0xff, 0xff, 0x7f]),
        (2147483647, &[0xff, 0xff, 0xff, 0xff, 0x07]),
        (-1, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
        (-2147483648, &[0x80, 0x80, 0x80, 0x80, 0x08]),
    ];

    #[test]
    fn roundtrip_reference_vectors() {
        for &(value, bytes) in CASES {
            let mut out = Vec::new();
            encode(value, &mut out);
            assert_eq!(out, bytes, "encode {value}");
            assert_eq!(encoded_len(value), bytes.len(), "len {value}");
            assert_eq!(decode(bytes), Ok((value, bytes.len())), "decode {value}");
        }
    }

    #[test]
    fn incomplete_and_too_long() {
        assert_eq!(decode(&[0x80]), Err(VarIntError::Incomplete));
        assert_eq!(decode(&[]), Err(VarIntError::Incomplete));
        assert_eq!(decode(&[0x80; 6]), Err(VarIntError::TooLong));
    }
}
