//! Pools of templates, and the processors that change blocks while they are placed.

use super::super::blocks::{Pos, add};
use super::super::choice::{Int, list, shuffle};
use super::super::random::{Legacy, Random, position_seed};
use super::template::{Bounds, Template, Turn, state_from};
use crate::data::{BlockId, BlockState};
use crate::save::nbt::Compound;
use crate::world::generate::pack::Pack;
use serde_json::Value as Json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// Names in a tag of the pack such as `block/logs`, and in the tags it is made of.
pub fn tag(pack: &Pack, kind: &str, name: &str) -> Vec<String> {
    let name = short(name.trim_start_matches('#'));
    let Some(v) = pack.json(&format!("tags/{kind}/{name}")) else {
        tracing::warn!("the game's structures need the unknown tag {kind}/{name}");
        return Vec::new();
    };
    let mut out = Vec::new();
    for v in list(&v["values"]) {
        match v.as_str().or(v["id"].as_str()) {
            Some(n) if n.starts_with('#') => out.extend(tag(pack, kind, n)),
            Some(n) => out.push(short(n).to_owned()),
            None => {}
        }
    }
    out
}

/// What is given as a name, a list of names or a tag with `#`.
pub fn names(pack: &Pack, kind: &str, v: &Json) -> Vec<String> {
    match v {
        Json::String(s) if s.starts_with('#') => tag(pack, kind, s),
        Json::String(s) => vec![short(s).to_owned()],
        _ => list(v).flat_map(|v| names(pack, kind, v)).collect(),
    }
}

fn blocks(pack: &Pack, v: &Json) -> Vec<BlockId> {
    let names = names(pack, "block", v);
    names.iter().filter_map(|n| BlockId::by_name(n)).collect()
}

/// Whether a block is the one that is looked for.
enum Test {
    Always,
    Blocks(Vec<BlockId>),
    State(BlockState),
    /// Only sometimes.
    Maybe(Box<Test>, f32),
}

impl Test {
    fn new(v: &Json, pack: &Pack) -> Self {
        let type_ = short(v["predicate_type"].as_str().unwrap_or("always_true"));
        let chance = v["probability"].as_f64().unwrap_or(1.0) as f32;
        let block = || Test::Blocks(blocks(pack, &v["block"]));
        match type_ {
            "always_true" => Test::Always,
            "block_match" => block(),
            "random_block_match" => Test::Maybe(Box::new(block()), chance),
            "blockstate_match" => Test::State(state(&v["block_state"])),
            "random_blockstate_match" => {
                Test::Maybe(Box::new(Test::State(state(&v["block_state"]))), chance)
            }
            "tag_match" => {
                let tag = v["tag"].as_str().unwrap_or_default();
                let tag = Json::String(format!("#{}", tag.trim_start_matches('#')));
                Test::Blocks(blocks(pack, &tag))
            }
            other => {
                tracing::warn!("structures have an unknown rule, {other}");
                Test::Blocks(Vec::new())
            }
        }
    }

    fn holds(&self, s: BlockState, r: &mut Legacy) -> bool {
        match self {
            Test::Always => true,
            Test::Blocks(all) => all.contains(&s.block()),
            Test::State(wanted) => *wanted == s,
            Test::Maybe(test, chance) => test.holds(s, r) && r.float() < *chance,
        }
    }
}

fn state(v: &Json) -> BlockState {
    if let Some(text) = v.as_str() {
        return state_from(text).unwrap_or(BlockState::AIR);
    }
    let (upper, lower) = (&v["Name"], &v["id"]);
    let name = upper.as_str().or(lower.as_str()).unwrap_or_default();
    let properties = match &v["Properties"] {
        Json::Null => &v["properties"],
        p => p,
    };
    let properties = properties.as_object().into_iter().flatten();
    let properties = properties.filter_map(|(n, v)| Some((n.as_str(), v.as_str()?)));
    match super::template::block_named(name) {
        Some(block) => BlockState::named(block, properties),
        None => BlockState::AIR,
    }
}

