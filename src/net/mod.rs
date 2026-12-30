pub mod buf;
pub mod chunk;
pub mod compression;
pub mod conn;
pub mod crypto;
pub mod frame;
pub mod game;
pub mod login;
pub mod nbt;
pub mod packets;
pub mod play;
pub mod varint;
pub mod versions;

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
