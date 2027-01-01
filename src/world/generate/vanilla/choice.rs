//! The small parts that the data of features is made of: numbers, heights, conditions
//! and blocks that are drawn by lot.

use super::blocks::{Facts, Pos, Set, Side, add, number, water_source};
use super::density::short;
use super::noise::Noise;
use super::random::Random;
use super::region::{MAX_Y, Region};
use super::surface::anchor;
use crate::data::{BlockState, Prop, Value};
use crate::world::MIN_Y;
use serde_json::Value as Json;

pub fn int(v: &Json, or: i32) -> i32 {
    v.as_i64().map_or(or, |v| v as i32)
}

pub fn float(v: &Json, or: f32) -> f32 {
    v.as_f64().map_or(or, |v| v as f32)
}

pub fn kind(v: &Json) -> &str {
    v["type"].as_str().map_or("", short)
}

pub fn list(v: &Json) -> impl Iterator<Item = &Json> {
    v.as_array().into_iter().flatten()
}

/// One of `n` things, or nothing if there are none.
pub fn pick<'a, T>(of: &'a [T], r: &mut impl Random) -> &'a T {
    &of[r.below(of.len() as i32) as usize]
}

pub fn shuffle<T>(of: &mut [T], r: &mut impl Random) {
    for i in (1..of.len()).rev() {
        of.swap(i, r.below(i as i32 + 1) as usize);
    }
}

/// Things with a share each.
pub struct Weighted<T> {
    items: Vec<(i32, T)>,
    total: i32,
}

impl<T> Weighted<T> {
    pub fn new(v: &Json, mut item: impl FnMut(&Json) -> T) -> Self {
        let items = list(v).map(|e| (int(&e["weight"], 1), item(&e["data"])));
        let items: Vec<_> = items.collect();
        Self {
            total: items.iter().map(|i| i.0).sum(),
            items,
        }
    }

    pub fn pick(&self, r: &mut impl Random) -> &T {
        let mut at = r.below(self.total);
        let found = self.items.iter().find(|(weight, _)| {
            at -= weight;
            at < 0
        });
        &found.unwrap_or(&self.items[0]).1
    }
}

/// A whole number, mostly a random one.
pub enum Int {
    Fixed(i32),
    Uniform(i32, i32),
    LowBiased(i32, i32),
    VeryLowBiased(i32, i32),
    Clamped(Box<Int>, i32, i32),
    Normal(f32, f32, i32, i32),
    Weighted(Weighted<Int>),
    /// From, to, and the width of the flat top.
    Trapezoid(i32, i32, i32),
}

impl Int {
    pub fn new(v: &Json) -> Self {
        if let Some(n) = v.as_i64() {
            return Int::Fixed(n as i32);
        }
        let (min, max) = (int(&v["min_inclusive"], 0), int(&v["max_inclusive"], 0));
        match kind(v) {
            "constant" => Int::Fixed(int(&v["value"], 0)),
            "" | "uniform" => Int::Uniform(min, max),
            "biased_to_bottom" => Int::LowBiased(min, max),
            "very_biased_to_bottom" => Int::VeryLowBiased(min, max),
            "clamped" => Int::Clamped(Box::new(Int::new(&v["source"])), min, max),
            "clamped_normal" => Int::Normal(
                float(&v["mean"], 0.0),
                float(&v["deviation"], 0.0),
                min,
                max,
            ),
            "weighted_list" => Int::Weighted(Weighted::new(&v["distribution"], Int::new)),
            "trapezoid" => {
                Int::Trapezoid(int(&v["min"], 0), int(&v["max"], 0), int(&v["plateau"], 0))
            }
            other => panic!("unknown number {other}"),
        }
    }

