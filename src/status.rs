//! Server list status: MOTD, icon, player counts. Everything that does not depend
//! on the client is serialized once at startup; a ping only splices in the protocol number.

use crate::config::Status;
use crate::net::{buf::PacketWriter, packets, varint};
use crate::text;
use base64::Engine;
use serde_json::{Map, Value, json};
use std::{fmt, fs, io, path::Path};

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

#[derive(Debug)]
pub enum IconError {
    Io(io::Error),
    NotPng,
    WrongSize { width: u32, height: u32 },
}

impl fmt::Display for IconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IconError::Io(e) => write!(f, "{e}"),
            IconError::NotPng => f.write_str("not a PNG file"),
            IconError::WrongSize { width, height } => {
                write!(f, "icon is {width}x{height}, must be 64x64")
            }
        }
    }
}

impl std::error::Error for IconError {}

/// Checks the PNG header (signature + IHDR dimensions) without decoding the image.
pub fn validate_png_64(bytes: &[u8]) -> Result<(), IconError> {
    if bytes.len() < 24 || bytes[..8] != PNG_SIGNATURE || &bytes[12..16] != b"IHDR" {
        return Err(IconError::NotPng);
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if (width, height) != (64, 64) {
        return Err(IconError::WrongSize { width, height });
    }
    Ok(())
}

/// Loads an icon as a `data:image/png;base64,...` URI. `Ok(None)` if the file does not exist.
pub fn load_icon(path: &Path) -> Result<Option<String>, IconError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(IconError::Io(e)),
    };
    validate_png_64(&bytes)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Some(format!("data:image/png;base64,{b64}")))
}

/// Precomputed status response: the JSON around the two numbers that vary.
pub struct StatusCache {
    /// `{"version":{"name":"...","protocol":`
    prefix: String,
    /// `},"players":{"max":...,"online":`
    middle: String,
    /// `,...},"description":...}`
    suffix: String,
    /// The advertised protocol, or `None` to echo the client's.
    protocol: Option<i32>,
    /// Version name, MOTD without formatting and maximum, for pre-1.7 pings.
    legacy: (String, String, i32),
    pub has_icon: bool,
}

