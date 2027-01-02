//! A chunk and its eight neighbours, where the features of the middle one are placed.

use super::blocks::{Facts, Pos, Side, truth, up, water_source};
use super::noise::Noise;
use super::random::{Random, Xoroshiro};
use super::structures::Extras;
use crate::data::{BlockState, Prop, Value, block};
use crate::world::{Biome, HEIGHT, MIN_Y};
use std::sync::Arc;

pub const SIDE: i32 = 48;
const UP: usize = HEIGHT as usize;
pub const MAX_Y: i32 = MIN_Y + HEIGHT - 1;
pub const SEA: i32 = 63;

/// A chunk with its ground, before anything grows there.
pub struct Ground {
    /// Column after column from the bottom up, as the number of equal blocks.
    runs: Vec<(BlockState, u16)>,
    /// The highest block that is not air, in each column.
    pub heights: [i32; 256],
    /// The first place above the ground or the sea floor.
    pub floor: [i32; 256],
    /// By z, x and y, in cells of four blocks.
    pub biomes: Vec<Biome>,
    /// What structures put into it besides blocks.
    pub extras: Extras,
}

impl Ground {
    pub fn new(
        facts: &Facts,
        states: &[BlockState],
        heights: [i32; 256],
        biomes: Vec<Biome>,
    ) -> Self {
        let mut runs = Vec::with_capacity(4096);
        for column in states.as_chunks::<UP>().0 {
            let same = column.chunk_by(|a, b| a == b);
            runs.extend(same.map(|run| (run[0], run.len() as u16)));
        }
        runs.shrink_to_fit();
        let floor = std::array::from_fn(|c| {
            let column = &states[c * UP..][..UP];
            let found = column.iter().rposition(|s| facts.stops(*s));
            found.map_or(MIN_Y, |y| y as i32 + 1 + MIN_Y)
        });
        Self {
            runs,
            heights,
            floor,
            biomes,
            extras: Extras::default(),
        }
    }

    #[cfg(test)]
    pub fn size(&self) -> usize {
        size_of::<Self>() + self.runs.capacity() * 4 + self.biomes.capacity()
    }

    /// Writes the blocks out, a row of 16 columns every `step` columns.
    pub fn unpack(&self, out: &mut [BlockState], step: usize) {
        let (mut column, mut y) = (0, 0);
        for (state, count) in &self.runs {
            let first = (column / 16 * step + column % 16) * UP + y;
            out[first..][..*count as usize].fill(*state);
            y += *count as usize;
            if y == UP {
                (column, y) = (column + 1, 0);
            }
        }
    }
}

/// Which blocks count for the height of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heights {
    /// Everything but air.
    Surface,
    /// What stops movement.
    Floor,
    /// What stops movement, and fluids.
    Motion,
    /// The same without leaves.
    MotionNoLeaves,
    /// As it was before anything grew.
    FloorBefore,
    SurfaceBefore,
}

impl Heights {
    pub fn by_name(name: &str) -> Self {
        match name {
            "WORLD_SURFACE" => Heights::Surface,
            "OCEAN_FLOOR" => Heights::Floor,
            "MOTION_BLOCKING" => Heights::Motion,
            "MOTION_BLOCKING_NO_LEAVES" => Heights::MotionNoLeaves,
            "OCEAN_FLOOR_WG" => Heights::FloorBefore,
            _ => Heights::SurfaceBefore,
        }
    }
}

/// Changes of a chunk: places, column by column from the bottom up, and the blocks there.
type Changes = (Box<[u32]>, Box<[BlockState]>);

/// What grows from one chunk, for the nine chunks around it.
pub struct Growth(pub [Changes; 9]);

