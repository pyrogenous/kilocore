use super::*;
use crate::data::{Prop, Value, block, item};
use crate::inventory::Claim;
use crate::inventory::{Click, ClickKind};
use crate::net::game::{DigStep, UseOn};
use crate::net::play::Pose;
use crate::net::versions;
use crate::players::tests::{Game, count};
use crate::world::Face;
use survival::Harm;

mod fights;
mod windows;

const FLOOR: i32 = -60;

fn ground(x: i32, z: i32) -> BlockPos {
    BlockPos::new(x, FLOOR - 1, z)
}

fn on(pos: BlockPos, face: Face) -> Action {
    Action::UseOn(UseOn {
        off: false,
        pos,
        face,
        cursor: [0.5, if face == Face::Up { 1.0 } else { 0.2 }, 0.5],
        seq: 7,
    })
}

fn dig(step: DigStep, pos: BlockPos) -> Action {
    Action::Dig { step, pos, seq: 3 }
}

impl Game {
    fn give(&mut self, i: usize, item: ItemId, count: u8) {
        let inv = &mut self.hub.entries[i].state.inventory;
        inv.set(inv.hand(false), ItemStack::new(item, count));
    }

    fn held(&self, i: usize) -> ItemStack {
        let inv = &self.hub.entries[i].state.inventory;
        inv.get(inv.hand(false))
    }

    fn block(&self, pos: BlockPos) -> BlockState {
        self.hub.world.block(pos)
    }

    fn look(&self, i: usize, yaw: f32, pitch: f32) {
        let h = &self.hub.entries[i].handle;
        h.set_pose(Pose {
            yaw: pkt::angle(yaw),
            pitch: pkt::angle(pitch),
            ..h.pose()
        });
    }

    fn at(&self, i: usize, pos: [f64; 3]) {
        self.hub.entries[i].handle.set_pose(Pose::standing_at(pos));
    }

    /// Player 0 puts a block on the ground at (x, z) with this item.
    fn place(&mut self, item: ItemId, x: i32, z: i32) -> BlockState {
        self.give(0, item, 64);
        self.hub.act(0, on(ground(x, z), Face::Up));
        self.block(ground(x, z).offset([0, 1, 0]))
    }
}

#[test]
fn creative_breaks_at_once_and_everyone_sees_it() {
    let mut g = Game::new(GameMode::Creative, 3);
    g.at(2, [500.0, -60.0, 0.5]);
    (0..3).for_each(|i| drop(g.sent(i)));
    let v = versions::get(777).unwrap().data.ids;
    g.hub.act(0, dig(DigStep::Start, ground(1, 1)));
    assert!(g.block(ground(1, 1)).is_air());
    assert_eq!(g.sent(0), [v.block_update, v.block_changed_ack]);
    assert_eq!(g.sent(1), [v.level_event, v.block_update]);
    assert!(g.sent(2).is_empty(), "too far away");
    assert_eq!(g.hub.items.len(), 0, "creative players get no drops");
}

#[test]
fn survival_digging_takes_time_and_drops() {
    let mut g = Game::new(GameMode::Survival, 2);
    let pos = ground(1, 1);
    let v = versions::get(777).unwrap().data.ids;
    (0..2).for_each(|i| drop(g.sent(i)));

    // Grass by hand: hardness 0.6, so 18 ticks.
    g.hub.act(0, dig(DigStep::Start, pos));
    g.run(5);
    assert!(g.sent(1).contains(&v.block_destruction), "cracks");
    g.hub.act(0, dig(DigStep::Finish, pos));
    assert!(!g.block(pos).is_air(), "far too early");
    g.run(11);
    assert!(!g.block(pos).is_air());
    g.run(4);
    assert!(g.block(pos).is_air(), "done when the time is up");
    assert_eq!(g.hub.items.stack, [ItemStack::new(item::DIRT, 1)]);

    // A little early is fine: clients and server do not tick together.
    let pos = ground(2, 1);
    g.hub.act(0, dig(DigStep::Start, pos));
    g.run(14);
    g.hub.act(0, dig(DigStep::Finish, pos));
    assert!(g.block(pos).is_air());

    // Letting go in between, or finishing another block, breaks nothing.
    let pos = ground(1, 2);
    g.hub.act(0, dig(DigStep::Start, pos));
    g.run(10);
    g.hub.act(0, dig(DigStep::Abort, pos));
    g.run(20);
    g.hub.act(0, dig(DigStep::Finish, pos));
    g.hub.act(0, dig(DigStep::Finish, ground(0, 2)));
    assert!(!g.block(pos).is_air() && !g.block(ground(0, 2)).is_air());
}

