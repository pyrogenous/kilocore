//! Bedrock, two layers of dirt and one of grass, everywhere.

use super::WorldGenerator;
use crate::data::{BlockState, block};
use crate::world::{Biome, Chunk};

pub struct Flat;

impl WorldGenerator for Flat {
    fn generate(&self, _: i32, _: i32) -> Chunk {
        let layers = [block::BEDROCK, block::DIRT, block::DIRT, block::GRASS_BLOCK];
        let mut states = [BlockState::AIR; 4096];
        for (layer, b) in states.chunks_mut(256).zip(layers) {
            layer.fill(b.state());
        }
        Chunk::from_states(&states, [Biome::Plains; 16])
    }

    fn same_everywhere(&self) -> bool {
        true
    }
}