/// Puts together what grows from a chunk and its neighbours.
///
/// The game lets one chunk after the other grow, each on top of what the others did;
/// which comes first depends on who walks where. Here every chunk grows alone and the
/// results are laid over each other, always the same way, so that a chunk can be made
/// again at any time. It only makes a difference where two of them meet.
pub fn merge(facts: &Facts, states: &mut [BlockState], all: &[Arc<Growth>; 9]) {
    let mut touched = vec![false; states.len()];
    let parts = || all.iter().enumerate().map(|(i, g)| &g.0[8 - i]);
    for (places, new) in parts() {
        for (i, s) in places.iter().zip(new) {
            let i = *i as usize;
            let there = states[i];
            let soft = |s: BlockState| !facts.solid(s) && !s.has_fluid();
            let weak = facts.known.leaves.has(*s) || soft(*s) && !s.is_air();
            let free = there.is_air() || there.block().replaceable();
            let blocked = facts.known.veins.has(*s) && !facts.known.base_stone.has(there);
            if touched[i] && (weak && !free || blocked) {
                continue;
            }
            touched[i] = true;
            states[i] = *s;
        }
    }
    // Plants whose ground or other half is gone.
    for (places, _) in parts() {
        for i in places.iter().map(|i| *i as usize) {
            let s = states[i];
            if i % UP == 0 || !touched[i - 1] && !is_double(s) {
                continue;
            }
            let below = states[i - 1];
            let half = is_double(s) && s.is(Prop::Half, Value::Upper);
            let stands = match half {
                true => below.block() == s.block(),
                false => facts.solid(below) || below.block() == s.block(),
            };
            let on_ground = s.block() != block::SMALL_DRIPLEAF
                && (is_double(s) || is_vegetation(s) || s.block() == block::SNOW);
            if on_ground && !stands {
                let wet = s.has_water();
                states[i] = if wet {
                    block::WATER.state()
                } else {
                    BlockState::AIR
                };
            }
        }
    }
}

pub struct Region<'a> {
    pub facts: &'a Facts,
    /// Chunk coordinates of the middle.
    pub chunk: [i32; 2],
    /// The first block.
    min: [i32; 2],
    /// By z and x.
    ground: [Arc<Ground>; 9],
    states: Vec<BlockState>,
    heights: Vec<i32>,
    /// Places that were written to, maybe more than once.
    written: Vec<u32>,
    pub geode_noise: &'a Noise,
    /// The few choices that do not come from the features' own random numbers.
    coins: Xoroshiro,
    cell_of: &'a dyn Fn(i32, i32, i32) -> [i32; 3],
}

impl<'a> Region<'a> {
    pub fn new(
        facts: &'a Facts,
        chunk: [i32; 2],
        ground: [Arc<Ground>; 9],
        geode_noise: &'a Noise,
        coins: Xoroshiro,
        cell_of: &'a dyn Fn(i32, i32, i32) -> [i32; 3],
    ) -> Self {
        let side = SIDE as usize;
        let mut states = vec![BlockState::AIR; side * side * UP];
        for (i, ground) in ground.iter().enumerate() {
            let first = (i / 3 * 16 * side + i % 3 * 16) * UP;
            ground.unpack(&mut states[first..], side);
        }
        let mut heights = Vec::with_capacity((SIDE * SIDE) as usize);
        for z in 0..SIDE as usize {
            for chunk in &ground[z / 16 * 3..][..3] {
                let row = z % 16 * 16;
                heights.extend_from_slice(&chunk.heights[row..][..16]);
            }
        }
        Self {
            facts,
            chunk,
            min: chunk.map(|c| (c - 1) * 16),
            ground,
            states,
            heights,
            written: Vec::new(),
            geode_noise,
            coins,
            cell_of,
        }
    }

    pub fn coin(&mut self) -> bool {
        self.coins.boolean()
    }

    fn column(&self, x: i32, z: i32) -> Option<usize> {
        let (x, z) = (x - self.min[0], z - self.min[1]);
        let inside = (0..SIDE).contains(&x) && (0..SIDE).contains(&z);
        inside.then_some((z * SIDE + x) as usize)
    }

    fn index(&self, [x, y, z]: Pos) -> Option<usize> {
        let y = usize::try_from(y - MIN_Y).ok().filter(|y| *y < UP)?;
        Some(self.column(x, z)? * UP + y)
    }

    pub fn get(&self, p: Pos) -> BlockState {
        self.index(p).map_or(BlockState::AIR, |i| self.states[i])
    }

    pub fn set(&mut self, p: Pos, state: BlockState) {
        let Some(i) = self.index(p) else { return };
        if self.states[i] == state {
            return;
        }
        self.states[i] = state;
        self.written.push(i as u32);
        let (column, y) = (i / UP, p[1]);
        let height = self.heights[column];
        if y > height && !state.is_air() {
            self.heights[column] = y;
        } else if y == height && state.is_air() {
            let below = &self.states[column * UP..i];
            let top = below.iter().rposition(|s| !s.is_air());
            self.heights[column] = top.map_or(MIN_Y - 1, |y| y as i32 + MIN_Y);
        }
    }

