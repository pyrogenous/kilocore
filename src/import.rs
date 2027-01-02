//! `kilocore import`: takes over a world of Minecraft.
//!
//! The world is copied; the original is only read. Chunks stay as they are and are
//! understood when they are loaded, whether 1.18 or 26.3 wrote them. What moved in the
//! meantime is put where it belongs now: see [`crate::save`] for the folders.

use crate::save::nbt::{Compound, Tag};
use crate::save::{DATA_VERSION, Imported, Land, Terrain, VERSION_NAME, read_file};
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// Minecraft 1.18, the first version whose chunks look like today's.
const OLDEST: i64 = 2860;

/// Old folders and where they are now.
const MOVED: [(&str, &str); 10] = [
    ("region", "dimensions/minecraft/overworld/region"),
    ("entities", "dimensions/minecraft/overworld/entities"),
    ("poi", "dimensions/minecraft/overworld/poi"),
    ("DIM-1/region", "dimensions/minecraft/the_nether/region"),
    ("DIM-1/entities", "dimensions/minecraft/the_nether/entities"),
    ("DIM-1/poi", "dimensions/minecraft/the_nether/poi"),
    ("DIM1/region", "dimensions/minecraft/the_end/region"),
    ("DIM1/entities", "dimensions/minecraft/the_end/entities"),
    ("DIM1/poi", "dimensions/minecraft/the_end/poi"),
    ("playerdata", "players/data"),
];

pub struct Report {
    pub terrain: Terrain,
    pub version: String,
    pub regions: usize,
    pub players: usize,
    pub bytes: u64,
    /// What will be different from the original.
    pub notes: Vec<String>,
}

fn error(e: impl Into<String>) -> io::Error {
    io::Error::other(e.into())
}

/// Copies a folder and what is in it. Returns the files and bytes.
fn copy(from: &Path, to: &Path, sum: &mut (usize, u64)) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, name) = (entry.file_type()?, entry.file_name());
        if kind.is_dir() {
            copy(&entry.path(), &to.join(name), sum)?;
        } else if kind.is_file() && name != "session.lock" {
            let n = fs::copy(entry.path(), to.join(name))?;
            *sum = (sum.0 + 1, sum.1 + n);
        }
        // Links could lead out of the world.
    }
    Ok(())
}

/// How new land looks, from the settings in any version's words.
fn terrain(settings: &Compound, notes: &mut Vec<String>) -> io::Result<Terrain> {
    let generator = settings
        .compound("dimensions")
        .and_then(|d| d.compound("minecraft:overworld"))
        .and_then(|d| d.compound("generator"));
    let kind = generator.and_then(|g| g.str("type")).unwrap_or_default();
    let named = generator.and_then(|g| g.str("settings"));
    let land = match kind {
        "minecraft:noise" => {
            let preset = named.unwrap_or("its own settings");
            if preset != "minecraft:overworld" {
                notes.push(format!(
                    "its terrain is made with {preset}, which Kilocore does not have: \
                     new land will be the default kind"
                ));
            }
            Land::Natural
        }
        "minecraft:flat" => {
            let settings = generator.and_then(|g| g.compound("settings"));
            let layers = settings.and_then(|s| s.list("layers")).unwrap_or_default();
            let blocks: Vec<&str> = (layers.iter())
                .filter_map(|l| l.compound()?.str("block"))
                .collect();
            if blocks.iter().all(|b| *b == "minecraft:air") {
                Land::Void
            } else {
                let usual = ["bedrock", "dirt", "grass_block"].map(|b| format!("minecraft:{b}"));
                if blocks != usual {
                    notes.push("new land will have the usual layers, not its own".into());
                }
                Land::Flat
            }
        }
        _ => {
            notes.push("its terrain is of an unknown kind: new land will be empty".into());
            Land::Void
        }
    };
    let structures = (settings.int("generate_structures"))
        .or_else(|| settings.int("generate_features"))
        != Some(0);
    Ok(Terrain {
        seed: settings
            .int("seed")
            .ok_or_else(|| error("it has no seed"))?,
        land,
        structures,
    })
}

