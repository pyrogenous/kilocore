//! Crafting tables, chests, furnaces, hoppers.

use super::*;
use crate::world::Contents;

const AT: BlockPos = BlockPos::new(2, FLOOR, 2);

impl Game {
    fn click(&mut self, i: usize, kind: ClickKind, slot: i16, button: i8) {
        let window = self.hub.entries[i].state.last_window as i32;
        self.hub.act(
            i,
            Action::Click(Box::new(Click {
                window,
                slot,
                button,
                kind,
                changed: Vec::new(),
                carried: Claim::default(),
            })),
        );
    }

    fn fill(&self, pos: BlockPos, items: &[(usize, ItemStack)]) {
        let mut all = vec![ItemStack::EMPTY; 27];
        items.iter().for_each(|(i, s)| all[*i] = *s);
        let new = Contents {
            items: all,
            ..Default::default()
        };
        self.hub.world.set_contents(pos, new);
    }

    fn item(&self, pos: BlockPos, slot: usize) -> ItemStack {
        let c = self.hub.world.contents(pos);
        c.and_then(|c| c.items.get(slot).copied())
            .unwrap_or_default()
    }

    /// A game with a block at [`AT`] that player 0 clicks on.
    fn opening(block: crate::data::BlockId, players: u128) -> Self {
        let mut g = Game::new(GameMode::Survival, players);
        g.hub.world.set(AT, block.state());
        g.hub.act(0, on(AT, Face::Up));
        g
    }
}

#[test]
fn a_crafting_table_makes_a_pickaxe() {
    let mut g = Game::opening(block::CRAFTING_TABLE, 1);
    let v = versions::get(777).unwrap().data.ids;
    let sent = g.sent(0);
    assert_eq!(count(&sent, v.open_screen), 1);
    let inv = &mut g.hub.entries[0].state.inventory;
    inv.set(36, ItemStack::new(item::COBBLESTONE, 3));
    inv.set(37, ItemStack::new(item::STICK, 4));
    inv.take_dirty().for_each(drop);
    // The hotbar starts after the ten slots of the table and the 27 others.
    for (from, slots) in [(37, [1, 2, 3].as_slice()), (38, &[5, 8])] {
        g.click(0, ClickKind::Pickup, from, 0);
        for slot in slots {
            g.click(0, ClickKind::Pickup, *slot, 1);
        }
        g.click(0, ClickKind::Pickup, from, 0);
    }
    g.click(0, ClickKind::QuickMove, 0, 0);
    let inv = &g.hub.entries[0].state.inventory;
    assert!(inv.shown().any(|s| s.item == item::STONE_PICKAXE));
    assert_eq!(inv.get(37), ItemStack::new(item::STICK, 2));

    // What lies in the grid comes back when the window closes, also with the block.
    g.click(0, ClickKind::Pickup, 38, 0);
    g.click(0, ClickKind::Pickup, 4, 0);
    assert!(g.hub.entries[0].state.inventory.get(37).is_empty());
    g.sent(0);
    g.hub.change(AT, BlockState::AIR);
    g.run(10);
    assert_eq!(count(&g.sent(0), v.container_close), 1);
    assert!(g.hub.entries[0].state.window.is_none());
    let inv = &g.hub.entries[0].state.inventory;
    assert!(inv.shown().any(|s| s == ItemStack::new(item::STICK, 2)));
}

#[test]
fn two_players_share_a_chest() {
    let mut g = Game::opening(block::CHEST, 2);
    let v = versions::get(777).unwrap().data.ids;
    g.hub.act(1, on(AT, Face::Up));
    assert_eq!(count(&g.sent(1), v.block_event), 2, "the lid");
    g.hub.entries[0]
        .state
        .inventory
        .set(36, ItemStack::new(item::DIRT, 5));
    g.run(1);
    g.sent(0);
    g.sent(1);
    g.click(0, ClickKind::QuickMove, 27 + 27, 0);
    assert_eq!(g.item(AT, 0), ItemStack::new(item::DIRT, 5));
    g.run(1);
    assert_eq!(count(&g.sent(1), v.container_set_slot), 1);
    g.click(1, ClickKind::QuickMove, 0, 0);
    assert!(g.item(AT, 0).is_empty());

    // Breaking it lets everything fall out.
    g.fill(AT, &[(3, ItemStack::new(item::DIRT, 5))]);
    g.hub.change(AT, BlockState::AIR);
    assert_eq!(g.hub.items.stack, [ItemStack::new(item::DIRT, 5)]);
    assert!(g.hub.world.contents(AT).is_none());
}