    pub fn is_air(&self, p: Pos) -> bool {
        self.get(p).is_air()
    }

    /// The first free place above what counts.
    pub fn height(&self, of: Heights, x: i32, z: i32) -> i32 {
        let Some(column) = self.column(x, z) else {
            return MIN_Y;
        };
        let before = |f: fn(&Ground) -> &[i32; 256]| {
            let (x, z) = (column % SIDE as usize, column / SIDE as usize);
            f(&self.ground[z / 16 * 3 + x / 16])[z % 16 * 16 + x % 16]
        };
        let top = self.heights[column];
        let counts = |s: BlockState| match of {
            Heights::Floor => self.facts.stops(s),
            Heights::Motion => self.facts.stops(s) || s.has_fluid(),
            _ => self.facts.stops(s) && !self.facts.known.leaves.has(s) || s.has_fluid(),
        };
        match of {
            Heights::Surface => top + 1,
            Heights::SurfaceBefore => before(|g| &g.heights) + 1,
            Heights::FloorBefore => before(|g| &g.floor),
            _ => {
                let blocks = &self.states[column * UP..][..(top + 1 - MIN_Y) as usize];
                let found = blocks.iter().rposition(|s| counts(*s));
                found.map_or(MIN_Y, |y| y as i32 + 1 + MIN_Y)
            }
        }
    }

    /// The biome of a block.
    pub fn biome(&self, [x, y, z]: Pos) -> Biome {
        let [x, y, z] = (self.cell_of)(x, y, z);
        let first = self.min.map(|v| v >> 2);
        let (x, z) = (
            (x - first[0]).clamp(0, SIDE / 4 - 1) as usize,
            (z - first[1]).clamp(0, SIDE / 4 - 1) as usize,
        );
        let y = (y - (MIN_Y >> 2)).clamp(0, UP as i32 / 4 - 1) as usize;
        let ground = &self.ground[z / 4 * 3 + x / 4];
        ground.biomes[(z % 4 * 4 + x % 4) * (UP / 4) + y]
    }

    /// Every biome of the nine chunks.
    pub fn biomes(&self) -> Vec<Biome> {
        let mut seen = [false; 256];
        for g in &self.ground {
            for b in &g.biomes {
                seen[b.0 as usize] = true;
            }
        }
        (0..=255).filter(|b| seen[*b as usize]).map(Biome).collect()
    }

    /// What was changed in each of the nine chunks.
    pub fn changes(mut self) -> Growth {
        self.written.sort_unstable();
        self.written.dedup();
        let mut all: [(Vec<u32>, Vec<BlockState>); 9] = Default::default();
        for i in self.written {
            let (column, y) = (i as usize / UP, i as usize % UP);
            let (x, z) = (column % SIDE as usize, column / SIDE as usize);
            let (places, states) = &mut all[z / 16 * 3 + x / 16];
            places.push(((z % 16 * 16 + x % 16) * UP + y) as u32);
            states.push(self.states[i as usize]);
        }
        Growth(all.map(|(p, s)| (p.into(), s.into())))
    }

    #[cfg(test)]
    pub fn middle(&self, x: usize, y: usize, z: usize) -> BlockState {
        self.states[((z + 16) * SIDE as usize + x + 16) * UP + y]
    }

