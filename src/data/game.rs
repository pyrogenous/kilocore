//! Recipes, gear, mobs and block entities: what the tables in `rules.rs` are made of,
//! and how to look things up in them.
//!
//! The tables are constants, so what a server has switched off is never read and the
//! system does not even load those pages from the program's file.

use super::rules::{
    BIOME_SPAWNS, BLOCK_ENTITIES, COOKING, CRAFTING, FUEL, GEAR, INGREDIENTS, MOB_DROPS, MOBS,
    SMITHING, SPAWNS,
};
use super::{BlockId, ItemId, item};
use std::sync::OnceLock;

/// A crafting recipe. Cells are 0 for nothing, else 1 + an index into `INGREDIENTS`.
pub struct Craft {
    /// 0 if the order does not matter.
    width: u8,
    cells: &'static [u16],
    item: u16,
    count: u8,
}

pub const fn craft(width: u8, cells: &'static [u16], item: u16, count: u8) -> Craft {
    Craft {
        width,
        cells,
        item,
        count,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cooking {
    Smelting,
    Blasting,
    Smoking,
    Campfire,
}

pub struct Cook {
    pub kind: Cooking,
    pub from: u16,
    pub to: u16,
    pub ticks: u16,
}

/// What an item adds to the damage and speed of its owner's attacks, and to their armor.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gear {
    pub item: u16,
    pub damage: f32,
    pub speed: f32,
    pub armor: f32,
    pub toughness: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // the generator writes what the game has
pub enum Category {
    Monster,
    Creature,
    Ambient,
    Axolotls,
    UndergroundWaterCreature,
    WaterCreature,
    WaterAmbient,
    Misc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mob(pub u8);

pub struct MobInfo {
    /// In the entity type registry of the newest version.
    pub entity: u16,
    pub width: f32,
    pub height: f32,
    pub category: Category,
    pub health: f32,
    pub speed: f32,
    pub damage: f32,
    pub armor: f32,
    /// How far it notices someone.
    pub sight: f32,
    /// Part of a push it does not feel.
    pub steady: f32,
    pub(super) drops: (u16, u8),
}

/// One thing a mob can leave behind. Up to the next `last` they are alternatives.
#[derive(Debug, Clone, Copy)]
pub struct MobDrop {
    pub item: ItemId,
    /// Out of 65535.
    pub chance: u16,
    pub min: u8,
    pub max: u8,
    /// Only if a player killed it.
    pub player: bool,
    pub last: bool,
}

pub struct Spawn {
    pub mob: Mob,
    pub weight: u16,
    pub min: u8,
    pub max: u8,
}

fn matches(ingredient: u16, item: ItemId) -> bool {
    INGREDIENTS[ingredient as usize]
        .binary_search(&item.0)
        .is_ok()
}

impl Craft {
    /// `grid` is cut to the rows and columns that hold something.
    fn fits(&self, grid: &[ItemId], width: usize) -> bool {
        let fits = |cell: u16, item: ItemId| match cell {
            0 => item.0 == 0,
            n => matches(n - 1, item),
        };
        let w = self.width as usize;
        if w > 0 {
            let same = |mirror: bool| {
                self.cells.iter().enumerate().all(|(i, c)| {
                    let x = if mirror { w - 1 - i % w } else { i % w };
                    fits(*c, grid[i / w * w + x])
                })
            };
            return w == width && self.cells.len() == grid.len() && (same(false) || same(true));
        }
        let items: Vec<ItemId> = grid.iter().copied().filter(|i| i.0 != 0).collect();
        if items.len() != self.cells.len() {
            return false;
        }
        // Each cell needs an item of its own: a matching of at most nine with nine.
        fn assign(cells: &[u16], items: &[ItemId], used: u16) -> bool {
            let Some((cell, rest)) = cells.split_first() else {
                return true;
            };
            (0..items.len()).any(|i| {
                used >> i & 1 == 0
                    && matches(cell - 1, items[i])
                    && assign(rest, items, used | 1 << i)
            })
        }
        assign(self.cells, &items, 0)
    }
}

/// What a crafting grid of `width` columns makes.
pub fn crafted(grid: &[ItemId], width: usize) -> Option<(ItemId, u8)> {
    let full = |i: usize| grid[i].0 != 0;
    let used: Vec<usize> = (0..grid.len()).filter(|i| full(*i)).collect();
    let (first, last) = (used.first()? / width, used.last()? / width);
    let left = used.iter().map(|i| i % width).min()?;
    let right = used.iter().map(|i| i % width).max()?;
    let cut: Vec<ItemId> = (first..=last)
        .flat_map(|y| (left..=right).map(move |x| y * width + x))
        .map(|i| grid[i])
        .collect();
    let found = CRAFTING.iter().find(|c| c.fits(&cut, right - left + 1))?;
    Some((ItemId(found.item), found.count))
}

/// What is left of an ingredient.
pub fn remainder(used: ItemId) -> ItemId {
    match used {
        item::WATER_BUCKET | item::LAVA_BUCKET | item::MILK_BUCKET => item::BUCKET,
        item::HONEY_BOTTLE | item::DRAGON_BREATH => item::GLASS_BOTTLE,
        _ => item::AIR,
    }
}

pub fn cooked(kind: Cooking, from: ItemId) -> Option<&'static Cook> {
    COOKING
        .iter()
        .find(|c| c.kind == kind && matches(c.from, from))
}

/// The cooking recipe's ingredients, for clients that want to know what fits.
pub fn cookable(kind: Cooking) -> Vec<ItemId> {
    let recipes = COOKING.iter().filter(|c| c.kind == kind);
    union(recipes.map(|c| c.from))
}

/// Template, base or addition of a smithing table.
pub fn smithing_part(part: usize) -> Vec<ItemId> {
    union(SMITHING.iter().map(|s| s.0[part]))
}

fn union(ingredients: impl Iterator<Item = u16>) -> Vec<ItemId> {
    let mut all: Vec<u16> = ingredients
        .flat_map(|i| INGREDIENTS[i as usize])
        .copied()
        .collect();
    all.sort_unstable();
    all.dedup();
    all.into_iter().map(ItemId).collect()
}

/// Whether the item goes into this place of a smithing table.
pub fn smithing_takes(part: usize, item: ItemId) -> bool {
    SMITHING.iter().any(|s| matches(s.0[part], item))
}

pub fn smithed(parts: [ItemId; 3]) -> Option<ItemId> {
    SMITHING
        .iter()
        .find(|s| (0..3).all(|i| matches(s.0[i], parts[i])))
        .map(|s| ItemId(s.1))
}

impl ItemId {
    /// Ticks it burns in a furnace.
    pub fn fuel(self) -> Option<u16> {
        let i = FUEL.binary_search_by_key(&self.0, |f| f.0).ok()?;
        Some(FUEL[i].1)
    }

    pub fn gear(self) -> Gear {
        let i = GEAR.binary_search_by_key(&self.0, |g| g.item);
        i.map_or(Gear::default(), |i| GEAR[i])
    }
}

impl BlockId {
    /// The type of the block entity that belongs to it.
    pub fn entity(self) -> Option<u16> {
        let i = BLOCK_ENTITIES.binary_search_by_key(&self.0, |b| b.0).ok()?;
        Some(BLOCK_ENTITIES[i].1)
    }
}

struct Names {
    mobs: Vec<&'static str>,
    block_entities: Vec<&'static str>,
}

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut lines = include_str!("rule_names.txt").lines();
        let mut line = || lines.next().unwrap_or_default().split(' ').collect();
        Names {
            mobs: line(),
            block_entities: line(),
        }
    })
}

