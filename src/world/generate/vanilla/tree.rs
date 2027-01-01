//! Trees: a trunk, leaves around its ends, and what hangs on them.

use super::blocks::{Facts, Pos, Set, Side, add, number, steps_between, truth, up, water_source};
use super::carve::{cos, sin};
use super::choice::{Int, Source, float, int, kind, list, pick, shuffle};
use super::features::Features;
use super::places::Places;
use super::random::{Dice, Random};
use super::region::{Heights, MAX_Y, Region};
use crate::data::{BlockState, Prop, Value, block};
use crate::world::MIN_Y;
use serde_json::Value as Json;

pub struct Tree {
    trunk_block: Source,
    below_trunk: Source,
    leaf: Source,
    trunk: Trunk,
    /// Base height, and two random additions.
    height: [i32; 3],
    foliage: Foliage,
    radius: Int,
    offset: Int,
    roots: Option<Roots>,
    size: Size,
    decorators: Vec<Decorator>,
    ignore_vines: bool,
}

/// How much room a tree needs at each height.
struct Size {
    limit: i32,
    lower: i32,
    /// From this far below the top, and how much there.
    upper: Option<(i32, i32)>,
    middle: i32,
    /// Trees that find less room than they want may still grow if they get this much.
    least: Option<i32>,
}

impl Size {
    fn new(v: &Json) -> Self {
        let three = kind(v) == "three_layers_feature_size";
        let upper = int(&v["upper_size"], 1);
        Self {
            limit: int(&v["limit"], 1),
            lower: int(&v["lower_size"], 0),
            upper: three.then(|| (int(&v["upper_limit"], 1), upper)),
            middle: if three {
                int(&v["middle_size"], 1)
            } else {
                upper
            },
            least: v["min_clipped_height"].as_i64().map(|n| n as i32),
        }
    }

    fn at(&self, height: i32, y: i32) -> i32 {
        match self.upper {
            _ if y < self.limit => self.lower,
            Some((below, size)) if y >= height - below => size,
            _ => self.middle,
        }
    }
}

enum Trunk {
    Straight,
    Forking,
    Giant,
    MegaJungle,
    DarkOak,
    Fancy,
    Bending {
        leaves_from: i32,
        bend: Int,
    },
    Branching {
        steps: Int,
        chance: f32,
        length: Int,
        through: Set,
    },
    Cherry {
        count: Int,
        length: Int,
        start: Int,
        second_start: Int,
        end: Int,
    },
    Poplar {
        above: Int,
        branches: Int,
    },
}

enum Foliage {
    Blob(i32),
    Fancy(i32),
    Bush(i32),
    Jungle(i32),
    Spruce(Int),
    Pine(Int),
    Acacia,
    MegaPine(Int),
    DarkOak,
    Spread {
        height: Int,
        tries: i32,
    },
    Cherry {
        height: Int,
        wide_hole: f32,
        corner_hole: f32,
        hanging: f32,
        hanging_more: f32,
    },
    Poplar {
        height: Int,
        side_hole: f32,
    },
}

struct Roots {
    offset: Int,
    root: Source,
    above: Option<(Source, f32)>,
    through: Set,
    muddy_in: Set,
    muddy: Source,
    max_width: i32,
    max_length: i32,
    skew: f32,
}

pub enum Decorator {
    AlterGround(Source),
    OnLeaves {
        chance: f32,
        radius: i32,
        radius_up: i32,
        block: Source,
        empty: i32,
        sides: Vec<Side>,
    },
    OnLogs {
        chance: f32,
        block: Source,
        sides: Vec<Side>,
    },
    Beehive(f32),
    Cocoa(f32),
    CreakingHeart(f32),
    LeafVine(f32),
    TrunkVine,
    PaleMoss {
        leaves: f32,
        trunk: f32,
        ground: f32,
    },
    Ground {
        tries: i32,
        radius: i32,
        height: i32,
        block: Source,
    },
    ShelfMushroom(f32),
}

impl Decorator {
    pub fn new(v: &Json, named: &Json, facts: &Facts) -> Self {
        let chance = float(&v["probability"], 0.0);
        let source = |key: &str| Source::new(&v[key], named, facts);
        let sides = || {
            let names = list(&v["directions"]).filter_map(Json::as_str);
            names.map(Side::by_name).collect()
        };
        match kind(v) {
            "alter_ground" => Decorator::AlterGround(source("provider")),
            "attached_to_leaves" => Decorator::OnLeaves {
                chance,
                radius: int(&v["exclusion_radius_xz"], 0),
                radius_up: int(&v["exclusion_radius_y"], 0),
                block: source("block_provider"),
                empty: int(&v["required_empty_blocks"], 1),
                sides: sides(),
            },
            "attached_to_logs" => Decorator::OnLogs {
                chance,
                block: source("block_provider"),
                sides: sides(),
            },
            "beehive" => Decorator::Beehive(chance),
            "cocoa" => Decorator::Cocoa(chance),
            "creaking_heart" => Decorator::CreakingHeart(chance),
            "leave_vine" => Decorator::LeafVine(chance),
            "trunk_vine" => Decorator::TrunkVine,
            "pale_moss" => Decorator::PaleMoss {
                leaves: float(&v["leaves_probability"], 0.0),
                trunk: float(&v["trunk_probability"], 0.0),
                ground: float(&v["ground_probability"], 0.0),
            },
            "place_on_ground" => Decorator::Ground {
                tries: int(&v["tries"], 128),
                radius: int(&v["radius"], 2),
                height: int(&v["height"], 1),
                block: source("block_state_provider"),
            },
            "shelf_mushroom" => Decorator::ShelfMushroom(chance),
            other => panic!("unknown tree decorator {other}"),
        }
    }
}

/// Where leaves go: around a place, maybe wider, around one or four blocks of trunk.
#[derive(Clone, Copy)]
struct Crown {
    at: Pos,
    wider: i32,
    thick: bool,
}

fn crown(at: Pos) -> Crown {
    Crown {
        at,
        wider: 0,
        thick: false,
    }
}

/// What a tree has placed so far.
#[derive(Default)]
struct Placed {
    roots: Places,
    logs: Places,
    leaves: Places,
    decorations: Places,
}

/// A tree that is being placed.
struct Growing<'a, 'w> {
    tree: &'a Tree,
    w: &'a mut Region<'w>,
    r: &'a mut Dice,
    placed: Placed,
}

pub fn free_for_tree(w: &Region, p: Pos) -> bool {
    let s = w.get(p);
    s.is_air() || w.facts.known.trees_replace.has(s)
}

fn around(r: &mut impl Random) -> Side {
    *pick(&Side::AROUND, r)
}

