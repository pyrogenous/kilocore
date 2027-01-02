//! Sky and block light of one chunk, for the packet that shows it.
//!
//! Clients update light themselves when a block changes, so the server only works it
//! out when it encodes a chunk. Light does not cross into neighbouring chunks yet: a
//! cave or an overhang on a chunk border can be a little too dark.

use super::{Chunk, HEIGHT, SECTIONS};

const LAYER: usize = 256;

/// Light of the sections from the bottom of the world to a little above the highest
/// block; everything higher has full sky light. Two blocks per byte.
pub struct Light {
    pub sky: Vec<[u8; 2048]>,
    pub block: Vec<[u8; 2048]>,
    /// Highest block + 1 of each column, from the bottom of the world, for the client's
    /// heightmaps: any block, blocks that stop movement, the same without leaves.
    pub heights: [[u16; LAYER]; 3],
}

/// Spreads light from the cells in `queue` to their neighbours.
fn spread(light: &mut [u8], opacity: &[u8], queue: &mut Vec<u32>) {
    let mut at = 0;
    while at < queue.len() {
        let i = queue[at] as usize;
        at += 1;
        let level = light[i];
        let (x, z) = (i % 16, i / 16 % 16);
        let near = [
            (x > 0).then(|| i - 1),
            (x < 15).then(|| i + 1),
            (z > 0).then(|| i - 16),
            (z < 15).then(|| i + 16),
            i.checked_sub(LAYER),
            Some(i + LAYER).filter(|&n| n < light.len()),
        ];
        for n in near.into_iter().flatten() {
            let to = level.saturating_sub(opacity[n].max(1));
            if to > light[n] {
                light[n] = to;
                if to > 1 {
                    queue.push(n as u32);
                }
            }
        }
    }
    queue.clear();
}

fn pack(light: &[u8]) -> Vec<[u8; 2048]> {
    let sections = light.as_chunks::<4096>().0.iter();
    sections
        .map(|s| std::array::from_fn(|i| s[i * 2] | s[i * 2 + 1] << 4))
        .collect()
}

impl Light {
    /// Light from blocks and from the sky at a place in the chunk.
    pub fn at(&self, x: usize, y: i32, z: usize) -> (u8, u8) {
        let y = (y - super::MIN_Y) as usize;
        let i = (y % 16) << 8 | z << 4 | x;
        let level = |l: &[[u8; 2048]], above: u8| {
            l.get(y / 16)
                .map_or(above, |s| s[i / 2] >> (i % 2 * 4) & 15)
        };
        (level(&self.block, 0), level(&self.sky, 15))
    }

    pub fn of(chunk: &Chunk) -> Self {
        let top = chunk
            .sections
            .iter()
            .rposition(|s| *s != super::Section::AIR)
            .map_or(0, |i| i + 1);
        // One section of air above, so light can go around the highest blocks.
        let sections = (top + 1).min(SECTIONS);
        let cells = sections * 4096;

        let mut heights = [[0u16; LAYER]; 3];
        let mut opacity = vec![0u8; cells];
        let mut block = vec![0u8; cells];
        let mut queue = Vec::new();
        for (s, section) in chunk.sections[..top].iter().enumerate() {
            let base = s * 4096;
            // Neighbouring blocks are usually the same: look each run up once.
            let mut last = None;
            let mut info = (0, 0, [false; 3]);
            section.for_each(|i, state| {
                if last != Some(state) {
                    last = Some(state);
                    let (motion, solid) = state.blocks_motion();
                    let any = !state.is_air();
                    info = (state.opacity(), state.light(), [any, motion, solid]);
                }
                let (dark, bright, tall) = info;
                opacity[base + i] = dark;
                if bright > 0 {
                    block[base + i] = bright;
                    queue.push((base + i) as u32);
                }
                for (map, tall) in heights.iter_mut().zip(tall) {
                    if tall {
                        map[i % LAYER] = ((base + i) / LAYER + 1) as u16;
                    }
                }
            });
        }
        let has_block_light = !queue.is_empty();
        spread(&mut block, &opacity, &mut queue);

        // Straight down the sky loses nothing until something takes light away.
        let mut sky = vec![0u8; cells];
        let floor: [usize; LAYER] = std::array::from_fn(|c| {
            let mut y = cells / LAYER;
            while y > 0 && opacity[(y - 1) * LAYER + c] == 0 {
                y -= 1;
                sky[y * LAYER + c] = 15;
            }
            y
        });
        // From there it spreads where a neighbour column is darker, and downwards.
        for (c, &from) in floor.iter().enumerate() {
            let (x, z) = (c % 16, c / 16);
            let near = [
                (x > 0).then(|| c - 1),
                (x < 15).then(|| c + 1),
                (z > 0).then(|| c - 16),
                (z < 15).then(|| c + 16),
            ];
            let highest = near.into_iter().flatten().map(|n| floor[n]).max();
            let to = highest.unwrap_or(0).max(from + 1).min(cells / LAYER);
            queue.extend((from..to).map(|y| (y * LAYER + c) as u32));
        }
        spread(&mut sky, &opacity, &mut queue);

        debug_assert!(sections * 16 <= HEIGHT as usize);
        Self {
            sky: pack(&sky),
            block: if has_block_light {
                pack(&block)
            } else {
                Vec::new()
            },
            heights,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{BlockState, block};
    use crate::world::{Biome, Biomes, MIN_Y, Section};

    fn at(l: &[[u8; 2048]], x: usize, y: i32, z: usize) -> u8 {
        let y = (y - MIN_Y) as usize;
        let i = (y % 16) << 8 | z << 4 | x;
        l[y / 16][i / 2] >> (i % 2 * 4) & 15
    }

    #[test]
    fn a_cave_with_an_opening_and_a_torch() {
        let mut c = Chunk {
            sections: [Section::AIR; SECTIONS],
            biomes: [const { Biomes::Uniform(Biome::PLAINS) }; SECTIONS],
            contents: Vec::new(),
            settlers: Vec::new(),
        };
        c.sections[0] = Section::Uniform(block::STONE.state());
        // A tunnel three below the surface, open to the sky at x = 0.
        for x in 0..16 {
            c.set(x, -52, 8, BlockState::AIR);
        }
        for y in -52..-48 {
            c.set(0, y, 8, BlockState::AIR);
        }
        c.set(15, -52, 8, block::TORCH.state());
        let l = Light::of(&c);
        assert_eq!(at(&l.sky, 0, -52, 8), 15, "under the opening");
        assert_eq!(at(&l.sky, 1, -52, 8), 14);
        assert_eq!(at(&l.sky, 5, -52, 8), 10);
        assert_eq!(at(&l.sky, 15, -52, 8), 0);
        assert_eq!(at(&l.sky, 5, -51, 8), 0, "inside stone");
        assert_eq!(at(&l.sky, 5, -48, 8), 15, "above the ground");
        assert_eq!(at(&l.block, 15, -52, 8), 14);
        assert_eq!(at(&l.block, 5, -52, 8), 4);
        assert_eq!(l.sky.len(), 2, "one section of air above");
        assert_eq!(l.heights[0][8 << 4 | 3], 16);
        assert_eq!(l.heights[1][8 << 4], 12, "down the opening");

        c.set(15, -52, 8, BlockState::AIR);
        assert!(Light::of(&c).block.is_empty(), "nothing glows");
    }
}