struct Rule {
    input: Test,
    there: Test,
    /// Chances by the distance from the start along an axis.
    far: Option<(usize, [f32; 2], [f32; 2])>,
    output: BlockState,
    loot: Option<Arc<Compound>>,
}

enum Process {
    Rules(Vec<Rule>),
    /// Lets blocks out.
    Rot(f32, Option<Vec<BlockId>>),
    /// Leaves these blocks where they are.
    Protect(Vec<BlockId>),
    /// Only changes so many.
    Capped(Box<Process>, Int),
    Nothing,
}

impl Process {
    fn new(v: &Json, pack: &Pack) -> Self {
        match short(v["processor_type"].as_str().unwrap_or_default()) {
            "rule" => Process::Rules(list(&v["rules"]).map(|r| Rule::new(r, pack)).collect()),
            "block_rot" => {
                let only = &v["rottable_blocks"];
                let only = (!only.is_null()).then(|| blocks(pack, only));
                Process::Rot(v["integrity"].as_f64().unwrap_or(1.0) as f32, only)
            }
            "protected_blocks" => {
                let tag = v["value"].as_str().unwrap_or_default();
                let tag = Json::String(format!("#{}", tag.trim_start_matches('#')));
                Process::Protect(blocks(pack, &tag))
            }
            "capped" => Process::Capped(
                Box::new(Process::new(&v["delegate"], pack)),
                Int::new(&v["limit"]),
            ),
            other => {
                tracing::warn!("structures have an unknown processor, {other}");
                Process::Nothing
            }
        }
    }

    /// What it makes of a block; `None` leaves the place as it is.
    fn apply(&self, b: Placed, start: Pos, there: BlockState) -> Option<Placed> {
        let mut r = Legacy::new(position_seed(b.at[0], b.at[1], b.at[2]));
        match self {
            Process::Rules(rules) => {
                let fits = |rule: &&Rule| {
                    rule.input.holds(b.state, &mut r)
                        && rule.there.holds(there, &mut r)
                        && rule.far.is_none_or(|(axis, chance, range)| {
                            let d = (b.at[axis] - start[axis]).abs() as f32;
                            let part = (d - range[0]) / (range[1] - range[0]);
                            let now = chance[0] + part.clamp(0.0, 1.0) * (chance[1] - chance[0]);
                            r.float() <= now
                        })
                };
                let found = rules.iter().find(fits);
                Some(match found {
                    Some(rule) => Placed {
                        state: rule.output,
                        data: rule.loot.clone().or(b.data),
                        ..b
                    },
                    None => b,
                })
            }
            Process::Rot(integrity, only) => {
                let can = only.as_ref().is_none_or(|o| o.contains(&b.state.block()));
                (!can || r.float() <= *integrity).then_some(b)
            }
            Process::Protect(set) => (!set.contains(&there.block())).then_some(b),
            Process::Capped(..) | Process::Nothing => Some(b),
        }
    }
}

impl Rule {
    fn new(v: &Json, pack: &Pack) -> Self {
        let far = &v["position_predicate"];
        let far = far["predicate_type"].as_str().map(short).and_then(|t| {
            let of = |k: &str| far[k].as_f64().unwrap_or(0.0) as f32;
            let axis = ["x", "y", "z"]
                .iter()
                .position(|a| far["axis"] == *a)
                .unwrap_or(1);
            (t != "always_true").then(|| {
                let chance = [of("min_chance"), of("max_chance")];
                (axis, chance, [of("min_dist"), of("max_dist")])
            })
        });
        let loot = v["block_entity_modifier"]["loot_table"].as_str();
        Self {
            input: Test::new(&v["input_predicate"], pack),
            there: Test::new(&v["location_predicate"], pack),
            far,
            output: state(&v["output_state"]),
            loot: loot.map(|l| Arc::new(Compound::default().with("LootTable", l))),
        }
    }
}

