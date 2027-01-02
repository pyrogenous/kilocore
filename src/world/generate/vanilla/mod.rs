//! The terrain of vanilla worlds: the same seed gives the same ground, caves, water
//! and biomes as the game's newest version.
//!
//! The steps are the game's: biomes, then a noise that says where stone is, then the
//! surface, then caves. All numbers are in the game's own data, which `kilotools
//! datagen` packs into `overworld.bin`; this is an implementation of its own of what
//! the numbers mean.

mod aquifer;
mod blocks;
mod cache;
mod carve;
mod cave;
mod choice;
mod climate;
mod density;
mod features;
mod ground;
mod ice;
mod noise;
mod places;
mod plants;
mod random;
mod region;
mod structures;
mod surface;
mod tree;

pub use structures::{block_named, state_of};

use super::{Parts, WorldGenerator};
use crate::data::{BlockState, block};
use crate::world::{Biome, BlockPos, Chunk, ChunkPos, HEIGHT, MIN_Y, SEA_LEVEL};
use blocks::Facts;
use cache::Cache;
use climate::Traits;
use density::{Graph, Id, Sampler, Volume};
use features::Features;
use noise::Noise;
use random::{Dice, Positional, Xoroshiro};
use region::{Ground, Growth, Region};
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use structures::{Beard, Land, Structures};

static DATA: &[u8] = include_bytes!("overworld.bin");

struct Vanilla {
    seed: i64,
    graph: Graph,
    density: Id,
    /// Temperature, humidity, continents, erosion, depth, ridges.
    climate: [Id; 6],
    fluids: aquifer::Functions,
    fluid_random: Positional,
    biomes: climate::Biomes,
    traits: Vec<Traits>,
    surface: surface::Surface,
    carvers: Vec<carve::Carver>,
    facts: Facts,
    features: Features,
    geode_noise: Noise,
    /// For the few choices of a chunk that are not part of its features.
    coins: Positional,
    /// Players appear where one of these fits: ranges in the order of `climate`.
    spawn_climates: Vec<[[i32; 2]; 6]>,
    grounds: Cache<Ground>,
    growths: Cache<Growth>,
    parts: Parts,
    structures: Option<Structures>,
    /// The highest solid blocks of 4×4 columns, by z and x; only structures ask.
    tops: Cache<[i32; 16]>,
}

/// How often the ground of a chunk was made.
#[cfg(test)]
static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The step of the game's generation in which structures are built.
const STRUCTURES: usize = 4;

/// How many chunks are remembered as the neighbours of others, at most. Land is made in
/// rings around a player, and about five of them are needed at once: 1,400 chunks at a
/// view distance of 32. With too few, most land is made again and again. Chunks leave
/// when all their neighbours are done, so a smaller view never comes near this.
const REMEMBERED: usize = 4096;
const REMEMBERED_TOPS: usize = 4096;

/// The blocks of a chunk while it is being made, column after column.
pub struct Blocks {
    states: Vec<BlockState>,
    /// The highest block that is not air, in each column.
    heights: [i32; 256],
}

impl Blocks {
    fn new() -> Self {
        Self {
            states: vec![BlockState::AIR; (256 * HEIGHT) as usize],
            heights: [MIN_Y - 1; 256],
        }
    }

    fn index(x: usize, y: i32, z: usize) -> Option<usize> {
        let y = usize::try_from(y - MIN_Y)
            .ok()
            .filter(|y| *y < HEIGHT as usize)?;
        Some((z * 16 + x) * HEIGHT as usize + y)
    }

    fn get(&self, x: usize, y: i32, z: usize) -> BlockState {
        Self::index(x, y, z).map_or(BlockState::AIR, |i| self.states[i])
    }

    fn set(&mut self, x: usize, y: i32, z: usize, state: BlockState) {
        let Some(i) = Self::index(x, y, z) else {
            return;
        };
        self.states[i] = state;
        let height = self.heights[z * 16 + x];
        if y > height && !state.is_air() {
            self.heights[z * 16 + x] = y;
        } else if y == height && state.is_air() {
            let below = (MIN_Y..y).rev();
            self.heights[z * 16 + x] = below
                .into_iter()
                .find(|&y| !self.get(x, y, z).is_air())
                .unwrap_or(MIN_Y - 1);
        }
    }

    fn height(&self, x: usize, z: usize) -> i32 {
        self.heights[z * 16 + x]
    }
}

/// Cells of biomes from the bottom to the top of the world.
const CELLS_UP: usize = (HEIGHT / 4) as usize;

/// The biomes of a chunk and one cell around it.
pub struct Map<'a> {
    generator: &'a Vanilla,
    /// The first cell.
    min: [i32; 2],
    /// By z, x and y.
    cells: Vec<Biome>,
}

