//! What lies in the ground: ores, pockets of other soil, lakes, springs, rocks, dungeons
//! and geodes.

use super::blocks::{Facts, Pos, Set, Side, add, distance_squared, truth, up, water_source};
use super::carve::sin;
use super::choice::{Int, Source, Test, float, int, list, pick};
use super::climate::{Temperature, Traits};
use super::density::short;
use super::features::{air_or_water, is_water, set_unless_kept};
use super::noise::Noise;
use super::random::{Dice, Random};
use super::region::{Heights, MAX_Y, Region, SEA};
use crate::data::{BlockState, Prop, Value, block};
use crate::world::MIN_Y;
use serde_json::Value as Json;
use std::f32::consts::PI;

/// What an ore can replace.
enum Rock {
    Any,
    In(Set),
    Not(Box<Rock>),
    All(Vec<Rock>),
    AnyOf(Vec<Rock>),
    Between(i32, i32),
}

impl Rock {
    fn new(v: &Json, facts: &Facts) -> Self {
        let all = || list(&v["rules"]).map(|r| Rock::new(r, facts)).collect();
        match v["predicate_type"].as_str().map_or("", short) {
            "always_true" => Rock::Any,
            "tag_match" => Rock::In(facts.tag(v["tag"].as_str().unwrap_or_default())),
            "block_match" => Rock::In(facts.set(&v["block"])),
            "not" => Rock::Not(Box::new(Rock::new(&v["rule"], facts))),
            "all_of" => Rock::All(all()),
            "any_of" => Rock::AnyOf(all()),
            "height_match" => Rock::Between(
                int(&v["min_inclusive"], i32::MIN),
                int(&v["max_inclusive"], i32::MAX),
            ),
            other => panic!("unknown rock {other}"),
        }
    }

    fn fits(&self, s: BlockState, y: i32) -> bool {
        match self {
            Rock::Any => true,
            Rock::In(set) => set.has(s),
            Rock::Not(r) => !r.fits(s, y),
            Rock::All(of) => of.iter().all(|r| r.fits(s, y)),
            Rock::AnyOf(of) => of.iter().any(|r| r.fits(s, y)),
            Rock::Between(min, max) => (*min..=*max).contains(&y),
        }
    }
}

pub struct Ore {
    size: i32,
    /// How often ore next to air is left out.
    hidden: f32,
    targets: Vec<(Rock, BlockState)>,
}

impl Ore {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        let targets = list(&v["targets"]).map(|t| {
            let rock = Rock::new(&t["target"], facts);
            (rock, super::choice::state(&t["state"]))
        });
        Self {
            size: int(&v["size"], 0),
            hidden: float(&v["discard_chance_on_air_exposure"], 0.0),
            targets: targets.collect(),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let angle = f64::from(r.float() * PI);
        let size = self.size as f32;
        let half = size / 8.0;
        let more = ((size / 16.0 * 2.0 + 1.0) / 2.0).ceil() as i32;
        let (dx, dz) = (angle.sin() * f64::from(half), angle.cos() * f64::from(half));
        let [x, y, z] = p.map(f64::from);
        let y0 = y + f64::from(r.below(3) - 2);
        let y1 = y + f64::from(r.below(3) - 2);
        let wide = half.ceil() as i32 + more;
        let min = add(p, [-wide, -2 - more, -wide]);
        let under_ground = (min[0]..=min[0] + 2 * wide).any(|x| {
            (min[2]..=min[2] + 2 * wide).any(|z| min[1] <= w.height(Heights::FloorBefore, x, z))
        });
        let line = [[x + dx, y0, z + dz], [x - dx, y1, z - dz]];
        under_ground && self.fill(w, r, line, min, [2 * wide, 2 * (2 + more)])
    }

