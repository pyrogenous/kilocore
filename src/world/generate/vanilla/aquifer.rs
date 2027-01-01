//! Water and lava underground. The world is divided into irregular cells around random
//! centres; each has its own fluid level, and where neighbours disagree, rock between
//! them keeps the fluids apart.

use super::density::{Graph, Id, Points};
use super::random::{Positional, Random};
use crate::data::{BlockState, block};
use std::collections::HashMap;

const SEA: i32 = 63;
const LAVA: i32 = -54;
/// A level that is below every block.
const DRY: i32 = -32_512;
/// Blocks between the centres, before they are moved.
const SPACING: [i32; 3] = [16, 12, 16];
/// How far the centres are moved.
const MOVED: [i32; 3] = [10, 9, 10];
/// The surface is asked for at these places around a centre, in chunks.
const AROUND: [[i32; 2]; 13] = [
    [0, 0],
    [-2, -1],
    [-1, -1],
    [0, -1],
    [1, -1],
    [-3, 0],
    [-2, 0],
    [-1, 0],
    [1, 0],
    [-2, 1],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// The functions from the game's data that decide about fluids.
pub struct Functions {
    pub barrier: Id,
    pub floodedness: Id,
    pub spread: Id,
    pub lava: Id,
    pub exclusion: Id,
    pub surface: Id,
}

#[derive(Debug, Clone, Copy)]
struct Fluid {
    level: i32,
    lava: bool,
}

impl Fluid {
    /// The fluid at a height, with whether it is lava.
    fn at(self, y: i32) -> Option<bool> {
        (y < self.level).then_some(self.lava)
    }
}

fn state(fluid: Option<bool>) -> BlockState {
    match fluid {
        None => BlockState::AIR,
        Some(false) => block::WATER.state(),
        Some(true) => block::LAVA.state(),
    }
}

/// What fills the world without aquifers.
fn global(y: i32) -> Fluid {
    if y < LAVA {
        Fluid {
            level: LAVA,
            lava: true,
        }
    } else {
        Fluid {
            level: SEA,
            lava: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Cell {
    centre: [i32; 3],
    fluid: Option<Fluid>,
}

/// The fluids of one chunk.
pub struct Aquifer<'a> {
    functions: &'a Functions,
    points: Points<'a>,
    random: Positional,
    first: [i32; 3],
    size: [i32; 3],
    cells: Vec<Option<Cell>>,
    surfaces: HashMap<(i32, i32), i32>,
    /// Above this there is only the sea.
    top: i32,
}

/// 1 when both are equally far, less when the second is farther away.
fn similarity(a: i32, b: i32) -> f64 {
    1.0 - f64::from(b - a) / 25.0
}

fn map(v: f64, from: [f64; 2], to: [f64; 2]) -> f64 {
    to[0] + (v - from[0]) / (from[1] - from[0]) * (to[1] - to[0])
}

impl<'a> Aquifer<'a> {
    pub fn new(
        graph: &'a Graph,
        functions: &'a Functions,
        random: Positional,
        min: [i32; 3],
        size: [i32; 3],
    ) -> Self {
        let grid = |axis: usize, v: i32| v.div_euclid(SPACING[axis]);
        let end: [i32; 3] = std::array::from_fn(|a| min[a] + size[a] - 1);
        let first = [
            grid(0, min[0] - 5),
            grid(1, min[1] + 1) - 1,
            grid(2, min[2] - 5),
        ];
        let last = [
            grid(0, end[0] - 5) + 1,
            grid(1, end[1] + 1) + 1,
            grid(2, end[2] - 5) + 1,
        ];
        let size: [i32; 3] = std::array::from_fn(|a| last[a] - first[a] + 1);
        let mut aquifer = Self {
            functions,
            points: Points::new(graph),
            random,
            first,
            size,
            cells: vec![None; size.iter().product::<i32>() as usize],
            surfaces: HashMap::new(),
            top: 0,
        };
        let quarts = |a: usize| (first[a] * 16) >> 2..=(last[a] * 16 + 9) >> 2;
        let highest = quarts(2)
            .flat_map(|z| quarts(0).map(move |x| (x << 2, z << 2)))
            .map(|(x, z)| aquifer.surface(x, z))
            .max()
            .unwrap_or(0);
        aquifer.top = (grid(1, highest + 8 + 12) + 1) * 12 + 11 - 1;
        aquifer
    }

    /// Roughly where the ground ends.
    fn surface(&mut self, x: i32, z: i32) -> i32 {
        let (x, z) = (x & !3, z & !3);
        let (points, id) = (&mut self.points, self.functions.surface);
        *self
            .surfaces
            .entry((x, z))
            .or_insert_with(|| points.get(id, x, 0, z).floor() as i32)
    }

    fn sample(&mut self, id: Id, [x, y, z]: [i32; 3]) -> f64 {
        f64::from(self.points.get(id, x, y, z))
    }

    fn cell(&mut self, at: [i32; 3]) -> (usize, [i32; 3]) {
        let [x, y, z]: [i32; 3] = std::array::from_fn(|a| at[a] - self.first[a]);
        let i = ((y * self.size[2] + z) * self.size[0] + x) as usize;
        if let Some(cell) = &self.cells[i] {
            return (i, cell.centre);
        }
        let mut r = self.random.at(at[0], at[1], at[2]);
        let centre = std::array::from_fn(|a| at[a] * SPACING[a] + r.below(MOVED[a]));
        self.cells[i] = Some(Cell {
            centre,
            fluid: None,
        });
        (i, centre)
    }

    fn fluid(&mut self, i: usize) -> Fluid {
        let cell = self.cells[i].expect("looked at before");
        cell.fluid.unwrap_or_else(|| {
            let fluid = self.decide(cell.centre);
            self.cells[i] = Some(Cell {
                fluid: Some(fluid),
                ..cell
            });
            fluid
        })
    }

    fn decide(&mut self, centre: [i32; 3]) -> Fluid {
        let [x, y, z] = centre;
        let global_fluid = global(y);
        let mut lowest = i32::MAX;
        let mut under_water = false;
        for [dx, dz] in AROUND {
            let (x, z) = (x + dx * 16, z + dz * 16);
            let surface = self.surface(x, z);
            let ground = surface + 8;
            let own = [dx, dz] == [0, 0];
            if own && y - 12 > ground {
                return global_fluid;
            }
            let reaches_out = y + 12 > ground;
            if (reaches_out || own)
                && let Some(_) = global(ground).at(ground)
            {
                under_water |= own;
                if reaches_out {
                    return global(ground);
                }
            }
            lowest = lowest.min(surface);
        }
        let level = self.level(centre, global_fluid, lowest, under_water);
        let mut lava = global_fluid.lava;
        if level <= -10 && level != DRY && !lava {
            let at = [x.div_euclid(64), y.div_euclid(40), z.div_euclid(64)];
            lava = self.sample(self.functions.lava, at).abs() > 0.3;
        }
        Fluid { level, lava }
    }

    fn level(&mut self, at: [i32; 3], global: Fluid, surface: i32, under_water: bool) -> i32 {
        let f = self.functions;
        if self.sample(f.exclusion, at) > 0.0 {
            return DRY;
        }
        let depth = f64::from(surface + 8 - at[1]);
        let wetter = if under_water {
            let t = depth / 64.0;
            if t < 0.0 {
                1.0
            } else if t > 1.0 {
                0.0
            } else {
                1.0 + t * (0.0 - 1.0)
            }
        } else {
            0.0
        };
        let noise = self.sample(f.floodedness, at).clamp(-1.0, 1.0);
        if noise - map(wetter, [1.0, 0.0], [-0.3, 0.8]) > 0.0 {
            return global.level;
        }
        if noise - map(wetter, [1.0, 0.0], [-0.8, 0.4]) <= 0.0 {
            return DRY;
        }
        let cell = [
            at[0].div_euclid(16),
            at[1].div_euclid(40),
            at[2].div_euclid(16),
        ];
        let spread = f64::from(self.points.get(f.spread, cell[0], cell[1], cell[2]) * 10.0);
        let spread = (spread / 3.0).floor() as i32 * 3;
        surface.min(cell[1] * 40 + 20 + spread)
    }

    /// What a block that is not solid becomes, or `None` if it gets solid after all.
    /// `density` is how solid it is, at most 0.
    /// Up to here fluids differ from the sea and the air.
    pub fn top(&self) -> i32 {
        self.top
    }

    pub fn block(&mut self, x: i32, y: i32, z: i32, density: f64) -> Option<BlockState> {
        let fluid = global(y);
        if y > self.top || fluid.at(y) == Some(true) {
            return Some(state(fluid.at(y)));
        }
        let grid = [
            (x - 5).div_euclid(SPACING[0]),
            (y + 1).div_euclid(SPACING[1]),
            (z - 5).div_euclid(SPACING[2]),
        ];
        // The three nearest centres; later ones win if they are as near.
        let mut near = [(i32::MAX, 0); 3];
        for dx in 0..=1 {
            for dy in -1..=1 {
                for dz in 0..=1 {
                    let (i, c) = self.cell([grid[0] + dx, grid[1] + dy, grid[2] + dz]);
                    let d = (c[0] - x).pow(2) + (c[1] - y).pow(2) + (c[2] - z).pow(2);
                    if let Some(place) = near.iter().position(|n| n.0 >= d) {
                        near[place..].rotate_right(1);
                        near[place] = (d, i);
                    }
                }
            }
        }
        let [(d1, i1), (d2, i2), (d3, i3)] = near;
        let first = self.fluid(i1);
        let result = Some(state(first.at(y)));
        let s12 = similarity(d1, d2);
        if s12 <= 0.0 || (first.at(y) == Some(false) && global(y - 1).at(y - 1) == Some(true)) {
            return result;
        }
        let mut barrier = None;
        let second = self.fluid(i2);
        let solid = |pressure: f64| density + pressure > 0.0;
        if solid(s12 * self.pressure([x, y, z], &mut barrier, first, second)) {
            return None;
        }
        let third = self.fluid(i3);
        let s13 = similarity(d1, d3);
        if s13 > 0.0 && solid(s12 * s13 * self.pressure([x, y, z], &mut barrier, first, third)) {
            return None;
        }
        let s23 = similarity(d2, d3);
        if s23 > 0.0 && solid(s12 * s23 * self.pressure([x, y, z], &mut barrier, second, third)) {
            return None;
        }
        result
    }

    /// How much rock has to be between two fluids.
    fn pressure(&mut self, at: [i32; 3], barrier: &mut Option<f64>, a: Fluid, b: Fluid) -> f64 {
        let y = at[1];
        if let (Some(a), Some(b)) = (a.at(y), b.at(y))
            && a != b
        {
            return 2.0;
        }
        let difference = (a.level - b.level).abs();
        if difference == 0 {
            return 0.0;
        }
        let middle = 0.5 * f64::from(a.level + b.level);
        let above = f64::from(y) + 0.5 - middle;
        let inside = f64::from(difference) / 2.0 - above.abs();
        let pressure = if above > 0.0 {
            inside / if inside > 0.0 { 1.5 } else { 2.5 }
        } else {
            let inside = 3.0 + inside;
            inside / if inside > 0.0 { 3.0 } else { 10.0 }
        };
        let noise = if (-2.0..=2.0).contains(&pressure) {
            *barrier.get_or_insert_with(|| {
                f64::from(self.points.get(self.functions.barrier, at[0], y, at[2]))
            })
        } else {
            0.0
        };
        2.0 * (noise + pressure)
    }
}