impl Map<'_> {
    const SIDE: usize = 6;

    fn cell(&self, x: i32, y: i32, z: i32) -> Biome {
        let y = (y - MIN_Y / 4).clamp(0, CELLS_UP as i32 - 1) as usize;
        let (x, z) = ((x - self.min[0]) as usize, (z - self.min[1]) as usize);
        self.cells[(z * Self::SIDE + x) * CELLS_UP + y]
    }

    /// The biome of a block in the chunk.
    fn biome(&self, x: i32, y: i32, z: i32) -> Biome {
        // The ragged borders only matter where there are any.
        let [cx, cy, cz] = [x, y, z].map(|v| (v - 2) >> 2);
        let first = self.cell(cx, cy, cz);
        let near = (1..8).map(|i| self.cell(cx + (i >> 2), cy + (i >> 1 & 1), cz + (i & 1)));
        if near.into_iter().all(|b| b == first) {
            return first;
        }
        let [x, y, z] = self.generator.biomes.cell_of(x, y, z);
        self.cell(x, y, z)
    }

    fn traits(&self, biome: Biome) -> &Traits {
        &self.generator.traits[biome.0 as usize]
    }

    /// The chunk's own cells, by section.
    #[cfg(test)]
    fn sections(&self) -> [crate::world::Biomes; crate::world::SECTIONS] {
        std::array::from_fn(|s| {
            let cells: [Biome; 64] = std::array::from_fn(|i| {
                let (x, z, y) = (i % 4, i / 4 % 4, i / 16);
                self.cells[((z + 1) * Self::SIDE + x + 1) * CELLS_UP + s * 4 + y]
            });
            cells.into()
        })
    }
}

impl Vanilla {
    #[cfg(test)]
    pub fn new(seed: i64) -> Self {
        Self::of_parts(seed, Parts::default())
    }

    pub fn of_parts(seed: i64, parts: Parts) -> Self {
        let data = miniz_oxide::inflate::decompress_to_vec_zlib(DATA).expect("intact data");
        let data: Value = serde_json::from_slice(&data).expect("valid data");
        let settings = &data["settings"];
        let random = Xoroshiro::new(seed).fork();
        let mut functions =
            density::Builder::new(&data["density_function"], &data["noise"], random);
        let router = &settings["noise_router"];
        let mut of = |v: &Value| functions.function(v);
        let fluids = &settings["aquifers"];
        let fluids = aquifer::Functions {
            barrier: of(&fluids["barrier"]),
            floodedness: of(&fluids["fluid_level_floodedness"]),
            spread: of(&fluids["fluid_level_spread"]),
            lava: of(&fluids["lava"]),
            exclusion: of(&fluids["exclusion"]),
            surface: of(&fluids["surface_level"]),
        };
        let density = of(&router["final_density"]);
        let climate_names = [
            "temperature",
            "vegetation",
            "continents",
            "erosion",
            "depth",
            "ridges",
        ];
        let climate = climate_names.map(|k| of(&router[k]));
        let preliminary = of(&router["chunk_surface_level"]);
        let surface = surface::Builder::new(
            &data["material_rule"],
            &data["material_condition"],
            &data["noise"],
            random,
            &mut of,
        )
        .build(&settings["material_rule"], preliminary);
        let carvers = ["cave", "cave_extra_underground", "canyon"];
        let traits = (0..)
            .map(Biome)
            .take_while(|b| b.exists())
            .map(|b| Traits::new(&data["biome"][density::short(b.name())]));
        let facts = Facts::new(&data["block_tag"], &data["states"]);
        let mut order = Vec::new();
        for entry in data["climate"].as_array().into_iter().flatten() {
            let biome = entry[0].as_str().and_then(Biome::by_name);
            if let Some(b) = biome.filter(|b| !order.contains(b)) {
                order.push(b);
            }
        }
        let spawn_climates = settings["spawn_target"].as_array().into_iter().flatten();
        let spawn_climates = spawn_climates.map(|target| {
            climate_names.map(|name| {
                let end = |i: usize, or: f32| {
                    let v = target[format!("minecraft:overworld/{name}")][i].as_f64();
                    climate::quantize(v.map_or(or, |v| v as f32))
                };
                [end(0, -100.0), end(1, 100.0)]
            })
        });
        Self {
            spawn_climates: spawn_climates.collect(),
            grounds: Cache::new(REMEMBERED, 9 + 1),
            growths: Cache::new(REMEMBERED, 9),
            tops: Cache::new(REMEMBERED_TOPS, u32::MAX),
            features: Features::new(&data, &facts, &order),
            structures: (parts.structures.clone()).map(|pack| Structures::new(seed, pack)),
            parts,
            facts,
            geode_noise: ground::geode_noise(seed),
            coins: random.named("minecraft:worldgen_region_random").fork(),
            seed,
            density,
            climate,
            fluids,
            fluid_random: random.named("minecraft:aquifer").fork(),
            biomes: climate::Biomes::new(&data["climate"], seed),
            traits: traits.collect(),
            surface,
            carvers: carvers
                .iter()
                .map(|c| carve::Carver::new(&data["carver"][c]))
                .collect(),
            graph: functions.finish(),
        }
    }

