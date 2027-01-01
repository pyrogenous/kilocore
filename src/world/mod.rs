//! The world: chunks made on demand by a [`WorldGenerator`] and changed by players.
//!
//! Nothing is kept that can be made again. A chunk nobody changed exists only as the
//! encoded packet its viewers got, in a cache of limited size; its blocks come back
//! from the generator when something needs them. A changed chunk owns copies of the
//! sections that differ and stays in memory.
//!
//! Saving to disk will read and write the changed chunks of [`Store`]; fluids, falling
//! blocks and redstone will schedule their ticks next to it.

mod chunk;
pub mod generate;
mod light;
mod maker;
mod section;

pub use chunk::Chunk;
pub use light::Light;
pub use maker::Maker;
pub use section::{Section, longs};

use crate::config;
use crate::data::BlockState;
use crate::net::chunk::{self as wire, SharedChunk};
use crate::net::versions::{self, Version};
use bytes::Bytes;
use generate::WorldGenerator;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Overworld build limits.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
/// Water is up to the block below this.
pub const SEA_LEVEL: i32 = 63;

/// Memory for chunks that could be made again. A view distance of 10 fits.
const CACHE_LIMIT: usize = 16 * 1024 * 1024;

/// Biomes the generators use, as the server stores them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Biome {
    Plains,
    Forest,
    BirchForest,
    DarkForest,
    Taiga,
    SnowyTaiga,
    SnowyPlains,
    Savanna,
    Desert,
    Beach,
    SnowyBeach,
    River,
    FrozenRiver,
    Ocean,
    ColdOcean,
    WarmOcean,
    WindsweptHills,
    StonyPeaks,
    SnowySlopes,
}

impl Biome {
    pub const ALL: [(Biome, &str); 19] = [
        (Biome::Plains, "minecraft:plains"),
        (Biome::Forest, "minecraft:forest"),
        (Biome::BirchForest, "minecraft:birch_forest"),
        (Biome::DarkForest, "minecraft:dark_forest"),
        (Biome::Taiga, "minecraft:taiga"),
        (Biome::SnowyTaiga, "minecraft:snowy_taiga"),
        (Biome::SnowyPlains, "minecraft:snowy_plains"),
        (Biome::Savanna, "minecraft:savanna"),
        (Biome::Desert, "minecraft:desert"),
        (Biome::Beach, "minecraft:beach"),
        (Biome::SnowyBeach, "minecraft:snowy_beach"),
        (Biome::River, "minecraft:river"),
        (Biome::FrozenRiver, "minecraft:frozen_river"),
        (Biome::Ocean, "minecraft:ocean"),
        (Biome::ColdOcean, "minecraft:cold_ocean"),
        (Biome::WarmOcean, "minecraft:warm_ocean"),
        (Biome::WindsweptHills, "minecraft:windswept_hills"),
        (Biome::StonyPeaks, "minecraft:stony_peaks"),
        (Biome::SnowySlopes, "minecraft:snowy_slopes"),
    ];
}

/// A block's position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// The block that contains a point.
    pub fn at(p: [f64; 3]) -> Self {
        let [x, y, z] = p.map(|c| c.floor() as i32);
        Self { x, y, z }
    }

    pub fn offset(self, [x, y, z]: [i32; 3]) -> Self {
        Self::new(
            self.x.saturating_add(x),
            self.y.saturating_add(y),
            self.z.saturating_add(z),
        )
    }

    pub fn chunk(self) -> ChunkPos {
        (self.x >> 4, self.z >> 4)
    }

    /// The six blocks that touch this one.
    pub fn neighbours(self) -> [BlockPos; 6] {
        Face::ALL.map(|f| self.offset(f.step()))
    }
}

pub type ChunkPos = (i32, i32);

/// A side of a block, with the protocol's numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Down = 0,
    Up = 1,
    North = 2,
    South = 3,
    West = 4,
    East = 5,
}

impl Face {
    pub const ALL: [Face; 6] = [
        Face::Down,
        Face::Up,
        Face::North,
        Face::South,
        Face::West,
        Face::East,
    ];

    pub fn step(self) -> [i32; 3] {
        match self {
            Face::Down => [0, -1, 0],
            Face::Up => [0, 1, 0],
            Face::North => [0, 0, -1],
            Face::South => [0, 0, 1],
            Face::West => [-1, 0, 0],
            Face::East => [1, 0, 0],
        }
    }

