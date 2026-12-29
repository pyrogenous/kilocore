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

/// Precomputed status response.
pub struct StatusCache {
    /// `{"version":{"name":"...","protocol":`
    prefix: String,
    /// `},"players":...,"description":...}`
    suffix: String,
    /// Full packet when the protocol number is fixed (config protocol >= 0).
    fixed_packet: Option<Vec<u8>>,
    /// Legacy (pre-1.7) ping reply, already framed.
    legacy_packet: Vec<u8>,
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
        let mut players = Map::new();
        players.insert("max".into(), json!(cfg.max_players));
        players.insert("online".into(), json!(cfg.online_players));
        if !sample.is_empty() {
            players.insert("sample".into(), Value::Array(sample));
        }

        let mut rest = Map::new();
        rest.insert("players".into(), Value::Object(players));
        rest.insert("description".into(), description);
        if let Some(icon) = &icon {
            rest.insert("favicon".into(), Value::String(icon.clone()));
        }
        rest.insert("enforcesSecureChat".into(), Value::Bool(false));

        let rest_json = serde_json::to_string(&Value::Object(rest))?;
        let name_json = serde_json::to_string(&cfg.version_name)?;
        let prefix = format!(r#"{{"version":{{"name":{name_json},"protocol":"#);
        // rest_json is "{...}": drop its opening brace and join with a comma.
        let suffix = format!("}},{}", &rest_json[1..]);

        let mut cache = Self {
            prefix,
            suffix,
            fixed_packet: None,
            legacy_packet: Vec::new(),
            has_icon: icon.is_some(),
        };
        if cfg.protocol >= 0 {
            cache.fixed_packet = Some(cache.render(cfg.protocol));
        }
        let motd_plain = match &cfg.motd_json {
            Some(_) => String::from("kilocore"),
            None => text::plain(&cfg.motd.join(" ")),
        };
        cache.legacy_packet = legacy_kick(
            127,
            &cfg.version_name,
            &motd_plain,
            cfg.online_players,
            cfg.max_players,
        );
        Ok(cache)
    }

    fn render(&self, protocol: i32) -> Vec<u8> {
        let digits = protocol.to_string();
        let len = self.prefix.len() + digits.len() + self.suffix.len();
        let mut w = PacketWriter::new(packets::STATUS_ID, len + varint::MAX_VARINT_LEN);
        w.varint(len as i32)
            .bytes(self.prefix.as_bytes())
            .bytes(digits.as_bytes())
            .bytes(self.suffix.as_bytes());
        w.finish()
    }

    /// Status Response packet for a client speaking `client_protocol`.
    pub fn response_for(&self, client_protocol: i32) -> std::borrow::Cow<'_, [u8]> {
        match &self.fixed_packet {
            Some(p) => std::borrow::Cow::Borrowed(p),
            None => std::borrow::Cow::Owned(self.render(client_protocol)),
        }
    }

    pub fn legacy_response(&self) -> &[u8] {
        &self.legacy_packet
    }

    /// The JSON as a client would receive it (for logging/tests).
    #[cfg(test)]
    pub fn json_for(&self, protocol: i32) -> String {
        format!("{}{}{}", self.prefix, protocol, self.suffix)
    }
}

/// Legacy 1.4–1.6 server list reply: `0xFF`, UTF-16 length, UTF-16BE payload.
fn legacy_kick(protocol: i32, version: &str, motd: &str, online: i32, max: i32) -> Vec<u8> {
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

    fn cfg(protocol: i32) -> Status {
        Status {
            version_name: "kilo \"1\"".into(),
            protocol,
            max_players: 20,
            online_players: 3,
            player_sample: vec!["Steve".into()],
            motd: vec!["&aHi".into()],
            motd_json: None,
            icon: None,
        }
    }

    #[test]
    fn json_is_valid_and_spliced() {
        let c = StatusCache::build(&cfg(-1)).unwrap();
        let v: Value = serde_json::from_str(&c.json_for(770)).unwrap();
        assert_eq!(v["version"]["protocol"], 770);
        assert_eq!(v["version"]["name"], "kilo \"1\"");
        assert_eq!(v["players"]["online"], 3);
        assert_eq!(v["description"]["color"], "green");
    }

    #[test]
    fn packet_matches_generic_encoder() {
        let c = StatusCache::build(&cfg(-1)).unwrap();
        assert_eq!(
            &*c.response_for(770),
            &packets::status_response(&c.json_for(770))[..]
        );
        let fixed = StatusCache::build(&cfg(5)).unwrap();
        assert_eq!(
            &*fixed.response_for(999),
            &packets::status_response(&fixed.json_for(5))[..]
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