    fn map(&self, x: i32, z: i32) -> Map<'_> {
        let volume = Volume {
            min: [x * 16 - 4, MIN_Y, z * 16 - 4],
            step: [4; 3],
            size: [Map::SIDE, CELLS_UP, Map::SIDE],
        };
        let mut sampler = Sampler::new(&self.graph);
        let values = self.climate.map(|id| sampler.volume(id, volume));
        let mut cells = Vec::with_capacity(volume.len());
        let mut last = climate::Last::default();
        for z in 0..Map::SIDE {
            for x in 0..Map::SIDE {
                for y in 0..CELLS_UP {
                    let at = std::array::from_fn(|i| {
                        values
                            .get(i)
                            .map_or(0, |v| climate::quantize(v.get(x, y, z)))
                    });
                    cells.push(self.biomes.find(&at, &mut last));
                }
            }
        }
        Map {
            generator: self,
            min: [x * 4 - 1, z * 4 - 1],
            cells,
        }
    }

    /// Stone, water, lava and air.
    fn fill(
        &self,
        mut sampler: Sampler,
        volume: Volume,
        aquifer: &mut aquifer::Aquifer,
        beard: &Beard,
    ) -> Blocks {
        // Above this there is only air or the sea.
        let solid = sampler.solid_part(self.density, volume) as i32;
        let solid = solid.max((aquifer.top() + 8 - MIN_Y) & !7);
        let solid = solid.max((beard.top().max(MIN_Y) + 8 - MIN_Y) & !7);
        let solid = solid.min(HEIGHT);
        let lower = Volume {
            size: [volume.size[0], solid as usize, volume.size[2]],
            ..volume
        };
        let mut sampler = sampler.of_parts(lower);
        let mut blocks = Blocks::new();
        let stone = block::STONE.state();
        for part in (0..16).step_by(4) {
            sampler.next_part();
            let strip = Volume {
                min: [lower.min[0], MIN_Y, lower.min[2] + part as i32],
                size: [lower.size[0], lower.size[1], 4],
                ..lower
            };
            let density = sampler.volume(self.density, strip);
            for (z, x) in (0..4).flat_map(|z| (0..16).map(move |x| (z, x))) {
                let (block_x, block_z) = (strip.min[0] + x as i32, strip.min[2] + z as i32);
                let column = density.column(x, z);
                let z = part + z;
                for y in MIN_Y + solid..SEA_LEVEL {
                    blocks.set(x, y, z, block::WATER.state());
                }
                let shaped = |i: usize, d: f32| {
                    if beard.is_empty() {
                        return d;
                    }
                    d + beard.at(block_x, MIN_Y + i as i32, block_z)
                };
                // Without caves, everything below the surface is solid.
                let closed = if self.parts.no_caves {
                    let all = column.iter().enumerate();
                    all.rev().find(|(i, d)| shaped(*i, **d) > 0.0).map(|f| f.0)
                } else {
                    None
                };
                for (i, d) in column.iter().enumerate() {
                    let y = MIN_Y + i as i32;
                    let d = shaped(i, *d);
                    let state = if d > 0.0 || closed.is_some_and(|top| i < top) {
                        Some(stone)
                    } else {
                        aquifer.block(block_x, y, block_z, f64::from(d))
                    };
                    let state = state.unwrap_or(stone);
                    if !state.is_air() {
                        blocks.set(x, y, z, state);
                    }
                }
            }
        }
        blocks
    }

    /// The highest solid block of a column as it is before anything else is done to it.
    fn top(&self, x: i32, z: i32) -> i32 {
        let tops = self.tops.get((x >> 2, z >> 2), || {
            let volume = Volume {
                min: [x & !3, MIN_Y, z & !3],
                step: [1; 3],
                size: [4, HEIGHT as usize, 4],
            };
            let mut sampler = Sampler::new(&self.graph);
            let solid = sampler.solid_part(self.density, volume).max(8);
            let lower = Volume {
                size: [4, solid, 4],
                ..volume
            };
            let density = sampler.volume(self.density, lower);
            std::array::from_fn(|i| {
                let top = density.column(i % 4, i / 4).iter().rposition(|d| *d > 0.0);
                top.map_or(MIN_Y - 1, |y| y as i32 + MIN_Y)
            })
        });
        tops[((z & 3) * 4 + (x & 3)) as usize]
    }

    fn biome_at(&self, [x, y, z]: [i32; 3]) -> Biome {
        let mut points = density::Points::new(&self.graph);
        let at = std::array::from_fn(|i| {
            self.climate.get(i).map_or(0, |id| {
                climate::quantize(points.get(*id, x & !3, y & !3, z & !3))
            })
        });
        self.biomes.find(&at, &mut climate::Last::default())
    }

    /// The structures around a chunk.
    fn structures_near(&self, at: ChunkPos) -> Vec<Arc<structures::Start>> {
        let Some(structures) = &self.structures else {
            return Vec::new();
        };
        let land = Land {
            surface: &|x, z| (self.top(x, z) + 1).max(SEA_LEVEL),
            floor: &|x, z| self.top(x, z) + 1,
            biome: &|p| self.biome_at(p),
        };
        structures.near(at, &land)
    }

    /// The ground; `seen` is called after each step.
    fn make(&self, x: i32, z: i32, mut seen: impl FnMut(&Blocks)) -> Ground {
        let map = self.map(x, z);
        let volume = Volume {
            min: [x * 16, MIN_Y, z * 16],
            step: [1; 3],
            size: [16, HEIGHT as usize, 16],
        };
        let mut aquifer = aquifer::Aquifer::new(
            &self.graph,
            &self.fluids,
            self.fluid_random,
            volume.min,
            volume.size.map(|s| s as i32),
        );
        let starts = self.structures_near((x, z));
        let mut beard = Beard::default();
        for start in &starts {
            start.press((x, z), &mut beard);
        }
        let sampler = Sampler::new(&self.graph);
        let mut blocks = self.fill(sampler, volume, &mut aquifer, &beard);
        seen(&blocks);
        let mut place = surface::Place::new(&self.surface, &self.graph, &map, volume);
        self.surface.build(&mut place, &mut blocks);
        seen(&blocks);
        if !self.parts.no_caves {
            carve::carve(
                &self.carvers,
                self.seed,
                [x, z],
                &mut blocks,
                &mut aquifer,
                &mut place,
            );
        }
        seen(&blocks);
        let extras = match &self.structures {
            Some(s) if !starts.is_empty() => s.build((x, z), &starts, &mut blocks),
            _ => Default::default(),
        };
        let cells = (0..16).flat_map(|i| {
            let first = ((i / 4 + 1) * Map::SIDE + i % 4 + 1) * CELLS_UP;
            &map.cells[first..][..CELLS_UP]
        });
        let cells = cells.copied().collect();
        let mut ground = Ground::new(&self.facts, &blocks.states, blocks.heights, cells);
        ground.extras = extras;
        ground
    }

    /// The chunk and its neighbours with what grows from the chunk.
    fn decorated<T>(&self, x: i32, z: i32, then: impl FnOnce(Region) -> T) -> T {
        let ground = std::array::from_fn(|i| {
            let i = i as i32;
            self.ground((x + i % 3 - 1, z + i / 3 - 1))
        });
        let cell_of = |x, y, z| self.biomes.cell_of(x, y, z);
        let coins = self.coins.at(x * 16, 0, z * 16);
        let mut region = Region::new(
            &self.facts,
            [x, z],
            ground,
            &self.geode_noise,
            coins,
            &cell_of,
        );
        let wanted = |step: usize| match step {
            features::ORES => !self.parts.no_ores,
            features::PLANTS => !self.parts.no_plants,
            _ => true,
        };
        let (mut dice, own) = Dice::for_chunk(self.seed, x * 16, z * 16);
        dice.start_feature(own, 0, STRUCTURES);
        for start in self.structures_near((x, z)) {
            for (name, at) in start.plants((x, z)) {
                self.features
                    .place_in_structure(name, &mut region, &mut dice, at);
            }
        }
        self.features
            .decorate(self.seed, &mut region, &self.traits, wanted);
        then(region)
    }

    fn ground(&self, at: ChunkPos) -> Arc<Ground> {
        self.grounds.get(at, || {
            #[cfg(test)]
            MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.make(at.0, at.1, |_| ())
        })
    }

    fn growth(&self, at: ChunkPos) -> Arc<Growth> {
        let make = || self.decorated(at.0, at.1, |region| region.changes());
        self.growths.get(at, make)
    }

    /// The blocks of the finished chunk, column after column.
    fn states(&self, x: i32, z: i32) -> (Arc<Ground>, Vec<BlockState>) {
        let growth = std::array::from_fn(|i| {
            let i = i as i32;
            self.growth((x + i % 3 - 1, z + i / 3 - 1))
        });
        let mut states = vec![BlockState::AIR; 256 * HEIGHT as usize];
        let ground = self.ground((x, z));
        ground.unpack(&mut states, 16);
        region::merge(&self.facts, &mut states, &growth);
        (ground, states)
    }

    /// Where the climate is right for players to appear.
    fn origin(&self) -> ChunkPos {
        let mut sampler = density::Points::new(&self.graph);
        let mut fitness = |x: i32, z: i32| {
            let at = self.climate.map(|id| sampler.get(id, x & !3, 0, z & !3));
            let boxes = self.spawn_climates.iter().map(|ranges| {
                let away = ranges.iter().zip(&at).map(|([min, max], v)| {
                    let v = climate::quantize(*v);
                    i64::from((v - max).max(min - v).max(0)).pow(2)
                });
                away.sum::<i64>()
            });
            let far = i64::from(x).pow(2) + i64::from(z).pow(2);
            boxes.min().unwrap_or(0) * 2048 * 2048 + far
        };
        let mut best = (fitness(0, 0), 0, 0);
        for (reach, step) in [(2048.0f32, 512.0f32), (512.0, 32.0)] {
            let (mut angle, mut radius) = (0.0f32, step);
            let (_, x, z) = best;
            while radius <= reach {
                let [sin, cos] = [f64::from(angle).sin(), f64::from(angle).cos()];
                let x = x + (sin * f64::from(radius)) as i32;
                let z = z + (cos * f64::from(radius)) as i32;
                let found = fitness(x, z);
                if found < best.0 {
                    best = (found, x, z);
                }
                angle += step / radius;
                if f64::from(angle) > std::f64::consts::TAU {
                    angle = 0.0;
                    radius += step;
                }
            }
        }
        (best.1 >> 4, best.2 >> 4)
    }

    /// The first good place in a chunk: on solid ground under the open sky.
    fn spawn_in(&self, x: i32, z: i32) -> Option<[i32; 3]> {
        let (_, states) = self.states(x, z);
        for i in 0..256 {
            let (in_x, in_z) = (i / 16, i % 16);
            let column = &states[(in_z * 16 + in_x) * HEIGHT as usize..][..HEIGHT as usize];
            let top = |counts: &dyn Fn(BlockState) -> bool| column.iter().rposition(|s| counts(*s));
            let Some(motion) = top(&|s| self.facts.stops(s) || s.has_fluid()) else {
                continue;
            };
            let surface = top(&|s| !s.is_air());
            if surface <= Some(motion) && surface > top(&|s| self.facts.stops(s)) {
                continue;
            }
            let from_top = column[..(motion + 2).min(column.len())].iter().enumerate();
            let dry = from_top.rev().take_while(|(_, s)| !s.has_fluid());
            if let Some((y, _)) = dry.into_iter().find(|(_, s)| self.facts.cube(**s)) {
                let [x, z] = [x * 16 + in_x as i32, z * 16 + in_z as i32];
                return Some([x, y as i32 + 1 + MIN_Y, z]);
            }
        }
        None
    }
}

