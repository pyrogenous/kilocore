//! Bedrock, two layers of dirt and one of grass, everywhere.

use super::WorldGenerator;
use crate::data::{BlockState, block};
use crate::world::{Biome, Biomes, Chunk, SECTIONS};

pub struct Flat;

impl WorldGenerator for Flat {
    fn generate(&self, _: i32, _: i32) -> Chunk {
        let layers = [block::BEDROCK, block::DIRT, block::DIRT, block::GRASS_BLOCK];
        let mut states = [BlockState::AIR; 4096];
        for (layer, b) in states.chunks_mut(256).zip(layers) {
            layer.fill(b.state());
        }
        Chunk::from_states(
            &states,
            [const { Biomes::Uniform(Biome::PLAINS) }; SECTIONS],
        )
    }

    fn same_everywhere(&self) -> bool {
        true
    }
}

/// Nothing, everywhere. Who appears there needs something to stand on, which worlds of
/// this kind bring with them.
pub struct Void;

impl WorldGenerator for Void {
    fn generate(&self, _: i32, _: i32) -> Chunk {
        Chunk::from_states(&[], [const { Biomes::Uniform(Biome::PLAINS) }; SECTIONS])
    }

    fn same_everywhere(&self) -> bool {
        true
    }
}
