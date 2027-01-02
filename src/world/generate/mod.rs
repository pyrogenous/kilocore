//! Where new chunks come from.
//!
//! A generator is a pure function of its seed and the chunk's position, so chunks that
//! nobody changed can be thrown away and made again.

mod flat;
#[cfg(test)]
mod hills;
pub mod pack;
mod vanilla;

pub use flat::{Flat, Void};
#[cfg(test)]
pub use hills::Hills;
pub use vanilla::{Natural, block_named, state_of};

use super::Chunk;

/// Parts of natural land that can be left out.
#[derive(Clone, Default)]
pub struct Parts {
    pub no_caves: bool,
    pub no_ores: bool,
    pub no_plants: bool,
    /// The game's structures, if they are wanted.
    pub structures: Option<std::sync::Arc<pack::Pack>>,
}

pub trait WorldGenerator: Send + Sync {
    /// The chunk at this position (in chunks). Must not depend on anything else.
    fn generate(&self, x: i32, z: i32) -> Chunk;

    /// Every chunk is the same one, so one encoded packet serves them all.
    fn same_everywhere(&self) -> bool {
        false
    }

    /// Where new players appear, if the generator knows a good place: the block their
    /// feet are in.
    fn spawn(&self) -> Option<[i32; 3]> {
        None
    }

    /// Forgets what it only remembers to be faster and did not need since the last time.
    fn forget_old(&self) {}

    /// Forgets everything it only remembers to be faster.
    fn trim(&self) {}
}
