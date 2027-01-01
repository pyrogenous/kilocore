//! Which biome grows where: every biome claims boxes in the space of temperature,
//! humidity, distance from the sea, erosion, depth and weirdness, and the nearest box
//! wins. The boxes are in a tree built the way the game builds it, because the order
//! of its branches decides between equally near ones.

use super::noise::Simplex;
use super::random::Legacy;
#[cfg(test)]
use super::random::Random;
use crate::world::Biome;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The six values of a place, and a zero that stands for how rare a box is.
pub type Climate = [i32; 7];

pub fn quantize(v: f32) -> i32 {
    (v * 10_000.0) as i32
}

type Box7 = [[i32; 2]; 7];

#[derive(Clone)]
struct Node {
    bounds: Box7,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    Leaf(Biome),
    Branch(Vec<Node>),
}

const CHILDREN: usize = 19;

impl Node {
    fn branch(children: Vec<Node>) -> Self {
        let mut bounds = children[0].bounds;
        for c in &children[1..] {
            for (b, c) in bounds.iter_mut().zip(c.bounds) {
                *b = [b[0].min(c[0]), b[1].max(c[1])];
            }
        }
        Self {
            bounds,
            kind: Kind::Branch(children),
        }
    }

    fn middle(&self, axis: usize) -> i32 {
        let [min, max] = self.bounds[axis];
        (min + max) / 2
    }

    fn size(&self) -> i64 {
        self.bounds.iter().map(|b| i64::from(b[1] - b[0])).sum()
    }

    fn build(mut nodes: Vec<Node>) -> Self {
        if nodes.len() == 1 {
            return nodes.remove(0);
        }
        if nodes.len() <= CHILDREN {
            nodes.sort_by_key(|n| (0..7).map(|a| i64::from(n.middle(a).abs())).sum::<i64>());
            return Self::branch(nodes);
        }
        let mut best: Option<(i64, usize, Vec<Node>)> = None;
        for axis in 0..7 {
            sort(&mut nodes, axis, false);
            let parts = Self::split(&nodes);
            let size = parts.iter().map(Node::size).sum();
            if best.as_ref().is_none_or(|b| b.0 > size) {
                best = Some((size, axis, parts));
            }
        }
        let (_, axis, mut parts) = best.expect("there are seven axes");
        sort(&mut parts, axis, true);
        let parts = parts.into_iter().map(|p| match p.kind {
            Kind::Branch(children) => Self::build(children),
            Kind::Leaf(_) => p,
        });
        Self::branch(parts.collect())
    }

    fn split(nodes: &[Node]) -> Vec<Node> {
        let children = CHILDREN as f64;
        let depth = ((nodes.len() as f64 - 0.01).ln() / children.ln()).floor();
        let size = children.powf(depth) as usize;
        nodes
            .chunks(size)
            .map(|part| Self::branch(part.to_vec()))
            .collect()
    }
}

fn sort(nodes: &mut [Node], axis: usize, by_size: bool) {
    nodes.sort_by_cached_key(|n| -> [i32; 7] {
        std::array::from_fn(|i| {
            let middle = n.middle((axis + i) % 7);
            if by_size { middle.abs() } else { middle }
        })
    });
}

/// A node in the flat tree: the children of a branch are next to each other.
struct Flat {
    bounds: Box7,
    /// Of a branch: its children. Of a leaf: nothing.
    children: std::ops::Range<u32>,
    biome: Biome,
}

pub struct Biomes {
    tree: Vec<Flat>,
    /// Scrambled seed of the borders between biomes.
    border_seed: i64,
}

/// The leaf found last, which wins again if nothing is nearer.
#[derive(Default, Clone, Copy)]
pub struct Last(Option<usize>);

impl Biomes {
    pub fn new(data: &Value, seed: i64) -> Self {
        let leaf = |row: &Value| {
            let name = row[0].as_str().expect("the name of a biome");
            let number = |i: usize| row[i].as_i64().expect("a climate") as i32;
            Node {
                bounds: std::array::from_fn(|a| [number(1 + 2 * a), number(2 + 2 * a)]),
                kind: Kind::Leaf(Biome::by_name(name).expect("a known biome")),
            }
        };
        let rows = data.as_array().expect("the climates of biomes");
        let root = Node::build(rows.iter().map(leaf).collect());
        let mut tree = Vec::with_capacity(rows.len() * 2);
        let mut queue = std::collections::VecDeque::from([root]);
        let mut end = 1;
        while let Some(node) = queue.pop_front() {
            let (biome, children) = match node.kind {
                Kind::Leaf(biome) => (biome, 0..0),
                Kind::Branch(children) => {
                    let start = end;
                    end += children.len() as u32;
                    queue.extend(children);
                    (Biome::PLAINS, start..end)
                }
            };
            tree.push(Flat {
                bounds: node.bounds,
                children,
                biome,
            });
        }
        let hash = Sha256::digest(seed.to_le_bytes());
        Self {
            tree,
            border_seed: i64::from_le_bytes(std::array::from_fn(|i| hash[i])),
        }
    }