    pub fn get(&self, r: &mut impl Random) -> i32 {
        match *self {
            Int::Fixed(n) => n,
            Int::Uniform(min, max) => r.within(min, max),
            Int::LowBiased(min, max) => {
                let n = r.below(max - min + 1) + 1;
                min + r.below(n)
            }
            Int::VeryLowBiased(min, max) => {
                let n = r.below(max - min + 1) + 1;
                let n = r.below(n) + 1;
                min + r.below(n)
            }
            Int::Clamped(ref source, min, max) => source.get(r).clamp(min, max),
            Int::Normal(mean, deviation, min, max) => {
                normal(r, mean, deviation, min as f32, max as f32) as i32
            }
            Int::Weighted(ref of) => of.pick(r).get(r),
            Int::Trapezoid(min, max, plateau) => {
                if plateau == 0 && max == -min {
                    return r.below(max + 1) - r.below(max + 1);
                }
                let width = max - min;
                if plateau == width {
                    return r.within(min, max);
                }
                let slope = (width - plateau) / 2;
                let a = r.within(0, width - slope);
                min + a + r.within(0, slope)
            }
        }
    }

    /// The smallest and the largest possible.
    pub fn range(&self) -> (i32, i32) {
        match self {
            Int::Fixed(n) => (*n, *n),
            Int::Uniform(a, b)
            | Int::LowBiased(a, b)
            | Int::VeryLowBiased(a, b)
            | Int::Normal(_, _, a, b)
            | Int::Trapezoid(a, b, _) => (*a, *b),
            Int::Clamped(of, a, b) => {
                let (min, max) = of.range();
                (min.max(*a), max.min(*b))
            }
            Int::Weighted(of) => {
                let ranges = || of.items.iter().map(|i| i.1.range());
                let min = ranges().map(|r| r.0).min().unwrap_or(0);
                (min, ranges().map(|r| r.1).max().unwrap_or(0))
            }
        }
    }
}

/// Normally distributed within bounds.
pub fn normal(r: &mut impl Random, mean: f32, deviation: f32, min: f32, max: f32) -> f32 {
    (mean + r.gaussian() as f32 * deviation).clamp(min, max)
}

pub enum Float {
    Fixed(f32),
    Uniform(f32, f32),
    Normal(f32, f32, f32, f32),
    Trapezoid(f32, f32, f32),
}

impl Float {
    pub fn new(v: &Json) -> Self {
        if let Some(n) = v.as_f64() {
            return Float::Fixed(n as f32);
        }
        let f = |key: &str| float(&v[key], 0.0);
        match kind(v) {
            "uniform" => Float::Uniform(f("min_inclusive"), f("max_exclusive")),
            "clamped_normal" => Float::Normal(f("mean"), f("deviation"), f("min"), f("max")),
            "trapezoid" => Float::Trapezoid(f("min"), f("max"), f("plateau")),
            other => panic!("unknown number {other}"),
        }
    }

    pub fn get(&self, r: &mut impl Random) -> f32 {
        match *self {
            Float::Fixed(n) => n,
            Float::Uniform(min, max) => r.float_between(min, max),
            Float::Normal(mean, deviation, min, max) => normal(r, mean, deviation, min, max),
            Float::Trapezoid(min, max, plateau) => {
                let width = max - min;
                let slope = (width - plateau) / 2.0;
                let a = r.float() * (width - slope);
                min + a + r.float() * slope
            }
        }
    }
}

/// A random height.
pub enum Height {
    Uniform(i32, i32),
    LowBiased(i32, i32, i32),
    VeryLowBiased(i32, i32, i32),
    Trapezoid(i32, i32, i32),
}

impl Height {
    pub fn new(v: &Json) -> Self {
        let (min, max) = (anchor(&v["min_inclusive"]), anchor(&v["max_inclusive"]));
        let inner = int(&v["inner"], 1);
        match kind(v) {
            "uniform" => Height::Uniform(min, max),
            "biased_to_bottom" => Height::LowBiased(min, max, inner),
            "very_biased_to_bottom" => Height::VeryLowBiased(min, max, inner),
            "trapezoid" => Height::Trapezoid(min, max, int(&v["plateau"], 0)),
            _ => {
                let y = anchor(if v["value"].is_null() { v } else { &v["value"] });
                Height::Uniform(y, y)
            }
        }
    }

