//! Chunk encoding for Level Chunk With Light (protocols 775–777).
//!
//! The world is a flat one: every chunk column is the same stack of layers, so the
//! whole packet after its coordinates is built once per protocol, compressed once
//! and shared by every player (see [`Prebuilt`]). Nothing is stored per chunk.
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
//! block entities: VarInt 0
//! light: BitSet sky, BitSet block, BitSet empty sky, BitSet empty block,
//!        VarInt n, (VarInt 2048, Byte[2048])* sky, VarInt n, (...)* block
//! BitSet: 26.3 sends `BitSet.toByteArray()` (VarInt length, little-endian bytes);
//!         26.1 and 26.2 send `toLongArray()` (VarInt count, big-endian longs).
//! ```

use super::compression::Prebuilt;

/// Overworld (`minecraft:overworld` dimension type) build limits.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;

/// Heightmap types the client uses: WORLD_SURFACE, MOTION_BLOCKING,
/// MOTION_BLOCKING_NO_LEAVES (`Heightmap$Types` ids, usage CLIENT).
const CLIENT_HEIGHTMAPS: [i32; 3] = [1, 4, 5];

/// A flat chunk column: `layers[i]` is the block state at `MIN_Y + i`, air above.
pub struct FlatChunk {
    /// Packet id as a VarInt, so building a head never allocates.
    id: Vec<u8>,
    body: Prebuilt,
    /// Y of the first air block above the layers: where players stand.
    pub surface_y: i32,
}

impl FlatChunk {
    /// `layers` must be shorter than [`HEIGHT`]; `biome` is a biome registry index.
    pub fn new(
        packet_id: i32,
        layers: &[i32],
        air: i32,
        biome: i32,
        bitset_as_bytes: bool,
    ) -> Self {
        assert!(
            layers.len() < HEIGHT as usize,
            "flat world taller than the world"
        );
        let mut tail = Vec::with_capacity(64 * 1024);

        // Heightmaps: one above the highest non-air layer, the same for every column.
        let top = layers.iter().rposition(|&s| s != air).map_or(0, |i| i + 1) as u64;
        let bits = 64 - (HEIGHT as u64).leading_zeros(); // values 0..=HEIGHT: 9 bits
        let per_long = 64 / bits as usize;
        let longs = 256usize.div_ceil(per_long);
        let mut packed = vec![0u64; longs];
        for i in 0..256 {
            packed[i / per_long] |= top << ((i % per_long) * bits as usize);
        }
        varint_into(CLIENT_HEIGHTMAPS.len() as i32, &mut tail);
        for kind in CLIENT_HEIGHTMAPS {
            varint_into(kind, &mut tail);
            varint_into(longs as i32, &mut tail);
            for l in &packed {
                tail.extend_from_slice(&l.to_be_bytes());
            }
        }

        // Sections, bottom to top.
        let mut data = Vec::new();
        for section in 0..SECTIONS {
            let at = |y: usize| layers.get(section * 16 + y).copied().unwrap_or(air);
            let column: [i32; 16] = std::array::from_fn(at);
            write_section(&column, air, biome, &mut data);
        }
        varint_into(data.len() as i32, &mut tail);
        tail.extend_from_slice(&data);
        varint_into(0, &mut tail); // block entities

        // Light: sky light 15 in the air above the layers, 0 inside them; no block
        // light. Light sections run from one below the world to one above it.
        let light_sections = SECTIONS + 2;
        let mut sky_mask = 0u64;
        let mut empty_sky = 0u64;
        let mut arrays: Vec<[u8; 2048]> = Vec::new();
        for ls in 0..light_sections {
            let base = (ls as i64 - 1) * 16; // index of the section's first y in `layers`
            let lit = |y: i64| base + y >= top as i64;
            if !lit(15) {
                empty_sky |= 1 << ls;
                continue;
            }
            sky_mask |= 1 << ls;
            let mut nibbles = [0u8; 2048];
            for y in 0..16 {
                if lit(y) {
                    // 256 blocks per y level, two per byte.
                    nibbles[(y as usize) * 128..(y as usize + 1) * 128].fill(0xff);
                }
            }
            arrays.push(nibbles);
        }
        let all = (1u64 << light_sections) - 1;
        for mask in [sky_mask, 0, empty_sky, all] {
            bitset_into(mask, bitset_as_bytes, &mut tail);
        }
        varint_into(arrays.len() as i32, &mut tail);
        for a in &arrays {
            varint_into(2048, &mut tail);
            tail.extend_from_slice(a);
        }
        varint_into(0, &mut tail); // block light arrays

        let mut id = Vec::with_capacity(5);
        varint_into(packet_id, &mut id);
        Self {
            id,
            body: Prebuilt::new(tail),
            surface_y: MIN_Y + top as i32,
        }
    }

