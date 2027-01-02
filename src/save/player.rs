//! Players as the game writes them: one file each, by UUID.

use super::DATA_VERSION;
use super::chunk::{items_tag, read_items};
use super::nbt::{Compound, Tag};
use crate::data::ItemId;
use crate::extras;
use crate::inventory::{HOTBAR, Inventory, ItemStack, OFFHAND};
use crate::mechanics::Vitals;
use crate::net::play::GameMode;

/// What is kept of a player who is not there.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerData {
    /// `None` if they are somewhere this server does not have.
    pub pos: Option<[f64; 3]>,
    /// Yaw and pitch in degrees.
    pub rot: [f32; 2],
    pub mode: GameMode,
    pub inventory: Inventory,
    /// What they keep in ender chests; empty if nothing.
    pub ender: Vec<ItemStack>,
    pub vitals: Vitals,
}

const OVERWORLD: &str = "minecraft:overworld";
const DAMAGE: &str = "minecraft:damage";
/// Where armor and the off hand are in the inventory window.
const EQUIPMENT: [(&str, usize); 5] = [
    ("head", 5),
    ("chest", 6),
    ("legs", 7),
    ("feet", 8),
    ("offhand", OFFHAND),
];

/// The window's slot for a slot number in the file: the hotbar comes first there.
fn window_slot(slot: i64) -> Option<usize> {
    let slot = usize::try_from(slot).ok()?;
    match slot {
        0..9 => Some(HOTBAR.start + slot),
        9..36 => Some(slot),
        _ => None,
    }
}

/// The same with armor and the off hand, which had numbers of their own until 1.21.4.
fn any_slot(slot: i64) -> Option<usize> {
    match slot {
        100..104 => Some(8 - (slot - 100) as usize),
        -106 => Some(OFFHAND),
        _ => window_slot(slot),
    }
}

/// Text was in JSON until 1.21.4.
fn text(t: &Tag) -> Option<Tag> {
    let json = t.str().filter(|s| s.starts_with(['{', '"', '[']))?;
    fn convert(v: &serde_json::Value) -> Option<Tag> {
        use serde_json::Value;
        Some(match v {
            Value::String(s) => s.as_str().into(),
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => Tag::Double(n.as_f64()?),
            Value::Array(all) => {
                // Parts of a list have to be of one kind.
                let part = |v: &Value| match v {
                    Value::String(s) => Some(Compound::default().with("text", s.as_str()).into()),
                    v => convert(v),
                };
                Tag::List(all.iter().filter_map(part).collect())
            }
            Value::Object(all) => {
                let mut c = Compound::default();
                for (k, v) in all {
                    if let Some(v) = convert(v) {
                        c.set(k, v);
                    }
                }
                c.into()
            }
            Value::Null => return None,
        })
    }
    convert(&serde_json::from_str(json).ok()?)
}

/// What an item had besides its kind and number before 1.20.5, in today's words.
fn from_old_tag(tag: &Compound) -> Compound {
    let mut c = Compound::default();
    if let Some(damage) = tag.int("Damage") {
        c.set(DAMAGE, damage as i32);
    }
    for (old, new) in [
        ("Enchantments", "minecraft:enchantments"),
        ("StoredEnchantments", "minecraft:stored_enchantments"),
    ] {
        let mut levels = Compound::default();
        for e in tag.list(old).unwrap_or_default() {
            let level = e
                .compound()
                .and_then(|e| Some((e.str("id")?, e.int("lvl")?)));
            if let Some((id, level)) = level {
                levels.set(id, level as i32);
            }
        }
        if levels.iter().next().is_some() {
            c.set(new, levels);
        }
    }
    if let Some(name) = tag.compound("display").and_then(|d| d.get("Name")) {
        c.set("minecraft:custom_name", name.clone());
    }
    if let Some(potion) = tag.str("Potion") {
        let potion = Compound::default().with("potion", potion);
        c.set("minecraft:potion_contents", potion);
    }
    let inside = tag.compound("BlockEntityTag").and_then(|b| b.list("Items"));
    let inside = inside.unwrap_or_default().iter().filter_map(|t| {
        let t = t.compound()?;
        let entry = Compound::default().with("slot", t.int("Slot")? as i32);
        Some(Tag::from(entry.with("item", item_tag(read_item(t)))))
    });
    let inside: Vec<Tag> = inside.collect();
    if !inside.is_empty() {
        c.set("minecraft:container", inside);
    }
    c
}

/// Items that have another name now.
fn item_named(name: &str) -> Option<ItemId> {
    ItemId::by_name(name).or_else(|| {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        ItemId::by_name(match name {
            "grass" => "short_grass",
            "scute" => "turtle_scute",
            "chain" => "iron_chain",
            _ => return None,
        })
    })
}