    pub fn get(&self, r: &mut impl Random) -> i32 {
        match *self {
            Height::Uniform(min, max) if min > max => min,
            Height::Uniform(min, max) => r.within(min, max),
            Height::LowBiased(min, max, inner) => {
                if max - min < inner {
                    return min;
                }
                let n = r.below(max - min - inner + 1);
                r.below(n + inner) + min
            }
            Height::VeryLowBiased(min, max, inner) => {
                if max - min < inner {
                    return min;
                }
                let n = r.between(min + inner, max);
                let n = r.between(min, n - 1);
                r.between(min, n - 1 + inner)
            }
            Height::Trapezoid(min, max, plateau) => {
                if min > max {
                    return min;
                }
                let width = max - min;
                if plateau >= width {
                    return r.within(min, max);
                }
                let slope = (width - plateau) / 2;
                let a = r.within(0, width - slope);
                min + a + r.within(0, slope)
            }
        }
    }
}

/// A condition on a block and what is around it.
pub enum Test {
    Always,
    All(Vec<Test>),
    Any(Vec<Test>),
    Not(Box<Test>),
    In(Pos, Set),
    Fluid(Pos, Fluids),
    Solid(Pos),
    Replaceable(Pos),
    Survives(Pos, BlockState),
    Sturdy(Pos, Side),
    InWorld(Pos),
    Heights(i32, i32),
    Volume(Pos, Pos, Box<Test>),
}

/// Which fluids a condition accepts.
#[derive(Default)]
pub struct Fluids {
    none: bool,
    /// Standing and flowing.
    water: [bool; 2],
    lava: [bool; 2],
}

impl Fluids {
    fn new(v: &Json) -> Self {
        let mut fluids = Self::default();
        for name in v
            .as_str()
            .into_iter()
            .chain(list(v).filter_map(Json::as_str))
        {
            match short(name) {
                "empty" => fluids.none = true,
                "water" => fluids.water[0] = true,
                "flowing_water" => fluids.water[1] = true,
                "lava" => fluids.lava[0] = true,
                "flowing_lava" => fluids.lava[1] = true,
                "#water" => fluids.water = [true; 2],
                "#lava" => fluids.lava = [true; 2],
                other => panic!("unknown fluid {other}"),
            }
        }
        fluids
    }

    fn has(&self, s: BlockState) -> bool {
        if s.has_water() {
            self.water[usize::from(!water_source(s))]
        } else if s.has_lava() {
            self.lava[usize::from(!s.is(Prop::Level, Value::N0))]
        } else {
            self.none
        }
    }
}

fn offset(v: &Json) -> Pos {
    std::array::from_fn(|i| int(&v[i], 0))
}

impl Test {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        let at = offset(&v["offset"]);
        let all = || list(&v["predicates"]).map(|p| Test::new(p, facts));
        match kind(v) {
            "true" | "" => Test::Always,
            "all_of" => Test::All(all().collect()),
            "any_of" => Test::Any(all().collect()),
            "not" => Test::Not(Box::new(Test::new(&v["predicate"], facts))),
            "matching_blocks" => Test::In(at, facts.set(&v["blocks"])),
            "matching_block_tag" => Test::In(at, facts.tag(v["tag"].as_str().unwrap_or_default())),
            "matching_fluids" => Test::Fluid(at, Fluids::new(&v["fluids"])),
            "solid" => Test::Solid(at),
            "replaceable" => Test::Replaceable(at),
            "would_survive" => Test::Survives(at, state(&v["state"])),
            "has_sturdy_face" => {
                Test::Sturdy(at, Side::by_name(v["direction"].as_str().unwrap_or("up")))
            }
            "inside_world_bounds" => Test::InWorld(at),
            "height_range" => {
                let of = &v["height"];
                let of = if of.is_null() { v } else { of };
                Test::Heights(anchor(&of["min_inclusive"]), anchor(&of["max_inclusive"]))
            }
            "volume_match" => Test::Volume(
                offset(&v["min"]),
                offset(&v["max"]),
                Box::new(Test::new(&v["match"], facts)),
            ),
            other => panic!("unknown condition {other}"),
        }
    }

    pub fn holds(&self, w: &Region, p: Pos) -> bool {
        match self {
            Test::Always => true,
            Test::All(of) => of.iter().all(|t| t.holds(w, p)),
            Test::Any(of) => of.iter().any(|t| t.holds(w, p)),
            Test::Not(t) => !t.holds(w, p),
            Test::In(at, set) => set.has(w.get(add(p, *at))),
            Test::Fluid(at, fluids) => fluids.has(w.get(add(p, *at))),
            Test::Solid(at) => w.facts.solid(w.get(add(p, *at))),
            Test::Replaceable(at) => w.get(add(p, *at)).block().replaceable(),
            Test::Survives(at, s) => w.survives(*s, add(p, *at)),
            Test::Sturdy(at, side) => w.facts.sturdy(w.get(add(p, *at)), *side),
            Test::InWorld(at) => (MIN_Y..=MAX_Y).contains(&(p[1] + at[1])),
            Test::Heights(min, max) => (*min..=*max).contains(&p[1]),
            Test::Volume(min, max, t) => (min[0]..=max[0]).all(|x| {
                (min[2]..=max[2]).all(|z| (min[1]..=max[1]).all(|y| t.holds(w, add(p, [x, y, z]))))
            }),
        }
    }
}

