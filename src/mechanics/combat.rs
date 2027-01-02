//! Hitting, shooting and blocking: players against each other and against mobs.

use super::survival::Harm;
use super::{block_at, direction};
use crate::data::{Mob, item, mob};
use crate::entities::arrows::{Arrow, enters};
use crate::entities::{PLAYER, path};
use crate::extras;
use crate::inventory::ItemStack;
use crate::net::game::{self, Field};
use crate::net::play::{self as pkt, GameMode};
use crate::players::Hub;
use crate::world::BlockPos;

/// How far one can hit, with a block of tolerance for delay.
const REACH: f64 = 3.0 + 1.0;
const CREATIVE_REACH: f64 = 5.0 + 1.0;
/// What a hit pushes, and a hit out of a run on top.
const PUSH: f32 = 0.4;
const RUN_PUSH: f32 = 0.5;
/// Ticks until a raised shield helps.
const RAISE: u32 = 5;
/// In a player's array of equipment.
const ARMOR: std::ops::Range<usize> = 5..9;
/// Blocks per tick of an arrow from a fully drawn bow.
const ARROW_SPEED: f32 = 3.0;

/// Who did it: the entity, and the name for the chat.
#[derive(Debug, Clone, PartialEq)]
pub struct By {
    pub id: i32,
    pub name: String,
}

/// An item that is held up: a shield or a drawn bow.
#[derive(Debug, Clone, Copy)]
pub struct Raised {
    slot: usize,
    stack: ItemStack,
    since: u32,
}

/// What armor leaves of some damage.
pub fn through_armor(damage: f32, armor: f32, toughness: f32, protection: i32) -> f32 {
    let weak = armor - damage / (2.0 + toughness / 4.0);
    let part = weak.clamp(armor * 0.2, 20.0) / 25.0;
    damage * (1.0 - part) * (1.0 - protection.clamp(0, 20) as f32 / 25.0)
}

/// The name of a mob in English: `cave_spider` is a "Cave Spider".
pub fn mob_name(m: Mob) -> String {
    let words = m.name().split('_').map(|w| {
        let (first, rest) = w.split_at(1);
        first.to_uppercase() + rest
    });
    words.collect::<Vec<_>>().join(" ")
}

/// How far a point is from a box that stands at `feet`.
fn distance(from: [f64; 3], feet: [f64; 3], half: f64, height: f64) -> f64 {
    let near = [
        from[0].clamp(feet[0] - half, feet[0] + half),
        from[1].clamp(feet[1], feet[1] + height),
        from[2].clamp(feet[2] - half, feet[2] + half),
    ];
    (0..3)
        .map(|i| (from[i] - near[i]).powi(2))
        .sum::<f64>()
        .sqrt()
}

enum Target {
    Player(usize),
    Mob(usize),
}

impl Hub {
    /// How ready a player is to hit again, from 0 to 1.
    fn charge(&self, i: usize, speed: f32) -> f32 {
        let since = self.ticks.wrapping_sub(self.entries[i].state.swung) as f32;
        ((since + 0.5) * (4.0 + speed) / 20.0).clamp(0.0, 1.0)
    }

