//! Protocol data generator.
//!
//! Reads an installed vanilla client (`.minecraft/versions/<id>`), runs its built-in
//! data generator for the reports (packet IDs, block states) and lists the entries of
//! every registry the client expects in Configuration. The result is one Rust file per
//! protocol, `src/net/versions/v<protocol>.rs` in the server crate: plain constants,
//! so the server pays nothing at runtime to load them.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct Options {
    /// The `.minecraft` folder.
    pub minecraft_dir: PathBuf,
    /// Version folder name, such as `26.3`.
    pub version: String,
    /// Where `v<protocol>.rs` goes: `src/net/versions` of the server crate.
    pub out_dir: PathBuf,
    /// Java 21+ executable (26.x needs 25).
    pub java: PathBuf,
}

impl Options {
    pub fn defaults(repo_root: &Path) -> Self {
        Self {
            minecraft_dir: default_minecraft_dir(),
            version: String::new(),
            out_dir: repo_root.join("src").join("net").join("versions"),
            java: PathBuf::from("java"),
        }
    }
}

pub fn default_minecraft_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join(".minecraft");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/minecraft")
    } else {
        home.join(".minecraft")
    }
}

/// Installed versions that have a client jar, newest folder name last.
pub fn installed_versions(minecraft_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(minecraft_dir.join("versions"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            e.path()
                .join(format!("{name}.jar"))
                .is_file()
                .then_some(name)
        })
        .collect();
    out.sort();
    out
}

/// Registries the client receives in Configuration (`RegistryDataLoader.
/// SYNCHRONIZED_REGISTRIES`), in the vanilla order. Read from each client's bytecode;
/// a protocol missing here has not been checked and is refused.
pub fn synchronized_registries(protocol: i32) -> Option<&'static [&'static str]> {
    const V775: &[&str] = &[
        "worldgen/biome",
        "chat_type",
        "trim_pattern",
        "trim_material",
        "wolf_variant",
        "wolf_sound_variant",
        "pig_variant",
        "pig_sound_variant",
        "frog_variant",
        "cat_variant",
        "cat_sound_variant",
        "cow_sound_variant",
        "cow_variant",
        "chicken_sound_variant",
        "chicken_variant",
        "zombie_nautilus_variant",
        "painting_variant",
        "dimension_type",
        "damage_type",
        "banner_pattern",
        "enchantment",
        "jukebox_song",
        "instrument",
        "test_environment",
        "test_instance",
        "dialog",
        "world_clock",
        "timeline",
    ];
    const V776: &[&str] = &[
        "worldgen/biome",
        "chat_type",
        "trim_pattern",
        "trim_material",
        "wolf_variant",
        "wolf_sound_variant",
        "pig_variant",
        "pig_sound_variant",
        "frog_variant",
        "cat_variant",
        "cat_sound_variant",
        "cow_sound_variant",
        "cow_variant",
        "chicken_sound_variant",
        "chicken_variant",
        "zombie_nautilus_variant",
        "painting_variant",
        "sulfur_cube_archetype",
        "dimension_type",
        "damage_type",
        "banner_pattern",
        "enchantment",
        "jukebox_song",
        "instrument",
        "test_environment",
        "test_instance",
        "dialog",
        "world_clock",
        "timeline",
    ];
    const V777: &[&str] = &[
        "worldgen/biome",
        "chat_type",
        "trim_pattern",
        "trim_material",
        "wolf_variant",
        "wolf_sound_variant",
        "pig_variant",
        "pig_sound_variant",
        "frog_variant",
        "cat_variant",
        "cat_sound_variant",
        "cow_sound_variant",
        "cow_variant",
        "chicken_sound_variant",
        "chicken_variant",
        "zombie_nautilus_variant",
        "painting_variant",
        "sulfur_cube_archetype",
        "dimension_type",
        "damage_type",
        "banner_pattern",
        "enchantment",
        "jukebox_song",
        "instrument",
        "test_environment",
        "test_instance",
        "dialog",
        "world_clock",
        "timeline",
        "decorated_pot_pattern",
        "block_transformer",
        "worldgen/block_state_provider",
    ];
    match protocol {
        775 => Some(V775),
        776 => Some(V776),
        777 => Some(V777),
        _ => None,
    }
}

