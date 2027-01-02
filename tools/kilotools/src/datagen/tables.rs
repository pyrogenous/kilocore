//! The game data shared by every protocol: blocks, block states, items and drops.
//!
//! Kilocore thinks in the IDs of the newest supported version, [`CANONICAL`]. This module
//! writes that version's data as constant tables (`src/data/tables.rs` in the server
//! crate) and, for the older versions, the ID ranges that translate to theirs.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

/// The version whose block state and item IDs the server uses internally.
pub const CANONICAL: &str = "26.3";

/// Tag members by registry and tag name, resolved to network IDs.
pub type Tags = BTreeMap<String, BTreeMap<String, Vec<i32>>>;

pub struct Input<'a> {
    /// Output of `Extract.java`.
    pub extract: &'a str,
    /// The `blocks.json` report.
    pub blocks: &'a Value,
    pub tags: &'a Tags,
    /// Item name (without namespace) to its components report.
    pub components: &'a BTreeMap<String, Value>,
    /// Block name (without namespace) to its loot table.
    pub loot: &'a BTreeMap<String, Value>,
    pub version: &'a str,
}

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

pub fn camel(s: &str) -> String {
    let c: String = s
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect();
    if c.starts_with(|c: char| c.is_ascii_digit()) {
        format!("N{c}")
    } else {
        c
    }
}

/// Index of `x` in `list`, added if new.
fn intern<T: PartialEq>(list: &mut Vec<T>, x: T) -> usize {
    list.iter().position(|y| *y == x).unwrap_or_else(|| {
        list.push(x);
        list.len() - 1
    })
}

/// Offset of `run` in `pool`, appended if it is not there yet.
fn intern_run<T: PartialEq + Clone>(pool: &mut Vec<T>, run: &[T]) -> usize {
    if run.is_empty() {
        return 0;
    }
    pool.windows(run.len())
        .position(|w| w == run)
        .unwrap_or_else(|| {
            pool.extend_from_slice(run);
            pool.len() - run.len()
        })
}

#[derive(Clone, PartialEq, Debug)]
struct Drop {
    item: i64,
    /// Out of 65535.
    chance: u16,
    min: u8,
    max: u8,
    extra: u8,
    extra_chance: u8,
    last: bool,
}

struct Block {
    id: usize,
    name: String,
    item: i64,
    hardness: f32,
    needs_tool: bool,
    replaceable: bool,
    classes: Vec<String>,
    first: i64,
    default: i64,
    props: Vec<(String, Vec<String>)>,
    /// (opacity, light, flags, fluid, shape), one per state.
    states: Vec<(u8, u8, u8, String, String)>,
}

impl Block {
    fn is(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }

    fn prop(&self, name: &str) -> Option<&[String]> {
        self.props
            .iter()
            .find(|p| p.0 == name)
            .map(|p| p.1.as_slice())
    }

    /// Property values of the state at `index`.
    fn values(&self, mut index: usize) -> HashMap<&str, &str> {
        let mut out = HashMap::new();
        for (name, values) in self.props.iter().rev() {
            out.insert(name.as_str(), values[index % values.len()].as_str());
            index /= values.len();
        }
        out
    }

    /// How the block chooses its state when a player places it.
    fn place(&self) -> &'static str {
        let six = self.prop("facing").is_some_and(|v| v.len() == 6);
        let first = |list: &[(&str, &'static str)]| {
            list.iter().find(|(c, _)| self.is(c)).map(|&(_, kind)| kind)
        };
        first(&[
            ("StairBlock", "Stairs"),
            ("SlabBlock", "Slab"),
            ("RotatedPillarBlock", "Axis"),
            ("DoorBlock", "Door"),
            ("TrapDoorBlock", "Trapdoor"),
            ("FenceGateBlock", "Along"),
            ("AbstractBedBlock", "Bed"),
            ("AnvilBlock", "Sideways"),
            ("DoublePlantBlock", "DoublePlant"),
            ("FaceAttachedHorizontalDirectionalBlock", "Attached"),
            ("CrossCollisionBlock", "Connected"),
            ("WallBlock", "Wall"),
            ("LeavesBlock", "Leaves"),
            ("WallTorchBlock", "OnWall"),
            ("RedstoneWallTorchBlock", "OnWall"),
            ("LadderBlock", "OnWall"),
            ("WallSignBlock", "OnWall"),
            ("WallHangingSignBlock", "OnWall"),
            ("WallBannerBlock", "OnWall"),
            ("WallSkullBlock", "OnWall"),
            ("BaseCoralWallFanBlock", "OnWall"),
            ("TripWireHookBlock", "OnWall"),
            ("RodBlock", "ClickedFace"),
            ("ShulkerBoxBlock", "ClickedFace"),
            ("AmethystClusterBlock", "ClickedFace"),
            ("ObserverBlock", "Look"),
        ])
        .unwrap_or(match () {
            () if six => "LookOpposite",
            () if self.prop("rotation").is_some() => "Rotation",
            () if self.prop("facing").is_some() => "Opposite",
            () => "Simple",
        })
    }

