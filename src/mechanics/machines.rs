//! Furnaces and hoppers: blocks that go on by themselves.
//!
//! Only those with something to do are in the hub's list. A chunk that comes into memory
//! adds its own ([`crate::world::World::take_working`]).

use crate::data::{BlockState, Cooking, ItemId, Prop, Value, block, game, item};
use crate::inventory::{ItemStack, Menu};
use crate::players::Hub;
use crate::world::{BlockPos, Contents, menu_of, works};

/// Ticks between two items of a hopper.
const HOPPER_TICKS: u32 = 8;
/// What a furnace forgets per tick while its fire is out.
const COOLING: u16 = 2;

/// Adds one item to the slots a hopper may fill. True if there was a place.
fn insert(menu: Menu, slots: &mut [ItemStack], one: ItemStack, from_above: bool) -> bool {
    let range = match menu {
        Menu::Furnace(_) if from_above => 0..1,
        Menu::Furnace(_) if one.item.fuel().is_some() => 1..2,
        Menu::Furnace(_) => return false,
        m => 0..m.size(),
    };
    if menu == Menu::Shulker && is_box(one.item) {
        return false;
    }
    let mut one = one;
    for s in &mut slots[range] {
        s.fill(&mut one, u8::MAX);
        if one.is_empty() {
            return true;
        }
    }
    false
}

fn is_box(i: ItemId) -> bool {
    i.block().and_then(menu_of) == Some(Menu::Shulker)
}

/// One tick of a furnace. Returns whether it changed and whether it burns.
fn burn(kind: Cooking, c: &mut Contents) -> (bool, bool) {
    let before = (c.fire, c.items.clone());
    let recipe = c.items[0].item;
    let recipe = game::cooked(kind, recipe).filter(|r| {
        let made = ItemStack::new(ItemId(r.to), 1);
        let out = c.items[2];
        out.is_empty() || out.stacks_with(made) && out.count < made.item.max_stack()
    });
    // Blast furnaces and smokers are twice as fast, and use twice the fuel.
    let speed = if kind == Cooking::Smelting { 1 } else { 2 };
    c.fire.left = c.fire.left.saturating_sub(1);
    if c.fire.left == 0
        && recipe.is_some()
        && let Some(ticks) = c.items[1].item.fuel()
    {
        c.fire.left = ticks / speed;
        c.fire.fuel = ticks / speed;
        let fuel = c.items[1].item;
        c.items[1].split(1);
        if c.items[1].is_empty() {
            c.items[1] = ItemStack::new(game::remainder(fuel), 1);
        }
    }
    match recipe {
        Some(r) if c.fire.left > 0 => {
            c.fire.total = r.ticks;
            c.fire.done += speed;
            if c.fire.done >= r.ticks {
                c.fire.done = 0;
                let sponge = c.items[0].item == item::WET_SPONGE;
                c.items[0].split(1);
                let mut made = ItemStack::new(ItemId(r.to), 1);
                c.items[2].fill(&mut made, u8::MAX);
                if sponge && c.items[1].item == item::BUCKET {
                    c.items[1] = ItemStack::new(item::WATER_BUCKET, 1);
                }
            }
        }
        _ if c.fire.left > 0 => c.fire.done = 0,
        _ => c.fire.done = c.fire.done.saturating_sub(COOLING),
    }
    (before != (c.fire, c.items.clone()), c.fire.left > 0)
}

impl Hub {
    pub fn tick_machines(&mut self) {
        for pos in self.world.take_working() {
            if !self.machines.contains(&pos) {
                self.machines.push(pos);
            }
        }
        let mut i = 0;
        while i < self.machines.len() {
            let pos = self.machines[i];
            // One in a chunk nobody has in memory comes back with it.
            let stays = self.world.in_memory(pos.chunk()) && self.work(pos);
            if stays {
                i += 1;
            } else {
                self.machines.swap_remove(i);
            }
        }
        if self.machines.is_empty() {
            self.machines = Vec::new();
        }
    }

    /// Lets one of them go on. False if it has nothing more to do.
    fn work(&mut self, pos: BlockPos) -> bool {
        // Nobody near: time stands still, as everywhere.
        if !self.near_someone(pos.chunk()) {
            return true;
        }
        let state = self.world.block(pos);
        let Some(menu) = menu_of(state.block()) else {
            return false;
        };
        if menu == Menu::Hopper {
            let turn = (pos.x ^ pos.z) as u32;
            if self.ticks.wrapping_add(turn).is_multiple_of(HOPPER_TICKS) {
                self.hop(pos, state);
            }
            return true;
        }
        let Menu::Furnace(kind) = menu else {
            return false;
        };
        let mut c = Contents::clone(&self.world.contents(pos).unwrap_or_default());
        c.items = c.slots(menu);
        let (changed, lit) = burn(kind, &mut c);
        let goes_on = works(state.block(), Some(&c)) && (changed || lit);
        if changed {
            self.world.set_contents(pos, c);
        }
        let lit = if lit { Value::True } else { Value::False };
        if !state.is(Prop::Lit, lit) {
            self.change(pos, state.with(Prop::Lit, lit));
        }
        goes_on
    }

