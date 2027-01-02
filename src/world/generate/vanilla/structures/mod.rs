//! Villages, shipwrecks and everything else that was built before players came.
//!
//! Where a structure is, and of which templates it is made, follows from the seed alone:
//! every chunk works out the structures around it and builds its own part of them. They
//! are put up before plants grow.

mod beard;
mod jigsaw;
mod loot;
mod pools;
mod template;

pub use beard::Beard;
pub use template::{block_named, state_of};

use super::Blocks;
use super::blocks::{Pos, add, water_source};
use super::choice::{Height, list, pick};
use super::random::{Legacy, Random, position_seed};
use crate::data::{BlockState, Prop, Value, block};
use crate::save::nbt::{Compound, Tag};
use crate::world::generate::pack::Pack;
use crate::world::{Biome, BlockPos, Chunk, ChunkPos, Contents, MIN_Y};
use beard::{Adapt, REACH};
use loot::Loot;
use pools::{Element, Library, Processors, names};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use template::{Bounds, Template, Turn};

/// What structures need to know about the land, which is the land without them.
pub struct Land<'a> {
    /// The first free place above the ground and the sea.
    pub surface: &'a dyn Fn(i32, i32) -> i32,
    /// The same without the sea.
    pub floor: &'a dyn Fn(i32, i32) -> i32,
    pub biome: &'a dyn Fn(Pos) -> Biome,
}

/// How a structure is only built in some of the places it could be.
#[derive(Clone, Copy)]
enum Rarity {
    Always,
    Salted(f32),
    Outposts(f32),
    Treasures(f32),
    Mines(f32),
}

/// Structures that share places.
struct Set {
    name: String,
    /// Which kinds, and how often each. One that is not known here is never built, but
    /// has its part in the choice.
    kinds: Vec<(Option<usize>, i32)>,
    spacing: i32,
    separation: i32,
    triangular: bool,
    salt: i32,
    rarity: Rarity,
    /// Not within so many chunks of another set.
    away: Option<(String, i32)>,
    /// How many chunks far its structures can reach.
    reach: i32,
}

struct Portal {
    weight: f32,
    place: String,
    mossy: f32,
    cold: bool,
    air: f32,
}

enum Shape {
    Jigsaw(Box<JigsawShape>),
    Shipwreck {
        beached: bool,
    },
    Igloo,
    Ruin {
        warm: bool,
        large: f32,
        cluster: f32,
    },
    Portal(Vec<Portal>),
    Treasure,
}

enum StartHeight {
    Fixed(i32),
    Random(Height),
}

struct JigsawShape {
    start: String,
    anchor: Option<String>,
    depth: i32,
    height: StartHeight,
    on_ground: bool,
    expands: bool,
    reach: [i32; 2],
    padding: [i32; 2],
    aliases: Json,
}

struct Kind {
    biomes: Vec<Biome>,
    adapt: Adapt,
    /// Does not fill the blocks that could be under water.
    dry: bool,
    shape: Shape,
}

/// What is put up at a place.
enum Body {
    Element(Arc<Element>),
    Template {
        template: Arc<Template>,
        processors: Arc<Processors>,
        skips_air: bool,
        /// Loot for its markers.
        chests: &'static str,
    },
    /// A buried chest.
    Chest,
}

struct Piece {
    at: Pos,
    turn: Turn,
    bounds: Bounds,
    body: Body,
    floor: i32,
    joints: Vec<Pos>,
}

/// A structure at its place.
pub struct Start {
    pieces: Vec<Piece>,
    bounds: Bounds,
    adapt: Adapt,
    dry: bool,
}

/// What comes with the blocks of a chunk.
#[derive(Default)]
pub struct Extras {
    /// Blocks that hold something, and what.
    pub contents: Vec<(Pos, Arc<Compound>)>,
    pub mobs: Vec<Compound>,
}

/// By the number of the set and the chunk.
type Starts = HashMap<(usize, ChunkPos), Option<Arc<Start>>>;

pub struct Structures {
    seed: i64,
    library: Library,
    loot: Loot,
    sets: Vec<Set>,
    kinds: Vec<Kind>,
    starts: Mutex<Starts>,
}

/// More than there are around players who are far from each other.
const MAX_STARTS: usize = 4096;

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

fn salted(seed: i64, x: i32, z: i32, salt: i32) -> Legacy {
    let own = i64::from(x).wrapping_mul(341_873_128_712);
    let own = own.wrapping_add(i64::from(z).wrapping_mul(132_897_987_541));
    Legacy::new(own.wrapping_add(seed).wrapping_add(i64::from(salt)))
}

impl Set {
    fn new(name: &str, v: &Json, kinds: &HashMap<String, (usize, i32)>) -> Option<Self> {
        let p = &v["placement"];
        if p["type"] != "minecraft:random_spread" {
            return None;
        }
        let of = |v: &Json, k: &str| v[k].as_i64().unwrap_or(0) as i32;
        let mut reach = 0;
        let mut own = Vec::new();
        for s in list(&v["structures"]) {
            let kind = kinds.get(short(s["structure"].as_str()?));
            own.push((kind.map(|k| k.0), of(s, "weight").max(1)));
            reach = reach.max(kind.map_or(0, |k| k.1));
        }
        if own.iter().all(|k| k.0.is_none()) {
            return None;
        }
        let chance = p["frequency"].as_f64().unwrap_or(1.0) as f32;
        let away = &p["exclusion_zone"];
        Some(Self {
            name: name.to_owned(),
            kinds: own,
            spacing: of(p, "spacing").max(1),
            separation: of(p, "separation"),
            triangular: p["spread_type"] == "triangular",
            salt: of(p, "salt"),
            rarity: match p["frequency_reduction_method"].as_str() {
                _ if chance >= 1.0 => Rarity::Always,
                Some("legacy_type_1") => Rarity::Outposts(chance),
                Some("legacy_type_2") => Rarity::Treasures(chance),
                Some("legacy_type_3") => Rarity::Mines(chance),
                _ => Rarity::Salted(chance),
            },
            away: (away["other_set"].as_str())
                .map(|o| (short(o).to_owned(), of(away, "chunk_count"))),
            reach,
        })
    }