pub fn item_tag(s: ItemStack) -> Compound {
    let mut c = Compound::default()
        .with("id", format!("minecraft:{}", s.item.name()))
        .with("count", s.count as i32);
    let extra = extras::get(s.extra);
    let mut components = extra.map_or_else(Compound::default, |c| Compound::clone(&c));
    if s.damage > 0 {
        components.set(DAMAGE, s.damage as i32);
    }
    if components.iter().next().is_some() {
        c.set("components", components);
    }
    c
}

pub fn read_item(c: &Compound) -> ItemStack {
    let Some(item) = c.str("id").and_then(item_named) else {
        return ItemStack::EMPTY;
    };
    let mut components = match (c.compound("components"), c.compound("tag")) {
        (Some(c), _) => c.clone(),
        (None, Some(tag)) => from_old_tag(tag),
        _ => Compound::default(),
    };
    if let Some(name) = components.get("minecraft:custom_name").and_then(text) {
        components.set("minecraft:custom_name", name);
    }
    let damage = components.remove(DAMAGE).and_then(|d| d.int());
    let s = ItemStack::with_damage(
        item,
        // `Count` is how it was called before 1.20.5.
        (c.int("count").or_else(|| c.int("Count")))
            .unwrap_or(1)
            .clamp(0, 99) as u8,
        damage.unwrap_or(0).clamp(0, u16::MAX as i64) as u16,
    );
    if s.is_empty() {
        return s;
    }
    ItemStack {
        extra: extras::number(components),
        ..s
    }
}

fn doubles(v: [f64; 3]) -> Vec<Tag> {
    v.map(Tag::Double).to_vec()
}

fn numbers<const N: usize>(c: &Compound, name: &str) -> Option<[f64; N]> {
    let list: Vec<f64> = c.list(name)?.iter().filter_map(Tag::number).collect();
    let all: [f64; N] = list.try_into().ok()?;
    all.iter().all(|v| v.is_finite()).then_some(all)
}

impl PlayerData {
    /// The player for a file. Whatever else `old`, the last version of it, has is kept.
    pub fn encode(&self, uuid: u128, old: Option<Compound>) -> Compound {
        let mut c = old.unwrap_or_default();
        let inventory: Vec<Tag> = (0..36)
            .filter_map(|slot| Some((slot, self.inventory.get(window_slot(slot)?))))
            .filter(|(_, s)| !s.is_empty())
            .map(|(slot, s)| item_tag(s).with("Slot", slot as i8).into())
            .collect();
        let mut equipment = Compound::default();
        for (name, slot) in EQUIPMENT {
            let s = self.inventory.get(slot);
            if !s.is_empty() {
                equipment.set(name, item_tag(s));
            }
        }
        let v = &self.vitals;
        let uuid: [u32; 4] = std::array::from_fn(|i| (uuid >> (96 - 32 * i)) as u32);
        c.set("DataVersion", DATA_VERSION);
        c.set("UUID", uuid.map(|i| i as i32).to_vec());
        if let Some(pos) = self.pos {
            c.set("Dimension", OVERWORLD);
            c.set("Pos", doubles(pos));
        }
        c.set("Motion", doubles([0.0; 3]));
        c.set("Rotation", self.rot.map(Tag::Float).to_vec());
        c.set("playerGameType", self.mode as i32);
        c.set("SelectedItemSlot", self.inventory.selected() as i32);
        c.set("Inventory", inventory);
        c.set("equipment", equipment);
        c.set("EnderItems", items_tag(&self.ender));
        c.set("Health", v.health);
        c.set("Air", v.breath);
        c.set("foodLevel", v.food as i32);
        c.set("foodSaturationLevel", v.saturation);
        c.set("foodExhaustionLevel", v.exhaustion);
        c.set("foodTickTimer", v.timer as i32);
        c
    }

