//! Worlds on disk, in the format of Minecraft 26.3: the game can open what Kilocore
//! saves, and the other way round.
//!
//! ```text
//! world/level.dat                                   name, spawn, time
//! world/session.lock                                held while a server uses the world
//! world/players/data/<uuid>.dat                     players
//! world/data/minecraft/world_gen_settings.dat       seed and kind of terrain
//! world/data/kilocore/{items,operators}.dat         items on the ground, operators
//! world/dimensions/minecraft/overworld/region/      chunks
//! world/dimensions/minecraft/overworld/entities/    animals, monsters, villagers
//! world/data/minecraft/world_clocks.dat             time of day
//! ```
//!
//! Only chunks that someone changed are saved; the others come out of the seed again.
//! Files are replaced as a whole or, for chunks, written next to the old data, so a
//! crash at any moment leaves the last complete version.

pub mod chunk;
pub mod nbt;
mod player;
mod region;

pub use player::{PlayerData, item_tag, read_item};

use crate::entities::SavedItem;
use crate::world::{Chunk, ChunkPos};
use nbt::{Compound, Tag};
use region::{Regions, pack, unpack, write_safely};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Minecraft 26.3.
pub const DATA_VERSION: i32 = 5023;
pub const VERSION_NAME: &str = "26.3";
/// The version of the region files, the same for many years.
const ANVIL: i32 = 19133;
/// Chunks written at once.
const BATCH: usize = 64;
/// Without a disk, players whose belongings are kept until the server stops.
const KEEP_IN_MEMORY: usize = 256;

const LEVEL: &str = "level.dat";
const GENERATION: &str = "data/minecraft/world_gen_settings.dat";
const ITEMS: &str = "data/kilocore/items.dat";
const OPERATORS: &str = "data/kilocore/operators.dat";
const REGIONS: &str = "dimensions/minecraft/overworld/region";
const PLAYERS: &str = "players/data";
const ENTITIES: &str = "dimensions/minecraft/overworld/entities";
const CLOCKS: &str = "data/minecraft/world_clocks.dat";
const OVERWORLD: &str = "minecraft:overworld";

/// What decides how new chunks look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terrain {
    pub seed: i64,
    pub land: Land,
    pub structures: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Land {
    Natural,
    Flat,
    /// Nothing at all: maps that someone built are often like this.
    Void,
}

/// The parts of a world from elsewhere that are written anew.
pub struct Imported {
    pub name: String,
    pub terrain: Terrain,
    pub spawn: Option<[i32; 3]>,
    /// How long it was played.
    pub ticks: i64,
    pub time: Option<i64>,
}

impl Imported {
    pub fn write(&self, dir: &Path) -> io::Result<()> {
        write(&dir.join(GENERATION), &self.terrain.encode())?;
        if let Some(time) = self.time {
            let clock = Compound::default().with("total_ticks", time);
            let clocks = Compound::default().with(OVERWORLD, clock);
            write(&dir.join(CLOCKS), &data_file(clocks))?;
        }
        let mut level = new_level();
        let mut data = level.compound("Data").cloned().unwrap_or_default();
        data.set("LevelName", self.name.as_str());
        data.set("Time", self.ticks);
        if let Some(pos) = self.spawn {
            set_spawn(&mut data, pos);
        }
        level.set("Data", data);
        write(&dir.join(LEVEL), &level)
    }

    /// Adds a player who has no file yet.
    pub fn write_player(&self, dir: &Path, uuid: u128, c: &Compound) -> io::Result<()> {
        let path = player_file(dir, uuid);
        if path.exists() {
            return Ok(());
        }
        write(&path, c)
    }
}

fn set_spawn(data: &mut Compound, pos: [i32; 3]) {
    let spawn = Compound::default()
        .with("dimension", OVERWORLD)
        .with("pos", pos.to_vec())
        .with("yaw", 0.0f32)
        .with("pitch", 0.0f32);
    data.set("spawn", spawn);
    data.set("initialized", true);
}

struct Disk {
    dir: PathBuf,
    /// Released when the file is closed.
    _lock: File,
    chunks: Mutex<Regions>,
    entities: Mutex<Regions>,
}