    pub(super) fn attack(&mut self, i: usize, id: i32) {
        let state = &self.entries[i].state;
        let mode = state.mode;
        if mode == GameMode::Spectator || id == self.entries[i].handle.entity_id {
            return;
        }
        let eye = self.eye(i);
        let player = self.entries.iter().position(|e| e.handle.entity_id == id);
        let (target, feet, half, height) = if let Some(p) = player {
            let e = &self.entries[p];
            if !self.features.pvp || e.state.vitals.dead || !e.state.mode.is_mortal() {
                return;
            }
            let feet = e.handle.pose().position();
            (Target::Player(p), feet, PLAYER.half, PLAYER.height)
        } else if let Some(m) = self.mobs.index_of(id) {
            let m0 = &self.mobs.all[m];
            let size = m0.size();
            (Target::Mob(m), m0.pos, size.half, size.height)
        } else {
            return;
        };
        let reach = if mode == GameMode::Creative {
            CREATIVE_REACH
        } else {
            REACH
        };
        if distance(eye, feet, half, height) > reach {
            return;
        }

        let hand = state.inventory.hand(false);
        let tool = state.inventory.get(hand);
        let gear = tool.item.gear();
        let charge = self.charge(i, gear.speed);
        let mut damage = (1.0 + gear.damage) * (0.2 + charge * charge * 0.8);
        let sharp = extras::level(tool.extra, "sharpness");
        if sharp > 0 {
            damage += (0.5 * sharp as f32 + 0.5) * charge;
        }
        let e = &self.entries[i];
        let pose = e.handle.pose();
        let strong = charge > 0.9;
        let feet_now = pose.position();
        let here = block_at(&self.world, feet_now);
        let falls = !pose.on_ground && e.falls() && !here.has_fluid() && !here.block().climbable();
        let runs = e.state.sprinting && strong;
        let critical = strong && falls && !e.state.sprinting && mode != GameMode::Creative;
        if critical {
            damage *= 1.5;
        }
        let yaw = pkt::degrees(pose.yaw);
        let push = PUSH
            + if runs { RUN_PUSH } else { 0.0 }
            + 0.5 * extras::level(tool.extra, "knockback") as f32;
        let by = By {
            id: e.handle.entity_id,
            name: e.handle.name().to_owned(),
        };
        let sword = gear.damage > 0.0 && gear.speed == -2.4;
        let sweeps = sword && strong && !critical && !runs && pose.on_ground;
        let hit = match target {
            Target::Player(p) => self.strike(p, Harm::Player, damage, &by, yaw, push),
            Target::Mob(m) => {
                self.mobs.all[m].player_hit = 100;
                self.hurt_mob(m, damage, Some(&by), yaw, push)
            }
        };
        let sound = match (hit, critical, runs, sweeps, strong) {
            (false, ..) => "nodamage",
            (_, true, ..) => "crit",
            (_, _, true, ..) => "knockback",
            (_, _, _, true, _) => "sweep",
            (.., true) => "strong",
            _ => "weak",
        };
        let at = BlockPos::at(feet_now);
        self.play_sound(
            at,
            &format!("minecraft:entity.player.attack.{sound}"),
            1.0,
            1.0,
        );
        if sweeps && hit {
            let close = |p: [f64; 3]| {
                (p[0] - feet[0]).abs() < 1.5 + half
                    && (p[2] - feet[2]).abs() < 1.5 + half
                    && (p[1] - feet[1]).abs() < 1.0
            };
            let all: Vec<i32> = (self.mobs.all.iter())
                .filter(|m| m.id != id && m.dying == 0 && close(m.pos))
                .map(|m| m.id)
                .collect();
            for id in all {
                if let Some(m) = self.mobs.index_of(id) {
                    self.hurt_mob(m, 1.0, Some(&by), yaw, PUSH);
                }
            }
        }
        let state = &mut self.entries[i].state;
        state.swung = self.ticks;
        if runs {
            state.sprinting = false;
        }
        if hit && mode != GameMode::Creative {
            if gear.damage > 0.0 {
                // Swords are made for this, tools are not.
                let wear = if sword || gear.speed == -2.9 { 1 } else { 2 };
                state.inventory.wear_out(hand, wear);
            }
            state.vitals.exhaust(0.1);
        }
    }

    /// Hits a player, who may have a shield and armor. `yaw` is where the blow goes.
    /// Returns whether it did something.
    pub(super) fn strike(
        &mut self,
        i: usize,
        kind: Harm,
        damage: f32,
        by: &By,
        yaw: f32,
        push: f32,
    ) -> bool {
        if !self.entries[i].state.mode.is_mortal() || damage <= 0.0 {
            return false;
        }
        if self.blocks(i, yaw) {
            let slot = self.entries[i].state.raised.map(|r| r.slot);
            if let Some(slot) = slot.filter(|_| damage >= 3.0) {
                let wear = (damage + 1.0).min(250.0) as u8;
                self.entries[i].state.inventory.wear_out(slot, wear);
                self.sync(i);
            }
            let at = BlockPos::at(self.eye(i));
            self.play_sound(at, "minecraft:item.shield.block", 1.0, 0.9);
            return false;
        }
        if !self.hurt_by(i, kind, damage, Some(by)) {
            return false;
        }
        self.sync(i);
        if !self.entries[i].state.vitals.dead {
            self.push_player(i, yaw, push);
        }
        true
    }