/// Where new players appear.
fn spawn(data: &Compound) -> Option<[i32; 3]> {
    if let Some(spawn) = data.compound("spawn") {
        return match spawn.get("pos")? {
            Tag::Ints(p) => p.clone().try_into().ok(),
            _ => None,
        };
    }
    let all = ["SpawnX", "SpawnY", "SpawnZ"].map(|n| data.int(n).map(|v| v as i32));
    let [x, y, z] = all;
    Some([x?, y?, z?])
}

fn uuid(c: &Compound) -> Option<u128> {
    match c.get("UUID")? {
        Tag::Ints(v) if v.len() == 4 => {
            Some(v.iter().fold(0, |n, i| n << 32 | u128::from(*i as u32)))
        }
        _ => None,
    }
}

/// Copies the world in `from` into the new folder `to`.
pub fn run(from: &Path, to: &Path) -> io::Result<Report> {
    if to.join("level.dat").exists() {
        return Err(error(format!(
            "there is already a world in {}; move it away, or choose another folder with \
             \"folder\" in the [world] section of the config",
            to.display()
        )));
    }
    let level = match read_file(&from.join("level.dat")) {
        Ok(Some(c)) => c,
        Ok(None) => {
            return Err(error(format!(
                "{} is not a world: it has no level.dat",
                from.display()
            )));
        }
        Err(e) => read_file(&from.join("level.dat_old"))?.ok_or(e)?,
    };
    let data = level
        .compound("Data")
        .ok_or_else(|| error("level.dat is damaged"))?;
    let name = data.compound("Version").and_then(|v| v.str("Name"));
    let version = data.int("DataVersion").unwrap_or(0);
    if version < OLDEST {
        return Err(error(format!(
            "it was saved by {}, and only worlds since 1.18 can be read; open it once in \
             Minecraft {VERSION_NAME} with \"Optimize World\", then import it again",
            name.map_or("a Minecraft before 1.9".into(), |n| format!(
                "Minecraft {n}"
            ))
        )));
    }
    if version > i64::from(DATA_VERSION) {
        return Err(error("it was saved by a newer version of Minecraft"));
    }
    // Whoever has it open would change files while they are copied.
    if let Ok(lock) = File::options().write(true).open(from.join("session.lock"))
        && let Err(TryLockError::WouldBlock) = lock.try_lock()
    {
        return Err(error(
            "it is open in Minecraft or another server; close it first",
        ));
    }

    let mut notes = Vec::new();
    let separate = read_file(&from.join("data/minecraft/world_gen_settings.dat"))?;
    let settings = match &separate {
        Some(c) => c.compound("data"),
        None => data.compound("WorldGenSettings"),
    };
    let settings = settings.ok_or_else(|| error("it does not say how its land was made"))?;
    let terrain = terrain(settings, &mut notes)?;

    // Under another name until it is complete.
    let mut part = to.as_os_str().to_owned();
    part.push(".import");
    let part = PathBuf::from(part);
    if part.exists() {
        return Err(error(format!(
            "{} is left over from an import that was interrupted; delete it first",
            part.display()
        )));
    }
    let done = fill(from, &part, data, terrain);
    let bytes = match done {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = fs::remove_dir_all(&part);
            return Err(e);
        }
    };
    // An empty folder may already be there.
    let _ = fs::remove_dir(to);
    fs::rename(&part, to)?;

    let count = |folder: &str, end: &str| {
        let files = fs::read_dir(to.join(folder))
            .into_iter()
            .flatten()
            .flatten();
        let names = files.filter_map(|f| f.file_name().into_string().ok());
        names.filter(|n| n.ends_with(end)).count()
    };
    let others = ["the_nether", "the_end"];
    if others
        .iter()
        .any(|d| count(&format!("dimensions/minecraft/{d}/region"), ".mca") > 0)
    {
        notes.push(
            "the Nether and the End are copied, but Kilocore only shows the Overworld".into(),
        );
    }
    if from
        .join("datapacks")
        .read_dir()
        .is_ok_and(|mut d| d.next().is_some())
    {
        notes.push("its data packs have no effect here".into());
    }
    Ok(Report {
        terrain,
        version: name.unwrap_or("an unknown version").to_owned(),
        regions: count("dimensions/minecraft/overworld/region", ".mca"),
        players: count("players/data", ".dat"),
        bytes,
        notes,
    })
}