    /// Balls along a line, each block only once.
    fn fill(
        &self,
        w: &mut Region,
        r: &mut Dice,
        [from, to]: [[f64; 3]; 2],
        min: Pos,
        size: [i32; 2],
    ) -> bool {
        let mut balls: Vec<([f64; 3], f64)> = (0..self.size)
            .map(|i| {
                let t = i as f32 / self.size as f32;
                let at = std::array::from_fn(|a| from[a] + f64::from(t) * (to[a] - from[a]));
                let wide = r.double() * f64::from(self.size) / 16.0;
                let bulge = f64::from(sin(f64::from(PI * t)) + 1.0);
                (at, (bulge * wide + 1.0) / 2.0)
            })
            .collect();
        for i in 0..balls.len() {
            for j in i + 1..balls.len() {
                let ((a, ra), (b, rb)) = (balls[i], balls[j]);
                if ra <= 0.0 || rb <= 0.0 {
                    continue;
                }
                let apart: f64 = (0..3).map(|k| (a[k] - b[k]) * (a[k] - b[k])).sum();
                if (ra - rb) * (ra - rb) > apart {
                    balls[if ra > rb { j } else { i }].1 = -1.0;
                }
            }
        }
        let mut done = vec![false; (size[0] * size[0] * size[1]) as usize * 2];
        let mut any = false;
        for (at, radius) in balls.into_iter().filter(|b| b.1 >= 0.0) {
            let low: Pos = std::array::from_fn(|i| ((at[i] - radius).floor() as i32).max(min[i]));
            let high: Pos = std::array::from_fn(|i| ((at[i] + radius).floor() as i32).max(low[i]));
            let away = |v: i32, i: usize| {
                let d = (f64::from(v) + 0.5 - at[i]) / radius;
                d * d
            };
            for x in low[0]..=high[0] {
                if away(x, 0) >= 1.0 {
                    continue;
                }
                for y in low[1]..=high[1] {
                    if away(x, 0) + away(y, 1) >= 1.0 {
                        continue;
                    }
                    for z in low[2]..=high[2] {
                        if away(x, 0) + away(y, 1) + away(z, 2) >= 1.0
                            || !(MIN_Y..=MAX_Y).contains(&y)
                        {
                            continue;
                        }
                        // The game's numbering of the blocks overlaps at the edges.
                        let i = (x - min[0])
                            + (y - min[1]) * size[0]
                            + (z - min[2]) * size[0] * size[1];
                        let i = i as usize;
                        if i >= done.len() {
                            done.resize(i + 1, false);
                        }
                        if !std::mem::replace(&mut done[i], true) {
                            any |= self.put(w, r, [x, y, z]);
                        }
                    }
                }
            }
        }
        any
    }

    fn put(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let s = w.get(p);
        for (rock, ore) in &self.targets {
            if !rock.fits(s, p[1]) {
                continue;
            }
            let anyway = self.hidden <= 0.0 || self.hidden < 1.0 && r.float() >= self.hidden;
            if anyway || !Side::ALL.iter().any(|d| w.is_air(d.from(p))) {
                w.set(p, *ore);
                return true;
            }
        }
        false
    }
}

pub fn disk(
    source: &Source,
    target: &Test,
    radius: i32,
    half: i32,
    w: &mut Region,
    r: &mut Dice,
    p: Pos,
) -> bool {
    let mut any = false;
    for z in -radius..=radius {
        for x in -radius..=radius {
            if x * x + z * z > radius * radius {
                continue;
            }
            for y in (-half..=half).rev() {
                let p = add(p, [x, y, z]);
                if target.holds(w, p)
                    && let Some(s) = source.get(w, r, p)
                {
                    w.set(p, s);
                    any = true;
                }
            }
        }
    }
    any
}

pub struct Lake {
    fluid: Source,
    barrier: Source,
    allowed: Test,
    replace: Test,
    barrier_replace: Test,
}

