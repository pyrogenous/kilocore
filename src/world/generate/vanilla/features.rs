//! What grows on the ground and lies in it. Each feature of a biome has rules that say
//! where to try it, and one kind of thing that is tried there.

use super::blocks::{Facts, Pos, add};
use super::cave::{Cluster, Large, Lichen, Sculk};
use super::choice::{Height, Int, Test, Weighted, float, int, kind, list, pick};
use super::climate::{Temperature, Traits};
use super::density::short;
use super::ground::{Geode, Lake, Ore};
use super::plants::{Mushroom, Patch, RootSystem};
use super::random::{Dice, Random};
use super::region::{Heights, MAX_Y, Region};
use super::tree::{Fallen, Tree};
use super::{blocks::Side, choice::Source, ground, plants};
use crate::data::{BlockState, block};
use crate::world::{Biome, MIN_Y};
use serde_json::Value as Json;
use std::collections::HashMap;

/// Steps that can be left out.
pub const ORES: usize = 6;
pub const PLANTS: usize = 9;

/// Trees and piles that are parts of villages and camps.
const IN_STRUCTURES: [&str; 35] = [
    "acacia",
    "acacia_checked",
    "bamboo_in_structure",
    "birch_bees_002",
    "birch_checked",
    "cherry_bees_005",
    "cherry_checked",
    "fancy_oak_bees_002",
    "fancy_oak_checked",
    "flower_plain",
    "jungle_tree",
    "mega_jungle_tree_checked",
    "mega_pine_checked",
    "mega_spruce_checked",
    "oak",
    "oak_checked",
    "orange_poplar",
    "pale_oak_checked",
    "patch_berry_bush",
    "patch_cactus",
    "patch_taiga_grass",
    "pile_hay",
    "pile_ice",
    "pile_melon",
    "pile_pumpkin",
    "pile_snow",
    "pine",
    "pine_checked",
    "red_poplar",
    "sculk_patch_ancient_city",
    "spruce",
    "spruce_checked",
    "spruce_on_snow",
    "super_birch_bees_0002",
    "yellow_poplar",
];

/// One rule for where to try: it turns a place into any number of others.
enum Rule {
    Biome,
    Filter(Test),
    Count(Int),
    Cuboid {
        wide: Int,
        high: Int,
        edges: bool,
        interior: bool,
    },
    Scan {
        side: Side,
        target: Test,
        allowed: Test,
        steps: i32,
    },
    Height(Height),
    OnTop(Heights),
    InSquare,
    NoiseCount {
        ratio: i32,
        factor: f64,
        offset: f64,
    },
    NoiseStep {
        level: f64,
        below: i32,
        above: i32,
    },
    Offset([Int; 3]),
    Chance(f32),
    Rarity(f32),
    OneOf(Vec<Rule>),
    /// Within these distances from the top.
    Relative(Heights, i64, i64),
    WaterDepth(i32),
}

