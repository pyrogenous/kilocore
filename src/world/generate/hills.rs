//! Simple hills for tests: many kinds of blocks, made in no time.

use super::WorldGenerator;
use crate::data::{BlockState, block};
use crate::world::{Biome, Biomes, Chunk, HEIGHT, MIN_Y, SEA_LEVEL, SECTIONS};

pub struct Hills(pub i64);

impl WorldGenerator for Hills {
    fn generate(&self, x: i32, z: i32) -> Chunk {
        let mut states = vec![BlockState::AIR; (256 * HEIGHT) as usize];
        for (i, s) in states.iter_mut().enumerate() {
            let y = i as i32 / 256 + MIN_Y;
            let at = [x * 16 + i as i32 % 16, z * 16 + i as i32 / 16 % 16];
            let [a, b] = at.map(|v| f64::from(v) / 9.0 + self.0 as f64);
            let height = SEA_LEVEL + ((a.sin() + b.cos()) * 8.0) as i32;
            let dice = (at[0] * 31 + y * 17 + at[1] * 13 + self.0 as i32).rem_euclid(97);
            let b = match height - y {
                _ if y == MIN_Y => block::BEDROCK,
                0 if y >= SEA_LEVEL => block::GRASS_BLOCK,
                0..4 => block::DIRT,
                4.. if dice == 0 => block::COAL_ORE,
                4.. if dice == 1 => block::IRON_ORE,
                4.. if dice < 9 => block::ANDESITE,
                4.. => block::STONE,
                _ if y < SEA_LEVEL => block::WATER,
                -1 if dice < 9 => block::SHORT_GRASS,
                _ => continue,
            };
            *s = b.state();
        }
        let biomes = [Biome::PLAINS, Biome(1)].map(Biomes::Uniform);
        Chunk::from_states(
            &states,
            std::array::from_fn::<_, SECTIONS, _>(|s| biomes[s % 2].clone()),
        )
    }
}
