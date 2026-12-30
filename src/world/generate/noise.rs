//! Natural terrain: continents and oceans, hills, mountains, rivers, caves, ores,
//! biomes, trees and plants.
//!
//! Inspired by how vanilla worlds look, but its own recipe: the same seed gives a
//! different world. Only integer hashes and basic float arithmetic are used, whose
//! results are the same on every platform.

use super::WorldGenerator;
use crate::data::{BlockId, BlockState, Prop, Value, block};
use crate::world::{Biome, Chunk, HEIGHT, MIN_Y, SEA_LEVEL};

/// Caves below this are filled with lava.
const LAVA_LEVEL: i32 = -54;
/// Side of the squares that hold at most one tree.
const TREE_CELL: i32 = 4;
/// How far leaves reach from the trunk.
const TREE_RADIUS: i32 = 2;
/// The cave noise is sampled every 4×8×4 blocks and interpolated between.
const STEP_Y: usize = 8;

pub struct Noise {
    seed: u32,
}

fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ h >> 16
}

fn hash(seed: u32, x: i32, y: i32, z: i32) -> u32 {
    let h = seed
        ^ (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77).rotate_left(11)
        ^ (z as u32).wrapping_mul(0xc2b2_ae3d).rotate_left(21);
    mix(h)
}

/// A small random sequence for one chunk's decorations.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9);
        mix(self.0)
    }

    fn below(&mut self, n: i32) -> i32 {
        ((self.next() as u64 * n as u64) >> 32) as i32
    }
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

/// Cell and position in it, for noise with cells of `scale` blocks.
fn cell(v: i32, scale: i32) -> (i32, f32) {
    (
        v.div_euclid(scale),
        v.rem_euclid(scale) as f32 / scale as f32,
    )
}

/// Gradient noise, about -1 to 1.
fn noise2(seed: u32, x: i32, z: i32, scale: i32) -> f32 {
    let ((cx, fx), (cz, fz)) = (cell(x, scale), cell(z, scale));
    let corner = |dx: i32, dz: i32| {
        let h = hash(seed, cx + dx, 0, cz + dz);
        let (x, z) = (fx - dx as f32, fz - dz as f32);
        // Eight directions, alternating between diagonals and axes.
        let (a, b) = match h >> 29 {
            0 => (x + z, 0.707),
            1 => (x - z, 0.707),
            2 => (z - x, 0.707),
            3 => (-x - z, 0.707),
            4 => (x, 1.0),
            5 => (-x, 1.0),
            6 => (z, 1.0),
            _ => (-z, 1.0),
        };
        a * b
    };
    let (u, v) = (fade(fx), fade(fz));
    let top = lerp(u, corner(0, 0), corner(1, 0));
    let bottom = lerp(u, corner(0, 1), corner(1, 1));
    lerp(v, top, bottom) * 1.5
}

/// Several octaves of [`noise2`], each half as large and half as strong.
fn fractal(seed: u32, x: i32, z: i32, scale: i32, octaves: u32) -> f32 {
    let (mut sum, mut total, mut weight) = (0.0, 0.0, 1.0);
    for o in 0..octaves {
        sum += weight * noise2(seed.wrapping_add(o * 7919), x, z, (scale >> o).max(1));
        total += weight;
        weight *= 0.5;
    }
    sum / total
}

fn noise3(seed: u32, p: [i32; 3], scale: [i32; 3]) -> f32 {
    let c: [(i32, f32); 3] = std::array::from_fn(|i| cell(p[i], scale[i]));
    let corner = |dx: i32, dy: i32, dz: i32| {
        let h = hash(seed, c[0].0 + dx, c[1].0 + dy, c[2].0 + dz);
        let (x, y, z) = (c[0].1 - dx as f32, c[1].1 - dy as f32, c[2].1 - dz as f32);
        // The twelve directions to the middle of a cube's edges.
        let h = h >> 28;
        let a = if h < 8 { x } else { y };
        let b = if h < 4 { y } else { z };
        (if h & 1 == 0 { a } else { -a }) + (if h & 2 == 0 { b } else { -b })
    };
    let (u, v, w) = (fade(c[0].1), fade(c[1].1), fade(c[2].1));
    let face = |dz| {
        let low = lerp(u, corner(0, 0, dz), corner(1, 0, dz));
        let high = lerp(u, corner(0, 1, dz), corner(1, 1, dz));
        lerp(v, low, high)
    };
    lerp(w, face(0), face(1))
}