    /// The place in a cell of the grid.
    fn place(&self, seed: i64, x: i32, z: i32) -> ChunkPos {
        let mut r = salted(seed, x, z, self.salt);
        let room = (self.spacing - self.separation).max(1);
        let mut off = || match self.triangular {
            true => (r.below(room) + r.below(room)) / 2,
            false => r.below(room),
        };
        let (dx, dz) = (off(), off());
        (x * self.spacing + dx, z * self.spacing + dz)
    }

    fn is_at(&self, seed: i64, (x, z): ChunkPos) -> bool {
        let cell = (x.div_euclid(self.spacing), z.div_euclid(self.spacing));
        self.place(seed, cell.0, cell.1) == (x, z) && self.lucky(seed, x, z)
    }

    fn lucky(&self, seed: i64, x: i32, z: i32) -> bool {
        match self.rarity {
            Rarity::Always => true,
            Rarity::Salted(c) => salted(seed, self.salt, x, z).float() < c,
            Rarity::Outposts(c) => {
                let mut r = Legacy::new(i64::from(x >> 4 ^ (z >> 4) << 4) ^ seed);
                r.bits(32);
                r.below((1.0 / c) as i32) == 0
            }
            Rarity::Treasures(c) => salted(seed, x, z, 10_387_320).float() < c,
            Rarity::Mines(c) => Legacy::for_large_feature(seed, x, z).double() < f64::from(c),
        }
    }
}

impl Kind {
    /// `None` for those that are built by the game's code, not from templates.
    fn new(v: &Json, pack: &Pack) -> Option<(Self, i32)> {
        let biomes = names(pack, "worldgen/biome", &v["biomes"]);
        let int = |k: &str| v[k].as_i64().unwrap_or(0) as i32;
        let float = |v: &Json, k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
        let shape = match short(v["type"].as_str()?) {
            "jigsaw" => {
                let far = &v["max_distance_from_center"];
                let side = far.as_i64().or(far["horizontal"].as_i64()).unwrap_or(80);
                let tall = far.as_i64().or(far["vertical"].as_i64()).unwrap_or(4064);
                let padding = &v["dimension_padding"];
                let pad = |k: &str| padding.as_i64().or(padding[k].as_i64()).unwrap_or(0);
                Shape::Jigsaw(Box::new(JigsawShape {
                    start: short(v["start_pool"].as_str()?).to_owned(),
                    anchor: (v["start_jigsaw_name"].as_str()).map(|n| short(n).to_owned()),
                    depth: int("size"),
                    // One that is given must not take a random number.
                    height: match &v["start_height"] {
                        v if v["type"].is_null() => StartHeight::Fixed(super::surface::anchor(v)),
                        v => StartHeight::Random(Height::new(v)),
                    },
                    on_ground: !v["project_start_to_heightmap"].is_null(),
                    expands: v["use_expansion_hack"] == true,
                    reach: [side as i32, tall as i32],
                    padding: [pad("bottom") as i32, pad("top") as i32],
                    aliases: v["pool_aliases"].clone(),
                }))
            }
            "shipwreck" => Shape::Shipwreck {
                beached: v["is_beached"] == true,
            },
            "igloo" => Shape::Igloo,
            "ocean_ruin" => Shape::Ruin {
                warm: v["biome_temp"] == "warm",
                large: float(v, "large_probability"),
                cluster: float(v, "cluster_probability"),
            },
            "ruined_portal" => {
                let setups = list(&v["setups"]).map(|s| Portal {
                    weight: float(s, "weight"),
                    place: s["placement"].as_str().unwrap_or_default().to_owned(),
                    mossy: float(s, "mossiness"),
                    cold: s["can_be_cold"] == true,
                    air: float(s, "air_pocket_probability"),
                });
                Shape::Portal(setups.collect())
            }
            "buried_treasure" => Shape::Treasure,
            _ => return None,
        };
        let reach = match &shape {
            Shape::Jigsaw(j) => (j.reach[0] + REACH) / 16 + 1,
            Shape::Treasure => 1,
            _ => 3,
        };
        let kind = Self {
            biomes: biomes.iter().filter_map(|b| Biome::by_name(b)).collect(),
            adapt: Adapt::by_name(v["terrain_adaptation"].as_str()),
            dry: v["liquid_settings"] == "ignore_waterlogging",
            shape,
        };
        Some((kind, reach))
    }
}

/// Other pools than the ones that are named, chosen once for the whole structure.
fn aliases(v: &Json, r: &mut Legacy, out: &mut Vec<(String, String)>) {
    let weighted = |all: &Json, r: &mut Legacy| -> Option<Json> {
        let weight = |e: &Json| e["weight"].as_i64().unwrap_or(1) as i32;
        let total = list(all).map(weight).sum::<i32>();
        if total <= 0 {
            return None;
        }
        let mut at = r.below(total);
        let found = list(all).find(|e| {
            at -= weight(e);
            at < 0
        });
        found.map(|e| e["data"].clone())
    };
    let text = |v: &Json| short(v.as_str().unwrap_or_default()).to_owned();
    for a in list(v) {
        match short(a["type"].as_str().unwrap_or_default()) {
            "direct" => out.push((text(&a["alias"]), text(&a["target"]))),
            "random" => {
                let target = weighted(&a["targets"], r).unwrap_or_default();
                out.push((text(&a["alias"]), text(&target)));
            }
            "random_group" => {
                let group = weighted(&a["groups"], r).unwrap_or_default();
                aliases(&group, r, out);
            }
            _ => {}
        }
    }
}

