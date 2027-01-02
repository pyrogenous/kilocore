//! Single plants, patches of them, big mushrooms, corals and hanging roots.

use super::blocks::{Facts, Pos, Set, Side, add, truth, up, water_source};
use super::choice::{Int, Source, Test, float, int, pick, shuffle};
use super::features::Features;
use super::places::Places;
use super::random::{Dice, Random};
use super::region::{Heights, MAX_Y, Region, carpet_has_sides, is_double};
use crate::data::{BlockState, Prop, Value, block};
use crate::world::MIN_Y;
use serde_json::Value as Json;

pub fn block(source: &Source, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let Some(s) = source.get(w, r, p) else {
        return false;
    };
    if !w.survives(s, p) {
        return false;
    }
    if is_double(s) {
        let above = w.get(up(p, 1));
        let same_fluid = water_source(above) == s.has_water() && above.has_fluid() == s.has_fluid();
        if !above.is_air() && !(same_fluid && above.block().replaceable()) {
            return false;
        }
        for (y, half) in [(0, Value::Lower), (1, Value::Upper)] {
            let p = up(p, y);
            let wet = truth(w.get(p).has_water());
            let s = s.with(Prop::Waterlogged, wet);
            w.set(p, s.with(Prop::Half, half));
        }
    } else if s.block() == block::PALE_MOSS_CARPET {
        carpet(w, p);
    } else {
        w.set(p, s);
    }
    true
}

/// Pale moss carpet that climbs its neighbours.
fn carpet(w: &mut Region, p: Pos) {
    let base = block::PALE_MOSS_CARPET.state();
    let s = w.carpet(base, p, true);
    w.set(p, s);
    let above = up(p, 1);
    let there = w.get(above);
    let is_carpet = there.block() == base.block();
    if is_carpet && there.is(Prop::Bottom, Value::True)
        || !is_carpet && !there.block().replaceable()
    {
        return;
    }
    let mut top = w.carpet(base.with(Prop::Bottom, Value::False), above, true);
    for d in Side::AROUND {
        if !top.is(d.prop(), Value::None) && !w.coin() {
            top = top.with(d.prop(), Value::None);
        }
    }
    if carpet_has_sides(top) && top != there {
        w.set(above, top);
        let s = w.carpet(s, p, true);
        w.set(p, s);
    }
}

/// A heap of hay or snow.
pub fn pile(w: &mut Region, r: &mut Dice, p: Pos, of: &Source) -> bool {
    if p[1] < MIN_Y + 5 {
        return false;
    }
    let wide = [r.below(2) + 2, r.below(2) + 2];
    for dz in -wide[1]..=wide[1] {
        for dy in 0..=1 {
            for dx in -wide[0]..=wide[0] {
                let far = (dx * dx + dz * dz) as f32;
                let near = far <= r.float() * 10.0 - r.float() * 6.0;
                if !near && r.float() >= 0.031 {
                    continue;
                }
                let p = add(p, [dx, dy, dz]);
                let below = w.get(up(p, -1));
                let stands = if below.block() == block::DIRT_PATH {
                    r.boolean()
                } else {
                    w.facts.sturdy(below, Side::Up)
                };
                if w.is_air(p)
                    && stands
                    && let Some(s) = of.get(w, r, p)
                {
                    w.set(p, s);
                }
            }
        }
    }
    true
}

pub fn column(
    layers: &[(Int, Source)],
    side: Side,
    allowed: &Test,
    keep_tip: bool,
    w: &mut Region,
    r: &mut Dice,
    p: Pos,
) -> bool {
    let mut heights: Vec<i32> = layers.iter().map(|l| l.0.get(r)).collect();
    let total: i32 = heights.iter().sum();
    if total == 0 {
        return false;
    }
    let room = (0..total).find(|i| !allowed.holds(w, side.far(p, i + 1)));
    if let Some(room) = room {
        let mut less = total - room;
        let cut = |h: &mut i32| {
            let n = less.min(*h);
            *h -= n;
            less -= n;
        };
        if keep_tip {
            heights.iter_mut().for_each(cut);
        } else {
            heights.iter_mut().rev().for_each(cut);
        }
    }
    let mut at = p;
    for (height, (_, source)) in heights.iter().zip(layers) {
        for _ in 0..*height {
            let s = source.always(w, r, at);
            w.set(at, s);
            at = side.from(at);
        }
    }
    true
}