    /// Whether a block can stay at a place.
    pub fn survives(&self, s: BlockState, p: Pos) -> bool {
        let (facts, known) = (self.facts, &self.facts.known);
        let below = self.get(up(p, -1));
        let above = || self.get(up(p, 1));
        let b = s.block();
        let upper = s.is(Prop::Half, Value::Upper);
        if upper && b != block::SMALL_DRIPLEAF && is_double(s) {
            return below.block() == b && below.is(Prop::Half, Value::Lower);
        }
        let facing = || {
            Side::ALL
                .into_iter()
                .find(|d| s.is(Prop::Facing, d.value()))
        };
        let on_ground = |ground: BlockState| known.vegetation.has(ground);
        match b {
            block::AZALEA | block::FLOWERING_AZALEA => known.azalea.has(below),
            block::DEAD_BUSH | block::SHORT_DRY_GRASS | block::TALL_DRY_GRASS => {
                known.dry_vegetation.has(below)
            }
            block::BROWN_MUSHROOM | block::RED_MUSHROOM => known.mushroom_light.has(below),
            block::SEAGRASS => facts.sturdy(below, Side::Up) && !known.no_seagrass.has(below),
            block::TALL_SEAGRASS => {
                facts.sturdy(below, Side::Up)
                    && !known.no_seagrass.has(below)
                    && water_source(self.get(p))
            }
            block::KELP | block::KELP_PLANT => {
                !known.no_kelp.has(below)
                    && (matches!(below.block(), block::KELP | block::KELP_PLANT)
                        || facts.sturdy(below, Side::Up))
            }
            block::CAVE_VINES | block::CAVE_VINES_PLANT => {
                let above = above();
                matches!(above.block(), block::CAVE_VINES | block::CAVE_VINES_PLANT)
                    || facts.sturdy(above, Side::Down)
            }
            block::SUGAR_CANE => {
                below.block() == b
                    || known.sugar_cane.has(below)
                        && Side::AROUND.iter().any(|d| {
                            let s = self.get(d.from(up(p, -1)));
                            s.has_water() || s.block() == block::FROSTED_ICE
                        })
            }
            block::CACTUS => {
                !Side::AROUND.iter().any(|d| {
                    let s = self.get(d.from(p));
                    facts.solid(s) || s.has_lava()
                }) && (below.block() == b || known.cactus.has(below))
                    && !matches!(above().block(), block::WATER | block::LAVA)
            }
            block::BAMBOO | block::BAMBOO_SAPLING => known.bamboo.has(below),
            block::MOSS_CARPET => !below.is_air(),
            block::PALE_MOSS_CARPET => {
                if s.is(Prop::Bottom, Value::True) {
                    !below.is_air()
                } else {
                    below.block() == b && below.is(Prop::Bottom, Value::True)
                }
            }
            block::LEAF_LITTER => facts.sturdy(below, Side::Up),
            block::SEA_PICKLE => facts.cube(below) || facts.sturdy(below, Side::Up),
            block::BIG_DRIPLEAF => {
                matches!(
                    below.block(),
                    block::BIG_DRIPLEAF | block::BIG_DRIPLEAF_STEM
                ) || known.big_dripleaf.has(below)
            }
            block::BIG_DRIPLEAF_STEM => {
                (below.block() == b || known.big_dripleaf.has(below))
                    && matches!(
                        above().block(),
                        block::BIG_DRIPLEAF | block::BIG_DRIPLEAF_STEM
                    )
            }
            block::SMALL_DRIPLEAF if upper => {
                below.block() == b && below.is(Prop::Half, Value::Lower)
            }
            block::SMALL_DRIPLEAF => {
                known.small_dripleaf.has(below) || water_source(self.get(p)) && on_ground(below)
            }
            block::SPORE_BLOSSOM => facts.sturdy(above(), Side::Down) && !self.get(p).has_water(),
            block::HANGING_ROOTS => facts.sturdy(above(), Side::Down),
            block::PALE_HANGING_MOSS => {
                let above = above();
                above.block() == b || facts.clings(above, Side::Down)
            }
            block::SNOW => {
                !known.no_snow.has(below)
                    && (known.snow_anyway.has(below)
                        || facts.clings(below, Side::Up)
                        || below.block() == b && below.is(Prop::Layers, Value::N8))
            }
            block::LILY_PAD => {
                (below.has_water() || known.lily_pad.has(below)) && !self.get(p).has_fluid()
            }
            block::MANGROVE_PROPAGULE if s.is(Prop::Hanging, Value::True) => {
                known.hanging_propagule.has(above())
            }
            block::MANGROVE_PROPAGULE => known.propagule.has(below),
            block::COCOA => facing().is_some_and(|d| known.cocoa.has(self.get(d.from(p)))),
            _ if is_coral_plant(s) => match facing() {
                Some(d) => facts.sturdy(self.get(d.opposite().from(p)), d),
                None => facts.sturdy(below, Side::Up),
            },
            _ if is_vegetation(s) => on_ground(below),
            _ => true,
        }
    }