    pub fn opposite(self) -> Face {
        Self::ALL[self as usize ^ 1]
    }
}

/// Multiplies instead of the standard library's SipHash: positions are looked up all
/// the time, and nobody gains from choosing colliding ones that are far away.
#[derive(Default)]
struct PosHasher(u64);

impl Hasher for PosHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_i32(b as i32);
        }
    }

    fn write_i32(&mut self, v: i32) {
        self.0 = (self.0 ^ v as u32 as u64)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(29);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[derive(Default)]
struct Slot {
    /// The blocks, if something needed them since the chunk was made.
    blocks: Option<Arc<Chunk>>,
    /// The framed chunk packet per protocol.
    frames: [Option<Bytes>; versions::COUNT],
    used: u32,
    /// The revision of the last change, 0 if it is as generated.
    changed: u64,
}

impl Slot {
    fn size(&self) -> usize {
        let frames: usize = self.frames.iter().flatten().map(Bytes::len).sum();
        frames + self.blocks.as_ref().map_or(0, |c| c.heap_size())
    }
}

#[derive(Default)]
struct Store {
    slots: HashMap<ChunkPos, Slot, BuildHasherDefault<PosHasher>>,
    /// Sum of the slots' sizes.
    bytes: usize,
    clock: u32,
    revision: u64,
}

impl Store {
    /// The slot, marked as used now.
    fn touch(&mut self, at: ChunkPos) -> Option<&mut Slot> {
        self.clock = self.clock.wrapping_add(1);
        let slot = self.slots.get_mut(&at)?;
        slot.used = self.clock;
        Some(slot)
    }

    /// Changes a slot and makes room if the cache got too large.
    fn update(&mut self, at: ChunkPos, limit: usize, f: impl FnOnce(&mut Slot)) {
        self.clock = self.clock.wrapping_add(1);
        let slot = self.slots.entry(at).or_default();
        self.bytes -= slot.size();
        f(slot);
        slot.used = self.clock;
        self.bytes += slot.size();
        if self.bytes > limit {
            self.shrink(limit / 4 * 3);
        }
    }

    /// Forgets the longest unused data that can be made again until `limit` bytes are
    /// left, or nothing but changed chunks.
    fn shrink(&mut self, limit: usize) {
        let mut order: Vec<_> = self.slots.iter().map(|(p, s)| (s.used, *p)).collect();
        order.sort_unstable();
        for (_, at) in order {
            if self.bytes <= limit {
                break;
            }
            let Some(slot) = self.slots.get_mut(&at) else {
                continue;
            };
            self.bytes -= slot.size();
            if slot.changed == 0 {
                self.slots.remove(&at);
            } else {
                slot.frames = Default::default();
                self.bytes += slot.size();
            }
        }
    }
}

/// How a chunk gets to a client.
pub enum Encoded<'a> {
    /// One packet for every position: see [`SharedChunk`].
    Shared(&'a SharedChunk),
    Framed(Bytes),
}

pub struct World {
    generator: Box<dyn WorldGenerator>,
    compression: Option<usize>,
    store: Mutex<Store>,
    /// For generators whose chunks are all the same: that chunk, and its packets.
    same: Option<Arc<Chunk>>,
    shared: [OnceLock<SharedChunk>; versions::COUNT],
    spawn: OnceLock<[f64; 3]>,
    cache_limit: usize,
}

impl World {
    pub fn new(generator: Box<dyn WorldGenerator>, compression: Option<usize>) -> Self {
        Self {
            same: generator
                .same_everywhere()
                .then(|| Arc::new(generator.generate(0, 0))),
            generator,
            compression,
            store: Mutex::default(),
            shared: Default::default(),
            spawn: OnceLock::new(),
            cache_limit: CACHE_LIMIT,
        }
    }

    pub fn from_config(cfg: &config::World, compression: Option<usize>) -> Self {
        let generator: Box<dyn WorldGenerator> = match cfg.generator {
            config::Generator::Flat => Box::new(generate::Flat),
            config::Generator::Noise => Box::new(generate::Noise::new(cfg.seed)),
        };
        Self::new(generator, compression)
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        // Every method leaves the store valid between statements.
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_flat(&self) -> bool {
        self.same.is_some()
    }

    /// Where players appear. The first call works it out, which can take milliseconds.
    pub fn spawn(&self) -> [f64; 3] {
        *self.spawn.get_or_init(|| {
            let (x, z) = self.generator.spawn_column();
            let chunk = self.generator.generate(x >> 4, z >> 4);
            let y = chunk.surface((x & 15) as usize, (z & 15) as usize);
            [x as f64 + 0.5, y as f64, z as f64 + 0.5]
        })
    }

    /// The chunk's blocks as they are now, generating them if needed.
    fn chunk(&self, at: ChunkPos) -> Arc<Chunk> {
        if let Some(slot) = self.lock().touch(at)
            && let Some(c) = &slot.blocks
        {
            return c.clone();
        }
        if let Some(c) = &self.same {
            return c.clone();
        }
        let made = Arc::new(self.generator.generate(at.0, at.1));
        let mut out = made.clone();
        self.lock().update(at, self.cache_limit, |slot| {
            // Someone else may have made and even changed it meanwhile.
            out = slot.blocks.get_or_insert(made).clone();
        });
        out
    }

    /// The block at a position; air above and below the world.
    pub fn block(&self, p: BlockPos) -> BlockState {
        if !(MIN_Y..MIN_Y + HEIGHT).contains(&p.y) {
            return BlockState::AIR;
        }
        self.chunk(p.chunk())
            .get((p.x & 15) as usize, p.y, (p.z & 15) as usize)
    }

    /// Changes a block and returns the old one; `None` outside the world's height.
    pub fn set(&self, p: BlockPos, state: BlockState) -> Option<BlockState> {
        let (x, z) = ((p.x & 15) as usize, (p.z & 15) as usize);
        let made = self.chunk(p.chunk());
        let mut store = self.lock();
        let revision = store.revision + 1;
        let mut old = None;
        store.update(p.chunk(), usize::MAX, |slot| {
            let chunk = slot.blocks.get_or_insert(made);
            // The chunk's own list of sections is copied if someone is reading it;
            // of the blocks, only the section that changes.
            old = Arc::make_mut(chunk).set(x, p.y, z, state);
            slot.changed = revision;
            slot.frames = Default::default();
        });
        store.revision = revision;
        old
    }

    /// Goes up with every change.
    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// Whether the chunk was changed after the given revision.
    pub fn changed_since(&self, at: ChunkPos, revision: u64) -> bool {
        self.lock()
            .slots
            .get(&at)
            .is_some_and(|s| s.changed > revision)
    }

    /// The chunk's packet if it does not have to be made.
    pub fn ready(&self, v: &Version, at: ChunkPos) -> Option<Encoded<'_>> {
        let mut store = self.lock();
        match store.touch(at) {
            Some(slot) if slot.frames[v.index()].is_some() => {
                slot.frames[v.index()].clone().map(Encoded::Framed)
            }
            Some(slot) if slot.changed > 0 => None,
            _ => {
                drop(store);
                let c = self.same.as_ref()?;
                Some(Encoded::Shared(
                    self.shared[v.index()].get_or_init(|| SharedChunk::new(c, v)),
                ))
            }
        }
    }

    /// Makes the chunk's packet and remembers it. Takes about a millisecond: call it
    /// where that blocks nobody.
    pub fn encode(&self, v: &Version, at: ChunkPos) -> Bytes {
        let known = self.lock().touch(at).map(|s| {
            let frame = s.frames[v.index()].clone();
            (frame, s.blocks.clone(), s.changed)
        });
        let (frame, blocks, changed) = known.unwrap_or_default();
        if let Some(frame) = frame {
            return frame;
        }
        let blocks = blocks
            .or_else(|| self.same.clone())
            .unwrap_or_else(|| Arc::new(self.generator.generate(at.0, at.1)));
        let frame = wire::framed(&blocks, v, at, self.compression);
        self.lock().update(at, self.cache_limit, |slot| {
            if slot.changed == changed {
                slot.frames[v.index()] = Some(frame.clone());
            }
        });
        frame
    }

    /// Forgets everything that can be made again.
    pub fn trim(&self) {
        let mut store = self.lock();
        store.shrink(0);
        store.slots.shrink_to_fit();
    }

    /// Chunks in memory.
    pub fn chunks(&self) -> usize {
        self.lock().slots.len()
    }

    #[cfg(test)]
    pub fn cached(&self) -> (usize, usize) {
        let s = self.lock();
        assert_eq!(s.bytes, s.slots.values().map(Slot::size).sum::<usize>());
        (s.slots.len(), s.bytes)
    }

    #[cfg(test)]
    pub fn flat() -> Arc<Self> {
        Arc::new(Self::new(Box::new(generate::Flat), Some(256)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::block;

    fn v(protocol: i32) -> &'static Version {
        versions::get(protocol).unwrap()
    }

    #[test]
    fn every_biome_exists_in_every_version() {
        for (i, (b, name)) in Biome::ALL.iter().enumerate() {
            assert_eq!(*b as usize, i);
            for p in [775, 776, 777] {
                let r = v(p).data.registry("minecraft:worldgen/biome").unwrap();
                assert!(r.index_of(name).is_some(), "{name} in {p}");
            }
        }
    }

    #[test]
    fn positions() {
        assert_eq!(BlockPos::new(-1, 5, 16).chunk(), (-1, 1));
        assert_eq!(BlockPos::at([-0.1, 64.9, 3.0]), BlockPos::new(-1, 64, 3));
        for f in Face::ALL {
            let p = BlockPos::new(1, 2, 3);
            assert_eq!(p.offset(f.step()).offset(f.opposite().step()), p);
        }
        // The edge of the number range does not overflow.
        BlockPos::new(i32::MAX, i32::MIN, i32::MAX).neighbours();
    }

    #[test]
    fn a_flat_world_costs_nothing_until_it_changes() {
        let w = World::flat();
        assert_eq!(w.spawn(), [0.5, -60.0, 0.5]);
        let grass = BlockPos::new(1000, -61, -1000);
        assert_eq!(w.block(grass).block(), block::GRASS_BLOCK);
        assert!(matches!(
            w.ready(v(777), grass.chunk()),
            Some(Encoded::Shared(_))
        ));
        assert_eq!(w.cached(), (0, 0));

        let before = w.revision();
        assert_eq!(
            w.set(grass, BlockState::AIR).unwrap().block(),
            block::GRASS_BLOCK
        );
        assert!(w.block(grass).is_air());
        assert!(w.changed_since(grass.chunk(), before));
        assert!(!w.changed_since(grass.chunk(), w.revision()));
        assert!(w.ready(v(777), grass.chunk()).is_none(), "encoded anew");
        let frame = w.encode(v(777), grass.chunk());
        assert!(matches!(
            w.ready(v(777), grass.chunk()),
            Some(Encoded::Framed(f)) if f == frame
        ));
        // Its neighbours are still the shared one.
        assert!(matches!(w.ready(v(777), (0, 0)), Some(Encoded::Shared(_))));
        assert_eq!(
            w.block(BlockPos::new(0, -61, 0)).block(),
            block::GRASS_BLOCK
        );

        w.trim();
        assert_eq!(w.cached().0, 1, "changes are never forgotten");
        assert!(w.block(grass).is_air());
        assert_eq!(w.set(BlockPos::new(0, 320, 0), BlockState(1)), None);
        assert_eq!(w.block(BlockPos::new(0, -65, 0)), BlockState::AIR);
    }

    #[test]
    fn the_cache_is_bounded_and_keeps_changes() {
        let mut w = World::new(Box::new(generate::Noise::new(1)), Some(256));
        w.cache_limit = 100_000;
        let dug = BlockPos::new(3, 10, 3);
        w.set(dug, block::GLASS.state());
        for x in 0..60 {
            w.encode(v(775), (x, 0));
        }
        let (slots, bytes) = w.cached();
        assert!(
            bytes <= 100_000 && slots < 60,
            "{slots} slots, {bytes} bytes"
        );
        assert_eq!(w.block(dug).block(), block::GLASS);
        w.trim();
        assert_eq!(w.cached().0, 1);
        assert_eq!(w.block(dug).block(), block::GLASS);

        // An unchanged chunk that was forgotten comes back the same.
        let p = BlockPos::new(100, 30, 100);
        let was = w.block(p);
        w.trim();
        assert_eq!(w.block(p), was);
    }

    #[test]
    fn a_change_while_encoding_wins() {
        let w = World::flat();
        let p = BlockPos::new(0, -61, 0);
        w.set(p, block::STONE.state());
        let old = w.encode(v(777), (0, 0));
        w.set(p, block::DIRT.state());
        assert!(w.ready(v(777), (0, 0)).is_none());
        assert_ne!(w.encode(v(777), (0, 0)), old);
    }
}