impl Rule {
    fn new(v: &Json, facts: &Facts) -> Self {
        let test = |key: &str| Test::new(&v[key], facts);
        let heights = || Heights::by_name(v["heightmap"].as_str().unwrap_or_default());
        match kind(v) {
            "biome" => Rule::Biome,
            "block_predicate_filter" => Rule::Filter(test("predicate")),
            "count" => Rule::Count(Int::new(&v["count"])),
            "cuboid" => Rule::Cuboid {
                wide: Int::new(&v["xz_size"]),
                high: Int::new(&v["y_size"]),
                edges: v["include_edges"].as_bool().unwrap_or(true),
                interior: v["include_interior"].as_bool().unwrap_or(true),
            },
            "environment_scan" => Rule::Scan {
                side: Side::by_name(v["direction_of_search"].as_str().unwrap_or("down")),
                target: test("target_condition"),
                allowed: test("allowed_search_condition"),
                steps: int(&v["max_steps"], 1),
            },
            "height_range" => Rule::Height(Height::new(&v["height"])),
            "heightmap" => Rule::OnTop(heights()),
            "in_square" => Rule::InSquare,
            "noise_based_count" => Rule::NoiseCount {
                ratio: int(&v["noise_to_count_ratio"], 0),
                factor: v["noise_factor"].as_f64().unwrap_or(1.0),
                offset: v["noise_offset"].as_f64().unwrap_or(0.0),
            },
            "noise_threshold_count" => Rule::NoiseStep {
                level: v["noise_level"].as_f64().unwrap_or(0.0),
                below: int(&v["below_noise"], 0),
                above: int(&v["above_noise"], 0),
            },
            "offset" => Rule::Offset(["x", "y", "z"].map(|k| match &v[k] {
                Json::Null => Int::Fixed(0),
                n => Int::new(n),
            })),
            "random_chance" => Rule::Chance(float(&v["chance"], 1.0)),
            "rarity_filter" => Rule::Rarity(1.0 / int(&v["chance"], 1) as f32),
            "randomly_selected" => {
                let rules = list(&v["placements"]).map(|p| Rule::new(p, facts));
                Rule::OneOf(rules.collect())
            }
            "surface_relative_threshold_filter" => Rule::Relative(
                heights(),
                v["min_inclusive"].as_i64().unwrap_or(i64::from(i32::MIN)),
                v["max_inclusive"].as_i64().unwrap_or(i64::from(i32::MAX)),
            ),
            "surface_water_depth_filter" => Rule::WaterDepth(int(&v["max_water_depth"], 0)),
            other => panic!("unknown placement {other}"),
        }
    }

    fn apply(&self, of: &Trial, w: &Region, r: &mut Dice, p: Pos, out: &mut Vec<Pos>) {
        let [x, y, z] = p;
        let noise = |factor: f64| {
            let noise = &of.all.temperature.patches;
            f64::from(noise.get(f64::from(x) / factor, f64::from(z) / factor))
        };
        let only_if = |yes: bool, out: &mut Vec<Pos>| {
            if yes {
                out.push(p);
            }
        };
        match self {
            Rule::Biome => only_if(of.all.grows_in(of.feature, w.biome(p)), out),
            Rule::Filter(test) => only_if(test.holds(w, p), out),
            Rule::Count(n) => out.extend((0..n.get(r)).map(|_| p)),
            Rule::Cuboid {
                wide,
                high,
                edges,
                interior,
            } => {
                let y_size = high.get(r);
                let size = [wide.get(r), y_size, 0];
                let size = [size[0], size[1], wide.get(r)];
                for x in 0..=size[0] {
                    for y in 0..=size[1] {
                        for z in 0..=size[2] {
                            let at = [x, y, z];
                            let sides = (0..3).filter(|i| at[*i] == 0 || at[*i] == size[*i]);
                            let sides = sides.count();
                            if (*edges || sides < 2) && (*interior || sides > 0) {
                                out.push(add(p, at));
                            }
                        }
                    }
                }
            }
            Rule::Scan {
                side,
                target,
                allowed,
                steps,
            } => {
                if !allowed.holds(w, p) {
                    return;
                }
                let mut at = p;
                for _ in 0..*steps {
                    if target.holds(w, at) {
                        out.push(at);
                        return;
                    }
                    at = side.from(at);
                    if !(MIN_Y..=MAX_Y).contains(&at[1]) {
                        return;
                    }
                    if !allowed.holds(w, at) {
                        break;
                    }
                }
                if target.holds(w, at) {
                    out.push(at);
                }
            }
            Rule::Height(height) => out.push([x, height.get(r), z]),
            Rule::OnTop(heights) => {
                let y = w.height(*heights, x, z);
                if y > MIN_Y {
                    out.push([x, y, z]);
                }
            }
            Rule::InSquare => {
                let x = r.below(16) + x;
                out.push([x, y, r.below(16) + z]);
            }
            Rule::NoiseCount {
                ratio,
                factor,
                offset,
            } => {
                let count = ((noise(*factor) + offset) * f64::from(*ratio)).ceil() as i32;
                out.extend((0..count).map(|_| p));
            }
            Rule::NoiseStep {
                level,
                below,
                above,
            } => {
                let count = if noise(200.0) < *level {
                    *below
                } else {
                    *above
                };
                out.extend((0..count).map(|_| p));
            }
            Rule::Offset(by) => {
                let by = [by[0].get(r), by[1].get(r), by[2].get(r)];
                out.push(add(p, by));
            }
            Rule::Chance(chance) | Rule::Rarity(chance) => only_if(r.float() < *chance, out),
            Rule::OneOf(rules) => pick(rules, r).apply(of, w, r, p, out),
            Rule::Relative(heights, min, max) => {
                let top = i64::from(w.height(*heights, x, z));
                only_if((top + min..=top + max).contains(&i64::from(y)), out);
            }
            Rule::WaterDepth(depth) => {
                let water = w.height(Heights::Surface, x, z) - w.height(Heights::Floor, x, z);
                only_if(water <= *depth, out);
            }
        }
    }
}

