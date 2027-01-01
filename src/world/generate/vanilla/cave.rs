//! Dripstone, lichen and sculk.

use super::blocks::{
    Facts, Pos, Set, Side, add, distance_squared, steps_between, truth, up, water_source,
};
use super::carve::{cos, sin};
use super::choice::{Float, Int, float, int, normal, pick, shuffle};
use super::density::short;
use super::features::{air_or_water, is_water};
use super::random::{Dice, Random};
use super::region::{Heights, Region};
use crate::data::{BlockId, BlockState, Prop, Value, block};
use serde_json::Value as Json;

fn block_named(v: &Json) -> BlockId {
    super::choice::state(v).block()
}

/// Looks for the end of a cave above or below a place.
fn scan(
    w: &Region,
    p: Pos,
    range: i32,
    step: i32,
    end: impl Fn(BlockState) -> bool,
) -> Option<i32> {
    let y = (1..range).find(|i| !air_or_water(w.get(up(p, i * step))));
    let y = y.unwrap_or(range - 1) * step;
    end(w.get(up(p, y))).then_some(p[1] + y)
}

/// The block that spikes grow from, what it replaces, and the spikes.
struct Stone {
    base: BlockId,
    spike: BlockId,
    replace: Set,
}

impl Stone {
    fn new(v: &Json, facts: &Facts) -> Self {
        Self {
            base: block_named(&v["base_block"]),
            spike: block_named(&v["pointed_block"]),
            replace: facts.set(&v["replaceable_blocks"]),
        }
    }

    fn is_base(&self, s: BlockState) -> bool {
        s.block() == self.base || self.replace.has(s)
    }

    fn put_base(&self, w: &mut Region, p: Pos) -> bool {
        let fits = self.replace.has(w.get(p));
        if fits {
            w.set(p, self.base.state());
        }
        fits
    }

    /// A spike from its base to its tip.
    fn grow(&self, w: &mut Region, mut p: Pos, side: Side, height: i32, merged: bool) {
        if !self.is_base(w.get(side.opposite().from(p))) {
            return;
        }
        for left in (1..=height).rev() {
            let part = match left {
                1 if merged => Value::TipMerge,
                1 => Value::Tip,
                2 => Value::Frustum,
                _ if left == height => Value::Base,
                _ => Value::Middle,
            };
            let s = self
                .spike
                .state()
                .with(Prop::VerticalDirection, side.value());
            let wet = truth(w.get(p).has_water());
            let s = s.with(Prop::Thickness, part).with(Prop::Waterlogged, wet);
            w.set(p, s);
            p = side.from(p);
        }
    }
}

/// One spike, with a bit of its stone around.
pub struct Single {
    stone: Stone,
    taller: f32,
    spread: [f32; 3],
}

impl Single {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        Self {
            stone: Stone::new(v, facts),
            taller: float(&v["chance_of_taller_generation"], 0.2),
            spread: [
                float(&v["chance_of_directional_spread"], 0.7),
                float(&v["chance_of_spread_radius2"], 0.5),
                float(&v["chance_of_spread_radius3"], 0.5),
            ],
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let base = |d: Side| self.stone.is_base(w.get(d.from(p)));
        let side = match (base(Side::Up), base(Side::Down)) {
            (true, true) if r.boolean() => Side::Down,
            (_, true) => Side::Up,
            (true, _) => Side::Down,
            _ => return false,
        };
        let root = side.opposite().from(p);
        self.stone.put_base(w, root);
        for d in Side::AROUND {
            let mut at = root;
            for (i, chance) in self.spread.iter().enumerate() {
                if r.float() > *chance {
                    break;
                }
                let d = if i == 0 { d } else { *pick(&Side::ALL, r) };
                at = d.from(at);
                self.stone.put_base(w, at);
            }
        }
        let taller = r.float() < self.taller && air_or_water(w.get(side.from(p)));
        self.stone
            .grow(w, p, side, if taller { 2 } else { 1 }, false);
        true
    }
}

/// Many spikes on the floor and the ceiling.
pub struct Cluster {
    stone: Stone,
    range: i32,
    height: Int,
    radius: Int,
    difference: i32,
    deviation: i32,
    layer: Int,
    density: Float,
    wetness: Float,
    edge_chance: f32,
    edge: i32,
    middle: i32,
}

