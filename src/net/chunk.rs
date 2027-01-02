//! Chunk encoding for Level Chunk With Light (protocols 775–777).
//!
//! Layout, checked against the 26.x clients (`ClientboundLevelChunkPacketData`,
//! `LevelChunkSection`, `PalettedContainer`, `ClientboundLightUpdatePacketData`):
//!
//! ```text
//! Int x, Int z
//! heightmaps: VarInt count, (VarInt type, VarInt n, Long[n])*
//! data: VarInt length, sections
//!   section: Short block count, Short fluid count, blocks container, biomes container
//!   container: Byte bits, palette (bits 0: VarInt value; else VarInt n, VarInt[n]),
//!              Long[] data (length implied by bits, no prefix)
//! block entities: VarInt n, (Byte x and z, Short y, VarInt type, NBT or a zero)*
//! light: BitSet sky, BitSet block, BitSet empty sky, BitSet empty block,
//!        VarInt n, (VarInt 2048, Byte[2048])* sky, VarInt n, (...)* block
//! BitSet: 26.3 sends `BitSet.toByteArray()` (VarInt length, little-endian bytes);
//!         26.1 and 26.2 send `toLongArray()` (VarInt count, big-endian longs).
//! ```
//!
//! Sections are stored in memory with the bit layout the protocol uses, so encoding
//! most of them is a copy of the longs and a translation of the palette.

use super::compression::Prebuilt;
use super::conn;
use super::varint;
use super::versions::Version;
use crate::data::Place;
use crate::save::nbt::{Compound, Tag};
use crate::world::{
    Biome, Biomes, BlockPos, Chunk, ChunkPos, HEIGHT, Light, SECTIONS, Section, VOLUME, longs,
    menu_of, pack_longs,
};
use bytes::Bytes;

/// Heightmap types the client uses: WORLD_SURFACE, MOTION_BLOCKING,
/// MOTION_BLOCKING_NO_LEAVES (`Heightmap$Types` ids, usage CLIENT).
const CLIENT_HEIGHTMAPS: [i32; 3] = [1, 4, 5];

/// A chunk that is the same at every position: the packet after the coordinates is
/// built and compressed once per protocol and shared by every player (see
/// [`Prebuilt`]).
pub struct SharedChunk {
    /// Packet id as a VarInt, so building a head never allocates.
    id: Vec<u8>,
    body: Prebuilt,
}

impl SharedChunk {
    pub fn new(chunk: &Chunk, v: &Version) -> Self {
        let mut id = Vec::with_capacity(5);
        varint_into(v.data.ids.chunk, &mut id);
        let mut tail = Vec::with_capacity(64 * 1024);
        write_tail(chunk, v, &mut tail);
        Self {
            id,
            body: Prebuilt::new(tail),
        }
    }

    /// The bytes before the shared tail: packet id, chunk x, chunk z.
    pub fn head(&self, (x, z): ChunkPos) -> ([u8; 13], usize) {
        let mut head = [0u8; 13];
        let n = self.id.len();
        head[..n].copy_from_slice(&self.id);
        head[n..n + 4].copy_from_slice(&x.to_be_bytes());
        head[n + 4..n + 8].copy_from_slice(&z.to_be_bytes());
        (head, n + 8)
    }

    pub fn body(&self) -> &Prebuilt {
        &self.body
    }
}

/// The whole packet for one chunk, framed and compressed.
pub fn framed(chunk: &Chunk, v: &Version, (x, z): ChunkPos, compression: Option<usize>) -> Bytes {
    let mut body = Vec::with_capacity(96 * 1024);
    varint_into(v.data.ids.chunk, &mut body);
    body.extend_from_slice(&x.to_be_bytes());
    body.extend_from_slice(&z.to_be_bytes());
    write_tail(chunk, v, &mut body);
    let mut out = Vec::new();
    conn::frame(&body, compression, &mut out);
    out.into()
}

