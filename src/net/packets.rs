//! Packets of the Handshaking and Status states.
//!
//! Note: nothing here is encrypted. Encryption only starts during Login
//! (Encryption Request/Response), which is a later milestone.

use super::buf::{DecodeError, PacketWriter, Reader};

/// Serverbound Handshake packet id (state: Handshaking).
pub const HANDSHAKE_ID: i32 = 0x00;
/// Serverbound Status Request / clientbound Status Response id (state: Status).
pub const STATUS_ID: i32 = 0x00;
/// Ping Request / Pong Response id (state: Status).
pub const PING_ID: i32 = 0x01;
/// Clientbound Disconnect id (state: Login).
pub const LOGIN_DISCONNECT_ID: i32 = 0x00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextState {
    Status,
    Login,
    Transfer,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Handshake<'a> {
    pub protocol_version: i32,
    pub server_address: &'a str,
    pub server_port: u16,
    pub next_state: NextState,
}

#[derive(Debug)]
pub enum PacketError {
    Decode(DecodeError),
    UnexpectedId { expected: i32, got: i32 },
    BadNextState(i32),
}

impl std::fmt::Display for PacketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PacketError::Decode(e) => write!(f, "{e}"),
            PacketError::UnexpectedId { expected, got } => {
                write!(
                    f,
                    "unexpected packet id 0x{got:02x} (expected 0x{expected:02x})"
                )
            }
            PacketError::BadNextState(s) => write!(f, "invalid next state {s}"),
        }
    }
}

impl std::error::Error for PacketError {}

impl From<DecodeError> for PacketError {
    fn from(e: DecodeError) -> Self {
        PacketError::Decode(e)
    }
}

/// Splits a frame body into (packet id, payload reader).
pub fn split_id(frame: &[u8]) -> Result<(i32, Reader<'_>), PacketError> {
    let mut r = Reader::new(frame);
    let id = r.varint()?;
    Ok((id, r))
}

impl<'a> Handshake<'a> {
    pub fn decode(frame: &'a [u8]) -> Result<Self, PacketError> {
        let (id, mut r) = split_id(frame)?;
        if id != HANDSHAKE_ID {
            return Err(PacketError::UnexpectedId {
                expected: HANDSHAKE_ID,
                got: id,
            });
        }
        let protocol_version = r.varint()?;
        let server_address = r.string(255)?;
        let server_port = r.u16()?;
        let next_state = match r.varint()? {
            1 => NextState::Status,
            2 => NextState::Login,
            3 => NextState::Transfer,
            other => return Err(PacketError::BadNextState(other)),
        };
        Ok(Self {
            protocol_version,
            server_address,
            server_port,
            next_state,
        })
    }
}

/// Encodes a Status Response carrying the given JSON.
#[cfg(test)]
pub fn status_response(json: &str) -> Vec<u8> {
    let mut w = PacketWriter::new(STATUS_ID, json.len() + 5);
    w.string(json);
    w.finish()
}

/// Encodes a Pong Response echoing the client's payload.
pub fn pong(payload: i64) -> Vec<u8> {
    let mut w = PacketWriter::new(PING_ID, 8);
    w.i64(payload);
    w.finish()
}

/// Encodes a Login Disconnect with a JSON text component reason.
pub fn login_disconnect(reason_json: &str) -> Vec<u8> {
    let mut w = PacketWriter::new(LOGIN_DISCONNECT_ID, reason_json.len() + 5);
    w.string(reason_json);
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_handshake() {
        // id 0x00, protocol 767 (0xff 0x05), "localhost", port 25565, next=1
        let mut frame = vec![0x00, 0xff, 0x05, 9];
        frame.extend_from_slice(b"localhost");
        frame.extend_from_slice(&25565u16.to_be_bytes());
        frame.push(0x01);
        let hs = Handshake::decode(&frame).unwrap();
        assert_eq!(
            hs,
            Handshake {
                protocol_version: 767,
                server_address: "localhost",
                server_port: 25565,
                next_state: NextState::Status,
            }
        );
    }

    #[test]
    fn rejects_bad_state() {
        let frame = [0x00, 0x01, 0x00, 0x00, 0x00, 0x09];
        assert!(matches!(
            Handshake::decode(&frame),
            Err(PacketError::BadNextState(9))
        ));
    }

    #[test]
    fn pong_layout() {
        assert_eq!(pong(1), vec![0x09, 0x01, 0, 0, 0, 0, 0, 0, 0, 1]);
    }
}