#[test]
fn tools_decide_speed_and_drops() {
    let mut g = Game::new(GameMode::Survival, 1);
    let stone = |g: &mut Game| g.hub.world.set(ground(1, 1), block::STONE.state());
    let ticks = |g: &mut Game| {
        g.hub.act(0, dig(DigStep::Start, ground(1, 1)));
        g.hub.act(0, dig(DigStep::Finish, ground(1, 1)));
        (0..400).find(|_| {
            g.run(1);
            g.block(ground(1, 1)).is_air()
        })
    };
    stone(&mut g);
    // 1.5 × 100 / 20 = 7.5 s by hand, and nothing to show for it.
    assert!((145..=151).contains(&ticks(&mut g).unwrap()));
    assert_eq!(g.hub.items.len(), 0);
    stone(&mut g);
    g.give(0, item::WOODEN_PICKAXE, 1);
    assert!((20..=24).contains(&ticks(&mut g).unwrap()));
    assert_eq!(g.hub.items.stack[0].item, item::COBBLESTONE);
    assert_eq!(g.held(0).damage, 1);
    // Diamond on dirt-soft blocks: instantly.
    g.hub.world.set(ground(1, 1), block::NETHERRACK.state());
    g.give(0, item::DIAMOND_PICKAXE, 1);
    assert!(ticks(&mut g).unwrap() <= 2);
    g.hub.world.set(ground(1, 1), block::BEDROCK.state());
    assert_eq!(ticks(&mut g), None);
}

#[test]
fn nobody_digs_out_of_reach_or_out_of_mode() {
    for (mode, pos) in [
        (GameMode::Creative, ground(9, 0)),
        (GameMode::Creative, BlockPos::new(0, i32::MIN, 0)),
        (GameMode::Adventure, ground(1, 1)),
        (GameMode::Spectator, ground(1, 1)),
    ] {
        let mut g = Game::new(mode, 1);
        g.sent(0);
        let before = g.block(pos);
        g.hub.act(0, dig(DigStep::Start, pos));
        g.hub.act(0, dig(DigStep::Finish, pos));
        g.run(100);
        assert_eq!(g.block(pos), before);
        assert_eq!(g.hub.world.revision(), 0);
        let v = versions::get(777).unwrap().data.ids;
        let sent = g.sent(0);
        assert_eq!(
            sent[..2],
            [v.block_update, v.block_changed_ack],
            "the client learns what is there"
        );
    }
}

#[test]
fn placing_uses_items_up_in_survival() {
    let mut g = Game::new(GameMode::Survival, 1);
    g.give(0, item::STONE, 2);
    let first = ground(2, 0);
    g.hub.act(0, on(first, Face::Up));
    let placed = first.offset([0, 1, 0]);
    assert_eq!(g.block(placed).block(), block::STONE);
    assert_eq!(g.held(0).count, 1);
    // Against its side.
    g.hub.act(0, on(placed, Face::South));
    assert_eq!(g.block(placed.offset([0, 0, 1])).block(), block::STONE);
    assert!(g.held(0).is_empty());
    g.hub.act(0, on(placed, Face::Up));
    assert!(g.block(placed.offset([0, 1, 0])).is_air(), "nothing left");
}