    /// What must be next to the block for it to stay.
    fn support(&self) -> &'static str {
        let on = |c: &[&str]| c.iter().any(|c| self.is(c));
        // The last two stand on water, which nothing removes yet.
        if on(&["AttachedStemBlock", "SeaPickleBlock"]) || self.name == "minecraft:lily_pad" {
            "None"
        } else if on(&["VegetationBlock", "SugarCaneBlock", "CactusBlock"]) {
            "Soil"
        } else if self.place() == "OnWall" {
            "Behind"
        } else if self.place() == "Attached" {
            "Attached"
        } else if on(&[
            "BaseTorchBlock",
            "DoorBlock",
            "BasePressurePlateBlock",
            "BaseRailBlock",
            "RedstoneWireBlock",
            "DiodeBlock",
            "CarpetBlock",
            "SnowLayerBlock",
            "AbstractCandleBlock",
            "StandingSignBlock",
            "BannerBlock",
            "BaseCoralPlantTypeBlock",
            "CakeBlock",
        ]) {
            "Below"
        } else {
            "None"
        }
    }
}

/// What the S lines say about a run of states.
type StateFields = (u8, u8, u8, String, String);

fn parse_blocks(input: &Input) -> Result<Vec<Block>> {
    let mut out: Vec<Block> = Vec::new();
    // The state runs of the block being read: (first state, fields).
    let mut runs: Vec<(i64, StateFields)> = Vec::new();
    let mut lines = input.extract.lines().peekable();
    while let Some(line) = lines.next() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "B" => {
                let name = f[2].to_owned();
                let report = &input.blocks[&name];
                let states = report["states"].as_array().context("states")?;
                let first = states[0]["id"].as_i64().context("id")?;
                let default = states
                    .iter()
                    .find(|s| s["default"] == true)
                    .and_then(|s| s["id"].as_i64())
                    .context("default state")?;
                // The report sorts the property lists by name, but numbers the states
                // in the order of each state's own property map: last one fastest.
                let names: Vec<&String> = states[0]["properties"]
                    .as_object()
                    .map(|o| o.keys().collect())
                    .unwrap_or_default();
                let mut props: Vec<(String, Vec<String>, usize)> = names
                    .into_iter()
                    .map(|p| {
                        let values = report["properties"][p]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect::<Vec<_>>();
                        let start = states[0]["properties"][p].as_str();
                        let stride = states
                            .iter()
                            .position(|s| s["properties"][p].as_str() != start)
                            .unwrap_or(states.len());
                        (p.clone(), values, stride)
                    })
                    .collect();
                props.sort_by_key(|p| std::cmp::Reverse(p.2));
                let block = Block {
                    id: f[1].parse()?,
                    item: f[3].parse()?,
                    hardness: f[4].parse()?,
                    needs_tool: f[5] == "true",
                    replaceable: f[6] == "true",
                    classes: f[9].split(',').map(str::to_owned).collect(),
                    first,
                    default,
                    props: props.into_iter().map(|p| (p.0, p.1)).collect(),
                    states: Vec::new(),
                    name,
                };
                for (i, s) in states.iter().enumerate() {
                    let want: HashMap<&str, &str> = s["properties"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter_map(|(k, v)| Some((k.as_str(), v.as_str()?)))
                        .collect();
                    if block.values(i) != want || s["id"].as_i64() != Some(first + i as i64) {
                        bail!("{}: unexpected state numbering", block.name);
                    }
                }
                runs.clear();
                let count = states.len();
                while let Some(l) = lines.next_if(|l| l.starts_with("S\t")) {
                    let f: Vec<&str> = l.split('\t').collect();
                    runs.push((
                        f[2].parse()?,
                        (
                            f[3].parse()?,
                            f[4].parse()?,
                            f[5].parse()?,
                            f[6].into(),
                            f[7].into(),
                        ),
                    ));
                }
                let mut block = block;
                block.states = (0..count as i64)
                    .map(|i| {
                        let at = runs.partition_point(|r| r.0 <= first + i);
                        runs[at - 1].1.clone()
                    })
                    .collect();
                if block.id != out.len() {
                    bail!("block ids are not consecutive at {}", block.name);
                }
                out.push(block);
            }
            "I" => {}
            other => bail!("unexpected line {other}"),
        }
    }
    Ok(out)
}

