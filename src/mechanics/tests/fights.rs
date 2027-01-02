//! Fights, and the life of mobs.

use super::*;
use crate::config::Features;
use crate::data::{Mob, mob};
use crate::entities::mobs::{Creature, Temper, temper};

impl Game {
    fn health(&self, i: usize) -> f32 {
        self.hub.entries[i].state.vitals.health
    }

    fn id(&self, i: usize) -> i32 {
        self.hub.entries[i].handle.entity_id
    }

    fn mob(&mut self, kind: Mob, x: f64, z: f64) -> i32 {
        let id = self.hub.new_id();
        self.hub
            .mobs
            .chunks
            .insert(((x as i32) >> 4, (z as i32) >> 4), Vec::new());
        self.hub
            .add_mob(Creature::new(id, kind, [x, FLOOR as f64, z]));
        id
    }

    fn night(players: u128) -> Self {
        let mut g = Game::new(GameMode::Survival, players);
        g.hub.features = Features::VANILLA;
        g.hub.time = 18000;
        g
    }

    /// Time for the living only.
    fn live(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.hub.ticks += 1;
            (0..self.hub.entries.len()).for_each(|i| self.hub.tick_player(i));
            self.hub.tick_arrows();
            self.hub.tick_mobs();
        }
    }
}

#[test]
fn players_hit_each_other_if_they_may() {
    let mut g = Game::new(GameMode::Survival, 2);
    let v = versions::get(777).unwrap().data.ids;
    g.at(1, [2.5, -60.0, 0.5]);
    g.run(30);
    let other = g.id(1);
    g.give(0, item::IRON_SWORD, 1);
    g.sent(1);
    g.hub.act(0, Action::Attack(other));
    assert_eq!(g.health(1), 14.0);
    let sent = g.sent(1);
    for id in [v.damage_event, v.set_entity_motion, v.hurt_animation] {
        assert_eq!(count(&sent, id), 1);
    }
    assert_eq!(g.held(0).damage, 1);
    // Again at once: still weak, and the other one is safe for a moment.
    g.hub.act(0, Action::Attack(other));
    assert_eq!(g.health(1), 14.0);
    g.run(30);
    g.at(1, [9.5, -60.0, 0.5]);
    g.hub.act(0, Action::Attack(other));
    g.at(1, [2.5, -60.0, 0.5]);
    g.hub.features.pvp = false;
    g.hub.act(0, Action::Attack(other));
    assert!(g.health(1) >= 14.0);

    // A full set of iron armor, and a shield.
    g.hub.features.pvp = true;
    let inv = &mut g.hub.entries[1].state.inventory;
    for (slot, item) in [
        (5, item::IRON_HELMET),
        (6, item::IRON_CHESTPLATE),
        (7, item::IRON_LEGGINGS),
        (8, item::IRON_BOOTS),
    ] {
        inv.set(slot, ItemStack::new(item, 1));
    }
    let before = g.health(1);
    g.hub.act(0, Action::Attack(other));
    let hurt = before - g.health(1);
    assert!((2.5..3.5).contains(&hurt), "{hurt}");
    g.run(30);
    g.give(1, item::SHIELD, 1);
    g.look(1, 90.0, 0.0); // towards the other
    g.look(0, -90.0, 0.0);
    g.hub.act(1, Action::Use { off: false, seq: 1 });
    g.run(10);
    let before = g.health(1);
    g.hub.act(0, Action::Attack(other));
    assert!(g.health(1) >= before && g.held(1).damage > 0);
}

#[test]
fn bows_shoot_what_they_point_at() {
    let mut g = Game::new(GameMode::Survival, 2);
    g.at(1, [8.5, -60.0, 0.5]);
    g.look(0, -90.0, 0.0);
    g.give(0, item::BOW, 1);
    let arrows = ItemStack::new(item::ARROW, 2);
    g.hub.entries[0].state.inventory.set(20, arrows);
    g.hub.act(0, Action::Use { off: false, seq: 1 });
    g.run(25);
    g.hub.act(0, Action::Release);
    assert_eq!(g.hub.entries[0].state.inventory.get(20).count, 1);
    g.run(10);
    assert!(g.health(1) <= 14.0, "{}", g.health(1));
    assert!(g.hub.arrows.0.is_empty());

    // One that misses lies there until someone takes it.
    g.look(0, 90.0, 20.0);
    g.hub.act(0, Action::Use { off: false, seq: 1 });
    g.run(25);
    g.hub.act(0, Action::Release);
    g.run(30);
    assert!(g.hub.arrows.0[0].stuck);
    let at = g.hub.arrows.0[0].pos;
    g.at(0, at);
    g.run(2);
    assert!(g.hub.arrows.0.is_empty());
    let inv = &g.hub.entries[0].state.inventory;
    assert!(inv.shown().any(|s| s == ItemStack::new(item::ARROW, 1)));
}