    /// Whether the player's shield is up against a blow that goes towards `yaw`.
    fn blocks(&self, i: usize, yaw: f32) -> bool {
        let e = &self.entries[i];
        let Some(r) = e.state.raised.filter(|r| r.stack.item == item::SHIELD) else {
            return false;
        };
        let looks = pkt::degrees(e.handle.pose().yaw);
        let apart = (looks - yaw + 180.0).rem_euclid(360.0);
        self.ticks.wrapping_sub(r.since) >= RAISE && !(90.0..=270.0).contains(&apart)
    }

    fn push_player(&mut self, i: usize, yaw: f32, push: f32) {
        let [x, _, z] = direction(yaw, 0.0);
        let e = &self.entries[i];
        let up = if e.handle.pose().on_ground { PUSH } else { 0.0 };
        let motion = [x * push, up, z * push];
        let (v, id) = (e.version(), e.handle.entity_id);
        let looks = pkt::degrees(e.handle.pose().yaw);
        let frame = self
            .enc
            .add(|b| game::entity_motion(b, v, id, motion))
            .add(|b| game::hurt_animation(b, v, id, yaw + 180.0 - looks))
            .finish();
        e.handle.outbox.push(frame);
    }

    /// Armor and enchantments against a blow. Returns what comes through.
    pub(super) fn armored(&mut self, i: usize, damage: f32) -> f32 {
        let inv = &mut self.entries[i].state.inventory;
        let (mut armor, mut tough, mut protection) = (0.0, 0.0, 0);
        for slot in ARMOR {
            let s = inv.get(slot);
            let gear = s.item.gear();
            armor += gear.armor;
            tough += gear.toughness;
            protection += extras::level(s.extra, "protection");
            if gear.armor > 0.0 {
                inv.wear_out(slot, (damage / 4.0).clamp(1.0, 250.0) as u8);
            }
        }
        through_armor(damage, armor, tough, protection)
    }

    /// Starts to draw a bow or raises a shield. False if the item is neither.
    pub(super) fn raise(&mut self, i: usize, off: bool) -> bool {
        let now = self.ticks;
        let state = &mut self.entries[i].state;
        let slot = state.inventory.hand(off);
        let stack = state.inventory.get(slot);
        let has_arrow = state.mode == GameMode::Creative || arrow_slot(state).is_some();
        let ready = match stack.item {
            item::SHIELD => true,
            item::BOW => has_arrow,
            _ => return false,
        };
        if ready && state.mode != GameMode::Spectator {
            state.raised = Some(Raised {
                slot,
                stack,
                since: now,
            });
            self.show_using(i, Some(off));
        }
        true
    }

    /// Others see what a player holds up.
    fn show_using(&mut self, i: usize, hand: Option<bool>) {
        let id = self.entries[i].handle.entity_id;
        let value = hand.map_or(0, |off| 1 | (off as u8) << 1);
        self.show_player(i, |enc, v| {
            let fields = [Field::Byte(game::USING, value)];
            enc.add(|b| game::entity_data(b, v, id, &fields)).finish()
        });
    }