    /// `None` if the file is not a player.
    pub fn decode(c: &Compound) -> Option<Self> {
        let limit = crate::net::play::MAX_COORDINATE;
        let here = c.str("Dimension").is_none_or(|d| d == OVERWORLD);
        let pos = numbers::<3>(c, "Pos")?.map(|v| v.clamp(-limit, limit));
        let pos = here.then_some(pos);
        let rot = numbers::<2>(c, "Rotation").unwrap_or_default();
        let mode = c.int("playerGameType").and_then(|m| {
            let i = usize::try_from(m).ok()?;
            GameMode::ALL.get(i).copied()
        });

        let mut inventory = Inventory::default();
        for item in c.list("Inventory").unwrap_or_default() {
            if let Some(item) = item.compound()
                && let Some(slot) = item.int("Slot").and_then(any_slot)
            {
                inventory.set(slot, read_item(item));
            }
        }
        for (name, slot) in EQUIPMENT {
            if let Some(item) = c.compound("equipment").and_then(|e| e.compound(name)) {
                inventory.set(slot, read_item(item));
            }
        }
        let mut ender = read_items(c, "EnderItems", 27);
        if ender.iter().all(|s| s.is_empty()) {
            ender = Vec::new();
        }
        inventory.select(c.int("SelectedItemSlot").unwrap_or(0).clamp(0, 8) as u8);

        let mut vitals = Vitals::default();
        let number = |name: &str, or: f32, max: f32| {
            let v = c.number(name).map_or(or, |v| v as f32);
            if v.is_nan() { or } else { v.clamp(0.0, max) }
        };
        let health = number("Health", vitals.health, 20.0);
        // Who died and never came back starts afresh.
        if health > 0.0 {
            vitals.health = health;
            vitals.food = number("foodLevel", 20.0, 20.0) as u8;
            vitals.saturation = number("foodSaturationLevel", vitals.saturation, 20.0);
            vitals.exhaustion = number("foodExhaustionLevel", 0.0, 40.0);
            vitals.timer = number("foodTickTimer", 0.0, 80.0) as u32;
            vitals.breath = number("Air", vitals.breath as f32, 300.0) as i16;
        }
        Some(Self {
            pos,
            rot: rot.map(|v| v as f32),
            mode: mode.unwrap_or(GameMode::Survival),
            inventory,
            ender,
            vitals,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::item;

    #[test]
    fn players_survive() {
        let mut inventory = Inventory::default();
        inventory.set(36, ItemStack::with_damage(item::DIAMOND_PICKAXE, 1, 77));
        inventory.set(44, ItemStack::new(item::DIRT, 64));
        inventory.set(9, ItemStack::new(item::TORCH, 3));
        inventory.set(35, ItemStack::new(item::EGG, 16));
        inventory.set(8, ItemStack::new(item::IRON_BOOTS, 1));
        inventory.set(OFFHAND, ItemStack::new(item::BREAD, 2));
        inventory.select(4);
        let mut ender = vec![ItemStack::EMPTY; 27];
        let levels = Compound::default().with("minecraft:sharpness", 3);
        let sharp = Compound::default().with("minecraft:enchantments", levels);
        ender[26] = ItemStack {
            extra: extras::number(sharp),
            ..ItemStack::with_damage(item::IRON_SWORD, 1, 9)
        };
        let mut vitals = Vitals::default();
        (vitals.health, vitals.food, vitals.saturation) = (7.5, 3, 0.5);
        (vitals.exhaustion, vitals.timer, vitals.breath) = (1.25, 11, 120);
        let p = PlayerData {
            pos: Some([1.25, -60.0, -3e6]),
            rot: [-90.0, 12.5],
            mode: GameMode::Adventure,
            inventory,
            ender,
            vitals,
        };
        let old = Compound::default()
            .with("XpLevel", 30)
            .with("Health", 1.0f32);
        let c = p.encode(u128::MAX - 5, Some(old));
        let c = Compound::from_gzip(&c.to_gzip()).unwrap();
        let back = PlayerData::decode(&c).unwrap();
        assert_eq!(back.inventory.slots(), p.inventory.slots());
        assert_eq!(back.inventory.selected(), 4);
        assert_eq!(
            (back.pos, back.rot, back.mode, back.vitals, back.ender),
            (p.pos, p.rot, p.mode, p.vitals, p.ender)
        );
        assert_eq!(c.int("XpLevel"), Some(30), "what we do not know is kept");
        assert_eq!(c.get("UUID"), Some(&Tag::Ints(vec![-1, -1, -1, -6])));
    }

    #[test]
    fn odd_files_do_no_harm() {
        assert_eq!(PlayerData::decode(&Compound::default()), None);
        let nan = vec![Tag::Double(f64::NAN), Tag::Double(0.0), Tag::Double(0.0)];
        assert_eq!(
            PlayerData::decode(&Compound::default().with("Pos", nan)),
            None
        );
        let item = |slot: i8, id: &str, count: i32| {
            Tag::from(
                Compound::default()
                    .with("Slot", slot)
                    .with("id", id)
                    .with("count", count),
            )
        };
        let c = Compound::default()
            .with("Pos", doubles([1e300, 0.0, 0.0]))
            .with("Health", f32::NAN)
            .with("foodLevel", -4)
            .with("playerGameType", 77)
            .with("SelectedItemSlot", 200)
            .with(
                "Inventory",
                vec![
                    item(0, "minecraft:not_a_thing", 1),
                    item(-107, "minecraft:dirt", 1),
                    item(1, "minecraft:dirt", 9999),
                ],
            );
        let p = PlayerData::decode(&c).unwrap();
        assert!(p.pos.unwrap()[0] <= crate::net::play::MAX_COORDINATE);
        assert_eq!((p.vitals.health, p.vitals.food), (20.0, 0));
        assert_eq!(p.mode, GameMode::Survival);
        assert_eq!(p.inventory.get(37), ItemStack::new(item::DIRT, 64));
        let filled = p.inventory.slots().iter().filter(|s| !s.is_empty());
        assert_eq!(filled.count(), 1);
    }
}