/// What is being tried, for the rule that asks whether the biome has it.
struct Trial<'a> {
    all: &'a Features,
    feature: usize,
}

/// A thing and the rules for where to try it.
struct Placed {
    rules: Vec<Rule>,
    thing: usize,
}

enum Thing {
    Nothing,
    Tree(Box<Tree>),
    Fallen(Fallen),
    Block(Source),
    Column {
        layers: Vec<(Int, Source)>,
        side: Side,
        allowed: Test,
        keep_tip: bool,
    },
    Ore(Ore),
    Disk {
        source: Source,
        target: Test,
        radius: Int,
        half: i32,
    },
    Lake(Box<Lake>),
    Spring(ground::Spring),
    Blob(BlockState, Test),
    Spike(ground::Spike),
    Iceberg(BlockState),
    BlueIce,
    Freeze,
    MonsterRoom,
    Pile(Source),
    Geode(Box<Geode>),
    Magma(ground::Magma),
    Bamboo(f32),
    Vines,
    Mushroom(Mushroom),
    CoralTree(usize),
    CoralClaw(usize),
    RootSystem(Box<RootSystem>),
    Patch(Box<Patch>),
    Speleothem(super::cave::Single),
    Cluster(Box<Cluster>),
    Large(Box<Large>),
    Lichen(Lichen),
    Sculk(Sculk),
    /// All, until one fails.
    Sequence(Vec<usize>),
    /// All of them.
    Overlay(Vec<usize>),
    /// Each has its chance; the last is for when none came up.
    Chances(Vec<(f32, usize)>, usize),
    Equal(Vec<usize>),
    Either(usize, usize),
    Lot(Weighted<usize>),
}

pub struct Features {
    placed: Vec<Placed>,
    things: Vec<Thing>,
    /// Features that others ask for by name.
    named: HashMap<String, usize>,
    /// The same with their rules, for those that stand in structures.
    in_structures: HashMap<&'static str, usize>,
    /// By step; what a biome has, as a place in `steps`.
    steps: Vec<Vec<usize>>,
    biomes: Vec<Biomes>,
    pub temperature: Temperature,
}

/// The features of a biome.
struct Biomes {
    /// By step, as places in that step's list.
    steps: Vec<Vec<usize>>,
    all: Vec<usize>,
}

/// Reads features, each only once.
struct Reader<'a> {
    data: &'a Json,
    facts: &'a Facts,
    placed: Vec<Placed>,
    placed_by_name: HashMap<String, usize>,
    things: Vec<Thing>,
    things_by_name: HashMap<String, usize>,
}