    /// Lowers the shield or the bow, and shoots if `shoot`.
    pub(super) fn lower(&mut self, i: usize, shoot: bool) {
        let Some(r) = self.entries[i].state.raised.take() else {
            return;
        };
        self.show_using(i, None);
        let state = &mut self.entries[i].state;
        if !shoot || r.stack.item != item::BOW || state.inventory.get(r.slot).item != item::BOW {
            return;
        }
        let drawn = self.ticks.wrapping_sub(r.since) as f32 / 20.0;
        let power = ((drawn * drawn + 2.0 * drawn) / 3.0).min(1.0);
        if power < 0.1 {
            return;
        }
        let creative = state.mode == GameMode::Creative;
        let bow = state.inventory.get(r.slot).extra;
        if !creative {
            let Some(slot) = arrow_slot(state) else {
                return;
            };
            if extras::level(bow, "infinity") == 0 {
                state.inventory.use_one(slot);
            }
            state.inventory.wear_out(r.slot, 1);
        }
        let strong = extras::level(bow, "power");
        let more = if strong > 0 {
            0.5 * strong as f32 + 0.5
        } else {
            0.0
        };
        let e = &self.entries[i];
        let pose = e.handle.pose();
        let by = By {
            id: e.handle.entity_id,
            name: e.handle.name().to_owned(),
        };
        let look = direction(pkt::degrees(pose.yaw), pkt::degrees(pose.pitch));
        let mut from = self.eye(i);
        from[1] -= 0.1;
        let keep = !creative && extras::level(bow, "infinity") == 0;
        self.shoot(
            from,
            look,
            power * ARROW_SPEED,
            (by, true),
            2.0 + more,
            power == 1.0,
            keep,
        );
        self.sync(i);
    }