impl Tree {
    pub fn new(v: &Json, named: &Json, facts: &Facts) -> Self {
        let source = |key: &str| Source::new(&v[key], named, facts);
        let (t, f, r) = (&v["trunk_placer"], &v["foliage_placer"], &v["root_placer"]);
        let trunk = match kind(t) {
            "straight_trunk_placer" => Trunk::Straight,
            "forking_trunk_placer" => Trunk::Forking,
            "giant_trunk_placer" => Trunk::Giant,
            "mega_jungle_trunk_placer" => Trunk::MegaJungle,
            "dark_oak_trunk_placer" => Trunk::DarkOak,
            "fancy_trunk_placer" => Trunk::Fancy,
            "bending_trunk_placer" => Trunk::Bending {
                leaves_from: int(&t["min_height_for_leaves"], 1),
                bend: Int::new(&t["bend_length"]),
            },
            "upwards_branching_trunk_placer" => Trunk::Branching {
                steps: Int::new(&t["extra_branch_steps"]),
                chance: float(&t["place_branch_per_log_probability"], 0.0),
                length: Int::new(&t["extra_branch_length"]),
                through: facts.set(&t["can_grow_through"]),
            },
            "cherry_trunk_placer" => {
                let start = Int::new(&t["branch_start_offset_from_top"]);
                let (min, max) = start.range();
                Trunk::Cherry {
                    count: Int::new(&t["branch_count"]),
                    length: Int::new(&t["branch_horizontal_length"]),
                    start,
                    second_start: Int::Uniform(min, max - 1),
                    end: Int::new(&t["branch_end_offset_from_top"]),
                }
            }
            "poplar_trunk_placer" => Trunk::Poplar {
                above: Int::new(&t["trunk_height_above_branches"]),
                branches: Int::new(&t["branch_amount"]),
            },
            other => panic!("unknown trunk {other}"),
        };
        let height = || Int::new(&f["height"]);
        let fixed = int(&f["height"], 0);
        let foliage = match kind(f) {
            "blob_foliage_placer" => Foliage::Blob(fixed),
            "fancy_foliage_placer" => Foliage::Fancy(fixed),
            "bush_foliage_placer" => Foliage::Bush(fixed),
            "jungle_foliage_placer" => Foliage::Jungle(fixed),
            "spruce_foliage_placer" => Foliage::Spruce(Int::new(&f["trunk_height"])),
            "pine_foliage_placer" => Foliage::Pine(height()),
            "acacia_foliage_placer" => Foliage::Acacia,
            "mega_pine_foliage_placer" => Foliage::MegaPine(Int::new(&f["crown_height"])),
            "dark_oak_foliage_placer" => Foliage::DarkOak,
            "random_spread_foliage_placer" => Foliage::Spread {
                height: Int::new(&f["foliage_height"]),
                tries: int(&f["leaf_placement_attempts"], 0),
            },
            "cherry_foliage_placer" => Foliage::Cherry {
                height: height(),
                wide_hole: float(&f["wide_bottom_layer_hole_chance"], 0.0),
                corner_hole: float(&f["corner_hole_chance"], 0.0),
                hanging: float(&f["hanging_leaves_chance"], 0.0),
                hanging_more: float(&f["hanging_leaves_extension_chance"], 0.0),
            },
            "poplar_foliage_placer" => Foliage::Poplar {
                height: height(),
                side_hole: float(&f["side_hole_chance"], 0.0),
            },
            other => panic!("unknown foliage {other}"),
        };
        let m = &r["mangrove_root_placement"];
        let roots = (!r.is_null()).then(|| Roots {
            offset: Int::new(&r["trunk_offset_y"]),
            root: Source::new(&r["root_provider"], named, facts),
            above: r["above_root_placement"].as_object().map(|a| {
                let source = Source::new(&a["above_root_provider"], named, facts);
                (source, float(&a["above_root_placement_chance"], 0.0))
            }),
            through: facts.set(&m["can_grow_through"]),
            muddy_in: facts.set(&m["muddy_roots_in"]),
            muddy: Source::new(&m["muddy_roots_provider"], named, facts),
            max_width: int(&m["max_root_width"], 1),
            max_length: int(&m["max_root_length"], 1),
            skew: float(&m["random_skew_chance"], 0.0),
        });
        Self {
            trunk_block: source("trunk_provider"),
            below_trunk: source("below_trunk_provider"),
            leaf: source("foliage_provider"),
            trunk,
            height: ["base_height", "height_rand_a", "height_rand_b"].map(|k| int(&t[k], 0)),
            foliage,
            radius: Int::new(&f["radius"]),
            offset: Int::new(&f["offset"]),
            roots,
            size: Size::new(&v["minimum_size"]),
            decorators: list(&v["decorators"])
                .map(|d| Decorator::new(d, named, facts))
                .collect(),
            ignore_vines: v["ignore_vines"].as_bool().unwrap_or(false),
        }
    }

    pub fn place(&self, all: &Features, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let mut g = Growing {
            tree: self,
            w,
            r,
            placed: Placed::default(),
        };
        if !g.grow(p) || g.placed.logs.is_empty() && g.placed.leaves.is_empty() {
            return false;
        }
        let Growing {
            w, r, mut placed, ..
        } = g;
        if !self.decorators.is_empty() {
            let mut d = Decorating::new(all, w, r, &placed.roots, &placed.logs, &placed.leaves);
            for decorator in &self.decorators {
                d.run(decorator);
            }
            placed.decorations = d.placed;
        }
        settle(w, &placed);
        true
    }
}

