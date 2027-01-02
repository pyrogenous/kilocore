//! What mobs do: appear, wander, hunt, flee, have young, die.
//!
//! Only mobs within [`ACTIVE`] chunks of a player live; the others stand still, and
//! those that are out of everyone's sight are kept with their chunk ([`crate::save`]).

use super::combat::{By, harm_of, mob_name};
use crate::data::{BlockState, Category, Mob, block, item, mob};
use crate::entities::mobs::{
    Creature, DYING, Medium, SAFE_TICKS, Temper, YOUNG, burns_by_day, is_cube, is_meadow,
    is_monster, likes, medium, shoots, temper,
};
use crate::entities::{chunk_of, path};
use crate::inventory::ItemStack;
use crate::net::game;
use crate::net::play::GameMode;
use crate::players::Hub;
use crate::save::nbt::{Compound, Tag};
use crate::world::{BlockPos, ChunkPos, Light, MIN_Y};
use std::sync::Arc;

/// Chunks around a player in which mobs move.
const ACTIVE: i32 = 6;
/// How often a player's surroundings get a chance of a new mob.
const SPAWN_TICKS: u32 = 10;
/// Nothing appears closer to a player than this, or stays further away.
const CLOSE: f64 = 24.0;
const FAR: f64 = 128.0;
/// The chunks the game counts mobs for, around one player.
const AREA: usize = 17 * 17;
/// Light that is remembered: where mobs could appear next.
const LIGHTS: usize = 6;
const DAY: i64 = 24000;

/// How many there can be in [`AREA`] chunks.
fn cap(c: Category) -> usize {
    match c {
        Category::Monster => 70,
        // The game fills new land with animals and then hardly adds any. Here they come
        // by and by, up to about as many.
        Category::Creature => 50,
        Category::Ambient => 15,
        Category::WaterAmbient => 20,
        Category::Misc => 0,
        _ => 5,
    }
}

/// A player as mobs see them.
struct Prey {
    index: usize,
    id: i32,
    pos: [f64; 3],
    eye: [f64; 3],
    /// Can be hurt.
    mortal: bool,
    holds: crate::data::ItemId,
}

fn squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// How dark the sky is, 0 by day and 11 at midnight.
fn darkness(time: i64) -> u8 {
    match time.rem_euclid(DAY) {
        t @ 12000..13670 => ((t - 12000) * 11 / 1670) as u8,
        13670..22330 => 11,
        t @ 22330..24000 => 11 - ((t - 22330) * 11 / 1670) as u8,
        _ => 0,
    }
}

/// Java's first `nextInt(10)` for a seed, which decides where slimes live.
fn slime_chunk(seed: i64, (x, z): ChunkPos) -> bool {
    let (a, b) = (
        x.wrapping_mul(x).wrapping_mul(4_987_142),
        x.wrapping_mul(5_947_611),
    );
    let c = (z.wrapping_mul(z) as i64).wrapping_mul(4_392_871);
    let d = z.wrapping_mul(389_711);
    let mixed = seed
        .wrapping_add(a as i64)
        .wrapping_add(b as i64)
        .wrapping_add(c)
        .wrapping_add(d as i64)
        ^ 987_234_911;
    const MASK: i64 = (1 << 48) - 1;
    let state = (mixed ^ 0x5_DEEC_E66D) & MASK;
    let next = state.wrapping_mul(0x5_DEEC_E66D).wrapping_add(0xB) & MASK;
    (next >> 17) % 10 == 0
}

impl Hub {
    fn mobs_on(&self, m: Mob) -> bool {
        if is_monster(m) {
            self.features.monsters
        } else {
            self.features.animals
        }
    }