    /// The bytes before the shared tail: packet id, chunk x, chunk z.
    pub fn head(&self, x: i32, z: i32) -> ([u8; 13], usize) {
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

fn varint_into(v: i32, out: &mut Vec<u8>) {
    super::varint::encode(v, out);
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

/// One 16×16×16 section whose block at height `y` is `column[y]` everywhere.
fn write_section(column: &[i32; 16], air: i32, biome: i32, out: &mut Vec<u8>) {
    let solid = column.iter().filter(|&&s| s != air).count() as i16 * 256;
    out.extend_from_slice(&solid.to_be_bytes());
    out.extend_from_slice(&0i16.to_be_bytes()); // fluid count

    let mut palette: Vec<i32> = Vec::new();
    for &s in column {
        if !palette.contains(&s) {
            palette.push(s);
        }
    }
    if palette.len() == 1 {
        out.push(0);
        varint_into(palette[0], out);
    } else {
        // Indirect palette: at least 4 bits for blocks, entries never span longs.
        let bits = (usize::BITS - (palette.len() - 1).leading_zeros()).max(4) as usize;
        assert!(bits <= 8, "too many block kinds for an indirect palette");
        out.push(bits as u8);
        varint_into(palette.len() as i32, out);
        for &s in &palette {
            varint_into(s, out);
        }
        let per_long = 64 / bits;
        let mut longs = vec![0u64; 4096usize.div_ceil(per_long)];
        for (y, state) in column.iter().enumerate() {
            let idx = palette.iter().position(|s| s == state).unwrap() as u64;
            for i in y * 256..(y + 1) * 256 {
                longs[i / per_long] |= idx << ((i % per_long) * bits);
            }
        }
        for l in &longs {
            out.extend_from_slice(&l.to_be_bytes());
        }
    }
    // Biomes: 4×4×4 per section, one value.
    out.push(0);
    varint_into(biome, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::buf::Reader;

    const AIR: i32 = 0;
    const BEDROCK: i32 = 88;
    const DIRT: i32 = 10;
    const GRASS: i32 = 9;

    fn flat_with(bitset_as_bytes: bool) -> FlatChunk {
        FlatChunk::new(
            0x2E,
            &[BEDROCK, DIRT, DIRT, GRASS],
            AIR,
            40,
            bitset_as_bytes,
        )
    }

    fn flat() -> FlatChunk {
        flat_with(false)
    }

    /// Skips heightmaps, sections and block entities; returns the light part.
    fn light_part(c: &FlatChunk) -> Reader<'_> {
        let mut r = Reader::new(c.body().tail());
        for _ in 0..r.varint().unwrap() {
            r.varint().unwrap();
            let n = r.varint().unwrap() as usize;
            r.bytes(n * 8).unwrap();
        }
        let n = r.varint().unwrap() as usize;
        r.bytes(n).unwrap();
        assert_eq!(r.varint().unwrap(), 0);
        r
    }

    #[test]
    fn bitsets_as_bytes_for_26_3() {
        let longs = flat_with(false);
        let bytes = flat_with(true);
        let mut r = light_part(&bytes);
        // 26 light sections: sky = bits 1..=25, empty sky = bit 0, all = bits 0..=25.
        assert_eq!(r.bytes(5).unwrap(), &[4, 0xfe, 0xff, 0xff, 0x03]);
        assert_eq!(r.bytes(1).unwrap(), &[0]);
        assert_eq!(r.bytes(2).unwrap(), &[1, 0x01]);
        assert_eq!(r.bytes(5).unwrap(), &[4, 0xff, 0xff, 0xff, 0x03]);
        // Everything after the masks is the same in both forms.
        let mut l = light_part(&longs);
        l.bytes(9 + 1 + 9 + 9).unwrap();
        assert_eq!(r.rest(), l.rest());
    }

    fn container(r: &mut Reader<'_>, entries: usize) -> (Vec<i32>, Vec<u64>) {
        let bits = r.u8().unwrap() as usize;
        if bits == 0 {
            return (vec![r.varint().unwrap()], Vec::new());
        }
        let n = r.varint().unwrap() as usize;
        let palette = (0..n).map(|_| r.varint().unwrap()).collect();
        let longs = entries.div_ceil(64 / bits);
        let data = (0..longs).map(|_| r.i64().unwrap() as u64).collect();
        (palette, data)
    }

    #[test]
    fn head_has_id_and_coordinates() {
        let c = flat();
        let (head, n) = c.head(-1, 7);
        assert_eq!(&head[..n], &[0x2E, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 7]);
        assert_eq!(c.surface_y, -60);
    }

    #[test]
    fn decodes_field_by_field() {
        let c = flat();
        let mut r = Reader::new(c.body().tail());

        // Heightmaps: 3 kinds, 37 longs of 9-bit values, all 4 (top of the layers).
        assert_eq!(r.varint().unwrap(), 3);
        for kind in CLIENT_HEIGHTMAPS {
            assert_eq!(r.varint().unwrap(), kind);
            assert_eq!(r.varint().unwrap(), 37);
            let first = r.i64().unwrap() as u64;
            assert_eq!(first & 0x1ff, 4);
            assert_eq!((first >> 54) & 0x1ff, 4);
            for _ in 1..37 {
                r.i64().unwrap();
            }
        }

        let len = r.varint().unwrap() as usize;
        let data = r.bytes(len).unwrap();
        let mut s = Reader::new(data);
        // Bottom section: 4 solid layers out of 16.
        assert_eq!(s.i16().unwrap(), 1024);
        assert_eq!(s.i16().unwrap(), 0);
        let (palette, longs) = container(&mut s, 4096);
        assert_eq!(palette, vec![BEDROCK, DIRT, GRASS, AIR]);
        assert_eq!(longs.len(), 256); // 4 bits, 16 per long
        assert_eq!(longs[0], 0); // y=0: index 0 (bedrock) everywhere
        assert_eq!(longs[16], 0x1111_1111_1111_1111); // y=1: dirt
        assert_eq!(longs[48], 0x2222_2222_2222_2222); // y=3: grass
        assert_eq!(longs[64], 0x3333_3333_3333_3333); // y=4: air
        assert_eq!(container(&mut s, 64).0, vec![40]);
        // The 23 sections above: empty, single-value air.
        for _ in 1..SECTIONS {
            assert_eq!(s.i16().unwrap(), 0);
            assert_eq!(s.i16().unwrap(), 0);
            assert_eq!(container(&mut s, 4096).0, vec![AIR]);
            assert_eq!(container(&mut s, 64).0, vec![40]);
        }
        assert_eq!(s.remaining(), 0);
        assert_eq!(r.varint().unwrap(), 0); // block entities

        // Light: section below the world is dark, the rest of the 26 lit.
        let mask = |r: &mut Reader<'_>| match r.varint().unwrap() {
            0 => 0,
            1 => r.i64().unwrap() as u64,
            n => panic!("{n} longs"),
        };
        let all = (1u64 << 26) - 1;
        assert_eq!(mask(&mut r), all & !1);
        assert_eq!(mask(&mut r), 0);
        assert_eq!(mask(&mut r), 1);
        assert_eq!(mask(&mut r), all);
        assert_eq!(r.varint().unwrap(), 25);
        let first = {
            assert_eq!(r.varint().unwrap(), 2048);
            r.bytes(2048).unwrap()
        };
        // Bottom section: y 0..4 are blocks (0), above lit (15).
        assert!(first[..512].iter().all(|&b| b == 0));
        assert!(first[512..].iter().all(|&b| b == 0xff));
        for _ in 1..25 {
            assert_eq!(r.varint().unwrap(), 2048);
            assert!(r.bytes(2048).unwrap().iter().all(|&b| b == 0xff));
        }
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn compresses_to_a_small_shared_tail() {
        let c = flat();
        assert!(c.body().tail().len() > 50_000);
        assert!(c.body().zlib_len(9) < 2_000, "{}", c.body().zlib_len(9));
    }
}
