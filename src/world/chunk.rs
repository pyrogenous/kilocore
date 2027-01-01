//! A column of sections, from the bottom of the world to the top.

use super::section::{Section, VOLUME};
use super::{Biomes, HEIGHT, MIN_Y, SECTIONS};
use crate::data::BlockState;

#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub sections: [Section; SECTIONS],
    pub biomes: [Biomes; SECTIONS],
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