/// Packets the server uses: (field in the generated table, state, direction, name).
const PACKETS: &[(&str, &str, &str, &str)] = &[
    (
        "cfg_custom_payload",
        "configuration",
        "clientbound",
        "custom_payload",
    ),
    (
        "cfg_disconnect",
        "configuration",
        "clientbound",
        "disconnect",
    ),
    (
        "cfg_finish",
        "configuration",
        "clientbound",
        "finish_configuration",
    ),
    (
        "cfg_keep_alive",
        "configuration",
        "clientbound",
        "keep_alive",
    ),
    (
        "cfg_registry_data",
        "configuration",
        "clientbound",
        "registry_data",
    ),
    (
        "cfg_features",
        "configuration",
        "clientbound",
        "update_enabled_features",
    ),
    (
        "cfg_known_packs",
        "configuration",
        "clientbound",
        "select_known_packs",
    ),
    (
        "cfg_update_tags",
        "configuration",
        "clientbound",
        "update_tags",
    ),
    (
        "cfg_sb_client_information",
        "configuration",
        "serverbound",
        "client_information",
    ),
    (
        "cfg_sb_custom_payload",
        "configuration",
        "serverbound",
        "custom_payload",
    ),
    (
        "cfg_sb_finish",
        "configuration",
        "serverbound",
        "finish_configuration",
    ),
    (
        "cfg_sb_keep_alive",
        "configuration",
        "serverbound",
        "keep_alive",
    ),
    ("cfg_sb_pong", "configuration", "serverbound", "pong"),
    (
        "cfg_sb_known_packs",
        "configuration",
        "serverbound",
        "select_known_packs",
    ),
    ("login", "play", "clientbound", "login"),
    ("chunk", "play", "clientbound", "level_chunk_with_light"),
    ("forget_chunk", "play", "clientbound", "forget_level_chunk"),
    (
        "chunk_center",
        "play",
        "clientbound",
        "set_chunk_cache_center",
    ),
    (
        "chunk_batch_start",
        "play",
        "clientbound",
        "chunk_batch_start",
    ),
    (
        "chunk_batch_finished",
        "play",
        "clientbound",
        "chunk_batch_finished",
    ),
    ("player_position", "play", "clientbound", "player_position"),
    ("game_event", "play", "clientbound", "game_event"),
    ("keep_alive", "play", "clientbound", "keep_alive"),
    ("disconnect", "play", "clientbound", "disconnect"),
    ("system_chat", "play", "clientbound", "system_chat"),
    (
        "default_spawn",
        "play",
        "clientbound",
        "set_default_spawn_position",
    ),
    (
        "sb_accept_teleport",
        "play",
        "serverbound",
        "accept_teleportation",
    ),
    ("sb_keep_alive", "play", "serverbound", "keep_alive"),
    ("sb_move_pos", "play", "serverbound", "move_player_pos"),
    (
        "sb_move_pos_rot",
        "play",
        "serverbound",
        "move_player_pos_rot",
    ),
    ("sb_move_rot", "play", "serverbound", "move_player_rot"),
    (
        "sb_move_status",
        "play",
        "serverbound",
        "move_player_status_only",
    ),
    ("player_info", "play", "clientbound", "player_info_update"),
    (
        "player_info_remove",
        "play",
        "clientbound",
        "player_info_remove",
    ),
    ("add_entity", "play", "clientbound", "add_entity"),
    ("remove_entities", "play", "clientbound", "remove_entities"),
    ("entity_data", "play", "clientbound", "set_entity_data"),
    ("entity_move", "play", "clientbound", "move_entity_pos"),
    (
        "entity_move_rot",
        "play",
        "clientbound",
        "move_entity_pos_rot",
    ),
    ("entity_rot", "play", "clientbound", "move_entity_rot"),
    ("entity_sync", "play", "clientbound", "entity_position_sync"),
    ("rotate_head", "play", "clientbound", "rotate_head"),
    ("commands", "play", "clientbound", "commands"),
    ("sb_chat", "play", "serverbound", "chat"),
    ("sb_command", "play", "serverbound", "chat_command"),
    (
        "sb_command_signed",
        "play",
        "serverbound",
        "chat_command_signed",
    ),
];

/// Blocks the flat world is made of: (field, block id). Their default states are used.
const BLOCKS: &[(&str, &str)] = &[
    ("air", "minecraft:air"),
    ("bedrock", "minecraft:bedrock"),
    ("dirt", "minecraft:dirt"),
    ("grass_block", "minecraft:grass_block"),
    ("stone", "minecraft:stone"),
];

