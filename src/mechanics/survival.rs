//! Health, hunger, damage, death and coming back.

use super::block_at;
use crate::data::{Food, block};
use crate::inventory::ItemStack;
use crate::net::game;
use crate::net::nbt;
use crate::net::play::GameMode;
use crate::players::Hub;
use crate::world::{BlockPos, MIN_Y};
use serde_json::json;

const MAX_HEALTH: f32 = 20.0;
const MAX_FOOD: u8 = 20;
/// Exhaustion that costs one point of saturation or food.
const EXHAUSTION: f32 = 4.0;
/// Ticks between two looks at a player's surroundings; damage from them comes at this
/// pace too, as vanilla's half second without damage makes it.
const PERIOD: u32 = 10;
/// Blocks one can fall unharmed.
const SAFE_FALL: f32 = 3.0;
/// Breath in ticks.
const AIR: i16 = 300;

/// Ways to get hurt: the name in the damage type registry, and what chat says when it
/// kills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harm {
    Fall,
    Drown,
    Lava,
    Starve,
    Void,
    Cactus,
}

impl Harm {
    pub fn name(self) -> &'static str {
        match self {
            Harm::Fall => "minecraft:fall",
            Harm::Drown => "minecraft:drown",
            Harm::Lava => "minecraft:lava",
            Harm::Starve => "minecraft:starve",
            Harm::Void => "minecraft:out_of_world",
            Harm::Cactus => "minecraft:cactus",
        }
    }

    fn message(self, name: &str) -> String {
        let how = match self {
            Harm::Fall => "hit the ground too hard",
            Harm::Drown => "drowned",
            Harm::Lava => "tried to swim in lava",
            Harm::Starve => "starved to death",
            Harm::Void => "fell out of the world",
            Harm::Cactus => "was pricked to death",
        };
        format!("{name} {how}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Vitals {
    pub health: f32,
    pub food: u8,
    pub saturation: f32,
    exhaustion: f32,
    /// Ticks towards the next healing or starving.
    timer: u32,
    breath: i16,
    pub dead: bool,
    /// Health, food and "has saturation" as the client knows them.
    sent: Option<(f32, u8, bool)>,
    /// Where the player was at the last look, to measure sprinting.
    was: Option<[f64; 3]>,
}

impl Default for Vitals {
    fn default() -> Self {
        Self {
            health: MAX_HEALTH,
            food: MAX_FOOD,
            saturation: 5.0,
            exhaustion: 0.0,
            timer: 0,
            breath: AIR,
            dead: false,
            sent: None,
            was: None,
        }
    }
}

impl Vitals {
    pub fn exhaust(&mut self, by: f32) {
        self.exhaustion = (self.exhaustion + by).min(40.0);
    }

    fn eat(&mut self, f: Food) {
        self.food = (self.food + f.nutrition).min(MAX_FOOD);
        self.saturation = (self.saturation + f.saturation).min(self.food as f32);
    }

    /// Hunger over some ticks: spends exhaustion, heals the well-fed. Returns the
    /// damage of an empty stomach.
    fn digest(&mut self, ticks: u32) -> f32 {
        if self.exhaustion >= EXHAUSTION {
            self.exhaustion -= EXHAUSTION;
            if self.saturation > 0.0 {
                self.saturation = (self.saturation - 1.0).max(0.0);
            } else {
                self.food = self.food.saturating_sub(1);
            }
        }
        let hurt = self.health < MAX_HEALTH;
        let (needs, amount) = match self.food {
            MAX_FOOD if hurt && self.saturation > 0.0 => (10, self.saturation.min(6.0) / 6.0),
            18.. if hurt => (80, 1.0),
            0 => (80, -1.0),
            _ => {
                self.timer = 0;
                return 0.0;
            }
        };
        self.timer += ticks;
        if self.timer < needs {
            return 0.0;
        }
        self.timer = 0;
        if amount < 0.0 {
            // As on normal difficulty: starving alone does not kill.
            return if self.health > 1.0 { 1.0 } else { 0.0 };
        }
        self.health = (self.health + amount).min(MAX_HEALTH);
        self.exhaust(6.0 * amount);
        0.0
    }

    /// Worth keeping for when the player comes back.
    pub fn is_worse_than_new(&self) -> bool {
        self.health < MAX_HEALTH || self.food < MAX_FOOD
    }

    /// Makes [`Self::changed`] report everything again.
    pub fn forget_sent(&mut self) {
        self.sent = None;
    }

    /// Health, food and saturation if the client has to be told.
    pub fn changed(&mut self) -> Option<(f32, u8, f32)> {
        let now = Some((self.health, self.food, self.saturation > 0.0));
        (self.sent != now).then(|| {
            self.sent = now;
            (self.health, self.food, self.saturation)
        })
    }
}

/// Eating takes a while.
#[derive(Debug, Clone, Copy)]
pub struct Meal {
    slot: usize,
    stack: ItemStack,
    done: u32,
}

impl Hub {
    pub(super) fn start_eating(&mut self, i: usize, off: bool) {
        let now = self.ticks;
        let s = &mut self.entries[i].state;
        let slot = s.inventory.hand(off);
        let stack = s.inventory.get(slot);
        if let Some(f) = stack.item.food()
            && s.mode != GameMode::Spectator
            && (f.always || s.vitals.food < MAX_FOOD || s.mode == GameMode::Creative)
        {
            s.meal = Some(Meal {
                slot,
                stack,
                done: now.wrapping_add(f.ticks as u32),
            });
        }
    }

    fn tick_eating(&mut self, i: usize) {
        let e = &mut self.entries[i];
        let Some(m) = e.state.meal else { return };
        if self.ticks.wrapping_sub(m.done) as i32 >= 0 {
            e.state.meal = None;
            // Only if it is still there: it may have been thrown away meanwhile.
            if e.state.inventory.get(m.slot) == m.stack
                && let Some(food) = m.stack.item.food()
            {
                if e.state.mode != GameMode::Creative {
                    e.state.inventory.use_one(m.slot);
                }
                e.state.vitals.eat(food);
                let (v, id) = (e.version(), e.handle.entity_id);
                let done = game::ENTITY_FINISH_EATING;
                let frame = self
                    .enc
                    .add(|b| game::entity_event(b, v, id, done))
                    .finish();
                e.handle.outbox.push(frame);
                self.sync(i);
            }
        }
    }

    /// Everything that happens to a player by itself.
    pub fn tick_player(&mut self, i: usize) {
        let s = &self.entries[i].state;
        if s.vitals.dead {
            return;
        }
        self.tick_digging(i);
        self.tick_eating(i);
        // Spread over the ticks, so players do not all come due at once.
        let turn = self.entries[i].handle.entity_id as u32;
        if self.entries[i].state.mode.is_mortal()
            && self.ticks.wrapping_add(turn).is_multiple_of(PERIOD)
        {
            self.look_around(i);
        }
    }

    fn look_around(&mut self, i: usize) {
        let feet = self.entries[i].handle.pose().position();
        let eyes = block_at(&self.world, self.eye(i));
        let at_feet = block_at(&self.world, feet);
        let e = &mut self.entries[i].state;
        let v = &mut e.vitals;

        if let Some(was) = v.was.replace(feet) {
            let moved = (feet[0] - was[0]).hypot(feet[2] - was[2]) as f32;
            // Longer than anyone can run in this time: a respawn or teleport.
            if moved < 10.0 {
                if at_feet.has_water() {
                    v.exhaust(0.01 * moved);
                } else if e.sprinting {
                    v.exhaust(0.1 * moved);
                }
            }
        }
        let mut harm = Vec::new();
        if eyes.has_water() {
            v.breath -= PERIOD as i16;
            if v.breath <= -20 {
                v.breath = 0;
                harm.push((Harm::Drown, 2.0));
            }
        } else {
            v.breath = (v.breath + 4 * PERIOD as i16).min(AIR);
        }
        if at_feet.has_lava() || eyes.has_lava() {
            harm.push((Harm::Lava, 4.0));
        }
        if feet[1] < MIN_Y as f64 - 64.0 {
            harm.push((Harm::Void, 4.0));
        }
        let starving = v.digest(PERIOD);
        if starving > 0.0 {
            harm.push((Harm::Starve, starving));
        }
        let near = |d: [f64; 3]| [feet[0] + d[0], feet[1] + d[1], feet[2] + d[2]];
        let pricked = [
            [0.32, 0.5, 0.0],
            [-0.32, 0.5, 0.0],
            [0.0, 0.5, 0.32],
            [0.0, 0.5, -0.32],
            [0.0, -0.1, 0.0],
        ]
        .into_iter()
        .any(|d| block_at(&self.world, near(d)).block() == block::CACTUS);
        if pricked {
            harm.push((Harm::Cactus, 1.0));
        }
        for (kind, amount) in harm {
            self.hurt(i, kind, amount);
        }
        self.sync(i);
    }

    /// The player landed after falling `distance` blocks.
    pub fn landed(&mut self, i: usize, distance: f32) {
        let feet = self.entries[i].handle.pose().position();
        let ground = block_at(&self.world, [feet[0], feet[1] - 0.2, feet[2]]).block();
        let part = match ground {
            block::SLIME_BLOCK => 0.0,
            block::HAY_BLOCK | block::HONEY_BLOCK => 0.2,
            _ => 1.0,
        };
        let damage = ((distance - SAFE_FALL) * part).ceil();
        if damage > 0.0 {
            self.hurt(i, Harm::Fall, damage);
            self.sync(i);
        }
    }

    pub fn hurt(&mut self, i: usize, kind: Harm, amount: f32) {
        let e = &mut self.entries[i];
        if e.state.vitals.dead || !e.state.mode.is_mortal() {
            return;
        }
        let v = &mut e.state.vitals;
        v.health = (v.health - amount).max(0.0);
        v.exhaust(0.1);
        let dead = v.health <= 0.0;
        let id = e.handle.entity_id;
        self.show_player_and_self(i, |enc, v| {
            let types = v.data.registry("minecraft:damage_type");
            let kind = types.and_then(|r| r.index_of(kind.name())).unwrap_or(0);
            enc.add(|b| game::damage(b, v, id, kind)).finish()
        });
        if dead {
            self.die(i, kind);
        }
    }

    fn die(&mut self, i: usize, kind: Harm) {
        let e = &mut self.entries[i];
        e.state.vitals.dead = true;
        e.state.dig = None;
        e.state.meal = None;
        let items = e.state.inventory.take_all();
        let (id, name) = (e.handle.entity_id, e.handle.name().to_owned());
        let at = e.handle.pose().position();
        self.sync(i);
        for s in items {
            let turn = self.rng.unit() * std::f32::consts::TAU;
            let speed = self.rng.unit() * 0.5;
            let motion = [turn.cos() * speed, 0.2, turn.sin() * speed];
            self.spawn_item(s, [at[0], at[1] + 1.3, at[2]], motion, super::THROW_DELAY);
        }
        let text = json!(kind.message(&name));
        tracing::info!("{}", kind.message(&name));
        self.show_player(i, |enc, v| {
            enc.add(|b| game::entity_event(b, v, id, game::ENTITY_DEATH))
                .finish()
        });
        let e = &self.entries[i];
        let v = e.version();
        let mut line = Vec::new();
        nbt::write_text(&text, &mut line);
        let frame = self
            .enc
            .add(|b| game::death_screen(b, v, id, &line))
            .finish();
        // From here on the player's task may answer a click on "Respawn".
        e.handle.set_dead(true);
        e.handle.outbox.push(frame);
        self.say(&text);
    }

    /// The player's task has put them back at the spawn point.
    pub(super) fn respawned(&mut self, i: usize) {
        let s = &mut self.entries[i].state;
        s.vitals = Vitals::default();
        s.sneaking = false;
        s.sprinting = false;
        self.reappear(i);
        self.welcome(i);
    }
}

/// Further than anyone without special powers can get in one step.
pub fn is_too_fast(from: [f64; 3], to: [f64; 3]) -> bool {
    (0..3).map(|i| (to[i] - from[i]).powi(2)).sum::<f64>() > 100.0
}

/// Whether falling through this block breaks the fall.
pub fn breaks_fall(world: &crate::world::World, feet: [f64; 3]) -> bool {
    let s = world.block(BlockPos::at(feet));
    s.has_fluid() || s.block().climbable() || s.block() == block::COBWEB
}