/// Tells leaves how far the trunk is, and the neighbours that they have new ones.
fn settle(w: &mut Region, placed: &Placed) {
    let all = [
        &placed.roots,
        &placed.logs,
        &placed.leaves,
        &placed.decorations,
    ];
    let (mut min, mut max) = ([i32::MAX; 3], [i32::MIN; 3]);
    for p in all.iter().flat_map(|s| s.iter()) {
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    let size: [usize; 3] = std::array::from_fn(|i| (max[i] - min[i] + 1) as usize);
    let index = |p: Pos| {
        let inside = (0..3).all(|i| (min[i]..=max[i]).contains(&p[i]));
        let at = |i: usize| (p[i] - min[i]) as usize;
        inside.then(|| (at(0) * size[1] + at(1)) * size[2] + at(2))
    };
    let mut filled = vec![false; size.iter().product()];
    for p in placed.decorations.iter().chain(placed.roots.iter()) {
        if let Some(i) = index(p) {
            filled[i] = true;
        }
    }
    // Places can be reached more than once, and the last time counts, so here too the
    // order has to be the game's.
    let mut waiting: [Places; 7] = Default::default();
    placed.logs.iter().for_each(|p| waiting[0].add(p));
    let mut near = 0;
    while near < 7 {
        let Some(p) = waiting[near].pop() else {
            near += 1;
            continue;
        };
        let Some(i) = index(p) else { continue };
        if near > 0 {
            let s = w.get(p).with(Prop::Distance, number(near as i32));
            w.set(p, s);
        }
        filled[i] = true;
        for d in Side::ALL {
            let next = d.from(p);
            let Some(i) = index(next) else { continue };
            if filled[i] {
                continue;
            }
            let s = w.get(next);
            let known = if w.facts.known.logs.has(s) {
                Some(0)
            } else {
                (1..=7).find(|n| s.is(Prop::Distance, number(*n)))
            };
            let Some(known) = known else { continue };
            let distance = (known as usize).min(near + 1);
            if distance < 7 {
                waiting[distance].add(next);
                near = near.min(distance);
            }
        }
    }
    touch_neighbours(w, min, size, &filled);
}

/// Lets blocks on both sides of the surface of a shape adapt to each other.
pub fn touch_neighbours(w: &mut Region, min: Pos, size: [usize; 3], filled: &[bool]) {
    let is_filled = |x: i32, y: i32, z: i32| {
        let at = [x, y, z];
        (0..3).all(|i| at[i] >= 0 && at[i] < size[i] as i32)
            && filled[(x as usize * size[1] + y as usize) * size[2] + z as usize]
    };
    let mut pair = |p: Pos, side: Side| {
        let (inside, outside) = (add(min, p), side.from(add(min, p)));
        let (a, b) = (w.get(inside), w.get(outside));
        let new = w.adapt(a, inside, side, b);
        if new != a {
            w.set(inside, new);
        }
        let changed = w.adapt(b, outside, side.opposite(), new);
        if changed != b {
            w.set(outside, changed);
        }
    };
    // Along each axis in turn, from one end to the other.
    let axes = [
        ([0, 1, 2], Side::North, Side::South),
        ([2, 0, 1], Side::Down, Side::Up),
        ([1, 2, 0], Side::West, Side::East),
    ];
    for ([a, b, c], low, high) in axes {
        for u in 0..size[a] as i32 {
            for v in 0..size[b] as i32 {
                let mut before = false;
                for t in 0..=size[c] as i32 {
                    let mut p = [0; 3];
                    (p[a], p[b], p[c]) = (u, v, t);
                    let now = is_filled(p[0], p[1], p[2]);
                    if !before && now {
                        pair(p, low);
                    }
                    if before && !now {
                        p[c] -= 1;
                        pair(p, high);
                    }
                    before = now;
                }
            }
        }
    }
}

impl Growing<'_, '_> {
    fn grow(&mut self, p: Pos) -> bool {
        let t = self.tree;
        let height = t.height[0] + self.r.below(t.height[1] + 1) + self.r.below(t.height[2] + 1);
        let leaves_height = self.leaves_height(height);
        let radius = t.radius.get(self.r)
            + match t.foliage {
                Foliage::Pine(_) => self.r.below((height - leaves_height + 1).max(1)),
                _ => 0,
            };
        let base = match &t.roots {
            Some(roots) => up(p, roots.offset.get(self.r)),
            None => p,
        };
        if p[1].min(base[1]) < MIN_Y + 1 || p[1].max(base[1]) + height + 1 > MAX_Y + 1 {
            return false;
        }
        let room = self.room(height, base);
        if room < height && t.size.least.is_none_or(|least| room < least) {
            return false;
        }
        if let Some(roots) = &t.roots
            && !self.roots(roots, p, base)
        {
            return false;
        }
        for crown in self.trunk(room, base) {
            let offset = t.offset.get(self.r);
            self.leaves(room, crown, leaves_height, radius, offset);
        }
        true
    }

    /// Blocks that the trunk may take.
    fn allowed(&self, p: Pos) -> bool {
        free_for_tree(self.w, p)
            || match &self.tree.trunk {
                Trunk::Branching { through, .. } => through.has(self.w.get(p)),
                _ => false,
            }
    }

    fn free(&self, p: Pos) -> bool {
        self.allowed(p) || self.w.facts.known.logs.has(self.w.get(p))
    }

    /// How high the tree can become here.
    fn room(&self, height: i32, p: Pos) -> i32 {
        for y in 0..=height + 1 {
            let size = self.tree.size.at(height, y);
            for x in -size..=size {
                for z in -size..=size {
                    let at = add(p, [x, y, z]);
                    let vine = || self.w.get(at).block() == block::VINE;
                    if !self.free(at) || !self.tree.ignore_vines && vine() {
                        return y - 2;
                    }
                }
            }
        }
        height
    }

    fn soil(&mut self, p: Pos) {
        if let Some(s) = self.tree.below_trunk.get(self.w, self.r, p) {
            self.placed.logs.add(p);
            self.w.set(p, s);
        }
    }

    fn log(&mut self, p: Pos) -> bool {
        self.log_along(p, None)
    }

    fn log_along(&mut self, p: Pos, axis: Option<Value>) -> bool {
        if !self.allowed(p) {
            return false;
        }
        let s = self.tree.trunk_block.always(self.w, self.r, p);
        self.placed.logs.add(p);
        self.w.set(p, axis.map_or(s, |a| s.with(Prop::Axis, a)));
        true
    }

    /// Soil under a trunk of two by two blocks.
    fn wide_soil(&mut self, p: Pos) {
        for at in [[0, -1, 0], [1, -1, 0], [0, -1, 1], [1, -1, 1]] {
            self.soil(add(p, at));
        }
    }

    fn trunk(&mut self, height: i32, p: Pos) -> Vec<Crown> {
        let tree = self.tree;
        let mut crowns = Vec::new();
        match &tree.trunk {
            Trunk::Straight => {
                self.soil(up(p, -1));
                for y in 0..height {
                    self.log(up(p, y));
                }
                crowns.push(crown(up(p, height)));
            }
            Trunk::Forking => {
                self.soil(up(p, -1));
                let lean = around(self.r);
                let from = height - self.r.below(4) - 1;
                let mut more = 3 - self.r.below(3);
                let [mut x, _, mut z] = p;
                let mut top = None;
                for y in 0..height {
                    if y >= from && more > 0 {
                        x += lean.step()[0];
                        z += lean.step()[2];
                        more -= 1;
                    }
                    if self.log([x, p[1] + y, z]) {
                        top = Some(p[1] + y + 1);
                    }
                }
                if let Some(y) = top {
                    crowns.push(Crown {
                        wider: 1,
                        ..crown([x, y, z])
                    });
                }
                [x, _, z] = p;
                let other = around(self.r);
                if other != lean {
                    let first = from - self.r.below(2) - 1;
                    let mut more = 1 + self.r.below(3);
                    let mut top = None;
                    for y in first..height {
                        if more <= 0 {
                            break;
                        }
                        if y >= 1 {
                            x += other.step()[0];
                            z += other.step()[2];
                            if self.log([x, p[1] + y, z]) {
                                top = Some(p[1] + y + 1);
                            }
                        }
                        more -= 1;
                    }
                    if let Some(y) = top {
                        crowns.push(crown([x, y, z]));
                    }
                }
            }
            Trunk::Giant => crowns.push(self.giant(height, p)),
            Trunk::MegaJungle => {
                crowns.push(self.giant(height, p));
                let mut y = height - 2 - self.r.below(4);
                while y > height / 2 {
                    let angle = self.r.float() * std::f32::consts::TAU;
                    let mut at = [0; 2];
                    for i in 0..5 {
                        at = [cos(f64::from(angle)), sin(f64::from(angle))]
                            .map(|v| (1.5 + v * i as f32) as i32);
                        self.log(add(p, [at[0], y - 3 + i / 2, at[1]]));
                    }
                    crowns.push(Crown {
                        wider: -2,
                        ..crown(add(p, [at[0], y, at[1]]))
                    });
                    y -= 2 + self.r.below(4);
                }
            }
            Trunk::DarkOak => self.dark_oak(height, p, &mut crowns),
            Trunk::Fancy => self.fancy(height, p, &mut crowns),
            Trunk::Bending { leaves_from, bend } => {
                let lean = around(self.r);
                let top = height - 1;
                let mut at = p;
                self.soil(up(p, -1));
                for y in 0..=top {
                    if y + 1 >= top + self.r.below(2) {
                        at = lean.from(at);
                    }
                    self.log_if_free(at);
                    if y >= *leaves_from {
                        crowns.push(crown(at));
                    }
                    at = up(at, 1);
                }
                for _ in 0..=bend.get(self.r) {
                    self.log_if_free(at);
                    crowns.push(crown(at));
                    at = lean.from(at);
                }
            }
            Trunk::Branching {
                steps,
                chance,
                length,
                ..
            } => {
                for y in 0..height {
                    let at = up(p, y);
                    if self.log(at) && y < height - 1 && self.r.float() < *chance {
                        let side = around(self.r);
                        let long = length.get(self.r);
                        let from = (long - length.get(self.r) - 1).max(0);
                        let steps = steps.get(self.r);
                        self.branch(height, at, side, from, steps, &mut crowns);
                    }
                    if y == height - 1 {
                        crowns.push(crown(up(at, 1)));
                    }
                }
            }
            Trunk::Cherry {
                count,
                length,
                start,
                second_start,
                end,
            } => {
                self.soil(up(p, -1));
                let first = (height - 1 + start.get(self.r)).max(0);
                let mut second = (height - 1 + second_start.get(self.r)).max(0);
                if second >= first {
                    second += 1;
                }
                let count = count.get(self.r);
                let tall = match count {
                    3 => height,
                    2 => first.max(second) + 1,
                    _ => first + 1,
                };
                for y in 0..tall {
                    self.log(up(p, y));
                }
                if count == 3 {
                    crowns.push(crown(up(p, tall)));
                }
                let side = around(self.r);
                let goes_on = first < tall - 1;
                crowns.push(self.cherry_branch(height, p, (length, end), side, first, goes_on));
                if count >= 2 {
                    let goes_on = second < tall - 1;
                    let side = side.opposite();
                    crowns.push(self.cherry_branch(
                        height,
                        p,
                        (length, end),
                        side,
                        second,
                        goes_on,
                    ));
                }
            }
            Trunk::Poplar { above, branches } => {
                self.soil(up(p, -1));
                let crown_at = height - above.get(self.r);
                for y in 0..height {
                    self.log(up(p, y));
                    let mut sides = Side::ALL;
                    shuffle(&mut sides, self.r);
                    if crown_at - 1 == y {
                        let count = branches.get(self.r) as usize;
                        let sides = sides.into_iter().filter(|s| !s.vertical());
                        for side in sides.take(count) {
                            self.log_along(side.from(up(p, y)), Some(side.axis()));
                        }
                    }
                }
                crowns.push(crown(up(p, crown_at)));
            }
        }
        crowns
    }

    fn log_if_free(&mut self, p: Pos) {
        if free_for_tree(self.w, p) {
            self.log(p);
        }
    }

    fn giant(&mut self, height: i32, p: Pos) -> Crown {
        self.wide_soil(p);
        for y in 0..height {
            let corners = [[0, y, 0], [1, y, 0], [1, y, 1], [0, y, 1]];
            let count = if y < height - 1 { 4 } else { 1 };
            for at in &corners[..count] {
                let at = add(p, *at);
                if self.free(at) {
                    self.log(at);
                }
            }
        }
        Crown {
            thick: true,
            ..crown(up(p, height))
        }
    }

    fn dark_oak(&mut self, height: i32, p: Pos, crowns: &mut Vec<Crown>) {
        self.wide_soil(p);
        let lean = around(self.r);
        let from = height - self.r.below(4);
        let mut more = 2 - self.r.below(3);
        let mut at = p;
        let top = p[1] + height - 1;
        for y in 0..height {
            if y >= from && more > 0 {
                at = lean.from(at);
                more -= 1;
            }
            at[1] = p[1] + y;
            let s = self.w.get(at);
            if s.is_air() || self.w.facts.known.leaves.has(s) {
                for corner in [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]] {
                    self.log(add(at, corner));
                }
            }
        }
        crowns.push(Crown {
            thick: true,
            ..crown([at[0], top, at[2]])
        });
        for x in -1..=2 {
            for z in -1..=2 {
                let trunk = (0..=1).contains(&x) && (0..=1).contains(&z);
                if trunk || self.r.below(3) > 0 {
                    continue;
                }
                let long = self.r.below(3) + 2;
                for i in 0..long {
                    self.log([p[0] + x, top - i - 1, p[2] + z]);
                }
                crowns.push(crown([p[0] + x, top, p[2] + z]));
            }
        }
    }

    fn fancy(&mut self, height: i32, p: Pos, crowns: &mut Vec<Crown>) {
        let height = height + 2;
        let trunk = (f64::from(height) * 0.618).floor() as i32;
        self.soil(up(p, -1));
        let per_layer = 1.min((1.382 + (f64::from(height) / 13.0).powi(2)).floor() as i32);
        let trunk_top = p[1] + trunk;
        // Ends of branches, and how high they leave the trunk.
        let mut ends = vec![(up(p, height - 5), trunk_top)];
        for y in (0..=height - 5).rev() {
            let Some(width) = fancy_width(height, y) else {
                continue;
            };
            for _ in 0..per_layer {
                let far = f64::from(width) * (f64::from(self.r.float()) + 0.328);
                let angle = f64::from(self.r.float() * 2.0) * std::f64::consts::PI;
                let at = |v: f64| (far * v + 0.5).floor() as i32;
                let end = add(p, [at(angle.sin()), y - 1, at(angle.cos())]);
                if !self.limb(end, up(end, 5), false) {
                    continue;
                }
                let (dx, dz) = (p[0] - end[0], p[2] - end[2]);
                let low = f64::from(end[1]) - f64::from(dx * dx + dz * dz).sqrt() * 0.381;
                let from = if low > f64::from(trunk_top) {
                    trunk_top
                } else {
                    low as i32
                };
                if self.limb([p[0], from, p[2]], end, false) {
                    ends.push((end, from));
                }
            }
        }
        self.limb(p, up(p, trunk), true);
        let high_enough = |from: i32| f64::from(from - p[1]) >= f64::from(height) * 0.2;
        for (end, from) in &ends {
            let start = [p[0], *from, p[2]];
            if start != *end && high_enough(*from) {
                self.limb(start, *end, true);
            }
        }
        let ends = ends.into_iter().filter(|e| high_enough(e.1));
        crowns.extend(ends.map(|e| crown(e.0)));
    }

    /// A straight line of logs; or only whether there is room for it.
    fn limb(&mut self, from: Pos, to: Pos, place: bool) -> bool {
        if !place && from == to {
            return true;
        }
        let way: Pos = std::array::from_fn(|i| to[i] - from[i]);
        let steps = way.iter().map(|v| v.abs()).max().unwrap_or(0);
        let step = way.map(|v| v as f32 / steps as f32);
        for i in 0..=steps {
            let at: Pos =
                std::array::from_fn(|a| from[a] + (0.5 + i as f32 * step[a]).floor() as i32);
            if place {
                let (dx, dz) = ((at[0] - from[0]).abs(), (at[2] - from[2]).abs());
                let axis = match dx.max(dz) {
                    0 => Value::Y,
                    far if far == dx => Value::X,
                    _ => Value::Z,
                };
                self.log_along(at, Some(axis));
            } else if !self.free(at) {
                return false;
            }
        }
        true
    }

    fn branch(
        &mut self,
        height: i32,
        start: Pos,
        side: Side,
        from: i32,
        mut steps: i32,
        crowns: &mut Vec<Crown>,
    ) {
        let mut top = start[1] + from;
        let mut at = start;
        let mut y = from;
        while y < height && steps > 0 {
            if y >= 1 {
                at = side.from(at);
                at[1] = start[1] + y;
                top = at[1];
                if self.log(at) {
                    top += 1;
                }
                crowns.push(crown(at));
            }
            y += 1;
            steps -= 1;
        }
        if top - start[1] > 1 {
            let end = [at[0], top, at[2]];
            crowns.push(crown(end));
            crowns.push(crown(up(end, -2)));
        }
    }

    fn cherry_branch(
        &mut self,
        height: i32,
        p: Pos,
        (length, end): (&Int, &Int),
        side: Side,
        from: i32,
        goes_on: bool,
    ) -> Crown {
        let mut at = up(p, from);
        let end_y = height - 1 + end.get(self.r);
        let away = goes_on || end_y < from;
        let far = length.get(self.r) + i32::from(away);
        let end = up(side.far(p, far), end_y);
        for _ in 0..if away { 2 } else { 1 } {
            at = side.from(at);
            self.log_along(at, Some(side.axis()));
        }
        let climb = if end[1] > at[1] { Side::Up } else { Side::Down };
        loop {
            let left = steps_between(at, end);
            if left == 0 {
                return crown(up(end, 1));
            }
            let chance = (end[1] - at[1]).abs() as f32 / left as f32;
            let vertical = self.r.float() < chance;
            at = if vertical { climb } else { side }.from(at);
            self.log_along(at, (!vertical).then(|| side.axis()));
        }
    }

    fn roots(&mut self, roots: &Roots, p: Pos, base: Pos) -> bool {
        let mut at = p;
        while at[1] < base[1] {
            if !self.root_fits(roots, at) {
                return false;
            }
            at = up(at, 1);
        }
        let mut all = vec![up(base, -1)];
        for side in Side::AROUND {
            let start = side.from(base);
            let mut some = Vec::new();
            if !self.root(roots, start, side, base, &mut some, 0) {
                return false;
            }
            all.append(&mut some);
            all.push(start);
        }
        for p in all {
            if roots.muddy_in.has(self.w.get(p)) {
                let s = roots.muddy.always(self.w, self.r, p);
                self.set_root(p, s);
                continue;
            }
            if !self.root_fits(roots, p) {
                continue;
            }
            let s = roots.root.always(self.w, self.r, p);
            self.set_root(p, s);
            if let Some((above, chance)) = &roots.above {
                let p = up(p, 1);
                if self.r.float() < *chance && self.w.is_air(p) {
                    let s = above.always(self.w, self.r, p);
                    self.set_root(p, s);
                }
            }
        }
        true
    }

    fn set_root(&mut self, p: Pos, s: BlockState) {
        let wet = self.w.get(p).has_water();
        self.placed.roots.add(p);
        self.w.set(p, s.with(Prop::Waterlogged, truth(wet)));
    }

    fn root_fits(&self, roots: &Roots, p: Pos) -> bool {
        free_for_tree(self.w, p) || roots.through.has(self.w.get(p))
    }

    fn root(
        &mut self,
        roots: &Roots,
        p: Pos,
        side: Side,
        base: Pos,
        found: &mut Vec<Pos>,
        depth: i32,
    ) -> bool {
        if depth == roots.max_length || found.len() as i32 > roots.max_length {
            return false;
        }
        let (down, out) = (up(p, -1), side.from(p));
        let far = steps_between(p, base);
        let next = if far > roots.max_width - 3 && far <= roots.max_width {
            if self.r.float() < roots.skew {
                vec![down, up(out, -1)]
            } else {
                vec![down]
            }
        } else if far > roots.max_width || self.r.float() < roots.skew {
            vec![down]
        } else if self.r.boolean() {
            vec![out]
        } else {
            vec![down]
        };
        for p in next {
            if self.root_fits(roots, p) {
                found.push(p);
                if !self.root(roots, p, side, base, found, depth + 1) {
                    return false;
                }
            }
        }
        true
    }

    fn leaves_height(&mut self, height: i32) -> i32 {
        match &self.tree.foliage {
            Foliage::Blob(h) | Foliage::Fancy(h) | Foliage::Bush(h) | Foliage::Jungle(h) => *h,
            Foliage::Spruce(trunk) => (height - trunk.get(self.r)).max(4),
            Foliage::Acacia => 0,
            Foliage::DarkOak => 4,
            Foliage::Pine(h)
            | Foliage::MegaPine(h)
            | Foliage::Spread { height: h, .. }
            | Foliage::Cherry { height: h, .. }
            | Foliage::Poplar { height: h, .. } => h.get(self.r),
        }
    }

    fn leaves(&mut self, _height: i32, c: Crown, tall: i32, radius: i32, offset: i32) {
        let Crown { at, wider, thick } = c;
        let wide = radius + wider;
        let tree = self.tree;
        match &tree.foliage {
            Foliage::Blob(_) => {
                for y in (offset - tall..=offset).rev() {
                    self.layer(at, (wide - 1 - y / 2).max(0), y, thick);
                }
            }
            Foliage::Fancy(_) => {
                for y in (offset - tall..=offset).rev() {
                    let edge = y == offset || y == offset - tall;
                    self.layer(at, radius + i32::from(!edge), y, thick);
                }
            }
            Foliage::Bush(_) => {
                for y in (offset - tall..=offset).rev() {
                    self.layer(at, wide - 1 - y, y, thick);
                }
            }
            Foliage::Jungle(_) => {
                let tall = if thick { tall } else { 1 + self.r.below(2) };
                for y in (offset - tall..=offset).rev() {
                    self.layer(at, wide + 1 - y, y, thick);
                }
            }
            Foliage::Spruce(_) => {
                let mut size = self.r.below(2);
                let (mut limit, mut reset) = (1, 0);
                for y in (-tall..=offset).rev() {
                    self.layer(at, size, y, thick);
                    if size >= limit {
                        size = reset;
                        reset = 1;
                        limit = (limit + 1).min(wide);
                    } else {
                        size += 1;
                    }
                }
            }
            Foliage::Pine(_) => {
                let mut size = 0;
                for y in (offset - tall..=offset).rev() {
                    self.layer(at, size, y, thick);
                    if size >= 1 && y == offset - tall + 1 {
                        size -= 1;
                    } else if size < wide {
                        size += 1;
                    }
                }
            }
            Foliage::Acacia => {
                let at = up(at, offset);
                self.layer(at, wide, -1 - tall, thick);
                self.layer(at, radius - 1, -tall, thick);
                self.layer(at, wide - 1, 0, thick);
            }
            Foliage::MegaPine(_) => {
                let mut last = 0;
                for y in at[1] - tall + offset..=at[1] + offset {
                    let down = at[1] - y;
                    let size = wide + (down as f32 / tall as f32 * 3.5).floor() as i32;
                    let more = down > 0 && size == last && y & 1 == 0;
                    self.layer([at[0], y, at[2]], size + i32::from(more), 0, thick);
                    last = size;
                }
            }
            Foliage::DarkOak => {
                let at = up(at, offset);
                if thick {
                    self.layer(at, radius + 2, -1, thick);
                    self.layer(at, radius + 3, 0, thick);
                    self.layer(at, radius + 2, 1, thick);
                    if self.r.boolean() {
                        self.layer(at, radius, 2, thick);
                    }
                } else {
                    self.layer(at, radius + 2, -1, thick);
                    self.layer(at, radius + 1, 0, thick);
                }
            }
            Foliage::Spread { tries, .. } => {
                for _ in 0..*tries {
                    let x = self.r.below(radius) - self.r.below(radius);
                    let y = self.r.below(tall) - self.r.below(tall);
                    let z = self.r.below(radius) - self.r.below(radius);
                    self.leaf(add(at, [x, y, z]));
                }
            }
            Foliage::Cherry {
                hanging,
                hanging_more,
                ..
            } => {
                let at = up(at, offset);
                let wide = wide - 1;
                self.layer(at, wide - 2, tall - 3, thick);
                self.layer(at, wide - 1, tall - 4, thick);
                for y in (0..=tall - 5).rev() {
                    self.layer(at, wide, y, thick);
                }
                self.hanging(at, wide, -1, thick, [*hanging, *hanging_more]);
                self.hanging(at, wide - 1, -2, thick, [*hanging, *hanging_more]);
            }
            Foliage::Poplar { side_hole, .. } => {
                let at = up(at, offset);
                let wide = wide - 1;
                let mirrored = self.r.boolean();
                let shape = |size: i32, y: i32| Rhombus {
                    size,
                    partial: tall - 1 == y || tall - 2 == y,
                    mirrored,
                };
                let mut rows = vec![
                    (wide - 2, tall - 1),
                    (wide - 1, tall - 2),
                    (wide - 1, tall - 3),
                ];
                rows.extend((1..=tall - 4).rev().map(|y| (wide, y)));
                let last = [(wide - 1, 0), ((wide - 2).clamp(1, 2), -1)];
                for (size, y) in rows {
                    self.rhombus(at, shape(size, y), y, *side_hole);
                }
                self.branches_in_leaves(at, shape(wide, tall - 4), tall - 4);
                for (size, y) in last {
                    self.rhombus(at, shape(size, y), y, *side_hole);
                }
            }
        }
    }

    fn leaf(&mut self, p: Pos) -> bool {
        let there = self.w.get(p);
        if there.is(Prop::Persistent, Value::True) || !free_for_tree(self.w, p) {
            return false;
        }
        let s = self.tree.leaf.always(self.w, self.r, p);
        self.placed.leaves.add(p);
        let wet = truth(water_source(there));
        self.w.set(p, s.with(Prop::Waterlogged, wet));
        true
    }

    fn layer(&mut self, p: Pos, size: i32, y: i32, thick: bool) {
        for x in -size..=size + i32::from(thick) {
            for z in -size..=size + i32::from(thick) {
                if !self.skip([x, y, z], size, thick) {
                    self.leaf(add(p, [x, y, z]));
                }
            }
        }
    }

    /// Whether a place in a layer stays empty.
    fn skip(&mut self, [x, y, z]: Pos, size: i32, thick: bool) -> bool {
        let edge = |v: i32| v == -size || v >= size;
        if matches!(self.tree.foliage, Foliage::DarkOak) && y == 0 && thick && edge(x) && edge(z) {
            return true;
        }
        let away = |v: i32| {
            if thick {
                v.abs().min((v - 1).abs())
            } else {
                v.abs()
            }
        };
        let (x, z) = (away(x), away(z));
        let corner = x == size && z == size;
        match self.tree.foliage {
            Foliage::Blob(_) => corner && (self.r.below(2) == 0 || y == 0),
            Foliage::Bush(_) => corner && self.r.below(2) == 0,
            Foliage::Fancy(_) => {
                (x as f32 + 0.5).powi(2) + (z as f32 + 0.5).powi(2) > (size * size) as f32
            }
            Foliage::Spruce(_) | Foliage::Pine(_) => corner && size > 0,
            Foliage::Acacia if y == 0 => (x > 1 || z > 1) && x != 0 && z != 0,
            Foliage::Acacia => corner && size > 0,
            Foliage::Jungle(_) | Foliage::MegaPine(_) => x + z >= 7 || x * x + z * z > size * size,
            Foliage::DarkOak if y == -1 && !thick => corner,
            Foliage::DarkOak if y == 1 => x + z > size * 2 - 2,
            Foliage::Cherry {
                wide_hole,
                corner_hole,
                ..
            } => {
                if y == -1 && (x == size || z == size) && self.r.float() < wide_hole {
                    return true;
                }
                if size > 2 {
                    corner || x + z > size * 2 - 2 && self.r.float() < corner_hole
                } else {
                    corner && self.r.float() < corner_hole
                }
            }
            _ => false,
        }
    }

    /// A layer with leaves that hang from its edge.
    fn hanging(&mut self, p: Pos, size: i32, y: i32, thick: bool, chances: [f32; 2]) {
        self.layer(p, size, y, thick);
        let more = i32::from(thick);
        let middle = up(p, -1);
        for side in Side::AROUND {
            let right = side.clockwise();
            let out = match right {
                Side::South | Side::East => size + more,
                _ => size,
            };
            let mut at = side.far(right.far(up(p, y - 1), out), -size);
            for _ in -size..size + more {
                if self.placed.leaves.has(up(at, 1)) && self.hang(at, middle, chances[0]) {
                    self.hang(up(at, -1), middle, chances[1]);
                }
                at = side.from(at);
            }
        }
    }

    fn hang(&mut self, p: Pos, middle: Pos, chance: f32) -> bool {
        steps_between(p, middle) < 7 && self.r.float() <= chance && self.leaf(p)
    }

    fn rhombus(&mut self, p: Pos, shape: Rhombus, y: i32, side_hole: f32) {
        let size = shape.size;
        for x in -size..=size {
            for z in -size..=size {
                let side = x.abs() == size || z.abs() == size;
                if shape.partial && side {
                    continue;
                }
                let hole = self.r.float() <= side_hole;
                if shape.has(x, z, i32::from(hole)) {
                    self.leaf(add(p, [x, y, z]));
                }
            }
        }
    }

    /// Logs in the widest layer of a poplar.
    fn branches_in_leaves(&mut self, p: Pos, shape: Rhombus, y: i32) {
        let size = shape.size;
        for x in -size..=size {
            for z in -size..=size {
                let along_x = z == 0 && size - x.abs() >= 4;
                let along_z = x == 0 && size - z.abs() >= 4;
                if !shape.has(x, z, 2) || !along_x && !along_z {
                    continue;
                }
                let p = add(p, [x, y, z]);
                if self.w.get(p) == self.tree.leaf.always(self.w, self.r, p) {
                    let s = self.tree.trunk_block.always(self.w, self.r, p);
                    let axis = if z == 0 { Value::X } else { Value::Z };
                    self.placed.leaves.add(p);
                    self.w.set(p, s.with(Prop::Axis, axis));
                }
            }
        }
    }
}

