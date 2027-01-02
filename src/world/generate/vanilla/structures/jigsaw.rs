//! Puts templates together: each has jigsaw blocks, which say from which pool the next
//! one comes and how it fits. The order of every choice is the game's, so that the same
//! seed builds the same village.

use super::super::blocks::{Pos, add};
use super::super::choice::shuffle;
use super::super::random::{Legacy, Random};
use super::pools::{Element, Library};
use super::template::{Bounds, Jigsaw, Turn};
use crate::data::Value;
use crate::world::{HEIGHT, MIN_Y};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

/// A template at its place.
pub struct Piece {
    pub element: Arc<Element>,
    pub at: Pos,
    pub turn: Turn,
    pub bounds: Bounds,
    /// How far its floor is above its lowest block.
    pub floor: i32,
    /// Where it touches others, at the height of the ground.
    pub joints: Vec<Pos>,
}

pub struct Plan<'a> {
    pub start: &'a str,
    /// The jigsaw that is put at the start's position.
    pub anchor: Option<&'a str>,
    pub depth: i32,
    pub at: Pos,
    /// Stands on the ground, and `at` is counted from there.
    pub on_ground: bool,
    pub expands: bool,
    /// How far it reaches, sideways and up.
    pub reach: [i32; 2],
    /// Distance from the bottom and the top of the world.
    pub padding: [i32; 2],
    /// Pools that stand for others.
    pub aliases: Vec<(String, String)>,
}

/// Room that is left: a box without others.
struct Free {
    whole: Bounds,
    used: Vec<Bounds>,
}

fn step(v: Value) -> Pos {
    match v {
        Value::North => [0, 0, -1],
        Value::South => [0, 0, 1],
        Value::West => [-1, 0, 0],
        Value::East => [1, 0, 0],
        Value::Up => [0, 1, 0],
        _ => [0, -1, 0],
    }
}

/// The jigsaws of an element, turned and in the order they are tried.
fn jigsaws(e: &Element, at: Pos, turn: Turn, r: &mut Legacy) -> Vec<Jigsaw> {
    let Some(single) = e.first() else {
        // What grows hangs on to whatever is above it.
        return match e {
            Element::Feature(_) => vec![Jigsaw {
                at,
                front: Value::Down,
                top: Value::South,
                name: String::new(),
                target: "empty".into(),
                pool: "empty".into(),
                rollable: true,
                selection: 0,
                placement: 0,
            }],
            _ => Vec::new(),
        };
    };
    let all = single.template.jigsaws.iter().cloned();
    let mut all: Vec<Jigsaw> = all
        .map(|j| Jigsaw {
            at: add(at, turn.place(j.at)),
            front: turn.side(j.front),
            top: turn.side(j.top),
            ..j
        })
        .collect();
    shuffle(&mut all, r);
    all.sort_by_key(|j| Reverse(j.selection));
    all
}

/// One without a name goes with everything.
fn fits(a: &Jigsaw, b: &Jigsaw) -> bool {
    let (x, y) = (step(a.front), step(b.front));
    x == y.map(|c| -c)
        && (a.rollable || a.top == b.top)
        && (b.name.is_empty() || a.target == b.name)
}

fn turns(r: &mut Legacy) -> [Turn; 4] {
    let mut all = [0, 1, 2, 3].map(Turn::by);
    shuffle(&mut all, r);
    all
}