/// Evaluates block loot tables without enchantments: silk touch and fortune do not
/// exist in the server yet, explosions neither.
struct Loot<'a> {
    items: &'a HashMap<String, i64>,
    values: HashMap<&'a str, &'a str>,
    shears: bool,
    unknown: &'a mut HashSet<String>,
}

impl Loot<'_> {
    fn condition(&mut self, c: &Value) -> f64 {
        if let Some(name) = c.as_str() {
            return match short(name) {
                "tool/can_shear" => self.shears as u8 as f64,
                "tool/can_silk_touch" => 0.0,
                other => {
                    self.unknown.insert(format!("condition {other}"));
                    1.0
                }
            };
        }
        if let Some(all) = c.as_array() {
            return all.iter().map(|c| self.condition(c)).product();
        }
        match c["type"].as_str().map(short).unwrap_or_default() {
            "" | "survives_explosion" | "location_check" | "entity_properties" => 1.0,
            "match_tool" => 0.0,
            "match_block" => {
                let ok = c["state"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .all(|(k, v)| self.values.get(k.as_str()).copied() == v.as_str());
                ok as u8 as f64
            }
            "table_bonus" => c["chances"][0].as_f64().unwrap_or(1.0),
            "random_chance" => c["chance"].as_f64().unwrap_or(1.0),
            "inverted" => 1.0 - self.condition(&c["term"]),
            "any_of" => c["terms"]
                .as_array()
                .into_iter()
                .flatten()
                .fold(0.0, |a, c| f64::max(a, self.condition(c))),
            "all_of" => c["terms"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| self.condition(c))
                .product(),
            other => {
                self.unknown.insert(format!("condition {other}"));
                1.0
            }
        }
    }

    fn modify(&mut self, m: &Value, d: &mut Drop) {
        if let Some(all) = m.as_array() {
            for m in all {
                self.modify(m, d);
            }
            return;
        }
        if !m["condition"].is_null() && self.condition(&m["condition"]) == 0.0 {
            return;
        }
        match m["type"].as_str().map(short).unwrap_or_default() {
            "set_count" => {
                let c = &m["count"];
                let n = |v: &Value| v.as_f64().unwrap_or(0.0).max(0.0) as u8;
                let add = m["add"] == true;
                let (min, max, extra, p) = match c["type"].as_str().map(short) {
                    Some("uniform") => (n(&c["min"]), n(&c["max"]), 0, 0),
                    Some("binomial") => (
                        0,
                        0,
                        n(&c["n"]),
                        (c["p"].as_f64().unwrap_or(0.0) * 255.0) as u8,
                    ),
                    _ => (n(c), n(c), 0, 0),
                };
                if add {
                    (d.min, d.max) = (d.min + min, d.max + max);
                } else {
                    (d.min, d.max) = (min, max);
                }
                (d.extra, d.extra_chance) = (extra, p);
            }
            "apply_bonus"
                if short(m["formula"].as_str().unwrap_or_default())
                    == "binomial_with_bonus_count" =>
            {
                d.extra = m["parameters"]["extra"].as_u64().unwrap_or(0) as u8;
                d.extra_chance =
                    (m["parameters"]["probability"].as_f64().unwrap_or(0.0) * 255.0) as u8;
            }
            "limit_count" => {
                if let Some(max) = m["limit"]["max"].as_u64() {
                    d.max = d.max.min(max as u8);
                }
            }
            // Fortune adds nothing at level 0; the others need data we do not keep yet.
            "apply_bonus" | "explosion_decay" | "copy_components" | "copy_state" | "" => {}
            other => {
                self.unknown.insert(format!("function {other}"));
            }
        }
    }

    /// Appends the entry's outcomes in the order they are tried.
    fn entry(&mut self, e: &Value, chance: f64, mods: &[&Value], out: &mut Vec<Drop>) {
        let chance = chance
            * match &e["condition"] {
                Value::Null => 1.0,
                c => self.condition(c),
            };
        if chance <= 0.0 {
            return;
        }
        match e["type"].as_str().map(short).unwrap_or_default() {
            "alternatives" => {
                for c in e["children"].as_array().into_iter().flatten() {
                    self.entry(c, chance, mods, out);
                }
            }
            "item" => {
                let Some(&item) = e["name"].as_str().and_then(|n| self.items.get(n)) else {
                    self.unknown.insert(format!("item {}", e["name"]));
                    return;
                };
                let mut d = Drop {
                    item,
                    chance: (chance * 65535.0).round() as u16,
                    min: 1,
                    max: 1,
                    extra: 0,
                    extra_chance: 0,
                    last: false,
                };
                self.modify(&e["modifier"], &mut d);
                for m in mods {
                    self.modify(m, &mut d);
                }
                if d.max > 0 || d.extra > 0 {
                    out.push(d);
                }
            }
            other => {
                self.unknown.insert(format!("entry {other}"));
            }
        }
    }

    fn table(&mut self, t: &Value) -> Vec<Drop> {
        let mut out = Vec::new();
        for pool in t["pools"].as_array().into_iter().flatten() {
            let chance = match &pool["condition"] {
                Value::Null => 1.0,
                c => self.condition(c),
            };
            let mods = [&pool["modifier"], &t["modifier"]];
            let mut list = Vec::new();
            for e in pool["entries"].as_array().into_iter().flatten() {
                self.entry(e, chance, &mods, &mut list);
            }
            // Nothing after an entry that always succeeds can be reached.
            if let Some(i) = list.iter().position(|d| d.chance == u16::MAX) {
                list.truncate(i + 1);
            }
            if let Some(d) = list.last_mut() {
                d.last = true;
            }
            out.append(&mut list);
        }
        out
    }
}