impl Cluster {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        Self {
            stone: Stone::new(v, facts),
            range: int(&v["floor_to_ceiling_search_range"], 1),
            height: Int::new(&v["height"]),
            radius: Int::new(&v["radius"]),
            difference: int(&v["max_stalagmite_stalactite_height_diff"], 0),
            deviation: int(&v["height_deviation"], 1),
            layer: Int::new(&v["speleothem_block_layer_thickness"]),
            density: Float::new(&v["density"]),
            wetness: Float::new(&v["wetness"]),
            edge_chance: float(&v["chance_of_speleothem_at_max_distance_from_center"], 0.0),
            edge: int(
                &v["max_distance_from_edge_affecting_chance_of_speleothem"],
                1,
            ),
            middle: int(&v["max_distance_from_center_affecting_height_bias"], 1),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        if !air_or_water(w.get(p)) {
            return false;
        }
        let height = self.height.get(r);
        let wetness = self.wetness.get(r);
        let density = self.density.get(r);
        let size = [self.radius.get(r), self.radius.get(r)];
        for x in -size[0]..=size[0] {
            for z in -size[1]..=size[1] {
                let from_edge = (size[0] - x.abs()).min(size[1] - z.abs());
                let t = (from_edge as f32 / self.edge as f32).clamp(0.0, 1.0);
                let chance = self.edge_chance + t * (1.0 - self.edge_chance);
                let column = Column {
                    far: x.abs() + z.abs(),
                    height,
                    density,
                    wetness,
                    chance: f64::from(chance),
                };
                self.column(w, r, add(p, [x, 0, z]), &column);
            }
        }
        true
    }

    fn spike_height(&self, r: &mut Dice, c: &Column, max: i32) -> i32 {
        if r.float() > c.density {
            return 0;
        }
        let t = (f64::from(c.far) / f64::from(self.middle)).clamp(0.0, 1.0);
        let most = f64::from(max) / 2.0;
        let mean = (most + t * (0.0 - most)) as f32;
        normal(r, mean, self.deviation as f32, 0.0, max as f32) as i32
    }

    fn column(&self, w: &mut Region, r: &mut Dice, p: Pos, c: &Column) {
        if !air_or_water(w.get(p)) {
            return;
        }
        let ground = |s: BlockState| !air_or_water(s);
        let ceiling = scan(w, p, self.range, 1, ground);
        let mut floor = scan(w, p, self.range, -1, ground);
        if ceiling.is_none() && floor.is_none() {
            return;
        }
        let at = |y: i32| [p[0], y, p[2]];
        if r.float() < c.wetness
            && let Some(y) = floor
            && self.holds_water(w, at(y))
        {
            w.set(at(y), block::WATER.state());
            floor = Some(y - 1);
        }
        let lava = |w: &Region, y: i32| w.get(at(y)).block() == block::LAVA;
        let mut above = 0;
        if r.double() < c.chance
            && let Some(y) = ceiling
            && !lava(w, y)
        {
            self.layer(w, at(y), self.layer.get(r), 1);
            let most = floor.map_or(c.height, |f| c.height.min(y - f));
            above = self.spike_height(r, c, most);
        }
        let mut below = 0;
        if r.double() < c.chance
            && let Some(y) = floor
            && !lava(w, y)
        {
            self.layer(w, at(y), self.layer.get(r), -1);
            below = if ceiling.is_some() {
                (above + r.within(-self.difference, self.difference)).max(0)
            } else {
                self.spike_height(r, c, c.height)
            };
        }
        let mut room = None;
        if let (Some(top), Some(bottom)) = (ceiling, floor) {
            room = Some(top - bottom - 1);
            if top - above <= bottom + below {
                let low = (top - above).max(bottom + 1);
                let high = (bottom + below).min(top - 1);
                let y = r.within(low, high + 1);
                above = top - y;
                below = y - 1 - bottom;
            }
        }
        let merged = r.boolean() && above > 0 && below > 0 && room == Some(above + below);
        if let Some(y) = ceiling {
            self.stone.grow(w, at(y - 1), Side::Down, above, merged);
        }
        if let Some(y) = floor {
            self.stone.grow(w, at(y + 1), Side::Up, below, merged);
        }
    }