pub fn bamboo(podzol: f32, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let stalk = block::BAMBOO.state();
    if !w.is_air(p) {
        return false;
    }
    if !w.survives(stalk, p) {
        return true;
    }
    let height = r.below(12) + 5;
    if r.float() < podzol {
        let radius = r.below(4) + 1;
        for x in -radius..=radius {
            for z in -radius..=radius {
                if x * x + z * z > radius * radius {
                    continue;
                }
                let (x, z) = (p[0] + x, p[2] + z);
                let ground = [x, w.height(Heights::Surface, x, z) - 1, z];
                if w.facts.known.podzol_under_bamboo.has(w.get(ground)) {
                    w.set(ground, block::PODZOL.state());
                }
            }
        }
    }
    let trunk = stalk
        .with(Prop::Age, Value::N1)
        .with(Prop::Stage, Value::N0);
    let mut at = p;
    for _ in 0..height {
        if !w.is_air(at) {
            break;
        }
        w.set(at, trunk.with(Prop::Leaves, Value::None));
        at = up(at, 1);
    }
    if at[1] - p[1] >= 3 {
        let large = trunk.with(Prop::Leaves, Value::Large);
        w.set(at, large.with(Prop::Stage, Value::N1));
        w.set(up(at, -1), large);
        w.set(up(at, -2), trunk.with(Prop::Leaves, Value::Small));
    }
    true
}

pub fn vines(w: &mut Region, p: Pos) -> bool {
    if !w.is_air(p) {
        return false;
    }
    let mut sides = Side::ALL.into_iter().filter(|d| *d != Side::Down);
    let Some(side) = sides.find(|d| w.facts.clings(w.get(d.from(p)), d.opposite())) else {
        return false;
    };
    w.set(p, block::VINE.state().with(side.prop(), Value::True));
    true
}

pub struct Mushroom {
    red: bool,
    cap: Source,
    stem: Source,
    radius: i32,
    on: Test,
}

impl Mushroom {
    pub fn new(v: &Json, red: bool, named: &Json, facts: &Facts) -> Self {
        Self {
            red,
            cap: Source::new(&v["cap_provider"], named, facts),
            stem: Source::new(&v["stem_provider"], named, facts),
            radius: int(&v["foliage_radius"], 2),
            on: Test::new(&v["can_place_on"], facts),
        }
    }

    pub fn place(&self, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let mut height = r.below(3) + 4;
        if r.below(12) == 0 {
            height *= 2;
        }
        if p[1] < MIN_Y + 1 || p[1] + height + 1 > MAX_Y || !self.on.holds(w, up(p, -1)) {
            return false;
        }
        for y in 0..=height {
            let size = match self.red {
                true if y == height => self.radius,
                true => 0,
                false if y <= 3 => 0,
                false => self.radius,
            };
            for x in -size..=size {
                for z in -size..=size {
                    let s = w.get(add(p, [x, y, z]));
                    if !s.is_air() && !w.facts.known.leaves.has(s) {
                        return false;
                    }
                }
            }
        }
        if self.red {
            self.red_cap(w, r, p, height);
        } else {
            self.brown_cap(w, r, p, height);
        }
        for y in 0..height {
            let s = self.stem.always(w, r, p);
            self.set(w, up(p, y), s);
        }
        true
    }

    fn set(&self, w: &mut Region, p: Pos, s: BlockState) {
        let there = w.get(p);
        if there.is_air() || w.facts.known.mushrooms_replace.has(there) {
            w.set(p, s);
        }
    }

    fn brown_cap(&self, w: &mut Region, r: &mut Dice, p: Pos, height: i32) {
        let size = self.radius;
        for x in -size..=size {
            for z in -size..=size {
                let (edge_x, edge_z) = (x.abs() == size, z.abs() == size);
                if edge_x && edge_z {
                    continue;
                }
                let west = x == -size || edge_z && x == 1 - size;
                let east = x == size || edge_z && x == size - 1;
                let north = z == -size || edge_x && z == 1 - size;
                let south = z == size || edge_x && z == size - 1;
                let s = sides(self.cap.always(w, r, p), [west, east, north, south]);
                self.set(w, add(p, [x, height, z]), s);
            }
        }
    }

    fn red_cap(&self, w: &mut Region, r: &mut Dice, p: Pos, height: i32) {
        for y in height - 3..=height {
            let size = if y < height {
                self.radius
            } else {
                self.radius - 1
            };
            let inner = self.radius - 2;
            for x in -size..=size {
                for z in -size..=size {
                    let edges = [x.abs() == size, z.abs() == size];
                    if y < height && edges[0] == edges[1] {
                        continue;
                    }
                    let s = self.cap.always(w, r, p);
                    let s = s.with(Prop::Up, truth(y >= height - 1));
                    let s = sides(s, [x < -inner, x > inner, z < -inner, z > inner]);
                    self.set(w, add(p, [x, y, z]), s);
                }
            }
        }
    }
}