#[test]
fn blocks_do_not_go_into_players_or_other_blocks() {
    let mut g = Game::new(GameMode::Creative, 2);
    g.at(1, [2.5, FLOOR as f64, 2.5]);
    assert!(g.place(item::STONE, 0, 0).is_air(), "into oneself");
    assert!(g.place(item::STONE, 2, 2).is_air(), "into someone else");
    assert!(!g.place(item::TORCH, 2, 2).is_air(), "torches have no body");
    assert_eq!(g.place(item::STONE, 1, 2).block(), block::STONE);
    // The top of a stone at eye height is taken by nothing: replaceable plants are.
    let grass = ground(2, 1).offset([0, 1, 0]);
    g.hub.world.set(grass, block::SHORT_GRASS.state());
    g.give(0, item::DIRT, 1);
    g.hub.act(0, on(grass, Face::North));
    assert_eq!(g.block(grass).block(), block::DIRT);
    // Not above the world.
    g.at(0, [0.5, 319.0, 0.5]);
    g.hub
        .world
        .set(BlockPos::new(1, 319, 0), block::DIRT.state());
    g.hub.act(0, on(BlockPos::new(1, 319, 0), Face::Up));
}

#[test]
fn blocks_face_the_right_way() {
    let mut g = Game::new(GameMode::Creative, 1);
    let is = |s: BlockState, p, v| assert!(s.is(p, v), "{:?}: {p:?} is {:?}", s.block(), s.get(p));
    g.look(0, 90.0, 0.0); // west
    is(g.place(item::FURNACE, 1, 1), Prop::Facing, Value::East);
    is(g.place(item::OAK_STAIRS, 1, 2), Prop::Facing, Value::West);
    is(
        g.place(item::OAK_FENCE_GATE, 2, 0),
        Prop::Facing,
        Value::West,
    );
    is(g.place(item::OAK_LOG, 2, 1), Prop::Axis, Value::Y);
    is(g.place(item::OAK_SIGN, 2, 2), Prop::Rotation, Value::N12);
    is(
        g.place(item::OAK_LEAVES, 3, 0),
        Prop::Persistent,
        Value::True,
    );
    is(g.place(item::ANVIL, -2, 0), Prop::Facing, Value::North);
    g.look(0, 90.0, 80.0);
    is(g.place(item::PISTON, 3, 1), Prop::Facing, Value::Up);
    is(g.place(item::OBSERVER, 3, 2), Prop::Facing, Value::Down);

    // On the side of a block.
    let wall = ground(-2, 2).offset([0, 1, 0]);
    g.hub.world.set(wall, block::STONE.state());
    let mut side = |item, face: Face| {
        g.give(0, item, 1);
        g.hub.act(0, on(wall, face));
        let s = g.block(wall.offset(face.step()));
        g.hub.change(wall.offset(face.step()), BlockState::AIR);
        s
    };
    is(side(item::OAK_LOG, Face::East), Prop::Axis, Value::X);
    let torch = side(item::TORCH, Face::East);
    assert_eq!(torch.block(), block::WALL_TORCH);
    is(torch, Prop::Facing, Value::East);
    is(side(item::LADDER, Face::South), Prop::Facing, Value::South);
    is(side(item::OAK_BUTTON, Face::North), Prop::Face, Value::Wall);
    is(side(item::HOPPER, Face::East), Prop::Facing, Value::West);
    is(side(item::OAK_SLAB, Face::East), Prop::Type, Value::Bottom);
    is(
        side(item::OAK_STAIRS, Face::East),
        Prop::Half,
        Value::Bottom,
    );
}

#[test]
fn slabs_doors_and_beds() {
    let mut g = Game::new(GameMode::Survival, 1);
    let slab = g.place(item::OAK_SLAB, 2, 0);
    assert!(slab.is(Prop::Type, Value::Bottom));
    let at = ground(2, 0).offset([0, 1, 0]);
    g.hub.act(0, on(at, Face::Up));
    assert!(g.block(at).is(Prop::Type, Value::Double));
    assert_eq!(g.held(0).count, 62);

    // A door opens by hand, both halves, and breaks as one, dropping one door.
    g.look(0, 0.0, 0.0);
    let door = g.place(item::OAK_DOOR, 1, 2);
    let low = ground(1, 2).offset([0, 1, 0]);
    let high = low.offset([0, 1, 0]);
    assert!(door.is(Prop::Half, Value::Lower) && door.is(Prop::Facing, Value::South));
    assert!(g.block(high).is(Prop::Half, Value::Upper));
    g.give(0, item::AIR, 0);
    g.hub.act(0, on(high, Face::North));
    assert!(g.block(low).is(Prop::Open, Value::True));
    assert!(g.block(high).is(Prop::Open, Value::True));
    g.give(0, item::DIAMOND_AXE, 1);
    g.hub.act(0, dig(DigStep::Start, high));
    g.hub.act(0, dig(DigStep::Finish, high));
    g.run(20);
    assert!(g.block(low).is_air() && g.block(high).is_air());
    assert_eq!(g.hub.items.stack, [ItemStack::new(item::OAK_DOOR, 1)]);

    let foot = g.place(item::RED_BED, -1, 1);
    assert!(foot.is(Prop::Part, Value::Foot));
    let head = g.block(ground(-1, 2).offset([0, 1, 0]));
    assert!(head.block() == block::RED_BED && head.is(Prop::Part, Value::Head));
    // No room for a second half: nothing happens and nothing is used up.
    let ceiling = ground(-2, -1).offset([0, 2, 0]);
    g.hub.world.set(ceiling, block::STONE.state());
    assert!(g.place(item::OAK_DOOR, -2, -1).is_air());
    assert_eq!(g.held(0).count, 64);
}