/// Where a world is kept. Without a folder nothing outlives the server.
#[derive(Default)]
pub struct Save {
    disk: Option<Disk>,
    /// Players not written yet, the latest last.
    players: Mutex<VecDeque<(u128, PlayerData)>>,
    mobs: Mutex<Waiting>,
}

/// Mobs that are not written yet, by chunk.
#[derive(Default)]
struct Waiting {
    /// All there are in a chunk, whatever the disk says.
    all: HashMap<ChunkPos, Vec<Compound>>,
    /// Some that walked into a chunk nobody saw.
    more: HashMap<ChunkPos, Vec<Compound>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The state behind these locks is valid after every statement.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn error(e: impl Into<String>) -> io::Error {
    io::Error::other(e.into())
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A file that may not be there.
pub fn read_file(path: &Path) -> io::Result<Option<Compound>> {
    match fs::read(path) {
        Ok(b) => Compound::from_gzip(&b)
            .map(Some)
            .map_err(|e| error(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(format!("{}: {e}", path.display()))),
    }
}

/// The same, or the version before if it is damaged.
fn read_or_old(path: &Path) -> io::Result<Option<Compound>> {
    let first = match read_file(path) {
        Ok(Some(c)) => return Ok(Some(c)),
        other => other,
    };
    match read_file(&old(path)) {
        Ok(Some(c)) => {
            tracing::error!("{} is damaged; using the version before", path.display());
            Ok(Some(c))
        }
        _ => first,
    }
}

fn old(path: &Path) -> PathBuf {
    path.with_extension("dat_old")
}

fn write(path: &Path, c: &Compound) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    write_safely(path, &c.to_gzip()).map_err(|e| error(format!("{}: {e}", path.display())))
}

/// Writes a file and keeps the version before.
fn write_keeping_old(path: &Path, c: &Compound) -> io::Result<()> {
    match fs::copy(path, old(path)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    write(path, c)
}

/// Files in `data` have their content one level down.
fn data_file(data: Compound) -> Compound {
    Compound::default()
        .with("data", data)
        .with("DataVersion", DATA_VERSION)
}

impl Terrain {
    fn encode(self) -> Compound {
        let preset = |name: &str, biomes: Compound| {
            Compound::default()
                .with("type", format!("minecraft:{name}"))
                .with(
                    "generator",
                    Compound::default()
                        .with("type", "minecraft:noise")
                        .with(
                            "settings",
                            format!("minecraft:{}", name.replace("the_", "")),
                        )
                        .with("biome_source", biomes),
                )
        };
        let many = |name: &str| {
            Compound::default()
                .with("type", "minecraft:multi_noise")
                .with("preset", name)
        };
        let overworld = if self.land != Land::Natural {
            let layer = |block: &str, height: i32| {
                Tag::from(
                    Compound::default()
                        .with("block", block)
                        .with("height", height),
                )
            };
            let layers = match self.land {
                Land::Void => vec![layer("minecraft:air", 1)],
                _ => vec![
                    layer("minecraft:bedrock", 1),
                    layer("minecraft:dirt", 2),
                    layer("minecraft:grass_block", 1),
                ],
            };
            let settings = Compound::default()
                .with("biome", "minecraft:plains")
                .with("features", false)
                .with("lakes", false)
                .with("structure_overrides", Vec::<Tag>::new())
                .with("layers", layers);
            Compound::default()
                .with("type", "minecraft:overworld")
                .with(
                    "generator",
                    Compound::default()
                        .with("type", "minecraft:flat")
                        .with("settings", settings),
                )
        } else {
            preset("overworld", many("minecraft:overworld"))
        };
        let end = Compound::default().with("type", "minecraft:the_end");
        data_file(
            Compound::default()
                .with("seed", self.seed)
                .with("generate_structures", self.structures)
                .with("bonus_chest", false)
                .with(
                    "dimensions",
                    Compound::default()
                        .with("minecraft:overworld", overworld)
                        .with(
                            "minecraft:the_nether",
                            preset("the_nether", many("minecraft:nether")),
                        )
                        .with("minecraft:the_end", preset("the_end", end)),
                ),
        )
    }

    fn decode(c: &Compound) -> io::Result<Self> {
        let data = c.compound("data").ok_or_else(|| error("no settings"))?;
        let generator = data
            .compound("dimensions")
            .and_then(|d| d.compound("minecraft:overworld"))
            .and_then(|d| d.compound("generator"));
        let kind = generator.and_then(|g| g.str("type")).unwrap_or_default();
        let settings = generator.and_then(|g| g.str("settings"));
        let land = match (kind, settings) {
            ("minecraft:noise", Some("minecraft:overworld")) => Land::Natural,
            ("minecraft:flat", _) => {
                let settings = generator.and_then(|g| g.compound("settings"));
                let layers = settings.and_then(|s| s.list("layers")).unwrap_or_default();
                let air =
                    |l: &Tag| l.compound().and_then(|l| l.str("block")) == Some("minecraft:air");
                if layers.iter().all(air) {
                    Land::Void
                } else {
                    Land::Flat
                }
            }
            _ => {
                return Err(error(
                    "only default and superflat worlds are supported; kilocore import can \
                     take over others",
                ));
            }
        };
        Ok(Self {
            seed: data.int("seed").ok_or_else(|| error("no seed"))?,
            land,
            structures: data.int("generate_structures") != Some(0),
        })
    }
}

impl Save {
    /// Opens the world in a folder, or makes one there. An existing world keeps its
    /// own terrain, whatever `new` says.
    pub fn open(dir: &Path, new: Terrain) -> io::Result<(Self, Terrain)> {
        fs::create_dir_all(dir)?;
        let mut lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("session.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(error("another server is using this world"));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
        lock.write_all("☃".as_bytes())?; // what the game writes

        let level = read_or_old(&dir.join(LEVEL))?;
        let terrain = match &level {
            Some(level) => {
                let data = level.compound("Data");
                match data.and_then(|d| d.int("DataVersion")) {
                    Some(v) if v == DATA_VERSION as i64 => {}
                    Some(v) if v > DATA_VERSION as i64 => {
                        return Err(error("it was saved by a newer version of Minecraft"));
                    }
                    _ => {
                        return Err(error(format!(
                            "it was saved by an older version of Minecraft than {VERSION_NAME}; \
                             use kilocore import"
                        )));
                    }
                }
                let settings = read_file(&dir.join(GENERATION))?;
                Terrain::decode(
                    &settings.ok_or_else(|| error(format!("{GENERATION} is missing")))?,
                )?
            }
            None => {
                // The level comes last: without it, all of this is done again.
                write(&dir.join(GENERATION), &new.encode())?;
                write(&dir.join(LEVEL), &new_level())?;
                new
            }
        };
        let save = Self {
            disk: Some(Disk {
                dir: dir.to_owned(),
                _lock: lock,
                chunks: Mutex::new(Regions::new(dir.join(REGIONS))),
                entities: Mutex::new(Regions::new(dir.join(ENTITIES))),
            }),
            players: Mutex::default(),
            mobs: Mutex::default(),
        };
        Ok((save, terrain))
    }

    pub fn on_disk(&self) -> bool {
        self.disk.is_some()
    }

    /// Whether the chunk was ever saved. `None` if that cannot be said without waiting.
    pub fn has_chunk(&self, at: ChunkPos) -> Option<bool> {
        let Some(disk) = &self.disk else {
            return Some(false);
        };
        let mut regions = disk.chunks.try_lock().ok()?;
        // Errors show up when it is read.
        Some(regions.contains(at).unwrap_or(true))
    }

    fn read_chunk(disk: &Disk, at: ChunkPos) -> io::Result<Option<Compound>> {
        Self::read_from(&disk.chunks, at)
    }

    fn read_from(regions: &Mutex<Regions>, at: ChunkPos) -> io::Result<Option<Compound>> {
        let Some((kind, data)) = lock(regions).read(at)? else {
            return Ok(None);
        };
        Compound::from_bytes(&unpack(kind, data)?).map(Some)
    }

    /// The chunk, if it was saved.
    pub fn load_chunk(&self, at: ChunkPos) -> Option<Chunk> {
        let disk = self.disk.as_ref()?;
        let result = Self::read_chunk(disk, at).and_then(|c| match c {
            Some(c) if chunk::is_full(&c) => chunk::decode(&c).map(Some),
            _ => Ok(None),
        });
        result.unwrap_or_else(|e| {
            tracing::error!(
                "chunk {}, {} cannot be read and is generated again: {e}",
                at.0,
                at.1
            );
            if let Err(e) = lock(&disk.chunks).keep_damaged(at) {
                tracing::error!("could not copy the damaged region file: {e}");
            }
            None
        })
    }

    /// Writes chunks. Calls `done` for those that are safe.
    pub fn save_chunks<'a>(
        &self,
        chunks: impl IntoIterator<Item = (ChunkPos, &'a Chunk)>,
        mut done: impl FnMut(&[ChunkPos]),
    ) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        let time = now() / 50;
        let mut chunks = chunks.into_iter().peekable();
        while chunks.peek().is_some() {
            let batch: Vec<_> = chunks
                .by_ref()
                .take(BATCH)
                .map(|(at, c)| {
                    let old = Self::read_chunk(disk, at).unwrap_or(None);
                    (at, pack(&chunk::encode(c, at, old, time).to_bytes()))
                })
                .collect();
            lock(&disk.chunks).write(&batch)?;
            done(&batch.iter().map(|(at, _)| *at).collect::<Vec<_>>());
        }
        Ok(())
    }

    /// The entities of a chunk if that does not need the disk. They are the caller's
    /// now, until [`Self::keep_mobs`].
    pub fn mobs_in_memory(&self, at: ChunkPos) -> Option<Vec<Compound>> {
        let mut waiting = lock(&self.mobs);
        let mut list = match waiting.all.remove(&at) {
            Some(list) => list,
            None => {
                if let Some(disk) = &self.disk
                    && disk.entities.try_lock().ok()?.contains(at).unwrap_or(true)
                {
                    return None;
                }
                Vec::new()
            }
        };
        list.extend(waiting.more.remove(&at).unwrap_or_default());
        Some(list)
    }

    /// The same for those on disk. Takes a moment.
    pub fn load_mobs(&self, at: ChunkPos) -> Vec<Compound> {
        let from_disk = || {
            let c = Self::read_from(&self.disk.as_ref()?.entities, at);
            let c = c.unwrap_or_else(|e| {
                tracing::error!("the mobs of chunk {}, {} are lost: {e}", at.0, at.1);
                None
            })?;
            let list = c.list("Entities")?.iter();
            Some(list.filter_map(|t| t.compound().cloned()).collect())
        };
        // Not while one of the two is being written.
        let known = lock(&self.mobs).all.remove(&at);
        let mut list: Vec<Compound> = known.or_else(from_disk).unwrap_or_default();
        list.extend(lock(&self.mobs).more.remove(&at).unwrap_or_default());
        list
    }

    /// Remembers the entities of a chunk until the next [`Self::save_mobs`].
    pub fn keep_mobs(&self, at: ChunkPos, list: Vec<Compound>) {
        let mut waiting = lock(&self.mobs);
        let on_disk = || match &self.disk {
            Some(d) => lock(&d.entities).contains(at).unwrap_or(true),
            None => false,
        };
        if !list.is_empty() || on_disk() {
            waiting.all.insert(at, list);
        } else {
            waiting.all.remove(&at);
        }
    }

    /// Remembers one that went into a chunk whose others are not in memory.
    pub fn add_mob(&self, at: ChunkPos, mob: Compound) {
        let mut waiting = lock(&self.mobs);
        match waiting.all.get_mut(&at) {
            Some(list) => list.push(mob),
            None => waiting.more.entry(at).or_default().push(mob),
        }
    }

    pub fn save_mobs(&self) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        let more: Vec<ChunkPos> = lock(&self.mobs).more.keys().copied().collect();
        for at in more {
            let list = self.load_mobs(at);
            self.keep_mobs(at, list);
        }
        let all: Vec<_> = (lock(&self.mobs).all.iter())
            .map(|(at, list)| (*at, list.clone()))
            .collect();
        for batch in all.chunks(BATCH) {
            let packed: Vec<_> = (batch.iter())
                .map(|(at, list)| {
                    let list: Vec<Tag> = list.iter().cloned().map(Tag::from).collect();
                    let c = Compound::default()
                        .with("DataVersion", DATA_VERSION)
                        .with("Position", vec![at.0, at.1])
                        .with("Entities", list);
                    (*at, pack(&c.to_bytes()))
                })
                .collect();
            lock(&disk.entities).write(&packed)?;
            let mut waiting = lock(&self.mobs);
            for (at, list) in batch {
                if waiting.all.get(at) == Some(list) {
                    waiting.all.remove(at);
                }
            }
        }
        Ok(())
    }

    /// Ticks since the first morning.
    pub fn time(&self) -> i64 {
        let read = || {
            let c = read_file(&self.disk.as_ref()?.dir.join(CLOCKS)).ok()??;
            c.compound("data")?.compound(OVERWORLD)?.int("total_ticks")
        };
        read().unwrap_or(0)
    }

    pub fn save_time(&self, time: i64) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        let path = disk.dir.join(CLOCKS);
        let old = read_file(&path).unwrap_or(None);
        let data = old.and_then(|c| c.compound("data").cloned());
        let clock = Compound::default().with("total_ticks", time);
        let data = data.unwrap_or_default().with(OVERWORLD, clock);
        write(&path, &data_file(data))
    }

    /// What is known about a player.
    pub fn player(&self, uuid: u128) -> Option<PlayerData> {
        let waiting = lock(&self.players)
            .iter()
            .find(|p| p.0 == uuid)
            .map(|p| p.1.clone());
        if waiting.is_some() {
            return waiting;
        }
        let path = self.disk.as_ref()?.player(uuid);
        match read_or_old(&path) {
            Ok(c) => PlayerData::decode(&c?),
            Err(e) => {
                tracing::error!("a player starts anew: {e}");
                // Saving the new one must not overwrite what could be rescued.
                let _ = fs::copy(&path, path.with_extension("dat.damaged"));
                None
            }
        }
    }

    /// Remembers a player until the next [`Self::save_players`].
    pub fn keep_player(&self, uuid: u128, data: PlayerData) {
        let mut players = lock(&self.players);
        players.retain(|p| p.0 != uuid);
        if self.disk.is_none() && players.len() == KEEP_IN_MEMORY {
            players.pop_front();
        }
        players.push_back((uuid, data));
    }

    pub fn save_players(&self) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        // Each stays in the list until it is written: someone may come back meanwhile.
        let all: Vec<_> = lock(&self.players).iter().cloned().collect();
        for (uuid, data) in all {
            let path = disk.player(uuid);
            let before = read_or_old(&path).unwrap_or(None);
            write_keeping_old(&path, &data.encode(uuid, before))?;
            lock(&self.players).retain(|p| *p != (uuid, data.clone()));
        }
        let mut players = lock(&self.players);
        if players.is_empty() {
            *players = VecDeque::new();
        }
        Ok(())
    }