const BEACHED: [&str; 11] = [
    "with_mast",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];
const SUNKEN: [&str; 20] = [
    "with_mast",
    "upsidedown_full",
    "upsidedown_fronthalf",
    "upsidedown_backhalf",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "upsidedown_full_degraded",
    "upsidedown_fronthalf_degraded",
    "upsidedown_backhalf_degraded",
    "sideways_full_degraded",
    "sideways_fronthalf_degraded",
    "sideways_backhalf_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];

/// Mean and lowest height of the ground in a box.
fn level(b: &Bounds, height: &dyn Fn(i32, i32) -> i32) -> (i32, i32) {
    let (mut sum, mut n, mut low) = (0, 0, i32::MAX);
    for z in (b.min[2]..=b.max[2]).step_by(3) {
        for x in (b.min[0]..=b.max[0]).step_by(3) {
            let y = height(x, z);
            (sum, n, low) = (sum + y, n + 1, low.min(y));
        }
    }
    (sum / n.max(1), low)
}

fn is_cold(b: Biome) -> bool {
    let name = b.name();
    ["snow", "frozen", "ice", "grove", "jagged"]
        .iter()
        .any(|n| name.contains(n))
}

/// Loot for a marker in a template.
fn loot_of(marker: &str, chests: &str) -> Option<&'static str> {
    Some(match (marker, chests) {
        ("map_chest", _) => "minecraft:chests/shipwreck_map",
        ("treasure_chest", _) => "minecraft:chests/shipwreck_treasure",
        ("supply_chest", _) => "minecraft:chests/shipwreck_supply",
        ("chest", "igloo") => "minecraft:chests/igloo_chest",
        ("chest", "ruin") => "minecraft:chests/underwater_ruin_small",
        ("chest", "large ruin") => "minecraft:chests/underwater_ruin_big",
        _ => return None,
    })
}

impl Structures {
    pub fn new(seed: i64, pack: Arc<Pack>) -> Self {
        let mut kinds = Vec::new();
        let mut numbers = HashMap::new();
        for name in pack.list("worldgen/structure/") {
            let v = pack.json(&format!("worldgen/structure/{name}"));
            if let Some((kind, reach)) = v.and_then(|v| Kind::new(&v, &pack)) {
                numbers.insert(name.to_owned(), (kinds.len(), reach));
                kinds.push(kind);
            }
        }
        let sets = pack.list("worldgen/structure_set/").into_iter();
        let sets = sets.filter_map(|name| {
            let v = pack.json(&format!("worldgen/structure_set/{name}"))?;
            Set::new(name, &v, &numbers)
        });
        Self {
            seed,
            sets: sets.collect(),
            kinds,
            loot: Loot::new(pack.clone()),
            library: Library::new(pack),
            starts: Mutex::default(),
        }
    }

    pub fn forget_old(&self) {
        self.library.forget_old();
        self.loot.forget();
    }

    /// The structures that may reach into a chunk.
    pub fn near(&self, (x, z): ChunkPos, land: &Land) -> Vec<Arc<Start>> {
        let mut out = Vec::new();
        for (i, set) in self.sets.iter().enumerate() {
            let cells = |v: i32| {
                (v - set.reach).div_euclid(set.spacing)..=(v + set.reach).div_euclid(set.spacing)
            };
            for (cx, cz) in cells(x).flat_map(|cx| cells(z).map(move |cz| (cx, cz))) {
                let at = set.place(self.seed, cx, cz);
                let far = (at.0 - x).abs().max((at.1 - z).abs());
                if far <= set.reach && set.lucky(self.seed, at.0, at.1) {
                    out.extend(self.start(i, at, land));
                }
            }
        }
        out
    }

    fn start(&self, set: usize, at: ChunkPos, land: &Land) -> Option<Arc<Start>> {
        let lock = || self.starts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = lock().get(&(set, at)) {
            return known.clone();
        }
        let new = self.make(&self.sets[set], at, land).map(Arc::new);
        let mut starts = lock();
        if starts.len() >= MAX_STARTS {
            starts.clear();
        }
        starts.insert((set, at), new.clone());
        new
    }

    fn make(&self, set: &Set, at: ChunkPos, land: &Land) -> Option<Start> {
        if let Some((other, n)) = &set.away
            && let Some(other) = self.sets.iter().find(|s| s.name == *other)
        {
            let all = (-n..=*n).flat_map(|dx| (-n..=*n).map(move |dz| (at.0 + dx, at.1 + dz)));
            if all.into_iter().any(|at| other.is_at(self.seed, at)) {
                return None;
            }
        }
        // By chance, until one fits.
        let mut kinds = set.kinds.clone();
        let mut r = Legacy::for_large_feature(self.seed, at.0, at.1);
        while !kinds.is_empty() {
            let total = kinds.iter().map(|k| k.1).sum::<i32>();
            let i = if kinds.len() == 1 {
                0
            } else {
                let mut n = r.below(total);
                let found = kinds.iter().position(|k| {
                    n -= k.1;
                    n < 0
                });
                found.unwrap_or(0)
            };
            let Some(kind) = kinds.remove(i).0.map(|k| &self.kinds[k]) else {
                continue;
            };
            let pieces = self.pieces(kind, at, land);
            let bounds = pieces.iter().map(|p| p.bounds);
            if let Some(bounds) = bounds.reduce(|a, b| a.with(&b)) {
                return Some(Start {
                    pieces,
                    bounds,
                    adapt: kind.adapt,
                    dry: kind.dry,
                });
            }
        }
        None
    }

