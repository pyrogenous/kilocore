//! Tables for the rules of the game: recipes, fuel, weapons, armor, mobs, what they drop
//! and where they appear, and which blocks have a block entity. Written to
//! `src/data/rules.rs` in the server crate.

use super::tables::Tags;
use anyhow::{Context, Result, anyhow};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

pub struct Input<'a> {
    /// The third output of `Extract.java`.
    pub extract: &'a str,
    pub builtin: &'a Value,
    pub tags: &'a Tags,
    pub components: &'a BTreeMap<String, Value>,
    /// Every file under `data/minecraft/` this module asks for, by path from there.
    pub files: &'a BTreeMap<String, Value>,
    pub version: &'a str,
}

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// The files [`render`] needs.
pub fn wants(path: &str) -> bool {
    path.ends_with(".json")
        && [
            "recipe/",
            "loot_table/entities/",
            "worldgen/biome/",
            "context_int_provider/cooking/",
        ]
        .iter()
        .any(|d| path.starts_with(d))
}

/// Lowest and highest value of a number provider.
fn range(v: &Value, or: (f64, f64)) -> (f64, f64) {
    if let Some(n) = v.as_f64() {
        return (n, n);
    }
    let part = |names: [&str; 2]| names.iter().find_map(|n| v[*n].as_f64());
    match (
        part(["min", "min_inclusive"]),
        part(["max", "max_inclusive"]),
    ) {
        (Some(a), Some(b)) => (a, b),
        _ => or,
    }
}

/// One or many: some fields hold a single object where others have a list.
fn many(v: &Value) -> Vec<&Value> {
    match v {
        Value::Null => Vec::new(),
        Value::Array(a) => a.iter().collect(),
        v => vec![v],
    }
}

struct Items<'a> {
    ids: HashMap<&'a str, i64>,
    tags: &'a Tags,
    /// Sets of items, each sorted.
    sets: Vec<Vec<i64>>,
}

impl Items<'_> {
    fn id(&self, name: &str) -> Result<i64> {
        self.ids
            .get(name)
            .copied()
            .ok_or_else(|| anyhow!("no item {name}"))
    }

    /// The number of an ingredient: an item, a tag or a list of them.
    fn ingredient(&mut self, v: &Value) -> Result<usize> {
        let mut set = Vec::new();
        for name in many(v) {
            let name = name.as_str().context("an ingredient that is not a name")?;
            match name.strip_prefix('#') {
                Some(tag) => {
                    let tags = self.tags.get("item").context("no item tags")?;
                    let tag = tags.get(tag).ok_or_else(|| anyhow!("no tag {tag}"))?;
                    set.extend(tag.iter().map(|i| *i as i64));
                }
                None => set.push(self.id(name)?),
            }
        }
        set.sort_unstable();
        set.dedup();
        Ok(self.sets.iter().position(|s| *s == set).unwrap_or_else(|| {
            self.sets.push(set);
            self.sets.len() - 1
        }))
    }
}

/// A chance out of 65535 for the conditions the server understands, whether a player
/// must have made the kill, or `None` if it never holds here.
fn condition(v: &Value) -> Option<(f64, bool)> {
    let (mut chance, mut player) = (1.0, false);
    for c in many(v) {
        match c["type"].as_str().map(short)? {
            "killed_by_player" => player = true,
            "random_chance" => chance *= c["chance"].as_f64()?,
            "random_chance_with_enchanted_bonus" => {
                chance *= c["unenchanted_chance"].as_f64()?;
            }
            "all_of" => {
                let (c, p) = condition(&c["terms"])?;
                chance *= c;
                player |= p;
            }
            _ => return None,
        }
    }
    Some((chance, player))
}