/// The outline of a layer of a poplar: a square with two corners cut more than the
/// others.
#[derive(Clone, Copy)]
struct Rhombus {
    size: i32,
    partial: bool,
    mirrored: bool,
}

impl Rhombus {
    fn has(self, x: i32, z: i32, less: i32) -> bool {
        let z_side = if self.mirrored { -z } else { z };
        let soft_corner = x > 0 && z_side < 0 || z_side > 0 && x < 0;
        let cut = match (soft_corner, self.partial) {
            (true, _) => self.size - 1,
            (_, true) => self.size + 1,
            _ => self.size,
        };
        x.abs() + z.abs() <= self.size * 2 - (cut + less)
    }
}

fn fancy_width(height: i32, y: i32) -> Option<f32> {
    if (y as f32) < height as f32 * 0.3 {
        return None;
    }
    let half = height as f32 / 2.0;
    let from_middle = half - y as f32;
    let width = if from_middle == 0.0 {
        half
    } else if from_middle.abs() >= half {
        return Some(0.0);
    } else {
        (half * half - from_middle * from_middle).sqrt()
    };
    Some(width * 0.5)
}

/// Adds what hangs on trees.
pub struct Decorating<'a, 'w> {
    all: &'a Features,
    w: &'a mut Region<'w>,
    r: &'a mut Dice,
    roots: Vec<Pos>,
    logs: Vec<Pos>,
    leaves: Vec<Pos>,
    placed: Places,
}