/// Everything after the coordinates.
fn write_tail(chunk: &Chunk, v: &Version, out: &mut Vec<u8>) {
    let light = Light::of(chunk);

    varint_into(CLIENT_HEIGHTMAPS.len() as i32, out);
    let bits = 32 - (HEIGHT as u32).leading_zeros(); // values 0..=HEIGHT: 9 bits
    let per_long = 64 / bits as usize;
    for (kind, heights) in CLIENT_HEIGHTMAPS.iter().zip(&light.heights) {
        varint_into(*kind, out);
        varint_into(heights.len().div_ceil(per_long) as i32, out);
        for group in heights.chunks(per_long) {
            let long = group.iter().rev().fold(0u64, |l, &h| l << bits | h as u64);
            out.extend_from_slice(&long.to_be_bytes());
        }
    }

    let mut data = Vec::with_capacity(48 * 1024);
    for (s, biomes) in chunk.sections.iter().zip(&chunk.biomes) {
        write_section(s, v, &mut data);
        write_biomes(biomes, v, &mut data);
    }
    varint_into(data.len() as i32, out);
    out.extend_from_slice(&data);
    write_block_entities(chunk, v, out);

    // Light sections run from one below the world to one above it. Above the ones that
    // were worked out the sky is clear.
    let all = (1u64 << (SECTIONS + 2)) - 1;
    let mask = |lit: &dyn Fn(usize) -> bool| {
        (0..SECTIONS + 2)
            .filter(|&s| s > 0 && lit(s - 1))
            .fold(0u64, |m, s| m | 1 << s)
    };
    let sky_at = |s: usize| light.sky.get(s).unwrap_or(&[0xff; 2048]);
    let dark = |a: &[u8; 2048]| a.iter().all(|&b| b == 0);
    let sky = mask(&|s| !dark(sky_at(s)));
    let block = mask(&|s| light.block.get(s).is_some_and(|a| !dark(a)));
    for m in [sky, block, all & !sky, all & !block] {
        bitset_into(m, v.layout.bitset_as_bytes, out);
    }
    for (m, block_light) in [(sky, false), (block, true)] {
        varint_into(m.count_ones() as i32, out);
        for s in (0..=SECTIONS).filter(|s| m >> (s + 1) & 1 != 0) {
            varint_into(2048, out);
            out.extend_from_slice(if block_light {
                &light.block[s]
            } else {
                sky_at(s)
            });
        }
    }
}

/// Clients only draw a chest or a sign if it is listed here. What is in a chest is
/// nobody's business until it is opened; what is on a sign everyone can see.
fn write_block_entities(chunk: &Chunk, v: &Version, out: &mut Vec<u8>) {
    let (mut n, mut list) = (0, Vec::new());
    let contents: Vec<_> = chunk.contents.iter().collect();
    chunk.with_entities(|x, y, z, state| {
        let block = state.block();
        let kind = match (block.entity(), v.layout.bed_entity) {
            (Some(kind), _) => v.data.block_entity(kind),
            (None, Some(bed)) if block.place() == Place::Bed => bed,
            _ => return,
        };
        n += 1;
        list.push((x << 4 | z) as u8);
        list.extend_from_slice(&(y as i16).to_be_bytes());
        varint_into(kind, &mut list);
        let here = |p: &BlockPos| (p.x & 15, p.y, p.z & 15) == (x as i32, y, z as i32);
        let data = contents.iter().find(|c| here(&c.0));
        match data.and_then(|c| c.1.other.as_ref()) {
            Some(shown) if menu_of(block).is_none() => {
                list.extend_from_slice(&Tag::Compound(Compound::clone(shown)).to_network());
            }
            _ => list.push(0),
        }
    });
    varint_into(n, out);
    out.extend_from_slice(&list);
}

fn varint_into(v: i32, out: &mut Vec<u8>) {
    varint::encode(v, out);
}

/// A BitSet as the protocol sends it (see the module docs for the two forms).
fn bitset_into(mask: u64, as_bytes: bool, out: &mut Vec<u8>) {
    if as_bytes {
        // Java's toByteArray: little-endian, without trailing zero bytes.
        let n = (64 - mask.leading_zeros()).div_ceil(8) as usize;
        varint_into(n as i32, out);
        out.extend_from_slice(&mask.to_le_bytes()[..n]);
    } else if mask == 0 {
        varint_into(0, out);
    } else {
        varint_into(1, out);
        out.extend_from_slice(&mask.to_be_bytes());
    }
}

/// Bits that hold every number below `n`.
fn bits_for(n: usize) -> usize {
    (usize::BITS - n.saturating_sub(1).leading_zeros()) as usize
}

fn pack_into(values: impl Iterator<Item = u64>, bits: usize, out: &mut Vec<u8>) {
    for long in pack_longs(values, bits) {
        out.extend_from_slice(&long.to_be_bytes());
    }
}