/// The skin of a mushroom block: west, east, north and south.
fn sides(s: BlockState, skin: [bool; 4]) -> BlockState {
    let props = [Prop::West, Prop::East, Prop::North, Prop::South];
    let pairs = props.into_iter().zip(skin);
    pairs.fold(s, |s, (prop, skin)| s.with(prop, truth(skin)))
}

/// Places one block of coral.
type Coral<'a> = dyn Fn(&mut Region, &mut Dice, Pos) -> bool + 'a;

pub fn coral_tree(coral: &Coral, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let mut at = p;
    for _ in 0..r.below(3) + 1 {
        if !coral(w, r, at) {
            return true;
        }
        at = up(at, 1);
    }
    let top = at;
    let count = r.below(3) + 2;
    let mut sides = Side::AROUND;
    shuffle(&mut sides, r);
    for side in &sides[..count as usize] {
        at = side.from(top);
        let mut straight = 0;
        for i in 0..r.below(5) + 2 {
            if !coral(w, r, at) {
                break;
            }
            straight += 1;
            at = up(at, 1);
            if i == 0 || straight >= 2 && r.float() < 0.25 {
                at = side.from(at);
                straight = 0;
            }
        }
    }
    true
}

pub fn coral_claw(coral: &Coral, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    if !coral(w, r, p) {
        return false;
    }
    let front = *pick(&Side::AROUND, r);
    let count = r.below(2) + 2;
    let right = front.clockwise();
    let mut sides = [front, right, right.opposite()];
    shuffle(&mut sides, r);
    for side in &sides[..count as usize] {
        let first = r.below(2) + 1;
        let mut at = side.from(p);
        let (way, second) = if *side == front {
            (front, r.below(3) + 2)
        } else {
            at = up(at, 1);
            let way = *pick(&[*side, Side::Up], r);
            (way, r.below(3) + 3)
        };
        for _ in 0..first {
            if !coral(w, r, at) {
                break;
            }
            at = way.from(at);
        }
        at = up(way.opposite().from(at), 1);
        for _ in 0..second {
            at = front.from(at);
            if !coral(w, r, at) {
                break;
            }
            if r.float() < 0.25 {
                at = up(at, 1);
            }
        }
    }
    true
}

pub struct RootSystem {
    tree: usize,
    space: i32,
    water: i32,
    radius: i32,
    replace: Set,
    root: Source,
    tries: i32,
    max_height: i32,
    hanging_radius: i32,
    hanging_height: i32,
    hanging: Source,
    hanging_tries: i32,
    on: Test,
    level_distance: i32,
    level_difference: i32,
}

impl RootSystem {
    pub fn new(v: &Json, tree: usize, named: &Json, facts: &Facts) -> Self {
        let n = |key: &str| int(&v[key], 0);
        Self {
            tree,
            space: n("required_vertical_space_for_tree"),
            water: n("allowed_vertical_water_for_tree"),
            radius: n("root_radius"),
            replace: facts.set(&v["root_replaceable"]),
            root: Source::new(&v["root_state_provider"], named, facts),
            tries: n("root_placement_attempts"),
            max_height: n("root_column_max_height"),
            hanging_radius: n("hanging_root_radius"),
            hanging_height: n("hanging_roots_vertical_span"),
            hanging: Source::new(&v["hanging_root_state_provider"], named, facts),
            hanging_tries: n("hanging_root_placement_attempts"),
            on: Test::new(&v["allowed_tree_position"], facts),
            level_distance: n("level_test_distance"),
            level_difference: n("max_level_deviation"),
        }
    }

    pub fn place(&self, all: &Features, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        if !w.is_air(p) {
            return false;
        }
        if self.tree(all, w, r, p) {
            for _ in 0..self.hanging_tries {
                let mut off = |n: i32| r.below(n) - r.below(n);
                let x = off(self.hanging_radius);
                let y = off(self.hanging_height);
                let p = add(p, [x, y, off(self.hanging_radius)]);
                if !w.is_air(p) {
                    continue;
                }
                let s = self.hanging.always(w, r, p);
                if w.survives(s, p) && w.facts.sturdy(w.get(up(p, 1)), Side::Down) {
                    w.set(p, s);
                }
            }
        }
        true
    }

    fn tree(&self, all: &Features, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        for y in 0..self.max_height {
            let at = up(p, y + 1);
            if w.height(Heights::Surface, at[0], at[2]) < at[1] {
                return false;
            }
            if !self.on.holds(w, at) || !self.room(w, at) {
                continue;
            }
            let below = w.get(up(at, -1));
            if below.has_lava() || !w.facts.solid(below) {
                return false;
            }
            if all.place(self.tree, w, r, at) {
                for y in p[1]..p[1] + y {
                    for _ in 0..self.tries {
                        let x = r.below(self.radius) - r.below(self.radius);
                        let z = r.below(self.radius) - r.below(self.radius);
                        let at = [p[0] + x, y, p[2] + z];
                        if self.replace.has(w.get(at)) {
                            let s = self.root.always(w, r, at);
                            w.set(at, s);
                        }
                    }
                }
                return true;
            }
        }
        false
    }

