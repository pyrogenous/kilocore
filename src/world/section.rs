//! 16×16×16 blocks: one state, or a palette with bit-packed indices.

use crate::data::BlockState;
use std::sync::Arc;

pub const VOLUME: usize = 4096;
/// Indices of more bits than this are not worth a palette: states are stored directly.
const MAX_PALETTE_BITS: u8 = 8;
const DIRECT_BITS: u8 = 16;

/// Position of a block in its section: `y << 8 | z << 4 | x`, as on the wire.
pub type Index = usize;

#[derive(Debug, Clone, PartialEq)]
pub enum Section {
    /// The same state everywhere, most often air: no memory besides this.
    Uniform(BlockState),
    /// Shared with every copy of the chunk until someone changes a block.
    Packed(Arc<Packed>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Packed {
    /// Empty when `bits` is [`DIRECT_BITS`].
    palette: Vec<BlockState>,
    bits: u8,
    /// Blocks that are not air, and blocks with a fluid: the client wants the counts.
    blocks: u16,
    fluids: u16,
    /// Entries never span two longs: the layout the protocol uses.
    data: Box<[u64]>,
}

/// Longs that hold a section with entries of `bits` bits.
pub fn longs(bits: usize) -> usize {
    VOLUME.div_ceil(64 / bits)
}

/// Packs `values` into longs that no value spans.
pub fn pack_longs(values: impl Iterator<Item = u64>, bits: usize) -> Vec<u64> {
    let mut out = Vec::new();
    let (mut long, mut used) = (0u64, 0);
    for v in values {
        if used + bits > 64 {
            out.push(long);
            (long, used) = (0, 0);
        }
        long |= v << used;
        used += bits;
    }
    if used > 0 {
        out.push(long);
    }
    out
}

/// Bits for a palette of `n` states: at least 4, like the protocol wants.
fn bits_for(n: usize) -> u8 {
    let bits = (usize::BITS - (n.max(2) - 1).leading_zeros()) as u8;
    if bits > MAX_PALETTE_BITS {
        DIRECT_BITS
    } else {
        bits.max(4)
    }
}

impl Packed {
    fn uniform(state: BlockState) -> Self {
        Self {
            palette: vec![state],
            bits: 4,
            blocks: if state.is_air() { 0 } else { VOLUME as u16 },
            fluids: if state.has_fluid() { VOLUME as u16 } else { 0 },
            data: vec![0; longs(4)].into(),
        }
    }

    fn raw(&self, i: Index) -> u16 {
        let per = 64 / self.bits as usize;
        let shift = (i % per) * self.bits as usize;
        (self.data[i / per] >> shift) as u16 & (u16::MAX >> (16 - self.bits))
    }

    fn set_raw(&mut self, i: Index, v: u16) {
        let per = 64 / self.bits as usize;
        let shift = (i % per) * self.bits as usize;
        let mask = (u16::MAX >> (16 - self.bits)) as u64;
        let long = &mut self.data[i / per];
        *long = *long & !(mask << shift) | (v as u64) << shift;
    }

    fn get(&self, i: Index) -> BlockState {
        let raw = self.raw(i);
        if self.bits == DIRECT_BITS {
            BlockState(raw)
        } else {
            self.palette[raw as usize]
        }
    }

    /// The stored value for a state, adding it to the palette if it is new.
    fn value_of(&mut self, state: BlockState) -> u16 {
        if self.bits == DIRECT_BITS {
            return state.0;
        }
        if let Some(i) = self.palette.iter().position(|s| *s == state) {
            return i as u16;
        }
        if self.palette.len() == 1 << self.bits {
            self.widen();
            return self.value_of(state);
        }
        self.palette.push(state);
        self.palette.len() as u16 - 1
    }

    /// Rewrites the entries with more bits.
    fn widen(&mut self) {
        let old = self.clone();
        self.bits = bits_for(old.palette.len() + 1);
        self.data = vec![0; longs(self.bits as usize)].into();
        if self.bits == DIRECT_BITS {
            self.palette = Vec::new();
            for i in 0..VOLUME {
                self.set_raw(i, old.get(i).0);
            }
        } else {
            for i in 0..VOLUME {
                self.set_raw(i, old.raw(i));
            }
        }
    }
}

/// What the encoder needs to know about a section.
pub struct View<'a> {
    pub blocks: u16,
    pub fluids: u16,
    pub bits: u8,
    pub palette: &'a [BlockState],
    pub data: &'a [u64],
}

impl Section {
    pub const AIR: Section = Section::Uniform(BlockState::AIR);

    pub fn from_states(states: &[BlockState; VOLUME]) -> Self {
        let first = states[0];
        if states.iter().all(|s| *s == first) {
            return Section::Uniform(first);
        }
        // Terrain comes in runs, so most lookups end at the last state seen.
        let mut palette = vec![first];
        let mut last = (first, 0u16);
        let mut raw = [0u16; VOLUME];
        for (r, &s) in raw.iter_mut().zip(states) {
            if s != last.0 {
                let i = palette.iter().position(|p| *p == s).unwrap_or_else(|| {
                    palette.push(s);
                    palette.len() - 1
                });
                last = (s, i as u16);
            }
            *r = last.1;
        }
        let mut counts = vec![0u16; palette.len()];
        raw.iter().for_each(|&r| counts[r as usize] += 1);
        let count = |f: fn(BlockState) -> bool| {
            let n = palette.iter().zip(&counts).filter(|(s, _)| f(**s));
            n.map(|(_, c)| *c).sum()
        };
        let (blocks, fluids) = (count(|s| !s.is_air()), count(BlockState::has_fluid));
        let bits = bits_for(palette.len());
        if bits == DIRECT_BITS {
            for (r, s) in raw.iter_mut().zip(states) {
                *r = s.0;
            }
            palette = Vec::new();
        }
        let per = 64 / bits as usize;
        let data = raw
            .chunks(per)
            .map(|c| {
                let bits = bits as usize;
                c.iter()
                    .enumerate()
                    .fold(0u64, |l, (i, &v)| l | (v as u64) << (i * bits))
            })
            .collect();
        palette.shrink_to_fit();
        Section::Packed(Arc::new(Packed {
            palette,
            bits,
            blocks,
            fluids,
            data,
        }))
    }