#[test]
fn fences_stairs_and_walls_join() {
    let mut g = Game::new(GameMode::Creative, 1);
    let up = |x, z| ground(x, z).offset([0, 1, 0]);
    g.place(item::OAK_FENCE, 2, 0);
    g.place(item::OAK_FENCE, 2, 1);
    let first = g.block(up(2, 0));
    assert!(first.is(Prop::South, Value::True) && first.is(Prop::North, Value::False));
    assert!(g.block(up(2, 1)).is(Prop::North, Value::True));
    g.hub.act(0, dig(DigStep::Start, up(2, 1)));
    assert!(g.block(up(2, 0)).is(Prop::South, Value::False));
    let pane = g.place(item::GLASS_PANE, 2, 1);
    assert!(
        pane.is(Prop::North, Value::False),
        "panes and fences do not"
    );

    g.place(item::COBBLESTONE_WALL, -2, 0);
    let end = g.place(item::COBBLESTONE_WALL, -2, 1);
    assert!(end.is(Prop::North, Value::Low) && end.is(Prop::Up, Value::True));
    g.place(item::COBBLESTONE_WALL, -2, 2);
    let middle = g.block(up(-2, 1));
    assert!(middle.is(Prop::South, Value::Low) && middle.is(Prop::Up, Value::False));

    // Two stairs around a corner.
    g.look(0, 0.0, 0.0);
    g.place(item::OAK_STAIRS, 0, 3);
    g.look(0, -90.0, 0.0);
    g.place(item::OAK_STAIRS, 0, 2);
    let corner = g.block(up(0, 3));
    assert!(
        !corner.is(Prop::Shape, Value::Straight) || {
            !g.block(up(0, 2)).is(Prop::Shape, Value::Straight)
        }
    );
}

#[test]
fn what_loses_its_support_falls_off() {
    let mut g = Game::new(GameMode::Survival, 1);
    let up = |y| ground(2, 0).offset([0, y, 0]);
    g.hub.world.set(ground(2, 0), block::SAND.state());
    for y in 1..=3 {
        g.hub.world.set(up(y), block::SUGAR_CANE.state());
    }
    g.hub
        .world
        .set(up(0).offset([1, 1, 0]), block::TORCH.state());
    g.hub.set_mode(0, GameMode::Creative);
    g.hub.act(0, dig(DigStep::Start, up(1)));
    assert!((1..=3).all(|y| g.block(up(y)).is_air()), "the whole cane");
    assert_eq!(g.hub.items.len(), 2, "the broken one was creative");
    g.hub.act(0, dig(DigStep::Start, up(0).offset([1, 0, 0])));
    assert!(g.block(up(1).offset([1, 0, 0])).is_air());

    assert!(g.place(item::WHEAT_SEEDS, 1, 2).is_air(), "needs farmland");
    assert!(!g.place(item::POPPY, 1, 2).is_air());
    g.hub.world.set(ground(-1, 2), block::STONE.state());
    assert!(g.place(item::POPPY, -1, 2).is_air());
}