fn write_section(s: &Section, v: &Version, out: &mut Vec<u8>) {
    let counts = |blocks: u16, fluids: u16, out: &mut Vec<u8>| {
        out.extend_from_slice(&blocks.to_be_bytes());
        out.extend_from_slice(&fluids.to_be_bytes());
    };
    let Some(view) = s.view() else {
        let state = s.get(0);
        let full = |on: bool| if on { 4096 } else { 0 };
        counts(full(!state.is_air()), full(state.has_fluid()), out);
        out.push(0);
        varint_into(v.data.state(state.0), out);
        return;
    };
    counts(view.blocks, view.fluids, out);
    if view.palette.is_empty() {
        // More kinds of blocks than a palette is good for: the client's own numbering,
        // whose width depends on how many states its version has.
        let bits = bits_for(v.data.state_count as usize);
        out.push(bits as u8);
        let mut states = Vec::with_capacity(4096);
        s.for_each(|_, b| states.push(v.data.state(b.0) as u64));
        pack_into(states.into_iter(), bits, out);
        return;
    }
    // Indices of 5 to 7 bits are sent as whole bytes, which the client accepts for a
    // palette of any size: zlib finds repeated blocks only where bytes repeat, and the
    // packet gets about 5% smaller.
    let wide = view.bits > 4;
    out.push(if wide { 8 } else { view.bits });
    varint_into(view.palette.len() as i32, out);
    for state in view.palette {
        varint_into(v.data.state(state.0), out);
    }
    debug_assert_eq!(view.data.len(), longs(view.bits as usize));
    if wide && view.bits != 8 {
        let (bits, per_long) = (view.bits as usize, 64 / view.bits as usize);
        let index = |i: usize| view.data[i / per_long] >> (i % per_long * bits) & ((1 << bits) - 1);
        pack_into((0..VOLUME).map(index), 8, out);
        return;
    }
    for long in view.data {
        out.extend_from_slice(&long.to_be_bytes());
    }
}