/// 0 below `from`, 1 above `to`, straight in between.
fn ramp(v: f32, from: f32, to: f32) -> f32 {
    ((v - from) / (to - from)).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, Copy)]
struct Column {
    /// Y of the highest ground block.
    height: i32,
    biome: Biome,
    /// Caves may break through the ground here.
    open: bool,
}

#[derive(Clone, Copy)]
enum Tree {
    Round {
        log: BlockId,
        leaves: BlockId,
        height: i32,
    },
    Spruce {
        height: i32,
    },
    Cactus {
        height: i32,
    },
}

/// (ore, its deepslate form, veins per chunk, blocks per vein, lowest y, highest y)
type Ore = (BlockId, BlockId, i32, i32, i32, i32);

#[rustfmt::skip]
const ORES: [Ore; 14] = [
    (block::GRANITE, block::GRANITE, 3, 48, 0, 80),
    (block::DIORITE, block::DIORITE, 3, 48, 0, 80),
    (block::ANDESITE, block::ANDESITE, 3, 48, 0, 80),
    (block::DIRT, block::DIRT, 4, 28, 0, 160),
    (block::GRAVEL, block::GRAVEL, 5, 28, -60, 100),
    (block::STONE, block::TUFF, 3, 48, -60, 0),
    (block::COAL_ORE, block::DEEPSLATE_COAL_ORE, 14, 14, 0, 190),
    (block::COPPER_ORE, block::DEEPSLATE_COPPER_ORE, 9, 9, -16, 112),
    (block::IRON_ORE, block::DEEPSLATE_IRON_ORE, 14, 8, -60, 100),
    (block::GOLD_ORE, block::DEEPSLATE_GOLD_ORE, 4, 8, -60, 32),
    (block::REDSTONE_ORE, block::DEEPSLATE_REDSTONE_ORE, 7, 7, -62, 15),
    (block::LAPIS_ORE, block::DEEPSLATE_LAPIS_ORE, 3, 6, -60, 60),
    (block::DIAMOND_ORE, block::DEEPSLATE_DIAMOND_ORE, 5, 6, -62, 14),
    (block::EMERALD_ORE, block::DEEPSLATE_EMERALD_ORE, 0, 3, 80, 200),
];

/// The chunk being built, as plain states ordered by y, z, x.
struct Canvas {
    states: Vec<BlockState>,
    x: i32,
    z: i32,
}

impl Canvas {
    fn at(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let (x, z) = (x - self.x, z - self.z);
        let inside = (0..16).contains(&x) && (0..16).contains(&z);
        let y = y - MIN_Y;
        (inside && (0..HEIGHT).contains(&y)).then_some((y << 8 | z << 4 | x) as usize)
    }

    /// Changes the block at a world position if it is in this chunk and `ok` with it.
    fn put(&mut self, p: [i32; 3], s: BlockState, ok: impl Fn(BlockState) -> bool) {
        if let Some(i) = self.at(p[0], p[1], p[2])
            && let Some(old) = self.states.get_mut(i)
            && ok(*old)
        {
            *old = s;
        }
    }
}

impl Noise {
    pub fn new(seed: i64) -> Self {
        Self {
            seed: mix(seed as u32) ^ mix((seed >> 32) as u32 ^ 0x5bd1_e995),
        }
    }

    fn salt(&self, n: u32) -> u32 {
        self.seed.wrapping_add(n.wrapping_mul(0x9e37_79b9))
    }

