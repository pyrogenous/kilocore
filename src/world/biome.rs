//! Biomes: one for each cell of 4×4×4 blocks.

use crate::net::versions::{self, Version};
use std::sync::Arc;

/// Cells in a section.
pub const CELLS: usize = 64;

/// A biome by its place in the newest version's list, which is in alphabetical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct Biome(pub u8);

/// What clients of versions without a biome see in its place.
const REPLACED: [(&str, &str); 2] = [
    ("minecraft:dappled_forest", "minecraft:forest"),
    ("minecraft:sulfur_caves", "minecraft:dripstone_caves"),
];

fn names() -> &'static [&'static str] {
    let registry = versions::newest().data.registry("minecraft:worldgen/biome");
    registry.map_or(&[], |r| r.entries)
}

impl Biome {
    pub const PLAINS: Biome = Biome(41);

    /// With or without `minecraft:`.
    pub fn by_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let i = names().iter().position(|n| n[10..] == *name)?;
        Some(Self(i as u8))
    }

    /// With `minecraft:`.
    pub fn name(self) -> &'static str {
        names().get(self.0 as usize).unwrap_or(&"minecraft:plains")
    }

    /// Whether the newest version has a biome with this number.
    pub fn exists(self) -> bool {
        (self.0 as usize) < names().len()
    }

    /// The number clients of a version know it by.
    pub fn id_in(self, v: &Version) -> i32 {
        let Some(registry) = v.data.registry("minecraft:worldgen/biome") else {
            return 0;
        };
        let name = self.name();
        registry
            .index_of(name)
            .or_else(|| registry.index_of(REPLACED.iter().find(|r| r.0 == name)?.1))
            .or_else(|| registry.index_of("minecraft:plains"))
            .unwrap_or(0)
    }
}

/// The biomes of one section, ordered by y, z, x.
#[derive(Debug, Clone, PartialEq)]
pub enum Biomes {
    Uniform(Biome),
    Cells(Arc<[Biome; CELLS]>),
}

impl From<[Biome; CELLS]> for Biomes {
    fn from(cells: [Biome; CELLS]) -> Self {
        if cells.iter().all(|b| *b == cells[0]) {
            Biomes::Uniform(cells[0])
        } else {
            Biomes::Cells(Arc::new(cells))
        }
    }
}

impl Biomes {
    #[cfg(test)]
    pub fn get(&self, i: usize) -> Biome {
        match self {
            Biomes::Uniform(b) => *b,
            Biomes::Cells(c) => c[i],
        }
    }

    pub fn heap_size(&self) -> usize {
        match self {
            Biomes::Uniform(_) => 0,
            Biomes::Cells(_) => CELLS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_version_has_something_for_every_biome() {
        assert_eq!(Biome::PLAINS.name(), "minecraft:plains");
        assert!(names().is_sorted());
        for (i, name) in names().iter().enumerate() {
            let b = Biome::by_name(name).unwrap();
            assert_eq!((b.0 as usize, b.name()), (i, *name));
            for p in [775, 776, 777] {
                let v = versions::get(p).unwrap();
                let r = v.data.registry("minecraft:worldgen/biome").unwrap();
                let shown = r.entries[b.id_in(v) as usize];
                let replaced = REPLACED.iter().find(|r| r.0 == *name);
                assert!(shown == *name || replaced.is_some_and(|r| r.1 == shown));
            }
        }
    }
}