    fn room(&self, w: &Region, p: Pos) -> bool {
        let free = (1..=self.space).all(|y| {
            let s = w.get(up(p, y));
            s.is_air() || y < self.water && s.has_water()
        });
        free && (self.level_distance <= 0
            || Side::AROUND.iter().all(|d| {
                let p = d.far(p, self.level_distance);
                !w.is_air(up(p, -self.level_difference)) && w.is_air(up(p, self.level_difference))
            }))
    }
}

/// Ground with plants on it, on the floor or the ceiling of a cave.
pub struct Patch {
    plants: usize,
    replace: Set,
    ground: Source,
    /// Towards the ground.
    side: Side,
    depth: Int,
    deeper: f32,
    range: i32,
    chance: f32,
    radius: Int,
    edge: f32,
    water: bool,
}

impl Patch {
    pub fn new(v: &Json, plants: usize, named: &Json, facts: &Facts) -> Self {
        Self {
            plants,
            replace: facts.set(&v["replaceable"]),
            ground: Source::new(&v["ground_state"], named, facts),
            side: match v["surface"].as_str() {
                Some("ceiling") => Side::Up,
                _ => Side::Down,
            },
            depth: Int::new(&v["depth"]),
            deeper: float(&v["extra_bottom_block_chance"], 0.0),
            range: int(&v["vertical_range"], 1),
            chance: float(&v["vegetation_chance"], 0.0),
            radius: Int::new(&v["xz_radius"]),
            edge: float(&v["extra_edge_column_chance"], 0.0),
            water: super::choice::kind(v).starts_with("waterlogged"),
        }
    }

    pub fn place(&self, all: &Features, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let size = [self.radius.get(r) + 1, self.radius.get(r) + 1];
        let mut ground = self.lay(w, r, p, size);
        if self.water {
            let sides = [Side::North, Side::East, Side::South, Side::West, Side::Down];
            let mut pool = Places::default();
            for p in ground.iter() {
                let open = |d: &Side| !w.facts.sturdy(w.get(d.from(p)), d.opposite());
                if !sides.iter().any(open) {
                    pool.add(p);
                }
            }
            for p in pool.iter() {
                w.set(p, block::WATER.state());
            }
            ground = pool;
        }
        for p in ground.iter() {
            if self.chance <= 0.0 || r.float() >= self.chance {
                continue;
            }
            if !self.water {
                all.place(self.plants, w, r, self.side.opposite().from(p));
            } else if all.place(self.plants, w, r, p) {
                let s = w.get(p);
                if s.is(Prop::Waterlogged, Value::False) {
                    w.set(p, s.with(Prop::Waterlogged, Value::True));
                }
            }
        }
        !ground.is_empty()
    }

    fn lay(&self, w: &mut Region, r: &mut Dice, p: Pos, size: [i32; 2]) -> Places {
        let (down, back) = (self.side, self.side.opposite());
        let mut ground = Places::default();
        for x in -size[0]..=size[0] {
            for z in -size[1]..=size[1] {
                let (edge_x, edge_z) = (x.abs() == size[0], z.abs() == size[1]);
                if edge_x && edge_z
                    || (edge_x || edge_z) && (self.edge == 0.0 || r.float() > self.edge)
                {
                    continue;
                }
                let mut at = add(p, [x, 0, z]);
                for _ in 0..self.range {
                    if !w.is_air(at) {
                        break;
                    }
                    at = down.from(at);
                }
                for _ in 0..self.range {
                    if w.is_air(at) {
                        break;
                    }
                    at = back.from(at);
                }
                let first = down.from(at);
                if !w.is_air(at) || !w.facts.sturdy(w.get(first), back) {
                    continue;
                }
                let depth = self.depth.get(r);
                let deeper = self.deeper > 0.0 && r.float() < self.deeper;
                let depth = depth + i32::from(deeper);
                if self.fill(w, r, first, depth) {
                    ground.add(first);
                }
            }
        }
        ground
    }

    fn fill(&self, w: &mut Region, r: &mut Dice, p: Pos, depth: i32) -> bool {
        let mut at = p;
        for i in 0..depth {
            let s = self.ground.always(w, r, at);
            let there = w.get(at);
            if s.block() == there.block() {
                continue;
            }
            if !self.replace.has(there) {
                return i != 0;
            }
            w.set(at, s);
            at = self.side.from(at);
        }
        true
    }
}