    fn column(&self, x: i32, z: i32) -> Column {
        let land = fractal(self.salt(1), x, z, 640, 4) * 1.7 + 0.12;
        let rough = ramp(fractal(self.salt(2), x, z, 420, 2), -0.1, 0.35);
        let ridge = 1.0 - (fractal(self.salt(3), x, z, 300, 4) * 2.2).abs().min(1.0);
        let detail = fractal(self.salt(4), x, z, 56, 3);
        let temperature = fractal(self.salt(5), x, z, 900, 3) * 1.8;
        let humidity = fractal(self.salt(6), x, z, 700, 3) * 1.8;

        // From the deep sea over the shore to inland hills, then mountains.
        let inland = ramp(land, 0.1, 0.55);
        let mut height = 34.0
            + 24.0 * ramp(land, -0.55, -0.15)
            + 8.0 * ramp(land, -0.15, 0.05)
            + 10.0 * inland
            + detail * (3.0 + 8.0 * rough * inland);
        let mountain = inland * rough * ridge * ridge;
        height += mountain * 105.0;

        // Rivers follow the zero line of another noise, away from high ground.
        let bend = fractal(self.salt(7), x, z, 380, 3).abs();
        let river = (1.0 - ramp(bend, 0.012, 0.05)) * (1.0 - ramp(height, 84.0, 100.0));
        let mut wet = false;
        if land > -0.1 && river > 0.0 {
            let bed = SEA_LEVEL as f32 - 6.0;
            if height > bed {
                height = lerp(river, height, bed);
                wet = height < SEA_LEVEL as f32 - 1.0;
            }
        }

        let height = (height as i32).clamp(MIN_Y + 8, MIN_Y + HEIGHT - 40);
        let cold = temperature - (height - 90).max(0) as f32 / 90.0;
        let biome = if height < SEA_LEVEL - 1 {
            match () {
                () if wet && cold < -0.45 => Biome::FrozenRiver,
                () if wet => Biome::River,
                () if cold < -0.45 => Biome::ColdOcean,
                () if cold > 0.5 => Biome::WarmOcean,
                () => Biome::Ocean,
            }
        } else if height <= SEA_LEVEL + 1 && land < 0.12 {
            if cold < -0.45 {
                Biome::SnowyBeach
            } else {
                Biome::Beach
            }
        } else if height > 118 {
            if cold < 0.0 {
                Biome::SnowySlopes
            } else {
                Biome::StonyPeaks
            }
        } else if height > 98 {
            Biome::WindsweptHills
        } else if cold < -0.45 {
            if humidity > 0.05 {
                Biome::SnowyTaiga
            } else {
                Biome::SnowyPlains
            }
        } else if cold < -0.2 {
            Biome::Taiga
        } else if cold > 0.45 && humidity < 0.05 {
            Biome::Desert
        } else if cold > 0.35 {
            Biome::Savanna
        } else if humidity > 0.42 {
            Biome::DarkForest
        } else if humidity > 0.22 {
            Biome::BirchForest
        } else if humidity > -0.05 {
            Biome::Forest
        } else {
            Biome::Plains
        };
        let open = height > SEA_LEVEL + 2 && noise2(self.salt(8), x, z, 90) > 0.38;
        Column {
            height,
            biome,
            open,
        }
    }