    pub fn get(&self, i: Index) -> BlockState {
        match self {
            Section::Uniform(s) => *s,
            Section::Packed(p) => p.get(i),
        }
    }

    /// Changes one block and returns the state it had. The section gets its own copy
    /// of the data if it was shared.
    pub fn set(&mut self, i: Index, state: BlockState) -> BlockState {
        let old = self.get(i);
        if old == state {
            return old;
        }
        if let Section::Uniform(s) = self {
            *self = Section::Packed(Arc::new(Packed::uniform(*s)));
        }
        let Section::Packed(p) = self else {
            return old; // it was just made one
        };
        let p = Arc::make_mut(p);
        let v = p.value_of(state);
        p.set_raw(i, v);
        p.blocks = p.blocks + !state.is_air() as u16 - !old.is_air() as u16;
        p.fluids = p.fluids + state.has_fluid() as u16 - old.has_fluid() as u16;
        old
    }

    pub fn view(&self) -> Option<View<'_>> {
        match self {
            Section::Uniform(_) => None,
            Section::Packed(p) => Some(View {
                blocks: p.blocks,
                fluids: p.fluids,
                bits: p.bits,
                palette: &p.palette,
                data: &p.data,
            }),
        }
    }

    /// Calls `f` with every block, in index order.
    pub fn for_each(&self, mut f: impl FnMut(Index, BlockState)) {
        match self {
            Section::Uniform(s) => (0..VOLUME).for_each(|i| f(i, *s)),
            Section::Packed(p) => {
                let bits = p.bits as usize;
                let (per, mask) = (64 / bits, (1u64 << bits) - 1);
                for i in 0..VOLUME {
                    let raw = (p.data[i / per] >> ((i % per) * bits)) & mask;
                    f(
                        i,
                        match p.palette.get(raw as usize) {
                            Some(s) => *s,
                            None => BlockState(raw as u16),
                        },
                    );
                }
            }
        }
    }

    /// Heap memory it uses, shared or not.
    pub fn heap_size(&self) -> usize {
        match self {
            Section::Uniform(_) => 0,
            Section::Packed(p) => size_of::<Packed>() + p.palette.capacity() * 2 + p.data.len() * 8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::block;

    fn counts(s: &Section) -> (u16, u16) {
        let v = s.view().unwrap();
        (v.blocks, v.fluids)
    }

    #[test]
    fn grows_through_every_width() {
        // One more kind of block at a time, checked against a plain array.
        let mut plain = [BlockState::AIR; VOLUME];
        let mut s = Section::AIR;
        let mut widths = Vec::new();
        for n in 1..600u16 {
            let i = (n as usize * 2_654_435) % VOLUME;
            assert_eq!(s.set(i, BlockState(n)), plain[i]);
            plain[i] = BlockState(n);
            let bits = s.view().unwrap().bits;
            if widths.last() != Some(&bits) {
                widths.push(bits);
                s.for_each(|i, b| assert_eq!(b, plain[i], "{bits} bits, block {i}"));
            }
        }
        assert_eq!(widths, [4, 5, 6, 7, 8, 16]);
        for (i, b) in plain.iter().enumerate() {
            assert_eq!(s.get(i), *b);
        }
        // Packing the array in one go gives the same blocks and counts.
        let t = Section::from_states(&plain);
        t.for_each(|i, b| assert_eq!(b, plain[i]));
        assert_eq!(counts(&t), counts(&s));
        let solid = plain.iter().filter(|b| !b.is_air()).count();
        assert_eq!(counts(&s).0 as usize, solid);
    }

    #[test]
    fn copies_only_when_written() {
        let mut plain = [block::STONE.state(); VOLUME];
        plain[5] = block::WATER.state();
        let a = Section::from_states(&plain);
        let mut b = a.clone();
        let (Section::Packed(x), Section::Packed(y)) = (&a, &b) else {
            panic!("two kinds of blocks")
        };
        assert!(Arc::ptr_eq(x, y));
        assert_eq!(counts(&a), (4096, 1));

        // Writing what is there already does not copy.
        b.set(9, block::STONE.state());
        assert_eq!(b.heap_size(), a.heap_size());
        assert!(matches!((&a, &b), (Section::Packed(x), Section::Packed(y)) if Arc::ptr_eq(x, y)));

        assert_eq!(b.set(5, BlockState::AIR), block::WATER.state());
        assert_eq!(a.get(5), block::WATER.state(), "the original is untouched");
        assert_eq!((b.get(5), counts(&b)), (BlockState::AIR, (4095, 0)));
    }

    #[test]
    fn uniform_sections_use_no_memory() {
        let s = Section::from_states(&[block::DIRT.state(); VOLUME]);
        assert_eq!(s, Section::Uniform(block::DIRT.state()));
        assert_eq!(s.heap_size(), 0);
        assert!(size_of::<Section>() <= 16);
    }
}