impl Vanilla {
    fn generate(&self, x: i32, z: i32) -> Chunk {
        let (ground, states) = self.states(x, z);
        let mut ordered = Vec::with_capacity(states.len());
        for y in 0..HEIGHT as usize {
            ordered.extend((0..256).map(|c| states[c * HEIGHT as usize + y]));
        }
        let cells = &ground.biomes;
        let biomes = std::array::from_fn(|s| {
            let cells: [Biome; 64] = std::array::from_fn(|i| {
                let (column, y) = (i % 16, i / 16);
                cells[column * CELLS_UP + s * 4 + y]
            });
            cells.into()
        });
        let mut chunk = Chunk::from_states(&ordered, biomes);
        for (p, data) in &ground.extras.contents {
            let p = BlockPos::new(p[0], p[1], p[2]);
            let block = chunk.get((p.x & 15) as usize, p.y, (p.z & 15) as usize);
            chunk.set_contents(p, crate::save::chunk::contents_of(data, block.block()));
        }
        if let Some(s) = &self.structures {
            s.fill_dungeons(&mut chunk, (x, z));
        }
        chunk.settlers = ground.extras.mobs.clone();
        chunk
    }

    fn spawn(&self) -> Option<[i32; 3]> {
        let (x, z) = self.origin();
        // Around the place in a square spiral.
        let (mut dx, mut dz, mut step) = (0i32, 0i32, (0, -1));
        for _ in 0..11 * 11 {
            if dx.abs() <= 5
                && dz.abs() <= 5
                && let Some(found) = self.spawn_in(x + dx, z + dz)
            {
                return Some(found);
            }
            if dx == dz || dx < 0 && dx == -dz || dx > 0 && dx == 1 - dz {
                step = (-step.1, step.0);
            }
            (dx, dz) = (dx + step.0, dz + step.1);
        }
        None
    }
}