impl Reader<'_> {
    fn placed(&mut self, v: &Json) -> usize {
        let Some(name) = v.as_str().map(short) else {
            return self.new_placed(v);
        };
        if let Some(i) = self.placed_by_name.get(name) {
            return *i;
        }
        let data = self.data;
        let i = self.new_placed(&data["placed_feature"][name]);
        self.placed_by_name.insert(name.into(), i);
        i
    }

    fn new_placed(&mut self, v: &Json) -> usize {
        let rules = list(&v["placement"]).map(|p| Rule::new(p, self.facts));
        let rules = rules.collect();
        let thing = self.thing(&v["feature"]);
        self.placed.push(Placed { rules, thing });
        self.placed.len() - 1
    }

    fn thing(&mut self, v: &Json) -> usize {
        let Some(name) = v.as_str().map(short) else {
            let thing = self.new_thing(v);
            self.things.push(thing);
            return self.things.len() - 1;
        };
        if let Some(i) = self.things_by_name.get(name) {
            return *i;
        }
        let data = self.data;
        let thing = self.new_thing(&data["feature"][name]);
        self.things.push(thing);
        self.things_by_name
            .insert(name.into(), self.things.len() - 1);
        self.things.len() - 1
    }

    fn new_thing(&mut self, v: &Json) -> Thing {
        let facts = self.facts;
        let named = &self.data["block_state_provider"];
        let source = |key: &str| Source::new(&v[key], named, facts);
        let test = |key: &str| Test::new(&v[key], facts);
        let state = |key: &str| super::choice::state(&v[key]);
        match kind(v) {
            "no_op" => Thing::Nothing,
            "block_pile" => Thing::Pile(source("state_provider")),
            "tree" => Thing::Tree(Box::new(Tree::new(v, named, facts))),
            "fallen_tree" => Thing::Fallen(Fallen::new(v, named, facts)),
            "simple_block" => Thing::Block(source("to_place")),
            "block_column" => Thing::Column {
                layers: list(&v["layers"])
                    .map(|l| {
                        let source = Source::new(&l["provider"], named, facts);
                        (Int::new(&l["height"]), source)
                    })
                    .collect(),
                side: Side::by_name(v["direction"].as_str().unwrap_or("up")),
                allowed: test("allowed_placement"),
                keep_tip: v["prioritize_tip"].as_bool().unwrap_or(false),
            },
            "ore" => Thing::Ore(Ore::new(v, facts)),
            "disk" => Thing::Disk {
                source: source("state_provider"),
                target: test("target"),
                radius: Int::new(&v["radius"]),
                half: int(&v["half_height"], 0),
            },
            "lake" => Thing::Lake(Box::new(Lake::new(v, named, facts))),
            "spring_feature" => Thing::Spring(ground::Spring::new(v, facts)),
            "block_blob" => Thing::Blob(state("state"), test("can_place_on")),
            "spike" => Thing::Spike(ground::Spike {
                state: state("state"),
                on: test("can_place_on"),
                replace: test("can_replace"),
            }),
            "iceberg" => Thing::Iceberg(state("state")),
            "blue_ice" => Thing::BlueIce,
            "freeze_top_layer" => Thing::Freeze,
            "monster_room" => Thing::MonsterRoom,
            "geode" => Thing::Geode(Box::new(Geode::new(v, named, facts))),
            "underwater_magma" => Thing::Magma(ground::Magma {
                range: int(&v["floor_search_range"], 0),
                radius: int(&v["placement_radius_around_floor"], 0),
                chance: float(&v["placement_probability_per_valid_position"], 0.0),
            }),
            "bamboo" => Thing::Bamboo(float(&v["probability"], 0.0)),
            "vines" => Thing::Vines,
            "huge_brown_mushroom" => Thing::Mushroom(Mushroom::new(v, false, named, facts)),
            "huge_red_mushroom" => Thing::Mushroom(Mushroom::new(v, true, named, facts)),
            "coral_tree" => Thing::CoralTree(self.placed(&v["feature"])),
            "coral_claw" => Thing::CoralClaw(self.placed(&v["feature"])),
            "root_system" => {
                let tree = self.placed(&v["feature"]);
                Thing::RootSystem(Box::new(RootSystem::new(v, tree, named, facts)))
            }
            "vegetation_patch" | "waterlogged_vegetation_patch" => {
                let plants = self.placed(&v["vegetation_feature"]);
                Thing::Patch(Box::new(Patch::new(v, plants, named, facts)))
            }
            "speleothem" => Thing::Speleothem(super::cave::Single::new(v, facts)),
            "speleothem_cluster" => Thing::Cluster(Box::new(Cluster::new(v, facts))),
            "large_dripstone" => Thing::Large(Box::new(Large::new(v, facts))),
            "multiface_growth" => Thing::Lichen(Lichen::new(v, facts)),
            "sculk_patch" => Thing::Sculk(Sculk::new(v)),
            "sequence" => Thing::Sequence(self.all(&v["features"])),
            "overlay" => Thing::Overlay(self.all(&v["features"])),
            "simple_random_selector" => Thing::Equal(self.all(&v["features"])),
            "random_selector" => {
                let some = list(&v["features"])
                    .map(|f| (float(&f["chance"], 0.0), self.placed(&f["feature"])))
                    .collect();
                Thing::Chances(some, self.placed(&v["default"]))
            }
            "random_boolean_selector" => Thing::Either(
                self.placed(&v["feature_true"]),
                self.placed(&v["feature_false"]),
            ),
            "weighted_random_selector" => {
                Thing::Lot(Weighted::new(&v["features"], |f| self.placed(f)))
            }
            // These are copies of things the game keeps in files of their own.
            "template" | "fossil" => Thing::Nothing,
            other => panic!("unknown feature {other}"),
        }
    }

    fn all(&mut self, v: &Json) -> Vec<usize> {
        list(v).map(|f| self.placed(f)).collect()
    }
}