impl<'a, 'w> Decorating<'a, 'w> {
    pub fn new(
        all: &'a Features,
        w: &'a mut Region<'w>,
        r: &'a mut Dice,
        roots: &Places,
        logs: &Places,
        leaves: &Places,
    ) -> Self {
        Self {
            all,
            w,
            r,
            roots: roots.by_height(),
            logs: logs.by_height(),
            leaves: leaves.by_height(),
            placed: Places::default(),
        }
    }

    fn set(&mut self, p: Pos, s: BlockState) {
        self.placed.add(p);
        self.w.set(p, s);
    }

    fn vine(&mut self, p: Pos, side: Side) {
        self.set(p, block::VINE.state().with(side.prop(), Value::True));
    }

    /// The lowest blocks of the trunk or the roots.
    fn foot(&self) -> Vec<Pos> {
        let mut foot = Vec::new();
        if self.roots.is_empty() {
            foot.extend(&self.logs);
        } else if self.logs.first().is_some_and(|l| l[1] == self.roots[0][1]) {
            foot.extend(&self.logs);
            foot.extend(&self.roots);
        } else {
            foot.extend(&self.roots);
        }
        foot
    }

    pub fn run(&mut self, d: &Decorator) {
        match d {
            Decorator::AlterGround(source) => {
                let foot = self.foot();
                let Some(y) = foot.first().map(|p| p[1]) else {
                    return;
                };
                for p in foot.into_iter().filter(|p| p[1] == y) {
                    for at in [[-1, 0, -1], [2, 0, -1], [-1, 0, 2], [2, 0, 2]] {
                        self.circle(add(p, at), source);
                    }
                    for _ in 0..5 {
                        let n = self.r.below(64);
                        let (x, z) = (n % 8, n / 8);
                        if x == 0 || x == 7 || z == 0 || z == 7 {
                            self.circle(add(p, [x - 3, 0, z - 3]), source);
                        }
                    }
                }
            }
            Decorator::OnLeaves {
                chance,
                radius,
                radius_up,
                block,
                empty,
                sides,
            } => {
                let mut taken = Places::default();
                let mut leaves = self.leaves.clone();
                shuffle(&mut leaves, self.r);
                for leaf in leaves {
                    let side = *pick(sides, self.r);
                    let p = side.from(leaf);
                    if taken.has(p) || self.r.float() >= *chance {
                        continue;
                    }
                    if !(1..=*empty).all(|n| self.w.is_air(side.far(leaf, n))) {
                        continue;
                    }
                    for x in -radius..=*radius {
                        for y in -radius_up..=*radius_up {
                            for z in -radius..=*radius {
                                taken.add(add(p, [x, y, z]));
                            }
                        }
                    }
                    let s = block.always(self.w, self.r, p);
                    self.set(p, s);
                }
            }
            Decorator::OnLogs {
                chance,
                block,
                sides,
            } => {
                let mut logs = self.logs.clone();
                shuffle(&mut logs, self.r);
                for log in logs {
                    let p = pick(sides, self.r).from(log);
                    if self.r.float() <= *chance && self.w.is_air(p) {
                        let s = block.always(self.w, self.r, p);
                        self.set(p, s);
                    }
                }
            }
            Decorator::Beehive(chance) => self.beehive(*chance),
            Decorator::Cocoa(chance) => {
                if self.r.float() >= *chance || self.logs.is_empty() {
                    return;
                }
                let low = self.logs[0][1];
                for p in self.logs.clone() {
                    if p[1] - low > 2 {
                        continue;
                    }
                    for side in Side::AROUND {
                        if self.r.float() > 0.25 {
                            continue;
                        }
                        let p = side.opposite().from(p);
                        if self.w.is_air(p) {
                            let age = number(self.r.below(3));
                            let s = block::COCOA.state().with(Prop::Age, age);
                            self.set(p, s.with(Prop::Facing, side.value()));
                        }
                    }
                }
            }
            Decorator::CreakingHeart(chance) => {
                if self.logs.is_empty() || self.r.float() >= *chance {
                    return;
                }
                let mut logs = self.logs.clone();
                shuffle(&mut logs, self.r);
                let known = &self.w.facts.known.logs;
                let found = logs.into_iter().find(|p| {
                    let mut around = Side::ALL.iter();
                    around.all(|d| known.has(self.w.get(d.from(*p))))
                });
                if let Some(p) = found {
                    let s = block::CREAKING_HEART.state();
                    let s = s.with(Prop::CreakingHeartState, Value::Dormant);
                    self.set(p, s.with(Prop::Natural, Value::True));
                }
            }
            Decorator::LeafVine(chance) => {
                for leaf in self.leaves.clone() {
                    for side in [Side::West, Side::East, Side::North, Side::South] {
                        if self.r.float() >= *chance {
                            continue;
                        }
                        let mut p = side.from(leaf);
                        if !self.w.is_air(p) {
                            continue;
                        }
                        self.vine(p, side.opposite());
                        for _ in 0..4 {
                            p = up(p, -1);
                            if !self.w.is_air(p) {
                                break;
                            }
                            self.vine(p, side.opposite());
                        }
                    }
                }
            }
            Decorator::TrunkVine => {
                for log in self.logs.clone() {
                    for side in [Side::West, Side::East, Side::North, Side::South] {
                        let p = side.from(log);
                        if self.r.below(3) > 0 && self.w.is_air(p) {
                            self.vine(p, side.opposite());
                        }
                    }
                }
            }
            Decorator::PaleMoss {
                leaves,
                trunk,
                ground,
            } => {
                let mut logs = self.logs.clone();
                shuffle(&mut logs, self.r);
                let Some(lowest) = logs.iter().copied().min_by_key(|p| p[1]) else {
                    return;
                };
                if self.r.float() < *ground {
                    let all = self.all;
                    all.place_named("pale_moss_patch", self.w, self.r, up(lowest, 1));
                }
                for (places, chance) in [(self.logs.clone(), trunk), (self.leaves.clone(), leaves)]
                {
                    for p in places {
                        let p = up(p, -1);
                        if self.r.float() < *chance && self.w.is_air(p) {
                            self.hanging_moss(p);
                        }
                    }
                }
            }
            Decorator::Ground {
                tries,
                radius,
                height,
                block,
            } => {
                let foot = self.foot();
                let Some(y) = foot.first().map(|p| p[1]) else {
                    return;
                };
                let of = |i: usize| foot.iter().filter(|p| p[1] == y).map(move |p| p[i]);
                let min = [of(0).min(), of(2).min()].map(|v| v.unwrap_or(0) - radius);
                let max = [of(0).max(), of(2).max()].map(|v| v.unwrap_or(0) + radius);
                for _ in 0..*tries {
                    let x = self.r.within(min[0], max[0]);
                    let y = self.r.within(y - height, y + height);
                    let z = self.r.within(min[1], max[1]);
                    let (p, below) = ([x, y + 1, z], self.w.get([x, y, z]));
                    let there = self.w.get(p);
                    if (there.is_air() || there.block() == block::VINE)
                        && below.solid()
                        && self.w.height(Heights::MotionNoLeaves, x, z) <= p[1]
                    {
                        let s = block.always(self.w, self.r, p);
                        self.set(p, s);
                    }
                }
            }
            Decorator::ShelfMushroom(chance) => self.shelf_mushrooms(*chance),
        }
    }