    pub fn tick_mobs(&mut self) {
        let prey = self.prey();
        let world = self.world.clone();
        let bright = darkness(self.time) < 4;
        let mut i = 0;
        while i < self.mobs.all.len() {
            let pos = self.mobs.all[i].pos;
            if self.mobs.all[i].dying > 0 {
                self.mobs.all[i].dying -= 1;
                if self.mobs.all[i].dying == 0 {
                    self.remove_mob(i);
                } else {
                    i += 1;
                }
                continue;
            }
            let nearest = prey.iter().map(|p| squared(p.pos, pos));
            let nearest = nearest.fold(f64::MAX, f64::min);
            let m = &mut self.mobs.all[i];
            if !m.stays
                && (nearest > FAR * FAR
                    || nearest > 32.0 * 32.0 && self.rng.next().is_multiple_of(800))
                || pos[1] < MIN_Y as f64 - 64.0
            {
                self.remove_mob(i);
                continue;
            }
            let reach = (ACTIVE * 16) as f64;
            if nearest > reach * reach {
                i += 1;
                continue;
            }
            m.cooldown = m.cooldown.saturating_sub(1);
            m.safe.0 = m.safe.0.saturating_sub(1);
            m.player_hit = m.player_hit.saturating_sub(1);
            m.anger = m.anger.saturating_sub(1);
            m.fear = m.fear.saturating_sub(1);
            m.love = m.love.saturating_sub(1);
            m.age -= m.age.signum();
            // Not all in the same tick.
            let turn = self.ticks.wrapping_add(m.id as u32);
            let id = m.id;
            self.decide(i, &prey, turn, bright);
            // A creeper may be gone now.
            if self.mobs.all.get(i).is_none_or(|m| m.id != id) {
                continue;
            }
            let m = &mut self.mobs.all[i];
            if !m.rests() || turn.is_multiple_of(20) {
                let pace = match () {
                    _ if m.fear > 0 => 1.4,
                    _ if m.target.is_some() => 1.0,
                    _ if is_monster(m.kind) => 0.9,
                    _ => 1.0,
                };
                let fell = m.walk(&world, pace);
                if fell > 0.0 {
                    self.hurt_mob(i, fell, None, 0.0, 0.0);
                }
            }
            if turn.is_multiple_of(10) {
                self.suffer(i, turn, bright);
            }
            i += 1;
        }
        if self.ticks.is_multiple_of(SPAWN_TICKS) {
            self.spawn_mobs(&prey);
        }
    }

    fn prey(&self) -> Vec<Prey> {
        let all = self.entries.iter().enumerate();
        all.filter(|(_, e)| !e.state.vitals.dead && e.state.mode != GameMode::Spectator)
            .map(|(index, e)| Prey {
                index,
                id: e.handle.entity_id,
                pos: e.handle.pose().position(),
                eye: self.eye(index),
                mortal: e.state.mode.is_mortal(),
                holds: e.state.inventory.get(e.state.inventory.hand(false)).item,
            })
            .collect()
    }

    /// Lava, fire, the sun.
    fn suffer(&mut self, i: usize, turn: u32, bright: bool) {
        let m = &self.mobs.all[i];
        let Some(here) = self.world.block_in_memory(BlockPos::at(m.pos)) else {
            return;
        };
        let (was, kind) = (m.burning, m.kind);
        let fireproof = matches!(
            kind,
            mob::BLAZE
                | mob::MAGMA_CUBE
                | mob::STRIDER
                | mob::ZOMBIFIED_PIGLIN
                | mob::GHAST
                | mob::WITHER_SKELETON
                | mob::WITHER
        );
        let mut harm = 0.0;
        let mut burning = was.saturating_sub(10);
        if here.has_water() {
            burning = 0;
        } else if fireproof {
        } else if here.has_lava() {
            (burning, harm) = (300, 4.0);
        } else if here.block() == block::FIRE {
            burning = burning.max(160);
        } else if bright
            && self.features.day_night
            && burns_by_day(kind)
            && m.size().height > 1.0
            && turn.is_multiple_of(20)
            && self.under_sky(BlockPos::at(m.eye()))
        {
            burning = 160;
        }
        if burning > 0 && harm == 0.0 && turn.is_multiple_of(20) {
            harm = 1.0;
        }
        self.mobs.all[i].burning = burning;
        if (was > 0) != (burning > 0) {
            self.show_mob_data(i);
        }
        if harm > 0.0 {
            self.hurt_mob(i, harm, None, 0.0, 0.0);
        }
    }

    /// Whether nothing is above a block.
    fn under_sky(&self, p: BlockPos) -> bool {
        if !self.world.in_memory(p.chunk()) {
            return false;
        }
        let chunk = self.world.chunk(p.chunk());
        chunk.surface((p.x & 15) as usize, (p.z & 15) as usize) <= p.y
    }