    /// Lets an arrow fly.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn shoot(
        &mut self,
        from: [f64; 3],
        look: [f32; 3],
        speed: f32,
        (by, by_player): (By, bool),
        damage: f32,
        critical: bool,
        keep: bool,
    ) {
        let spread = if by_player { 0.0075 } else { 0.045 };
        let motion = look.map(|c| (c + (self.rng.unit() - self.rng.unit()) * spread) * speed);
        let arrow = Arrow {
            id: self.new_id(),
            pos: from,
            motion,
            owner: by.id,
            by: by.name,
            by_player,
            damage,
            critical,
            keep,
            age: 0,
            stuck: false,
        };
        let what = if by_player { "arrow" } else { "skeleton" };
        let pitch = 1.0 / (self.rng.unit() * 0.4 + 1.2) + 0.25;
        let name = format!("minecraft:entity.{what}.shoot");
        self.play_sound(BlockPos::at(from), &name, 1.0, pitch);
        self.add_arrow(arrow);
    }

    pub fn tick_arrows(&mut self) {
        let world = self.world.clone();
        let mut i = 0;
        while i < self.arrows.0.len() {
            let a = &mut self.arrows.0[i];
            let was_stuck = a.stuck;
            let Some(from) = a.tick(&world) else {
                self.remove_arrow(i);
                continue;
            };
            if a.stuck {
                if !was_stuck {
                    let at = a.pos;
                    self.sync_arrow(i);
                    let pitch = 1.2 / (self.rng.unit() * 0.2 + 0.9);
                    self.play_sound(BlockPos::at(at), "minecraft:entity.arrow.hit", 1.0, pitch);
                } else if self.pick_up_arrow(i) {
                    continue;
                }
                i += 1;
                continue;
            }
            if self.hits(i, from) {
                self.remove_arrow(i);
            } else {
                i += 1;
            }
        }
    }

    /// Whether an arrow that came from `from` in this tick hit someone.
    fn hits(&mut self, i: usize, from: [f64; 3]) -> bool {
        const AROUND: f64 = 0.3;
        let a = self.arrows.0[i].clone();
        let meets = |feet: [f64; 3], half: f64, height: f64| {
            let (r, h) = (half + AROUND, height + AROUND);
            let low = [feet[0] - r, feet[1] - AROUND, feet[2] - r];
            let high = [feet[0] + r, feet[1] + h, feet[2] + r];
            enters(from, a.pos, low, high)
        };
        let fresh = |id: i32| id == a.owner && a.age < 6;
        let mut first: Option<(f64, Target)> = None;
        if !a.by_player || self.features.pvp {
            for (p, e) in self.entries.iter().enumerate() {
                if e.state.vitals.dead || !e.state.mode.is_mortal() || fresh(e.handle.entity_id) {
                    continue;
                }
                let feet = e.handle.pose().position();
                if let Some(t) = meets(feet, PLAYER.half, PLAYER.height)
                    && first.as_ref().is_none_or(|f| t < f.0)
                {
                    first = Some((t, Target::Player(p)));
                }
            }
        }
        for (m, c) in self.mobs.all.iter().enumerate() {
            if c.dying > 0 || fresh(c.id) {
                continue;
            }
            let size = c.size();
            if let Some(t) = meets(c.pos, size.half, size.height)
                && first.as_ref().is_none_or(|f| t < f.0)
            {
                first = Some((t, Target::Mob(m)));
            }
        }
        let Some((_, target)) = first else {
            return false;
        };
        let speed = a.motion.iter().map(|c| c * c).sum::<f32>().sqrt();
        let mut damage = (speed * a.damage).ceil();
        if a.critical {
            damage += (self.rng.unit() * (damage / 2.0 + 2.0)).floor();
        }
        let yaw = (-a.motion[0]).atan2(a.motion[2]).to_degrees();
        let by = By {
            id: a.owner,
            name: a.by,
        };
        match target {
            Target::Player(p) => {
                self.strike(p, Harm::Arrow, damage, &by, yaw, PUSH);
            }
            Target::Mob(m) => {
                if a.by_player {
                    self.mobs.all[m].player_hit = 100;
                }
                self.hurt_mob(m, damage, Some(&by), yaw, PUSH);
            }
        }
        true
    }

    fn pick_up_arrow(&mut self, i: usize) -> bool {
        let a = &self.arrows.0[i];
        if !a.keep {
            return false;
        }
        let (id, p) = (a.id, a.pos);
        let taker = self.entries.iter().position(|e| {
            let q = e.handle.pose().position();
            !e.state.vitals.dead
                && e.state.mode != GameMode::Spectator
                && (p[0] - q[0]).abs() < 1.3
                && (p[2] - q[2]).abs() < 1.3
                && (-0.5..2.3).contains(&(p[1] - q[1]))
        });
        let Some(t) = taker else { return false };
        let mut one = ItemStack::new(item::ARROW, 1);
        self.entries[t].state.inventory.add(&mut one);
        if !one.is_empty() {
            return false;
        }
        let by = self.entries[t].handle.entity_id;
        self.show_near(p, |enc, v| {
            enc.add(|b| game::take_item(b, v, id, by, 1)).finish()
        });
        self.sync(t);
        self.remove_arrow(i);
        true
    }

    /// An explosion: hurts, pushes, and breaks blocks where building is on.
    pub(super) fn blow_up(&mut self, at: [f64; 3], power: f32, by: &By) {
        let reach = power as f64 * 2.0;
        // What one gets of it by distance, and nothing behind a wall.
        let part = |hub: &Self, eye: [f64; 3], feet: [f64; 3]| {
            let d: [f64; 3] = std::array::from_fn(|i| feet[i] - at[i]);
            let far = d.iter().map(|c| c * c).sum::<f64>().sqrt() / reach;
            let seen = [eye, [feet[0], feet[1] + 0.2, feet[2]]]
                .into_iter()
                .filter(|p| path::sees(&hub.world, at, *p))
                .count();
            (1.0 - far).max(0.0) as f32 * seen as f32 / 2.0
        };
        let harm = |p: f32| ((p * p + p) / 2.0 * 7.0 * 2.0 * power + 1.0).floor();
        let away = |p: [f64; 3]| (-(p[0] - at[0])).atan2(p[2] - at[2]).to_degrees() as f32;

        let (broken, mut pushes) = (self.crater(at, power), Vec::new());
        for i in 0..self.entries.len() {
            let feet = self.entries[i].handle.pose().position();
            let p = part(self, self.eye(i), feet);
            if p > 0.0 && !self.entries[i].state.vitals.dead {
                let yaw = away(feet);
                if self.strike(i, Harm::Explosion, harm(p), by, yaw, p) {
                    let [x, _, z] = direction(yaw, 0.0);
                    pushes.push((i, [x * p, p * 0.5, z * p]));
                }
            }
        }
        let all: Vec<i32> = self.mobs.all.iter().map(|m| m.id).collect();
        for id in all {
            let Some(m) = self.mobs.index_of(id).filter(|_| id != by.id) else {
                continue;
            };
            let p = part(self, self.mobs.all[m].eye(), self.mobs.all[m].pos);
            if p > 0.0 {
                self.hurt_mob(m, harm(p), None, away(self.mobs.all[m].pos), p);
            }
        }
        for i in 0..self.entries.len() {
            let e = &self.entries[i];
            let feet = e.handle.pose().position();
            if (0..3).map(|i| (feet[i] - at[i]).powi(2)).sum::<f64>() < 4096.0 {
                let push = pushes.iter().find(|p| p.0 == i).map(|p| p.1);
                let v = e.version();
                let frame = self.enc.add(|b| game::explode(b, v, at, power, push));
                e.handle.outbox.push(frame.finish());
            }
        }
        for pos in broken {
            self.blast(pos, 1.0 / power);
        }
    }

    /// The blocks an explosion breaks.
    fn crater(&mut self, at: [f64; 3], power: f32) -> Vec<BlockPos> {
        let mut all = Vec::new();
        if !self.features.building {
            return all;
        }
        // Rays to the cells on the outside of a cube, as the game does it.
        for n in 0..16 * 16 * 16 {
            let cell = [n & 15, n >> 4 & 15, n >> 8];
            if !cell.iter().any(|c| *c == 0 || *c == 15) {
                continue;
            }
            let d = cell.map(|c| c as f64 / 7.5 - 1.0);
            let length = d.iter().map(|c| c * c).sum::<f64>().sqrt();
            let mut left = power * (0.7 + self.rng.unit() * 0.6);
            let mut p = at;
            while left > 0.0 {
                let pos = BlockPos::at(p);
                let Some(s) = self.world.block_in_memory(pos) else {
                    break;
                };
                if !s.is_air() {
                    left -= (resistance(s) + 0.3) * 0.3;
                    if left > 0.0 && !s.has_fluid() {
                        all.push(pos);
                    }
                }
                (0..3).for_each(|i| p[i] += d[i] / length * 0.3);
                left -= 0.225;
            }
        }
        all.sort_unstable_by_key(|p| (p.x, p.y, p.z));
        all.dedup();
        all
    }
}