/// The generator of natural terrain. Its data is only unpacked when the first chunk is
/// needed, so that a server starts at once, and forgotten when nobody plays.
pub struct Natural {
    seed: i64,
    parts: Parts,
    made: Mutex<Option<Arc<Vanilla>>>,
}

impl Natural {
    pub fn new(seed: i64, parts: Parts) -> Self {
        Self {
            seed,
            parts,
            made: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<Vanilla>>> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self) -> Arc<Vanilla> {
        let make = || Arc::new(Vanilla::of_parts(self.seed, self.parts.clone()));
        self.lock().get_or_insert_with(make).clone()
    }
}

impl WorldGenerator for Natural {
    fn generate(&self, x: i32, z: i32) -> Chunk {
        self.get().generate(x, z)
    }

    fn spawn(&self) -> Option<[i32; 3]> {
        self.get().spawn()
    }

    fn forget_old(&self) {
        let made = self.lock().clone();
        if let Some(made) = made {
            made.grounds.forget_old();
            made.growths.forget_old();
            made.tops.forget_old();
            if let Some(s) = &made.structures {
                s.forget_old();
            }
        }
    }

    fn trim(&self) {
        *self.lock() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints a chunk for every biome: seed, biome, x and z.
    #[test]
    #[ignore = "only to find places worth comparing"]
    fn places() {
        for seed in [1234, -9_081_726_354_433_221_100, 0] {
            let g = Vanilla::new(seed);
            let mut sampler = density::Points::new(&g.graph);
            let mut found = std::collections::BTreeMap::new();
            let mut last = climate::Last::default();
            for i in 0..400_000i32 {
                let (x, z) = (i.wrapping_mul(7919) % 6000, i.wrapping_mul(104_729) % 6000);
                for y in [-40, 20, 120] {
                    let at = std::array::from_fn(|i| {
                        g.climate.get(i).map_or(0, |id| {
                            climate::quantize(sampler.get(*id, x * 16 + 8, y, z * 16 + 8))
                        })
                    });
                    let biome = g.biomes.find(&at, &mut last);
                    found.entry(biome).or_insert((x, z));
                }
            }
            for (biome, (x, z)) in found {
                println!("PLACE {seed} {} {x},{z}", biome.name());
            }
        }
    }

    /// Chunks of Minecraft 26.3: seed, place, and the hashes of their blocks before and
    /// after things grow from them.
    #[test]
    fn chunks_of_the_game() {
        use sha2::{Digest, Sha256};
        let known: [(i64, i32, i32, u64, u64); 8] = [
            // Meadow, taiga, lush and dripstone caves, deep dark.
            (0, 5271, 561, 0x39c4_acbf_07be_cf5e, 0x7511_2417_9eb5_f94a),
            // Dark forest, pale garden, old growth pine taiga.
            (0, 3056, 4496, 0xa7e7_7cf0_cf2a_e9a8, 0x29f6_65bf_2430_2d49),
            // Bamboo jungle, windswept savanna.
            (
                -9_081_726_354_433_221_100,
                5600,
                5600,
                0x1421_0f38_4462_11b4,
                0x2420_5d3e_8169_86e9,
            ),
            // Snowy plains, windswept gravelly hills, sulfur caves.
            (0, 4360, 760, 0x49c9_2e51_585d_455f, 0x493c_38f2_9a77_5165),
            // Birch forest, deep dark.
            (
                -9_081_726_354_433_221_100,
                5003,
                4973,
                0x1da1_b9e9_b3e8_83f9,
                0x18b6_70b1_8508_d97d,
            ),
            // Old growth spruce taiga, river.
            (
                -9_081_726_354_433_221_100,
                3381,
                5571,
                0x799e_b413_2fad_7d48,
                0x580f_87c8_db5b_a519,
            ),
            // Mangrove swamp.
            (
                1234,
                4660,
                4060,
                0xb783_5efb_14ea_4fc9,
                0xacff_76d5_1ef0_4caa,
            ),
            // Badlands.
            (0, 286, 1426, 0x9ffb_25d7_5a45_934c, 0xca08_88e2_0e63_4c6e),
        ];
        let hash = |get: &dyn Fn(usize, usize, usize) -> BlockState| {
            let mut hash = Sha256::new();
            for i in 0..256 * HEIGHT as usize {
                hash.update(get(i % 16, i / 256, i / 16 % 16).0.to_le_bytes());
            }
            u64::from_be_bytes(*hash.finalize().first_chunk().unwrap())
        };
        std::thread::scope(|threads| {
            for (seed, x, z, bare, grown) in known {
                threads.spawn(move || {
                    let g = Vanilla::new(seed);
                    let mut states = vec![BlockState::AIR; 256 * HEIGHT as usize];
                    g.ground((x, z)).unpack(&mut states, 16);
                    let found = hash(&|x, y, z| states[(z * 16 + x) * HEIGHT as usize + y]);
                    assert_eq!(found, bare, "the ground at {x} {z}");
                    let found = g.decorated(x, z, |r| hash(&|x, y, z| r.middle(x, y, z)));
                    assert_eq!(found, grown, "what grows at {x} {z}");
                });
            }
        });
        assert_eq!(Vanilla::new(1234).spawn(), Some([-528, 69, 64]));
    }

    /// Compares every step with what the game made, from a folder that the scratch
    /// program of the same name wrote.
    #[test]
    #[ignore = "needs files made by the game"]
    fn same_as_the_game() {
        let dir = std::env::var("KILOCORE_ORACLE").unwrap();
        let mut generators = std::collections::HashMap::new();
        let mut wrong = 0;
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|f| f.unwrap().file_name().into_string().ok())
            .filter_map(|f| Some(f.strip_suffix("_carved")?.to_owned()))
            .collect();
        names.sort();
        for name in names {
            let at: Vec<i64> = name.split('_').map(|n| n.parse().unwrap()).collect();
            let g = generators
                .entry(at[0])
                .or_insert_with(|| Vanilla::new(at[0]));
            let (x, z) = (at[1] as i32, at[2] as i32);
            let read = |kind: &str| std::fs::read(format!("{dir}/{name}_{kind}")).unwrap();
            let map = g.map(x, z).sections();
            let text = String::from_utf8(read("biomes")).unwrap();
            let mut bad = 0;
            for (i, line) in text.lines().enumerate() {
                let found = map[i / 64].get(i % 64).name();
                bad += usize::from(density::short(found) != line);
            }
            println!("{name} biomes: {bad} of 1536 differ");
            wrong += bad;
            let mut steps = ["noise", "surface", "carved"].iter();
            let started = std::time::Instant::now();
            g.make(x, z, |blocks| {
                let step = steps.next().unwrap();
                let bytes = read(step);
                let mut bad = 0;
                let mut pairs = std::collections::BTreeMap::new();
                for (i, b) in bytes.as_chunks::<2>().0.iter().enumerate() {
                    let expected = BlockState(u16::from_le_bytes(*b));
                    let (x, z, y) = (i % 16, i / 16 % 16, i as i32 / 256 + MIN_Y);
                    let found = blocks.get(x, y, z);
                    if found != expected {
                        bad += 1;
                        let pair = (expected.block().name(), found.block().name());
                        let p = pairs.entry(pair).or_insert((0, [x as i32, y, z as i32]));
                        p.0 += 1;
                    }
                }
                println!("{name} {step}: {bad} differ {pairs:?}");
                wrong += bad;
            });
            println!("{:?}", started.elapsed());
        }
        assert_eq!(wrong, 0);
    }