/// Without `minecraft:`.
pub fn block_entity_name(kind: u16) -> &'static str {
    names().block_entities[kind as usize]
}

impl Mob {
    #[cfg(test)]
    pub fn all() -> impl Iterator<Item = Self> {
        (0..MOBS.len() as u8).map(Self)
    }

    pub fn info(self) -> &'static MobInfo {
        &MOBS[self.0 as usize]
    }

    /// Without `minecraft:`.
    pub fn name(self) -> &'static str {
        names().mobs[self.0 as usize]
    }

    pub fn by_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let i = names().mobs.iter().position(|n| *n == name)?;
        Some(Self(i as u8))
    }

    pub fn drops(self) -> &'static [MobDrop] {
        let (first, n) = self.info().drops;
        &MOB_DROPS[first as usize..][..n as usize]
    }

    /// What appears by itself in a biome, by its number in the newest version.
    pub fn in_biome(biome: u8) -> &'static [Spawn] {
        let Some((first, n)) = BIOME_SPAWNS.get(biome as usize) else {
            return &[];
        };
        &SPAWNS[*first as usize..][..*n as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{block, mob};

    #[test]
    fn recipes_match_anywhere_in_the_grid() {
        let (o, p, s) = (item::AIR, item::OAK_PLANKS, item::STICK);
        assert_eq!(crafted(&[p, o, p, o], 2), Some((item::STICK, 4)));
        assert_eq!(crafted(&[o, p, o, p], 2), Some((item::STICK, 4)));
        assert_eq!(crafted(&[p, p, p, p], 2), Some((item::CRAFTING_TABLE, 1)));
        assert_eq!(crafted(&[o; 4], 2), None);
        let b = item::BIRCH_PLANKS;
        // Mixed woods make a chest, and axes work both ways around.
        let chest = [p, b, p, b, o, b, p, b, p];
        assert_eq!(crafted(&chest, 3), Some((item::CHEST, 1)));
        let c = item::COBBLESTONE;
        for axe in [[c, c, o, c, s, o, o, s, o], [o, c, c, o, s, c, o, s, o]] {
            assert_eq!(crafted(&axe, 3), Some((item::STONE_AXE, 1)));
        }
        assert_eq!(crafted(&[c, c, o, c, s, o, o, s, c], 3), None);
        // Shapeless, in any order.
        let (f, g) = (item::FLINT, item::IRON_INGOT);
        assert_eq!(crafted(&[f, o, o, g], 2), Some((item::FLINT_AND_STEEL, 1)));
        assert_eq!(crafted(&[g, f, o, o], 2), Some((item::FLINT_AND_STEEL, 1)));
        assert_eq!(crafted(&[g, f, f, o], 2), None);
    }

    #[test]
    fn furnaces_and_gear() {
        let iron = cooked(Cooking::Smelting, item::RAW_IRON).unwrap();
        assert_eq!((iron.to, iron.ticks), (item::IRON_INGOT.0, 200));
        assert!(cooked(Cooking::Smoking, item::RAW_IRON).is_none());
        assert!(cooked(Cooking::Smoking, item::BEEF).is_some());
        assert_eq!(item::COAL.fuel(), Some(1600));
        assert_eq!(item::STONE.fuel(), None);
        assert_eq!(item::IRON_SWORD.gear().damage, 5.0);
        assert_eq!(item::IRON_CHESTPLATE.gear().armor, 6.0);
        assert_eq!(item::DIRT.gear(), Gear::default());
        let parts = [
            item::NETHERITE_UPGRADE_SMITHING_TEMPLATE,
            item::DIAMOND_SWORD,
            item::NETHERITE_INGOT,
        ];
        assert_eq!(smithed(parts), Some(item::NETHERITE_SWORD));
    }

    #[test]
    fn mobs_and_block_entities() {
        assert!(Mob::all().all(|m| Mob::by_name(m.name()) == Some(m)));
        assert_eq!(mob::ZOMBIE.name(), "zombie");
        assert_eq!(mob::ZOMBIE.info().health, 20.0);
        assert_eq!(mob::ZOMBIE.drops()[0].item, item::ROTTEN_FLESH);
        let plains = Mob::in_biome(crate::world::Biome::PLAINS.0);
        assert!(plains.iter().any(|s| s.mob == mob::COW));
        let chest = block::CHEST.entity().unwrap();
        assert_eq!(block_entity_name(chest), "chest");
        assert_eq!(block::STONE.entity(), None);
    }
}