/// How well a block stands an explosion. The tables only know how hard it is to dig;
/// stone and its like take about four times as much.
fn resistance(s: crate::data::BlockState) -> f32 {
    let hard = s.block().hardness();
    match hard {
        h if h < 0.0 => 3.6e6,
        _ if s.has_fluid() => 100.0,
        h if h >= 50.0 => 1200.0,
        h if s.block().needs_tool() => h * 4.0,
        h => h,
    }
}

/// Where a player's arrows are.
fn arrow_slot(state: &super::State) -> Option<usize> {
    let inv = &state.inventory;
    let hands = [inv.hand(true), inv.hand(false)];
    let all = hands.into_iter().chain(36..45).chain(9..36);
    all.into_iter().find(|s| inv.get(*s).item == item::ARROW)
}

/// What kills a player who was hit by a mob of this kind.
pub fn harm_of(m: Mob) -> Harm {
    match m {
        mob::CREEPER => Harm::Explosion,
        _ => Harm::Mob,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armor_as_in_the_game() {
        assert_eq!(through_armor(6.0, 0.0, 0.0, 0), 6.0);
        // A set of iron has 15 points, one of diamond 20 and toughness.
        assert!((through_armor(7.0, 15.0, 0.0, 0) - 3.78).abs() < 0.01);
        assert!((through_armor(7.0, 20.0, 8.0, 0) - 1.89).abs() < 0.01);
        // Protection IV on all of it.
        assert!((through_armor(7.0, 20.0, 8.0, 16) - 0.68).abs() < 0.01);
    }

    #[test]
    fn names() {
        assert_eq!(mob_name(mob::CAVE_SPIDER), "Cave Spider");
        assert_eq!(distance([0.0, 1.0, 3.0], [0.0; 3], 0.5, 2.0), 2.5);
    }
}
