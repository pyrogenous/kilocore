//! A column of sections, from the bottom of the world to the top.

use super::contents::{Contents, List};
use super::section::{Section, VOLUME};
use super::{Biomes, BlockPos, HEIGHT, MIN_Y, SECTIONS};
use crate::data::{BlockState, Place};
use crate::save::nbt::Compound;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub sections: [Section; SECTIONS],
    pub biomes: [Biomes; SECTIONS],
    /// What its blocks hold.
    pub contents: List,
    /// Mobs that live here since the chunk was made, until they are let out.
    pub settlers: Vec<Compound>,
}

/// Section and index in it of a block: `x` and `z` in the chunk, `y` in the world.
fn locate(x: usize, y: i32, z: usize) -> Option<(usize, usize)> {
    let y = usize::try_from(y - MIN_Y)
        .ok()
        .filter(|y| *y < HEIGHT as usize)?;
    Some((y / 16, (y % 16) << 8 | z << 4 | x))
}

impl Chunk {
    /// Packs `states`, ordered by y, z, x from the bottom of the world.
    pub fn from_states(states: &[BlockState], biomes: [Biomes; SECTIONS]) -> Self {
        let mut parts = states.as_chunks::<VOLUME>().0.iter();
        Self {
            sections: std::array::from_fn(|_| {
                parts.next().map_or(Section::AIR, Section::from_states)
            }),
            biomes,
            contents: Vec::new(),
            settlers: Vec::new(),
        }
    }

    /// Air outside the world's height.
    pub fn get(&self, x: usize, y: i32, z: usize) -> BlockState {
        locate(x, y, z).map_or(BlockState::AIR, |(s, i)| self.sections[s].get(i))
    }

    /// Changes a block and returns the old one, `None` outside the world's height.
    pub fn set(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> Option<BlockState> {
        let (s, i) = locate(x, y, z)?;
        Some(self.sections[s].set(i, state))
    }

    pub fn contents(&self, p: BlockPos) -> Option<&Arc<Contents>> {
        self.contents.iter().find(|c| c.0 == p).map(|c| &c.1)
    }

    /// `None` takes them away.
    pub fn set_contents(&mut self, p: BlockPos, new: Option<Contents>) {
        let at = self.contents.iter().position(|c| c.0 == p);
        match (at, new) {
            (Some(i), Some(new)) => self.contents[i].1 = Arc::new(new),
            (Some(i), None) => drop(self.contents.swap_remove(i)),
            (None, Some(new)) => self.contents.push((p, Arc::new(new))),
            (None, None) => {}
        }
    }

    /// Calls `f` with (x, y, z) and the state of every block that has a block entity,
    /// and of beds, which used to.
    pub fn with_entities(&self, mut f: impl FnMut(usize, i32, usize, BlockState)) {
        for (i, s) in self.sections.iter().enumerate() {
            let has = |s: &BlockState| {
                let b = s.block();
                b.entity().is_some() || b.place() == Place::Bed
            };
            let some = match s.view() {
                Some(v) if v.palette.is_empty() => true,
                Some(v) => v.palette.iter().any(has),
                None => has(&s.get(0)),
            };
            if some {
                s.for_each(|at, state| {
                    if has(&state) {
                        let y = MIN_Y + (i * 16 + (at >> 8)) as i32;
                        f(at & 15, y, at >> 4 & 15, state);
                    }
                });
            }
        }
    }

    /// Y of the first free block above everything that stops movement in a column.
    pub fn surface(&self, x: usize, z: usize) -> i32 {
        (MIN_Y..MIN_Y + HEIGHT)
            .rev()
            .find(|&y| self.get(x, y, z).blocks_motion().0)
            .map_or(MIN_Y, |y| y + 1)
    }

    pub fn heap_size(&self) -> usize {
        size_of::<Self>()
            + self.sections.iter().map(Section::heap_size).sum::<usize>()
            + self.biomes.iter().map(Biomes::heap_size).sum::<usize>()
            + self.contents.capacity() * size_of::<(BlockPos, Arc<Contents>)>()
            + self.contents.iter().map(|c| c.1.heap_size()).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::block;
    use crate::world::Biome;

    #[test]
    fn get_and_set_across_sections() {
        let mut c = Chunk {
            sections: [Section::AIR; SECTIONS],
            biomes: [const { Biomes::Uniform(Biome::PLAINS) }; SECTIONS],
            contents: Vec::new(),
            settlers: Vec::new(),
        };
        let stone = block::STONE.state();
        for (x, y, z) in [(0, MIN_Y, 0), (15, 0, 7), (3, 319, 15), (8, -1, 8)] {
            assert_eq!(c.set(x, y, z, stone), Some(BlockState::AIR));
            assert_eq!(c.get(x, y, z), stone);
            assert_eq!(c.surface(x, z), y + 1);
        }
        for y in [MIN_Y - 1, 320, i32::MIN / 2, i32::MAX / 2] {
            assert_eq!(c.set(0, y, 0, stone), None);
            assert_eq!(c.get(0, y, 0), BlockState::AIR);
        }
        assert_eq!(c.surface(1, 1), MIN_Y);
        let touched = c.sections.iter().filter(|s| s.heap_size() > 0).count();
        assert_eq!(touched, 4, "only the sections with a change have data");
    }
}