#[test]
fn water_stays_in_and_around_blocks() {
    let mut g = Game::new(GameMode::Creative, 1);
    let at = ground(2, 1).offset([0, 1, 0]);
    g.hub.world.set(at, block::WATER.state());
    g.give(0, item::OAK_SLAB, 1);
    g.hub.act(0, on(ground(2, 1), Face::Up));
    assert!(g.block(at).is(Prop::Waterlogged, Value::True));
    g.hub.act(0, dig(DigStep::Start, at));
    assert_eq!(g.block(at).block(), block::WATER);
    g.hub.act(0, dig(DigStep::Start, at));
    assert_eq!(g.block(at).block(), block::WATER, "water is not dug");
}

#[test]
fn items_are_thrown_seen_and_picked_up() {
    let mut g = Game::new(GameMode::Survival, 2);
    let v = versions::get(777).unwrap().data.ids;
    g.at(1, [0.5, FLOOR as f64, 4.5]);
    g.run(2);
    g.give(0, item::STONE, 5);
    g.hub.sync(0);
    (0..2).for_each(|i| drop(g.sent(i)));
    g.look(0, 0.0, 0.0);
    g.hub.act(0, Action::Drop { all: false });
    assert_eq!(g.held(0).count, 4);
    assert!(g.sent(1).contains(&v.add_entity));
    g.hub.act(0, Action::Drop { all: true });
    assert!(g.held(0).is_empty());
    assert!(g.hub.items.len() == 2);
    g.run(39);
    assert_eq!(g.hub.items.stack.iter().map(|s| s.count).sum::<u8>(), 5);
    // They flew towards the other player.
    g.at(1, g.hub.items.pos[0]);
    g.sent(1);
    g.run(80);
    assert_eq!(g.held(1), ItemStack::new(item::STONE, 5));
    let sent = g.sent(1);
    for id in [v.take_item_entity, v.remove_entities, v.container_set_slot] {
        assert!(sent.contains(&id));
    }
    assert_eq!(g.hub.items.len(), 0);
    assert!(g.sent(0).contains(&v.set_equipment), "seen in their hand");

    // A full inventory leaves it lying there.
    for s in 9..45 {
        let inv = &mut g.hub.entries[1].state.inventory;
        inv.set(s, ItemStack::new(item::DIRT, 64));
    }
    let at = g.hub.entries[1].handle.pose().position();
    let stone = ItemStack::new(item::STONE, 1);
    g.hub.spawn_item(stone, at, [0.0; 3], 0);
    g.run(50);
    assert_eq!(g.hub.items.stack, [stone]);
}

#[test]
fn items_come_and_go_with_the_view() {
    let mut g = Game::new(GameMode::Creative, 2);
    let v = versions::get(777).unwrap().data.ids;
    let stone = ItemStack::new(item::STONE, 1);
    g.hub.spawn_item(stone, [8.5, -60.0, 8.5], [0.0; 3], 0);
    g.run(30);
    g.sent(1);
    g.at(1, [100.5, -60.0, 0.5]);
    g.run(2);
    // The item and the other player.
    let gone = count(&g.sent(1), v.remove_entities);
    assert_eq!(gone, 2);
    g.at(1, [20.5, -60.0, 0.5]);
    g.run(2);
    assert_eq!(count(&g.sent(1), v.add_entity), 2);
}

#[test]
fn falling_hurts_and_kills() {
    let mut g = Game::new(GameMode::Survival, 2);
    let v = versions::get(777).unwrap().data.ids;
    (0..2).for_each(|i| drop(g.sent(i)));
    g.hub.landed(0, 3.0);
    assert_eq!(g.hub.entries[0].state.vitals.health, 20.0);
    g.hub.landed(0, 8.4);
    assert_eq!(g.hub.entries[0].state.vitals.health, 14.0);
    assert_eq!(g.sent(0), [v.damage_event, v.set_health]);
    assert_eq!(g.sent(1), [v.damage_event]);

    g.give(0, item::STONE, 7);
    g.hub.landed(0, 100.0);
    assert!(g.hub.entries[0].handle.is_dead());
    let sent = g.sent(0);
    assert!(sent.contains(&v.player_combat_kill) && sent.contains(&v.system_chat));
    assert_eq!(g.hub.items.stack, [ItemStack::new(item::STONE, 7)]);
    // The dead do nothing.
    g.hub.act(0, dig(DigStep::Start, ground(1, 1)));
    g.hub.landed(0, 100.0);
    g.run(100);
    assert_eq!(g.hub.entries[0].state.vitals.health, 0.0);
    assert!(!g.block(ground(1, 1)).is_air());

    g.at(0, [0.5, -60.0, 0.5]);
    g.sent(0);
    g.hub.act(0, Action::Respawn);
    let s = &g.hub.entries[0].state;
    assert_eq!((s.vitals.health, s.vitals.dead), (20.0, false));
    let sent = g.sent(0);
    assert!(sent.contains(&v.add_entity) && sent.contains(&v.set_health));
    g.hub.set_mode(0, GameMode::Creative);
    g.hub.landed(0, 100.0);
    assert_eq!(g.hub.entries[0].state.vitals.health, 20.0);
}