/// A block from `{id, properties}` or its name alone.
pub fn state(v: &Json) -> BlockState {
    let name = v.as_str().or_else(|| v["id"].as_str());
    let name = name.unwrap_or_else(|| panic!("no block in {v}"));
    let block = crate::data::BlockId::by_name(name).unwrap_or_else(|| panic!("no block {name}"));
    let properties = v["properties"].as_object().into_iter().flatten();
    BlockState::named(
        block,
        properties.filter_map(|(k, v)| Some((k.as_str(), v.as_str()?))),
    )
}

/// Says which block to place.
pub enum Source {
    One(BlockState),
    Weighted(Weighted<BlockState>),
    Random(Vec<BlockState>),
    /// Along an axis, a random one if none is given.
    Turned(Box<Source>, Option<Side>),
    Number(Box<Source>, Prop, Int),
    /// The first whose condition holds; then the other one, then none.
    Rules(Vec<(Test, Source)>, Option<Box<Source>>),
    Noise(Noise, f32, Vec<BlockState>),
    Threshold {
        noise: Noise,
        scale: f32,
        threshold: f32,
        high_chance: f32,
        default: BlockState,
        low: Vec<BlockState>,
        high: Vec<BlockState>,
    },
    DualNoise {
        noise: Noise,
        scale: f32,
        slow: Noise,
        slow_scale: f32,
        variety: (i32, i32),
        states: Vec<BlockState>,
    },
}

/// The one of a list that a noise between -1 and 1 points at.
fn by_noise(of: &[BlockState], noise: f32) -> BlockState {
    let at = ((1.0 + noise) / 2.0).clamp(0.0, 0.9999);
    of[(at * of.len() as f32) as usize]
}

fn noise_at(noise: &Noise, p: Pos, scale: f32) -> f32 {
    let [x, y, z] = p.map(|v| f64::from(v) * f64::from(scale));
    noise.get(x, y, z)
}

