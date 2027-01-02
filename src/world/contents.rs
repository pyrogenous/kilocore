//! What some blocks hold besides their state: the items in chests, the fire in furnaces,
//! the text of signs. The game calls these block entities.

use super::BlockPos;
use crate::data::{BlockId, Cooking, block, game};
use crate::inventory::{ItemStack, Menu};
use crate::save::nbt::Compound;
use std::sync::Arc;

/// Ticks of a furnace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fire {
    /// How long the fuel still burns, and did when it was lit.
    pub left: u16,
    pub fuel: u16,
    /// How far what is cooking is, and when it is done.
    pub done: u16,
    pub total: u16,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contents {
    /// As many as the block has room for, or none yet.
    pub items: Vec<ItemStack>,
    pub fire: Fire,
    /// Everything else it was saved with, which Kilocore does not understand or only
    /// shows to clients.
    pub other: Option<Arc<Compound>>,
}

/// The window of a block that keeps items, if it does.
pub fn menu_of(b: BlockId) -> Option<Menu> {
    Some(match game::block_entity_name(b.entity()?) {
        "chest" | "trapped_chest" | "barrel" => Menu::Rows(3),
        "shulker_box" => Menu::Shulker,
        "dispenser" | "dropper" => Menu::Square,
        "hopper" => Menu::Hopper,
        "furnace" => Menu::Furnace(Cooking::Smelting),
        "blast_furnace" => Menu::Furnace(Cooking::Blasting),
        "smoker" => Menu::Furnace(Cooking::Smoking),
        _ => return None,
    })
}

/// Blocks that do something by themselves as long as they are there.
pub fn works(b: BlockId, c: Option<&Contents>) -> bool {
    match menu_of(b) {
        Some(Menu::Hopper) => b == block::HOPPER,
        Some(Menu::Furnace(_)) => c.is_some_and(|c| {
            c.fire.left > 0 || c.fire.done > 0 || c.items.first().is_some_and(|s| !s.is_empty())
        }),
        _ => false,
    }
}

impl Contents {
    pub fn is_empty(&self) -> bool {
        self.other.is_none()
            && self.fire == Fire::default()
            && self.items.iter().all(|s| s.is_empty())
    }

    /// About what it takes; the rest is as it was in the file.
    pub fn heap_size(&self) -> usize {
        let other = self.other.as_ref().map_or(0, |_| 256);
        size_of::<Self>() + self.items.capacity() * size_of::<ItemStack>() + other
    }

    pub fn slots_differ(&self, other: &[ItemStack]) -> bool {
        let none = ItemStack::EMPTY;
        let own = self.items.iter().chain(std::iter::repeat(&none));
        own.zip(other).any(|(a, b)| a != b)
    }

    /// The slots, all of them.
    pub fn slots(&self, menu: Menu) -> Vec<ItemStack> {
        let mut items = self.items.clone();
        items.resize(menu.size(), ItemStack::EMPTY);
        items
    }
}

/// The contents of a chunk's blocks, in no order: there are few.
pub type List = Vec<(BlockPos, Arc<Contents>)>;