    fn layer(&self, w: &mut Region, p: Pos, count: i32, step: i32) {
        for i in 0..count {
            if !self.stone.put_base(w, up(p, i * step)) {
                return;
            }
        }
    }

    fn holds_water(&self, w: &Region, p: Pos) -> bool {
        let s = w.get(p);
        if is_water(s) || s.block() == self.stone.base || s.block() == self.stone.spike {
            return false;
        }
        let tight = |p: Pos| {
            let s = w.get(p);
            w.facts.known.base_stone.has(s) || s.has_water()
        };
        !w.get(up(p, 1)).has_water()
            && Side::AROUND.iter().all(|d| tight(d.from(p)))
            && tight(up(p, -1))
    }
}

/// One column of a cluster.
struct Column {
    far: i32,
    height: i32,
    density: f32,
    wetness: f32,
    chance: f64,
}

/// Columns of dripstone as wide as a tower.
pub struct Large {
    range: i32,
    radius: Int,
    scale: Float,
    /// How wide for the height of the cave.
    ratio: f32,
    blunt: [Float; 2],
    wind: Float,
    wind_radius: i32,
    wind_blunt: f32,
    replace: Set,
}

/// One of the two halves.
struct Cone {
    root: Pos,
    up: bool,
    radius: i32,
    blunt: f64,
    scale: f64,
}

struct Wind {
    y: i32,
    speed: Option<[f64; 2]>,
    max: i32,
}

impl Wind {
    fn blow(&self, p: Pos) -> Pos {
        let Some(speed) = self.speed else { return p };
        let high = f64::from(self.y - p[1]);
        let off = speed.map(|v| ((v * high).floor() as i32).clamp(-self.max, self.max));
        add(p, [off[0], 0, off[1]])
    }
}

fn open_or_fluid(w: &Region, p: Pos) -> bool {
    let s = w.get(p);
    air_or_water(s) || s.block() == block::LAVA
}

impl Large {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        Self {
            range: int(&v["floor_to_ceiling_search_range"], 30),
            radius: Int::new(&v["column_radius"]),
            scale: Float::new(&v["height_scale"]),
            ratio: float(&v["max_column_radius_to_cave_height_ratio"], 0.0),
            blunt: [
                Float::new(&v["stalactite_bluntness"]),
                Float::new(&v["stalagmite_bluntness"]),
            ],
            wind: Float::new(&v["wind_speed"]),
            wind_radius: int(&v["min_radius_for_wind"], 0),
            wind_blunt: float(&v["min_bluntness_for_wind"], 0.0),
            replace: facts.set(&v["replaceable_blocks"]),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        if !air_or_water(w.get(p)) {
            return false;
        }
        let end = |s: BlockState| {
            matches!(s.block(), block::DRIPSTONE_BLOCK | block::LAVA) || self.replace.has(s)
        };
        let (Some(top), Some(bottom)) = (
            scan(w, p, self.range, 1, end),
            scan(w, p, self.range, -1, end),
        ) else {
            return false;
        };
        let room = top - bottom - 1;
        if room < 4 {
            return false;
        }
        let (min, max) = self.radius.range();
        let most = ((room as f32 * self.ratio) as i32).clamp(min, max);
        let radius = r.within(min, most);
        let cone = |up: bool, y: i32, r: &mut Dice| Cone {
            root: [p[0], y, p[2]],
            up,
            radius,
            blunt: f64::from(self.blunt[usize::from(up)].get(r)),
            scale: f64::from(self.scale.get(r)),
        };
        let mut cones = [cone(false, top - 1, r), cone(true, bottom + 1, r)];
        let windy =
            |c: &Cone| c.radius >= self.wind_radius && c.blunt >= f64::from(self.wind_blunt);
        let speed = cones.iter().all(windy).then(|| {
            let speed = self.wind.get(r);
            let angle = f64::from(r.float_between(0.0, std::f32::consts::PI));
            [cos(angle), sin(angle)].map(|v| f64::from(v * speed))
        });
        let wind = Wind {
            y: p[1],
            speed,
            max: 16 - radius,
        };
        let rooted = cones.each_mut().map(|c| c.take_root(w, &wind));
        for (cone, rooted) in cones.iter().zip(rooted) {
            if rooted {
                cone.place(w, r, &wind);
            }
        }
        true
    }
}