#[test]
fn a_zombie_hunts_kills_and_dies() {
    let mut g = Game::night(1);
    let id = g.mob(mob::ZOMBIE, 9.5, 0.5);
    g.live(160);
    let health = g.health(0);
    assert!(health < 20.0, "it got there: {:?}", g.hub.mobs.all[0].pos);
    g.give(0, item::DIAMOND_SWORD, 1);
    for _ in 0..3 {
        g.live(20);
        let m = &g.hub.mobs.all[0];
        let [x, _, z] = m.pos;
        g.at(0, [x - 1.5, -60.0, z]);
        g.hub.act(0, Action::Attack(id));
    }
    assert!(g.hub.mobs.all[0].dying > 0, "{}", g.hub.mobs.all[0].health);
    g.live(25);
    assert!(g.hub.mobs.all.iter().all(|m| m.id != id));

    // It does not see those who are in creative mode.
    g.hub.set_mode(0, GameMode::Creative);
    g.mob(mob::ZOMBIE, 9.5, 0.5);
    g.live(20);
    assert!(g.hub.mobs.all.iter().all(|m| m.target.is_none()));
}

#[test]
fn creepers_blow_up_and_leave_a_hole() {
    let mut g = Game::night(1);
    let v = versions::get(777).unwrap().data.ids;
    g.mob(mob::CREEPER, 3.0, 0.5);
    g.sent(0);
    g.live(40);
    assert!(g.hub.mobs.all.iter().all(|m| m.kind != mob::CREEPER));
    assert_eq!(count(&g.sent(0), v.explode), 1);
    assert!(g.health(0) < 20.0);
    assert!(g.block(ground(3, 0)).is_air());

    // Without building, the land stays as it is.
    let mut g = Game::night(1);
    g.hub.features.building = false;
    g.mob(mob::CREEPER, 3.0, 0.5);
    g.live(40);
    assert!(g.health(0) < 20.0);
    assert!(!g.block(ground(3, 0)).is_air());
}

#[test]
fn skeletons_shoot_and_burn_by_day() {
    let mut g = Game::night(1);
    g.mob(mob::SKELETON, 9.5, 0.5);
    g.live(120);
    assert!(g.health(0) < 20.0);
    g.hub.time = 6000;
    g.live(600);
    assert!(g.hub.mobs.all.iter().all(|m| m.kind != mob::SKELETON));
}

#[test]
fn cows_give_milk_and_have_calves() {
    let mut g = Game::new(GameMode::Survival, 1);
    g.hub.features.animals = true;
    let cows = [g.mob(mob::COW, 2.5, 0.5), g.mob(mob::COW, 2.5, 2.5)];
    let interact = |id| Action::Interact { id, off: false };
    g.give(0, item::BUCKET, 1);
    g.hub.act(0, interact(cows[0]));
    let inv = &g.hub.entries[0].state.inventory;
    assert!(inv.shown().any(|s| s.item == item::MILK_BUCKET));
    g.give(0, item::WHEAT, 3);
    for id in cows {
        g.hub.act(0, interact(id));
        g.hub.act(0, interact(id)); // is in love already
    }
    assert_eq!(g.held(0).count, 1);
    g.live(200);
    assert_eq!(g.hub.mobs.all.len(), 3);
    assert!(g.hub.mobs.all[2].is_young());

    // Hurt ones run, and grown ones leave something.
    let m = g.hub.mobs.index_of(cows[0]).unwrap();
    g.hub.mobs.all[m].health = 1.0;
    g.run(30);
    let m = g.hub.mobs.index_of(cows[0]).unwrap();
    let [x, _, z] = g.hub.mobs.all[m].pos;
    g.at(0, [x, -60.0, z]);
    g.hub.act(0, Action::Attack(cows[0]));
    assert!(g.hub.items.stack.iter().any(|s| s.item == item::BEEF));
}

#[test]
fn mobs_appear_where_they_can_live_and_stay_with_their_chunks() {
    let mut g = Game::night(1);
    // Darkness all around; the world is flat, and a player stands at the origin.
    for _ in 0..40 {
        g.hub.load_mobs();
        g.hub.ticks += 9;
        g.live(1);
    }
    let all = &g.hub.mobs.all;
    assert!(!all.is_empty());
    for m in all {
        let info = m.kind.info();
        assert!(
            m.pos[0].hypot(m.pos[2]) > 20.0,
            "{} too close",
            m.kind.name()
        );
        assert!(info.health > 0.0 && m.pos[1] >= FLOOR as f64);
    }
    let v = versions::get(777).unwrap().data.ids;
    assert!(count(&g.sent(0), v.add_entity) > 0);

    // Everyone leaves: they wait in the save, and come back.
    let count = g.hub.mobs.all.len();
    let chunks: Vec<_> = g.hub.mobs.chunks.keys().copied().collect();
    g.hub.store_mobs(&chunks, true);
    assert!(g.hub.mobs.all.is_empty() && g.hub.mobs.chunks.is_empty());
    g.hub.load_mobs();
    assert_eq!(g.hub.mobs.all.len(), count);

    // Switched off, they are kept but not shown.
    g.hub.store_mobs(&chunks, true);
    (g.hub.features.monsters, g.hub.features.animals) = (false, false);
    g.hub.load_mobs();
    assert!(g.hub.mobs.all.is_empty());
    let kept: usize = g.hub.mobs.chunks.values().map(Vec::len).sum();
    assert_eq!(kept, count);
}

#[test]
fn tempers() {
    assert_eq!(temper(mob::ZOMBIE), Temper::Hostile);
    assert_eq!(temper(mob::WOLF), Temper::Neutral);
    assert_eq!(temper(mob::COW), Temper::Shy);
}