pub fn render(input: &Input, log: &mut dyn FnMut(String)) -> Result<(String, String)> {
    let entries = |registry: &str| -> Result<Vec<(&str, i64)>> {
        let map = input.builtin[format!("minecraft:{registry}")]["entries"].as_object();
        let map = map.ok_or_else(|| anyhow!("no registry {registry}"))?;
        Ok(map
            .iter()
            .filter_map(|(n, e)| Some((n.as_str(), e["protocol_id"].as_i64()?)))
            .collect())
    };
    let mut items = Items {
        ids: entries("item")?.into_iter().collect(),
        tags: input.tags,
        sets: Vec::new(),
    };
    let under = |dir: &'static str| {
        let files = input.files.iter();
        files.filter_map(move |(p, v)| Some((p.strip_prefix(dir)?.strip_suffix(".json")?, v)))
    };

    // Recipes.
    let (mut crafting, mut cooking, mut cutting) = (String::new(), String::new(), String::new());
    let (mut n_crafting, mut n_cooking, mut n_cutting) = (0, 0, 0);
    let (mut smithing, mut n_smithing) = (String::new(), 0);
    let mut left_out: BTreeMap<String, usize> = BTreeMap::new();
    for (name, r) in under("recipe/") {
        let kind = short(r["type"].as_str().context("a recipe without type")?);
        let result = &r["result"];
        let count = result["count"].as_i64().unwrap_or(1);
        // What the server cannot give an item is no recipe here.
        let plain = result["components"].is_null();
        let mut skip = || *left_out.entry(kind.to_owned()).or_default() += 1;
        match kind {
            _ if !plain => skip(),
            "crafting_shaped" => {
                let rows: Vec<Vec<char>> = many(&r["pattern"])
                    .iter()
                    .filter_map(|l| Some(l.as_str()?.chars().collect()))
                    .collect();
                let mut cells = Vec::new();
                for c in rows.iter().flatten() {
                    cells.push(match c {
                        ' ' => 0,
                        c => 1 + items.ingredient(&r["key"][c.to_string()])?,
                    });
                }
                let width = rows.first().map_or(0, Vec::len);
                let out = items.id(result["id"].as_str().context(name.to_owned())?)?;
                let _ = writeln!(crafting, "    c({width}, &{cells:?}, {out}, {count}),");
                n_crafting += 1;
            }
            "crafting_shapeless" | "crafting_transmute" | "crafting_decorated_pot" => {
                let parts = match kind {
                    "crafting_shapeless" => many(&r["ingredients"]),
                    "crafting_transmute" => vec![&r["input"], &r["material"]],
                    _ => {
                        skip();
                        continue;
                    }
                };
                let mut cells = Vec::new();
                for p in parts {
                    cells.push(1 + items.ingredient(p)?);
                }
                let Some(out) = result["id"].as_str() else {
                    skip();
                    continue;
                };
                let out = items.id(out)?;
                let _ = writeln!(crafting, "    c(0, &{cells:?}, {out}, {count}),");
                n_crafting += 1;
            }
            "smelting" | "blasting" | "smoking" | "campfire_cooking" => {
                let from = items.ingredient(&r["ingredient"])?;
                let out = items.id(result["id"].as_str().context(name.to_owned())?)?;
                let ticks = r["cookingtime"].as_i64().unwrap_or(200);
                let kind = match kind {
                    "smelting" => "Smelting",
                    "blasting" => "Blasting",
                    "smoking" => "Smoking",
                    _ => "Campfire",
                };
                let _ = writeln!(
                    cooking,
                    "    Cook {{ kind: Cooking::{kind}, from: {from}, to: {out}, ticks: {ticks} }},"
                );
                n_cooking += 1;
            }
            "stonecutting" => {
                let from = items.ingredient(&r["ingredient"])?;
                let out = items.id(result["id"].as_str().context(name.to_owned())?)?;
                let _ = writeln!(cutting, "    ({from}, {out}, {count}),");
                n_cutting += 1;
            }
            "smithing_transform" => {
                let parts = ["template", "base", "addition"];
                let mut set = Vec::new();
                for p in parts {
                    set.push(items.ingredient(&r[p])?);
                }
                let out = items.id(result["id"].as_str().context(name.to_owned())?)?;
                let _ = writeln!(smithing, "    ({set:?}, {out}),");
                n_smithing += 1;
            }
            _ => skip(),
        }
    }
    log(format!(
        "{n_crafting} crafting, {n_cooking} cooking, {n_cutting} stonecutting and \
         {n_smithing} smithing recipes; left out: {left_out:?}"
    ));

    // Fuel, weapons and armor.
    let (mut fuel, mut gear) = (Vec::new(), Vec::new());
    for (name, c) in input.components {
        let c = &c["components"];
        let id = items.id(&format!("minecraft:{name}"))?;
        if let Some(time) = c["minecraft:cooking_fuel"]["burn_time"].as_str() {
            let file = format!("context_int_provider/{}.json", short(time));
            let v = input.files.get(&file).ok_or_else(|| anyhow!("no {file}"))?;
            let ticks = v["left"].as_i64().or(v.as_i64());
            fuel.push((id, ticks.ok_or_else(|| anyhow!("{file}: no time"))?));
        }
        let (mut damage, mut speed, mut armor, mut tough) = (0.0, 0.0, 0.0, 0.0);
        for m in many(&c["minecraft:attribute_modifiers"]) {
            let amount = m["amount"].as_f64().unwrap_or(0.0) as f32;
            match m["type"].as_str().map(short) {
                Some("attack_damage") => damage += amount,
                Some("attack_speed") => speed += amount,
                Some("armor") => armor += amount,
                Some("armor_toughness") => tough += amount,
                _ => {}
            }
        }
        if [damage, speed, armor, tough] != [0.0; 4] {
            gear.push((id, [damage, speed, armor, tough]));
        }
    }
    fuel.sort_unstable();
    gear.sort_by_key(|g| g.0);

    // Mobs and their drops.
    let mut mobs = String::new();
    let mut mob_names = Vec::new();
    let mut mob_ids = HashMap::new();
    let (mut drops, mut n_drops) = (String::new(), 0);
    for line in input.extract.lines().filter(|l| l.starts_with("M\t")) {
        let f: Vec<&str> = line.split('\t').collect();
        let (id, name) = (f[1], f[2]);
        if f[5] == "misc" && !matches!(name, "villager" | "iron_golem" | "snow_golem") {
            continue; // players, armor stands
        }
        let first = n_drops;
        let table = input.files.get(&format!("loot_table/entities/{name}.json"));
        for pool in table.iter().flat_map(|t| many(&t["pools"])) {
            let Some((chance, player)) = condition(&pool["condition"]) else {
                continue;
            };
            let entries: Vec<&Value> = many(&pool["entries"])
                .into_iter()
                .filter(|e| e["type"] == "minecraft:item" && condition(&e["condition"]).is_some())
                .collect();
            // One of them at random: as alternatives, each with its share of what is left.
            for (i, e) in entries.iter().enumerate() {
                let mut count = (1.0, 1.0);
                for m in many(&e["modifier"]) {
                    if m["type"] == "minecraft:set_count" {
                        count = range(&m["count"], count);
                    }
                }
                let item = items.id(e["name"].as_str().context("a drop without name")?)?;
                // The pool's own chance has to come up before one is chosen.
                let share = chance / entries.len() as f64;
                let left = 1.0 - share * i as f64;
                let _ = writeln!(
                    drops,
                    "    MobDrop {{ item: ItemId({item}), chance: {}, min: {}, max: {}, player: {player}, last: {} }},",
                    (share / left * 65535.0).round().min(65535.0) as u32,
                    count.0.max(0.0) as u8,
                    count.1 as u8,
                    i + 1 == entries.len()
                );
                n_drops += 1;
            }
        }
        mob_ids.insert(format!("minecraft:{name}"), mob_names.len());
        mob_names.push(name);
        let n: Vec<f32> = f[6..]
            .iter()
            .map(|n| n.parse::<f64>().map(|n| n as f32))
            .collect::<Result<_, _>>()?;
        let _ = writeln!(
            mobs,
            "    MobInfo {{ entity: {id}, width: {:?}, height: {:?}, category: Category::{}, \
             health: {:?}, speed: {:?}, damage: {:?}, armor: {:?}, sight: {:?}, steady: {:?}, \
             drops: ({first}, {}) }},",
            f[3].parse::<f32>()?,
            f[4].parse::<f32>()?,
            super::tables::camel(f[5]),
            n[0],
            n[1],
            n[2],
            n[3],
            n[4],
            n[5],
            n_drops - first,
        );
    }

    // Which mobs appear in which biome.
    let (mut spawns, mut runs, mut n_spawns) = (String::new(), Vec::new(), 0);
    let mut biomes: Vec<(&str, &Value)> = under("worldgen/biome/").collect();
    biomes.sort_by_key(|b| b.0);
    for (_, biome) in &biomes {
        let first = n_spawns;
        let rule = &biome["attributes"]["minecraft:gameplay/natural_mob_spawns"];
        let lists = [&rule["argument"], rule]
            .into_iter()
            .find_map(|r| r["spawns_by_category"].as_object());
        for s in lists.into_iter().flatten().flat_map(|(_, l)| many(l)) {
            let Some(mob) = s["type"].as_str().and_then(|t| mob_ids.get(t)) else {
                continue;
            };
            let (min, max) = range(&s["count"], (1.0, 1.0));
            let weight = s["weight"].as_i64().unwrap_or(1);
            let _ = writeln!(
                spawns,
                "    Spawn {{ mob: Mob({mob}), weight: {weight}, min: {min}, max: {max} }},"
            );
            n_spawns += 1;
        }
        runs.push((first, n_spawns - first));
    }
    log(format!(
        "{} mobs with {n_drops} drops, {n_spawns} places in {} biomes",
        mob_names.len(),
        biomes.len()
    ));

    let mut block_entities: Vec<(i64, i64)> = Vec::new();
    for line in input.extract.lines().filter(|l| l.starts_with("E\t")) {
        let f: Vec<&str> = line.split('\t').collect();
        block_entities.push((f[1].parse()?, f[2].parse()?));
    }
    block_entities.sort_unstable();

    let mut s = format!(
        "//! Recipes, gear, mobs and block entities of Minecraft {}. Generated by `kilotools\n\
         //! datagen` from the vanilla client's data files. Do not edit by hand.\n\n\
         use super::{{\n    Category, Cook, Cooking, Craft, Gear, ItemId, Mob, MobDrop, MobInfo, Spawn, craft as c,\n}};\n\n",
        input.version
    );
    let _ = writeln!(
        s,
        "/// Items that can take the same place in a recipe, sorted.\n\
         pub static INGREDIENTS: [&[u16]; {}] = [",
        items.sets.len()
    );
    for set in &items.sets {
        let _ = writeln!(s, "    &{set:?},");
    }
    let _ = writeln!(
        s,
        "];\n\npub static CRAFTING: [Craft; {n_crafting}] = [\n{crafting}];\n\n\
         pub static COOKING: [Cook; {n_cooking}] = [\n{cooking}];\n\n\
         /// Template, base and addition, and the result.\n\
         pub static SMITHING: [([u16; 3], u16); {n_smithing}] = [\n{smithing}];\n\n\
         /// Ticks an item burns in a furnace, by item.\n\
         pub static FUEL: [(u16, u16); {}] = {fuel:?};\n",
        fuel.len()
    );
    let _ = writeln!(s, "pub static GEAR: [Gear; {}] = [", gear.len());
    for (id, [damage, speed, armor, toughness]) in &gear {
        let _ = writeln!(
            s,
            "    Gear {{ item: {id}, damage: {damage:?}, speed: {speed:?}, armor: {armor:?}, toughness: {toughness:?} }},"
        );
    }
    let _ = writeln!(
        s,
        "];\n\npub static MOBS: [MobInfo; {}] = [\n{mobs}];\n\n\
         pub static MOB_DROPS: [MobDrop; {n_drops}] = [\n{drops}];\n\n\
         pub static SPAWNS: [Spawn; {n_spawns}] = [\n{spawns}];\n\n\
         /// Ranges of `SPAWNS`, by biome.\n\
         pub static BIOME_SPAWNS: [(u16, u16); {}] = {runs:?};\n\n\
         /// Block and the type of its block entity, by block.\n\
         pub static BLOCK_ENTITIES: [(u16, u16); {}] = {block_entities:?};\n",
        mob_names.len(),
        runs.len(),
        block_entities.len(),
    );
    let _ = writeln!(
        s,
        "#[allow(dead_code)]\npub mod mob {{\n    use super::Mob;"
    );
    for (i, n) in mob_names.iter().enumerate() {
        let name = n.to_ascii_uppercase();
        let _ = writeln!(s, "    pub const {name}: Mob = Mob({i});");
    }
    let _ = writeln!(s, "}}");

    let mut types = entries("block_entity_type")?;
    types.sort_by_key(|t| t.1);
    let types: Vec<&str> = types.iter().map(|t| short(t.0)).collect();
    Ok((s, format!("{}\n{}\n", mob_names.join(" "), types.join(" "))))
}