    /// Stone, soil and water, with caves cut out.
    fn terrain(&self, c: &mut Canvas, columns: &[Column; 256]) {
        let highest = columns.iter().map(|c| c.height).max().unwrap_or(0);
        let levels = (highest - MIN_Y) as usize / STEP_Y + 2;
        // Per lattice point: how much rock there is; negative is a cave.
        let mut rock = vec![0f32; levels * 25];
        for (i, r) in rock.iter_mut().enumerate() {
            let p = [
                c.x + (i % 5) as i32 * 4,
                MIN_Y + (i / 25 * STEP_Y) as i32,
                c.z + (i / 5 % 5) as i32 * 4,
            ];
            let a = noise3(self.salt(9), p, [72, 48, 72]);
            let b = noise3(self.salt(10), p, [72, 48, 72]);
            let hall = noise3(self.salt(11), p, [110, 56, 110]);
            // Long tunnels where both are near zero, and halls deep down.
            let deep = ramp(40.0 - p[1] as f32, 0.0, 80.0) * 0.1;
            *r = (a * a + b * b - 0.0065).min((0.52 - deep - hall) * 0.2);
        }

        let water = block::WATER.state();
        let (stone, slate) = (block::STONE.state(), block::DEEPSLATE.state());
        for (i, col) in columns.iter().enumerate() {
            let (x, z) = (i % 16, i / 16);
            let (wx, wz) = (c.x + x as i32, c.z + z as i32);
            let h = col.height;
            let r = hash(self.salt(12), wx, 0, wz);
            let bedrock = 1 + (r % 4) as i32;
            let slate_to = (r >> 8) as i32 % 8;
            let (top, under) = col.biome.soil(h, r >> 16);
            let soil = 3 + (r >> 24) as i32 % 2;
            let roof = if col.open { h } else { h - 7 };
            let (gx, gz) = (x / 4, z / 4);
            let (tx, tz) = ((x % 4) as f32 / 4.0, (z % 4) as f32 / 4.0);
            let edge = |level: usize| {
                let g = |dx, dz| rock[level * 25 + (gz + dz) * 5 + gx + dx];
                lerp(tz, lerp(tx, g(0, 0), g(1, 0)), lerp(tx, g(0, 1), g(1, 1)))
            };
            let mut at = (usize::MAX, 0.0, 0.0);
            for y in MIN_Y..=h.max(SEA_LEVEL - 1) {
                let up = (y - MIN_Y) as usize;
                let state = if y > h {
                    if y == SEA_LEVEL - 1 && col.biome.freezes() {
                        block::ICE.state()
                    } else {
                        water
                    }
                } else if up < bedrock as usize {
                    block::BEDROCK.state()
                } else {
                    let level = up / STEP_Y;
                    if at.0 != level {
                        at = (level, edge(level), edge(level + 1));
                    }
                    let t = (up % STEP_Y) as f32 / STEP_Y as f32;
                    if y <= roof && lerp(t, at.1, at.2) < 0.0 {
                        if y <= LAVA_LEVEL {
                            block::LAVA.state()
                        } else {
                            continue;
                        }
                    } else if y == h {
                        top
                    } else if y > h - soil {
                        under
                    } else if y < slate_to {
                        slate
                    } else {
                        stone
                    }
                };
                c.states[up << 8 | i] = state;
            }
        }
    }

    fn ores(&self, c: &mut Canvas) {
        let mut rng = Rng(hash(self.salt(13), c.x, 0, c.z));
        let (stone, slate) = (block::STONE.state(), block::DEEPSLATE.state());
        for (ore, deep, veins, size, from, to) in ORES {
            // Emeralds only in some chunks, one vein each.
            let veins = if veins == 0 { rng.below(3) / 2 } else { veins };
            for _ in 0..veins {
                let mut p = [
                    c.x + rng.below(16),
                    from + rng.below(to - from),
                    c.z + rng.below(16),
                ];
                for _ in 0..size {
                    for (from, to) in [(stone, ore), (slate, deep)] {
                        c.put(p, to.state(), |s| s == from);
                    }
                    // Around the middle of the vein, at most a step away each time.
                    let r = rng.next();
                    let axis = (r % 3) as usize;
                    p[axis] += if r & 8 == 0 { 1 } else { -1 };
                }
            }
        }
    }

    /// The tree of a cell, if it has one: where it stands and what it is.
    fn tree(&self, cx: i32, cz: i32) -> Option<([i32; 3], Tree)> {
        let r = hash(self.salt(14), cx, 0, cz);
        let x = cx * TREE_CELL + (r & 3) as i32;
        let z = cz * TREE_CELL + (r >> 2 & 3) as i32;
        // Most cells are ruled out before their column is worked out.
        let luck = (r >> 4) % 1000;
        if luck >= Biome::MOST_TREES {
            return None;
        }
        let col = self.column(x, z);
        if luck >= col.biome.trees() || col.open || col.height < SEA_LEVEL {
            return None;
        }
        let extra = (r >> 20) as i32;
        let round = |log, leaves, height| Tree::Round {
            log,
            leaves,
            height,
        };
        let oak = round(block::OAK_LOG, block::OAK_LEAVES, 4 + extra % 3);
        let birch = round(block::BIRCH_LOG, block::BIRCH_LEAVES, 5 + extra % 3);
        let tree = match col.biome {
            Biome::Desert => Tree::Cactus {
                height: 1 + extra % 3,
            },
            Biome::Taiga | Biome::SnowyTaiga | Biome::SnowyPlains | Biome::WindsweptHills => {
                Tree::Spruce {
                    height: 6 + extra % 4,
                }
            }
            Biome::BirchForest => birch,
            Biome::Forest if extra & 3 == 0 => birch,
            Biome::DarkForest => round(block::DARK_OAK_LOG, block::DARK_OAK_LEAVES, 5 + extra % 3),
            Biome::Savanna => round(block::ACACIA_LOG, block::ACACIA_LEAVES, 5 + extra % 2),
            _ => oak,
        };
        Some(([x, col.height + 1, z], tree))
    }

