//! Windows of blocks: chests, crafting tables, furnaces.
//!
//! What is in a chest is part of the world ([`crate::world::Contents`]). A window only
//! remembers what its client was last told. Every tick it is compared with what is
//! there, so it does not matter who changed it: another player, a hopper or a fire.

use super::{State, in_reach};
use crate::data::{BlockState, Cooking, Prop, Value, block};
use crate::inventory::{Click, ItemStack, Menu};
use crate::net::game;
use crate::net::nbt;
use crate::net::play::GameMode;
use crate::players::Hub;
use crate::save::nbt::Compound;
use crate::world::{BlockPos, Contents, menu_of, works};
use serde_json::json;

const LID: u8 = 1;
/// Slots of an ender chest.
pub const ENDER: usize = 27;

/// Where the items of a window are.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Source {
    /// In the window itself: crafting tables.
    Window,
    /// In one block, or in the two halves of a large chest.
    Blocks(BlockPos, Option<BlockPos>),
    /// In the player's own ender chest.
    Ender,
}

pub struct Window {
    id: u8,
    menu: Menu,
    /// The block that was clicked, and its state without the parts that may change.
    pos: BlockPos,
    source: Source,
    /// What the client knows of its slots and numbers. For [`Source::Window`] this is
    /// what is in it.
    slots: Vec<ItemStack>,
    numbers: [u16; 4],
}

#[cfg(test)]
impl Window {
    pub fn slot(&self, i: usize) -> ItemStack {
        self.slots[i]
    }
}

impl State {
    /// What a window holds only as long as it is open.
    pub fn loose(&self) -> Vec<ItemStack> {
        match &self.window {
            Some(w) if w.source == Source::Window => {
                let result = matches!(w.menu, Menu::Crafting) as usize;
                let parts = if result == 1 { 1..10 } else { 0..3 };
                let full = w.slots[parts].iter().filter(|s| !s.is_empty());
                full.copied().collect()
            }
            _ => Vec::new(),
        }
    }
}

/// The other half of a large chest, by the state of one.
fn partner(pos: BlockPos, s: BlockState) -> Option<BlockPos> {
    let facing = super::place::face_of(s.get(Prop::Facing)?);
    let right = super::place::clockwise(facing);
    Some(match s.get(Prop::Type)? {
        Value::Left => pos.offset(right.step()),
        Value::Right => pos.offset(right.opposite().step()),
        _ => return None,
    })
}

fn is_chest(s: BlockState) -> bool {
    menu_of(s.block()) == Some(Menu::Rows(3)) && s.get(Prop::Type).is_some()
}