    /// Lets one mob make up its mind, and attack.
    fn decide(&mut self, i: usize, prey: &[Prey], turn: u32, bright: bool) {
        let world = self.world.clone();
        let m = &mut self.mobs.all[i];
        let (kind, pos) = (m.kind, m.pos);
        let temper = temper(kind);
        let think = turn.is_multiple_of(10);

        if think
            && m.target
                .is_none_or(|t| !prey.iter().any(|p| p.id == t && p.mortal))
        {
            m.target = None;
        }
        let spider = matches!(kind, mob::SPIDER | mob::CAVE_SPIDER);
        let hunts = temper == Temper::Hostile || spider && !bright;
        if think && m.target.is_none() && hunts && m.fear == 0 {
            let sight = kind.info().sight.max(8.0) as f64;
            let eye = m.eye();
            let seen = prey
                .iter()
                .filter(|p| p.mortal && squared(p.pos, pos) < sight * sight)
                .filter(|p| path::sees(&world, eye, p.eye))
                .min_by(|a, b| squared(a.pos, pos).total_cmp(&squared(b.pos, pos)));
            m.target = seen.map(|p| p.id);
        }
        let Some(target) = m.target.and_then(|t| prey.iter().find(|p| p.id == t)) else {
            m.fuse = m.fuse.saturating_sub(1);
            return self.wander(i, prey, turn);
        };

        let far = squared(target.pos, pos).sqrt();
        if far > kind.info().sight.max(16.0) as f64 * 1.5
            || temper == Temper::Neutral && m.anger == 0 && !(spider && !bright)
        {
            m.target = None;
            return;
        }
        let to = BlockPos::at(target.pos);
        let size = m.size();
        let yaw = (-(target.pos[0] - pos[0])).atan2(target.pos[2] - pos[2]);
        let yaw = yaw.to_degrees() as f32;
        let sees = think && path::sees(&world, m.eye(), target.eye);

        if shoots(kind) {
            if far < 15.0 && sees {
                m.way.clear();
                m.yaw = yaw;
                if m.cooldown == 0 {
                    m.cooldown = 40;
                    let from = m.eye();
                    let d: [f64; 3] = std::array::from_fn(|i| target.eye[i] - from[i]);
                    let flat = d[0].hypot(d[2]);
                    let up = d[1] - 1.0 + flat * 0.2;
                    let length = (flat * flat + up * up).sqrt().max(0.1);
                    let look = [d[0] / length, up / length, d[2] / length].map(|c| c as f32);
                    let by = By {
                        id: m.id,
                        name: mob_name(kind),
                    };
                    self.shoot(from, look, 1.6, (by, false), 2.0, false, false);
                }
                return;
            }
        } else if kind == mob::CREEPER {
            let was = m.fuse;
            if far < 3.0 || m.fuse > 0 && far < 7.0 {
                if m.fuse == 0 && !path::sees(&world, m.eye(), target.eye) {
                    return;
                }
                m.fuse += 1;
                m.way.clear();
            } else {
                m.fuse = m.fuse.saturating_sub(1);
            }
            let (fuse, id) = (m.fuse, m.id);
            if (was > 0) != (fuse > 0) {
                self.show_mob_data(i);
                if fuse > 0 {
                    let at = BlockPos::at(pos);
                    self.play_sound(at, "minecraft:entity.creeper.primed", 1.0, 0.5);
                }
            }
            if fuse >= 30 {
                self.remove_mob(i);
                let by = By {
                    id,
                    name: mob_name(kind),
                };
                let middle = [pos[0], pos[1] + 0.1, pos[2]];
                return self.blow_up(middle, 3.0, &by);
            }
            if fuse > 0 {
                return;
            }
        } else {
            let flat = (target.pos[0] - pos[0]).hypot(target.pos[2] - pos[2]);
            let high = target.pos[1] - pos[1];
            let touches =
                flat < size.half + 0.3 + 0.83 && (-2.0..size.height + 0.5).contains(&high);
            let jumps = is_cube(kind);
            if touches && (m.cooldown == 0 || jumps && m.safe.0 == 0) && m.damage() > 0.0 {
                m.yaw = yaw;
                if jumps {
                    m.safe.0 = SAFE_TICKS;
                } else {
                    m.cooldown = 20;
                }
                let (id, damage) = (m.id, m.damage());
                let by = By {
                    id,
                    name: mob_name(kind),
                };
                self.show_near(pos, |enc, v| {
                    enc.add(|b| game::swing(b, v, id, false)).finish()
                });
                self.strike(target.index, harm_of(kind), damage, &by, yaw, 0.4);
                return;
            }
        }
        // After them, if they moved.
        let m = &mut self.mobs.all[i];
        let goal = m.way.first().copied();
        if think
            && goal.is_none_or(|g| {
                let off = g.x.abs_diff(to.x) + g.z.abs_diff(to.z) + g.y.abs_diff(to.y);
                off > 1 + far as u32 / 4
            })
            && (turn.is_multiple_of(20) || goal.is_none())
        {
            m.go(&world, to);
        }
    }