    /// Where new players appear: the lowest free block.
    pub fn spawn(&self) -> Option<[i32; 3]> {
        let level = read_or_old(&self.disk.as_ref()?.dir.join(LEVEL)).ok()??;
        let data = level.compound("Data")?;
        if data.int("initialized") == Some(0) {
            return None;
        }
        match data.compound("spawn")?.get("pos")? {
            Tag::Ints(p) => p.clone().try_into().ok(),
            _ => None,
        }
    }

    pub fn set_spawn(&self, pos: [i32; 3]) -> io::Result<()> {
        self.change_level(|data| set_spawn(data, pos))
    }

    /// Notes when the world was last used, and how many ticks passed.
    pub fn touch(&self, ticks: u32) -> io::Result<()> {
        self.change_level(|data| {
            data.set("LastPlayed", now());
            let time = data.int("Time").unwrap_or(0) + ticks as i64;
            data.set("Time", time);
        })
    }

    fn change_level(&self, change: impl FnOnce(&mut Compound)) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        let path = disk.dir.join(LEVEL);
        let mut level = read_or_old(&path)?.unwrap_or_else(new_level);
        let mut data = level.compound("Data").cloned().unwrap_or_default();
        change(&mut data);
        level.set("Data", data);
        write_keeping_old(&path, &level)
    }

    fn list(&self, file: &str, name: &str) -> Vec<Tag> {
        let list = || {
            let c = read_file(&self.disk.as_ref()?.dir.join(file));
            let c = c.unwrap_or_else(|e| {
                tracing::error!("{e}");
                None
            })?;
            Some(c.compound("data")?.list(name)?.to_vec())
        };
        list().unwrap_or_default()
    }

    fn save_list(&self, file: &str, name: &str, list: Vec<Tag>) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        let path = disk.dir.join(file);
        if list.is_empty() && !path.exists() {
            return Ok(());
        }
        write(&path, &data_file(Compound::default().with(name, list)))
    }

    pub fn operators(&self) -> Vec<String> {
        let list = self.list(OPERATORS, "names");
        list.iter()
            .filter_map(|t| t.str().map(str::to_owned))
            .collect()
    }

    pub fn save_operators(&self, names: &[String]) -> io::Result<()> {
        let list = names.iter().map(|n| n.as_str().into()).collect();
        self.save_list(OPERATORS, "names", list)
    }

    pub fn items(&self) -> Vec<SavedItem> {
        let read = |t: &Tag| {
            let c = t.compound()?;
            let pos: Vec<f64> = c.list("pos")?.iter().filter_map(Tag::number).collect();
            Some(SavedItem {
                stack: Some(player::read_item(c)).filter(|s| !s.is_empty())?,
                pos: pos.try_into().ok()?,
                age: c.int("age").unwrap_or(0).clamp(0, u16::MAX as i64) as u16,
            })
        };
        self.list(ITEMS, "items").iter().filter_map(read).collect()
    }

    pub fn save_items(&self, items: &[SavedItem]) -> io::Result<()> {
        let tag = |i: &SavedItem| {
            player::item_tag(i.stack)
                .with("pos", i.pos.map(Tag::Double).to_vec())
                .with("age", i.age as i32)
                .into()
        };
        self.save_list(ITEMS, "items", items.iter().map(tag).collect())
    }
}

