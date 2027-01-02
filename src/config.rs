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
# Players who can be in the world at once; the next one is turned away.
# The list shows this number and how many are really online.
max_players = 20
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
# Verify players against Mojang's session servers (genuine accounts only).
# false = offline mode: anyone can join with any name, UUIDs derived from the name.
online_mode = true
# Packets of at least this many bytes are zlib-compressed. -1 disables compression.
compression_threshold = 256
# A client must finish login and configuration within this time.
timeout_ms = 30000
# Shown to players whose version can log in but not enter the world yet
# (1.20.5 to 1.21.11): they are disconnected after configuration.
disconnect_message = "&eThis server needs Minecraft 26.1 or newer to join the world."

[world]
# "noise": natural terrain with biomes, caves, ores and trees.
# "flat": bedrock, two layers of dirt and one of grass.
generator = "noise"
# The same seed always makes the same terrain. A number, or a text in quotes.
# Generator and seed are for new worlds: one that exists keeps its own.
seed = 0
# The world's folder, relative to this file, in the format of Minecraft 26.3.
# Without one, a new world is made.
folder = "world"
# Changes are saved this often, and when the server stops.
save_interval_minutes = 5
# Chunks sent around the player, in each direction (2 to 32).
view_distance = 6
# For players who come for the first time: survival, creative, adventure or spectator.
game_mode = "creative"
# Names of players who may use /gamemode, besides those made operators with the
# console command op. With online_mode = false anyone can join
# under these names.
operators = []
# Keep-Alive packets are sent this often; a client that does not answer within
# keep_alive_timeout_ms is disconnected.
keep_alive_interval_ms = 10000
keep_alive_timeout_ms = 30000

[features]
# What the server does. "vanilla" switches everything on that Kilocore can do, "lobby"
# everything off but chat. What is off loads nothing and costs no memory.
preset = "vanilla"
# Single switches go over the preset: take away the # and choose true or false.
# Breaking and placing blocks, doors and other things that react to a click.
# building = true
# Items on the ground: from broken blocks, mobs, and what players throw.
# item_drops = true
# Getting hungry, eating, and healing on a full stomach. Without it, health
# comes back slowly by itself.
# hunger = true
# Damage from falling, drowning, lava, fire and cactuses.
# damage = true
# Players can hurt each other.
# pvp = true
# Crafting, in the inventory and at tables, and smithing tables.
# crafting = true
# Chests, barrels, hoppers, furnaces and everything else that holds items.
# containers = true
# Animals and villagers.
# animals = true
# Zombies, skeletons, creepers and the like, and damage from them.
# monsters = true
# The sun moves. Without it, it is always noon.
# day_night = true
# Villages, temples, shipwrecks and so on, in new land. They are read from the
# game's own file: see docs/guide/structures.md.
# structures = true
# Caves and ravines, in new land.
# caves = true
# Ores and other stone in the ground, in new land.
# ores = true
# Trees, flowers and grass, in new land.
# plants = true
# Chat messages between players. Commands always work.
# chat = true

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
    pub world: World,
    #[serde(default)]
    pub features: Features,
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
    /// Until 0.2 the number of players to pretend; the real count replaced it.
    pub online_players: Option<i32>,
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
    #[serde(default = "default_true", alias = "online-mode")]
    pub online_mode: bool,
    #[serde(default = "default_compression_threshold")]
    pub compression_threshold: i32,
    #[serde(default = "default_login_timeout_ms")]
    pub timeout_ms: u64,
    /// Base URL of the session server (for proxies and tests).
    #[serde(default = "default_session_server")]
    pub session_server: String,
    pub disconnect_message: String,
}

fn default_true() -> bool {
    true
}

fn default_compression_threshold() -> i32 {
    256
}

fn default_login_timeout_ms() -> u64 {
    30_000
}

