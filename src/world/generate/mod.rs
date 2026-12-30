//! Where new chunks come from.
//!
//! A generator is a pure function of its seed and the chunk's position, so chunks that
//! nobody changed can be thrown away and made again. Structures, more dimensions and
//! other terrain plug in as further implementations, or steps of [`noise::Noise`].

mod flat;
mod noise;

pub use flat::Flat;
pub use noise::Noise;

use super::Chunk;

pub trait WorldGenerator: Send + Sync {
    /// The chunk at this position (in chunks). Must not depend on anything else.
    fn generate(&self, x: i32, z: i32) -> Chunk;

    /// Every chunk is the same one, so one encoded packet serves them all.
    fn same_everywhere(&self) -> bool {
        false
    }

    /// The column (in blocks) new players appear in.
    fn spawn_column(&self) -> (i32, i32) {
        (0, 0)
    }
}