    fn template(&self, name: &str, skips_air: bool, chests: &'static str) -> Body {
        Body::Template {
            template: self.library.template(name),
            processors: Processors::none(),
            skips_air,
            chests,
        }
    }

    fn pieces(&self, kind: &Kind, (x, z): ChunkPos, land: &Land) -> Vec<Piece> {
        let mut r = Legacy::for_large_feature(self.seed, x, z);
        let (x, z) = (x * 16, z * 16);
        let may = |p: Pos| kind.biomes.contains(&(land.biome)(p));
        // The others ask for the biome in the middle of the chunk.
        let fits = |height: &dyn Fn(i32, i32) -> i32| {
            let (x, z) = (x + 8, z + 8);
            may([x, height(x, z), z])
        };
        let piece = |body: Body, at: Pos, turn: Turn| {
            let bounds = match &body {
                Body::Template { template, .. } => template.bounds(at, turn),
                _ => Bounds::of(at, at),
            };
            Piece {
                at,
                turn,
                bounds,
                body,
                floor: 0,
                joints: Vec::new(),
            }
        };
        match &kind.shape {
            Shape::Jigsaw(j) => {
                let y = match &j.height {
                    StartHeight::Fixed(y) => *y,
                    StartHeight::Random(h) => h.get(&mut r),
                };
                let mut others = Vec::new();
                let own = Legacy::new(self.seed).next_long() ^ position_seed(x, y, z);
                aliases(&j.aliases, &mut Legacy::new(own), &mut others);
                let plan = jigsaw::Plan {
                    start: &j.start,
                    anchor: j.anchor.as_deref(),
                    depth: j.depth,
                    at: [x, y, z],
                    on_ground: j.on_ground,
                    expands: j.expands,
                    reach: j.reach,
                    padding: j.padding,
                    aliases: others,
                };
                let pieces = jigsaw::build(&plan, &self.library, &mut r, land.surface, may);
                let pieces = pieces.into_iter().map(|p| Piece {
                    at: p.at,
                    turn: p.turn,
                    bounds: p.bounds,
                    body: Body::Element(p.element),
                    floor: p.floor,
                    joints: p.joints,
                });
                pieces.collect()
            }
            Shape::Shipwreck { beached } => {
                let height = if *beached { land.surface } else { land.floor };
                if !fits(height) {
                    return Vec::new();
                }
                let turn = Turn {
                    by: r.below(4) as u8,
                    around: [4, 15],
                    mirror: false,
                };
                let name = if *beached {
                    pick(&BEACHED, &mut r)
                } else {
                    pick(&SUNKEN, &mut r)
                };
                let body = self.template(&format!("shipwreck/{name}"), true, "");
                let mut p = piece(body, [x, 0, z], turn);
                let (mean, low) = level(&p.bounds, height);
                let y = if *beached {
                    low - p.bounds.tall() / 2 - r.below(3)
                } else {
                    mean
                };
                (p.at[1], p.bounds) = (y, p.bounds.moved([0, y, 0]));
                vec![p]
            }
            Shape::Igloo => {
                if !fits(land.surface) {
                    return Vec::new();
                }
                let by = r.below(4) as u8;
                let turn = |around| Turn {
                    by,
                    around,
                    mirror: false,
                };
                let foot = add([x, 0, z], turn([3, 5]).place([3, 0, 0]));
                let y = (land.surface)(foot[0], foot[2]) - 1;
                let mut out = Vec::new();
                if r.double() < 0.5 {
                    let deep = r.below(8) + 4;
                    let body = self.template("igloo/bottom", false, "igloo");
                    let at = [x, y - 3 - deep * 3, z - 2];
                    out.push(piece(body, at, turn([3, 7])));
                    for i in 0..deep - 1 {
                        let body = self.template("igloo/middle", false, "igloo");
                        let at = [x + 2, y - 3 - i * 3, z + 4];
                        out.push(piece(body, at, turn([1, 1])));
                    }
                }
                let body = self.template("igloo/top", false, "igloo");
                out.push(piece(body, [x, y, z], turn([3, 5])));
                out
            }
            Shape::Ruin {
                warm,
                large,
                cluster,
            } => {
                if !fits(land.floor) {
                    return Vec::new();
                }
                let mut out = Vec::new();
                let mut ruin = |at: [i32; 2], by: i32, big: bool, r: &mut Legacy| {
                    let integrity = if big { 0.9 } else { 0.8 };
                    let n = if big {
                        *pick(if *warm { &[4, 5, 6, 7] } else { &[1, 2, 3, 8] }, r)
                    } else {
                        r.below(8) + 1
                    };
                    let layers: &[(&str, f32)] = if *warm {
                        &[("warm", integrity)]
                    } else {
                        &[("brick", integrity), ("cracked", 0.7), ("mossy", 0.5)]
                    };
                    let size = if big { "big_" } else { "" };
                    for (layer, integrity) in layers {
                        let name = format!("underwater_ruin/{size}{layer}_{n}");
                        let body = Body::Template {
                            template: self.library.template(&name),
                            processors: Processors::rot(*integrity),
                            skips_air: true,
                            chests: if big { "large ruin" } else { "ruin" },
                        };
                        let mut p = piece(body, [at[0], 0, at[1]], Turn::by(by));
                        let (_, y) = level(&p.bounds, land.floor);
                        (p.at[1], p.bounds) = (y, p.bounds.moved([0, y, 0]));
                        out.push(p);
                    }
                };
                let by = r.below(4);
                let big = r.float() <= *large;
                ruin([x, z], by, big, &mut r);
                if big && r.float() <= *cluster {
                    let mut i = |min, max| r.within(min, max);
                    let mut places = vec![
                        [-16 + i(1, 8), 16 + i(1, 7)],
                        [-16 + i(1, 8), i(1, 7)],
                        [-16 + i(1, 8), -16 + i(4, 8)],
                        [i(1, 7), 16 + i(1, 7)],
                        [i(1, 7), -16 + i(4, 6)],
                        [16 + i(1, 7), 16 + i(3, 8)],
                        [16 + i(1, 7), i(1, 7)],
                        [16 + i(1, 7), -16 + i(4, 8)],
                    ];
                    let corner = Turn::by(by).place([15, 0, 15]);
                    let (x, z) = (x + corner[0].min(0), z + corner[2].min(0));
                    let middle = Bounds::of([x, 0, z], [x + 15, 0, z + 15]);
                    for _ in 0..r.within(4, 8) {
                        if places.is_empty() {
                            break;
                        }
                        let at = places.remove(r.below(places.len() as i32) as usize);
                        let by = r.below(4);
                        let at = [x + at[0], 0, z + at[1]];
                        let end = add(Turn::by(by).place([5, 0, 6]), at);
                        if !Bounds::of(at, end).meets(&middle) {
                            ruin([at[0], at[2]], by, false, &mut r);
                        }
                    }
                }
                out
            }
            Shape::Portal(setups) => {
                let total = setups.iter().map(|s| s.weight).sum::<f32>();
                let mut at = if setups.len() > 1 { r.float() } else { 0.0 };
                let setup = setups.iter().find(|s| {
                    at -= s.weight / total;
                    at < 0.0
                });
                let Some(setup) = setup.or(setups.last()) else {
                    return Vec::new();
                };
                let air = setup.air >= 1.0 || setup.air > 0.0 && r.float() < setup.air;
                let name = if r.float() < 0.05 {
                    format!("ruined_portal/giant_portal_{}", r.below(3) + 1)
                } else {
                    format!("ruined_portal/portal_{}", r.below(10) + 1)
                };
                let template = self.library.template(&name);
                let turn = Turn {
                    by: r.below(4) as u8,
                    around: [template.size[0] / 2, template.size[2] / 2],
                    mirror: r.float() >= 0.5,
                };
                let sea = setup.place == "on_ocean_floor";
                let height = if sea { land.floor } else { land.surface };
                let bounds = template.bounds([x, 0, z], turn);
                let middle = |i: usize| bounds.min[i] + (bounds.max[i] - bounds.min[i] + 1) / 2;
                let top = height(middle(0), middle(2)) - 1;
                let (tall, low) = (bounds.tall(), MIN_Y + 15);
                let y = match setup.place.as_str() {
                    "underground" if low < top - tall => r.within(low, top - tall),
                    "in_mountain" if 70 < top - tall => r.within(70, top - tall),
                    "underground" | "in_mountain" => top - tall,
                    "partly_buried" => top - tall + r.within(2, 8),
                    _ => top,
                };
                // Down to where three corners stand on something.
                let y = if setup.place == "underground" {
                    y
                } else {
                    let corners = [
                        (bounds.min[0], bounds.min[2]),
                        (bounds.max[0], bounds.min[2]),
                        (bounds.min[0], bounds.max[2]),
                        (bounds.max[0], bounds.max[2]),
                    ];
                    let mut heights = corners.map(|(x, z)| height(x, z) - 1);
                    heights.sort_unstable();
                    y.min(heights[1]).max(low)
                };
                if !may([middle(0), y, middle(2)]) {
                    return Vec::new();
                }
                let rule = |chance: f32, from: &str, to: &str| {
                    json!({
                        "input_predicate": {"predicate_type": "random_block_match",
                            "block": from, "probability": chance},
                        "output_state": {"Name": to},
                    })
                };
                let hot = !(setup.cold && is_cold((land.biome)([x, y, z])));
                let mossy = setup.mossy;
                let rules = json!([
                    {"processor_type": "rule", "rules": [
                        rule(0.3, "gold_block", "air"),
                        rule(if sea { 1.0 } else if hot { 0.2 } else { 1.0 }, "lava",
                            if sea || hot { "magma_block" } else { "netherrack" }),
                        rule(if hot { 0.07 } else { 0.0 }, "netherrack", "magma_block"),
                    ]},
                    {"processor_type": "rule", "rules": [
                        rule(0.15, "obsidian", "crying_obsidian"),
                        rule(0.5 * mossy, "stone_bricks", "mossy_stone_bricks"),
                        rule(0.5 * (1.0 - mossy), "stone_bricks", "cracked_stone_bricks"),
                    ]},
                ]);
                let body = Body::Template {
                    processors: Processors::new(&rules, &self.library.pack),
                    template,
                    skips_air: !air,
                    chests: "",
                };
                vec![piece(body, [x, y, z], turn)]
            }
            Shape::Treasure => {
                let (x, z) = (x + 9, z + 9);
                if !fits(land.floor) {
                    return Vec::new();
                }
                vec![piece(Body::Chest, [x, 90, z], Turn::default())]
            }
        }
    }
}