impl Hub {
    /// Opens the window of a block. False if it has none, or it is switched off.
    pub(super) fn open(&mut self, i: usize, pos: BlockPos, clicked: BlockState) -> bool {
        let b = clicked.block();
        let (menu, source, title) = match b {
            block::CRAFTING_TABLE if self.features.crafting => {
                (Menu::Crafting, Source::Window, "container.crafting")
            }
            block::SMITHING_TABLE if self.features.crafting => {
                (Menu::Smithing, Source::Window, "container.upgrade")
            }
            _ if !self.features.containers => return false,
            block::ENDER_CHEST => (Menu::Rows(3), Source::Ender, "container.enderchest"),
            _ => {
                let Some(menu) = menu_of(b) else {
                    return false;
                };
                let source = Source::Blocks(pos, None);
                let title = match menu {
                    Menu::Rows(_) if b == block::BARREL => "container.barrel",
                    Menu::Rows(_) => "container.chest",
                    Menu::Shulker => "container.shulkerBox",
                    Menu::Hopper => "container.hopper",
                    Menu::Square if b == block::DROPPER => "container.dropper",
                    Menu::Square => "container.dispenser",
                    Menu::Furnace(Cooking::Blasting) => "container.blast_furnace",
                    Menu::Furnace(Cooking::Smoking) => "container.smoker",
                    _ => "container.furnace",
                };
                (menu, source, title)
            }
        };
        let (mut menu, mut source, mut title) = (menu, source, title);
        // A lid needs room, and large chests open only if both halves can.
        let blocked = |hub: &Self, p: BlockPos| hub.world.block(p.offset([0, 1, 0])).solid();
        if is_chest(clicked) || source == Source::Ender {
            let other = partner(pos, clicked).filter(|p| self.world.block(*p).block() == b);
            if blocked(self, pos) || other.is_some_and(|p| blocked(self, p)) {
                return true;
            }
            if let Some(other) = other {
                // The half on the right has the upper rows.
                let right = clicked.is(Prop::Type, Value::Right);
                let (a, b) = if right { (pos, other) } else { (other, pos) };
                (menu, source) = (Menu::Rows(6), Source::Blocks(a, Some(b)));
                title = "container.chestDouble";
            }
        }
        if self.entries[i].state.mode == GameMode::Spectator && source == Source::Window {
            return true;
        }
        self.close_window(i);

        let mut text = Vec::new();
        let named = match source {
            Source::Blocks(a, _) => self.world.contents(a).and_then(|c| c.other.clone()),
            _ => None,
        };
        match named.as_ref().and_then(|c| c.get("CustomName")) {
            Some(name) => text = name.to_network(),
            None => nbt::write_text(&json!({ "translate": title }), &mut text),
        }
        let id = match self.entries[i].state.last_window {
            n @ 1..100 => n + 1,
            _ => 1,
        };
        self.entries[i].state.last_window = id;
        let window = Window {
            id,
            menu,
            pos,
            source,
            slots: vec![ItemStack::EMPTY; menu.size()],
            numbers: [0; 4],
        };
        let slots = self.look_into(i, &window);
        let e = &mut self.entries[i];
        let v = e.version();
        let frame = self.enc.add(|b| game::open_window(b, v, id, menu, &text));
        e.handle.outbox.push(frame.finish());
        e.state.window = Some(Window { slots, ..window });
        self.send_window(i);
        self.show_lid(i, true);
        true
    }

    /// The items in a window as they are now.
    fn look_into(&self, i: usize, w: &Window) -> Vec<ItemStack> {
        match w.source {
            Source::Window => w.slots.clone(),
            Source::Ender => {
                let mut slots = self.entries[i].state.ender.clone();
                slots.resize(ENDER, ItemStack::EMPTY);
                slots
            }
            Source::Blocks(a, b) => {
                let half = if b.is_some() { Menu::Rows(3) } else { w.menu };
                let mut all = Vec::with_capacity(w.menu.size());
                for p in [Some(a), b].into_iter().flatten() {
                    let c = self.world.contents(p);
                    all.extend(c.map_or(Contents::default().slots(half), |c| c.slots(half)));
                }
                all
            }
        }
    }

    /// Puts what a click left in a window where it belongs.
    fn put_back(&mut self, i: usize, source: Source, slots: &[ItemStack]) {
        match source {
            Source::Window => {}
            Source::Ender => {
                let some = slots.iter().any(|s| !s.is_empty());
                self.entries[i].state.ender = if some { slots.to_vec() } else { Vec::new() };
            }
            Source::Blocks(a, b) => {
                let size = if b.is_some() { 27 } else { slots.len() };
                let halves = [Some(a), b].into_iter().flatten().zip(slots.chunks(size));
                for (p, items) in halves {
                    let old = self.world.contents(p);
                    let old = old.map_or_else(Contents::default, |c| Contents::clone(&c));
                    if old.slots_differ(items) {
                        let items = items.to_vec();
                        self.world.set_contents(p, Contents { items, ..old });
                        self.start_working(p);
                    }
                }
            }
        }
    }

    /// Everything in the open window.
    fn send_window(&mut self, i: usize) {
        let e = &self.entries[i];
        let Some(w) = &e.state.window else { return };
        let inv = &e.state.inventory;
        let slots: Vec<ItemStack> = w.slots.iter().copied().chain(inv.shown()).collect();
        let (v, id) = (e.version(), w.id);
        let carried = inv.carried();
        let frame = self
            .enc
            .add(|b| game::window_items(b, v, id, &slots, carried))
            .finish();
        e.handle.outbox.push(frame);
    }