fn default_session_server() -> String {
    "https://sessionserver.mojang.com".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Generator {
    Noise,
    Flat,
}

/// A number, or a text that becomes one the way the game does it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "RawSeed")]
pub struct Seed(pub i64);

#[derive(Deserialize)]
#[serde(untagged)]
enum RawSeed {
    Number(i64),
    Text(String),
}

impl From<RawSeed> for Seed {
    fn from(raw: RawSeed) -> Self {
        Self(match raw {
            RawSeed::Number(n) => n,
            RawSeed::Text(t) => t.trim().parse().unwrap_or_else(|_| {
                // Java's String.hashCode.
                let hash = t.trim().encode_utf16();
                hash.fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32)) as i64
            }),
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct World {
    pub generator: Generator,
    pub seed: Seed,
    pub folder: PathBuf,
    pub save_interval_minutes: u64,
    pub operators: Vec<String>,
    pub view_distance: u8,
    pub game_mode: GameMode,
    pub keep_alive_interval_ms: u64,
    pub keep_alive_timeout_ms: u64,
    /// From the section of its own.
    #[serde(skip)]
    pub features: Features,
}

impl Default for World {
    fn default() -> Self {
        Self {
            generator: Generator::Noise,
            seed: Seed(0),
            folder: "world".into(),
            save_interval_minutes: 5,
            operators: Vec::new(),
            view_distance: 6,
            game_mode: GameMode::Creative,
            keep_alive_interval_ms: 10_000,
            keep_alive_timeout_ms: 30_000,
            features: Features::default(),
        }
    }
}

impl World {
    /// The view distance clamped to what the client accepts.
    pub fn view_distance(&self) -> i32 {
        self.view_distance.clamp(2, 32) as i32
    }
}

/// Which parts of the game are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "RawFeatures")]
pub struct Features {
    /// Breaking and placing blocks, doors and other things that react to a click.
    pub building: bool,
    /// Items on the ground: from broken blocks, mobs, and what players throw.
    pub item_drops: bool,
    /// Getting hungry, eating, and healing on a full stomach. Without it, health comes back slowly by itself.
    pub hunger: bool,
    /// Damage from falling, drowning, lava, fire and cactuses.
    pub damage: bool,
    /// Players can hurt each other.
    pub pvp: bool,
    /// Crafting, in the inventory and at tables, and smithing tables.
    pub crafting: bool,
    /// Chests, barrels, hoppers, furnaces and everything else that holds items.
    pub containers: bool,
    /// Animals and villagers.
    pub animals: bool,
    /// Zombies, skeletons, creepers and the like, and damage from them.
    pub monsters: bool,
    /// The sun moves. Without it, it is always noon.
    pub day_night: bool,
    /// Villages, temples, shipwrecks and so on, in new land. They are read from the game's own file: see docs/guide/structures.md.
    pub structures: bool,
    /// Caves and ravines, in new land.
    pub caves: bool,
    /// Ores and other stone in the ground, in new land.
    pub ores: bool,
    /// Trees, flowers and grass, in new land.
    pub plants: bool,
    /// Chat messages between players. Commands always work.
    pub chat: bool,
}

impl Features {
    pub const VANILLA: Self = Self {
        building: true,
        item_drops: true,
        hunger: true,
        damage: true,
        pvp: true,
        crafting: true,
        containers: true,
        animals: true,
        monsters: true,
        day_night: true,
        structures: true,
        caves: true,
        ores: true,
        plants: true,
        chat: true,
    };

    pub const LOBBY: Self = Self {
        building: false,
        item_drops: false,
        hunger: false,
        damage: false,
        pvp: false,
        crafting: false,
        containers: false,
        animals: false,
        monsters: false,
        day_night: false,
        structures: false,
        caves: false,
        ores: false,
        plants: false,
        chat: true,
    };

    /// Everything that only happens when a player does something: no land of its own,
    /// no mobs, no sun.
    #[cfg(test)]
    pub const QUIET: Self = Self {
        animals: false,
        monsters: false,
        day_night: false,
        structures: false,
        ..Self::VANILLA
    };

    pub fn mobs(self) -> bool {
        self.animals || self.monsters
    }
}

impl Default for Features {
    fn default() -> Self {
        Self::VANILLA
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Preset {
    #[default]
    Vanilla,
    Lobby,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFeatures {
    #[serde(default)]
    preset: Preset,
    building: Option<bool>,
    item_drops: Option<bool>,
    hunger: Option<bool>,
    damage: Option<bool>,
    pvp: Option<bool>,
    crafting: Option<bool>,
    containers: Option<bool>,
    animals: Option<bool>,
    monsters: Option<bool>,
    day_night: Option<bool>,
    structures: Option<bool>,
    caves: Option<bool>,
    ores: Option<bool>,
    plants: Option<bool>,
    chat: Option<bool>,
}

impl From<RawFeatures> for Features {
    fn from(f: RawFeatures) -> Self {
        let base = match f.preset {
            Preset::Vanilla => Self::VANILLA,
            Preset::Lobby => Self::LOBBY,
        };
        Self {
            building: f.building.unwrap_or(base.building),
            item_drops: f.item_drops.unwrap_or(base.item_drops),
            hunger: f.hunger.unwrap_or(base.hunger),
            damage: f.damage.unwrap_or(base.damage),
            pvp: f.pvp.unwrap_or(base.pvp),
            crafting: f.crafting.unwrap_or(base.crafting),
            containers: f.containers.unwrap_or(base.containers),
            animals: f.animals.unwrap_or(base.animals),
            monsters: f.monsters.unwrap_or(base.monsters),
            day_night: f.day_night.unwrap_or(base.day_night),
            structures: f.structures.unwrap_or(base.structures),
            caves: f.caves.unwrap_or(base.caves),
            ores: f.ores.unwrap_or(base.ores),
            plants: f.plants.unwrap_or(base.plants),
            chat: f.chat.unwrap_or(base.chat),
        }
    }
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
    /// Relative paths inside the config (the icon, the world) are resolved against its directory.
    pub fn load_or_create(path: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Every new server gets its own world.
                let mut seed = [0; 8];
                let text = match getrandom::fill(&mut seed) {
                    Ok(()) => DEFAULT_CONFIG.replacen(
                        "seed = 0",
                        &format!("seed = {}", i64::from_ne_bytes(seed)),
                        1,
                    ),
                    Err(_) => DEFAULT_CONFIG.to_owned(),
                };
                fs::write(path, &text)?;
                tracing::info!("wrote default config to {}", path.display());
                text
            }
            Err(e) => return Err(e),
        };
        let mut cfg: Config =
            toml::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if cfg.status.online_players.is_some() {
            tracing::info!("online_players is no longer used: the list shows the real count");
        }
        // An absolute path stays as it is.
        let base = path.parent().unwrap_or(Path::new("."));
        cfg.status.icon = cfg.status.icon.map(|icon| base.join(icon));
        cfg.world.folder = base.join(&cfg.world.folder);
        cfg.world.features = cfg.features;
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
        assert!(cfg.login.online_mode);
        assert_eq!(cfg.login.compression_threshold, 256);
        assert_eq!(cfg.world.view_distance(), 6);
        assert_eq!(cfg.world.game_mode, GameMode::Creative);
        assert_eq!(
            (cfg.world.generator, cfg.world.seed),
            (Generator::Noise, Seed(0))
        );
        assert!(cfg.world.operators.is_empty());
        assert_eq!(
            (cfg.status.max_players, cfg.status.online_players),
            (20, None)
        );
    }

    #[test]
    fn world_section_is_optional_and_clamped() {
        let without = DEFAULT_CONFIG.replace("[world]", "[unused]");
        let without: String =
            without.split("[unused]").next().unwrap().to_owned() + "[update]\ncheck = false\n";
        let cfg: Config = toml::from_str(&without).unwrap();
        assert_eq!(cfg.world.view_distance(), 6);
        let far: World = toml::from_str("view_distance = 200\ngame_mode = \"spectator\"").unwrap();
        assert_eq!(far.view_distance(), 32);
        let flat: World = toml::from_str("generator = \"flat\"\nseed = -5").unwrap();
        assert_eq!((flat.generator, flat.seed), (Generator::Flat, Seed(-5)));
        let seed = |s: &str| toml::from_str::<World>(s).unwrap().seed.0;
        assert_eq!(seed("seed = \"North Carolina\""), -343_522_682);
        assert_eq!(
            seed("seed = \" -4172144997902289642 \""),
            -4_172_144_997_902_289_642
        );
        assert!(toml::from_str::<World>("generator = \"void\"").is_err());
        assert_eq!(far.game_mode, GameMode::Spectator);
        assert!(toml::from_str::<World>("game_mode = \"god\"").is_err());
    }

    #[test]
    fn m1_login_section_still_loads() {
        let old = "[network]\nbind = \"x\"\nmax_connections = 1\nhandshake_timeout_ms = 1\nworker_threads = 1\n\
                   [status]\nversion_name = \"v\"\nprotocol = -1\nmax_players = 1\nonline_players = 0\n\
                   [login]\ndisconnect_message = \"bye\"\n";
        let cfg: Config = toml::from_str(old).unwrap();
        assert!(cfg.login.online_mode);
        assert_eq!(cfg.login.timeout_ms, 30_000);
        let alias: Login =
            toml::from_str("online-mode = false\ndisconnect_message = \"x\"").unwrap();
        assert!(!alias.online_mode);
    }

    #[test]
    fn features_start_from_a_preset() {
        let read = |s: &str| toml::from_str::<Features>(s);
        assert_eq!(read("").unwrap(), Features::VANILLA);
        assert_eq!(read("preset = \"lobby\"").unwrap(), Features::LOBBY);
        let some = read("preset = \"lobby\"\npvp = true\nchat = false").unwrap();
        let wanted = Features {
            pvp: true,
            chat: false,
            ..Features::LOBBY
        };
        assert_eq!(some, wanted);
        assert!(!read("crafting = false").unwrap().crafting);
        assert!(read("flying_pigs = true").is_err());
        // Every switch is in the default file, and works there.
        let switches = "building item_drops hunger damage pvp crafting containers animals monsters day_night structures caves ores plants chat";
        for name in switches.split(' ') {
            let on = format!("# {name} = true");
            assert_eq!(DEFAULT_CONFIG.matches(&on).count(), 1, "{name}");
            let off = DEFAULT_CONFIG.replace(&on, &format!("{name} = false"));
            let cfg: Config = toml::from_str(&off).unwrap();
            assert_ne!(cfg.features, Features::VANILLA, "{name}");
        }
    }

    #[test]
    fn update_section_is_optional() {
        let without: String = DEFAULT_CONFIG.split("[update]").next().unwrap().into();
        let cfg: Config = toml::from_str(&without).unwrap();
        assert!(cfg.update.check);
        assert_eq!(cfg.update.check_interval_hours, 24);
    }
}