fn fill(from: &Path, to: &Path, data: &Compound, terrain: Terrain) -> io::Result<u64> {
    let mut sum = (0, 0);
    let old = !from.join("dimensions/minecraft/overworld").is_dir();
    fs::create_dir_all(to)?;
    for folder in ["dimensions", "players", "data"] {
        if from.join(folder).is_dir() {
            copy(&from.join(folder), &to.join(folder), &mut sum)?;
        }
    }
    if old {
        for (before, now) in MOVED {
            if from.join(before).is_dir() {
                copy(&from.join(before), &to.join(now), &mut sum)?;
            }
        }
    }
    let clocks = to.join("data/minecraft/world_clocks.dat").exists();
    let imported = Imported {
        name: data.str("LevelName").unwrap_or("Imported").to_owned(),
        terrain,
        spawn: spawn(data),
        ticks: data.int("Time").unwrap_or(0),
        // Newer worlds have a file of their own for it, which is copied.
        time: data.int("DayTime").filter(|_| !clocks),
    };
    imported.write(to)?;
    // Until 26.1, whoever played alone was in the world's own file.
    if let Some(player) = data.compound("Player")
        && let Some(id) = uuid(player)
    {
        imported.write_player(to, id, player)?;
    }
    Ok(sum.1)
}

/// The command: into the folder that the config names.
pub fn command(from: &Path, to: &Path) -> io::Result<()> {
    tracing::info!("copying {} to {}", from.display(), to.display());
    let r = run(from, to)?;
    let land = match r.terrain.land {
        Land::Natural => "natural",
        Land::Flat => "flat",
        Land::Void => "empty",
    };
    tracing::info!(
        "imported a world of Minecraft {}: {} region files and {} players, {} MB; seed {}, {land} \
         terrain",
        r.version,
        r.regions,
        r.players,
        r.bytes.div_ceil(1 << 20),
        r.terrain.seed,
    );
    for note in &r.notes {
        tracing::warn!("{note}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::data::{Prop, Value, block, item};
    use crate::save::Save;
    use crate::save::tests::Folder;
    use crate::world::generate::block_named;
    use crate::world::{BlockPos, World};

    fn write(path: PathBuf, c: &Compound) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, c.to_gzip()).unwrap();
    }

    fn named(name: &str) -> Compound {
        Compound::default().with("Name", format!("minecraft:{name}"))
    }

    /// A world as 1.20.4 wrote it, with one chunk.
    fn old_world(dir: &Path) {
        let layer = Compound::default()
            .with("block", "minecraft:air")
            .with("height", 1);
        let flat = Compound::default().with("type", "minecraft:flat").with(
            "settings",
            Compound::default().with("layers", vec![Tag::from(layer)]),
        );
        let overworld = Compound::default().with("generator", flat);
        let dimensions = Compound::default().with("minecraft:overworld", overworld);
        let settings = Compound::default()
            .with("seed", 77i64)
            .with("generate_features", true)
            .with("dimensions", dimensions);
        let sword = Compound::default()
            .with("id", "minecraft:iron_sword")
            .with("Count", 1i8)
            .with("Slot", 0i8)
            .with(
                "tag",
                Compound::default().with("Damage", 12).with(
                    "Enchantments",
                    vec![Tag::from(
                        Compound::default()
                            .with("id", "minecraft:sharpness")
                            .with("lvl", 3i16),
                    )],
                ),
            );
        let helmet = Compound::default()
            .with("id", "minecraft:iron_helmet")
            .with("Count", 1i8)
            .with("Slot", 103i8);
        let player = Compound::default()
            .with("UUID", vec![0, 0, 0, 9])
            .with("Pos", [1.5, 70.0, 2.5].map(Tag::Double).to_vec())
            .with(
                "Inventory",
                vec![Tag::from(sword.clone()), Tag::from(helmet)],
            );
        let version = Compound::default().with("Name", "1.20.4");
        let data = Compound::default()
            .with("DataVersion", 3700)
            .with("Version", version)
            .with("LevelName", "Old")
            .with("WorldGenSettings", settings)
            .with("SpawnX", 3)
            .with("SpawnY", 65)
            .with("SpawnZ", -4)
            .with("DayTime", 30_000i64)
            .with("Player", player);
        write(
            dir.join("level.dat"),
            &Compound::default().with("Data", data),
        );

        let chest = named("chest").with(
            "Properties",
            Compound::default()
                .with("facing", "east")
                .with("type", "single"),
        );
        let palette = ["air", "grass", "chain"].map(|n| Tag::from(named(n)));
        let palette: Vec<Tag> = palette.into_iter().chain([chest.into()]).collect();
        // The first blocks of the lowest row: one of each.
        let mut longs = vec![0u64; 256];
        longs[0] = 0x3210;
        let states = Compound::default()
            .with("palette", palette)
            .with("data", longs);
        let biomes = Compound::default().with("palette", vec![Tag::from("minecraft:desert")]);
        let section = Compound::default()
            .with("Y", 4i8)
            .with("block_states", states)
            .with("biomes", biomes);
        let inside = Compound::default()
            .with("id", "minecraft:chest")
            .with("x", 3)
            .with("y", 64)
            .with("z", 0)
            .with("Items", vec![Tag::from(sword)]);
        let chunk = Compound::default()
            .with("DataVersion", 3700)
            .with("Status", "minecraft:full")
            .with("sections", vec![Tag::from(section)])
            .with("block_entities", vec![Tag::from(inside)]);
        crate::save::tests::write_region(&dir.join("region"), (0, 0), &chunk);
    }

    #[test]
    fn an_old_world_comes_over() {
        let (from, dir) = (Folder::new("old"), Folder::new("import"));
        old_world(from.path());
        let before = fs::read(from.path().join("level.dat")).unwrap();
        let to = dir.path().join("world");
        let report = run(from.path(), &to).unwrap();
        assert_eq!((report.regions, report.players), (1, 1));
        assert_eq!(report.terrain.land, Land::Void);
        assert_eq!(fs::read(from.path().join("level.dat")).unwrap(), before);

        let cfg = config::World {
            folder: to.clone(),
            ..config::World::default()
        };
        let world = World::from_config(&cfg, None).unwrap();
        assert_eq!(world.seed(), 77);
        assert_eq!(world.spawn(), [3.5, 65.0, -3.5]);
        assert_eq!(world.save().time(), 30_000);
        let at = |x| world.block(BlockPos::new(x, 64, 0));
        assert_eq!(at(1).block(), block::SHORT_GRASS);
        assert_eq!(at(2).block(), block::IRON_CHAIN);
        assert!(at(3).block() == block::CHEST && at(3).is(Prop::Facing, Value::East));
        assert!(
            world.block(BlockPos::new(100, 0, 100)).is_air(),
            "nothing new"
        );
        let chunk = world.chunk((0, 0));
        let inside = chunk.contents(BlockPos::new(3, 64, 0)).unwrap().items[0];
        let player = world.save().player(9).unwrap();
        for sword in [inside, player.inventory.get(36)] {
            assert_eq!((sword.item, sword.damage), (item::IRON_SWORD, 12));
            assert_eq!(crate::extras::level(sword.extra, "sharpness"), 3);
        }
        assert_eq!(player.inventory.get(5).item, item::IRON_HELMET);
        assert_eq!(player.pos, Some([1.5, 70.0, 2.5]));
        drop(world);

        let again = run(from.path(), &to).err().unwrap().to_string();
        assert!(again.contains("already a world"), "{again}");
    }

    #[test]
    fn a_world_of_our_own_comes_over() {
        let (from, dir) = (Folder::new("new"), Folder::new("import"));
        let terrain = Terrain {
            seed: 5,
            land: Land::Flat,
            structures: true,
        };
        let (save, _) = Save::open(from.path(), terrain).unwrap();
        save.set_spawn([1, 2, 3]).unwrap();
        let to = dir.path().join("world");
        let e = run(from.path(), &to).err().unwrap().to_string();
        assert!(e.contains("close it first"), "{e}");
        drop(save);
        let report = run(from.path(), &to).unwrap();
        assert!(report.notes.is_empty(), "{:?}", report.notes);
        let (save, found) = Save::open(&to, terrain).unwrap();
        assert_eq!((save.spawn(), found), (Some([1, 2, 3]), terrain));
    }

    #[test]
    fn what_cannot_be_read_is_refused() {
        let (from, dir) = (Folder::new("bad"), Folder::new("import"));
        let to = dir.path().join("world");
        let why = || run(from.path(), &to).err().unwrap().to_string();
        assert!(why().contains("not a world"));
        for (version, text) in [(1343, "only worlds since 1.18"), (99_999, "newer")] {
            let data = Compound::default().with("DataVersion", version);
            let level = Compound::default().with("Data", data);
            write(from.path().join("level.dat"), &level);
            assert!(why().contains(text), "{}", why());
        }
        assert!(!to.exists());
    }

    /// Every chunk of the imported world in the folder `KILOCORE_WORLD`: which blocks
    /// are unknown, or come back with other properties.
    #[test]
    #[ignore = "reads a world that was imported"]
    fn every_chunk_is_understood() {
        use crate::save::chunk::{decode, encode, is_full};
        use std::collections::{BTreeMap, BTreeSet};
        let Ok(dir) = std::env::var("KILOCORE_WORLD") else {
            return;
        };
        let describe = |t: &Tag| {
            let c = t.compound();
            let name = t.str().or_else(|| c?.str("id").or_else(|| c?.str("Name")));
            let properties = c.and_then(|c| {
                let p = c
                    .compound("properties")
                    .or_else(|| c.compound("Properties"))?;
                Some(
                    p.iter()
                        .map(|(k, v)| format!("{k}={v:?}"))
                        .collect::<BTreeSet<_>>(),
                )
            });
            let name = name.unwrap_or("?");
            // A block in its default state is only a name.
            let usual = || {
                let state = block_named(name).map(|b| b.state());
                let all = state.into_iter().flat_map(|s| s.properties());
                all.map(|(k, v)| format!("{k}={:?}", Tag::from(v)))
                    .collect()
            };
            format!("{name} {:?}", properties.unwrap_or_else(usual))
        };
        let blocks = |c: &Compound| {
            let mut all = BTreeMap::new();
            for s in c.list("sections").unwrap().iter().filter_map(Tag::compound) {
                let palette = s.compound("block_states").and_then(|b| b.list("palette"));
                let names: BTreeSet<_> = palette.unwrap_or_default().iter().map(describe).collect();
                all.insert(s.int("Y"), names);
            }
            all
        };
        let (mut chunks, mut contents, mut odd) = (0, 0, BTreeMap::new());
        let regions = Path::new(&dir).join("dimensions/minecraft/overworld/region");
        crate::save::tests::each_chunk(&regions, |at, c| {
            if !is_full(&c) {
                return;
            }
            let chunk = decode(&c).unwrap();
            chunks += 1;
            contents += chunk.contents.len();
            let (before, after) = (blocks(&c), blocks(&encode(&chunk, at, None, 0)));
            for (y, names) in before {
                // Palettes may list what is no longer there, so only what is new counts.
                for name in after
                    .get(&y)
                    .into_iter()
                    .flatten()
                    .filter(|n| !names.contains(*n))
                {
                    *odd.entry(name.clone()).or_insert(0) += 1;
                }
            }
        });
        println!("{chunks} chunks, {contents} blocks with contents; not in the original: {odd:#?}");
        assert!(chunks > 0 && odd.is_empty());
    }

    #[test]
    fn renamed_blocks_are_known() {
        assert_eq!(block_named("minecraft:grass"), Some(block::SHORT_GRASS));
        assert_eq!(block_named("minecraft:no_such_thing"), None);
    }
}