    fn trees(&self, c: &mut Canvas) {
        let cells = |from: i32| {
            (from - TREE_RADIUS).div_euclid(TREE_CELL)
                ..=(from + 15 + TREE_RADIUS).div_euclid(TREE_CELL)
        };
        for cz in cells(c.z) {
            for cx in cells(c.x) {
                if let Some((at, tree)) = self.tree(cx, cz) {
                    grow(c, at, tree);
                }
            }
        }
    }

    /// Grass, flowers and snow on the ground that is left.
    fn plants(&self, c: &mut Canvas, columns: &[Column; 256]) {
        for (i, col) in columns.iter().enumerate() {
            let (x, z) = (c.x + i as i32 % 16, c.z + i as i32 / 16);
            let up = (col.height - MIN_Y) as usize;
            let ground = c.states[up << 8 | i];
            if col.height < SEA_LEVEL - 1 || !ground.sturdy_top() {
                continue;
            }
            let r = hash(self.salt(15), x, 0, z);
            let (grass, sand) = (block::GRASS_BLOCK.state(), block::SAND.state());
            let above = [x, col.height + 1, z];
            if col.biome.snows(col.height) {
                let layer = block::SNOW.state();
                c.put(above, layer, BlockState::is_air);
                if ground == grass && c.states[(up + 1) << 8 | i] == layer {
                    c.states[up << 8 | i] = grass.with(Prop::Snowy, Value::True);
                }
                continue;
            }
            let plant = if ground == sand {
                match r % 100 {
                    0 if col.biome == Biome::Desert => block::DEAD_BUSH,
                    _ => continue,
                }
            } else if ground == grass {
                match r % 200 {
                    0 => block::DANDELION,
                    1 => block::POPPY,
                    2 => block::OXEYE_DAISY,
                    3 if col.biome == Biome::Forest => block::LILY_OF_THE_VALLEY,
                    n if n < col.biome.grass() => {
                        if col.biome == Biome::Taiga && r & 1024 == 0 {
                            block::FERN
                        } else {
                            block::SHORT_GRASS
                        }
                    }
                    _ => continue,
                }
            } else {
                continue;
            };
            c.put(above, plant.state(), BlockState::is_air);
        }
    }
}

fn grow(c: &mut Canvas, [x, y, z]: [i32; 3], tree: Tree) {
    let soft = |s: BlockState| !s.blocks_motion().1;
    let mut disc = |y: i32, r: i32, leaves: BlockId| {
        for dx in -r..=r {
            for dz in -r..=r {
                // Without the corners.
                if dx.abs() + dz.abs() < 2 * r.max(1) {
                    c.put([x + dx, y, z + dz], leaves.state(), BlockState::is_air);
                }
            }
        }
    };
    let (log, height) = match tree {
        Tree::Cactus { height } => (block::CACTUS, height),
        Tree::Round {
            log,
            leaves,
            height,
        } => {
            for (dy, r) in [(-2, 2), (-1, 2), (0, 1), (1, 1)] {
                disc(y + height - 1 + dy, r, leaves);
            }
            (log, height)
        }
        Tree::Spruce { height } => {
            disc(y + height, 0, block::SPRUCE_LEAVES);
            for dy in 2..height {
                let r = 1 + (height - dy) % 2;
                disc(y + dy, r, block::SPRUCE_LEAVES);
            }
            (block::SPRUCE_LOG, height)
        }
    };
    if !matches!(tree, Tree::Cactus { .. }) {
        let grass = block::GRASS_BLOCK.state();
        c.put([x, y - 1, z], block::DIRT.state(), |s| s == grass);
    }
    for dy in 0..height {
        c.put([x, y + dy, z], log.state(), soft);
    }
}

