//! `server.toml` configuration. A default file is written on first start.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::{fs, io};

pub const DEFAULT_CONFIG: &str = r##"# kilocore configuration

[network]
# Address and port to listen on.
bind = "0.0.0.0:25565"
# Connections above this are dropped immediately.
max_connections = 1024
# A client must finish handshake + status/ping within this time.
handshake_timeout_ms = 5000
# 1 = single-threaded runtime (lowest overhead). 0 = one worker per CPU core.
worker_threads = 1

[status]
# Shown next to the ping bars when the client's version does not match.
version_name = "kilocore 0.1"
# Protocol number to advertise. -1 echoes the client's own protocol, so every
# client sees the server as compatible.
protocol = -1
max_players = 20
online_players = 0
# Names shown when hovering the player count. Empty = no hover list.
player_sample = []

# MOTD: one or two lines. Formatting codes use '&':
#   &0-&9 &a-&f  colors        &l bold  &o italic  &n underline
#   &m strikethrough  &k obfuscated  &r reset  &#RRGGBB hex color (1.16+)
#   && literal '&'
# Gradients (1.16+): <gradient:#ff5555:#5555ff>text</gradient>
#   two or more stops, each #RGB, #RRGGBB or a color name (gold, aqua, ...);
#   & format codes still work inside, e.g. "&l<gradient:gold:yellow:gold>Bold shine</gradient>"
motd = ["KC Powered Minecraft Server"]
# motd = ["<gradient:#00c6ff:#0072ff>KC Powered Minecraft Server</gradient>", "&7lightweight, written in Rust"]

# Optional: a raw JSON text component; when set it replaces `motd`.
# motd_json = '{"text":"Hello","color":"gold"}'

# Server icon: a 64x64 PNG, path relative to this file. A missing file means no icon.
icon = "server-icon.png"

[login]
# Shown to clients that try to join (login is a later milestone).
disconnect_message = "&cThis server only answers pings for now."

[update]
# Look for a newer release on GitHub at startup and then every check_interval_hours
# (0 = only at startup). A new version is announced in the log; nothing is installed
# until you stop the server and run `kilocore update`.
check = true
check_interval_hours = 24
# Also consider pre-releases (e.g. 0.3.0-rc.1).
prereleases = false
"##;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub network: Network,
    pub status: Status,
    pub login: Login,
    #[serde(default)]
    pub update: Update,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub bind: String,
    pub max_connections: usize,
    pub handshake_timeout_ms: u64,
    pub worker_threads: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub version_name: String,
    pub protocol: i32,
    pub max_players: i32,
    pub online_players: i32,
    #[serde(default)]
    pub player_sample: Vec<String>,
    #[serde(default)]
    pub motd: Vec<String>,
    pub motd_json: Option<String>,
    pub icon: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub disconnect_message: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Update {
    pub check: bool,
    pub check_interval_hours: u64,
    pub prereleases: bool,
}

impl Default for Update {
    fn default() -> Self {
        Self {
            check: true,
            check_interval_hours: 24,
            prereleases: false,
        }
    }
}

impl Config {
    /// Loads `path`, creating it with defaults if it does not exist.
    /// Relative paths inside the config (the icon) are resolved against its directory.
    pub fn load_or_create(path: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::write(path, DEFAULT_CONFIG)?;
                tracing::info!("wrote default config to {}", path.display());
                DEFAULT_CONFIG.to_owned()
            }
            Err(e) => return Err(e),
        };
        let mut cfg: Config =
            toml::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if let Some(icon) = &cfg.status.icon
            && icon.is_relative()
        {
            let base = path.parent().unwrap_or(Path::new("."));
            cfg.status.icon = Some(base.join(icon));
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses() {
        let cfg: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert_eq!(cfg.network.bind, "0.0.0.0:25565");
        assert_eq!(cfg.status.motd, ["KC Powered Minecraft Server"]);
        assert!(cfg.update.check);
    }

    #[test]
    fn update_section_is_optional() {
        let without: String = DEFAULT_CONFIG.split("[update]").next().unwrap().into();
        let cfg: Config = toml::from_str(&without).unwrap();
        assert!(cfg.update.check);
        assert_eq!(cfg.update.check_interval_hours, 24);
    }
}