impl Cone {
    fn height_at(&self, far: f32) -> i32 {
        let far = f64::from(far).max(self.blunt);
        let radius = f64::from(self.radius);
        let t = far / radius * 0.384;
        let high = 0.75 * t.powf(4.0 / 3.0) - t.powf(2.0 / 3.0) - 1.0 / 3.0 * t.ln();
        ((self.scale * high).max(0.0) / 0.384 * radius) as i32
    }

    /// Moves back into the rock, and gets thinner until it fits.
    fn take_root(&mut self, w: &Region, wind: &Wind) -> bool {
        while self.radius > 1 {
            let mut p = self.root;
            for _ in 0..self.height_at(0.0).min(10) {
                if w.get(p).block() == block::LAVA {
                    return false;
                }
                if self.in_rock(w, wind.blow(p)) {
                    self.root = p;
                    return true;
                }
                p = up(p, if self.up { -1 } else { 1 });
            }
            self.radius /= 2;
        }
        false
    }

    fn in_rock(&self, w: &Region, p: Pos) -> bool {
        if open_or_fluid(w, p) {
            return false;
        }
        let radius = self.radius as f32;
        let mut angle = 0.0f32;
        while angle < std::f32::consts::TAU {
            let at = |v: f32| (v * radius) as i32;
            let (x, z) = (at(cos(f64::from(angle))), at(sin(f64::from(angle))));
            if open_or_fluid(w, add(p, [x, 0, z])) {
                return false;
            }
            angle += 6.0 / radius;
        }
        true
    }

    fn place(&self, w: &mut Region, r: &mut Dice, wind: &Wind) {
        for x in -self.radius..=self.radius {
            for z in -self.radius..=self.radius {
                let far = ((x * x + z * z) as f32).sqrt();
                if far > self.radius as f32 {
                    continue;
                }
                let mut height = self.height_at(far);
                if height <= 0 {
                    continue;
                }
                if f64::from(r.float()) < 0.2 {
                    height = (height as f32 * r.float_between(0.8, 1.0)) as i32;
                }
                let mut p = add(self.root, [x, 0, z]);
                let limit = if self.up {
                    w.height(Heights::SurfaceBefore, p[0], p[2])
                } else {
                    i32::MAX
                };
                let mut out = false;
                for _ in 0..height {
                    if p[1] >= limit {
                        break;
                    }
                    let at = wind.blow(p);
                    if open_or_fluid(w, at) {
                        out = true;
                        w.set(at, block::DRIPSTONE_BLOCK.state());
                    } else if out && w.facts.known.base_stone.has(w.get(at)) {
                        break;
                    }
                    p = up(p, if self.up { 1 } else { -1 });
                }
            }
        }
    }
}

/// Lichen or a sculk vein that clings to walls.
pub struct Lichen {
    block: BlockId,
    sides: Vec<Side>,
    on: Set,
    range: i32,
    spread: f32,
}

