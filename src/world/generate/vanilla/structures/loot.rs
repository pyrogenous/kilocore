//! What is in the chests of structures.

use super::super::choice::{list, shuffle};
use super::super::random::{Legacy, Random};
use super::pools::names;
use crate::data::ItemId;
use crate::extras;
use crate::inventory::ItemStack;
use crate::save::nbt::Compound;
use crate::world::generate::pack::Pack;
use serde_json::Value as Json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

pub struct Loot {
    pack: Arc<Pack>,
    tables: Mutex<HashMap<String, Arc<Json>>>,
}

/// A number that may be random.
fn number(v: &Json, r: &mut Legacy) -> f32 {
    if let Some(n) = v.as_f64() {
        return n as f32;
    }
    let of = |k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
    match short(v["type"].as_str().unwrap_or("uniform")) {
        "constant" => of("value"),
        "binomial" => {
            let n = (0..of("n") as i32).filter(|_| r.float() < of("p")).count();
            n as f32
        }
        _ => r.float_between(of("min"), of("max")),
    }
}

fn whole(v: &Json, r: &mut Legacy) -> i32 {
    let range = (v["min"].as_f64(), v["max"].as_f64());
    match range {
        (Some(min), Some(max)) => r.between(min as i32, max as i32),
        _ => number(v, r).round() as i32,
    }
}

/// Functions are called modifiers since 26.3, and there can be one or a list.
fn modifiers(v: &Json) -> Vec<&Json> {
    let all = [&v["modifier"], &v["modifiers"], &v["functions"]];
    let lists = all.into_iter().flat_map(|v| match v {
        Json::Array(all) => all.iter().collect(),
        Json::Null => Vec::new(),
        one => vec![one],
    });
    lists.collect()
}

/// Something on its way into a chest.
struct Found {
    item: ItemId,
    count: i32,
    damage: f32,
    extra: Compound,
}

impl Loot {
    pub fn new(pack: Arc<Pack>) -> Self {
        Self {
            pack,
            tables: Mutex::default(),
        }
    }

    fn table(&self, name: &str) -> Arc<Json> {
        let name = short(name);
        let lock = || self.tables.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = lock().get(name) {
            return t.clone();
        }
        let table = self.pack.json(&format!("loot_table/{name}"));
        let table = Arc::new(table.unwrap_or_default());
        lock().insert(name.to_owned(), table.clone());
        table
    }

    pub fn forget(&self) {
        let mut tables = self.tables.lock().unwrap_or_else(PoisonError::into_inner);
        *tables = HashMap::new();
    }

    /// Fills the slots of something; always the same way for a seed.
    pub fn fill(&self, name: &str, slots: usize, seed: i64) -> Vec<ItemStack> {
        let mut r = Legacy::new(seed);
        let mut found = Vec::new();
        self.roll(&self.table(name), &mut r, &mut found, 0);
        let mut stacks = Vec::new();
        for f in found {
            let most = f.item.max_stack().max(1);
            let extra = extras::number(f.extra);
            let wear = f32::from(f.item.max_damage()) * f.damage;
            let mut left = f.count.max(0);
            while left > 0 {
                let n = left.min(i32::from(most));
                left -= n;
                stacks.push(ItemStack {
                    extra,
                    ..ItemStack::with_damage(f.item, n as u8, wear as u16)
                });
            }
        }
        stacks.truncate(slots);
        // Full stacks are split as long as there is room.
        while stacks.len() < slots.min(27) * 2 / 3 {
            let Some(i) = stacks.iter().position(|s| s.count > 1) else {
                break;
            };
            if r.boolean() {
                break;
            }
            let half = r.within(1, i32::from(stacks[i].count) / 2) as u8;
            let mut other = stacks[i];
            stacks[i].count -= half;
            other.count = half;
            stacks.push(other);
        }
        let mut places: Vec<usize> = (0..slots).collect();
        shuffle(&mut places, &mut r);
        let mut out = vec![ItemStack::EMPTY; slots];
        for (place, s) in places.into_iter().zip(stacks) {
            out[place] = s;
        }
        out
    }

    fn roll(&self, table: &Json, r: &mut Legacy, out: &mut Vec<Found>, depth: u8) {
        if depth > 8 {
            return;
        }
        for pool in list(&table["pools"]) {
            if !holds(pool, r) {
                continue;
            }
            for _ in 0..whole(&pool["rolls"], r) {
                let entries: Vec<&Json> = list(&pool["entries"]).filter(|e| holds(e, r)).collect();
                let weight = |e: &Json| e["weight"].as_i64().unwrap_or(1).max(0) as i32;
                let total = entries.iter().map(|e| weight(e)).sum::<i32>();
                if total <= 0 {
                    continue;
                }
                let mut at = r.below(total);
                let entry = entries.into_iter().find(|e| {
                    at -= weight(e);
                    at < 0
                });
                let Some(entry) = entry else { continue };
                let first = out.len();
                match short(entry["type"].as_str().unwrap_or("item")) {
                    "item" => {
                        let name = entry["name"].as_str().unwrap_or_default();
                        out.extend(ItemId::by_name(name).map(|item| Found {
                            item,
                            count: 1,
                            damage: 0.0,
                            extra: Compound::default(),
                        }));
                    }
                    "loot_table" => match &entry["value"] {
                        Json::String(name) => self.roll(&self.table(name), r, out, depth + 1),
                        Json::Null => {
                            let name = entry["name"].as_str().unwrap_or_default();
                            self.roll(&self.table(name), r, out, depth + 1);
                        }
                        inner => self.roll(inner, r, out, depth + 1),
                    },
                    _ => {} // nothing
                }
                let all = modifiers(entry).into_iter().chain(modifiers(pool));
                for m in all.chain(modifiers(table)) {
                    for f in &mut out[first..] {
                        self.modify(m, f, r);
                    }
                }
            }
        }
    }