    fn slots_at(&self, pos: BlockPos) -> Option<(Menu, Contents)> {
        if !self.world.in_memory(pos.chunk()) {
            return None;
        }
        let menu = menu_of(self.world.block(pos).block())?;
        let mut c = Contents::clone(&self.world.contents(pos).unwrap_or_default());
        c.items = c.slots(menu);
        Some((menu, c))
    }

    /// A hopper passes one item on and takes one in.
    fn hop(&mut self, pos: BlockPos, state: BlockState) {
        if state.is(Prop::Enabled, Value::False) {
            return;
        }
        let Some((_, mut own)) = self.slots_at(pos) else {
            return;
        };
        let mut changed = false;
        if let Some(facing) = state.get(Prop::Facing)
            && own.items.iter().any(|s| !s.is_empty())
        {
            let step = super::place::step_of(facing);
            let to = pos.offset(step);
            if let Some((menu, mut there)) = self.slots_at(to) {
                let moved = own.items.iter_mut().filter(|s| !s.is_empty()).any(|s| {
                    let one = s.clone().split(1);
                    let fits = insert(menu, &mut there.items, one, step[1] < 0);
                    if fits {
                        s.split(1);
                    }
                    fits
                });
                if moved {
                    changed = true;
                    self.world.set_contents(to, there);
                    self.start_working(to);
                }
            }
        }
        let above = pos.offset([0, 1, 0]);
        if let Some((menu, mut there)) = self.slots_at(above) {
            // Of a furnace only what is done, and empty buckets.
            let may = |i: usize, s: &ItemStack| {
                !s.is_empty()
                    && match menu {
                        Menu::Furnace(_) => i == 2 || i == 1 && s.item == item::BUCKET,
                        _ => true,
                    }
            };
            let from = (0..there.items.len()).find(|&i| {
                let s = there.items[i];
                may(i, &s) && insert(Menu::Hopper, &mut own.items, s.clone().split(1), true)
            });
            if let Some(i) = from {
                there.items[i].split(1);
                changed = true;
                self.world.set_contents(above, there);
                self.start_working(above);
            }
        } else {
            changed |= self.suck(pos, &mut own);
        }
        if changed {
            self.world.set_contents(pos, own);
        }
    }

    /// Items on the ground above a hopper fall into it.
    fn suck(&mut self, pos: BlockPos, own: &mut Contents) -> bool {
        for i in 0..self.items.len() {
            let p = self.items.pos[i];
            let inside = BlockPos::at([p[0], p[1] - 0.7, p[2]]) == pos
                || BlockPos::at(p) == pos.offset([0, 1, 0]);
            if !inside {
                continue;
            }
            let mut rest = self.items.stack[i];
            let before = rest.count;
            for s in &mut own.items {
                s.fill(&mut rest, u8::MAX);
            }
            if rest.count < before {
                self.set_item(i, rest);
                return true;
            }
        }
        false
    }
}

/// Whether a block can be opened at all, for clicks that would else place something.
pub fn has_window(s: BlockState) -> bool {
    let b = s.block();
    menu_of(b).is_some()
        || matches!(
            b,
            block::CRAFTING_TABLE | block::SMITHING_TABLE | block::ENDER_CHEST
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_furnace_cooks_until_something_runs_out() {
        let mut c = Contents {
            items: vec![
                ItemStack::new(item::RAW_IRON, 9),
                ItemStack::new(item::COAL, 1),
                ItemStack::EMPTY,
            ],
            ..Default::default()
        };
        assert_eq!(burn(Cooking::Smelting, &mut c), (true, true));
        assert!(c.items[1].is_empty(), "lit");
        for _ in 1..200 {
            burn(Cooking::Smelting, &mut c);
        }
        assert_eq!(c.items[2], ItemStack::new(item::IRON_INGOT, 1));
        // A piece of coal is enough for eight.
        for _ in 0..3000 {
            burn(Cooking::Smelting, &mut c);
        }
        assert_eq!(c.items[2], ItemStack::new(item::IRON_INGOT, 8));
        assert_eq!(c.items[0], ItemStack::new(item::RAW_IRON, 1));
        assert_eq!(c.fire.left, 0);
        assert_eq!(burn(Cooking::Smelting, &mut c), (false, false));

        // A blast furnace needs half the time and the same coal per piece.
        c.items[0] = ItemStack::new(item::RAW_IRON, 9);
        c.items[1] = ItemStack::new(item::LAVA_BUCKET, 1);
        c.items[2] = ItemStack::EMPTY;
        for _ in 0..100 {
            burn(Cooking::Blasting, &mut c);
        }
        assert_eq!(c.items[2].count, 1);
        assert_eq!(c.items[1].item, item::BUCKET);
        // Something else in the way of the result.
        c.items[2] = ItemStack::new(item::DIRT, 1);
        assert_eq!(burn(Cooking::Blasting, &mut c), (true, true));
        assert_eq!(c.fire.done, 0);
    }
}
