//! What the overworld is made from: the parts of the game's data that
//! `src/world/generate/vanilla` reads, in one compressed JSON file.

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

/// The registries it needs, and whether only what is in the overworld.
const REGISTRIES: [(&str, bool); 9] = [
    ("density_function", true),
    ("noise", false),
    ("material_rule", true),
    ("material_condition", false),
    ("carver", false),
    ("biome", false),
    ("feature", false),
    ("placed_feature", false),
    ("block_state_provider", false),
];

/// What matters of a biome.
const BIOME: [&str; 6] = [
    "temperature",
    "temperature_modifier",
    "downfall",
    "has_precipitation",
    "carvers",
    "features",
];

const TAGS: &str = "data/minecraft/tags/block/";

/// `extracted` is the second file of `Extract.java`, `read` reads a file of the jar.
pub fn pack(
    extracted: &str,
    names: &[String],
    mut read: impl FnMut(&str) -> Result<Value>,
) -> Result<Vec<u8>> {
    let mut all = Map::new();
    for (registry, overworld) in REGISTRIES {
        let folder = format!("data/minecraft/worldgen/{registry}/");
        let mut entries = Map::new();
        for (path, name) in files(names, &folder) {
            // The Nether and the End have folders of their own.
            if overworld && name.contains('/') && !name.starts_with("overworld/") {
                continue;
            }
            let mut value = read(path)?;
            if registry == "biome"
                && let Some(biome) = value.as_object_mut()
            {
                biome.retain(|k, _| BIOME.contains(&k.as_str()));
            }
            entries.insert(name.to_owned(), value);
        }
        if entries.is_empty() {
            bail!("nothing in {folder}");
        }
        all.insert(registry.to_owned(), entries.into());
    }
    all.insert(
        "settings".to_owned(),
        read("data/minecraft/worldgen/noise_settings/overworld.json")?,
    );

    let mut raw = Map::new();
    for (path, name) in files(names, TAGS) {
        raw.insert(name.to_owned(), read(path)?["values"].take());
    }
    let mut tags = Map::new();
    for name in raw.keys() {
        let mut blocks = Vec::new();
        resolve(&raw, name, &mut blocks)?;
        tags.insert(name.clone(), blocks.into());
    }
    all.insert("block_tag".to_owned(), tags.into());

    let mut climates = Vec::new();
    for line in extracted.lines() {
        let (kind, rest) = line.split_once('\t').context("an extracted line")?;
        if kind == "F" {
            all.insert("states".to_owned(), rest.into());
            continue;
        }
        let mut row = Vec::new();
        for (i, field) in rest.split('\t').enumerate() {
            row.push(match i {
                0 => json!(field),
                _ => json!(field.parse::<i64>()?),
            });
        }
        climates.push(Value::from(row));
    }
    if climates.is_empty() || !all.contains_key("states") {
        bail!("the climates of biomes or the block states are missing");
    }
    all.insert("climate".to_owned(), climates.into());
    let text = serde_json::to_vec(&Value::from(all))?;
    Ok(miniz_oxide::deflate::compress_to_vec_zlib(&text, 9))
}

/// Paths and names of a folder's JSON files.
fn files<'a>(names: &'a [String], folder: &str) -> Vec<(&'a str, &'a str)> {
    let name = |p: &'a String| p.strip_prefix(folder)?.strip_suffix(".json");
    let mut all: Vec<_> = names
        .iter()
        .filter_map(|p| Some((p.as_str(), name(p)?)))
        .collect();
    all.sort_unstable();
    all
}

/// The blocks of a tag, with those of the tags in it, in order.
fn resolve(raw: &Map<String, Value>, name: &str, out: &mut Vec<String>) -> Result<()> {
    let values = raw.get(name).and_then(Value::as_array);
    for v in values.with_context(|| format!("no tag {name}"))? {
        let id = v.as_str().or_else(|| v["id"].as_str());
        let id = id.with_context(|| format!("an entry of {name}"))?;
        if let Some(tag) = id.strip_prefix('#') {
            resolve(raw, short(tag), out)?;
        } else if !out.iter().any(|b| b == short(id)) {
            out.push(short(id).to_owned());
        }
    }
    Ok(())
}

fn short(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_what_is_needed() {
        let mut names: Vec<String> = REGISTRIES
            .iter()
            .map(|(r, _)| format!("data/minecraft/worldgen/{r}/a.json"))
            .collect();
        names.push("data/minecraft/worldgen/density_function/end/b.json".into());
        names.push(format!("{TAGS}one.json"));
        names.push(format!("{TAGS}two/three.json"));
        let data = pack("C\tplains\t-5\t7\nF\t00ff", &names, |path| {
            Ok(if path.ends_with("one.json") {
                json!({"values": ["minecraft:stone", "#minecraft:two/three"]})
            } else if path.ends_with("three.json") {
                json!({"values": ["minecraft:stone", {"id": "minecraft:dirt"}]})
            } else {
                json!({"features": [], "effects": 1})
            })
        });
        let text = miniz_oxide::inflate::decompress_to_vec_zlib(&data.unwrap()).unwrap();
        let v: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(v["block_tag"]["one"], json!(["stone", "dirt"]));
        assert_eq!(v["climate"], json!([["plains", -5, 7]]));
        assert_eq!(v["states"], "00ff");
        assert_eq!(v["biome"]["a"], json!({"features": []}));
        assert!(v["density_function"].get("end/b").is_none());
        assert!(pack("", &names, |_| Ok(json!({"values": []}))).is_err());
    }
}