impl Lichen {
    pub fn new(v: &Json, facts: &Facts) -> Self {
        let yes = |key: &str| v[key].as_bool().unwrap_or(false);
        let mut sides = Vec::new();
        if yes("can_place_on_ceiling") {
            sides.push(Side::Up);
        }
        if yes("can_place_on_floor") {
            sides.push(Side::Down);
        }
        if yes("can_place_on_wall") {
            sides.extend(Side::AROUND);
        }
        Self {
            block: v["block"]
                .as_str()
                .and_then(|b| BlockId::by_name(short(b)))
                .unwrap_or(block::GLOW_LICHEN),
            sides,
            on: facts.set(&v["can_be_placed_on"]),
            range: int(&v["search_range"], 10),
            spread: float(&v["chance_of_spreading"], 0.5),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        if !air_or_water(w.get(p)) {
            return false;
        }
        let mut sides = self.sides.clone();
        shuffle(&mut sides, r);
        if self.put(w, r, p, &sides) {
            return true;
        }
        for d in &sides {
            let back = d.opposite();
            let others = self.sides.iter().copied().filter(|s| *s != back);
            let mut others: Vec<_> = others.collect();
            shuffle(&mut others, r);
            let p = d.from(p);
            let s = w.get(p);
            // The game looks at the same block again and again.
            if self.range > 0
                && (air_or_water(s) || s.block() == self.block)
                && self.put(w, r, p, &others)
            {
                return true;
            }
        }
        false
    }

    fn put(&self, w: &mut Region, r: &mut Dice, p: Pos, sides: &[Side]) -> bool {
        for d in sides {
            if !self.on.has(w.get(d.from(p))) {
                continue;
            }
            let Some(s) = clinging(w, self.block, p, *d) else {
                return false;
            };
            w.set(p, s);
            if r.float() < self.spread {
                let mut ways = Side::ALL;
                shuffle(&mut ways, r);
                ways.iter().any(|way| spread(w, self.block, s, p, *d, *way));
            }
            return true;
        }
        false
    }
}

fn clings_to(s: BlockState, side: Side) -> bool {
    s.is(side.prop(), Value::True)
}

/// A block that clings to one more side of its place, if it can.
fn clinging(w: &Region, b: BlockId, p: Pos, side: Side) -> Option<BlockState> {
    let there = w.get(p);
    let same = there.block() == b;
    if same && clings_to(there, side) || !w.facts.clings(w.get(side.from(p)), side.opposite()) {
        return None;
    }
    let s = if same {
        there
    } else {
        b.state()
            .with(Prop::Waterlogged, truth(water_source(there)))
    };
    Some(s.with(side.prop(), Value::True))
}

/// Whether something that clings can spread from one block to the side of another.
fn can_spread_to(w: &Region, b: BlockId, from: Pos, to: Pos, side: Side) -> bool {
    let s = w.get(to);
    let simple = s.is_air() || s.block() == b || is_water(s) && water_source(s);
    let free = if b == block::SCULK_VEIN {
        let wall = w.get(side.from(to)).block();
        let corner = side.opposite().from(from);
        !matches!(
            wall,
            block::SCULK | block::SCULK_CATALYST | block::MOVING_PISTON
        ) && !(steps_between(from, to) == 2 && w.facts.sturdy(w.get(corner), side))
            && !s.has_lava()
            && s.block() != block::FIRE
            && (s.block().replaceable() || simple)
    } else {
        simple
    };
    free && clinging(w, b, to, side).is_some()
}

/// From one side of a block in a direction: to another side of it, to the block next to
/// it, or around the corner.
fn spread(w: &mut Region, b: BlockId, s: BlockState, p: Pos, side: Side, way: Side) -> bool {
    spread_within(w, b, s, p, side, way, false)
}

fn spread_within(
    w: &mut Region,
    b: BlockId,
    s: BlockState,
    p: Pos,
    side: Side,
    way: Side,
    same_block: bool,
) -> bool {
    let other = b == block::SCULK_VEIN && s.block() != b;
    if way.axis() == side.axis() || !other && (!clings_to(s, side) || clings_to(s, way)) {
        return false;
    }
    let next = way.from(p);
    let places = [(p, way), (next, side), (side.from(next), way.opposite())];
    let places = &places[..if same_block { 1 } else { 3 }];
    let found = places
        .iter()
        .find(|(to, side)| can_spread_to(w, b, p, *to, *side));
    let Some((to, side)) = found else {
        return false;
    };
    if let Some(s) = clinging(w, b, *to, *side) {
        w.set(*to, s);
    }
    true
}

/// Sculk veins from every side in every direction.
fn spread_all(w: &mut Region, s: BlockState, p: Pos, same_block: bool) -> bool {
    let vein = block::SCULK_VEIN;
    let mut any = false;
    for side in Side::ALL {
        if s.block() != vein || clings_to(s, side) {
            for way in Side::ALL {
                any |= spread_within(w, vein, s, p, side, way, same_block);
            }
        }
    }
    any
}

/// Sculk that spreads from a place.
pub struct Sculk {
    charges: i32,
    amount: i32,
    tries: i32,
    grow_rounds: i32,
    spread_rounds: i32,
}

struct Charge {
    at: Pos,
    amount: i32,
    wait: i32,
    decay: i32,
    sides: Option<Vec<Side>>,
}

impl Sculk {
    pub fn new(v: &Json) -> Self {
        let n = |key: &str| int(&v[key], 0);
        Self {
            charges: n("charge_count"),
            amount: n("amount_per_charge"),
            tries: n("spread_attempts"),
            grow_rounds: n("growth_rounds"),
            spread_rounds: n("spread_rounds"),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let s = w.get(p);
        let open = s.is_air() || is_water(s) && water_source(s);
        if !is_sculk(s) && !(open && Side::ALL.iter().any(|d| w.facts.cube(w.get(d.from(p))))) {
            return false;
        }
        for round in 0..self.spread_rounds + self.grow_rounds {
            let charge = || Charge {
                at: p,
                amount: self.amount,
                wait: 0,
                decay: 1,
                sides: None,
            };
            let mut charges: Vec<_> = (0..self.charges.min(32)).map(|_| charge()).collect();
            for _ in 0..self.tries {
                for c in &mut charges {
                    c.update(w, r, p, round < self.spread_rounds);
                }
                charges.retain(|c| c.amount > 0);
            }
        }
        true
    }
}

fn is_sculk(s: BlockState) -> bool {
    matches!(s.block(), block::SCULK | block::SCULK_VEIN)
}

impl Charge {
    fn update(&mut self, w: &mut Region, r: &mut Dice, origin: Pos, spreads: bool) {
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        let mut s = w.get(self.at);
        let mut kind = s.block();
        if spreads && self.spread_veins(w, s) && kind != block::SCULK {
            s = w.get(self.at);
            kind = s.block();
        }
        self.amount = match kind {
            block::SCULK => self.use_on_sculk(w, r, origin),
            block::SCULK_VEIN => {
                if spreads && turn_to_sculk(w, r, self.at) {
                    self.amount - 1
                } else if r.below(5) == 0 {
                    (self.amount as f32 * 0.5).floor() as i32
                } else {
                    self.amount
                }
            }
            _ if self.decay > 0 => self.amount,
            _ => 0,
        };
        if self.amount <= 0 {
            discharge(w, s, self.at);
            return;
        }
        let next = self.next_place(w, r, origin);
        discharge(w, s, self.at);
        let Some(next) = next else {
            self.amount = 0;
            return;
        };
        self.at = next;
        let now = w.get(next);
        if is_sculk(now) {
            let sides = Side::ALL
                .into_iter()
                .filter(|d| now.block() == block::SCULK_VEIN && clings_to(now, *d));
            self.sides = Some(sides.collect());
        }
        self.decay = if matches!(kind, block::SCULK | block::SCULK_VEIN) {
            1
        } else {
            (self.decay - 1).max(0)
        };
        self.wait = 1;
    }