    /// A click in the window of a block.
    pub(super) fn click_window(&mut self, i: usize, c: &Click) {
        let state = &self.entries[i].state;
        let Some(w) = state.window.as_ref().filter(|w| w.id as i32 == c.window) else {
            return; // it was closed meanwhile
        };
        if state.mode == GameMode::Spectator {
            return self.send_window(i);
        }
        let (menu, source) = (w.menu, w.source);
        let (id, mut slots) = (w.id, self.look_into(i, w));
        let before = slots.clone();
        let crafts = self.features.crafting;
        let state = &mut self.entries[i].state;
        let creative = state.mode == GameMode::Creative;
        let done = state
            .inventory
            .click(c, Some((menu, &mut slots)), creative, crafts);
        if let Some(w) = &mut state.window {
            // What others changed since the last look, the client has yet to hear of.
            let known = w.slots.iter_mut().zip(before.iter().zip(&slots));
            for (known, (was, now)) in known {
                if was != now || source == Source::Window {
                    *known = *now;
                }
            }
        }
        self.put_back(i, source, &slots);
        self.throw(i, done.thrown);
        if done.wrong {
            if let Some(w) = &mut self.entries[i].state.window {
                w.slots = slots;
            }
            self.send_window(i);
        } else if let Some((slot, s)) = done.result {
            let e = &self.entries[i];
            let v = e.version();
            let frame = self.enc.add(|b| game::set_slot(b, v, id, slot, s)).finish();
            e.handle.outbox.push(frame);
        }
    }

    /// Takes the window away on the server's side; the client has closed it, or is told
    /// to by [`Self::shut_window`].
    pub fn close_window(&mut self, i: usize) {
        if self.entries[i].state.window.is_none() {
            return;
        }
        self.show_lid(i, false);
        let state = &mut self.entries[i].state;
        let mut loose = state.loose();
        state.window = None;
        loose.iter_mut().for_each(|s| state.inventory.add(s));
        self.throw(i, loose);
    }

    /// Closes the window for the client too.
    pub fn shut_window(&mut self, i: usize) {
        let e = &self.entries[i];
        let Some(w) = &e.state.window else { return };
        let (v, id) = (e.version(), w.id);
        let frame = self.enc.add(|b| game::close_window(b, v, id)).finish();
        e.handle.outbox.push(frame);
        self.close_window(i);
    }

    /// Opens or closes the lid of a chest for everyone, if nobody else holds it open.
    fn show_lid(&mut self, i: usize, open: bool) {
        let Some(w) = &self.entries[i].state.window else {
            return;
        };
        let pos = w.pos;
        let s = self.world.block(pos);
        if self.entries[i].state.mode == GameMode::Spectator {
            return;
        }
        let parts = match w.source {
            Source::Blocks(a, b) => [Some(a), b],
            Source::Ender => [Some(pos), None],
            Source::Window => return,
        };
        let same = |w: &Window| match (w.source, parts[0]) {
            (Source::Blocks(a, _), Some(p)) => a == p,
            (Source::Ender, Some(p)) => w.pos == p,
            _ => false,
        };
        let others = self.entries.iter().enumerate().filter(|(j, e)| {
            *j != i
                && e.state.mode != GameMode::Spectator
                && e.state.window.as_ref().is_some_and(same)
        });
        let others = others.count();
        let b = s.block();
        if b == block::BARREL {
            let value = if open { Value::True } else { Value::False };
            if others == 0 {
                self.change(pos, s.with(Prop::Open, value));
            }
        } else if is_chest(s) || b == block::ENDER_CHEST || menu_of(b) == Some(Menu::Shulker) {
            let viewers = (others + open as usize).min(255) as u8;
            for p in parts.into_iter().flatten() {
                self.show_block(p, None, |enc, v| {
                    enc.add(|b| game::block_event(b, v, p, LID, viewers))
                        .finish()
                });
            }
        } else {
            return;
        }
        if others == 0 {
            let kind = match b {
                block::BARREL => "barrel",
                block::ENDER_CHEST => "ender_chest",
                _ if menu_of(b) == Some(Menu::Shulker) => "shulker_box",
                _ => "chest",
            };
            let what = if open { "open" } else { "close" };
            let pitch = 0.9 + self.rng.unit() * 0.1;
            self.play_sound(pos, &format!("minecraft:block.{kind}.{what}"), 0.5, pitch);
        }
    }

    pub(super) fn play_sound(&mut self, pos: BlockPos, name: &str, volume: f32, pitch: f32) {
        let at = [pos.x, pos.y, pos.z].map(|c| c as f64 + 0.5);
        self.show_block(pos, None, |enc, v| {
            enc.add(|b| game::sound(b, v, name, at, volume, pitch))
                .finish()
        });
    }

