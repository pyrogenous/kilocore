//! The world: chunks made on demand by a [`WorldGenerator`] and changed by players.
//!
//! Nothing is kept for long that can be made again. Chunks nobody changed, their blocks
//! and the encoded packets their viewers got, are in a cache of limited size; they come
//! back from the generator when something needs them. A changed chunk owns copies of the
//! sections that differ and stays in memory until it is saved; then it comes back from
//! there ([`crate::save`]).
//!
//! Fluids, falling blocks and redstone will schedule their ticks next to [`Store`].

mod biome;
mod chunk;
mod contents;
pub mod generate;
mod light;
mod maker;
mod section;

pub use biome::{Biome, Biomes};
pub use chunk::Chunk;
pub use contents::{Contents, Fire, menu_of, works};
pub use light::Light;
pub use maker::Maker;
pub use section::{Section, VOLUME, longs, pack_longs};

use crate::config;
use crate::data::BlockState;
use crate::net::chunk::{self as wire, SharedChunk};
use crate::net::versions::{self, Version};
use crate::save::nbt::Compound;
use crate::save::{Land, Save, Terrain};
use bytes::Bytes;
use generate::WorldGenerator;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Overworld build limits.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
/// Water is up to the block below this.
pub const SEA_LEVEL: i32 = 63;

/// Memory for chunks that could be made again. A view distance of 10 fits.
const CACHE_LIMIT: usize = 16 * 1024 * 1024;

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
    /// The revision of the last change, 0 if there was none since it was loaded.
    changed: u64,
    /// The last change that is on disk.
    saved: u64,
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
    /// The latest change of a chunk that was saved and forgotten.
    forgotten: u64,
    /// Chunks whose blocks are in use, in order: see [`World::keep`].
    kept: Vec<ChunkPos>,
    /// Blocks that work by themselves in chunks that came into memory.
    working: Vec<BlockPos>,
}

impl Store {
    /// The slot, marked as used now.
    fn touch(&mut self, at: ChunkPos) -> Option<&mut Slot> {
        self.clock = self.clock.wrapping_add(1);
        let slot = self.slots.get_mut(&at)?;
        slot.used = self.clock;
        Some(slot)
    }

    fn find_working(&mut self, chunk: &Chunk) {
        for (p, c) in &chunk.contents {
            let block = chunk.get((p.x & 15) as usize, p.y, (p.z & 15) as usize);
            if works(block.block(), Some(c)) {
                self.working.push(*p);
            }
        }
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
    /// left, or nothing but chunks with changes that are not saved.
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
            if slot.blocks.is_some() && self.kept.binary_search(&at).is_ok() {
                continue;
            }
            self.bytes -= slot.size();
            if slot.changed == slot.saved {
                self.forgotten = self.forgotten.max(slot.changed);
                self.slots.remove(&at);
            } else {
                slot.frames = Default::default();
                self.bytes += slot.size();
            }
        }
    }
}