    fn circle(&mut self, p: Pos, source: &Source) {
        for x in -2i32..=2 {
            for z in -2i32..=2 {
                if x.abs() == 2 && z.abs() == 2 {
                    continue;
                }
                for y in (-3..=2).rev() {
                    let p = add(p, [x, y, z]);
                    if let Some(s) = source.get(self.w, self.r, p) {
                        self.set(p, s);
                        break;
                    }
                    if !self.w.is_air(p) && y < 0 {
                        break;
                    }
                }
            }
        }
    }

    fn beehive(&mut self, chance: f32) {
        if self.logs.is_empty() || self.r.float() >= chance {
            return;
        }
        let (low, high) = (self.logs[0][1], self.logs[self.logs.len() - 1][1]);
        let y = match self.leaves.first() {
            Some(leaf) => (leaf[1] - 1).max(low + 1),
            None => (low + 1 + self.r.below(3)).min(high),
        };
        let logs = self.logs.iter().filter(|p| p[1] == y);
        let sides = [Side::East, Side::South, Side::West];
        let mut places: Vec<_> = logs.flat_map(|p| sides.map(|d| d.from(*p))).collect();
        if places.is_empty() {
            return;
        }
        shuffle(&mut places, self.r);
        let free = |p: &Pos| self.w.is_air(*p) && self.w.is_air(Side::South.from(*p));
        if let Some(p) = places.into_iter().find(free) {
            let s = block::BEE_NEST.state();
            self.set(p, s.with(Prop::Facing, Value::South));
            // The bees inside.
            for _ in 0..2 + self.r.below(2) {
                self.r.below(599);
            }
        }
    }