    /// Compares finished chunks with a world the game saved: `KILOCORE_WORLD` is its
    /// folder with region files, `KILOCORE_SEED` its seed.
    #[test]
    #[ignore = "needs a world of the game"]
    fn same_world_as_the_game() {
        let Ok(dir) = std::env::var("KILOCORE_WORLD") else {
            return;
        };
        let seed = std::env::var("KILOCORE_SEED").map_or(0, |s| s.parse().unwrap());
        let mut chunks = crate::save::tests::grown_chunks(dir.as_ref());
        // Only where the neighbours have grown too.
        let known: std::collections::HashSet<_> = chunks.iter().map(|(at, _)| *at).collect();
        let near = |v: i32| v - 1..=v + 1;
        chunks.retain(|((x, z), _)| near(*x).all(|x| near(*z).all(|z| known.contains(&(x, z)))));
        chunks.sort_by_key(|(at, _)| *at);
        let g = Vanilla::new(seed);
        let (mut same, mut wrong, mut grown) = (0, 0, 0);
        let mut kinds = std::collections::HashMap::<_, (u32, [i32; 3])>::new();
        for ((x, z), game) in &chunks {
            let ours = g.generate(*x, *z);
            let bare = g.make(*x, *z, |_| ());
            let mut ground = vec![BlockState::AIR; 256 * HEIGHT as usize];
            bare.unpack(&mut ground, 16);
            let mut differ = 0;
            for i in 0..256 * HEIGHT {
                let at = [i % 16, i / 256 + MIN_Y, i / 16 % 16];
                let [a, b] = [&ours, game].map(|c| c.get(at[0] as usize, at[1], at[2] as usize));
                let base = ground[(i % 256 * HEIGHT + i / 256) as usize];
                grown += u32::from(b != base);
                if a != b {
                    differ += 1;
                    let at = [x * 16 + at[0], at[1], z * 16 + at[2]];
                    let names = (a.block().name(), b.block().name());
                    kinds.entry(names).or_insert((0, at)).0 += 1;
                }
            }
            wrong += differ;
            same += u32::from(differ == 0);
        }
        let n = chunks.len();
        println!("{n} chunks, {same} the same; {wrong} blocks differ, {grown} grew");
        let mut kinds: Vec<_> = kinds.into_iter().collect();
        kinds.sort_by_key(|(_, k)| std::cmp::Reverse(k.0));
        for ((ours, game), (n, at)) in kinds.iter().take(40) {
            println!("{n} ours {ours}, game {game}, first at {at:?}");
        }
    }

