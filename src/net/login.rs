//! Packets of the Login and Configuration states (1.20.5+, protocol 766 and later).

use super::buf::{Body, DecodeError, Reader};
use super::packets::PacketError;

/// Oldest protocol whose Login and Configuration packets we speak: 1.20.5.
pub const MIN_PROTOCOL: i32 = 766;
/// Newest protocol the packet layouts below were checked against: 26.3.
pub const MAX_KNOWN_PROTOCOL: i32 = 777;
/// 26.2: Login Success gains a trailing Session ID.
pub const SESSION_ID_PROTOCOL: i32 = 776;
/// 26.3: a new Configuration packet shifts Feature Flags and Select Known Packs by one.
pub const CONFIG_SHIFT_PROTOCOL: i32 = 777;

pub mod serverbound {
    pub const LOGIN_START: i32 = 0x00;
    pub const ENCRYPTION_RESPONSE: i32 = 0x01;
    pub const LOGIN_PLUGIN_RESPONSE: i32 = 0x02;
    pub const LOGIN_ACKNOWLEDGED: i32 = 0x03;
    pub const LOGIN_COOKIE_RESPONSE: i32 = 0x04;

    pub const CLIENT_INFORMATION: i32 = 0x00;
    pub const CONFIG_COOKIE_RESPONSE: i32 = 0x01;
    pub const CONFIG_PLUGIN_MESSAGE: i32 = 0x02;
    pub const CONFIG_KEEP_ALIVE: i32 = 0x04;
    pub const CONFIG_PONG: i32 = 0x05;
    pub const RESOURCE_PACK_RESPONSE: i32 = 0x06;
    pub const KNOWN_PACKS: i32 = 0x07;
}

pub mod clientbound {
    pub const LOGIN_DISCONNECT: i32 = 0x00;
    pub const ENCRYPTION_REQUEST: i32 = 0x01;
    pub const LOGIN_SUCCESS: i32 = 0x02;
    pub const SET_COMPRESSION: i32 = 0x03;

    pub const CONFIG_PLUGIN_MESSAGE: i32 = 0x01;
    pub const CONFIG_DISCONNECT: i32 = 0x02;

    /// Feature Flags: 0x0C up to 26.2, 0x0D since 26.3.
    pub fn feature_flags(protocol: i32) -> i32 {
        if protocol >= super::CONFIG_SHIFT_PROTOCOL {
            0x0D
        } else {
            0x0C
        }
    }

    /// Select Known Packs: 0x0E up to 26.2, 0x0F since 26.3.
    pub fn select_known_packs(protocol: i32) -> i32 {
        if protocol >= super::CONFIG_SHIFT_PROTOCOL {
            0x0F
        } else {
            0x0E
        }
    }
}

/// Every game version that speaks a protocol number, oldest first. The
/// `minecraft:core` known pack carries the client's exact version (26.1.2, not
/// 26.1), so Select Known Packs offers all of them and the client confirms its own.
pub fn version_names(protocol: i32) -> &'static [&'static str] {
    match protocol {
        766 => &["1.20.5", "1.20.6"],
        767 => &["1.21", "1.21.1"],
        768 => &["1.21.2", "1.21.3"],
        769 => &["1.21.4"],
        770 => &["1.21.5"],
        771 => &["1.21.6"],
        772 => &["1.21.7", "1.21.8"],
        773 => &["1.21.9", "1.21.10"],
        774 => &["1.21.11"],
        775 => &["26.1", "26.1.1", "26.1.2"],
        776 => &["26.2"],
        777 => &["26.3"],
        _ => &["unknown"],
    }
}

/// Newest game version for a protocol number, for logs.
pub fn version_name(protocol: i32) -> &'static str {
    version_names(protocol).last().copied().unwrap_or("unknown")
}

#[derive(Debug, PartialEq, Eq)]
pub struct LoginStart<'a> {
    pub name: &'a str,
    /// Always sent since 1.20.2; it is the client's claim and only trusted offline.
    pub uuid: Option<u128>,
}

impl<'a> LoginStart<'a> {
    pub fn decode(mut r: Reader<'a>) -> Result<Self, DecodeError> {
        let name = r.string(16)?;
        let uuid = if r.remaining() >= 16 {
            Some(r.uuid()?)
        } else {
            None
        };
        Ok(Self { name, uuid })
    }
}

/// Vanilla's rule: 1 to 16 characters, printable ASCII without spaces.
pub fn valid_name(name: &str) -> bool {
    (1..=16).contains(&name.len()) && name.bytes().all(|b| (0x21..0x7f).contains(&b))
}

#[derive(Debug, PartialEq, Eq)]
pub struct EncryptionResponse<'a> {
    pub shared_secret: &'a [u8],
    pub verify_token: &'a [u8],
}