    fn hanging_moss(&mut self, mut p: Pos) {
        let moss = block::PALE_HANGING_MOSS.state();
        while self.w.is_air(up(p, -1)) && self.r.float() >= 0.5 {
            self.set(p, moss.with(Prop::Tip, Value::False));
            p = up(p, -1);
        }
        self.set(p, moss.with(Prop::Tip, Value::True));
    }

    fn shelf_mushrooms(&mut self, chance: f32) {
        if self.r.float() >= chance || self.logs.is_empty() {
            return;
        }
        let logs = self.logs.clone();
        let (first, last) = (logs[0], logs[logs.len() - 1]);
        let mushroom = |w: &Region, p: Pos| w.get(p).block() == block::SHELF_MUSHROOM;
        if first[1] == last[1] {
            let sides = if first[0] == last[0] {
                [Side::East, Side::West]
            } else {
                [Side::North, Side::South]
            };
            for log in logs {
                for side in sides {
                    if self.r.float() > 0.25 {
                        continue;
                    }
                    let p = side.from(log);
                    let near =
                        |w: &Region, p: Pos| Side::AROUND.iter().any(|d| mushroom(w, d.from(p)));
                    if self.takes_mushroom(p) && !near(self.w, p) && !near(self.w, log) {
                        self.mushroom(p, side);
                    }
                }
            }
            return;
        }
        let side = around(self.r);
        let sides = [side, side.clockwise()];
        for log in logs {
            if !(1..=4).contains(&(log[1] - first[1])) {
                continue;
            }
            for side in sides {
                if self.r.float() > 0.25 {
                    continue;
                }
                let p = side.from(log);
                if self.takes_mushroom(p) && !mushroom(self.w, up(p, -1)) {
                    self.mushroom(p, side);
                    break;
                }
            }
        }
    }