impl Start {
    /// Adds what it does to the ground of a chunk.
    pub fn press(&self, (x, z): ChunkPos, beard: &mut Beard) {
        if self.adapt == Adapt::None {
            return;
        }
        let near = |p: Pos| {
            let far = |v: i32, c: i32| v > c * 16 - REACH && v < c * 16 + 15 + REACH;
            far(p[0], x) && far(p[2], z)
        };
        let around = Bounds {
            min: [x * 16 - REACH, i32::MIN, z * 16 - REACH],
            max: [x * 16 + 15 + REACH, i32::MAX, z * 16 + 15 + REACH],
        };
        for p in self.pieces.iter().filter(|p| p.bounds.meets(&around)) {
            let rigid = match &p.body {
                Body::Element(e) => e.is_rigid(),
                _ => true,
            };
            if rigid {
                beard.boxes.push((p.bounds, self.adapt, p.floor));
            }
            beard.joints.extend(p.joints.iter().filter(|j| near(**j)));
        }
    }
}

impl Start {
    /// What grows in a chunk as a part of this: names of features and their places.
    pub fn plants(&self, at: ChunkPos) -> impl Iterator<Item = (&str, Pos)> {
        self.pieces.iter().filter_map(move |p| match &p.body {
            Body::Element(e) => match &**e {
                Element::Feature(name) if (p.at[0] >> 4, p.at[2] >> 4) == at => {
                    Some((name.as_str(), p.at))
                }
                _ => None,
            },
            _ => None,
        })
    }
}