    /// Nothing special to do: eats, follows, finds a partner, looks around.
    fn wander(&mut self, i: usize, prey: &[Prey], turn: u32) {
        let world = self.world.clone();
        let (a, b, c) = (self.rng.next(), self.rng.unit(), self.rng.unit());
        let m = &mut self.mobs.all[i];
        let here = BlockPos::at(m.pos);
        if turn.is_multiple_of(10) && m.fear == 0 {
            let (kind, pos, id) = (m.kind, m.pos, m.id);
            if m.love > 0 {
                let mate = self.mobs.all.iter().position(|o| {
                    o.id != id
                        && o.kind == kind
                        && o.love > 0
                        && o.dying == 0
                        && squared(o.pos, pos) < 64.0
                });
                if let Some(j) = mate {
                    let to = self.mobs.all[j].pos;
                    if squared(to, pos) < 4.0 {
                        return self.have_young(i, j);
                    }
                    self.mobs.all[i].go(&world, BlockPos::at(to));
                    return;
                }
            }
            let m = &mut self.mobs.all[i];
            let holds = |p: &&Prey| likes(kind, p.holds) && squared(p.pos, pos) < 100.0;
            if let Some(p) = prey.iter().find(holds) {
                if squared(p.pos, pos) > 6.0 {
                    m.go(&world, BlockPos::at(p.pos));
                } else {
                    m.way.clear();
                }
                return;
            }
        }
        let m = &mut self.mobs.all[i];
        if !m.way.is_empty() {
            return;
        }
        let often = match medium(m.kind) {
            _ if m.fear > 0 => 5,
            Medium::Ground => 120,
            _ => 30,
        };
        if a.is_multiple_of(often) {
            let angle = b * std::f32::consts::TAU;
            let far = 4.0 + c * 6.0;
            let step = [(angle.cos() * far) as i32, 0, (angle.sin() * far) as i32];
            let mut to = here.offset(step);
            match medium(m.kind) {
                Medium::Ground => {}
                Medium::Water => {
                    to.y += (a >> 8) as i32 % 5 - 2;
                    let wet = world.block_in_memory(to).is_some_and(|s| s.has_water());
                    if !wet {
                        return;
                    }
                }
                Medium::Air => to.y += (a >> 8) as i32 % 5 - 2,
            }
            m.go(&world, to);
        } else if a.is_multiple_of(401) {
            m.yaw = b * 360.0;
            let (kind, at) = (m.kind, here);
            let name = format!("minecraft:entity.{}.ambient", kind.name());
            self.play_sound(at, &name, 1.0, 0.9 + c * 0.2);
        }
    }

    fn have_young(&mut self, i: usize, j: usize) {
        for k in [i, j] {
            let m = &mut self.mobs.all[k];
            (m.love, m.age) = (0, 6000);
            m.way.clear();
        }
        let (kind, pos, variant) = {
            let m = &self.mobs.all[if self.rng.next() & 1 == 0 { i } else { j }];
            (m.kind, m.pos, m.variant & 15)
        };
        let mut young = Creature::new(self.new_id(), kind, pos);
        (young.age, young.variant) = (-YOUNG, variant);
        self.add_mob(young);
    }

    /// Hurts a mob. Returns whether it did something.
    pub(super) fn hurt_mob(
        &mut self,
        i: usize,
        damage: f32,
        by: Option<&By>,
        yaw: f32,
        push: f32,
    ) -> bool {
        let m = &mut self.mobs.all[i];
        if m.dying > 0 {
            return false;
        }
        let (ticks, last) = m.safe;
        let mut counts = damage;
        if ticks > 0 {
            if damage <= last {
                return false;
            }
            counts -= last;
        }
        let info = m.kind.info();
        m.health -= super::combat::through_armor(counts, info.armor, 0.0, 0);
        m.safe = (if ticks > 0 { ticks } else { SAFE_TICKS }, damage);
        let (id, pos) = (m.id, m.pos);
        let attacker = by.map(|b| b.id);
        if ticks == 0 {
            let [x, _, z] = super::direction(yaw, 0.0);
            let push = push * (1.0 - info.steady);
            if push > 0.0 {
                m.motion[0] = m.motion[0] / 2.0 + x * push;
                m.motion[2] = m.motion[2] / 2.0 + z * push;
                if m.on_ground {
                    m.motion[1] = (m.motion[1] / 2.0 + push).min(0.4);
                    m.on_ground = false;
                }
            }
        }
        match temper(m.kind) {
            Temper::Shy => {
                m.fear = 100;
                m.way.clear();
            }
            // Only players are ever hunted; who else it was is found out in `decide`.
            _ if attacker.is_some() => {
                m.target = attacker;
                m.anger = 600;
            }
            _ => {}
        }
        m.love = 0;
        let dead = m.health <= 0.0;
        self.show_near(pos, |enc, v| {
            let types = v.data.registry("minecraft:damage_type");
            let kind = match attacker {
                Some(_) => "minecraft:player_attack",
                None => "minecraft:generic",
            };
            let kind = types.and_then(|r| r.index_of(kind)).unwrap_or(0);
            enc.add(|b| game::damage(b, v, id, kind, attacker)).finish()
        });
        if dead {
            self.kill_mob(i);
        }
        true
    }