    fn takes_mushroom(&self, p: Pos) -> bool {
        let wet = |p: Pos| self.w.get(p).block() == block::WATER;
        self.w.get(p).block().replaceable()
            && !wet(p)
            && !Side::AROUND.iter().any(|d| wet(d.from(p)))
    }

    fn mushroom(&mut self, p: Pos, side: Side) {
        let age = number(self.r.below(2));
        let s = block::SHELF_MUSHROOM.state().with(Prop::Age, age);
        self.set(p, s.with(Prop::Facing, side.value()));
    }
}

/// A trunk that has fallen over, next to its stump.
pub struct Fallen {
    trunk: Source,
    length: Int,
    stump: Vec<Decorator>,
    log: Vec<Decorator>,
}

impl Fallen {
    pub fn new(v: &Json, named: &Json, facts: &Facts) -> Self {
        let decorators = |key: &str| {
            let all = list(&v[key]).map(|d| Decorator::new(d, named, facts));
            all.collect()
        };
        Self {
            trunk: Source::new(&v["trunk_provider"], named, facts),
            length: Int::new(&v["log_length"]),
            stump: decorators("stump_decorators"),
            log: decorators("log_decorators"),
        }
    }

    pub fn place(&self, all: &Features, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
        let stump = self.trunk.always(w, r, p);
        w.set(p, stump);
        let mut logs = Places::default();
        logs.add(p);
        decorate(all, w, r, &logs, &self.stump);
        let side = around(r);
        let length = self.length.get(r) - 2;
        let mut at = side.far(p, 2 + r.below(2));
        let on_ground = |w: &Region, p: Pos| w.facts.sturdy(w.get(up(p, -1)), Side::Up);
        at = up(at, 1);
        for _ in 0..6 {
            if free_for_tree(w, at) && on_ground(w, at) {
                break;
            }
            at = up(at, -1);
        }
        let mut gap = 0;
        for i in 0..length {
            let p = side.far(at, i);
            if !free_for_tree(w, p) {
                return true;
            }
            if on_ground(w, p) {
                gap = 0;
            } else {
                gap += 1;
                if gap > 2 {
                    return true;
                }
            }
        }
        let mut logs = Places::default();
        for i in 0..length {
            let p = side.far(at, i);
            let s = self.trunk.always(w, r, p);
            w.set(p, s.with(Prop::Axis, side.axis()));
            logs.add(p);
        }
        decorate(all, w, r, &logs, &self.log);
        true
    }
}

fn decorate(all: &Features, w: &mut Region, r: &mut Dice, logs: &Places, of: &[Decorator]) {
    if !of.is_empty() {
        let none = Places::default();
        let mut d = Decorating::new(all, w, r, &none, logs, &none);
        for decorator in of {
            d.run(decorator);
        }
    }
}