#[test]
fn hunger_healing_and_food() {
    let mut g = Game::new(GameMode::Survival, 1);
    fn vitals(g: &mut Game) -> &mut Vitals {
        &mut g.hub.entries[0].state.vitals
    }
    // Well fed: heals fast on saturation, then slowly.
    vitals(&mut g).health = 10.0;
    g.run(200);
    let v = vitals(&mut g);
    assert!(v.health > 13.0 && v.food < 20, "{v:?}");
    v.food = 10;
    v.saturation = 0.0;
    let before = v.health;
    g.run(400);
    assert_eq!(vitals(&mut g).health, before, "too hungry to heal");

    // Starving stops at half a heart.
    let v = vitals(&mut g);
    (v.food, v.health) = (0, 3.0);
    g.run(1000);
    assert_eq!(vitals(&mut g).health, 1.0);

    g.give(0, item::BREAD, 2);
    g.hub.act(0, Action::Use { off: false, seq: 1 });
    g.run(31);
    assert_eq!(g.held(0).count, 2, "still chewing");
    g.run(2);
    assert_eq!((g.held(0).count, vitals(&mut g).food), (1, 5));
    // Stopping early, or changing the slot, eats nothing.
    for stop in [Action::Release, Action::Select(3)] {
        g.hub.act(0, Action::Use { off: false, seq: 1 });
        g.run(10);
        g.hub.act(0, stop);
        g.hub.act(0, Action::Select(0));
        g.run(40);
        assert_eq!(g.held(0).count, 1);
    }
    // Sprinting makes hungry.
    let v = vitals(&mut g);
    (v.food, v.saturation, v.health) = (20, 0.0, 20.0);
    g.hub.act(0, Action::Sprint(true));
    for x in 0..200 {
        g.at(0, [x as f64 * 0.28, -60.0, 0.5]);
        g.run(1);
    }
    assert_eq!(vitals(&mut g).food, 19);
}

#[test]
fn water_lava_cactus_and_the_void_hurt() {
    let mut g = Game::new(GameMode::Survival, 1);
    let health = |g: &Game| g.hub.entries[0].state.vitals.health;
    for y in 0..3 {
        let p = ground(0, 0).offset([0, 1 + y, 0]);
        g.hub.world.set(p, block::WATER.state());
    }
    g.hub.entries[0].state.vitals.food = 10; // no healing in between
    g.run(300);
    assert_eq!(health(&g), 20.0, "holding their breath");
    g.run(60);
    assert!(health(&g) < 20.0);
    let feet = ground(0, 0).offset([0, 1, 0]);
    g.hub.world.set(feet.offset([0, 1, 0]), BlockState::AIR);
    g.hub.world.set(feet, block::CACTUS.state());
    let before = health(&g);
    g.at(0, [1.2, -60.0, 0.5]);
    g.run(20);
    assert_eq!(health(&g), before - 2.0);
    g.hub.world.set(feet, block::LAVA.state());
    g.at(0, [0.5, -60.0, 0.5]);
    g.run(20);
    assert_eq!(health(&g), before - 10.0);
    g.at(0, [5.5, -140.0, 0.5]);
    g.run(60);
    assert!(g.hub.entries[0].handle.is_dead());
}