    /// What a block becomes when its neighbour on a side is `next`.
    pub fn adapt(&self, s: BlockState, p: Pos, side: Side, next: BlockState) -> BlockState {
        let b = s.block();
        match b {
            block::AIR | block::CAVE_AIR | block::VOID_AIR => s,
            block::GRASS_BLOCK | block::PODZOL | block::MYCELIUM if side == Side::Up => {
                s.with(Prop::Snowy, truth(self.facts.known.snow.has(next)))
            }
            block::VINE => {
                if side == Side::Down {
                    return s;
                }
                let s = self.vine(s, p);
                if Side::ALL.iter().any(|d| s.is(d.prop(), Value::True)) {
                    s
                } else {
                    BlockState::AIR
                }
            }
            block::BROWN_MUSHROOM_BLOCK | block::RED_MUSHROOM_BLOCK | block::MUSHROOM_STEM => {
                if next.block() == b {
                    s.with(side.prop(), Value::False)
                } else {
                    s
                }
            }
            block::PALE_HANGING_MOSS => {
                let tip = self.get(up(p, -1)).block() != b;
                s.with(Prop::Tip, truth(tip))
            }
            block::PALE_MOSS_CARPET => {
                if !self.survives(s, p) {
                    return BlockState::AIR;
                }
                let s = self.carpet(s, p, false);
                if carpet_has_sides(s) {
                    s
                } else {
                    BlockState::AIR
                }
            }
            block::BAMBOO if side == Side::Up && next.block() == b => {
                let age = |s: BlockState| s.is(Prop::Age, Value::N1);
                if age(next) && !age(s) {
                    s.with(Prop::Age, Value::N1)
                } else {
                    s
                }
            }
            // These fall a moment later, not at once.
            block::SUGAR_CANE | block::CACTUS | block::BAMBOO | block::BIG_DRIPLEAF_STEM => s,
            block::KELP | block::KELP_PLANT => {
                if side != Side::Up {
                    return s;
                }
                let more = matches!(next.block(), block::KELP | block::KELP_PLANT);
                match (b, more) {
                    (block::KELP, true) => block::KELP_PLANT.state(),
                    (block::KELP_PLANT, false) => block::KELP.state(),
                    _ => s,
                }
            }
            block::CAVE_VINES | block::CAVE_VINES_PLANT => {
                if side != Side::Down {
                    return s;
                }
                let more = matches!(next.block(), block::CAVE_VINES | block::CAVE_VINES_PLANT);
                let berries = s.get(Prop::Berries).unwrap_or(Value::False);
                match (b, more) {
                    (block::CAVE_VINES, true) => {
                        block::CAVE_VINES_PLANT.state().with(Prop::Berries, berries)
                    }
                    (block::CAVE_VINES_PLANT, false) => {
                        block::CAVE_VINES.state().with(Prop::Berries, berries)
                    }
                    _ => s,
                }
            }
            block::GLOW_LICHEN | block::SCULK_VEIN => {
                let gone =
                    s.is(side.prop(), Value::True) && !self.facts.clings(next, side.opposite());
                if !gone {
                    return s;
                }
                let s = s.with(side.prop(), Value::False);
                if Side::ALL.iter().any(|d| s.is(d.prop(), Value::True)) {
                    s
                } else {
                    BlockState::AIR
                }
            }
            _ => {
                if is_double(s) && side.vertical() {
                    let lower = s.is(Prop::Half, Value::Lower);
                    if lower == (side == Side::Up) {
                        let other = if lower { Value::Upper } else { Value::Lower };
                        if next.block() != b || !next.is(Prop::Half, other) {
                            return BlockState::AIR;
                        }
                    }
                }
                let falls = is_double(s) || is_vegetation(s) || is_coral_plant(s) || falls(s);
                if falls && !self.survives(s, p) {
                    BlockState::AIR
                } else {
                    s
                }
            }
        }
    }

    /// A vine without the sides that have lost their hold.
    fn vine(&self, mut s: BlockState, p: Pos) -> BlockState {
        let above = self.get(up(p, 1));
        if s.is(Prop::Up, Value::True) {
            s = s.with(Prop::Up, truth(self.facts.clings(above, Side::Down)));
        }
        for d in Side::AROUND {
            if s.is(d.prop(), Value::True) {
                let holds = self.facts.clings(self.get(d.from(p)), d.opposite())
                    || above.block() == block::VINE && above.is(d.prop(), Value::True);
                s = s.with(d.prop(), truth(holds));
            }
        }
        s
    }