impl Source {
    /// `named` has the sources that others call by name.
    pub fn new(v: &Json, named: &Json, facts: &Facts) -> Self {
        if let Some(name) = v.as_str() {
            return Source::new(&named[short(name)], named, facts);
        }
        if v["type"].is_null() {
            return Source::One(state(v));
        }
        let inner = |key: &str| Box::new(Source::new(&v[key], named, facts));
        let states = |key: &str| list(&v[key]).map(state).collect::<Vec<_>>();
        let seed = v["seed"].as_i64().unwrap_or(0);
        let noise = |key: &str| Noise::with_seed(seed, &v[key]);
        let scale = float(&v["scale"], 1.0);
        match kind(v) {
            "simple" => Source::One(state(&v["state"])),
            "weighted" => Source::Weighted(Weighted::new(&v["entries"], state)),
            "random_block" => {
                let blocks = facts.list(&v["blocks"]);
                Source::Random(blocks.into_iter().map(|b| b.state()).collect())
            }
            "rotated" => Source::Turned(inner("state"), v["direction"].as_str().map(Side::by_name)),
            "randomized_int" => {
                let prop = match v["property"].as_str() {
                    Some("age") => Prop::Age,
                    Some("pickles") => Prop::Pickles,
                    other => panic!("unknown property {other:?}"),
                };
                Source::Number(inner("source"), prop, Int::new(&v["values"]))
            }
            "rule_based" => {
                let rules = list(&v["rules"]).map(|r| {
                    let test = Test::new(&r["if_true"], facts);
                    (test, Source::new(&r["then"], named, facts))
                });
                let fallback = (!v["fallback"].is_null()).then(|| inner("fallback"));
                Source::Rules(rules.collect(), fallback)
            }
            "noise" => Source::Noise(noise("noise"), scale, states("states")),
            "noise_threshold" => Source::Threshold {
                noise: noise("noise"),
                scale,
                threshold: float(&v["threshold"], 0.0),
                high_chance: float(&v["high_chance"], 0.0),
                default: state(&v["default_state"]),
                low: states("low_states"),
                high: states("high_states"),
            },
            "dual_noise" => Source::DualNoise {
                noise: noise("noise"),
                scale,
                slow: noise("slow_noise"),
                slow_scale: float(&v["slow_scale"], 1.0),
                variety: (int(&v["variety"][0], 1), int(&v["variety"][1], 1)),
                states: states("states"),
            },
            other => panic!("unknown block source {other}"),
        }
    }

    pub fn get(&self, w: &Region, r: &mut impl Random, p: Pos) -> Option<BlockState> {
        Some(match self {
            Source::One(s) => *s,
            Source::Weighted(of) => *of.pick(r),
            Source::Random(of) => *pick(of, r),
            Source::Turned(of, side) => {
                let side = side.unwrap_or_else(|| *pick(&Side::ALL, r));
                let s = of.get(w, r, p)?;
                s.with(Prop::Axis, side.axis())
                    .with(Prop::Facing, side.value())
            }
            Source::Number(of, prop, n) => {
                let s = of.get(w, r, p)?;
                s.with(*prop, number(n.get(r)))
            }
            Source::Rules(rules, fallback) => {
                for (test, then) in rules {
                    if test.holds(w, p)
                        && let Some(s) = then.get(w, r, p)
                    {
                        return Some(s);
                    }
                }
                return fallback.as_ref()?.get(w, r, p);
            }
            Source::Noise(noise, scale, states) => by_noise(states, noise_at(noise, p, *scale)),
            Source::Threshold {
                noise,
                scale,
                threshold,
                high_chance,
                default,
                low,
                high,
            } => {
                if noise_at(noise, p, *scale) < *threshold {
                    *pick(low, r)
                } else if r.float() < *high_chance {
                    *pick(high, r)
                } else {
                    *default
                }
            }
            Source::DualNoise {
                noise,
                scale,
                slow,
                slow_scale,
                variety,
                states,
            } => {
                let slow = |p| noise_at(slow, p, *slow_scale);
                let (min, max) = (f64::from(variety.0), f64::from(variety.1 + 1));
                let t = ((f64::from(slow(p)) + 1.0) / 2.0).clamp(0.0, 1.0);
                let n = (min + t * (max - min)) as i32;
                let few = (0..n).map(|i| {
                    let far = add(p, [i * 54545, 0, i * 34234]);
                    by_noise(states, slow(far))
                });
                by_noise(&few.collect::<Vec<_>>(), noise_at(noise, p, *scale))
            }
        })
    }

    /// The same, but what is there already if there is no other answer.
    pub fn always(&self, w: &Region, r: &mut impl Random, p: Pos) -> BlockState {
        self.get(w, r, p).unwrap_or_else(|| w.get(p))
    }
}