    pub fn find(&self, at: &Climate, last: &mut Last) -> Biome {
        let mut best = match last.0 {
            Some(i) => (self.distance(i, at), i),
            None => (i64::MAX, 0),
        };
        self.search(0, at, &mut best);
        last.0 = Some(best.1);
        self.tree[best.1].biome
    }

    fn distance(&self, i: usize, at: &Climate) -> i64 {
        let mut sum = 0;
        for (b, v) in self.tree[i].bounds.iter().zip(at) {
            let d = i64::from((v - b[1]).max(b[0] - v).max(0));
            sum += d * d;
        }
        sum
    }

    fn search(&self, node: usize, at: &Climate, best: &mut (i64, usize)) {
        for i in self.tree[node].children.clone() {
            let i = i as usize;
            let distance = self.distance(i, at);
            if distance < best.0 {
                if self.tree[i].children.is_empty() {
                    *best = (distance, i);
                } else {
                    self.search(i, at, best);
                }
            }
        }
    }

    /// The cell of 4×4×4 blocks whose biome a block has. Borders are ragged: each
    /// cell's centre is moved a bit, and the nearest centre counts.
    pub fn cell_of(&self, x: i32, y: i32, z: i32) -> [i32; 3] {
        let at = [x - 2, y - 2, z - 2];
        let cell = at.map(|v| v >> 2);
        let part = at.map(|v| f64::from(v & 3) / 4.0);
        let mut nearest = (f64::INFINITY, [0; 3]);
        for i in 0..8 {
            let far = [i >> 2 & 1, i >> 1 & 1, i & 1];
            let cell: [i32; 3] = std::array::from_fn(|a| cell[a] + far[a]);
            let mut seed = self.border_seed;
            for v in cell.iter().chain(&cell) {
                seed = scramble(seed, i64::from(*v));
            }
            let mut sum = [0.0; 3];
            for a in 0..3 {
                let moved = part[a] - f64::from(far[a]) + offset(seed);
                sum[a] = moved * moved;
                seed = scramble(seed, self.border_seed);
            }
            let distance = sum[2] + sum[1] + sum[0];
            if distance < nearest.0 {
                nearest = (distance, cell);
            }
        }
        nearest.1
    }
}

fn scramble(v: i64, with: i64) -> i64 {
    v.wrapping_mul(
        v.wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407),
    )
    .wrapping_add(with)
}

fn offset(seed: i64) -> f64 {
    ((seed >> 24).rem_euclid(1024) as f64 / 1024.0 - 0.5) * 0.9
}

/// How warm it is at a block, which decides between water and ice, rain and snow.
pub struct Temperature {
    height: Simplex,
    frozen: [Simplex; 3],
    pub patches: Simplex,
}

impl Temperature {
    pub fn new() -> Self {
        let mut r = Legacy::new(3456);
        Self {
            height: Simplex::new(&mut Legacy::new(1234)),
            frozen: std::array::from_fn(|_| Simplex::new(&mut r)),
            patches: Simplex::new(&mut Legacy::new(2345)),
        }
    }

    pub fn at(&self, traits: &Traits, [x, y, z]: [i32; 3], sea: i32) -> f32 {
        let mut base = traits.temperature;
        if traits.frozen {
            let [fx, fz] = [x, z].map(f64::from);
            let octave = |i: usize, f: f64, amplitude: f32| {
                let at = [fx * 0.05, fz * 0.05];
                amplitude * self.frozen[i].get(at[0] * f, at[1] * f)
            };
            let sum = octave(0, 1.0, 0.142_857_15)
                + octave(1, 0.5, 0.285_714_3)
                + octave(2, 0.25, 0.571_428_6);
            let large = f64::from(sum * 7.0);
            if large + f64::from(self.patches.get(fx * 0.2, fz * 0.2)) < 0.3
                && f64::from(self.patches.get(fx * 0.09, fz * 0.09)) < 0.8
            {
                base = 0.2;
            }
        }
        let from = sea + 17;
        if y <= from {
            return base;
        }
        let noise = self
            .height
            .get(f64::from(x as f32 / 8.0), f64::from(z as f32 / 8.0))
            * 8.0;
        base - (noise + y as f32 - from as f32) * 0.05 / 40.0
    }

    pub fn snows(&self, traits: &Traits, at: [i32; 3], sea: i32) -> bool {
        self.at(traits, at, sea) < 0.15
    }
}

/// What generation needs to know about a biome.
pub struct Traits {
    pub temperature: f32,
    /// Has warmer patches, as the frozen oceans do.
    pub frozen: bool,
}

impl Traits {
    pub fn new(data: &Value) -> Self {
        Self {
            temperature: data["temperature"].as_f64().unwrap_or(0.5) as f32,
            frozen: data["temperature_modifier"] == "frozen",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_in_a_bound() {
        let mut r = Legacy::new(42);
        assert!((0..1000).all(|_| (0..7).contains(&r.below(7))));
    }
}