/// The biomes container: 4×4×4 cells.
fn write_biomes(biomes: &Biomes, v: &Version, out: &mut Vec<u8>) {
    let id = |b: Biome| b.id_in(v);
    let biomes = match biomes {
        Biomes::Uniform(b) => {
            out.push(0);
            varint_into(id(*b), out);
            return;
        }
        Biomes::Cells(cells) => cells,
    };
    let mut palette: Vec<Biome> = Vec::new();
    for b in biomes.iter() {
        if !palette.contains(b) {
            palette.push(*b);
        }
    }
    if palette.len() == 1 {
        out.push(0);
        varint_into(id(palette[0]), out);
        return;
    }
    let bits = bits_for(palette.len());
    if bits <= 3 {
        out.push(bits as u8);
        varint_into(palette.len() as i32, out);
        for b in &palette {
            varint_into(id(*b), out);
        }
        let index = |b: &Biome| palette.iter().position(|p| p == b).unwrap_or(0) as u64;
        pack_into(biomes.iter().map(index), bits, out);
    } else {
        let registry = v.data.registry("minecraft:worldgen/biome");
        let bits = bits_for(registry.map_or(0, |r| r.entries.len()));
        out.push(bits as u8);
        pack_into(biomes.iter().map(|b| id(*b) as u64), bits, out);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::data::{BlockState, block};
    use crate::net::buf::Reader;
    use crate::net::versions;
    use crate::world::generate::{Flat, Hills, WorldGenerator};
    use crate::world::{Contents, MIN_Y, SEA_LEVEL};
    use std::sync::Arc;

    fn v(protocol: i32) -> &'static Version {
        versions::get(protocol).unwrap()
    }

    fn flat(protocol: i32) -> SharedChunk {
        SharedChunk::new(&Flat.generate(0, 0), v(protocol))
    }

    /// One value per entry, in the client's IDs.
    fn container(r: &mut Reader<'_>, entries: usize, max_palette: usize) -> Vec<i32> {
        let bits = r.u8().unwrap() as usize;
        if bits == 0 {
            return vec![r.varint().unwrap(); entries];
        }
        let palette: Option<Vec<i32>> = (bits <= max_palette).then(|| {
            let n = r.varint().unwrap() as usize;
            (0..n).map(|_| r.varint().unwrap()).collect()
        });
        let per = 64 / bits;
        let longs: Vec<u64> = (0..entries.div_ceil(per))
            .map(|_| r.i64().unwrap() as u64)
            .collect();
        (0..entries)
            .map(|i| {
                let raw = longs[i / per] >> (i % per * bits) & ((1 << bits) - 1);
                palette.as_ref().map_or(raw as i32, |p| p[raw as usize])
            })
            .collect()
    }

    pub struct Decoded {
        pub heights: Vec<Vec<u64>>,
        /// (blocks, fluids, states, biomes) per section.
        pub sections: Vec<(i16, i16, Vec<i32>, Vec<i32>)>,
        pub sky: Vec<Option<Vec<u8>>>,
        pub block: Vec<Option<Vec<u8>>>,
    }

    /// Reads everything after the coordinates the way a client does.
    pub fn decode_tail(tail: &[u8], v: &Version) -> Decoded {
        let mut r = Reader::new(tail);
        let mut heights = Vec::new();
        assert_eq!(r.varint().unwrap(), 3);
        for kind in CLIENT_HEIGHTMAPS {
            assert_eq!(r.varint().unwrap(), kind);
            assert_eq!(r.varint().unwrap(), 37);
            let longs: Vec<u64> = (0..37).map(|_| r.i64().unwrap() as u64).collect();
            heights.push(
                (0..256)
                    .map(|i| longs[i / 7] >> (i % 7 * 9) & 0x1ff)
                    .collect(),
            );
        }
        let len = r.varint().unwrap() as usize;
        let mut d = Reader::new(r.bytes(len).unwrap());
        let sections = (0..SECTIONS)
            .map(|_| {
                let counts = (d.i16().unwrap(), d.i16().unwrap());
                let states = container(&mut d, 4096, 8);
                (counts.0, counts.1, states, container(&mut d, 64, 3))
            })
            .collect();
        assert_eq!(d.remaining(), 0);
        for _ in 0..r.varint().unwrap() {
            r.bytes(3).unwrap(); // where
            assert!(r.varint().unwrap() >= 0);
            assert_eq!(r.u8().unwrap(), 0, "no data");
        }
        let mut mask = || {
            let n = r.varint().unwrap() as usize;
            if v.layout.bitset_as_bytes {
                let b = r.bytes(n).unwrap();
                assert_ne!(b.last(), Some(&0), "no trailing zero bytes");
                b.iter().rev().fold(0u64, |m, b| m << 8 | *b as u64)
            } else {
                assert!(n <= 1);
                (0..n).fold(0, |_, _| r.i64().unwrap() as u64)
            }
        };
        let (sky, block, no_sky, no_block) = (mask(), mask(), mask(), mask());
        assert_eq!(sky ^ no_sky, (1 << 26) - 1, "each section is in one mask");
        assert_eq!(block ^ no_block, (1 << 26) - 1);
        let mut arrays = |m: u64| {
            assert_eq!(r.varint().unwrap() as u32, m.count_ones());
            (0..26)
                .map(|s| {
                    (m >> s & 1 != 0).then(|| {
                        assert_eq!(r.varint().unwrap(), 2048);
                        r.bytes(2048).unwrap().to_vec()
                    })
                })
                .collect()
        };
        let (sky, block) = (arrays(sky), arrays(block));
        assert_eq!(r.remaining(), 0);
        Decoded {
            heights,
            sections,
            sky,
            block,
        }
    }

    #[test]
    fn head_has_id_and_coordinates() {
        let c = flat(777);
        let (head, n) = c.head((-1, 7));
        assert_eq!(&head[..n], &[0x2E, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 7]);
    }

    #[test]
    fn flat_chunk_in_every_version() {
        for p in [775, 776, 777] {
            let v = v(p);
            let c = decode_tail(flat(p).body().tail(), v);
            assert!(c.heights.iter().flatten().all(|h| *h == 4));
            let (blocks, fluids, states, biomes) = &c.sections[0];
            assert_eq!((*blocks, *fluids), (1024, 0));
            let layers = [
                block::BEDROCK,
                block::DIRT,
                block::DIRT,
                block::GRASS_BLOCK,
                block::AIR,
            ];
            for (layer, b) in states.chunks(256).zip(layers) {
                let id = v.data.state(b.state().0);
                assert!(layer.iter().all(|s| *s == id), "protocol {p} {b:?}");
            }
            let plains = v.data.registry("minecraft:worldgen/biome").unwrap();
            let plains = plains.index_of("minecraft:plains").unwrap();
            assert!(biomes.iter().all(|b| *b == plains));
            assert!(c.sections[1..].iter().all(|s| s.0 == 0 && s.2[0] == 0));

            // Light: dark below the world and in the ground, full above.
            assert!(c.sky[0].is_none() && c.block.iter().all(Option::is_none));
            let first = c.sky[1].as_ref().unwrap();
            assert!(first[..512].iter().all(|&b| b == 0));
            assert!(first[512..].iter().all(|&b| b == 0xff));
            for s in &c.sky[2..] {
                assert!(s.as_ref().unwrap().iter().all(|&b| b == 0xff));
            }
        }
    }

    #[test]
    fn natural_chunks_decode_to_their_blocks() {
        let g = Hills(7);
        for p in [775, 776, 777] {
            let v = v(p);
            for at in [(0, 0), (-40, 12)] {
                let chunk = g.generate(at.0, at.1);
                let mut tail = Vec::new();
                write_tail(&chunk, v, &mut tail);
                let c = decode_tail(&tail, v);
                for (s, (blocks, fluids, states, _)) in chunk.sections.iter().zip(&c.sections) {
                    let (mut solid, mut wet) = (0, 0);
                    s.for_each(|i, b| {
                        assert_eq!(states[i], v.data.state(b.0));
                        solid += !b.is_air() as i16;
                        wet += b.has_fluid() as i16;
                    });
                    assert_eq!((*blocks, *fluids), (solid, wet));
                }
                for (i, h) in c.heights[1].iter().enumerate() {
                    let y = chunk.surface(i % 16, i / 16);
                    assert_eq!(*h as i32, (y - MIN_Y).max(0));
                    assert!(c.heights[0][i] >= *h);
                }
                assert!(c.sky[20].is_some(), "sky above y = {SEA_LEVEL}");
            }
        }
    }

    #[test]
    fn chests_and_signs_are_listed() {
        let mut c = Flat.generate(0, 0);
        c.set(3, 70, 5, block::CHEST.state());
        c.set(4, 70, 5, block::OAK_SIGN.state());
        c.set(5, 70, 5, block::RED_BED.state());
        let text = Compound::default().with("a", 1);
        let data = Contents {
            other: Some(Arc::new(text)),
            ..Default::default()
        };
        c.set_contents(BlockPos::new(16 + 4, 70, -16 + 5), Some(data.clone()));
        c.set_contents(BlockPos::new(16 + 3, 70, -16 + 5), Some(data));
        for (p, n) in [(775, 3), (776, 2), (777, 2)] {
            let mut out = Vec::new();
            write_block_entities(&c, v(p), &mut out);
            let (chest, sign) = (v(p).data.block_entity(1), v(p).data.block_entity(7));
            let mut want = vec![n, 0x35, 0, 70, chest as u8, 0];
            want.extend([0x45, 0, 70, sign as u8]);
            want.extend([10, 3, 0, 1, b'a', 0, 0, 0, 1, 0]);
            if p == 775 {
                want.extend([0x55, 0, 70, 25, 0]);
            }
            assert_eq!(out, want, "protocol {p}");
        }
    }

    #[test]
    fn palettes_of_every_size() {
        for kinds in [2, 16, 17, 40, 100, 200, 256] {
            let states: Vec<_> = (0..4096u16).map(|i| BlockState(i * 7 % kinds)).collect();
            let plains: [Biome; 64] = [Biome(0); 64];
            let chunk = Chunk::from_states(&states, std::array::from_fn(|_| Biomes::from(plains)));
            let mut tail = Vec::new();
            write_tail(&chunk, v(777), &mut tail);
            let c = decode_tail(&tail, v(777));
            for (i, s) in states.iter().enumerate() {
                assert_eq!(c.sections[0].2[i], v(777).data.state(s.0), "{kinds} kinds");
            }
        }
    }

    #[test]
    fn many_kinds_of_blocks_and_biomes() {
        // Over 256 states in one section, and more biomes than a palette allows.
        let states: Vec<_> = (0..4096u16).map(|i| BlockState(i * 8 % 35_000)).collect();
        let kinds: [Biome; 64] = std::array::from_fn(|i| Biome(i as u8 % 9));
        let chunk = Chunk::from_states(&states, std::array::from_fn(|_| Biomes::from(kinds)));
        for (p, bits) in [(775, 15), (776, 15), (777, 16)] {
            let v = v(p);
            assert_eq!(bits_for(v.data.state_count as usize), bits);
            let mut tail = Vec::new();
            write_tail(&chunk, v, &mut tail);
            let c = decode_tail(&tail, v);
            for (i, s) in states.iter().enumerate() {
                assert_eq!(c.sections[0].2[i], v.data.state(s.0));
            }
            for (i, b) in c.sections[0].3.iter().enumerate() {
                assert_eq!(*b, kinds[i].id_in(v));
            }
        }
    }

    #[test]
    fn compresses_to_a_small_shared_tail() {
        let c = flat(777);
        assert!(c.body().tail().len() > 50_000);
        assert!(c.body().zlib_len(9) < 2_000, "{}", c.body().zlib_len(9));
    }
}