/// The game's structures. Without them, the land is as it would be with them switched
/// off.
fn structures() -> Option<Arc<generate::pack::Pack>> {
    match generate::pack::Pack::find(std::path::Path::new("cache")) {
        Ok(pack) => Some(Arc::new(pack)),
        Err(e) => {
            tracing::warn!("there will be no structures: {e}; see docs/guide/structures.md");
            None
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
    save: Save,
    seed: i64,
}

impl World {
    /// A world that is gone when the server stops.
    #[cfg(test)]
    pub fn new(generator: Box<dyn WorldGenerator>, compression: Option<usize>) -> Self {
        Self::with_save(generator, compression, Save::default())
    }

    pub fn with_save(
        generator: Box<dyn WorldGenerator>,
        compression: Option<usize>,
        save: Save,
    ) -> Self {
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
            save,
            seed: 0,
        }
    }

    /// Opens the world in the folder from the settings, or starts a new one there.
    pub fn from_config(cfg: &config::World, compression: Option<usize>) -> io::Result<Self> {
        let wanted = Terrain {
            seed: cfg.seed.0,
            land: match cfg.generator {
                config::Generator::Flat => Land::Flat,
                config::Generator::Noise => Land::Natural,
            },
            structures: cfg.features.structures,
        };
        let (save, terrain) = Save::open(&cfg.folder, wanted).map_err(|e| {
            io::Error::new(e.kind(), format!("world {}: {e}", cfg.folder.display()))
        })?;
        if (terrain.seed, terrain.land) != (wanted.seed, wanted.land) {
            tracing::info!(
                "the world in {} goes on with its own seed {} and {} terrain",
                cfg.folder.display(),
                terrain.seed,
                match terrain.land {
                    Land::Natural => "natural",
                    Land::Flat => "flat",
                    Land::Void => "no",
                }
            );
        }
        let generator: Box<dyn WorldGenerator> = if terrain.land == Land::Flat {
            Box::new(generate::Flat)
        } else if terrain.land == Land::Void {
            Box::new(generate::Void)
        } else {
            let parts = generate::Parts {
                no_caves: !cfg.features.caves,
                no_ores: !cfg.features.ores,
                no_plants: !cfg.features.plants,
                structures: cfg.features.structures.then(structures).flatten(),
            };
            Box::new(generate::Natural::new(terrain.seed, parts))
        };
        Ok(Self {
            seed: terrain.seed,
            ..Self::with_save(generator, compression, save)
        })
    }

    pub fn seed(&self) -> i64 {
        self.seed
    }

    pub fn save(&self) -> &Save {
        &self.save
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
            if let Some([x, y, z]) = self.save.spawn() {
                return [x as f64 + 0.5, y as f64, z as f64 + 0.5];
            }
            let [x, y, z] = self.generator.spawn().unwrap_or_else(|| {
                let y = self.generator.generate(0, 0).surface(0, 0);
                [0, y, 0]
            });
            if let Err(e) = self.save.set_spawn([x, y, z]) {
                tracing::error!("could not save where players appear: {e}");
            }
            [x as f64 + 0.5, y as f64, z as f64 + 0.5]
        })
    }

    /// The chunk as it was saved or, if it never was, as it is generated.
    fn make(&self, at: ChunkPos) -> Arc<Chunk> {
        match (self.save.load_chunk(at), &self.same) {
            (Some(saved), _) => Arc::new(saved),
            (None, Some(same)) => same.clone(),
            (None, None) => Arc::new(self.generator.generate(at.0, at.1)),
        }
    }

    /// The chunk's blocks as they are now, loading or generating them if needed.
    pub fn chunk(&self, at: ChunkPos) -> Arc<Chunk> {
        loop {
            let mut store = self.lock();
            if let Some(slot) = store.touch(at)
                && let Some(c) = &slot.blocks
            {
                return c.clone();
            }
            let forgotten = store.forgotten;
            drop(store);
            let made = self.make(at);
            if self.same.as_ref().is_some_and(|s| Arc::ptr_eq(s, &made)) {
                return made;
            }
            let mut store = self.lock();
            if store.forgotten != forgotten {
                // It may have been changed, saved and forgotten since we looked.
                continue;
            }
            let mut out = made.clone();
            store.update(at, self.cache_limit, |slot| {
                // Someone else may have made and even changed it meanwhile.
                out = slot.blocks.get_or_insert(made).clone();
            });
            store.find_working(&out);
            return out;
        }
    }

    /// The block at a position; air above and below the world.
    pub fn block(&self, p: BlockPos) -> BlockState {
        if !(MIN_Y..MIN_Y + HEIGHT).contains(&p.y) {
            return BlockState::AIR;
        }
        self.chunk(p.chunk())
            .get((p.x & 15) as usize, p.y, (p.z & 15) as usize)
    }

    /// The block if its chunk is in memory; for things that can wait a moment.
    pub fn block_in_memory(&self, p: BlockPos) -> Option<BlockState> {
        self.in_memory(p.chunk()).then(|| self.block(p))
    }

    /// Whether the chunk's blocks can be looked at without making or loading them.
    pub fn in_memory(&self, at: ChunkPos) -> bool {
        let store = self.lock();
        match store.slots.get(&at) {
            Some(slot) if slot.blocks.is_some() => true,
            Some(slot) if slot.changed > 0 => false,
            _ => self.same.is_some() && self.save.has_chunk(at) == Some(false),
        }
    }

    /// Keeps the blocks of these chunks in memory, and only the ones of these, no matter
    /// how much it is. Returns those that are not there yet, for [`Maker::load`].
    pub fn keep(&self, mut chunks: Vec<ChunkPos>) -> Vec<ChunkPos> {
        chunks.sort_unstable();
        chunks.dedup();
        let missing = chunks.iter().filter(|c| !self.in_memory(**c)).copied();
        let missing = missing.collect();
        self.lock().kept = chunks;
        missing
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
            let chunk = Arc::make_mut(chunk);
            old = chunk.set(x, p.y, z, state);
            if old.is_some_and(|old| old.block() != state.block()) {
                chunk.set_contents(p, None);
            }
            slot.changed = revision;
            slot.frames = Default::default();
        });
        store.revision = revision;
        old
    }

    /// What a block holds.
    pub fn contents(&self, p: BlockPos) -> Option<Arc<Contents>> {
        self.chunk(p.chunk()).contents(p).cloned()
    }

    /// Changes what a block holds. Clients do not see it in the chunk.
    pub fn set_contents(&self, p: BlockPos, new: Contents) {
        let made = self.chunk(p.chunk());
        let mut store = self.lock();
        let revision = store.revision + 1;
        store.update(p.chunk(), usize::MAX, |slot| {
            let chunk = slot.blocks.get_or_insert(made);
            let new = (!new.is_empty()).then_some(new);
            Arc::make_mut(chunk).set_contents(p, new);
            slot.changed = revision;
        });
        store.revision = revision;
    }

    /// Blocks that work by themselves and came into memory since the last call. Some may
    /// be listed more than once.
    pub fn take_working(&self) -> Vec<BlockPos> {
        std::mem::take(&mut self.lock().working)
    }

    /// Lets out the mobs that structures in these chunks came with, as far as the chunks
    /// are in memory. The chunks count as changed: what is made again has no mobs.
    pub fn take_settlers(&self, chunks: &[ChunkPos]) -> Vec<Compound> {
        let mut store = self.lock();
        let mut out = Vec::new();
        for at in chunks {
            let full = |s: &Slot| s.blocks.as_ref().is_some_and(|c| !c.settlers.is_empty());
            if !store.slots.get(at).is_some_and(full) {
                continue;
            }
            let revision = store.revision + 1;
            store.update(*at, usize::MAX, |slot| {
                if let Some(chunk) = &mut slot.blocks {
                    out.append(&mut Arc::make_mut(chunk).settlers);
                }
                slot.changed = revision;
            });
            store.revision = revision;
        }
        out
    }

    /// Goes up with every change.
    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// Whether the chunk was changed after the given revision.
    pub fn changed_since(&self, at: ChunkPos, revision: u64) -> bool {
        let store = self.lock();
        match store.slots.get(&at) {
            Some(s) if s.changed > 0 => s.changed > revision,
            // Saved and forgotten: it may have been this one.
            _ => store.forgotten > revision && self.save.has_chunk(at) != Some(false),
        }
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
                if self.save.has_chunk(at) != Some(false) {
                    return None;
                }
                Some(Encoded::Shared(
                    self.shared[v.index()].get_or_init(|| SharedChunk::new(c, v)),
                ))
            }
        }
    }

    /// Makes the chunk's packet and remembers it. Takes some milliseconds: call it
    /// where that blocks nobody.
    pub fn encode(&self, v: &Version, at: ChunkPos) -> Bytes {
        loop {
            let mut store = self.lock();
            let forgotten = store.forgotten;
            let known = store.touch(at).map(|s| {
                let frame = s.frames[v.index()].clone();
                (frame, s.blocks.clone(), s.changed)
            });
            drop(store);
            let (frame, blocks, changed) = known.unwrap_or_default();
            if let Some(frame) = frame {
                return frame;
            }
            let blocks = blocks.unwrap_or_else(|| self.make(at));
            let frame = wire::framed(&blocks, v, at, self.compression);
            let mut store = self.lock();
            if store.forgotten != forgotten {
                continue;
            }
            store.update(at, self.cache_limit, |slot| {
                if slot.changed == changed {
                    slot.frames[v.index()] = Some(frame.clone());
                    // Making them again would take longer than they are large.
                    if self.same.is_none() && slot.blocks.is_none() {
                        slot.blocks = Some(blocks.clone());
                    }
                }
            });
            store.find_working(&blocks);
            return frame;
        }
    }

    /// Writes the chunks that changed since the last time and returns how many.
    pub fn save_chunks(&self) -> io::Result<usize> {
        if !self.save.on_disk() {
            return Ok(0);
        }
        let changed: HashMap<ChunkPos, (Arc<Chunk>, u64)> = self
            .lock()
            .slots
            .iter()
            .filter(|(_, s)| s.changed > s.saved)
            .filter_map(|(at, s)| Some((*at, (s.blocks.clone()?, s.changed))))
            .collect();
        let chunks = changed.iter().map(|(at, (c, _))| (*at, &**c));
        self.save.save_chunks(chunks, |done| {
            let mut store = self.lock();
            for at in done {
                if let Some(slot) = store.slots.get_mut(at) {
                    slot.saved = changed[at].1;
                }
            }
        })?;
        let (mut store, limit) = (self.lock(), self.cache_limit);
        if store.bytes > limit {
            store.shrink(limit / 4 * 3);
        }
        Ok(changed.len())
    }

    /// Forgets what was only needed while new land was made. Call it now and then.
    pub fn forget_old(&self) {
        self.generator.forget_old();
    }

    /// Forgets everything that can be made again.
    pub fn trim(&self) {
        let mut store = self.lock();
        store.kept = Vec::new();
        store.shrink(0);
        store.slots.shrink_to_fit();
        drop(store);
        self.generator.trim();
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
    fn who_lives_in_new_land_comes_out_once() {
        struct Town;
        impl WorldGenerator for Town {
            fn generate(&self, x: i32, z: i32) -> Chunk {
                let mut chunk = generate::Flat.generate(x, z);
                if x == 0 {
                    let someone = Compound::default().with("id", "minecraft:villager");
                    chunk.settlers.push(someone);
                }
                chunk
            }
        }
        let w = World::new(Box::new(Town), None);
        let around = [(0, 0), (1, 0), (0, 5)];
        assert!(w.take_settlers(&around).is_empty(), "not made yet");
        for at in around {
            w.chunk(at);
        }
        let before = w.revision();
        assert_eq!(w.take_settlers(&around).len(), 2);
        assert!(w.take_settlers(&around).is_empty());
        // Saved, so that making the land again does not bring them back.
        assert!(w.changed_since((0, 0), before) && !w.changed_since((1, 0), before));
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
        let mut w = World::new(Box::new(generate::Hills(1)), Some(256));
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
    fn saved_chunks_are_forgotten_and_come_back() {
        let dir = crate::save::tests::Folder::new("world");
        let terrain = Terrain {
            seed: 1,
            land: Land::Flat,
            structures: false,
        };
        let open = || {
            let (save, _) = Save::open(dir.path(), terrain).unwrap();
            World::with_save(Box::new(generate::Flat), Some(256), save)
        };
        let w = open();
        let (a, b) = (BlockPos::new(5, 70, 5), BlockPos::new(-500, -61, 9));
        w.set(a, block::GLASS.state());
        let before = w.revision();
        w.set(b, block::STONE.state());
        assert_eq!(w.save_chunks().unwrap(), 2);
        assert_eq!(w.save_chunks().unwrap(), 0);
        w.trim();
        assert_eq!(w.cached().0, 0);
        assert!(w.ready(v(777), a.chunk()).is_none(), "not the shared one");
        assert!(w.ready(v(777), (9, 9)).is_some());
        assert!(w.changed_since(b.chunk(), before), "even if forgotten");
        assert!(!w.changed_since((9, 9), 0));
        w.encode(v(777), a.chunk());
        assert_eq!(w.block(a).block(), block::GLASS);
        // A change after loading is saved again.
        w.set(a, block::DIRT.state());
        assert_eq!(w.save_chunks().unwrap(), 1);
        assert_eq!(w.spawn(), [0.5, -60.0, 0.5]);
        drop(w);

        let w = open();
        assert_eq!(w.block(a).block(), block::DIRT);
        assert_eq!(w.block(b).block(), block::STONE);
        assert_eq!(w.spawn(), [0.5, -60.0, 0.5]);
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