/// Runs the whole generation; `log` receives progress lines.
pub fn run(opts: &Options, log: &mut dyn FnMut(String)) -> Result<()> {
    let vdir = opts.minecraft_dir.join("versions").join(&opts.version);
    let jar_path = vdir.join(format!("{}.jar", opts.version));
    let meta_path = vdir.join(format!("{}.json", opts.version));
    let meta: Value = serde_json::from_slice(
        &fs::read(&meta_path).with_context(|| format!("reading {}", meta_path.display()))?,
    )?;

    let mut jar = zip::ZipArchive::new(
        fs::File::open(&jar_path).with_context(|| format!("opening {}", jar_path.display()))?,
    )?;
    let info: Value = serde_json::from_str(&read_entry(&mut jar, "version.json")?)?;
    let protocol = info["protocol_version"]
        .as_i64()
        .ok_or_else(|| anyhow!("version.json has no protocol_version"))? as i32;
    let name = info["name"].as_str().unwrap_or(&opts.version).to_owned();
    log(format!("{name}: protocol {protocol}"));
    let synced = synchronized_registries(protocol).ok_or_else(|| {
        anyhow!(
            "protocol {protocol} has no checked registry list; add it to \
             datagen::synchronized_registries first"
        )
    })?;

    let tmp = std::env::temp_dir().join(format!("kilotools-datagen-{protocol}"));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let cp = classpath(&opts.minecraft_dir, &meta, &jar_path)?;
    log(format!(
        "running the vanilla data generator ({} jars)",
        cp.len()
    ));
    let sep = if cfg!(windows) { ";" } else { ":" };
    let joined = cp
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(sep);
    let out = Command::new(&opts.java)
        .arg("-cp")
        .arg(&joined)
        .arg("net.minecraft.data.Main")
        .arg("--reports")
        .arg("--output")
        .arg(&tmp)
        .current_dir(&tmp)
        .output()
        .with_context(|| format!("starting {}", opts.java.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(8).collect();
        bail!(
            "data generator failed ({}):\n{}",
            out.status,
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        );
    }
    let reports = tmp.join("reports");
    let packets: Value = serde_json::from_slice(&fs::read(reports.join("packets.json"))?)?;
    let blocks: Value = serde_json::from_slice(&fs::read(reports.join("blocks.json"))?)?;
    let builtin: Value = serde_json::from_slice(&fs::read(reports.join("registries.json"))?)?;

    let mut ids = Vec::new();
    for &(field, state, dir, packet) in PACKETS {
        let id = packets[state][dir][format!("minecraft:{packet}")]["protocol_id"]
            .as_i64()
            .ok_or_else(|| anyhow!("{state}/{dir}/{packet} missing from packets.json"))?;
        ids.push((field, id));
    }
    let mut states = Vec::new();
    for &(field, block) in BLOCKS {
        let id = blocks[block]["states"]
            .as_array()
            .and_then(|s| s.iter().find(|s| s["default"].as_bool() == Some(true)))
            .and_then(|s| s["id"].as_i64())
            .ok_or_else(|| anyhow!("{block} has no default state in blocks.json"))?;
        states.push((field, id));
    }

    let player_entity =
        builtin["minecraft:entity_type"]["entries"]["minecraft:player"]["protocol_id"]
            .as_i64()
            .ok_or_else(|| anyhow!("minecraft:player missing from registries.json"))?;

    // Registry entries: every JSON file under data/minecraft/<registry>/ in the jar.
    let mut registries: BTreeMap<&str, Vec<String>> =
        synced.iter().map(|r| (*r, Vec::new())).collect();
    let names: Vec<String> = jar
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect();
    for path in &names {
        let Some(rest) = path.strip_prefix("data/minecraft/") else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(".json") else {
            continue;
        };
        for reg in synced {
            if let Some(entry) = stem.strip_prefix(reg).and_then(|s| s.strip_prefix('/')) {
                registries
                    .get_mut(reg)
                    .unwrap()
                    .push(format!("minecraft:{entry}"));
            }
        }
    }
    let mut entries = 0;
    for list in registries.values_mut() {
        list.sort();
        entries += list.len();
    }
    for required in ["dimension_type", "worldgen/biome", "damage_type"] {
        if registries.get(required).is_none_or(|l| l.is_empty()) {
            bail!("no entries found for {required}: is this a vanilla client jar?");
        }
    }
    log(format!("{} registries, {entries} entries", synced.len()));

    // Tags: the client needs them before it can load the registries (enchantments
    // and others refer to item tags). Network IDs: report protocol_id for built-in
    // registries, index in the sorted entry list for the synchronized ones.
    let mut ids_by_registry: BTreeMap<String, HashMap<String, i32>> = BTreeMap::new();
    if let Some(map) = builtin.as_object() {
        for (reg, v) in map {
            let mut m = HashMap::new();
            for (entry, e) in v["entries"].as_object().into_iter().flatten() {
                if let Some(id) = e["protocol_id"].as_i64() {
                    m.insert(entry.clone(), id as i32);
                }
            }
            ids_by_registry.insert(reg.trim_start_matches("minecraft:").to_owned(), m);
        }
    }
    for (reg, list) in &registries {
        let m = list
            .iter()
            .enumerate()
            .map(|(i, e)| (e.clone(), i as i32))
            .collect();
        ids_by_registry.insert((*reg).to_owned(), m);
    }
    let (tags, tag_count, dropped) = build_tags(&mut jar, &names, &ids_by_registry)?;
    log(format!(
        "{tag_count} tags ({} bytes){}",
        tags.len(),
        if dropped.is_empty() {
            String::new()
        } else {
            format!(", skipped: {}", dropped.join(", "))
        }
    ));

    let src = render(
        protocol,
        &name,
        &ids,
        &states,
        player_entity,
        synced,
        &registries,
    );
    fs::create_dir_all(&opts.out_dir)?;
    let path = opts.out_dir.join(format!("v{protocol}.rs"));
    fs::write(&path, src)?;
    let formatted = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .arg(&path)
        .status();
    if !formatted.is_ok_and(|s| s.success()) {
        log("rustfmt failed: run cargo fmt before committing".into());
    }
    fs::write(opts.out_dir.join(format!("v{protocol}_tags.bin")), &tags)?;
    let _ = fs::remove_dir_all(&tmp);
    log(format!("wrote {}", path.display()));
    Ok(())
}

/// Tag name to its values as written: an entry or `#tag`, and whether it is required.
type RawTags = BTreeMap<String, Vec<(String, bool)>>;

/// Builds the body of Update Tags (without the packet id): VarInt registry count,
/// then per registry its identifier and VarInt tag count, then per tag its name and
/// a VarInt-prefixed list of VarInt entry IDs. Tag references are resolved; a tag
/// with a missing required entry is dropped, as the vanilla loader does.
fn build_tags(
    jar: &mut zip::ZipArchive<fs::File>,
    names: &[String],
    ids: &BTreeMap<String, HashMap<String, i32>>,
) -> Result<(Vec<u8>, usize, Vec<String>)> {
    // registry -> tag name -> raw values
    let mut raw: BTreeMap<&str, RawTags> = BTreeMap::new();
    for path in names {
        let Some(rest) = path.strip_prefix("data/minecraft/tags/") else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(".json") else {
            continue;
        };
        let Some((reg, tag)) = ids
            .keys()
            .filter(|r| stem.starts_with(&format!("{r}/")))
            .max_by_key(|r| r.len())
            .map(|r| (r.as_str(), &stem[r.len() + 1..]))
        else {
            continue; // tags of a registry the client does not have (structures, ...)
        };
        let json: Value = serde_json::from_str(&read_entry(jar, path)?)?;
        let mut values = Vec::new();
        for v in json["values"].as_array().into_iter().flatten() {
            match v {
                Value::String(s) => values.push((s.clone(), true)),
                Value::Object(o) => values.push((
                    o.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    o.get("required").and_then(Value::as_bool).unwrap_or(true),
                )),
                _ => {}
            }
        }
        raw.entry(reg)
            .or_default()
            .insert(format!("minecraft:{tag}"), values);
    }

    fn resolve(
        tag: &str,
        tags: &RawTags,
        ids: &HashMap<String, i32>,
        memo: &mut HashMap<String, Option<Vec<i32>>>,
        stack: &mut Vec<String>,
    ) -> Option<Vec<i32>> {
        if let Some(done) = memo.get(tag) {
            return done.clone();
        }
        if stack.iter().any(|t| t == tag) {
            return None; // cycle
        }
        stack.push(tag.to_owned());
        let mut out = Vec::new();
        let mut ok = tags.contains_key(tag);
        for (value, required) in tags.get(tag).into_iter().flatten() {
            let found = if let Some(inner) = value.strip_prefix('#') {
                resolve(inner, tags, ids, memo, stack)
            } else {
                ids.get(value).map(|&i| vec![i])
            };
            match found {
                Some(v) => out.extend(v),
                None if *required => ok = false,
                None => {}
            }
        }
        stack.pop();
        let mut dedup = Vec::new();
        for i in out {
            if !dedup.contains(&i) {
                dedup.push(i);
            }
        }
        let result = ok.then_some(dedup);
        memo.insert(tag.to_owned(), result.clone());
        result
    }

    let mut out = Vec::new();
    let mut count = 0;
    let mut dropped = Vec::new();
    varint(raw.len() as i32, &mut out);
    for (reg, tags) in &raw {
        string(&format!("minecraft:{reg}"), &mut out);
        let mut memo = HashMap::new();
        let mut resolved = Vec::new();
        for name in tags.keys() {
            match resolve(name, tags, &ids[*reg], &mut memo, &mut Vec::new()) {
                Some(v) => resolved.push((name, v)),
                None => dropped.push(format!("{reg}/{name}")),
            }
        }
        varint(resolved.len() as i32, &mut out);
        for (name, entries) in resolved {
            count += 1;
            string(name, &mut out);
            varint(entries.len() as i32, &mut out);
            for e in entries {
                varint(e, &mut out);
            }
        }
    }
    Ok((out, count, dropped))
}

fn varint(v: i32, out: &mut Vec<u8>) {
    let mut v = v as u32;
    loop {
        if v & !0x7f == 0 {
            out.push(v as u8);
            return;
        }
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
}

fn string(s: &str, out: &mut Vec<u8>) {
    varint(s.len() as i32, out);
    out.extend_from_slice(s.as_bytes());
}

fn read_entry(jar: &mut zip::ZipArchive<fs::File>, name: &str) -> Result<String> {
    let mut s = String::new();
    jar.by_name(name)
        .with_context(|| format!("{name} not in the jar"))?
        .read_to_string(&mut s)?;
    Ok(s)
}

/// Libraries the version JSON lists for this OS, plus the client jar.
fn classpath(mc: &Path, meta: &Value, jar: &Path) -> Result<Vec<PathBuf>> {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    };
    let mut cp = Vec::new();
    for lib in meta["libraries"].as_array().into_iter().flatten() {
        if let Some(rules) = lib["rules"].as_array() {
            let mut allowed = false;
            for r in rules {
                let matches = r["os"]["name"].as_str().is_none_or(|n| n == os);
                if matches {
                    allowed = r["action"].as_str() == Some("allow");
                }
            }
            if !allowed {
                continue;
            }
        }
        if let Some(p) = lib["downloads"]["artifact"]["path"].as_str() {
            let full = mc.join("libraries").join(p);
            if full.is_file() {
                cp.push(full);
            }
        }
    }
    if cp.is_empty() {
        bail!("no libraries found; start this version once in the launcher to download them");
    }
    cp.push(jar.to_path_buf());
    Ok(cp)
}

fn render(
    protocol: i32,
    name: &str,
    ids: &[(&str, i64)],
    states: &[(&str, i64)],
    player_entity: i64,
    order: &[&str],
    registries: &BTreeMap<&str, Vec<String>>,
) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "//! Minecraft {name} (protocol {protocol}). Generated by `kilotools datagen` from the\n\
         //! vanilla client's data generator reports and data files. Do not edit by hand.\n"
    );
    let _ = writeln!(s, "use super::{{Blocks, Data, Ids, Registry}};\n");
    let _ = writeln!(s, "pub const DATA: Data = Data {{");
    let _ = writeln!(s, "    protocol: {protocol},");
    let _ = writeln!(s, "    tags: include_bytes!(\"v{protocol}_tags.bin\"),");
    let _ = writeln!(s, "    name: {name:?},");
    let _ = writeln!(s, "    ids: Ids {{");
    for (field, id) in ids {
        let _ = writeln!(s, "        {field}: 0x{id:02X},");
    }
    let _ = writeln!(s, "    }},");
    let _ = writeln!(s, "    blocks: Blocks {{");
    for (field, id) in states {
        let _ = writeln!(s, "        {field}: {id},");
    }
    let _ = writeln!(s, "    }},");
    let _ = writeln!(s, "    player_entity: {player_entity},");
    let _ = writeln!(s, "    registries: &[");
    for reg in order {
        let entries = &registries[reg];
        let _ = writeln!(s, "        Registry {{");
        let _ = writeln!(s, "            id: \"minecraft:{reg}\",");
        if entries.is_empty() {
            let _ = writeln!(s, "            entries: &[],");
        } else {
            let _ = writeln!(s, "            entries: &[");
            for e in entries {
                let _ = writeln!(s, "                {e:?},");
            }
            let _ = writeln!(s, "            ],");
        }
        let _ = writeln!(s, "        }},");
    }
    let _ = writeln!(s, "    ],");
    let _ = writeln!(s, "}};");
    s
}