/// The chunk that is being built in.
struct Site<'a> {
    chunk: ChunkPos,
    blocks: &'a mut Blocks,
    out: Extras,
    dry: bool,
}

impl Site<'_> {
    fn get(&self, [x, y, z]: Pos) -> BlockState {
        self.blocks.get((x & 15) as usize, y, (z & 15) as usize)
    }

    fn has(&self, p: Pos) -> bool {
        (p[0] >> 4, p[2] >> 4) == self.chunk
    }

    fn set(&mut self, p: Pos, mut s: BlockState, data: Option<Arc<Compound>>) {
        if !self.dry && water_source(self.get(p)) && s.get(Prop::Waterlogged).is_some() {
            s = s.with(Prop::Waterlogged, Value::True);
        }
        let [x, y, z] = p;
        self.blocks.set((x & 15) as usize, y, (z & 15) as usize, s);
        self.out.contents.retain(|c| c.0 != p);
        if let Some(data) = data.filter(|_| s.block().entity().is_some()) {
            self.out.contents.push((p, data));
        }
    }

    fn chest(&mut self, p: Pos, loot: &str) {
        let data = Compound::default()
            .with("id", "minecraft:chest")
            .with("LootTable", loot);
        let old = self.get(p);
        let chest = block::CHEST.state();
        let chest = old
            .get(Prop::Facing)
            .map_or(chest, |f| chest.with(Prop::Facing, f));
        self.set(p, chest, Some(Arc::new(data)));
    }
}

impl Structures {
    /// Builds what belongs into a chunk.
    pub fn build(&self, at: ChunkPos, starts: &[Arc<Start>], blocks: &mut Blocks) -> Extras {
        let heights = blocks.heights;
        let whole = Bounds {
            min: [at.0 * 16, i32::MIN, at.1 * 16],
            max: [at.0 * 16 + 15, i32::MAX, at.1 * 16 + 15],
        };
        let mut site = Site {
            chunk: at,
            blocks,
            out: Extras::default(),
            dry: false,
        };
        for start in starts.iter().filter(|s| s.bounds.meets(&whole)) {
            site.dry = start.dry;
            for p in start.pieces.iter().filter(|p| p.bounds.meets(&whole)) {
                match &p.body {
                    Body::Element(e) => {
                        for s in e.parts() {
                            let heights = (!s.rigid).then_some(&heights);
                            let parts = (&*s.template, &*s.processors, s.skips_air);
                            self.put(parts, p, heights, &mut site);
                        }
                    }
                    Body::Template {
                        template,
                        processors,
                        skips_air,
                        chests,
                    } => {
                        self.put((template, processors, *skips_air), p, None, &mut site);
                        for (at, marker) in &template.markers {
                            let at = add(p.at, p.turn.place(*at));
                            if site.has(at) {
                                mark(&mut site, at, marker, chests);
                            }
                        }
                    }
                    Body::Chest => bury(&mut site, p.at, &heights),
                }
            }
        }
        // Chests are filled at once, always in the same way.
        for (p, data) in &mut site.out.contents {
            let Some(table) = data.str("LootTable").map(str::to_owned) else {
                continue;
            };
            let state = site
                .blocks
                .get((p[0] & 15) as usize, p[1], (p[2] & 15) as usize);
            let Some(menu) = crate::world::menu_of(state.block()) else {
                continue;
            };
            let seed = self.seed ^ position_seed(p[0], p[1], p[2]);
            let items = self.loot.fill(&table, menu.size(), seed);
            let mut full = Compound::clone(data);
            full.remove("LootTable");
            full.set("Items", crate::save::chunk::items_tag(&items));
            *data = Arc::new(full);
        }
        site.out
    }

    /// Fills the chests of small dungeons, which are the only ones with nothing in them.
    pub fn fill_dungeons(&self, chunk: &mut Chunk, (x, z): ChunkPos) {
        let mut chests = Vec::new();
        chunk.with_entities(|x0, y, z0, s| {
            let p = BlockPos::new(x * 16 + x0 as i32, y, z * 16 + z0 as i32);
            if s.block() == block::CHEST && chunk.contents(p).is_none() {
                chests.push(p);
            }
        });
        for p in chests {
            let seed = self.seed ^ position_seed(p.x, p.y, p.z);
            let contents = Contents {
                items: self.loot.fill("chests/simple_dungeon", 27, seed),
                ..Contents::default()
            };
            chunk.set_contents(p, Some(contents));
        }
    }