const STATE_WATER: u8 = 64;
const STATE_LAVA: u8 = 128;

const NEEDS_TOOL: u8 = 1;
const REPLACEABLE: u8 = 2;
const UNIFORM_STATES: u8 = 4;
const UNIFORM_DROPS: u8 = 8;
const OPENS: u8 = 16;
const CLIMBABLE: u8 = 32;
const SOIL: u8 = 64;
const GRAVITY: u8 = 128;

/// Renders `tables.rs`; `log` hears about loot features that were left out.
/// The Rust tables, and the names behind the numbers in them: one line each for blocks,
/// items, properties and property values, separated by spaces.
pub fn render(input: &Input, log: &mut dyn FnMut(String)) -> Result<(String, String)> {
    let blocks = parse_blocks(input)?;
    let tag = |registry: &str, name: &str| -> Result<HashSet<i64>> {
        Ok(input
            .tags
            .get(registry)
            .and_then(|t| t.get(&format!("minecraft:{name}")))
            .ok_or_else(|| anyhow!("no {registry} tag {name}"))?
            .iter()
            .map(|&i| i as i64)
            .collect())
    };
    let motion = tag("block", "blocks_motion_in_heightmap")?;
    let motion_no_leaves = tag("block", "blocks_motion_in_heightmap_no_leaves")?;
    let climbable = tag("block", "climbable")?;
    let soil: HashSet<i64> = ["dirt", "sand", "supports_vegetation"]
        .iter()
        .filter_map(|t| tag("block", t).ok())
        .flatten()
        .collect();

    struct Item {
        name: String,
        block: i64,
        wall: i64,
    }
    let mut items = Vec::new();
    let mut item_ids = HashMap::new();
    for line in input.extract.lines().filter(|l| l.starts_with("I\t")) {
        let f: Vec<&str> = line.split('\t').collect();
        item_ids.insert(f[2].to_owned(), items.len() as i64);
        items.push(Item {
            name: f[2].to_owned(),
            block: f[3].parse()?,
            wall: f[4].parse()?,
        });
    }

    // Properties and their values, as enums.
    let (mut props, mut values): (Vec<String>, Vec<String>) = Default::default();
    let mut value_lists: Vec<Vec<String>> = Vec::new();
    let mut prop_sets: Vec<Vec<(usize, usize)>> = Vec::new();
    // Per state: what it is like, and what it drops.
    let mut shapes: Vec<String> = vec!["-".into()];
    let mut infos: Vec<(usize, u8, u8, u8)> = Vec::new();
    let mut state_runs: Vec<u16> = Vec::new();
    let mut drops: Vec<Drop> = Vec::new();
    let mut drop_lists: Vec<(usize, usize, usize, usize)> = vec![(0, 0, 0, 0)];
    let mut drop_runs: Vec<u16> = Vec::new();
    let mut unknown = HashSet::new();
    let mut rows = String::new();

    for b in &blocks {
        let id = b.id as i64;
        let set: Vec<(usize, usize)> = b
            .props
            .iter()
            .map(|(name, vals)| {
                for v in vals {
                    intern(&mut values, v.clone());
                }
                (
                    intern(&mut props, name.clone()),
                    intern(&mut value_lists, vals.clone()),
                )
            })
            .collect();
        let set = intern(&mut prop_sets, set);

        let mut info = Vec::new();
        for (opacity, light, java, fluid, shape) in &b.states {
            // Bits 0 to 3 are Extract.java's: air, solid render, sturdy top, sturdy side.
            let mut flags = *java;
            let wet = fluid != "-";
            if motion.contains(&id) || wet {
                flags |= 16;
            }
            if motion_no_leaves.contains(&id) || wet {
                flags |= 32;
            }
            if fluid.contains("water") {
                flags |= STATE_WATER;
            }
            if fluid.contains("lava") {
                flags |= STATE_LAVA;
            }
            let shape = intern(&mut shapes, shape.clone());
            info.push(intern(&mut infos, (shape, *light, *opacity, flags)) as u16);
        }
        let mut flags = 0;
        let uniform = info.iter().all(|i| *i == info[0]);
        let states = if uniform {
            flags |= UNIFORM_STATES;
            info[0] as usize
        } else {
            intern_run(&mut state_runs, &info)
        };

        let mut lists = Vec::new();
        if let Some(table) = input.loot.get(short(&b.name)) {
            for i in 0..b.states.len() {
                let mut eval = |shears| {
                    Loot {
                        items: &item_ids,
                        values: b.values(i),
                        shears,
                        unknown: &mut unknown,
                    }
                    .table(table)
                };
                let (hand, shears) = (eval(false), eval(true));
                let at = intern_run(&mut drops, &hand);
                let shears_at = intern_run(&mut drops, &shears);
                let list = (at, hand.len(), shears_at, shears.len());
                lists.push(intern(&mut drop_lists, list) as u16);
            }
        } else {
            lists.push(0);
        }
        let dropped = if lists.iter().all(|l| *l == lists[0]) {
            flags |= UNIFORM_DROPS;
            lists[0] as usize
        } else {
            intern_run(&mut drop_runs, &lists)
        };

        let wooden_door = b.prop("open").is_some()
            && (b.is("DoorBlock") || b.is("TrapDoorBlock") || b.is("FenceGateBlock"))
            && !b.name.contains("iron_");
        for (on, bit) in [
            (b.needs_tool, NEEDS_TOOL),
            (b.replaceable, REPLACEABLE),
            (wooden_door, OPENS),
            (climbable.contains(&id), CLIMBABLE),
            (soil.contains(&id), SOIL),
            (b.is("FallingBlock"), GRAVITY),
        ] {
            if on {
                flags |= bit;
            }
        }
        let _ = writeln!(
            rows,
            "    b({}, {}, {}, {:?}, {set}, Place::{}, Support::{}, {flags}, {states}, {dropped}),",
            b.first,
            b.default,
            b.item,
            b.hardness,
            b.place(),
            b.support(),
        );
    }
    if !unknown.is_empty() {
        let mut u: Vec<_> = unknown.into_iter().collect();
        u.sort();
        log(format!("loot features left out: {}", u.join(", ")));
    }

    // Items and tools. Each rule: a set of blocks, its speed and whether it drops.
    let block_ids: HashMap<&str, usize> = blocks.iter().map(|b| (b.name.as_str(), b.id)).collect();
    let mut sets: Vec<Vec<u64>> = Vec::new();
    let mut tools: Vec<String> = vec!["Tool { rules: &[], damage: 0 }".into()];
    let mut item_rows = String::new();
    for i in &items {
        let c = &input
            .components
            .get(short(&i.name))
            .ok_or_else(|| anyhow!("no components report for {}", i.name))?["components"];
        let mut tool = 0;
        if let Some(t) = c["minecraft:tool"].as_object() {
            let mut rules = String::new();
            for r in t["rules"].as_array().into_iter().flatten() {
                let mut bits = vec![0u64; blocks.len().div_ceil(64)];
                let names: Vec<&str> = match &r["blocks"] {
                    Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                    v => v.as_str().into_iter().collect(),
                };
                for n in names {
                    if let Some(t) = n.strip_prefix('#') {
                        for b in tag("block", short(t))? {
                            bits[b as usize / 64] |= 1 << (b % 64);
                        }
                    } else if let Some(&b) = block_ids.get(n) {
                        bits[b / 64] |= 1 << (b % 64);
                    }
                }
                let _ = write!(
                    rules,
                    "Rule {{ blocks: {}, speed: {:?}, correct: {:?} }}, ",
                    intern(&mut sets, bits),
                    r["speed"].as_f64().map(|s| s as f32),
                    r["correct_for_drops"].as_bool()
                );
            }
            let damage = t
                .get("damage_per_block")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            tool = intern(
                &mut tools,
                format!("Tool {{ rules: &[{rules}], damage: {damage} }}"),
            );
        }
        let food = &c["minecraft:food"];
        let eat_ticks = match c["minecraft:consumable"].as_object() {
            Some(o) if food.is_object() => {
                let seconds = o.get("consume_seconds").and_then(Value::as_f64);
                (seconds.unwrap_or(1.6) * 20.0).round() as u8
            }
            _ => 0,
        };
        let slot = match c["minecraft:equippable"]["slot"].as_str() {
            Some("head") => 1,
            Some("chest") => 2,
            Some("legs") => 3,
            Some("feet") => 4,
            Some("offhand") => 5,
            _ => 0,
        };
        let _ = writeln!(
            item_rows,
            "    i({}, {}, {}, {}, {tool}, {slot}, {}, {:?}, {eat_ticks}, {}),",
            c["minecraft:max_stack_size"].as_u64().unwrap_or(64),
            c["minecraft:max_damage"].as_u64().unwrap_or(0),
            i.block.max(0),
            i.wall.max(0),
            food["nutrition"].as_u64().unwrap_or(0),
            food["saturation"].as_f64().unwrap_or(0.0) as f32,
            food["can_always_eat"].as_bool().unwrap_or(false),
        );
    }

    let mut s = String::new();
    let _ = writeln!(
        s,
        "//! Blocks, block states, items and drops of Minecraft {}. Generated by `kilotools\n\
         //! datagen` from the vanilla client. Do not edit by hand.\n\n\
         use super::{{BlockId, BlockInfo, Drop, DropList, ItemId, ItemInfo, Place, Rule, Shape, StateInfo, Support, Tool, b, d, i}};\n",
        input.version
    );
    let mut enums = |name: &str, list: &[String]| {
        let _ = writeln!(
            s,
            "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n#[allow(dead_code)]\npub enum {name} {{"
        );
        for v in list {
            let _ = writeln!(s, "    {},", camel(v));
        }
        let _ = writeln!(s, "}}\n");
    };
    enums("Prop", &props);
    enums("Value", &values);
    let _ = writeln!(
        s,
        "/// Properties of a kind of block, slowest changing first.\n\
         pub static PROPS: [&[(Prop, &[Value])]; {}] = [",
        prop_sets.len()
    );
    for set in &prop_sets {
        let list: Vec<String> = set
            .iter()
            .map(|&(p, v)| format!("(Prop::{}, VALUES_{v})", camel(&props[p])))
            .collect();
        let _ = writeln!(s, "    &[{}],", list.join(", "));
    }
    let _ = writeln!(s, "];\n");
    for (i, list) in value_lists.iter().enumerate() {
        let list: Vec<String> = list
            .iter()
            .map(|v| format!("Value::{}", camel(v)))
            .collect();
        let _ = writeln!(s, "const VALUES_{i}: &[Value] = &[{}];", list.join(", "));
    }
    let _ = writeln!(
        s,
        "\n/// Collision boxes in 1/32 block: from x, y, z to x, y, z.\npub static SHAPES: [Shape; {}] = [",
        shapes.len()
    );
    for shape in &shapes {
        let boxes: Vec<String> = shape
            .split(';')
            .filter(|b| *b != "-")
            .map(|b| {
                let c: Vec<String> = b
                    .split(',')
                    .map(|c| {
                        let v = c.parse::<f64>().unwrap_or(0.0) * 32.0;
                        (v.round() as i8).to_string()
                    })
                    .collect();
                format!("[{}]", c.join(", "))
            })
            .collect();
        let _ = writeln!(s, "    &[{}],", boxes.join(", "));
    }
    let _ = writeln!(
        s,
        "];\n\npub static STATES: [StateInfo; {}] = [",
        infos.len()
    );
    for (shape, light, opacity, flags) in &infos {
        let _ = writeln!(
            s,
            "    StateInfo {{ shape: {shape}, light: {light}, opacity: {opacity}, flags: {flags} }},"
        );
    }
    let nums = |v: &[u16]| v.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
    let _ = writeln!(
        s,
        "];\n\n/// Indices into `STATES`, one run per block whose states differ.\n\
         pub static STATE_RUNS: [u16; {}] = [{}];\n",
        state_runs.len(),
        nums(&state_runs)
    );
    let _ = writeln!(s, "pub static DROPS: [Drop; {}] = [", drops.len());
    for x in &drops {
        let _ = writeln!(
            s,
            "    d({}, {}, {}, {}, {}, {}, {}),",
            x.item, x.chance, x.min, x.max, x.extra, x.extra_chance, x.last
        );
    }
    let _ = writeln!(
        s,
        "];\n\npub static DROP_LISTS: [DropList; {}] = [",
        drop_lists.len()
    );
    for (a, n, c, m) in &drop_lists {
        let _ = writeln!(
            s,
            "    DropList {{ hand: ({a}, {n}), shears: ({c}, {m}) }},"
        );
    }
    let _ = writeln!(
        s,
        "];\n\n/// Indices into `DROP_LISTS`, one run per block whose states drop different things.\n\
         pub static DROP_RUNS: [u16; {}] = [{}];\n",
        drop_runs.len(),
        nums(&drop_runs)
    );
    let _ = writeln!(
        s,
        "pub static BLOCK_SETS: [[u64; {}]; {}] = [",
        blocks.len().div_ceil(64),
        sets.len()
    );
    for bits in &sets {
        let hex: Vec<String> = bits.iter().map(|b| format!("0x{b:x}")).collect();
        let _ = writeln!(s, "    [{}],", hex.join(", "));
    }
    let _ = writeln!(s, "];\n\npub static TOOLS: [Tool; {}] = [", tools.len());
    for t in &tools {
        let _ = writeln!(s, "    {t},");
    }
    let _ = writeln!(
        s,
        "];\n\npub static BLOCKS: [BlockInfo; {}] = [\n{rows}];\n\n\
         pub static ITEMS: [ItemInfo; {}] = [\n{item_rows}];\n",
        blocks.len(),
        items.len()
    );
    let last = blocks.last().context("no blocks")?;
    let _ = writeln!(
        s,
        "#[cfg(test)]\npub const STATE_COUNT: u16 = {};\n",
        last.first + last.states.len() as i64
    );
    let mut names = |module: &str, ty: &str, list: &mut dyn Iterator<Item = &str>| {
        let _ = writeln!(
            s,
            "#[allow(dead_code)]\npub mod {module} {{\n    use super::{ty};"
        );
        for (i, n) in list.enumerate() {
            let _ = writeln!(
                s,
                "    pub const {}: {ty} = {ty}({i});",
                short(n).to_ascii_uppercase()
            );
        }
        let _ = writeln!(s, "}}\n");
    };
    names(
        "block",
        "BlockId",
        &mut blocks.iter().map(|b| b.name.as_str()),
    );
    names("item", "ItemId", &mut items.iter().map(|i| i.name.as_str()));
    log(format!(
        "{} blocks, {} states ({} kinds, {} shapes), {} items, {} drops",
        blocks.len(),
        last.first + last.states.len() as i64,
        infos.len(),
        shapes.len(),
        items.len(),
        drops.len()
    ));
    let line = |list: &mut dyn Iterator<Item = &str>| {
        let names: Vec<&str> = list.map(short).collect();
        names.join(" ") + "\n"
    };
    let names = line(&mut blocks.iter().map(|b| b.name.as_str()))
        + &line(&mut items.iter().map(|i| i.name.as_str()))
        + &line(&mut props.iter().map(String::as_str))
        + &line(&mut values.iter().map(String::as_str));
    Ok((s, names))
}