impl Lake {
    pub fn new(v: &Json, named: &Json, facts: &Facts) -> Self {
        let source = |key: &str| Source::new(&v[key], named, facts);
        let test = |key: &str| Test::new(&v[key], facts);
        Self {
            fluid: source("fluid"),
            barrier: source("barrier"),
            allowed: test("can_place_feature"),
            replace: test("can_replace_with_air_or_fluid"),
            barrier_replace: test("can_replace_with_barrier"),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        if p[1] <= MIN_Y + 4 {
            return false;
        }
        let p = add(p, [-8, -4, -8]);
        let mut hole = [false; 2048];
        let at = |x: i32, y: i32, z: i32| ((x * 16 + z) * 8 + y) as usize;
        for _ in 0..r.below(4) + 4 {
            let size = [(6.0, 3.0), (4.0, 2.0), (6.0, 3.0)].map(|(a, b)| r.double() * a + b);
            let room = [(16.0, 2.0, 1.0), (8.0, 4.0, 2.0), (16.0, 2.0, 1.0)];
            let mut middle = [0.0; 3];
            for i in 0..3 {
                let (all, edge, from) = room[i];
                middle[i] = r.double() * (all - size[i] - edge) + from + size[i] / 2.0;
            }
            for x in 1..15 {
                for z in 1..15 {
                    for y in 1..7 {
                        let p = [x, y, z].map(f64::from);
                        let away = |i: usize| ((p[i] - middle[i]) / (size[i] / 2.0)).powi(2);
                        if away(0) + away(1) + away(2) < 1.0 {
                            hole[at(x, y, z)] = true;
                        }
                    }
                }
            }
        }
        let everywhere =
            || (0..16).flat_map(|x| (0..16).flat_map(move |z| (0..8).map(move |y| [x, y, z])));
        let shore = |[x, y, z]: Pos| {
            !hole[at(x, y, z)]
                && (x < 15 && hole[at(x + 1, y, z)]
                    || x > 0 && hole[at(x - 1, y, z)]
                    || z < 15 && hole[at(x, y, z + 1)]
                    || z > 0 && hole[at(x, y, z - 1)]
                    || y < 7 && hole[at(x, y + 1, z)]
                    || y > 0 && hole[at(x, y - 1, z)])
        };
        let fluid = self.fluid.always(w, r, p);
        for q in everywhere().filter(|q| shore(*q)) {
            let at = add(p, q);
            let s = w.get(at);
            let liquid = matches!(s.block(), block::WATER | block::LAVA);
            if q[1] >= 4 && liquid
                || q[1] < 4 && !w.facts.solid(s) && s != fluid
                || !self.allowed.holds(w, at)
            {
                return false;
            }
        }
        for q in everywhere() {
            let to = add(p, q);
            if hole[at(q[0], q[1], q[2])] && self.replace.holds(w, to) {
                let air = q[1] >= 4;
                w.set(to, if air { block::CAVE_AIR.state() } else { fluid });
            }
        }
        let barrier = self.barrier.always(w, r, p);
        if !barrier.is_air() {
            for q in everywhere().filter(|q| shore(*q)) {
                if q[1] >= 4 && r.below(2) == 0 {
                    continue;
                }
                let to = add(p, q);
                if w.facts.solid(w.get(to)) && self.barrier_replace.holds(w, to) {
                    w.set(to, barrier);
                }
            }
        }
        true
    }
}

pub struct Spring {
    fluid: BlockState,
    valid: Set,
    below: bool,
    rocks: usize,
    holes: usize,
}

impl Spring {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        let lava = v["state"]["id"].as_str().map(short) == Some("lava");
        let fluid = if lava { block::LAVA } else { block::WATER };
        Self {
            // It flows from here, but what is placed is a source.
            fluid: fluid.state(),
            valid: facts.set(&v["valid_blocks"]),
            below: v["requires_block_below"].as_bool().unwrap_or(true),
            rocks: int(&v["rock_count"], 4) as usize,
            holes: int(&v["hole_count"], 1) as usize,
        }
    }