    /// Pale moss carpet with the sides that climb its neighbours.
    pub fn carpet(&self, mut s: BlockState, p: Pos, fresh: bool) -> BlockState {
        let base = s.is(Prop::Bottom, Value::True);
        let is_carpet = |s: BlockState| s.block() == block::PALE_MOSS_CARPET;
        let (above, below) = (self.get(up(p, 1)), self.get(up(p, -1)));
        for d in Side::AROUND {
            let mut side = Value::None;
            if self.facts.clings(self.get(d.from(p)), d.opposite()) {
                side = if fresh || base {
                    Value::Low
                } else {
                    s.get(d.prop()).unwrap_or(Value::None)
                };
            }
            if side == Value::Low {
                if is_carpet(above)
                    && !above.is(d.prop(), Value::None)
                    && above.is(Prop::Bottom, Value::False)
                {
                    side = Value::Tall;
                }
                if !base && is_carpet(below) && below.is(d.prop(), Value::None) {
                    side = Value::None;
                }
            }
            s = s.with(d.prop(), side);
        }
        s
    }
}

pub fn carpet_has_sides(s: BlockState) -> bool {
    s.is(Prop::Bottom, Value::True) || Side::AROUND.iter().any(|d| !s.is(d.prop(), Value::None))
}

/// Plants of two blocks.
pub fn is_double(s: BlockState) -> bool {
    matches!(
        s.block(),
        block::TALL_GRASS
            | block::LARGE_FERN
            | block::SUNFLOWER
            | block::LILAC
            | block::ROSE_BUSH
            | block::PEONY
            | block::PITCHER_PLANT
            | block::TALL_SEAGRASS
            | block::SMALL_DRIPLEAF
    )
}

fn is_coral_plant(s: BlockState) -> bool {
    let name = s.block().name();
    name.ends_with("_coral") || name.ends_with("_coral_fan") || name.ends_with("_coral_wall_fan")
}

fn falls(s: BlockState) -> bool {
    matches!(
        s.block(),
        block::MOSS_CARPET
            | block::SNOW
            | block::HANGING_ROOTS
            | block::SPORE_BLOSSOM
            | block::COCOA
            | block::BIG_DRIPLEAF
            | block::BAMBOO_SAPLING
            | block::MANGROVE_PROPAGULE
            | block::LILY_PAD
            | block::SEA_PICKLE
            | block::SEAGRASS
            | block::BROWN_MUSHROOM
            | block::RED_MUSHROOM
            | block::DEAD_BUSH
            | block::SHORT_DRY_GRASS
            | block::TALL_DRY_GRASS
            | block::AZALEA
            | block::FLOWERING_AZALEA
            | block::LEAF_LITTER
    )
}

/// Plants that stand on soil.
fn is_vegetation(s: BlockState) -> bool {
    matches!(
        s.block(),
        block::SHORT_GRASS
            | block::FERN
            | block::BUSH
            | block::FIREFLY_BUSH
            | block::SWEET_BERRY_BUSH
            | block::PINK_PETALS
            | block::WILDFLOWERS
            | block::DANDELION
            | block::POPPY
            | block::BLUE_ORCHID
            | block::ALLIUM
            | block::AZURE_BLUET
            | block::RED_TULIP
            | block::ORANGE_TULIP
            | block::WHITE_TULIP
            | block::PINK_TULIP
            | block::OXEYE_DAISY
            | block::CORNFLOWER
            | block::LILY_OF_THE_VALLEY
            | block::OPEN_EYEBLOSSOM
            | block::CLOSED_EYEBLOSSOM
            | block::RED_SHRUB
            | block::OAK_SAPLING
            | block::SPRUCE_SAPLING
            | block::BIRCH_SAPLING
            | block::JUNGLE_SAPLING
            | block::ACACIA_SAPLING
            | block::CHERRY_SAPLING
            | block::DARK_OAK_SAPLING
            | block::PALE_OAK_SAPLING
            | block::POPLAR_SAPLING
    ) || is_double(s)
}