    fn spread_veins(&self, w: &mut Region, s: BlockState) -> bool {
        if is_sculk(s) {
            return spread_all(w, s, self.at, false);
        }
        match &self.sides {
            None => spread_all(w, s, self.at, true),
            Some(sides) if sides.is_empty() => spread_all(w, s, self.at, false),
            Some(sides) => {
                if !s.is_air() && !s.has_water() {
                    return false;
                }
                let mut vein = block::SCULK_VEIN.state();
                for d in sides {
                    if w.facts.clings(w.get(d.from(self.at)), d.opposite()) {
                        vein = vein.with(d.prop(), Value::True);
                    }
                }
                let any = Side::ALL.iter().any(|d| clings_to(vein, *d));
                if any {
                    let wet = truth(s.has_fluid());
                    w.set(self.at, vein.with(Prop::Waterlogged, wet));
                }
                any
            }
        }
    }

    fn use_on_sculk(&self, w: &mut Region, r: &mut Dice, origin: Pos) -> i32 {
        const COST: i32 = 50;
        if r.below(5) != 0 {
            return self.amount;
        }
        let near = distance_squared(self.at, origin) < 1.0;
        if near || !can_grow(w, self.at) {
            if r.below(10) != 0 {
                return self.amount;
            }
            if near {
                return self.amount - 1;
            }
            let far = distance_squared(self.at, origin).sqrt() as f32 - 1.0;
            let part = (far * far / 529.0).min(1.0);
            return self.amount - ((self.amount as f32 * part * 0.5) as i32).max(1);
        }
        if r.below(COST) < self.amount {
            let p = up(self.at, 1);
            let s = if r.below(11) == 0 {
                let s = block::SCULK_SHRIEKER.state();
                s.with(Prop::CanSummon, Value::True)
            } else {
                block::SCULK_SENSOR.state()
            };
            let wet = truth(w.get(p).has_fluid());
            w.set(p, s.with(Prop::Waterlogged, wet));
        }
        (self.amount - COST).max(0)
    }