    pub fn place(&self, w: &mut Region, p: Pos) -> bool {
        let valid = |p: Pos| self.valid.has(w.get(p));
        if !valid(up(p, 1)) || self.below && !valid(up(p, -1)) || !w.is_air(p) && !valid(p) {
            return false;
        }
        let sides = || Side::ALL.iter().filter(|d| **d != Side::Up);
        if sides().filter(|d| valid(d.from(p))).count() != self.rocks
            || sides().filter(|d| w.is_air(d.from(p))).count() != self.holes
        {
            return false;
        }
        w.set(p, self.fluid);
        true
    }
}

/// A round rock.
pub fn blob(state: BlockState, on: &Test, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let mut p = p;
    while p[1] > MIN_Y + 3 && !on.holds(w, up(p, -1)) {
        p = up(p, -1);
    }
    if p[1] <= MIN_Y + 3 {
        return false;
    }
    for _ in 0..3 {
        let size: Pos = [r.below(2), r.below(2), r.below(2)];
        let radius = size.iter().sum::<i32>() as f32 * 0.333 + 0.5;
        for x in -size[0]..=size[0] {
            for y in -size[1]..=size[1] {
                for z in -size[2]..=size[2] {
                    let at = add(p, [x, y, z]);
                    if distance_squared(at, p) <= f64::from(radius * radius) {
                        w.set(at, state);
                    }
                }
            }
        }
        let x = r.below(2) - 1;
        let y = -r.below(2);
        p = add(p, [x, y, r.below(2) - 1]);
    }
    true
}

/// A tall spike of ice.
pub struct Spike {
    pub state: BlockState,
    pub on: Test,
    pub replace: Test,
}

impl Spike {
    fn free(&self, w: &Region, p: Pos) -> bool {
        w.is_air(p) || self.replace.holds(w, p)
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let mut p = p;
        while w.is_air(p) && p[1] > MIN_Y + 2 {
            p = up(p, -1);
        }
        if !self.on.holds(w, p) {
            return false;
        }
        p = up(p, r.below(4));
        let height = r.below(4) + 7;
        let wide = height / 4 + r.below(2);
        if wide > 1 && r.below(60) == 0 {
            p = up(p, 10 + r.below(30));
        }
        for y in 0..height {
            let radius = (1.0 - y as f32 / height as f32) * wide as f32;
            let size = radius.ceil() as i32;
            for x in -size..=size {
                let dx = x.abs() as f32 - 0.25;
                for z in -size..=size {
                    let dz = z.abs() as f32 - 0.25;
                    if (x != 0 || z != 0) && dx * dx + dz * dz > radius * radius {
                        continue;
                    }
                    if (x.abs() == size || z.abs() == size) && r.float() > 0.75 {
                        continue;
                    }
                    for y in [y, -y] {
                        let p = add(p, [x, y, z]);
                        if self.free(w, p) {
                            w.set(p, self.state);
                        }
                        if y == 0 || size <= 1 {
                            break;
                        }
                    }
                }
            }
        }
        let foot = (wide - 1).clamp(0, 1);
        for x in -foot..=foot {
            for z in -foot..=foot {
                let mut p = add(p, [x, -1, z]);
                let corner = x.abs() == 1 && z.abs() == 1;
                let mut left = if corner { r.below(5) } else { 50 };
                while p[1] > 50 && (self.free(w, p) || w.get(p) == self.state) {
                    w.set(p, self.state);
                    p = up(p, -1);
                    left -= 1;
                    if left <= 0 {
                        p = up(p, -(r.below(5) + 1));
                        left = r.below(5);
                    }
                }
            }
        }
        true
    }
}