/// A name in an older version that looks closest to one it does not have.
fn stand_in(name: &str) -> Vec<String> {
    let n = short(name);
    let mut out = vec![n.replace("poplar", "oak")];
    if n.contains("poplar_leaves") {
        out.push("oak_leaves".into());
    }
    for (suffix, block) in [
        ("_slab", "smooth_stone_slab"),
        ("_stairs", "stone_stairs"),
        ("_wall", "cobblestone_wall"),
        ("_bed", "white_bed"),
        ("shrub", "short_grass"),
        ("mushroom", "red_mushroom"),
        ("spike", "pointed_dripstone"),
    ] {
        if n.ends_with(suffix) {
            out.push(block.into());
        }
    }
    out.push("stone".into());
    out.into_iter().map(|n| format!("minecraft:{n}")).collect()
}

/// ID translations from [`CANONICAL`] to another version, as `(first, first there)`
/// pairs: an ID belongs to the last pair at or before it. `back` only has the items
/// both versions know, as `(first there, count, first)`.
pub struct Remap {
    pub states: Vec<(i64, i64)>,
    pub items: Vec<(i64, i64)>,
    pub items_back: Vec<(i64, i64, i64)>,
    pub entities: Vec<(i64, i64)>,
    pub block_entities: Vec<(i64, i64)>,
}