    fn modify(&self, m: &Json, f: &mut Found, r: &mut Legacy) {
        if !holds(m, r) {
            return;
        }
        let type_ = m["type"].as_str().or(m["function"].as_str());
        match short(type_.unwrap_or_default()) {
            "set_count" => {
                let n = whole(&m["count"], r);
                f.count = if m["add"] == true { f.count + n } else { n };
            }
            "set_damage" => f.damage = (1.0 - number(&m["damage"], r)).clamp(0.0, 1.0),
            "enchant_randomly" => self.enchant(&m["options"], 1, f, r),
            "enchant_with_levels" => {
                let more = number(&m["levels"], r) as i32 / 15;
                self.enchant(&m["options"], 1 + r.below(more + 1), f, r);
            }
            "set_potion" => {
                let id = m["id"].as_str().unwrap_or("minecraft:water");
                let contents = Compound::default().with("potion", id);
                f.extra.set("minecraft:potion_contents", contents);
            }
            "set_ominous_bottle_amplifier" => {
                let n = whole(&m["amplifier"], r);
                f.extra.set("minecraft:ominous_bottle_amplifier", n);
            }
            _ => {} // maps, names and stews stay ordinary
        }
    }

    /// Adds up to `n` enchantments that go with the item and with each other.
    fn enchant(&self, options: &Json, n: i32, f: &mut Found, r: &mut Legacy) {
        let book = f.item.name() == "book";
        let all = match options {
            Json::Null => names(&self.pack, "enchantment", &"#on_random_loot".into()),
            some => names(&self.pack, "enchantment", some),
        };
        let mut fitting = Vec::new();
        for name in all {
            let Some(e) = self.pack.json(&format!("enchantment/{name}")) else {
                continue;
            };
            let items = || names(&self.pack, "item", &e["supported_items"]);
            if book || items().iter().any(|i| i == f.item.name()) {
                fitting.push((name, e));
            }
        }
        let mut chosen = Compound::default();
        for _ in 0..n {
            if fitting.is_empty() {
                break;
            }
            let (name, e) = fitting.swap_remove(r.below(fitting.len() as i32) as usize);
            let most = e["max_level"].as_i64().unwrap_or(1).max(1) as i32;
            chosen.set(&format!("minecraft:{name}"), r.within(1, most));
            let others = names(&self.pack, "enchantment", &e["exclusive_set"]);
            fitting.retain(|(n, _)| !others.contains(n));
        }
        if chosen.iter().next().is_none() {
            return;
        }
        let key = if book {
            f.item = ItemId::by_name("enchanted_book").unwrap_or(f.item);
            "minecraft:stored_enchantments"
        } else {
            "minecraft:enchantments"
        };
        f.extra.set(key, chosen);
    }
}

/// Only chance is known here; what depends on a place counts as true.
fn holds(v: &Json, r: &mut Legacy) -> bool {
    let all = [&v["condition"], &v["conditions"]];
    let mut lists = all.into_iter().flat_map(|v| match v {
        Json::Array(all) => all.iter().collect(),
        Json::Null | Json::String(_) => Vec::new(),
        one => vec![one],
    });
    lists.all(|c| {
        let type_ = c["type"].as_str().or(c["condition"].as_str());
        match short(type_.unwrap_or_default()) {
            "random_chance" => r.float() < number(&c["chance"], r),
            _ => true,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::generate::pack::tests::local;

    #[test]
    fn every_chest_gets_something() {
        let Some(pack) = local() else { return };
        let pack = Arc::new(pack);
        let loot = Loot::new(pack.clone());
        let (mut full, mut enchanted) = (0, 0);
        let tables = pack.list("loot_table/chests/");
        assert!(tables.len() > 40, "{tables:?}");
        for name in &tables {
            for seed in 0..8 {
                let name = format!("minecraft:chests/{name}");
                let items = loot.fill(&name, 27, seed);
                assert_eq!(items, loot.fill(&name, 27, seed));
                full += usize::from(items.iter().any(|s| !s.is_empty()));
                enchanted += items.iter().filter(|s| s.extra != 0).count();
                for s in items.iter().filter(|s| !s.is_empty()) {
                    assert!(s.count <= s.item.max_stack());
                }
            }
        }
        assert!(
            full > tables.len() * 8 * 9 / 10 && enchanted > 50,
            "{full} {enchanted}"
        );
    }
}