/// Snow and ice on what is open to the sky of the middle chunk.
pub fn freeze(w: &mut Region, traits: &[Traits], temperature: &Temperature) {
    for x in 0..16 {
        for z in 0..16 {
            let (x, z) = (w.chunk[0] * 16 + x, w.chunk[1] * 16 + z);
            let p = [x, w.height(Heights::Motion, x, z), z];
            let below = up(p, -1);
            let traits = &traits[w.biome(p).0 as usize];
            let s = w.get(below);
            if is_water(s) && water_source(s) && temperature.snows(traits, below, SEA) {
                w.set(below, block::ICE.state());
            }
            let snow = block::SNOW.state();
            if temperature.snows(traits, p, SEA)
                && p[1] <= MAX_Y
                && (w.is_air(p) || w.get(p).block() == block::SNOW)
                && w.survives(snow, p)
            {
                w.set(p, snow);
                let s = w.get(below).with(Prop::Snowy, Value::True);
                w.set(below, s);
            }
        }
    }
}

/// A dungeon.
pub fn monster_room(w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let wide = [r.below(2) + 2, r.below(2) + 2];
    let inside = |x: i32, z: i32| x.abs() <= wide[0] && z.abs() <= wide[1];
    let columns = || {
        let z = -wide[1] - 1..=wide[1] + 1;
        (-wide[0] - 1..=wide[0] + 1).flat_map(move |x| z.clone().map(move |z| (x, z)))
    };
    let mut doors = 0;
    for (x, z) in columns() {
        let solid = |y: i32| w.facts.solid(w.get(add(p, [x, y, z])));
        if !solid(-1) || !solid(4) {
            return false;
        }
        let open = |y: i32| w.is_air(add(p, [x, y, z]));
        if !inside(x, z) && open(0) && open(1) {
            doors += 1;
        }
    }
    if !(1..=5).contains(&doors) {
        return false;
    }
    let air = block::CAVE_AIR.state();
    for x in -wide[0] - 1..=wide[0] + 1 {
        for y in (-1..=3).rev() {
            for z in -wide[1] - 1..=wide[1] + 1 {
                let at = add(p, [x, y, z]);
                let s = w.get(at);
                if inside(x, z) && y != -1 {
                    if !matches!(s.block(), block::CHEST | block::SPAWNER) {
                        set_unless_kept(w, at, air);
                    }
                } else if at[1] >= MIN_Y && !w.facts.solid(w.get(up(at, -1))) {
                    w.set(at, air);
                } else if w.facts.solid(s) && s.block() != block::CHEST {
                    let mossy = y == -1 && r.below(4) != 0;
                    let stone = if mossy {
                        block::MOSSY_COBBLESTONE
                    } else {
                        block::COBBLESTONE
                    };
                    set_unless_kept(w, at, stone.state());
                }
            }
        }
    }
    for _ in 0..2 {
        for _ in 0..3 {
            let x = r.below(wide[0] * 2 + 1) - wide[0];
            let z = r.below(wide[1] * 2 + 1) - wide[1];
            let at = add(p, [x, 0, z]);
            let walls = Side::AROUND
                .iter()
                .filter(|d| w.facts.solid(w.get(d.from(at))));
            if w.is_air(at) && walls.count() == 1 {
                let chest = block::CHEST
                    .state()
                    .with(Prop::Facing, chest_side(w, at).value());
                set_unless_kept(w, at, chest);
                // What is inside.
                r.next_long();
                break;
            }
        }
    }
    set_unless_kept(w, p, block::SPAWNER.state());
    // Who comes out of it.
    r.below(4);
    true
}

/// Where a chest looks: away from the only wall.
fn chest_side(w: &Region, p: Pos) -> Side {
    let wall = |d: Side| {
        let s = w.get(d.from(p));
        s.opacity() == 15 && w.facts.cube(s)
    };
    let chest = |d: &Side| w.get(d.from(p)).block() == block::CHEST;
    if Side::AROUND.iter().any(chest) {
        return Side::North;
    }
    let mut walls = Side::AROUND.into_iter().filter(|d| wall(*d));
    if let (Some(d), None) = (walls.next(), walls.next()) {
        return d.opposite();
    }
    let mut side = Side::North;
    if wall(side) {
        side = side.opposite();
    }
    if wall(side) {
        side = side.clockwise();
    }
    if wall(side) {
        side = side.opposite();
    }
    side
}

