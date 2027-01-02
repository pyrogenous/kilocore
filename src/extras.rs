//! Item components that are rare: enchantments, names and everything else the server
//! only keeps. Each different set of them is stored once; an
//! [`ItemStack`](crate::inventory::ItemStack) has its number.
//!
//! The list only grows, so a number stays valid. It is as long as the number of
//! different special items since the start, and ends at 65535: what comes after is an
//! ordinary item.

use crate::save::nbt::{Compound, Tag};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Table {
    sets: Vec<Arc<Compound>>,
    /// By content.
    numbers: HashMap<Vec<u8>, u16>,
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Table>> {
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The number of a set of components; 0 if it is empty.
pub fn number(components: Compound) -> u16 {
    if components.iter().next().is_none() {
        return 0;
    }
    let key = components.to_bytes();
    let mut table = lock();
    let table = table.get_or_insert_default();
    if let Some(n) = table.numbers.get(&key) {
        return *n;
    }
    let Ok(n) = u16::try_from(table.sets.len() + 1) else {
        return 0;
    };
    table.sets.push(Arc::new(components));
    table.numbers.insert(key, n);
    n
}

pub fn get(n: u16) -> Option<Arc<Compound>> {
    let i = (n as usize).checked_sub(1)?;
    lock().as_ref()?.sets.get(i).cloned()
}

/// Names and levels of the enchantments of an item, or of those a book holds.
pub fn enchantments(c: &Compound, stored: bool) -> Vec<(&str, i32)> {
    let key = if stored {
        "minecraft:stored_enchantments"
    } else {
        "minecraft:enchantments"
    };
    let levels = c.compound(key);
    // Until 1.21.4 they were one level further down.
    let levels = levels.map(|l| l.compound("levels").unwrap_or(l));
    levels
        .into_iter()
        .flat_map(|l| l.iter())
        .filter_map(|(name, level)| Some((name, level.int()? as i32)))
        .collect()
}

/// The level of an enchantment, without `minecraft:`.
pub fn level(extra: u16, name: &str) -> i32 {
    let Some(c) = get(extra) else {
        return 0;
    };
    let all = enchantments(&c, false);
    let found = all
        .iter()
        .find(|(n, _)| n.strip_prefix("minecraft:").unwrap_or(n) == name);
    found.map_or(0, |e| e.1)
}

/// The name a player gave the item: a text component.
pub fn custom_name(c: &Compound) -> Option<&Tag> {
    c.get("minecraft:custom_name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_components_have_the_same_number() {
        let sharp = |level: i32| {
            let levels = Compound::default().with("minecraft:sharpness", level);
            Compound::default().with("minecraft:enchantments", levels)
        };
        let (a, b) = (number(sharp(3)), number(sharp(4)));
        assert!(a > 0 && a != b);
        assert_eq!(number(sharp(3)), a);
        assert_eq!((level(a, "sharpness"), level(b, "sharpness")), (3, 4));
        assert_eq!((level(a, "smite"), level(0, "sharpness")), (0, 0));
        assert_eq!(number(Compound::default()), 0);
    }
}