/// A block on its way into the world, not turned yet.
#[derive(Clone)]
pub struct Placed {
    pub at: Pos,
    pub state: BlockState,
    pub data: Option<Arc<Compound>>,
}

pub struct Processors(Vec<Process>);

impl Processors {
    pub fn none() -> Arc<Self> {
        Arc::new(Self(Vec::new()))
    }

    /// From a list in the game's own words.
    pub fn new(v: &Json, pack: &Pack) -> Arc<Self> {
        Arc::new(Self(list(v).map(|p| Process::new(p, pack)).collect()))
    }

    /// Lets out a part of the blocks.
    pub fn rot(integrity: f32) -> Arc<Self> {
        Arc::new(Self(vec![Process::Rot(integrity, None)]))
    }

    /// The blocks of a template as they are after all changes. Only those in `inside`
    /// are needed, where `there` tells what is in the world.
    pub fn run(
        &self,
        template: &Template,
        (origin, turn): (Pos, Turn),
        skips_air: bool,
        seed: i64,
        inside: impl Fn(Pos) -> bool,
        there: impl Fn(Pos) -> BlockState,
    ) -> Vec<Placed> {
        let capped = self.0.iter().any(|p| matches!(p, Process::Capped(..)));
        let mut all: Vec<Placed> = Vec::new();
        for b in &template.blocks {
            let at = add(origin, turn.place(b.at));
            if skips_air && b.state.is_air() && !b.always {
                continue;
            }
            if !capped && !inside(at) {
                continue;
            }
            let first = Placed {
                at,
                state: b.state,
                data: b.data.clone(),
            };
            let start = Some(first);
            let done = self
                .0
                .iter()
                .fold(start, |b, p| b.and_then(|b| p.apply(b, origin, there(at))));
            all.extend(done);
        }
        for p in &self.0 {
            if let Process::Capped(p, limit) = p {
                let mut r = Legacy::new(seed);
                let own = position_seed(origin[0], origin[1], origin[2]) ^ r.next_long();
                let mut r = Legacy::new(own);
                let limit = (limit.get(&mut r).max(0) as usize).min(all.len());
                let mut order: Vec<usize> = (0..all.len()).collect();
                shuffle(&mut order, &mut r);
                let mut done = 0;
                for i in order {
                    if done >= limit {
                        break;
                    }
                    let now = there(all[i].at);
                    if let Some(new) = p.apply(all[i].clone(), origin, now)
                        && new.state != all[i].state
                    {
                        all[i] = new;
                        done += 1;
                    }
                }
            }
        }
        all
    }
}

pub enum Element {
    Empty,
    /// Something that grows, by name.
    Feature(String),
    Single(Single),
    List(Vec<Single>),
}

pub struct Single {
    pub template: Arc<Template>,
    pub processors: Arc<Processors>,
    /// Keeps its shape; the others follow the ground, column by column.
    pub rigid: bool,
    /// Air in it does not replace anything.
    pub skips_air: bool,
}

impl Element {
    /// The one that has the jigsaws.
    pub fn first(&self) -> Option<&Single> {
        match self {
            Element::Single(s) => Some(s),
            Element::List(all) => all.first(),
            _ => None,
        }
    }

    pub fn parts(&self) -> &[Single] {
        match self {
            Element::Single(s) => std::slice::from_ref(s),
            Element::List(all) => all,
            _ => &[],
        }
    }

    pub fn is_rigid(&self) -> bool {
        self.first().is_none_or(|s| s.rigid)
    }

    pub fn bounds(&self, at: Pos, turn: Turn) -> Bounds {
        let all = self.parts().iter().map(|s| s.template.bounds(at, turn));
        all.reduce(|a, b| a.with(&b)).unwrap_or(Bounds::of(at, at))
    }
}

pub struct Pool {
    /// Each as often as its weight says.
    pub elements: Vec<Arc<Element>>,
    pub fallback: String,
    /// Height of the tallest.
    pub tall: i32,
}