pub struct Geode {
    points: Int,
    wall: Int,
    offset: Int,
    /// Filling, inner, middle and outer.
    layers: [f64; 4],
    sources: [Source; 4],
    budding: Source,
    budding_chance: f64,
    buds: Vec<BlockState>,
    bud_chance: f64,
    buds_on_budding: bool,
    invalid: Set,
    allowed_invalid: i32,
    crack_chance: f64,
    crack_size: f64,
    crack_offset: i32,
    noise_factor: f64,
    size: (i32, i32),
}

impl Geode {
    pub fn new(v: &Json, named: &Json, facts: &Facts) -> Self {
        let (b, layers, crack) = (&v["blocks"], &v["layers"], &v["crack"]);
        let f = |v: &Json, or: f64| v.as_f64().unwrap_or(or);
        let n = |key: &str, or: Int| match &v[key] {
            Json::Null => or,
            n => Int::new(n),
        };
        let source = |key: &str| Source::new(&b[key], named, facts);
        Self {
            points: n("distribution_points", Int::Uniform(3, 4)),
            wall: n("outer_wall_distance", Int::Uniform(4, 5)),
            offset: n("point_offset", Int::Uniform(1, 2)),
            layers: [
                f(&layers["filling"], 1.7),
                f(&layers["inner_layer"], 2.2),
                f(&layers["middle_layer"], 3.2),
                f(&layers["outer_layer"], 4.2),
            ],
            sources: [
                source("filling_provider"),
                source("inner_layer_provider"),
                source("middle_layer_provider"),
                source("outer_layer_provider"),
            ],
            budding: source("alternate_inner_layer_provider"),
            budding_chance: f(&v["use_alternate_layer0_chance"], 0.0),
            buds: list(&b["inner_placements"])
                .map(super::choice::state)
                .collect(),
            bud_chance: f(&v["use_potential_placements_chance"], 0.35),
            buds_on_budding: v["placements_require_layer0_alternate"]
                .as_bool()
                .unwrap_or(true),
            invalid: facts.set(&b["invalid_blocks"]),
            allowed_invalid: int(&v["invalid_blocks_threshold"], 0),
            crack_chance: f(&crack["generate_crack_chance"], 1.0),
            crack_size: f(&crack["base_crack_size"], 2.0),
            crack_offset: int(&crack["crack_point_offset"], 2),
            noise_factor: f(&v["noise_multiplier"], 0.05),
            size: (
                int(&v["min_gen_offset"], -16),
                int(&v["max_gen_offset"], 16),
            ),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let count = self.points.get(r);
        let wall = f64::from(count) / f64::from(self.wall.range().1);
        let [filling, inner, middle, outer] = self.layers;
        let limit = |v: f64| 1.0 / v.sqrt();
        let limits = [
            limit(filling),
            limit(inner + wall),
            limit(middle + wall),
            limit(outer + wall),
        ];
        let crack = self.crack_size + r.double() / 2.0 + if count > 3 { wall } else { 0.0 };
        let crack = limit(crack);
        let cracked = f64::from(r.float()) < self.crack_chance;
        let mut invalid = 0;
        let mut points = Vec::new();
        for _ in 0..count {
            let at = add(p, [self.wall.get(r), self.wall.get(r), self.wall.get(r)]);
            let s = w.get(at);
            if s.is_air() || self.invalid.has(s) {
                invalid += 1;
                if invalid > self.allowed_invalid {
                    return false;
                }
            }
            points.push((at, f64::from(self.offset.get(r))));
        }
        let mut cracks = Vec::new();
        if cracked {
            let far = count * 2 + 1;
            let [x, z] = [[far, 0], [0, far], [far, far], [0, 0]][r.below(4) as usize];
            cracks.extend([7, 5, 1].map(|y| add(p, [x, y, z])));
        }
        let mut bud_places = Vec::new();
        let (from, to) = self.size;
        for z in from..=to {
            for y in from..=to {
                for x in from..=to {
                    let at = add(p, [x, y, z]);
                    let [fx, fy, fz] = at.map(f64::from);
                    let noise = f64::from(w.geode_noise.get(fx, fy, fz)) * self.noise_factor;
                    let near = |p: Pos, offset: f64| {
                        1.0 / (distance_squared(at, p) + offset).sqrt() + noise
                    };
                    let value: f64 = points.iter().map(|(p, offset)| near(*p, *offset)).sum();
                    if value < limits[3] {
                        continue;
                    }
                    let put = |w: &mut Region, r: &mut Dice, source: &Source| {
                        let s = source.always(w, r, at);
                        set_unless_kept(w, at, s);
                    };
                    if value >= limits[0] {
                        put(w, r, &self.sources[0]);
                        continue;
                    }
                    let open = cracks
                        .iter()
                        .map(|p| near(*p, f64::from(self.crack_offset)));
                    if cracked && open.sum::<f64>() >= crack {
                        set_unless_kept(w, at, BlockState::AIR);
                    } else if value >= limits[1] {
                        let budding = f64::from(r.float()) < self.budding_chance;
                        put(
                            w,
                            r,
                            if budding {
                                &self.budding
                            } else {
                                &self.sources[1]
                            },
                        );
                        if (!self.buds_on_budding || budding)
                            && f64::from(r.float()) < self.bud_chance
                        {
                            bud_places.push(at);
                        }
                    } else if value >= limits[2] {
                        put(w, r, &self.sources[2]);
                    } else {
                        put(w, r, &self.sources[3]);
                    }
                }
            }
        }
        for p in bud_places {
            let bud = *pick(&self.buds, r);
            for side in Side::ALL {
                let at = side.from(p);
                let there = w.get(at);
                if there.is_air() || is_water(there) && water_source(there) {
                    let s = bud.with(Prop::Facing, side.value());
                    let wet = truth(water_source(there));
                    set_unless_kept(w, at, s.with(Prop::Waterlogged, wet));
                    break;
                }
            }
        }
        true
    }
}

/// Magma on the floor of water.
pub struct Magma {
    pub range: i32,
    pub radius: i32,
    pub chance: f32,
}

impl Magma {
    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        if !is_water(w.get(p)) {
            return false;
        }
        let depth = (1..self.range).find(|y| !is_water(w.get(up(p, -y))));
        let floor = up(p, -depth.unwrap_or(self.range - 1));
        if is_water(w.get(floor)) {
            return false;
        }
        let mut any = false;
        let size = self.radius;
        for z in -size..=size {
            for y in -size..=size {
                for x in -size..=size {
                    let p = add(floor, [x, y, z]);
                    if r.float() < self.chance && Self::fits(w, p) {
                        w.set(p, block::MAGMA_BLOCK.state());
                        any = true;
                    }
                }
            }
        }
        any
    }

    fn fits(w: &Region, p: Pos) -> bool {
        let covers = |d: Side| {
            let s = w.get(d.from(p));
            s.opacity() == 15 && w.facts.sturdy(s, d.opposite())
        };
        !air_or_water(w.get(p)) && covers(Side::Down) && Side::AROUND.iter().all(|d| covers(*d))
    }
}

/// The noise that bends geodes.
pub fn geode_noise(seed: i64) -> Noise {
    Noise::with_seed(
        seed,
        &serde_json::json!({ "base_octave": -4, "base_amplitude": 0.955_388_882_960_065 }),
    )
}