/// The features of every step in an order that agrees with that of every biome.
/// Their places in it are part of the seeds, so it has to be the game's.
fn in_order(biomes: &[Vec<Vec<usize>>]) -> Vec<Vec<usize>> {
    use std::collections::{BTreeMap, BTreeSet};
    // By step and by when it was first seen.
    type Key = (usize, usize);
    fn visit(
        of: Key,
        after: &BTreeMap<Key, BTreeSet<Key>>,
        done: &mut BTreeSet<Key>,
        out: &mut Vec<Key>,
    ) {
        if !done.insert(of) {
            return;
        }
        for next in after.get(&of).into_iter().flatten() {
            visit(*next, after, done, out);
        }
        out.push(of);
    }
    let mut seen = HashMap::new();
    let mut after = BTreeMap::new();
    for biome in biomes {
        let mut keys: Vec<Key> = Vec::new();
        for (step, features) in biome.iter().enumerate() {
            for f in features {
                let next = seen.len();
                keys.push((step, *seen.entry(*f).or_insert(next)));
            }
        }
        for (i, key) in keys.iter().enumerate() {
            let next: &mut BTreeSet<Key> = after.entry(*key).or_default();
            next.extend(keys.get(i + 1));
        }
    }
    let (mut done, mut out) = (BTreeSet::new(), Vec::new());
    for key in after.keys() {
        visit(*key, &after, &mut done, &mut out);
    }
    out.reverse();
    let by_index: HashMap<_, _> = seen.into_iter().map(|(f, i)| (i, f)).collect();
    let steps = biomes.iter().map(Vec::len).max().unwrap_or(0);
    (0..steps)
        .map(|step| {
            let own = out.iter().filter(|k| k.0 == step);
            own.map(|k| by_index[&k.1]).collect()
        })
        .collect()
}