    /// Brings open windows up to date, and closes those whose block is gone or far.
    pub fn tick_windows(&mut self) {
        for i in 0..self.entries.len() {
            let Some(w) = &self.entries[i].state.window else {
                continue;
            };
            if w.source == Source::Window && !self.ticks.is_multiple_of(10) {
                continue;
            }
            let b = self.world.block(w.pos).block();
            let there = match w.source {
                Source::Window => matches!(b, block::CRAFTING_TABLE | block::SMITHING_TABLE),
                Source::Ender => b == block::ENDER_CHEST,
                Source::Blocks(a, other) => [Some(a), other].into_iter().flatten().all(|p| {
                    let size = menu_of(self.world.block(p).block()).map(Menu::size);
                    size == Some(if other.is_some() { 27 } else { w.menu.size() })
                }),
            };
            if !there || !in_reach(self.eye(i), w.pos, GameMode::Creative) {
                self.shut_window(i);
                self.sync(i);
                continue;
            }
            let now = self.look_into(i, w);
            let numbers = match (w.menu, w.source) {
                (Menu::Furnace(_), Source::Blocks(a, _)) => {
                    let fire = self.world.contents(a).map(|c| c.fire).unwrap_or_default();
                    [fire.left, fire.fuel, fire.done, fire.total]
                }
                _ => [0; 4],
            };
            let e = &mut self.entries[i];
            let v = e.version();
            let Some(w) = &mut e.state.window else {
                continue;
            };
            let id = w.id;
            let mut any = false;
            for (slot, (known, now)) in w.slots.iter_mut().zip(&now).enumerate() {
                if known != now {
                    *known = *now;
                    self.enc.add(|b| game::set_slot(b, v, id, slot, *now));
                    any = true;
                }
            }
            for (key, (known, now)) in w.numbers.iter_mut().zip(numbers).enumerate() {
                if *known != now {
                    *known = now;
                    self.enc
                        .add(|b| game::window_data(b, v, id, key as i16, now as i16));
                    any = true;
                }
            }
            if any {
                e.handle.outbox.push(self.enc.finish());
            }
        }
    }

    /// Has a furnace or hopper go on by itself.
    pub(super) fn start_working(&mut self, pos: BlockPos) {
        let b = self.world.block(pos).block();
        if self.features.containers
            && !self.machines.contains(&pos)
            && works(b, self.world.contents(pos).as_deref())
        {
            self.machines.push(pos);
        }
    }

    /// What a container that is taken away leaves behind.
    pub(super) fn spill(&mut self, pos: BlockPos, was: BlockState) {
        let Some(menu) = menu_of(was.block()).filter(|m| *m != Menu::Shulker) else {
            return;
        };
        if let Some(c) = self.world.contents(pos) {
            for s in c.slots(menu) {
                self.pop(pos, s);
            }
        }
    }
}

const PACKED: &str = "minecraft:container";

/// A shulker box as an item, with everything in it.
pub fn packed(box_item: ItemStack, c: &Contents) -> ItemStack {
    use crate::save::{item_tag, nbt::Tag};
    let full = c.items.iter().enumerate().filter(|(_, s)| !s.is_empty());
    let list: Vec<Tag> = full
        .map(|(i, s)| {
            let slot = Compound::default().with("slot", i as i32);
            slot.with("item", item_tag(*s)).into()
        })
        .collect();
    if list.is_empty() {
        return box_item;
    }
    let components = Compound::default().with(PACKED, list);
    ItemStack {
        extra: crate::extras::number(components),
        ..box_item
    }
}

/// What is in a shulker box that is placed.
pub fn unpacked(s: ItemStack) -> Option<Contents> {
    let extra = crate::extras::get(s.extra)?;
    let mut items = vec![ItemStack::EMPTY; Menu::Shulker.size()];
    for entry in extra.list(PACKED)? {
        let entry = entry.compound()?;
        let slot = entry.int("slot").and_then(|s| usize::try_from(s).ok())?;
        *items.get_mut(slot)? = crate::save::read_item(entry.compound("item")?);
    }
    Some(Contents {
        items,
        ..Default::default()
    })
}