impl StatusCache {
    pub fn build(cfg: &Status) -> Result<Self, Box<dyn std::error::Error>> {
        let description: Value = match &cfg.motd_json {
            Some(raw) => serde_json::from_str(raw).map_err(|e| format!("motd_json: {e}"))?,
            None => text::to_component(&cfg.motd.join("\n")),
        };

        let icon = match &cfg.icon {
            Some(p) => load_icon(p).map_err(|e| format!("icon {}: {e}", p.display()))?,
            None => None,
        };
        if icon.is_none()
            && let Some(p) = &cfg.icon
        {
            tracing::info!("no server icon at {} (optional)", p.display());
        }

        let sample: Vec<Value> = cfg
            .player_sample
            .iter()
            .map(|name| json!({ "name": name, "id": "00000000-0000-0000-0000-000000000000" }))
            .collect();
        let sample = if sample.is_empty() {
            String::new()
        } else {
            format!(r#","sample":{}"#, serde_json::to_string(&sample)?)
        };

        let mut rest = Map::new();
        rest.insert("description".into(), description);
        let has_icon = icon.is_some();
        if let Some(icon) = icon {
            rest.insert("favicon".into(), Value::String(icon));
        }
        rest.insert("enforcesSecureChat".into(), Value::Bool(false));
        let rest = serde_json::to_string(&Value::Object(rest))?;
        let name = serde_json::to_string(&cfg.version_name)?;

        let motd_plain = match &cfg.motd_json {
            Some(_) => String::from("kilocore"),
            None => text::plain(&cfg.motd.join(" ")),
        };
        Ok(Self {
            prefix: format!(r#"{{"version":{{"name":{name},"protocol":"#),
            middle: format!(r#"}},"players":{{"max":{},"online":"#, cfg.max_players),
            // `rest` is "{...}": drop its opening brace and join with a comma.
            suffix: format!("{sample}}},{}", &rest[1..]),
            protocol: (cfg.protocol >= 0).then_some(cfg.protocol),
            legacy: (cfg.version_name.clone(), motd_plain, cfg.max_players),
            has_icon,
        })
    }

    /// Status Response packet for a client speaking `client_protocol`.
    pub fn response_for(&self, client_protocol: i32, online: usize) -> Vec<u8> {
        let protocol = self.protocol.unwrap_or(client_protocol).to_string();
        let online = online.to_string();
        let parts = [&self.prefix, &protocol, &self.middle, &online, &self.suffix];
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let mut w = PacketWriter::new(packets::STATUS_ID, len + varint::MAX_VARINT_LEN);
        w.varint(len as i32);
        for p in parts {
            w.bytes(p.as_bytes());
        }
        w.finish()
    }

    /// Reply to a pre-1.7 ping, already framed.
    pub fn legacy_response(&self, online: usize) -> Vec<u8> {
        let (version, motd, max) = &self.legacy;
        legacy_kick(127, version, motd, online, *max)
    }
}

/// Legacy 1.4–1.6 server list reply: `0xFF`, UTF-16 length, UTF-16BE payload.
fn legacy_kick(protocol: i32, version: &str, motd: &str, online: usize, max: i32) -> Vec<u8> {
    let payload = format!("\u{a7}1\0{protocol}\0{version}\0{motd}\0{online}\0{max}");
    let units: Vec<u16> = payload.encode_utf16().collect();
    let mut out = Vec::with_capacity(3 + units.len() * 2);
    out.push(0xFF);
    out.extend_from_slice(&(units.len() as u16).to_be_bytes());
    for u in units {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::buf::Reader;

    fn cfg(protocol: i32) -> Status {
        Status {
            version_name: "kilo \"1\"".into(),
            protocol,
            max_players: 20,
            online_players: None,
            player_sample: vec!["Steve".into()],
            motd: vec!["&aHi".into()],
            motd_json: None,
            icon: None,
        }
    }

    fn json(c: &StatusCache, protocol: i32, online: usize) -> Value {
        let packet = c.response_for(protocol, online);
        let mut r = Reader::new(&packet);
        assert_eq!(r.varint().unwrap() as usize, r.remaining());
        assert_eq!(r.varint().unwrap(), packets::STATUS_ID);
        let text = r.string(32767).unwrap();
        assert_eq!(r.remaining(), 0);
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn json_has_the_live_player_count() {
        let c = StatusCache::build(&cfg(-1)).unwrap();
        for online in [0, 3, 1234] {
            let v = json(&c, 770, online);
            assert_eq!(v["version"]["protocol"], 770);
            assert_eq!(v["version"]["name"], "kilo \"1\"");
            assert_eq!(v["players"]["online"], online);
            assert_eq!(v["players"]["max"], 20);
            assert_eq!(v["players"]["sample"][0]["name"], "Steve");
            assert_eq!(v["description"]["color"], "green");
        }
        let mut plain = cfg(5);
        plain.player_sample.clear();
        let v = json(&StatusCache::build(&plain).unwrap(), 999, 1);
        assert_eq!(v["version"]["protocol"], 5, "a fixed protocol wins");
        assert!(v["players"].get("sample").is_none());

        let legacy = c.legacy_response(7);
        let units: Vec<u16> = legacy[3..]
            .chunks(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .collect();
        assert!(
            String::from_utf16(&units)
                .unwrap()
                .ends_with("\0Hi\u{0}7\u{0}20")
        );
    }

    #[test]
    fn png_validation() {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&64u32.to_be_bytes());
        png.extend_from_slice(&64u32.to_be_bytes());
        assert!(validate_png_64(&png).is_ok());
        png[19] = 32;
        assert!(matches!(
            validate_png_64(&png),
            Err(IconError::WrongSize { .. })
        ));
        assert!(matches!(validate_png_64(b"nope"), Err(IconError::NotPng)));
    }
}