impl Features {
    /// `order` has the biomes as the game lists them.
    pub fn new(data: &Json, facts: &Facts, order: &[Biome]) -> Self {
        let mut reader = Reader {
            data,
            facts,
            placed: Vec::new(),
            placed_by_name: HashMap::new(),
            things: Vec::new(),
            things_by_name: HashMap::new(),
        };
        let lists: Vec<Vec<Vec<usize>>> = order
            .iter()
            .map(|b| {
                let steps = list(&data["biome"][short(b.name())]["features"]);
                let steps = steps.map(|s| match s {
                    Json::String(_) => vec![reader.placed(s)],
                    _ => reader.all(s),
                });
                steps.collect()
            })
            .collect();
        // Pale oaks grow it by themselves.
        reader.thing(&Json::from("pale_moss_patch"));
        let in_structures = IN_STRUCTURES.map(|name| (name, reader.placed(&Json::from(name))));
        let steps = in_order(&lists);
        let count = order.iter().map(|b| b.0 as usize + 1).max().unwrap_or(0);
        let mut biomes: Vec<_> = (0..count)
            .map(|_| Biomes {
                steps: Vec::new(),
                all: Vec::new(),
            })
            .collect();
        for (biome, list) in order.iter().zip(&lists) {
            let places = list.iter().zip(&steps).map(|(own, all)| {
                let place = |f: &usize| all.iter().position(|a| a == f);
                own.iter().filter_map(place).collect()
            });
            biomes[biome.0 as usize] = Biomes {
                steps: places.collect(),
                all: list.iter().flatten().copied().collect(),
            };
        }
        Self {
            placed: reader.placed,
            things: reader.things,
            named: reader.things_by_name,
            in_structures: in_structures.into(),
            steps,
            biomes,
            temperature: Temperature::new(),
        }
    }

    fn grows_in(&self, feature: usize, biome: Biome) -> bool {
        let biome = self.biomes.get(biome.0 as usize);
        biome.is_some_and(|b| b.all.contains(&feature))
    }

    /// Everything that starts in the region's middle chunk.
    pub fn decorate(
        &self,
        seed: i64,
        w: &mut Region,
        traits: &[Traits],
        wanted: impl Fn(usize) -> bool,
    ) {
        let origin = [w.chunk[0] * 16, MIN_Y, w.chunk[1] * 16];
        let (mut r, own) = Dice::for_chunk(seed, origin[0], origin[2]);
        let biomes = w.biomes();
        for (step, all) in self.steps.iter().enumerate() {
            if !wanted(step) {
                continue;
            }
            let mut here = vec![false; all.len()];
            for b in &biomes {
                let list = self.biomes.get(b.0 as usize);
                for i in list.and_then(|b| b.steps.get(step)).into_iter().flatten() {
                    here[*i] = true;
                }
            }
            for (i, feature) in all.iter().enumerate().filter(|f| here[f.0]) {
                r.start_feature(own, i, step);
                if matches!(self.things[self.placed[*feature].thing], Thing::Freeze) {
                    ground::freeze(w, traits, &self.temperature);
                } else {
                    self.place(*feature, w, &mut r, origin);
                }
            }
        }
    }

    /// Tries one that is a part of a structure.
    pub fn place_in_structure(&self, name: &str, w: &mut Region, r: &mut Dice, p: Pos) {
        if let Some(feature) = self.in_structures.get(name) {
            self.place(*feature, w, r, p);
        }
    }

    /// Tries a feature, starting from a place.
    pub fn place(&self, feature: usize, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let Placed { rules, thing } = &self.placed[feature];
        let thing = &self.things[*thing];
        if rules.is_empty() {
            return self.put(thing, w, r, p);
        }
        let of = Trial { all: self, feature };
        let mut any = false;
        let mut waiting = vec![(p, 0)];
        let mut found = Vec::new();
        while let Some((p, i)) = waiting.pop() {
            rules[i].apply(&of, w, r, p, &mut found);
            if i + 1 < rules.len() {
                waiting.extend(found.drain(..).rev().map(|p| (p, i + 1)));
            } else {
                for p in found.drain(..) {
                    any |= self.put(thing, w, r, p);
                }
            }
        }
        any
    }