#[test]
fn chests_side_by_side_become_one() {
    let mut g = Game::new(GameMode::Creative, 1);
    g.look(0, 0.0, 30.0);
    g.at(0, [3.5, -60.0, -1.5]);
    let single = g.place(item::CHEST, 2, 1);
    assert!(single.is(Prop::Type, Value::Single));
    let right = g.place(item::CHEST, 3, 1);
    let left = g.block(BlockPos::new(2, FLOOR, 1));
    let types = [left, right].map(|s| s.get(Prop::Type));
    assert!(types.contains(&Some(Value::Left)) && types.contains(&Some(Value::Right)));
    // A third one stays alone.
    let third = g.place(item::CHEST, 4, 1);
    assert!(third.is(Prop::Type, Value::Single));

    g.fill(
        BlockPos::new(2, FLOOR, 1),
        &[(0, ItemStack::new(item::DIRT, 1))],
    );
    g.fill(
        BlockPos::new(3, FLOOR, 1),
        &[(0, ItemStack::new(item::STONE, 1))],
    );
    g.give(0, item::AIR, 0);
    g.hub.act(0, on(BlockPos::new(2, FLOOR, 1), Face::North));
    let both = [0, 27].map(|i| {
        let state = &g.hub.entries[0].state;
        state.window.as_ref().unwrap().slot(i).item
    });
    assert!(both == [item::DIRT, item::STONE] || both == [item::STONE, item::DIRT]);
    // Breaking one half leaves a single chest.
    g.hub.change(BlockPos::new(3, FLOOR, 1), BlockState::AIR);
    g.hub.update_around(BlockPos::new(3, FLOOR, 1));
    let left = g.block(BlockPos::new(2, FLOOR, 1));
    assert!(left.is(Prop::Type, Value::Single));
    g.run(1);
    assert!(g.hub.entries[0].state.window.is_none());
}

#[test]
fn furnaces_burn_and_hoppers_feed_them() {
    let mut g = Game::new(GameMode::Survival, 1);
    let up = |n| AT.offset([0, n, 0]);
    g.hub.world.set(AT, block::FURNACE.state());
    g.hub.world.set(up(1), block::HOPPER.state());
    g.hub.world.set(up(2), block::CHEST.state());
    g.fill(up(2), &[(7, ItemStack::new(item::RAW_IRON, 2))]);
    let fuel = Contents {
        items: vec![
            ItemStack::EMPTY,
            ItemStack::new(item::COAL, 1),
            ItemStack::EMPTY,
        ],
        ..Default::default()
    };
    g.hub.world.set_contents(AT, fuel);
    g.hub.start_working(up(1));
    g.run(30);
    assert!(g.item(up(2), 7).is_empty());
    assert!(g.block(AT).is(Prop::Lit, Value::True));
    g.run(450);
    assert_eq!(g.item(AT, 2), ItemStack::new(item::IRON_INGOT, 2));
    g.run(1400);
    assert!(g.block(AT).is(Prop::Lit, Value::False), "burnt out");
    assert_eq!(g.hub.machines, [up(1)], "only the hopper goes on");
}

#[test]
fn a_shulker_box_keeps_its_contents() {
    let mut g = Game::new(GameMode::Survival, 1);
    g.hub.world.set(AT, block::SHULKER_BOX.state());
    g.fill(AT, &[(26, ItemStack::new(item::DIAMOND, 9))]);
    g.hub.blast(AT, 2.0);
    let packed = g.hub.items.stack[0];
    assert_eq!((packed.item, g.hub.items.len()), (item::SHULKER_BOX, 1));
    let hand = g.hub.entries[0].state.inventory.hand(false);
    g.hub.entries[0].state.inventory.set(hand, packed);
    g.hub.act(0, on(ground(1, 2), Face::Up));
    let now = BlockPos::new(1, FLOOR, 2);
    assert_eq!(g.item(now, 26), ItemStack::new(item::DIAMOND, 9));
}

#[test]
fn nothing_opens_when_it_is_switched_off() {
    let mut g = Game::new(GameMode::Survival, 1);
    (g.hub.features.containers, g.hub.features.crafting) = (false, false);
    for b in [block::CHEST, block::CRAFTING_TABLE, block::ENDER_CHEST] {
        g.hub.world.set(AT, b.state());
        g.hub.act(0, on(AT, Face::Up));
        assert!(g.hub.entries[0].state.window.is_none());
    }
    // Nor is anything built.
    g.hub.features.building = false;
    assert!(g.place(item::STONE, 3, 3).is_air());
    g.hub.act(0, dig(DigStep::Start, ground(1, 1)));
    g.run(100);
    assert!(!g.block(ground(1, 1)).is_air());
}