/// The ranges of a built-in registry. What the other version lacks becomes `or`.
fn remap_registry(here: &Value, there: &Value, name: &str, or: &str) -> Result<Vec<(i64, i64)>> {
    let id = |v: &Value, e: &str| v[name]["entries"][e]["protocol_id"].as_i64();
    let entries = here[name]["entries"].as_object().context("no registry")?;
    let mut list: Vec<(i64, &String)> = entries
        .iter()
        .filter_map(|(n, e)| Some((e["protocol_id"].as_i64()?, n)))
        .collect();
    list.sort_unstable();
    let mut out = Vec::new();
    for (i, n) in list {
        let to = id(there, n).or_else(|| id(there, or));
        push_range(&mut out, i, to.context("no stand-in")?);
    }
    Ok(out)
}

fn push_range(out: &mut Vec<(i64, i64)>, from: i64, to: i64) {
    if out.last().is_none_or(|&(f, t)| to - t != from - f) {
        out.push((from, to));
    }
}

pub fn remap(
    canonical: (&Value, &Value),
    other: (&Value, &Value),
    log: &mut dyn FnMut(String),
) -> Result<Remap> {
    let states = |v: &Value| -> Option<(i64, usize)> {
        let s = v["states"].as_array()?;
        Some((s[0]["id"].as_i64()?, s.len()))
    };
    let mut list: Vec<(&String, i64, usize)> = canonical
        .0
        .as_object()
        .context("blocks report")?
        .iter()
        .filter_map(|(n, v)| states(v).map(|(f, c)| (n, f, c)))
        .collect();
    list.sort_by_key(|b| b.1);
    let mut out = Remap {
        states: Vec::new(),
        items: Vec::new(),
        items_back: Vec::new(),
        entities: remap_registry(
            canonical.1,
            other.1,
            "minecraft:entity_type",
            "minecraft:marker",
        )?,
        block_entities: remap_registry(
            canonical.1,
            other.1,
            "minecraft:block_entity_type",
            "minecraft:comparator",
        )?,
    };
    let mut missing = 0;
    for (name, first, count) in list {
        if let Some((there, n)) = states(&other.0[name]) {
            if n != count {
                bail!("{name} has {count} states here and {n} there");
            }
            push_range(&mut out.states, first, there);
            continue;
        }
        missing += 1;
        let (there, n) = stand_in(name)
            .iter()
            .find_map(|n| states(&other.0[n]))
            .context("no stand-in")?;
        if n == count {
            push_range(&mut out.states, first, there);
        } else {
            for i in 0..count as i64 {
                out.states.push((first + i, there)); // only its first state fits
            }
        }
    }
    let entries = |v: &Value| -> BTreeMap<i64, String> {
        v["minecraft:item"]["entries"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(n, e)| Some((e["protocol_id"].as_i64()?, n.clone())))
            .collect()
    };
    let there: HashMap<String, i64> = entries(other.1).into_iter().map(|(i, n)| (n, i)).collect();
    for (id, name) in entries(canonical.1) {
        if let Some(&t) = there.get(&name) {
            push_range(&mut out.items, id, t);
            match out.items_back.last_mut() {
                Some((f, n, c)) if *f + *n == t && *c + *n == id => *n += 1,
                _ => out.items_back.push((t, 1, id)),
            }
        } else {
            let t = stand_in(&name)
                .iter()
                .find_map(|n| there.get(n))
                .copied()
                .context("no stand-in item")?;
            push_range(&mut out.items, id, t);
        }
    }
    out.items_back.sort();
    log(format!(
        "{} state ranges, {} item ranges, {missing} blocks shown as another one",
        out.states.len(),
        out.items.len()
    ));
    Ok(out)
}