/// Everything that was read from the pack so far.
pub struct Library {
    pub pack: Arc<Pack>,
    known: Mutex<Known>,
    used: AtomicBool,
}

#[derive(Default)]
struct Known {
    templates: HashMap<String, Arc<Template>>,
    pools: HashMap<String, Option<Arc<Pool>>>,
    processors: HashMap<String, Arc<Processors>>,
}

impl Library {
    pub fn new(pack: Arc<Pack>) -> Self {
        Self {
            pack,
            known: Mutex::default(),
            used: AtomicBool::new(false),
        }
    }

    /// Forgets what was read if nothing was needed since the last time.
    pub fn forget_old(&self) {
        if !self.used.swap(false, Ordering::Relaxed) {
            *self.lock() = Known::default();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn template(&self, name: &str) -> Arc<Template> {
        let name = short(name);
        if let Some(t) = self.lock().templates.get(name) {
            return t.clone();
        }
        let data = self.pack.read(&format!("structure/{name}.nbt"));
        let read = data.and_then(|d| Template::read(&d)).unwrap_or_else(|| {
            tracing::warn!("the structure {name} cannot be read");
            Template::default()
        });
        let t = Arc::new(read);
        self.lock().templates.insert(name.to_owned(), t.clone());
        t
    }

    fn processors(&self, v: &Json) -> Arc<Processors> {
        let make = |v: &Json| {
            let all = if v.is_array() { v } else { &v["processors"] };
            Processors::new(all, &self.pack)
        };
        let Some(name) = v.as_str().map(short) else {
            return make(v);
        };
        if let Some(p) = self.lock().processors.get(name) {
            return p.clone();
        }
        let v = self.pack.json(&format!("worldgen/processor_list/{name}"));
        let p = make(&v.unwrap_or_default());
        self.lock().processors.insert(name.to_owned(), p.clone());
        p
    }

    pub fn pool(&self, name: &str) -> Option<Arc<Pool>> {
        let name = short(name);
        self.used.store(true, Ordering::Relaxed);
        if let Some(p) = self.lock().pools.get(name) {
            return p.clone();
        }
        let pool = self.pack.json(&format!("worldgen/template_pool/{name}"));
        let pool = pool.map(|v| {
            let mut elements = Vec::new();
            for e in list(&v["elements"]) {
                let element = Arc::new(self.element(&e["element"]));
                let weight = e["weight"].as_u64().unwrap_or(1) as usize;
                elements.extend(std::iter::repeat_n(element, weight));
            }
            let tall = elements.iter();
            let tall = tall.filter(|e| !matches!(***e, Element::Empty));
            let tall = tall.map(|e| e.bounds([0; 3], Turn::default()).tall());
            Arc::new(Pool {
                tall: tall.max().unwrap_or(0),
                elements,
                fallback: short(v["fallback"].as_str().unwrap_or("empty")).to_owned(),
            })
        });
        self.lock().pools.insert(name.to_owned(), pool.clone());
        pool
    }

    fn element(&self, v: &Json) -> Element {
        let single = |v: &Json, legacy: bool| Single {
            template: self.template(v["location"].as_str().unwrap_or_default()),
            processors: self.processors(&v["processors"]),
            rigid: v["projection"] != "terrain_matching",
            skips_air: legacy,
        };
        match short(v["element_type"].as_str().unwrap_or_default()) {
            "single_pool_element" => Element::Single(single(v, false)),
            "legacy_single_pool_element" => Element::Single(single(v, true)),
            "list_pool_element" => {
                let all = list(&v["elements"]).map(|e| {
                    let legacy = e["element_type"] == "minecraft:legacy_single_pool_element";
                    Single {
                        rigid: v["projection"] != "terrain_matching",
                        ..single(e, legacy)
                    }
                });
                Element::List(all.collect())
            }
            "feature_pool_element" => {
                Element::Feature(short(v["feature"].as_str().unwrap_or_default()).to_owned())
            }
            _ => Element::Empty,
        }
    }
}