    fn next_place(&self, w: &Region, r: &mut Dice, origin: Pos) -> Option<Pos> {
        let mut around = Vec::with_capacity(18);
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    let zeros = [x, y, z].iter().filter(|v| **v == 0).count();
                    if zeros == 1 || zeros == 2 {
                        around.push([x, y, z]);
                    }
                }
            }
        }
        shuffle(&mut around, r);
        let mut best = None;
        for off in around {
            let p = add(self.at, off);
            let (dx, dz) = (origin[0] - p[0], origin[2] - p[2]);
            let s = w.get(p);
            if dx * dx + dz * dz > 144 || !is_sculk(s) || !self.reaches(w, off) {
                continue;
            }
            best = Some(p);
            let feeds =
                |d: &Side| clings_to(s, *d) && w.facts.known.sculk_replaces.has(w.get(d.from(p)));
            if s.block() == block::SCULK_VEIN && Side::ALL.iter().any(feeds) {
                break;
            }
        }
        best
    }

    /// Whether the way to a neighbour over an edge is not blocked on both sides.
    fn reaches(&self, w: &Region, off: Pos) -> bool {
        let steps = [
            (off[0], Side::West, Side::East),
            (off[1], Side::Down, Side::Up),
            (off[2], Side::North, Side::South),
        ];
        let mut ways = steps.into_iter().filter(|s| s.0 != 0);
        let open = |(by, low, high): (i32, Side, Side)| {
            let d = if by < 0 { low } else { high };
            !w.facts.sturdy(w.get(d.from(self.at)), d.opposite())
        };
        match (ways.next(), ways.next()) {
            (Some(a), Some(b)) => open(a) || open(b),
            _ => true,
        }
    }
}

fn can_grow(w: &Region, p: Pos) -> bool {
    let above = w.get(up(p, 1));
    if !above.is_air() && !is_water(above) {
        return false;
    }
    let mut count = 0;
    for x in -4..=4 {
        for y in 0..=2 {
            for z in -4..=4 {
                let s = w.get(add(p, [x, y, z]));
                count += i32::from(w.facts.known.sculk_limits.has(s));
            }
        }
    }
    count <= 2
}

/// A vein turns one of the blocks that it clings to into sculk.
fn turn_to_sculk(w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let s = w.get(p);
    let mut sides = Side::ALL;
    shuffle(&mut sides, r);
    for side in sides {
        let at = side.from(p);
        if !clings_to(s, side) || !w.facts.known.sculk_replaces_first.has(w.get(at)) {
            continue;
        }
        let sculk = block::SCULK.state();
        w.set(at, sculk);
        spread_all(w, sculk, at, false);
        for d in Side::ALL.into_iter().filter(|d| *d != side.opposite()) {
            let p = d.from(at);
            discharge(w, w.get(p), p);
        }
        return true;
    }
    false
}

/// A vein lets go of the sculk that it has made.
fn discharge(w: &mut Region, mut s: BlockState, p: Pos) {
    if s.block() != block::SCULK_VEIN {
        return;
    }
    for d in Side::ALL {
        if clings_to(s, d) && w.get(d.from(p)).block() == block::SCULK {
            s = s.with(d.prop(), Value::False);
        }
    }
    if !Side::ALL.iter().any(|d| clings_to(s, *d)) {
        let wet = w.get(p).has_fluid();
        s = if wet {
            block::WATER.state()
        } else {
            BlockState::AIR
        };
    }
    w.set(p, s);
}