    fn kill_mob(&mut self, i: usize) {
        let m = &mut self.mobs.all[i];
        m.dying = DYING;
        m.way.clear();
        let (id, kind, pos, size) = (m.id, m.kind, m.pos, m.variant);
        let (by_player, young, sheared) = (m.player_hit > 0, m.is_young(), m.is_sheared());
        let at = BlockPos::at([pos[0], pos[1] + 0.3, pos[2]]);
        self.show_near(pos, |enc, v| {
            enc.add(|b| game::entity_event(b, v, id, game::ENTITY_DEATH))
                .finish()
        });
        if is_cube(kind) && size > 1 {
            for _ in 0..2 + self.rng.next() % 3 {
                let mut off = || (self.rng.unit() as f64 - 0.5) * size as f64 * 0.5;
                let p = [pos[0] + off(), pos[1] + 0.5, pos[2] + off()];
                let small = Creature::new(self.new_id(), kind, p).sized(size / 2);
                self.add_mob(small);
            }
            return;
        }
        if young {
            return;
        }
        let mut taken = false;
        for d in kind.drops() {
            if !taken && self.rng.next() as u16 <= d.chance && (by_player || !d.player) {
                taken = true;
                let n = d.min as u32 + self.rng.next() % (d.max - d.min + 1) as u32;
                let wool = d.item.block() == Some(block::WHITE_WOOL);
                if !(wool && sheared) {
                    let item = if wool { wool_of(size) } else { d.item };
                    self.pop(at, ItemStack::new(item, n as u8));
                }
            }
            if d.last {
                taken = false;
            }
        }
    }

    /// Right click on a mob with what is in the hand.
    pub(super) fn treat(&mut self, i: usize, id: i32, off: bool) {
        let Some(k) = self.mobs.index_of(id) else {
            return;
        };
        let state = &mut self.entries[i].state;
        let free = state.mode == GameMode::Creative;
        if off
            || state.mode == GameMode::Spectator
            || squared(self.mobs.all[k].pos, self.eye(i)) > 36.0
        {
            return;
        }
        let state = &mut self.entries[i].state;
        let hand = state.inventory.hand(false);
        let held = state.inventory.get(hand).item;
        let m = &mut self.mobs.all[k];
        let (kind, pos) = (m.kind, m.pos);
        if likes(kind, held) {
            if m.age < 0 {
                m.age -= m.age / 10; // a tenth of the time less
            } else if m.age == 0 && m.love == 0 {
                m.love = 600;
                self.show_near(pos, |enc, v| {
                    enc.add(|b| game::entity_event(b, v, id, game::ENTITY_HEARTS))
                        .finish()
                });
            } else {
                return;
            }
            if !free {
                self.entries[i].state.inventory.use_one(hand);
            }
        } else if held == item::SHEARS && kind == mob::SHEEP && !m.is_sheared() && m.age >= 0 {
            let wool = wool_of(m.variant);
            m.shear();
            if !free {
                state.inventory.wear_out(hand, 1);
            }
            let n = 1 + self.rng.next() % 3;
            let at = BlockPos::at([pos[0], pos[1] + 1.0, pos[2]]);
            self.pop(at, ItemStack::new(wool, n as u8));
            self.play_sound(at, "minecraft:entity.sheep.shear", 1.0, 1.0);
            self.show_mob_data(k);
        } else if held == item::BUCKET
            && matches!(kind, mob::COW | mob::MOOSHROOM | mob::GOAT)
            && m.age >= 0
        {
            self.play_sound(BlockPos::at(pos), "minecraft:entity.cow.milk", 1.0, 1.0);
            let state = &mut self.entries[i].state;
            let mut milk = ItemStack::new(item::MILK_BUCKET, 1);
            if !free {
                state.inventory.use_one(hand);
            }
            state.inventory.add(&mut milk);
            self.throw(i, [milk]);
        }
    }