    /// Places a template. With `heights`, every column follows the ground.
    fn put(
        &self,
        (template, processors, skips_air): (&Template, &Processors, bool),
        p: &Piece,
        heights: Option<&[i32; 256]>,
        site: &mut Site,
    ) {
        let reached = |at: Pos| site.has(at);
        let there = |at: Pos| site.get(at);
        let place = (p.at, p.turn);
        let placed = processors.run(template, place, skips_air, self.seed, reached, there);
        for b in placed {
            if !site.has(b.at) {
                continue;
            }
            let mut at = b.at;
            if let Some(heights) = heights {
                let column = ((at[2] & 15) * 16 + (at[0] & 15)) as usize;
                at[1] = heights[column] + at[1] - p.at[1];
            }
            site.set(at, p.turn.state(b.state), b.data);
        }
        for (at, mob) in &template.mobs {
            let point = p.turn.point(*at);
            let point: [f64; 3] = std::array::from_fn(|i| point[i] + f64::from(p.at[i]));
            if !site.has(point.map(|c| c.floor() as i32)) {
                continue;
            }
            let mut mob = Compound::clone(mob);
            let turned = template::three(mob.get("Rotation"), Tag::number);
            let yaw = mob.list("Rotation").and_then(|r| r.first()?.number());
            let yaw = turned.map(|t| t[0]).or(yaw).unwrap_or(0.0);
            let yaw = (yaw + 90.0 * f64::from(p.turn.by)) % 360.0;
            mob.remove("UUID");
            mob.set("Pos", point.map(Tag::Double).to_vec());
            mob.set("Rotation", vec![Tag::Float(yaw as f32), Tag::Float(0.0)]);
            site.out.mobs.push(mob);
        }
    }
}

/// Something the game's code puts where a template has a marker.
fn mark(site: &mut Site, at: Pos, marker: &str, chests: &str) {
    if marker == "drowned" {
        let point = [at[0] as f64 + 0.5, at[1] as f64, at[2] as f64 + 0.5];
        let mob = Compound::default()
            .with("id", "minecraft:drowned")
            .with("PersistenceRequired", true)
            .with("Pos", point.map(Tag::Double).to_vec());
        site.out.mobs.push(mob);
        return;
    }
    let Some(loot) = loot_of(marker, chests) else {
        return;
    };
    match chests {
        // The marker is where the chest will be.
        "ruin" | "large ruin" => site.chest(at, loot),
        "igloo" => {
            site.set(at, BlockState::AIR, None);
            site.chest(add(at, [0, -1, 0]), loot);
        }
        _ => site.chest(add(at, [0, -1, 0]), loot),
    }
}

/// A chest under the beach or the sea floor.
fn bury(site: &mut Site, [x, _, z]: Pos, heights: &[i32; 256]) {
    let top = heights[((z & 15) * 16 + (x & 15)) as usize];
    let firm = [
        block::SANDSTONE,
        block::STONE,
        block::ANDESITE,
        block::GRANITE,
        block::DIORITE,
        block::DEEPSLATE,
    ];
    let found = (MIN_Y + 1..=top).rev();
    let found = found
        .into_iter()
        .find(|y| firm.contains(&site.get([x, y - 1, z]).block()));
    let Some(y) = found else { return };
    let here = site.get([x, y, z]);
    let fill = if here.is_air() || here.has_fluid() {
        block::SAND.state()
    } else {
        here
    };
    for d in super::blocks::Side::ALL {
        let p = d.from([x, y, z]);
        let s = site.get(p);
        if s.is_air() || s.has_fluid() {
            let below = site.get(add(p, [0, -1, 0]));
            let open = below.is_air() || below.has_fluid();
            let up = d != super::blocks::Side::Up;
            site.set(
                p,
                if open && up {
                    block::SANDSTONE.state()
                } else {
                    fill
                },
                None,
            );
        }
    }
    site.set([x, y, z], BlockState::AIR, None);
    site.chest([x, y, z], "minecraft:chests/buried_treasure");
}

#[cfg(test)]
mod tests {
    use super::super::Vanilla;
    use super::*;
    use crate::world::generate::Parts;
    use crate::world::generate::pack::tests::local;
    use std::collections::BTreeMap;

    fn world(seed: i64) -> Option<Vanilla> {
        let parts = Parts {
            structures: Some(Arc::new(local()?)),
            ..Parts::default()
        };
        Some(Vanilla::of_parts(seed, parts))
    }

    /// Structures of some sets, or of all, around the middle of the world.
    fn found(
        g: &Vanilla,
        reach: i32,
        only: &[&str],
    ) -> BTreeMap<String, Vec<(ChunkPos, Arc<Start>)>> {
        let all = g.structures.as_ref().unwrap();
        let land = Land {
            surface: &|x, z| (g.top(x, z) + 1).max(63),
            floor: &|x, z| g.top(x, z) + 1,
            biome: &|p| g.biome_at(p),
        };
        let mut out: BTreeMap<String, Vec<_>> = BTreeMap::new();
        let wanted = |s: &Set| only.is_empty() || only.contains(&s.name.as_str());
        for (i, set) in all.sets.iter().enumerate().filter(|s| wanted(s.1)) {
            let cells = reach / set.spacing;
            for (x, z) in (-cells..=cells).flat_map(|x| (-cells..=cells).map(move |z| (x, z))) {
                let at = set.place(g.seed, x, z);
                if set.lucky(g.seed, at.0, at.1)
                    && let Some(start) = all.start(i, at, &land)
                {
                    out.entry(set.name.clone()).or_default().push((at, start));
                }
            }
        }
        out
    }