impl Disk {
    fn player(&self, uuid: u128) -> PathBuf {
        player_file(&self.dir, uuid)
    }
}

fn player_file(dir: &Path, uuid: u128) -> PathBuf {
    let h = format!("{uuid:032x}");
    let name = format!(
        "{}-{}-{}-{}-{}.dat",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    );
    dir.join(PLAYERS).join(name)
}

fn new_level() -> Compound {
    let version = Compound::default()
        .with("Id", DATA_VERSION)
        .with("Name", VERSION_NAME)
        .with("Series", "main")
        .with("Snapshot", false);
    let difficulty = Compound::default()
        .with("difficulty", "normal")
        .with("hardcore", false)
        .with("locked", false);
    let packs = Compound::default()
        .with("Enabled", vec![Tag::from("vanilla")])
        .with("Disabled", Vec::<Tag>::new());
    let data = Compound::default()
        .with("DataVersion", DATA_VERSION)
        .with("version", ANVIL)
        .with("version_history", vec![DATA_VERSION])
        .with("Version", version)
        .with("LevelName", "Kilocore")
        .with("ServerBrands", vec![Tag::from("kilocore")])
        .with("WasModded", true)
        .with("GameType", 0)
        .with("allowCommands", false)
        .with("difficulty_settings", difficulty)
        .with("DataPacks", packs)
        .with("Time", 0i64)
        .with("LastPlayed", now())
        .with("initialized", false);
    Compound::default().with("Data", data)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::data::{block, item};
    use crate::inventory::ItemStack;
    use crate::world::generate::{Flat, WorldGenerator};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Every chunk in a folder with region files where things have grown.
    pub fn grown_chunks(dir: &Path) -> Vec<(ChunkPos, Chunk)> {
        let mut chunks = Vec::new();
        each_chunk(dir, |at, c| {
            let status = c.str("Status").unwrap_or_default();
            let grown = ["features", "initialize_light", "light", "spawn", "full"];
            if grown.iter().any(|g| status.ends_with(g)) {
                chunks.push((at, chunk::decode(&c).unwrap()));
            }
        });
        chunks
    }

    /// Goes through the files of a folder with regions.
    pub fn each_chunk(dir: &Path, mut with: impl FnMut(ChunkPos, Compound)) {
        let mut regions = region::Regions::new(dir.to_owned());
        for file in fs::read_dir(dir).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            let mut parts = name.split('.').skip(1).map_while(|p| p.parse::<i32>().ok());
            let (Some(rx), Some(rz)) = (parts.next(), parts.next()) else {
                continue;
            };
            for i in 0..1024 {
                let at = (rx * 32 + i % 32, rz * 32 + i / 32);
                if let Some((kind, data)) = regions.read(at).unwrap() {
                    let data = region::unpack(kind, data).unwrap();
                    with(at, Compound::from_bytes(&data).unwrap());
                }
            }
        }
    }

    pub fn write_region(dir: &Path, at: ChunkPos, c: &Compound) {
        fs::create_dir_all(dir).unwrap();
        let mut regions = region::Regions::new(dir.to_owned());
        regions.write(&[(at, pack(&c.to_bytes()))]).unwrap();
    }

    /// A folder that is gone after the test.
    pub struct Folder(PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("kilocore-test-{}-{n}-{name}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const NEW: Terrain = Terrain {
        seed: -42,
        land: Land::Natural,
        structures: true,
    };

    #[test]
    fn a_world_keeps_its_terrain_and_is_locked() {
        let dir = Folder::new("open");
        let (save, t) = Save::open(dir.path(), NEW).unwrap();
        assert_eq!(t, NEW);
        let again = Save::open(dir.path(), NEW).err().unwrap();
        assert!(again.to_string().contains("another server"), "{again}");
        assert_eq!(save.spawn(), None);
        save.set_spawn([1, -2, 3]).unwrap();
        save.touch(20).unwrap();
        drop(save);

        let other = Terrain {
            seed: 7,
            land: Land::Flat,
            structures: false,
        };
        let (save, t) = Save::open(dir.path(), other).unwrap();
        assert_eq!(t, NEW, "the settings are only for new worlds");
        assert_eq!(save.spawn(), Some([1, -2, 3]));
        assert_eq!(Terrain::decode(&other.encode()).unwrap(), other);

        // A damaged file: the one before is used.
        save.touch(1).unwrap();
        drop(save);
        fs::write(dir.path().join(LEVEL), b"rubbish").unwrap();
        let (save, _) = Save::open(dir.path(), other).unwrap();
        assert_eq!(save.spawn(), Some([1, -2, 3]));
    }

    #[test]
    fn worlds_of_other_versions_are_left_alone() {
        for (version, message) in [(DATA_VERSION + 1, "newer"), (DATA_VERSION - 1, "older")] {
            let dir = Folder::new("version");
            drop(Save::open(dir.path(), NEW).unwrap());
            let path = dir.path().join(LEVEL);
            let data = Compound::default().with("DataVersion", version);
            write(&path, &Compound::default().with("Data", data)).unwrap();
            let before = fs::read(&path).unwrap();
            let e = Save::open(dir.path(), NEW).err().unwrap();
            assert!(e.to_string().contains(message), "{e}");
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn chunks_players_and_items() {
        let dir = Folder::new("all");
        let (save, _) = Save::open(dir.path(), NEW).unwrap();
        let mut c = Flat.generate(0, 0);
        c.set(5, 100, 5, block::GLASS.state());
        assert_eq!(save.has_chunk((-3, 9)), Some(false));
        let mut done = Vec::new();
        save.save_chunks([((-3, 9), &c)], |d| done.extend_from_slice(d))
            .unwrap();
        assert_eq!(done, [(-3, 9)]);

        let p = PlayerData {
            pos: Some([1.0, 2.0, 3.0]),
            rot: [0.0; 2],
            mode: crate::net::play::GameMode::Survival,
            inventory: Default::default(),
            ender: Vec::new(),
            vitals: Default::default(),
        };
        save.keep_player(5, p.clone());
        assert_eq!(save.player(5), Some(p.clone()), "before it is written");
        save.save_players().unwrap();
        assert!(lock(&save.players).is_empty());

        let items = [SavedItem {
            stack: ItemStack::with_damage(item::DIAMOND_PICKAXE, 1, 3),
            pos: [0.5, 64.0, -0.5],
            age: 900,
        }];
        save.save_items(&items).unwrap();
        save.save_operators(&["Steve".into()]).unwrap();
        drop(save);

        let (save, _) = Save::open(dir.path(), NEW).unwrap();
        assert!(save.load_chunk((-3, 9)).unwrap() == c);
        assert!(save.load_chunk((-3, 8)).is_none());
        assert_eq!(save.player(5), Some(p));
        assert_eq!(save.player(6), None);
        assert_eq!(save.items(), items);
        assert_eq!(save.operators(), ["Steve"]);
        save.save_items(&[]).unwrap();
        assert!(save.items().is_empty());
        let file = "00000000-0000-0000-0000-000000000005.dat";
        assert!(dir.path().join(PLAYERS).join(file).exists());
    }

    #[test]
    fn without_a_folder_players_stay_in_memory() {
        let save = Save::default();
        let p = PlayerData {
            pos: None,
            rot: [0.0; 2],
            mode: crate::net::play::GameMode::Creative,
            inventory: Default::default(),
            ender: Vec::new(),
            vitals: Default::default(),
        };
        for i in 0..300 {
            save.keep_player(i, p.clone());
        }
        save.save_players().unwrap();
        assert_eq!(lock(&save.players).len(), KEEP_IN_MEMORY);
        assert!(save.player(0).is_none() && save.player(299).is_some());
        assert_eq!(save.has_chunk((0, 0)), Some(false));
    }

    /// A world for the game to open, in the folder `KILOCORE_OUT`, and what is in it:
    /// the blocks of some chunks as numbers, by height, z and x.
    #[test]
    #[ignore = "writes a world to be looked at with the game"]
    fn world_for_the_game() {
        use crate::world::{BlockPos, HEIGHT, MIN_Y, World};
        let Ok(out) = std::env::var("KILOCORE_OUT") else {
            return;
        };
        for (name, generator) in [
            ("natural", crate::config::Generator::Noise),
            ("flat", crate::config::Generator::Flat),
        ] {
            let dir = Path::new(&out).join(name);
            let cfg = crate::config::World {
                folder: dir.join("w"),
                generator,
                seed: crate::config::Seed(1234),
                ..Default::default()
            };
            let world = World::from_config(&cfg, None).unwrap();
            let [x, y, z] = world.spawn().map(|v| v as i32);
            for i in 0..3000 {
                // States of all kinds, side by side.
                let p = BlockPos::new(x + i % 40, y + 20 + i / 1600, z + i / 40 % 40);
                world.set(p, crate::data::BlockState((i * 7) as u16));
            }
            world.save_chunks().unwrap();
            let mut inventory = crate::inventory::Inventory::default();
            inventory.set(36, ItemStack::new(item::STONE, 64));
            inventory.set(5, ItemStack::with_damage(item::IRON_HELMET, 1, 7));
            let data = PlayerData {
                pos: Some([x as f64 + 0.5, y as f64, z as f64 + 0.5]),
                rot: [90.0, 10.0],
                mode: crate::net::play::GameMode::Survival,
                inventory,
                ender: Vec::new(),
                vitals: Default::default(),
            };
            world.save().keep_player(0x1234, data);
            world.save().save_players().unwrap();
            world.save().touch(100).unwrap();
            for (cx, cz) in [(0, 0), (1, 0), (2, 2)] {
                let (cx, cz) = ((x >> 4) + cx, (z >> 4) + cz);
                let chunk = world.chunk((cx, cz));
                let blocks = (0..256 * HEIGHT).flat_map(|i| {
                    let (x, z) = (i % 16, i / 16 % 16);
                    let state = chunk.get(x as usize, i / 256 + MIN_Y, z as usize);
                    state.0.to_le_bytes()
                });
                let blocks: Vec<u8> = blocks.collect();
                fs::write(dir.join(format!("{cx},{cz}")), blocks).unwrap();
            }
        }
    }
}