    /// How light it is at a place without the sky's darkness: from blocks, and from the
    /// sky. Only for chunks in memory.
    fn light_at(&mut self, p: BlockPos) -> (u8, u8) {
        let chunk = self.world.chunk(p.chunk());
        let known = self.lights.iter().position(|l| Arc::ptr_eq(&l.0, &chunk));
        let at = known.unwrap_or_else(|| {
            if self.lights.len() == LIGHTS {
                self.lights.remove(0);
            }
            let light = Light::of(&chunk);
            self.lights.push((chunk, light));
            self.lights.len() - 1
        });
        self.lights[at]
            .1
            .at((p.x & 15) as usize, p.y, (p.z & 15) as usize)
    }

    /// Gives a place near each player the chance of new mobs.
    fn spawn_mobs(&mut self, prey: &[Prey]) {
        let chunks = self.mobs.chunks.len().min(AREA * prey.len().max(1));
        for p in prey {
            let r = ACTIVE.min(self.range()) as u32;
            let mut off = || (self.rng.next() % (2 * r + 1)) as i32 - r as i32;
            let (x, z) = BlockPos::at(p.pos).chunk();
            let at = (x + off(), z + off());
            if !self.mobs.chunks.contains_key(&at) {
                continue;
            }
            if !self.world.in_memory(at) {
                self.load_chunk(at); // for the next time it is its turn
                continue;
            }
            for category in [
                Category::Monster,
                Category::Creature,
                Category::Ambient,
                Category::WaterCreature,
                Category::UndergroundWaterCreature,
                Category::WaterAmbient,
                Category::Axolotls,
            ] {
                let on = if category == Category::Monster {
                    self.features.monsters
                } else {
                    self.features.animals
                };
                let limit = cap(category) * chunks;
                let count = self.mobs.all.iter();
                let count = count.filter(|m| m.kind.info().category == category).count();
                if on && count * AREA < limit {
                    self.try_to_spawn(at, category, prey);
                }
            }
        }
    }

    fn try_to_spawn(&mut self, at: ChunkPos, category: Category, prey: &[Prey]) {
        let r = self.rng.next();
        let (x, z) = ((r & 15) as usize, (r >> 4 & 15) as usize);
        let chunk = self.world.chunk(at);
        let water = matches!(
            category,
            Category::WaterCreature
                | Category::UndergroundWaterCreature
                | Category::WaterAmbient
                | Category::Axolotls
        );
        // Every place in the column where something could be, and one of them.
        let top = chunk.surface(x, z).min(MIN_Y + crate::world::HEIGHT - 2);
        let mut places = Vec::new();
        let mut below = BlockState::AIR;
        for y in MIN_Y..=top {
            let s = chunk.get(x, y, z);
            let wet = s.has_water() && s.block() == block::WATER;
            if if water || category == Category::Monster && wet {
                wet && below.block() == block::WATER
            } else {
                s.shape().is_empty() && !s.has_fluid() && below.sturdy_top()
            } {
                places.push(y);
            }
            below = s;
        }
        if category == Category::Creature {
            places.retain(|y| *y == top); // in the open
        }
        if places.is_empty() {
            return;
        }
        let y = places[self.rng.next() as usize % places.len()];
        let first = BlockPos::new(at.0 * 16 + x as i32, y, at.1 * 16 + z as i32);
        let cell = ((y & 15) >> 2 << 4) as usize | z >> 2 << 2 | x >> 2;
        let biome = chunk.biomes[((y - MIN_Y) >> 4) as usize].get(cell);
        let of_kind = Mob::in_biome(biome.0);
        let of_kind: Vec<_> = of_kind
            .iter()
            .filter(|s| s.mob.info().category == category && s.mob != mob::WITCH)
            .collect();
        let sum: u32 = of_kind.iter().map(|s| s.weight as u32).sum();
        if sum == 0 {
            return;
        }
        let mut pick = self.rng.next() % sum;
        let Some(spawn) = of_kind.iter().find(|s| {
            let found = pick < s.weight as u32;
            pick = pick.wrapping_sub(s.weight as u32);
            found
        }) else {
            return;
        };
        let n = spawn.min as u32 + self.rng.next() % (spawn.max - spawn.min + 1) as u32;
        let mut p = first;
        for _ in 0..n {
            self.try_place(spawn.mob, p, prey);
            let r = self.rng.next();
            let near = |r: u32| (r % 6) as i32 - (r / 6 % 6) as i32;
            p = BlockPos::new(p.x + near(r), first.y, p.z + near(r >> 8));
        }
    }