    /// Compares places and pieces with what the game's own code said: `KILOCORE_STARTS`
    /// is a file with a line for every structure, and below it one for each piece.
    #[test]
    #[ignore = "needs a file made by the game"]
    fn same_as_the_game() {
        let Ok(path) = std::env::var("KILOCORE_STARTS") else {
            return;
        };
        let g = world(1234).unwrap();
        let all = g.structures.as_ref().unwrap();
        let land = Land {
            surface: &|x, z| (g.top(x, z) + 1).max(63),
            floor: &|x, z| g.top(x, z) + 1,
            biome: &|p| g.biome_at(p),
        };
        let text = std::fs::read_to_string(path).unwrap();
        let mut results: BTreeMap<&str, [usize; 4]> = BTreeMap::new();
        for part in text.split("S ").skip(1) {
            let (head, rest) = part.split_once('\n').unwrap();
            let head: Vec<&str> = head.split(' ').collect();
            let Some(i) = all.sets.iter().position(|s| s.name == head[0]) else {
                continue;
            };
            let set = &all.sets[i];
            let at = (head[1].parse().unwrap(), head[2].parse().unwrap());
            let count = results.entry(head[0]).or_default();
            count[0] += 1;
            if !set.is_at(g.seed, at) {
                println!("{head:?}: not even the place is the same");
                continue;
            }
            let Some(start) = all.start(i, at, &land) else {
                println!("{head:?}: not built");
                continue;
            };
            count[1] += 1;
            let theirs: Vec<Vec<i32>> = (rest.lines())
                .map(|l| l[2..].split(' ').map(|n| n.parse().unwrap()).collect())
                .collect();
            let ours = start
                .pieces
                .iter()
                .map(|p| [p.bounds.min, p.bounds.max].concat());
            let ours: Vec<Vec<i32>> = ours.collect();
            let flat = |all: &[Vec<i32>]| -> Vec<Vec<i32>> {
                all.iter().map(|p| vec![p[0], p[2], p[3], p[5]]).collect()
            };
            count[2] += usize::from(flat(&ours) == flat(&theirs));
            count[3] += usize::from(ours == theirs);
            if ours != theirs {
                let pairs = ours.iter().zip(&theirs);
                let first = pairs.enumerate().find(|(_, (a, b))| a != b);
                println!("{head:?}: {} pieces, first {first:?}", ours.len());
            }
        }
        println!("set: in the game, built here, same from above, same");
        for (name, n) in results {
            println!("{name}: {n:?}");
        }
    }

    #[test]
    fn every_kind_is_somewhere() {
        let Some(g) = world(1234) else { return };
        let found = found(&g, 60, &[]);
        for (name, all) in &found {
            let at = all.iter().take(3).map(|a| (a.0.0 * 16, a.0.1 * 16));
            let at: Vec<_> = at.collect();
            println!("{name}: {} such as {at:?}", all.len());
        }
        for name in ["villages", "shipwrecks", "ruined_portals", "trial_chambers"] {
            assert!(found.contains_key(name), "no {name}");
        }
        // Every part of a village has a place of its own.
        let (_, village) = &found["villages"][0];
        assert!(village.pieces.len() > 20);
        for p in &village.pieces {
            assert!(village.bounds.holds(&p.bounds));
        }
    }

    #[test]
    fn a_village_is_built_whole() {
        let Some(g) = world(1234) else { return };
        let (_, village) = &found(&g, 60, &["villages"])["villages"][0];
        let b = village.bounds;
        let rows = (b.min[2] >> 4)..=(b.max[2] >> 4);
        // Each row on a thread of its own.
        let counts: Vec<([usize; 5], String)> = std::thread::scope(|threads| {
            let g = &g;
            let rows: Vec<_> = rows
                .map(|z| {
                    threads.spawn(move || {
                        let (mut n, mut picture) = ([0; 5], String::new());
                        for x in b.min[0] >> 4..=b.max[0] >> 4 {
                            let chunk = g.generate(x, z);
                            if x == b.min[0] >> 4 {
                                assert!(chunk == g.generate(x, z));
                            }
                            look_at(&chunk, (x, z), &mut n, &mut picture);
                        }
                        (n, picture)
                    })
                })
                .collect();
            rows.into_iter().map(|r| r.join().unwrap()).collect()
        });
        // To be looked at, for instance as a picture.
        if let Ok(path) = std::env::var("KILOCORE_PICTURE") {
            let rows = counts.iter().map(|c| c.1.as_str());
            std::fs::write(path, rows.collect::<String>()).unwrap();
        }
        let sum: [usize; 5] = std::array::from_fn(|i| counts.iter().map(|c| c.0[i]).sum());
        let [mobs, beds, chests, looted, left] = sum;
        println!("{mobs} mobs, {beds} halves of beds, {chests} chests, {looted} with loot");
        assert!(mobs > 2 && beds > 3 && left == 0);
    }

    /// Counts mobs, beds, chests, chests with loot and blocks that only builders need.
    fn look_at(chunk: &Chunk, (x, z): ChunkPos, n: &mut [usize; 5], picture: &mut String) {
        n[0] += chunk.settlers.len();
        chunk.with_entities(|_, _, _, s| {
            n[1] += usize::from(s.block().name().ends_with("_bed"));
            n[2] += usize::from(s.block() == block::CHEST);
        });
        for (_, c) in &chunk.contents {
            n[3] += usize::from(c.items.iter().any(|s| !s.is_empty()));
        }
        for i in 0..256 {
            let (x0, z0) = (i % 16, i / 16);
            let column = (MIN_Y..256).rev().map(|y| (y, chunk.get(x0, y, z0)));
            let mut top = None;
            for (y, s) in column {
                if !s.is_air() && top.is_none() {
                    top = Some((y, s));
                }
                let name = s.block().name();
                n[4] += usize::from(matches!(name, "jigsaw" | "structure_block"));
            }
            if let Some((y, s)) = top {
                let at = (x * 16 + x0 as i32, z * 16 + z0 as i32);
                *picture += &format!("{} {} {y} {}\n", at.0, at.1, s.block().name());
            }
        }
    }
}