impl<'a> EncryptionResponse<'a> {
    /// Both fields are RSA ciphertexts: as long as the key (128 bytes for 1024 bits).
    pub fn decode(mut r: Reader<'a>) -> Result<Self, DecodeError> {
        Ok(Self {
            shared_secret: r.prefixed("shared secret", 512)?,
            verify_token: r.prefixed("verify token", 512)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub value: String,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub uuid: u128,
    pub name: String,
    pub properties: Vec<Property>,
}

pub fn login_disconnect(b: &mut Body, reason_json: &str) {
    b.start(clientbound::LOGIN_DISCONNECT).string(reason_json);
}

pub fn encryption_request(b: &mut Body, public_der: &[u8], token: &[u8], authenticate: bool) {
    b.start(clientbound::ENCRYPTION_REQUEST)
        .string("") // server id: empty since 1.7
        .prefixed(public_der)
        .prefixed(token)
        .bool(authenticate);
}

pub fn set_compression(b: &mut Body, threshold: usize) {
    b.start(clientbound::SET_COMPRESSION)
        .varint(threshold.min(i32::MAX as usize) as i32);
}

/// Login Success (`minecraft:login_finished`). The layout depends on the protocol:
///
/// | Protocol          | After the game profile        |
/// |-------------------|-------------------------------|
/// | 766–767 (1.20.5–1.21.1) | Strict Error Handling: Boolean |
/// | 768–775 (1.21.2–26.1)   | nothing                  |
/// | 776+ (26.2+)            | Session ID: UUID         |
///
/// The client rejects the packet ("Failed to decode packet") if a field is
/// missing or any byte is left over, so this must match the client exactly.
pub fn login_success(b: &mut Body, p: &Profile, session_id: u128, protocol: i32) {
    b.start(clientbound::LOGIN_SUCCESS)
        .uuid(p.uuid)
        .string(&p.name)
        .varint(p.properties.len() as i32);
    for prop in &p.properties {
        b.string(&prop.name).string(&prop.value);
        match &prop.signature {
            Some(sig) => b.bool(true).string(sig),
            None => b.bool(false),
        };
    }
    // "Strict error handling" existed only in 1.20.5 to 1.21.1.
    if matches!(protocol, 766 | 767) {
        b.bool(false);
    }
    if protocol >= SESSION_ID_PROTOCOL {
        b.uuid(session_id);
    }
}

pub fn config_plugin_message(b: &mut Body, channel: &str, data: &[u8]) {
    b.start(clientbound::CONFIG_PLUGIN_MESSAGE)
        .string(channel)
        .bytes(data);
}

pub fn feature_flags(b: &mut Body, protocol: i32) {
    b.start(clientbound::feature_flags(protocol))
        .varint(1)
        .string("minecraft:vanilla");
}

pub fn select_known_packs(b: &mut Body, protocol: i32) {
    let names = version_names(protocol);
    b.start(clientbound::select_known_packs(protocol))
        .varint(names.len() as i32);
    for name in names {
        b.string("minecraft").string("core").string(name);
    }
}

/// `reason_nbt` is a text component in network NBT (see [`super::nbt`]).
pub fn config_disconnect(b: &mut Body, reason_nbt: &[u8]) {
    b.start(clientbound::CONFIG_DISCONNECT).bytes(reason_nbt);
}

/// Serverbound plugin message: channel and the raw payload.
pub fn decode_plugin_message(mut r: Reader<'_>) -> Result<(&str, &[u8]), PacketError> {
    let channel = r.string(32767)?;
    Ok((channel, r.rest()))
}

/// Serverbound Known Packs: number of packs the client has of those we listed.
pub fn decode_known_packs(mut r: Reader<'_>) -> Result<usize, PacketError> {
    let n = r.varint()?;
    if !(0..=64).contains(&n) {
        return Err(DecodeError::TooLong {
            what: "known pack list",
            max: 64,
            got: n.max(0) as usize,
        }
        .into());
    }
    for _ in 0..n {
        r.string(32767)?;
        r.string(32767)?;
        r.string(32767)?;
    }
    Ok(n as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::packets::split_id;

    #[test]
    fn decodes_login_start() {
        let mut b = Body::default();
        b.start(serverbound::LOGIN_START).string("Steve").uuid(42);
        let (id, r) = split_id(b.as_bytes()).unwrap();
        assert_eq!(id, serverbound::LOGIN_START);
        assert_eq!(
            LoginStart::decode(r).unwrap(),
            LoginStart {
                name: "Steve",
                uuid: Some(42)
            }
        );

        // Without the UUID (pre-1.20.2 layout).
        b.start(0).string("Alex");
        let r = Reader::new(&b.as_bytes()[1..]);
        assert_eq!(LoginStart::decode(r).unwrap().uuid, None);

        // 17 characters, truncated and empty bodies: errors, never panics.
        b.start(0).string("ABCDEFGHIJKLMNOPQ");
        assert!(LoginStart::decode(Reader::new(&b.as_bytes()[1..])).is_err());
        for cut in 0..b.as_bytes().len() {
            let _ = LoginStart::decode(Reader::new(&b.as_bytes()[1..cut.max(1)]));
        }
    }

    #[test]
    fn name_rules() {
        assert!(valid_name("Notch"));
        assert!(valid_name("a_b-c.1234567890"));
        assert!(!valid_name(""));
        assert!(!valid_name("has space"));
        assert!(!valid_name("ünïcode"));
        assert!(!valid_name("seventeen_chars_x"));
    }

    #[test]
    fn decodes_encryption_response() {
        let mut b = Body::default();
        b.start(serverbound::ENCRYPTION_RESPONSE)
            .prefixed(&[1; 128])
            .prefixed(&[2; 128]);
        let (_, r) = split_id(b.as_bytes()).unwrap();
        let e = EncryptionResponse::decode(r).unwrap();
        assert_eq!(e.shared_secret, &[1; 128]);
        assert_eq!(e.verify_token, &[2; 128]);

        let bytes = b.as_bytes();
        for cut in 1..bytes.len() {
            assert!(EncryptionResponse::decode(Reader::new(&bytes[1..cut])).is_err());
        }
    }

    #[test]
    fn encodes_login_success() {
        let p = Profile {
            uuid: 1,
            name: "Notch".into(),
            properties: vec![Property {
                name: "textures".into(),
                value: "v".into(),
                signature: Some("s".into()),
            }],
        };
        let mut b = Body::default();
        login_success(&mut b, &p, 99, 769);
        let mut expected = vec![0x02];
        expected.extend(1u128.to_be_bytes());
        expected.extend([5]);
        expected.extend(b"Notch");
        expected.extend([1, 8]);
        expected.extend(b"textures");
        expected.extend([1, b'v', 1, 1, b's']);
        assert_eq!(b.as_bytes(), &expected[..]);

        // 1.21.2 to 26.1: the profile and nothing else.
        for protocol in [768, 774, 775] {
            login_success(&mut b, &p, 99, protocol);
            assert_eq!(b.as_bytes(), &expected[..], "protocol {protocol}");
        }

        // 1.20.5 and 1.21.1: trailing Strict Error Handling (false).
        for protocol in [766, 767] {
            login_success(&mut b, &p, 99, protocol);
            let mut with_flag = expected.clone();
            with_flag.push(0);
            assert_eq!(b.as_bytes(), &with_flag[..], "protocol {protocol}");
        }

        // 26.2 and 26.3: trailing Session ID.
        for protocol in [776, 777] {
            login_success(&mut b, &p, 99, protocol);
            let mut with_session = expected.clone();
            with_session.extend(99u128.to_be_bytes());
            assert_eq!(b.as_bytes(), &with_session[..], "protocol {protocol}");
        }
    }

    #[test]
    fn configuration_ids_shift_in_26_3() {
        let mut b = Body::default();
        for (protocol, flags, packs) in [
            (766, 0x0C, 0x0E),
            (775, 0x0C, 0x0E),
            (776, 0x0C, 0x0E),
            (777, 0x0D, 0x0F),
        ] {
            feature_flags(&mut b, protocol);
            assert_eq!(b.as_bytes()[0], flags, "protocol {protocol}");
            select_known_packs(&mut b, protocol);
            assert_eq!(b.as_bytes()[0], packs, "protocol {protocol}");
        }
        select_known_packs(&mut b, 777);
        let mut r = Reader::new(&b.as_bytes()[1..]);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.string(64).unwrap(), "minecraft");
        assert_eq!(r.string(64).unwrap(), "core");
        assert_eq!(r.string(64).unwrap(), "26.3");
        assert_eq!(r.remaining(), 0);

        select_known_packs(&mut b, 775);
        let mut r = Reader::new(&b.as_bytes()[1..]);
        assert_eq!(r.varint().unwrap(), 3);
        for name in ["26.1", "26.1.1", "26.1.2"] {
            assert_eq!(r.string(64).unwrap(), "minecraft");
            assert_eq!(r.string(64).unwrap(), "core");
            assert_eq!(r.string(64).unwrap(), name);
        }
        assert_eq!(r.remaining(), 0);
        assert_eq!(version_name(775), "26.1.2");
    }

    #[test]
    fn encodes_encryption_request() {
        let mut b = Body::default();
        encryption_request(&mut b, &[0x30, 0x01], &[9, 9, 9, 9], true);
        assert_eq!(b.as_bytes(), &[0x01, 0, 2, 0x30, 0x01, 4, 9, 9, 9, 9, 1]);
    }

    #[test]
    fn decodes_known_packs() {
        let mut b = Body::default();
        b.start(0)
            .varint(1)
            .string("minecraft")
            .string("core")
            .string("1.21.4");
        assert_eq!(
            decode_known_packs(Reader::new(&b.as_bytes()[1..])).unwrap(),
            1
        );
        b.start(0).varint(1000);
        assert!(decode_known_packs(Reader::new(&b.as_bytes()[1..])).is_err());
        b.start(0).varint(2).string("x");
        assert!(decode_known_packs(Reader::new(&b.as_bytes()[1..])).is_err());
    }
}