    /// What is switched off is not there, and nothing else is missing.
    #[test]
    fn parts_can_be_left_out() {
        let count = |parts: Parts| {
            let g = Vanilla::of_parts(0, parts);
            // Lush and dripstone caves under a taiga.
            let chunk = g.generate(5271, 561);
            let [mut ores, mut plants, mut caves] = [0; 3];
            for (x, z) in (0..256).map(|i| (i % 16, i / 16)) {
                for y in MIN_Y..200 {
                    let s = chunk.get(x, y, z);
                    let name = s.block().name();
                    ores += usize::from(name.ends_with("_ore"));
                    plants += usize::from(name.ends_with("_log") || name.ends_with("_leaves"));
                    caves += usize::from(s.is_air() && y < 40);
                }
            }
            println!("{ores} ores, {plants} plants, {caves} caves");
            [ores > 0, plants > 0, caves > 0]
        };
        let with = |no_ores, no_plants, no_caves| {
            let structures = None;
            count(Parts {
                no_caves,
                no_ores,
                no_plants,
                structures,
            })
        };
        assert_eq!(with(false, false, false), [true, true, true]);
        assert_eq!(with(true, false, false), [false, true, true]);
        assert_eq!(with(false, true, false), [true, false, true]);
        assert_eq!(with(false, false, true), [true, true, false]);
    }