/// Builds a structure, unless `may` says that it must not be at the place it is asked
/// for. `ground` tells where the ground is.
pub fn build(
    plan: &Plan,
    library: &Library,
    r: &mut Legacy,
    ground: &dyn Fn(i32, i32) -> i32,
    may: impl FnOnce(Pos) -> bool,
) -> Vec<Piece> {
    let pool = |name: &str| {
        let alias = plan.aliases.iter().find(|a| a.0 == name);
        library.pool(alias.map_or(name, |a| &a.1))
    };
    let turn = Turn::by(r.below(4));
    let Some(first) = pool(plan.start).filter(|p| !p.elements.is_empty()) else {
        return Vec::new();
    };
    let element = first.elements[r.below(first.elements.len() as i32) as usize].clone();
    if matches!(*element, Element::Empty) {
        return Vec::new();
    }
    let mut off = [0; 3];
    if let Some(name) = plan.anchor {
        let all = jigsaws(&element, plan.at, turn, r);
        let Some(anchor) = all.iter().find(|j| j.name == name) else {
            return Vec::new();
        };
        off = std::array::from_fn(|i| anchor.at[i] - plan.at[i]);
    }
    let at: Pos = std::array::from_fn(|i| plan.at[i] - off[i]);
    let bounds = element.bounds(at, turn);
    let middle = |i: usize| (bounds.max[i] + bounds.min[i]) / 2;
    let (x, z) = (middle(0), middle(2));
    let y = if plan.on_ground {
        plan.at[1] + ground(x, z)
    } else {
        at[1]
    };
    let up = [0, y - (bounds.min[1] + 1), 0];
    let first = Piece {
        at: add(at, up),
        bounds: bounds.moved(up),
        element,
        turn,
        floor: 1,
        joints: Vec::new(),
    };
    let (low, high) = (
        MIN_Y + plan.padding[0],
        MIN_Y + HEIGHT - 1 - plan.padding[1],
    );
    if plan.padding != [0; 2] && (first.bounds.min[1] < low || first.bounds.max[1] > high) {
        return Vec::new();
    }
    let y = y + off[1];
    if !may([x, y, z]) {
        return Vec::new();
    }
    let [side, tall] = plan.reach;
    let whole = Bounds {
        min: [x - side, (y - tall).max(low), z - side],
        max: [x + side, (y + tall).min(high), z + side],
    };
    let mut free = vec![Free {
        whole,
        used: vec![first.bounds],
    }];
    let mut pieces = vec![first];
    // By priority, then in the order they came.
    let mut queue = BinaryHeap::from([(0, Reverse(0usize), 0usize, 0i32)]);
    while let Some((_, Reverse(i), room, depth)) = queue.pop() {
        if plan.depth == 0 {
            break;
        }
        let inner = free.len();
        free.push(Free {
            whole: pieces[i].bounds,
            used: Vec::new(),
        });
        let (element, at, turn) = (pieces[i].element.clone(), pieces[i].at, pieces[i].turn);
        let (own, floor) = (pieces[i].bounds, pieces[i].floor);
        let rigid = element.is_rigid();
        for jigsaw in jigsaws(&element, at, turn, r) {
            let goal = add(jigsaw.at, step(jigsaw.front));
            let high = jigsaw.at[1] - own.min[1];
            let mut surface = None;
            let mut ground_here =
                || *surface.get_or_insert_with(|| ground(jigsaw.at[0], jigsaw.at[2]));
            let Some(from) = pool(&jigsaw.pool) else {
                continue;
            };
            if from.elements.is_empty() && jigsaw.pool != "empty" {
                continue;
            }
            let Some(fallback) = pool(&from.fallback) else {
                continue;
            };
            let room = if own.has(goal) { inner } else { room };
            let mut candidates = Vec::new();
            for (pool, wanted) in [(&from, depth != plan.depth), (&fallback, true)] {
                if wanted {
                    let mut all = pool.elements.clone();
                    shuffle(&mut all, r);
                    candidates.extend(all);
                }
            }
            'found: for next in candidates {
                if matches!(*next, Element::Empty) {
                    break;
                }
                for turn in turns(r) {
                    let others = jigsaws(&next, [0; 3], turn, r);
                    let around = next.bounds([0; 3], turn);
                    let more = if plan.expands && around.tall() <= 16 {
                        let tallest = others.iter().map(|j| {
                            if !around.has(add(j.at, step(j.front))) {
                                return 0;
                            }
                            let Some(p) = pool(&j.pool) else { return 0 };
                            let fallback = pool(&p.fallback).map_or(0, |f| f.tall);
                            p.tall.max(fallback)
                        });
                        tallest.max().unwrap_or(0)
                    } else {
                        0
                    };
                    for other in others.iter().filter(|o| fits(&jigsaw, o)) {
                        let start: Pos = std::array::from_fn(|i| goal[i] - other.at[i]);
                        let place = next.bounds(start, turn);
                        let next_rigid = next.is_rigid();
                        let lift = high - other.at[1] + step(jigsaw.front)[1];
                        let y = if rigid && next_rigid {
                            own.min[1] + lift
                        } else {
                            ground_here() - other.at[1]
                        };
                        let up = [0, y - place.min[1], 0];
                        let mut place = place.moved(up);
                        if more > 0 {
                            let tall = (more + 1).max(place.max[1] - place.min[1]);
                            place.max[1] = place.max[1].max(place.min[1] + tall);
                        }
                        let space = &mut free[room];
                        if !space.whole.holds(&place) || space.used.iter().any(|u| u.meets(&place))
                        {
                            continue;
                        }
                        space.used.push(place);
                        let next_floor = if next_rigid { floor - lift } else { 1 };
                        let level = if rigid {
                            own.min[1] + high
                        } else if next_rigid {
                            y + other.at[1]
                        } else {
                            ground_here() + lift / 2
                        };
                        let [gx, _, gz] = goal;
                        pieces[i].joints.push([gx, level - high + floor, gz]);
                        let [jx, _, jz] = jigsaw.at;
                        pieces.push(Piece {
                            at: add(start, up),
                            bounds: place,
                            element: next,
                            turn,
                            floor: next_floor,
                            joints: vec![[jx, level - other.at[1] + next_floor, jz]],
                        });
                        if depth < plan.depth {
                            let new = pieces.len() - 1;
                            queue.push((jigsaw.placement, Reverse(new), room, depth + 1));
                        }
                        break 'found;
                    }
                }
            }
        }
    }
    pieces
}