impl Biome {
    /// The top block and what is under it.
    fn soil(self, height: i32, r: u32) -> (BlockState, BlockState) {
        let (dirt, sand) = (block::DIRT.state(), block::SAND.state());
        let (stone, gravel) = (block::STONE.state(), block::GRAVEL.state());
        match self {
            Biome::Desert => (sand, block::SANDSTONE.state()),
            Biome::Beach | Biome::SnowyBeach | Biome::WarmOcean => (sand, sand),
            Biome::Ocean | Biome::ColdOcean if height < 48 => (gravel, gravel),
            Biome::Ocean | Biome::ColdOcean | Biome::River | Biome::FrozenRiver => {
                if height > 55 && r & 7 != 0 {
                    (sand, sand)
                } else {
                    (dirt, dirt)
                }
            }
            Biome::StonyPeaks => (stone, stone),
            Biome::SnowySlopes => (block::SNOW_BLOCK.state(), stone),
            // Bare rock shows more and more on the way up.
            Biome::WindsweptHills if height - 98 > (r % 20) as i32 => (stone, stone),
            _ if height < SEA_LEVEL - 1 => (dirt, dirt),
            _ => (block::GRASS_BLOCK.state(), dirt),
        }
    }

    fn snows(self, height: i32) -> bool {
        matches!(
            self,
            Biome::SnowyPlains | Biome::SnowyTaiga | Biome::SnowyBeach | Biome::FrozenRiver
        ) || self == Biome::WindsweptHills && height > 110
    }

    fn freezes(self) -> bool {
        matches!(self, Biome::FrozenRiver | Biome::SnowyBeach)
    }

    /// The highest value [`Self::trees`] gives.
    const MOST_TREES: u32 = 550;

    /// How many of 1000 cells of [`TREE_CELL`] blocks have a tree.
    fn trees(self) -> u32 {
        match self {
            Biome::DarkForest => Self::MOST_TREES,
            Biome::Forest | Biome::BirchForest => 260,
            Biome::Taiga | Biome::SnowyTaiga => 220,
            Biome::Savanna => 25,
            Biome::WindsweptHills => 30,
            Biome::Desert => 20,
            Biome::Plains | Biome::SnowyPlains => 6,
            _ => 0,
        }
    }

    /// How many of 200 grass blocks have a plant on them.
    fn grass(self) -> u32 {
        match self {
            Biome::Plains | Biome::Savanna => 50,
            Biome::Taiga | Biome::Forest | Biome::BirchForest => 22,
            _ => 12,
        }
    }
}

impl WorldGenerator for Noise {
    fn generate(&self, x: i32, z: i32) -> Chunk {
        // Far outside what a client can reach, positions wrap instead of overflowing.
        let (x, z) = (x.wrapping_mul(16), z.wrapping_mul(16));
        let columns: Box<[Column; 256]> = Box::new(std::array::from_fn(|i| {
            self.column(x + i as i32 % 16, z + i as i32 / 16)
        }));
        // Only as high as anything can reach: trees and snow need a little above.
        let highest = columns.iter().map(|c| c.height).max().unwrap_or(0);
        let layers = highest.max(SEA_LEVEL) - MIN_Y + 32;
        let layers = ((layers + 15) / 16 * 16).min(HEIGHT);
        let mut c = Canvas {
            states: vec![BlockState::AIR; layers as usize * 256],
            x,
            z,
        };
        self.terrain(&mut c, &columns);
        self.ores(&mut c);
        self.trees(&mut c);
        self.plants(&mut c, &columns);
        let biomes = std::array::from_fn(|i| columns[(i / 4 * 4 + 2) * 16 + i % 4 * 4 + 2].biome);
        Chunk::from_states(&c.states, biomes)
    }