    /// How long the steps take.
    #[test]
    #[ignore = "a measurement"]
    fn speed() {
        let started = std::time::Instant::now();
        let g = Vanilla::new(1234);
        println!("start {:?}", started.elapsed());
        let started = std::time::Instant::now();
        println!("spawn {:?} {:?}", g.spawn(), started.elapsed());
        let g = Vanilla::new(1234);
        let n = 12;
        let started = std::time::Instant::now();
        (0..n * n).for_each(|i| drop(g.ground((i % n, i / n))));
        println!("ground {:?}", started.elapsed() / (n * n) as u32);
        let started = std::time::Instant::now();
        (0..100).for_each(|i| drop(g.growth((i % 10 + 1, i / 10 + 1))));
        println!("growth {:?}", started.elapsed() / 100);
        let started = std::time::Instant::now();
        (0..64).for_each(|i| drop(g.generate(i % 8 + 2, i / 8 + 2)));
        println!("rest {:?}", started.elapsed() / 64);
        let bytes: usize = (0..64)
            .map(|i| g.growth((i % 8 + 2, i / 8 + 2)))
            .map(|g| g.0.iter().map(|p| p.0.len() * 6).sum::<usize>())
            .sum();
        let ground: usize = (0..64)
            .map(|i| g.ground((i % 8 + 2, i / 8 + 2)).size())
            .sum();
        let chunk: usize = (0..64)
            .map(|i| g.generate(i % 8 + 2, i / 8 + 2).heap_size())
            .sum();
        println!(
            "growth {} ground {} chunk {} bytes",
            bytes / 64,
            ground / 64,
            chunk / 64
        );
    }

    /// How long the view of a player who arrives takes, nearest chunks first as the
    /// server makes them, and how often land is made for it. `KILOCORE_VIEW` is the
    /// distance, `KILOCORE_THREADS` how many work at once.
    #[test]
    #[ignore = "a measurement"]
    fn speed_of_a_view() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let number = |name: &str, or: i32| {
            let v = std::env::var(name).ok().and_then(|v| v.parse().ok());
            v.unwrap_or(or)
        };
        let (view, threads) = (number("KILOCORE_VIEW", 10), number("KILOCORE_THREADS", 4));
        let mut all: Vec<ChunkPos> = (-view..=view)
            .flat_map(|x| (-view..=view).map(move |z| (x, z)))
            .collect();
        all.sort_by_key(|(x, z)| x.abs().max(z.abs()));
        for structures in [
            None,
            crate::world::generate::pack::tests::local().map(Arc::new),
        ] {
            let with = structures.is_some();
            let parts = Parts {
                structures,
                ..Parts::default()
            };
            let g = Vanilla::of_parts(1234, parts);
            MADE.store(0, Ordering::Relaxed);
            let started = std::time::Instant::now();
            let next = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| {
                        while let Some((x, z)) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                            drop(g.generate(*x, *z));
                        }
                    });
                }
            });
            println!(
                "view {view}, {threads} threads, structures {with}: {:?} for {} chunks, \
                 ground made {} times instead of {}, {:?} remembered",
                started.elapsed(),
                all.len(),
                MADE.load(Ordering::Relaxed),
                (2 * view + 5).pow(2),
                (g.grounds.len(), g.growths.len()),
            );
        }
    }

    /// Compares what grows from a chunk alone with what the game made.
    #[test]
    #[ignore = "needs files made by the game"]
    fn same_features_as_the_game() {
        let dir = std::env::var("KILOCORE_ORACLE").unwrap();
        let only = std::env::var("KILOCORE_ONLY").unwrap_or_default();
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|f| f.unwrap().file_name().into_string().ok())
            .filter_map(|f| Some(f.strip_suffix("_features")?.to_owned()))
            .filter(|f| f.starts_with(&only))
            .collect();
        names.sort();
        let mut generators = std::collections::HashMap::new();
        let (mut wrong, mut same) = (0, 0);
        for name in names {
            let at: Vec<i64> = name.split('_').map(|n| n.parse().unwrap()).collect();
            let g = generators
                .entry(at[0])
                .or_insert_with(|| Vanilla::new(at[0]));
            let (x, z) = (at[1] as i32, at[2] as i32);
            let bytes = std::fs::read(format!("{dir}/{name}_features")).unwrap();
            let mut bare = vec![BlockState::AIR; 256 * HEIGHT as usize];
            g.ground((x, z)).unpack(&mut bare, 16);
            g.decorated(x, z, |region| {
                let (mut bad, mut changed) = (0, 0);
                let mut pairs = std::collections::BTreeMap::new();
                for (i, b) in bytes.as_chunks::<2>().0.iter().enumerate() {
                    let expected = BlockState(u16::from_le_bytes(*b));
                    let (x, z, y) = (i % 16, i / 16 % 16, i / 256);
                    let found = region.middle(x, y, z);
                    let before = bare[(z * 16 + x) * HEIGHT as usize + y];
                    changed += usize::from(before != expected);
                    if found != expected {
                        bad += 1;
                        let pair = (expected.block().name(), found.block().name());
                        let at = [x as i32, y as i32 + MIN_Y, z as i32];
                        pairs.entry(pair).or_insert((0, at)).0 += 1;
                    }
                }
                wrong += bad;
                same += usize::from(bad == 0);
                println!("{name}: {bad} of {changed} differ {pairs:?}");
            });
        }
        println!("{same} chunks the same, {wrong} blocks differ");
        assert_eq!(wrong, 0);
    }
}