    /// Puts a mob somewhere if it can live there.
    fn try_place(&mut self, kind: Mob, p: BlockPos, prey: &[Prey]) {
        if !self.world.in_memory(p.chunk()) || !self.mobs_on(kind) {
            return;
        }
        let pos = [p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5];
        let close = CLOSE * CLOSE;
        if prey.iter().any(|q| squared(q.pos, pos) < close)
            || squared(self.world.spawn(), pos) < close
        {
            return;
        }
        let info = kind.info();
        let tall = info.height.ceil() as i32;
        let category = info.category;
        let below = self.world.block(p.offset([0, -1, 0]));
        let here = self.world.block(p);
        let wet = medium(kind) == Medium::Water || kind == mob::DROWNED;
        let fits = if wet {
            here.has_water()
        } else {
            below.sturdy_top() && (0..tall).all(|y| path::open(&self.world, p.offset([0, y, 0])))
        };
        if !fits || !wet && here.has_fluid() {
            return;
        }
        let (lit, sky) = self.light_at(p);
        let now = lit.max(sky.saturating_sub(darkness(self.time)));
        let roll = self.rng.next();
        let slime = kind == mob::SLIME;
        let allowed = match category {
            _ if slime && (50..70).contains(&p.y) && self.in_swamp(p) => now as u32 <= roll % 8,
            _ if slime => {
                p.y < 40 && roll.is_multiple_of(10) && slime_chunk(self.world.seed(), p.chunk())
            }
            Category::Monster => {
                lit == 0 && roll % 32 >= sky as u32 && now as u32 <= (roll >> 5) % 8
            }
            Category::Ambient => p.y < 63 && now <= 4,
            Category::Creature => now > 8 && is_meadow(below.block()),
            Category::UndergroundWaterCreature => p.y < 30 && now == 0,
            _ => true,
        };
        if !allowed {
            return;
        }
        let mut m = Creature::new(self.new_id(), kind, pos);
        m.yaw = self.rng.unit() * 360.0;
        let r = self.rng.next() % 1000;
        if slime || kind == mob::MAGMA_CUBE {
            m = m.sized(1 << (r % 3));
        } else if kind == mob::SHEEP {
            // White, black, gray, light gray, brown, pink.
            m.variant = match r {
                0..50 => 15,
                50..100 => 7,
                100..150 => 8,
                150..180 => 12,
                180..182 => 6,
                _ => 0,
            };
        } else if matches!(category, Category::Creature | Category::Monster) && r < 50 {
            m.age = -YOUNG;
        }
        self.add_mob(m);
    }

    fn in_swamp(&self, p: BlockPos) -> bool {
        let chunk = self.world.chunk(p.chunk());
        let cell = ((p.y & 15) >> 2 << 4 | (p.z & 15) >> 2 << 2 | (p.x & 15) >> 2) as usize;
        let biome = chunk.biomes[((p.y - MIN_Y) >> 4) as usize].get(cell);
        biome.name().ends_with("swamp")
    }