    /// The nearest dry, tree-free ground around the origin.
    fn spawn_column(&self) -> (i32, i32) {
        let far = |ring: i32| {
            let side = -ring..=ring;
            side.clone()
                .flat_map(move |x| side.clone().map(move |z| (x, z)))
                .filter(move |(x, z)| x.abs().max(z.abs()) == ring)
        };
        (0..64)
            .flat_map(far)
            .map(|(x, z)| (x * 24 + 8, z * 24 + 8))
            .find(|&(x, z)| {
                let c = self.column(x, z);
                let cell = |v: i32, d: i32| v.div_euclid(TREE_CELL) + d;
                let clear = (-1..=1)
                    .all(|dx| (-1..=1).all(|dz| self.tree(cell(x, dx), cell(z, dz)).is_none()));
                c.height > SEA_LEVEL && c.height < 98 && !c.open && clear
            })
            .unwrap_or((8, 8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// FNV-1a over every block and biome.
    fn digest(c: &Chunk) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut add = |v: u16| h = (h ^ v as u64).wrapping_mul(0x100_0000_01b3);
        for s in &c.sections {
            s.for_each(|_, b| add(b.0));
        }
        c.biomes.iter().for_each(|b| add(*b as u16));
        h
    }

    #[test]
    fn same_seed_same_world() {
        let (a, b) = (Noise::new(42), Noise::new(42));
        for (x, z) in [(0, 0), (-3, 7), (1000, -1000), (i32::MAX, i32::MIN)] {
            assert_eq!(a.generate(x, z), b.generate(x, z));
        }
        assert_ne!(
            digest(&a.generate(0, 0)),
            digest(&Noise::new(43).generate(0, 0))
        );
        assert_ne!(
            digest(&Noise::new(1).generate(0, 0)),
            digest(&Noise::new(1 << 32).generate(0, 0)),
            "all 64 bits of the seed count"
        );
        assert_eq!(a.spawn_column(), b.spawn_column());
    }

    #[test]
    fn worlds_have_what_a_world_needs() {
        let mut biomes = HashSet::new();
        let (mut land, mut sea, mut caves) = (0, 0, 0);
        let mut found = HashSet::new();
        for seed in 0..3 {
            let g = Noise::new(seed);
            for i in 0..40 {
                let (x, z) = (i * 23 - 400, i * 37 % 211 - 100);
                let c = g.generate(x, z);
                biomes.extend(c.biomes);
                let top = c.surface(8, 8);
                assert!(
                    (MIN_Y + 8..MIN_Y + HEIGHT).contains(&top),
                    "surface at {top}"
                );
                assert_eq!(c.get(8, MIN_Y, 8).block(), block::BEDROCK);
                match c.get(8, SEA_LEVEL - 1, 8).has_water() {
                    true => sea += 1,
                    false => land += 1,
                }
                caves += (MIN_Y..40).filter(|&y| c.get(8, y, 8).is_air()).count();
                for s in &c.sections {
                    s.for_each(|_, b| {
                        found.insert(b.block());
                    });
                }
            }
        }
        assert!(land > 40 && sea > 10, "{land} land, {sea} sea");
        assert!(caves > 200, "{caves} cave blocks");
        assert!(biomes.len() >= 8, "{biomes:?}");
        for b in [
            block::COAL_ORE,
            block::IRON_ORE,
            block::DEEPSLATE_DIAMOND_ORE,
            block::GRASS_BLOCK,
            block::SAND,
            block::LAVA,
            block::OAK_LOG,
            block::SHORT_GRASS,
        ] {
            assert!(found.contains(&b), "no {b:?} anywhere");
        }
    }

    #[test]
    fn trees_cross_chunk_borders() {
        // Leaves at the edge of a chunk continue in the next one.
        let g = Noise::new(5);
        let leaves = |s: BlockState| s.get(Prop::Persistent).is_some();
        let mut joined = 0;
        for x in 0..40 {
            // Spread over several biomes.
            let (x, z) = (x * 11, x * 7);
            let (a, b) = (g.generate(x, z), g.generate(x + 1, z));
            for y in SEA_LEVEL..140 {
                for z in 0..16 {
                    joined += (leaves(a.get(15, y, z)) && leaves(b.get(0, y, z))) as u32;
                }
            }
        }
        assert!(joined > 10, "{joined}");
    }

    #[test]
    fn spawn_is_on_dry_land() {
        for seed in 0..20 {
            let g = Noise::new(seed);
            let (x, z) = g.spawn_column();
            let c = g.generate(x >> 4, z >> 4);
            let (x, z) = ((x & 15) as usize, (z & 15) as usize);
            let y = c.surface(x, z);
            assert!(y > SEA_LEVEL, "seed {seed}: {y}");
            assert!(!c.get(x, y, z).has_fluid());
        }
    }
}
