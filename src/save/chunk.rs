//! Chunks as the game writes them.
//!
//! Light and heightmaps are left out: the game works them out when they are missing.
//! What Kilocore does not understand (structures, scheduled ticks) is taken over from
//! the chunk that was saved before; what it does not understand of a block's contents
//! stays with them in memory.

use super::DATA_VERSION;
use super::nbt::{Compound, Tag};
use super::player::{item_tag, read_item};
use crate::data::{BlockId, BlockState, game};
use crate::inventory::{ItemStack, Menu};
use crate::world::generate::{block_named, state_of};
use crate::world::{
    Biome, Biomes, BlockPos, Chunk, ChunkPos, Contents, Fire, MIN_Y, SECTIONS, Section, menu_of,
    pack_longs,
};
use std::collections::HashMap;
use std::io;
use std::sync::Arc;

const FULL: &str = "minecraft:full";

fn invalid(e: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// Bits for an index into a palette of `n` entries.
fn bits_for(n: usize) -> usize {
    (usize::BITS - n.saturating_sub(1).leading_zeros()) as usize
}

/// A block in its default state is only a name.
fn state_tag(s: BlockState) -> Tag {
    let name = format!("minecraft:{}", s.block().name());
    if s == s.block().state() {
        return name.into();
    }
    let mut properties = Compound::default();
    for (name, value) in s.properties() {
        properties.set(name, value);
    }
    let tag = Compound::default().with("id", name);
    tag.with("properties", properties).into()
}

/// Palette and indices; no indices if everything is the same.
fn container(palette: Vec<Tag>, data: Option<Vec<u64>>) -> Compound {
    let mut c = Compound::default().with("palette", palette);
    if let Some(data) = data {
        c.set("data", data);
    }
    c
}

fn blocks_tag(s: &Section) -> Compound {
    let Some(view) = s.view() else {
        return container(vec![state_tag(s.get(0))], None);
    };
    if !view.palette.is_empty() {
        // The layout in memory is the one of the files.
        let palette = view.palette.iter().map(|s| state_tag(*s)).collect();
        return container(palette, Some(view.data.to_vec()));
    }
    let mut palette = Vec::new();
    let mut known = HashMap::new();
    let mut indices = Vec::with_capacity(4096);
    s.for_each(|_, b| {
        let i = *known.entry(b).or_insert_with(|| {
            palette.push(state_tag(b));
            palette.len() as u64 - 1
        });
        indices.push(i);
    });
    let bits = bits_for(palette.len()).max(4);
    container(palette, Some(pack_longs(indices.into_iter(), bits)))
}

fn biomes_tag(b: &Biomes) -> Compound {
    let cells = match b {
        Biomes::Uniform(b) => return container(vec![b.name().into()], None),
        Biomes::Cells(c) => c,
    };
    let mut palette = Vec::new();
    for b in cells.iter() {
        if !palette.contains(b) {
            palette.push(*b);
        }
    }
    let index = |b: &Biome| palette.iter().position(|p| p == b).unwrap_or(0) as u64;
    let data = pack_longs(cells.iter().map(index), bits_for(palette.len()));
    container(
        palette.iter().map(|b| b.name().into()).collect(),
        Some(data),
    )
}

/// Items with the slot each is in.
pub fn items_tag(items: &[ItemStack]) -> Vec<Tag> {
    let full = items.iter().enumerate().filter(|(_, s)| !s.is_empty());
    full.map(|(i, s)| item_tag(*s).with("Slot", i as i8).into())
        .collect()
}

pub fn read_items(c: &Compound, name: &str, size: usize) -> Vec<ItemStack> {
    let mut items = vec![ItemStack::EMPTY; size];
    for item in c.list(name).unwrap_or_default() {
        if let Some(item) = item.compound()
            && let Some(slot) = item.int("Slot")
            && let Some(s) = items.get_mut((slot as u8) as usize)
        {
            *s = read_item(item);
        }
    }
    items
}

/// The numbers of a furnace, and their names.
fn fire_fields(f: &mut Fire) -> [(&'static str, &mut u16); 4] {
    [
        ("lit_time_remaining", &mut f.left),
        ("lit_total_time", &mut f.fuel),
        ("cooking_time_spent", &mut f.done),
        ("cooking_total_time", &mut f.total),
    ]
}

fn contents_tag(p: BlockPos, kind: u16, menu: Option<Menu>, contents: &Contents) -> Tag {
    let mut c = match &contents.other {
        Some(other) => Compound::clone(other),
        None => Compound::default(),
    };
    let name = game::block_entity_name(kind);
    c.set("id", format!("minecraft:{name}"));
    c.set("x", p.x);
    c.set("y", p.y);
    c.set("z", p.z);
    c.set("keepPacked", false);
    if menu.is_some() {
        c.set("Items", items_tag(&contents.items));
    }
    if let Some(Menu::Furnace(_)) = menu {
        let mut fire = contents.fire;
        for (name, v) in fire_fields(&mut fire) {
            c.set(name, *v as i16);
        }
    }
    c.into()
}

fn read_contents(c: &Compound, chunk: &Chunk) -> Option<(BlockPos, Contents)> {
    let [x, y, z] = ["x", "y", "z"].map(|n| c.int(n).and_then(|v| i32::try_from(v).ok()));
    let p = BlockPos::new(x?, y?, z?);
    let block = chunk.get((p.x & 15) as usize, p.y, (p.z & 15) as usize);
    let kind = block.block().entity()?;
    let id = c.str("id").unwrap_or_default();
    let id = id.strip_prefix("minecraft:").unwrap_or(id);
    // One that belongs to another block is left over from something.
    if id != game::block_entity_name(kind) {
        return None;
    }
    contents_of(c, block.block()).map(|contents| (p, contents))
}

/// What a block holds, as the game writes it. `None` if that is nothing.
pub fn contents_of(c: &Compound, block: BlockId) -> Option<Contents> {
    let menu = menu_of(block);
    let mut other = c.clone();
    for name in ["id", "x", "y", "z", "keepPacked"] {
        other.remove(name);
    }
    let mut contents = Contents::default();
    if let Some(menu) = menu {
        contents.items = read_items(c, "Items", menu.size());
        other.remove("Items");
        for (name, v) in fire_fields(&mut contents.fire) {
            *v = c.int(name).unwrap_or(0).clamp(0, i16::MAX as i64) as u16;
            other.remove(name);
        }
    }
    if other.iter().next().is_some() {
        contents.other = Some(Arc::new(other));
    }
    (!contents.is_empty()).then_some(contents)
}

/// Every block that the game wants an entry for, whether it holds something or not.
fn block_entities(chunk: &Chunk, (x, z): ChunkPos) -> Vec<Tag> {
    let mut out = Vec::new();
    chunk.with_entities(|x0, y, z0, state| {
        let p = BlockPos::new(x * 16 + x0 as i32, y, z * 16 + z0 as i32);
        let none = Contents::default();
        let contents = chunk.contents(p).map_or(&none, |c| c);
        if let Some(kind) = state.block().entity() {
            out.push(contents_tag(p, kind, menu_of(state.block()), contents));
        }
    });
    out
}

/// The chunk for a file. `old` is what the file had.
pub fn encode(chunk: &Chunk, (x, z): ChunkPos, old: Option<Compound>, time: i64) -> Compound {
    let mut out = old
        .filter(is_full)
        .unwrap_or_else(|| Compound::default().with("InhabitedTime", 0i64));
    out.set("block_entities", block_entities(chunk, (x, z)));
    out.set("DataVersion", DATA_VERSION);
    out.set("xPos", x);
    out.set("zPos", z);
    out.set("yPos", MIN_Y >> 4);
    out.set("Status", FULL);
    out.set("LastUpdate", time);
    out.set("isLightOn", false);
    out.remove("Heightmaps");
    let sections = chunk.sections.iter().zip(&chunk.biomes).enumerate();
    let sections: Vec<Tag> = sections
        .map(|(i, (blocks, biomes))| {
            Compound::default()
                .with("Y", ((MIN_Y >> 4) + i as i32) as i8)
                .with("block_states", blocks_tag(blocks))
                .with("biomes", biomes_tag(biomes))
                .into()
        })
        .collect();
    out.set("sections", sections);
    out
}

/// Chunks the game has only begun to generate are saved too.
pub fn is_full(c: &Compound) -> bool {
    c.str("Status").is_some_and(|s| s == FULL || s == "full")
}

/// The `n` indices of a container, one after the other.
fn indices(data: Option<&Tag>, palette: usize, bits: usize, n: usize) -> io::Result<Vec<usize>> {
    if palette == 1 {
        return Ok(vec![0; n]);
    }
    let Some(Tag::Longs(data)) = data else {
        return Err(invalid("a section without data"));
    };
    let per = 64 / bits.max(1);
    if data.len() != n.div_ceil(per) {
        return Err(invalid("a section with the wrong amount of data"));
    }
    let mask = (1u64 << bits) - 1;
    let all: Vec<usize> = (0..n)
        .map(|i| (data[i / per] >> (i % per * bits) & mask) as usize)
        .collect();
    if all.iter().any(|i| *i >= palette) {
        return Err(invalid("a section with a wrong index"));
    }
    Ok(all)
}

fn read_state(t: &Tag) -> Option<BlockState> {
    let c = t.compound();
    let name = t
        .str()
        .or_else(|| c?.str("id").or_else(|| c?.str("Name")))?;
    if let Some(state) = c.and_then(state_of) {
        return Some(state);
    }
    let Some(block) = block_named(name) else {
        tracing::warn!("a saved chunk has the unknown block {name}; it is shown as air");
        return Some(BlockState::AIR);
    };
    Some(block.state())
}

pub fn decode(c: &Compound) -> io::Result<Chunk> {
    let mut chunk = Chunk {
        sections: [Section::AIR; SECTIONS],
        biomes: [const { Biomes::Uniform(Biome::PLAINS) }; SECTIONS],
        contents: Vec::new(),
        settlers: Vec::new(),
    };
    let list = c.list("sections").ok_or_else(|| invalid("no sections"))?;
    for section in list.iter().filter_map(Tag::compound) {
        let y = section.int("Y").unwrap_or(i64::MIN);
        let Some(i) = y
            .checked_sub((MIN_Y >> 4) as i64)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < SECTIONS)
        else {
            continue; // light above and below the world
        };
        if let Some(blocks) = section.compound("block_states") {
            let palette: Option<Vec<_>> = blocks
                .list("palette")
                .filter(|p| !p.is_empty())
                .and_then(|p| p.iter().map(read_state).collect());
            let palette = palette.ok_or_else(|| invalid("a section without blocks"))?;
            let bits = bits_for(palette.len()).max(4);
            let all = indices(blocks.get("data"), palette.len(), bits, 4096)?;
            let states: Vec<_> = all.into_iter().map(|i| palette[i]).collect();
            if let Some(states) = states.as_array() {
                chunk.sections[i] = Section::from_states(states);
            }
        }
        if let Some(biomes) = section.compound("biomes") {
            let palette = biomes.list("palette").filter(|p| !p.is_empty());
            let palette = palette.ok_or_else(|| invalid("a section without biomes"))?;
            let palette: Vec<_> = palette
                .iter()
                .map(|t| t.str().and_then(Biome::by_name).unwrap_or(Biome::PLAINS))
                .collect();
            let bits = bits_for(palette.len());
            let all = indices(biomes.get("data"), palette.len(), bits, 64)?;
            let cells: [Biome; 64] = std::array::from_fn(|i| palette[all[i]]);
            chunk.biomes[i] = cells.into();
        }
    }
    let list = c.list("block_entities").unwrap_or_default();
    for (p, contents) in list
        .iter()
        .filter_map(|t| read_contents(t.compound()?, &chunk))
        .collect::<Vec<_>>()
    {
        chunk.set_contents(p, Some(contents));
    }
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{block, item};
    use crate::world::generate::{Flat, Hills, WorldGenerator};

    fn round_trip(chunk: &Chunk) -> Chunk {
        let c = encode(chunk, (3, -4), None, 5);
        decode(&Compound::from_bytes(&c.to_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn chunks_survive() {
        let mut odd = Flat.generate(0, 0);
        // More states in a section than a palette in memory takes.
        for i in 0..4096usize {
            odd.set(
                i % 16,
                (i / 256) as i32,
                i / 16 % 16,
                BlockState(i as u16 * 7),
            );
        }
        odd.biomes[3] = Biomes::from(std::array::from_fn(|i| Biome(i as u8 / 7)));
        odd.biomes[4] = Biomes::from(std::array::from_fn(|i| Biome(i as u8 % 2)));
        for c in [Flat.generate(0, 0), Hills(1).generate(3, -4), odd] {
            assert!(round_trip(&c) == c);
        }
    }

    #[test]
    fn what_we_do_not_know_is_kept() {
        let mut chunk = Flat.generate(0, 0);
        chunk.set(1, 0, 2, block::CHEST.state());
        chunk.set(3, 0, 2, block::CHEST.state());
        chunk.set(5, 0, 2, block::OAK_SIGN.state());
        let old = encode(&chunk, (3, -4), None, 5).with("structures", "x");
        let (chest, gone, sign) = (
            BlockPos::new(49, 0, -62),
            BlockPos::new(51, 0, -62),
            BlockPos::new(53, 0, -62),
        );
        let text = Compound::default().with("front_text", "hello");
        for p in [chest, gone] {
            let mut items = vec![ItemStack::EMPTY; 27];
            items[20] = ItemStack::new(item::DIRT, 7);
            let lock = Compound::default().with("lock", "key");
            let new = Contents {
                items,
                other: Some(Arc::new(lock)),
                ..Default::default()
            };
            chunk.set_contents(p, Some(new));
        }
        let new = Contents {
            other: Some(Arc::new(text)),
            ..Default::default()
        };
        chunk.set_contents(sign, Some(new));
        let mut old = encode(&chunk, (3, -4), Some(old), 5);
        let mut chunk = decode(&old).unwrap();
        assert_eq!(chunk.contents.len(), 3);
        chunk.set(3, 0, 2, BlockState::AIR);
        let new = encode(&chunk, (3, -4), Some(old.clone()), 6);
        let list = new.list("block_entities").unwrap();
        let list: Vec<_> = list.iter().filter_map(Tag::compound).collect();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].str("id"), Some("minecraft:chest"));
        assert_eq!(
            (list[0].int("x"), list[0].str("lock")),
            (Some(49), Some("key"))
        );
        let items = list[0].list("Items").unwrap();
        assert_eq!(items[0].compound().unwrap().int("Slot"), Some(20));
        assert_eq!(list[1].str("front_text"), Some("hello"));
        assert_eq!(new.str("structures"), Some("x"));
        assert_eq!(new.int("LastUpdate"), Some(6));
        // Nothing of a chunk that was never finished.
        old.set("Status", "minecraft:noise");
        assert!(
            encode(&chunk, (3, -4), Some(old), 6)
                .get("structures")
                .is_none()
        );
    }

    #[test]
    fn broken_sections_are_errors() {
        let good = encode(&Hills(1).generate(0, 0), (0, 0), None, 0);
        let mut bad = good.clone();
        let Some(Tag::List(mut sections)) = bad.remove("sections") else {
            panic!();
        };
        let Tag::Compound(s) = &mut sections[0] else {
            panic!();
        };
        let mut blocks = s.compound("block_states").unwrap().clone();
        blocks.set("data", vec![u64::MAX; 256]);
        s.set("block_states", blocks);
        bad.set("sections", sections);
        assert!(decode(&bad).is_err());
        assert!(decode(&Compound::default()).is_err());
    }
}