    /// Places a thing of this name, without rules for where.
    pub fn place_named(&self, name: &str, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let thing = self.named.get(name);
        thing.is_some_and(|t| self.put(&self.things[*t], w, r, p))
    }

    fn put(&self, thing: &Thing, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        match thing {
            Thing::Nothing => false,
            Thing::Tree(t) => t.place(self, w, r, p),
            Thing::Fallen(t) => t.place(self, w, r, p),
            Thing::Block(source) => plants::block(source, w, r, p),
            Thing::Column {
                layers,
                side,
                allowed,
                keep_tip,
            } => plants::column(layers, *side, allowed, *keep_tip, w, r, p),
            Thing::Ore(ore) => ore.place(w, r, p),
            Thing::Disk {
                source,
                target,
                radius,
                half,
            } => ground::disk(source, target, radius.get(r), *half, w, r, p),
            Thing::Lake(lake) => lake.place(w, r, p),
            Thing::Spring(spring) => spring.place(w, p),
            Thing::Blob(state, on) => ground::blob(*state, on, w, r, p),
            Thing::Spike(spike) => spike.place(w, r, p),
            Thing::Iceberg(state) => super::ice::iceberg(*state, w, r, p),
            Thing::BlueIce => super::ice::blue_ice(w, r, p),
            Thing::Freeze => false,
            Thing::MonsterRoom => ground::monster_room(w, r, p),
            Thing::Pile(of) => plants::pile(w, r, p, of),
            Thing::Geode(geode) => geode.place(w, r, p),
            Thing::Magma(magma) => magma.place(w, r, p),
            Thing::Bamboo(chance) => plants::bamboo(*chance, w, r, p),
            Thing::Vines => plants::vines(w, p),
            Thing::Mushroom(m) => m.place(w, r, p),
            Thing::CoralTree(f) => plants::coral_tree(&|w, r, p| self.place(*f, w, r, p), w, r, p),
            Thing::CoralClaw(f) => plants::coral_claw(&|w, r, p| self.place(*f, w, r, p), w, r, p),
            Thing::RootSystem(s) => s.place(self, w, r, p),
            Thing::Patch(patch) => patch.place(self, w, r, p),
            Thing::Speleothem(s) => s.place(w, r, p),
            Thing::Cluster(c) => c.place(w, r, p),
            Thing::Large(l) => l.place(w, r, p),
            Thing::Lichen(l) => l.place(w, r, p),
            Thing::Sculk(s) => s.place(w, r, p),
            Thing::Sequence(of) => of.iter().all(|f| self.place(*f, w, r, p)),
            Thing::Overlay(of) => {
                let mut any = false;
                for f in of {
                    any |= self.place(*f, w, r, p);
                }
                any
            }
            Thing::Chances(some, other) => {
                let found = some.iter().find(|(chance, _)| r.float() < *chance);
                let feature = found.map_or(*other, |f| f.1);
                self.place(feature, w, r, p)
            }
            Thing::Equal(of) => {
                let feature = *pick(of, r);
                self.place(feature, w, r, p)
            }
            Thing::Either(a, b) => {
                let feature = if r.boolean() { *a } else { *b };
                self.place(feature, w, r, p)
            }
            Thing::Lot(of) => {
                let feature = *of.pick(r);
                self.place(feature, w, r, p)
            }
        }
    }
}

/// Places it unless the spot is taken by something that features leave alone.
pub fn set_unless_kept(w: &mut Region, p: Pos, s: BlockState) {
    if !w.facts.known.keep.has(w.get(p)) {
        w.set(p, s);
    }
}

pub fn is_water(s: BlockState) -> bool {
    s.block() == block::WATER
}

pub fn air_or_water(s: BlockState) -> bool {
    s.is_air() || is_water(s)
}