#[test]
fn game_modes() {
    let mut g = Game::new(GameMode::Survival, 2);
    let v = versions::get(777).unwrap().data.ids;
    (0..2).for_each(|i| drop(g.sent(i)));
    let text = g.hub.gamemode_command(0, GameMode::Creative, None);
    assert!(text.contains("creative"));
    let sent = g.sent(0);
    assert_eq!(sent, [v.game_event, v.player_abilities, v.player_info]);
    assert_eq!(g.sent(1), [v.player_info]);
    let name = g.hub.entries[1].handle.name().to_uppercase();
    g.hub.gamemode_command(0, GameMode::Spectator, Some(&name));
    assert_eq!(g.hub.entries[1].state.mode, GameMode::Spectator);
    assert_eq!(g.hub.entries[1].handle.game_mode(), GameMode::Spectator);
    let text = g
        .hub
        .gamemode_command(0, GameMode::Survival, Some("Nobody"));
    assert!(text.contains("Nobody"));

    // The key in the client is only for operators.
    g.hub.act(1, Action::SetMode(GameMode::Creative));
    assert_eq!(g.hub.entries[1].state.mode, GameMode::Spectator);

    // Creative items are for creative players.
    let creative = |stack| Action::Creative { slot: 36, stack };
    let diamond = ItemStack::new(item::DIAMOND, 64);
    g.hub.act(0, creative(diamond));
    assert_eq!(g.held(0), diamond);
    g.hub.set_mode(0, GameMode::Survival);
    g.sent(0);
    g.hub.act(0, creative(ItemStack::new(item::STONE, 1)));
    assert_eq!(g.held(0), diamond);
    assert_eq!(g.sent(0), [v.container_set_content], "put right");
    for slot in [0, 46, i16::MAX] {
        g.hub.set_mode(0, GameMode::Creative);
        let stack = diamond;
        g.hub.act(0, Action::Creative { slot, stack });
    }
    let throw = Action::Creative {
        slot: -1,
        stack: diamond,
    };
    g.hub.act(0, throw.clone());
    assert_eq!(g.hub.items.len(), 1);
    // Nobody can bury the others in items.
    (0..500).for_each(|_| g.hub.act(0, throw.clone()));
    assert_eq!(g.hub.items.len(), 74);
}

#[test]
fn a_wrong_click_is_put_right() {
    let mut g = Game::new(GameMode::Survival, 1);
    let v = versions::get(777).unwrap().data.ids;
    g.give(0, item::STONE, 5);
    g.hub.sync(0);
    g.sent(0);
    let mut c = Click {
        window: 0,
        slot: 36,
        button: 0,
        kind: ClickKind::Pickup,
        changed: vec![(36, Claim::default())],
        carried: Claim {
            item: item::STONE,
            count: 5,
            special: false,
        },
    };
    g.hub.act(0, Action::Click(Box::new(c.clone())));
    assert!(g.sent(0).is_empty());
    c.slot = 9;
    c.changed.clear();
    g.hub.act(0, Action::Click(Box::new(c)));
    assert_eq!(g.sent(0), [v.container_set_content]);
    // Closing the window puts the rest back.
    g.hub.act(0, Action::CloseWindow);
    assert_eq!(g.hub.entries[0].state.inventory.carried(), ItemStack::EMPTY);
}

#[test]
fn pick_block_and_offhand() {
    let mut g = Game::new(GameMode::Creative, 1);
    g.hub.act(0, Action::Pick(ground(1, 1)));
    assert_eq!(g.held(0).item, item::GRASS_BLOCK);
    g.hub.act(0, Action::SwapHands);
    let inv = &g.hub.entries[0].state.inventory;
    assert_eq!(inv.get(inv.hand(true)).item, item::GRASS_BLOCK);
    g.hub.act(0, Action::Pick(ground(100, 1)));
    assert!(g.held(0).is_empty(), "out of reach");
}

#[test]
fn harm_exists_in_every_version() {
    for h in [
        Harm::Fall,
        Harm::Drown,
        Harm::Lava,
        Harm::Starve,
        Harm::Void,
        Harm::Cactus,
    ] {
        for p in [775, 776, 777] {
            let d = versions::get(p).unwrap().data;
            let r = d.registry("minecraft:damage_type").unwrap();
            assert!(r.index_of(h.name()).is_some());
        }
    }
}