    /// Mobs come and go with the chunks that players see.
    pub fn load_mobs(&mut self) {
        let mut wanted: Vec<ChunkPos> = Vec::new();
        let r = self.range();
        for p in &self.entries {
            let (x, z) = p.chunk();
            wanted.extend((x - r..=x + r).flat_map(|x| (z - r..=z + r).map(move |z| (x, z))));
        }
        wanted.sort_unstable();
        wanted.dedup();
        let gone: Vec<ChunkPos> = (self.mobs.chunks.keys())
            .filter(|c| wanted.binary_search(c).is_err())
            .copied()
            .collect();
        if !gone.is_empty() {
            self.store_mobs(&gone, true);
        }
        for at in wanted {
            if self.mobs.chunks.contains_key(&at) || self.mobs.loading.contains(&at) {
                continue;
            }
            match self.world.save().mobs_in_memory(at) {
                Some(list) => self.mobs_loaded(at, list),
                None => {
                    self.mobs.loading.insert(at);
                    self.read_mobs(at);
                }
            }
        }
        let seen: Vec<ChunkPos> = self.mobs.chunks.keys().copied().collect();
        for c in self.world.take_settlers(&seen) {
            match Creature::decode(self.new_id(), c) {
                Ok(m) if self.mobs_on(m.kind) => self.add_mob(m),
                Ok(m) => self.leave_entity(chunk_of(m.pos), m.encode()),
                Err(c) => {
                    let pos = c.list("Pos").unwrap_or_default();
                    let at = [0, 2].map(|i| pos.get(i).and_then(Tag::number).unwrap_or(0.0));
                    self.leave_entity(chunk_of([at[0], 0.0, at[1]]), c);
                }
            }
        }
        // One that walked out of sight waits in the chunk it is in.
        let lost = |m: &Creature, all: &std::collections::HashMap<ChunkPos, _>| {
            !all.contains_key(&chunk_of(m.pos))
        };
        for i in (0..self.mobs.all.len()).rev() {
            let m = &self.mobs.all[i];
            if lost(m, &self.mobs.chunks) {
                let at = chunk_of(m.pos);
                if m.dying == 0 && !self.mobs.loading.contains(&at) {
                    self.world.save().add_mob(at, m.encode());
                }
                self.remove_mob(i);
            }
        }
    }

    /// Keeps an entity that is not shown with the others of its chunk.
    fn leave_entity(&mut self, at: ChunkPos, c: Compound) {
        match self.mobs.chunks.get_mut(&at) {
            Some(rest) => rest.push(c),
            None => self.world.save().add_mob(at, c),
        }
    }

    pub fn mobs_loaded(&mut self, at: ChunkPos, list: Vec<Compound>) {
        self.mobs.loading.remove(&at);
        let mut rest = Vec::new();
        for c in list {
            match Creature::decode(self.new_id(), c) {
                Ok(m) if self.mobs_on(m.kind) => self.add_mob(m),
                Ok(m) => rest.push(m.encode()), // switched off, not gone
                Err(c) => rest.push(c),
            }
        }
        self.mobs.chunks.insert(at, rest);
    }

    /// Hands the mobs in some chunks to the save, and forgets them if `forget`.
    pub fn store_mobs(&mut self, chunks: &[ChunkPos], forget: bool) {
        let mut lists: std::collections::HashMap<ChunkPos, Vec<Compound>> = Default::default();
        for at in chunks {
            let rest = if forget {
                self.mobs.chunks.remove(at)
            } else {
                self.mobs.chunks.get(at).cloned()
            };
            lists.insert(*at, rest.unwrap_or_default());
        }
        for i in (0..self.mobs.all.len()).rev() {
            let m = &self.mobs.all[i];
            if let Some(list) = lists.get_mut(&chunk_of(m.pos)) {
                if m.dying == 0 {
                    list.push(m.encode());
                }
                if forget {
                    self.remove_mob(i);
                }
            }
        }
        for (at, list) in lists {
            self.world.save().keep_mobs(at, list);
        }
    }
}

fn wool_of(colour: u8) -> crate::data::ItemId {
    [
        item::WHITE_WOOL,
        item::ORANGE_WOOL,
        item::MAGENTA_WOOL,
        item::LIGHT_BLUE_WOOL,
        item::YELLOW_WOOL,
        item::LIME_WOOL,
        item::PINK_WOOL,
        item::GRAY_WOOL,
        item::LIGHT_GRAY_WOOL,
        item::CYAN_WOOL,
        item::PURPLE_WOOL,
        item::BLUE_WOOL,
        item::BROWN_WOOL,
        item::GREEN_WOOL,
        item::RED_WOOL,
        item::BLACK_WOOL,
    ][colour as usize & 15]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_falls() {
        let at = |t| darkness(t);
        assert_eq!([at(0), at(6000), at(12000)], [0; 3]);
        assert_eq!([at(13700), at(18000), at(22000)], [11; 3]);
        assert!((1..11).contains(&at(13000)));
        assert_eq!(at(DAY * 7 + 18000), 11);
    }

    #[test]
    fn one_chunk_in_ten_has_slimes() {
        let all = (-50..50).flat_map(|x| (-50..50).map(move |z| (x, z)));
        let n = all.filter(|c| slime_chunk(1234, *c)).count();
        assert!((900..1100).contains(&n), "{n}");
    }
}
