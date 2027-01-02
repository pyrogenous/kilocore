//! The rules of the game, run by the hub: what a player's actions do to the world and
//! to the player.
//!
//! Every file adds to [`Hub`], which owns the state, so a rule can change blocks, items
//! and players without locks or messages. Redstone, weather and more commands will be
//! further files here.

mod combat;
mod dig;
mod machines;
mod mobs;
mod place;
pub mod survival;
mod windows;

use crate::data::{BlockState, ItemId};
use crate::inventory::{Inventory, ItemStack};
use crate::net::game::{self, Action};
use crate::net::play::{self as pkt, GameMode};
use crate::players::Hub;
use crate::world::{BlockPos, World};
use combat::Raised;
use dig::Dig;
use survival::Meal;
pub use survival::Vitals;
use windows::Window;

/// Ticks before a thrown item can be picked up, by its owner too.
const THROW_DELAY: u8 = 40;
const DROP_DELAY: u8 = 10;
/// Creative players make items out of nothing: this many throws in a row, then one per
/// second, as in vanilla.
const FREE_THROWS: u32 = 74;
const THROW_TICKS: u32 = 20;

/// What the rules know about a player, next to what the hub needs to show them.
pub struct State {
    pub mode: GameMode,
    pub inventory: Inventory,
    pub vitals: Vitals,
    dig: Option<Dig>,
    meal: Option<Meal>,
    sneaking: bool,
    sprinting: bool,
    /// The tick at which all free throws are available again.
    throws_until: u32,
    /// Equipment the others were last told about.
    shown: [ItemStack; 6],
    /// What they keep in ender chests; empty if nothing.
    pub ender: Vec<ItemStack>,
    pub window: Option<Window>,
    last_window: u8,
    /// The tick of the last blow, or whatever else makes the next one weaker.
    swung: u32,
    raised: Option<Raised>,
    /// The tick and damage of the last hit that counted.
    hit: (u32, f32),
}

impl State {
    pub fn new(mode: GameMode) -> Self {
        Self {
            mode,
            inventory: Inventory::default(),
            vitals: Vitals::default(),
            dig: None,
            meal: None,
            sneaking: false,
            sprinting: false,
            throws_until: 0,
            shown: Default::default(),
            ender: Vec::new(),
            window: None,
            last_window: 0,
            swung: 0,
            raised: None,
            hit: (0, 0.0),
        }
    }

    /// Slot numbers of [`Inventory::equipment`] that hold something.
    pub fn worn(&self) -> Vec<(u8, ItemStack)> {
        let all = self.shown.iter().enumerate();
        all.filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| (i as u8, *s))
            .collect()
    }
}

/// Look direction as a unit vector.
fn direction(yaw: f32, pitch: f32) -> [f32; 3] {
    let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
    [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ]
}

/// Whether a block is close enough to touch, with the block of tolerance that vanilla
/// allows for delay.
pub fn in_reach(eye: [f64; 3], pos: BlockPos, mode: GameMode) -> bool {
    let reach = if mode == GameMode::Creative { 5.0 } else { 4.5 } + 1.0;
    let corner = [pos.x, pos.y, pos.z].map(f64::from);
    let distance = (0..3).map(|i| {
        let d = eye[i] - eye[i].clamp(corner[i], corner[i] + 1.0);
        d * d
    });
    distance.sum::<f64>() < reach * reach
}

/// The other half of a door, bed or tall plant.
fn other_half(state: BlockState) -> Option<[i32; 3]> {
    use crate::data::{Place, Prop, Value};
    match state.block().place() {
        Place::Door | Place::DoublePlant => Some(match state.get(Prop::Half)? {
            Value::Lower => [0, 1, 0],
            _ => [0, -1, 0],
        }),
        Place::Bed => {
            let towards = place::step_of(state.get(Prop::Facing)?);
            Some(match state.get(Prop::Part)? {
                Value::Foot => towards,
                _ => towards.map(|c| -c),
            })
        }
        _ => None,
    }
}

impl Hub {
    /// Tells a player who just came in, or back to life, all about themselves.
    pub fn welcome(&mut self, i: usize) {
        let e = &mut self.entries[i];
        let (v, id) = (e.version(), e.handle.entity_id);
        let s = &mut e.state;
        s.vitals.forget_sent();
        let (mode, inv) = (s.mode, &s.inventory);
        let recipes = self.features.crafting || self.features.containers;
        let level = game::ENTITY_OPERATOR_0 + if e.handle.is_operator() { 2 } else { 0 };
        let frame = self
            .enc
            .add(|b| game::abilities(b, v, mode))
            .add(|b| game::entity_event(b, v, id, level))
            .add(|b| game::select_slot(b, v, inv.selected()))
            .add(|b| game::window_items(b, v, 0, inv.slots(), inv.carried()))
            .finish();
        e.handle.outbox.push(frame);
        if recipes {
            let frame = self.enc.add(|b| game::recipe_items(b, v)).finish();
            e.handle.outbox.push(frame);
        }
        self.send_time(i);
        self.sync(i);
    }

    pub fn act(&mut self, i: usize, action: Action) {
        let state = &mut self.entries[i].state;
        if state.vitals.dead {
            if action == Action::Respawn {
                self.respawned(i);
            }
            return;
        }
        let creative = state.mode == GameMode::Creative;
        let v = self.entries[i].version();
        let state = &mut self.entries[i].state;
        match action {
            Action::Dig { step, pos, seq } => self.dig(i, step, pos, seq),
            Action::UseOn(u) => self.use_on(i, u),
            Action::Use { off, seq } => {
                if !self.raise(i, off) {
                    self.start_eating(i, off);
                }
                self.acknowledge(i, seq);
            }
            Action::Release => {
                state.meal = None;
                self.lower(i, true);
            }
            Action::Attack(id) => self.attack(i, id),
            Action::Interact { id, off } => self.treat(i, id, off),
            Action::Drop { all } => {
                if state.mode != GameMode::Spectator {
                    let hand = state.inventory.hand(false);
                    let mut s = state.inventory.get(hand);
                    let thrown = s.split(if all { u8::MAX } else { 1 });
                    state.inventory.set(hand, s);
                    // The client took it out of its own copy already.
                    state.inventory.take_dirty().for_each(drop);
                    self.throw(i, [thrown]);
                }
            }
            Action::SwapHands => {
                state.meal = None;
                if state.mode != GameMode::Spectator {
                    state.inventory.swap_hands();
                }
                self.lower(i, false);
            }
            Action::Select(slot) => {
                state.meal = None;
                state.swung = self.ticks;
                state.inventory.select(slot);
                self.lower(i, false);
            }
            Action::Click(c) => {
                if c.window != 0 {
                    self.click_window(i, &c);
                } else if state.mode != GameMode::Spectator && state.window.is_none() {
                    let crafts = self.features.crafting;
                    let done = state.inventory.click(&c, None, creative, crafts);
                    self.throw(i, done.thrown);
                    if done.wrong {
                        self.send_inventory(i);
                    } else if let Some((slot, s)) = done.result {
                        self.enc.add(|b| game::set_slot(b, v, 0, slot, s));
                        self.entries[i].handle.outbox.push(self.enc.finish());
                    }
                }
            }
            Action::Creative { slot, stack } if creative => match usize::try_from(slot) {
                Ok(slot @ 1..=45) => {
                    state.inventory.set(slot, stack);
                    state.inventory.take_dirty().for_each(drop);
                }
                Ok(_) => {}
                Err(_) if !stack.is_empty() => self.throw(i, [stack]),
                Err(_) => {}
            },
            Action::Creative { .. } => self.send_inventory(i),
            Action::CloseWindow if state.window.is_some() => self.close_window(i),
            Action::CloseWindow => {
                let loose = state.inventory.close();
                self.throw(i, loose);
            }
            Action::Pick(pos) => {
                let eye = self.eye(i);
                let mode = self.entries[i].state.mode;
                if in_reach(eye, pos, mode) {
                    let item = self.world.block(pos).block().item();
                    self.pick(i, item, creative);
                }
            }
            Action::Swing { off } => {
                state.swung = self.ticks;
                let id = self.entries[i].handle.entity_id;
                self.show_player(i, |enc, v| enc.add(|b| game::swing(b, v, id, off)).finish());
            }
            Action::Sneak(on) => state.sneaking = on,
            Action::Sprint(on) => state.sprinting = on,
            Action::SetMode(mode) => {
                if self.entries[i].handle.is_operator() {
                    self.set_mode(i, mode);
                }
            }
            Action::Respawn => {}
        }
        self.sync(i);
    }

    fn pick(&mut self, i: usize, item: ItemId, creative: bool) {
        if item.0 == 0 {
            return;
        }
        let e = &mut self.entries[i];
        e.state.inventory.pick(item, creative);
        let (v, index) = (e.version(), e.state.inventory.selected());
        let frame = self.enc.add(|b| game::select_slot(b, v, index)).finish();
        e.handle.outbox.push(frame);
    }

    /// Sends the client what changed in its inventory and health, and everyone else
    /// what they see of it.
    pub fn sync(&mut self, i: usize) {
        let e = &mut self.entries[i];
        let v = e.version();
        if e.state.inventory.is_dirty() {
            for (slot, s) in e.state.inventory.take_dirty() {
                self.enc.add(|b| game::set_slot(b, v, 0, slot, s));
            }
            e.handle.outbox.push(self.enc.finish());
        }
        if let Some((health, food, saturation)) = e.state.vitals.changed() {
            let frame = self
                .enc
                .add(|b| game::health(b, v, health, food, saturation))
                .finish();
            e.handle.outbox.push(frame);
        }
        let now = e.state.inventory.equipment();
        if now != e.state.shown {
            let changed: Vec<(u8, ItemStack)> = (0..6)
                .filter(|&s| now[s] != e.state.shown[s])
                .map(|s| (s as u8, now[s]))
                .collect();
            e.state.shown = now;
            let id = e.handle.entity_id;
            self.show_player(i, |enc, v| {
                enc.add(|b| game::equipment(b, v, id, &changed)).finish()
            });
        }
    }

    fn send_inventory(&mut self, i: usize) {
        let e = &self.entries[i];
        let (v, inv) = (e.version(), &e.state.inventory);
        let frame = self
            .enc
            .add(|b| game::window_items(b, v, 0, inv.slots(), inv.carried()))
            .finish();
        e.handle.outbox.push(frame);
    }

    pub fn set_mode(&mut self, i: usize, mode: GameMode) {
        if self.entries[i].state.mode == mode {
            return;
        }
        self.shut_window(i);
        let e = &mut self.entries[i];
        e.state.mode = mode;
        e.state.dig = None;
        e.state.meal = None;
        e.handle.set_game_mode(mode);
        e.info = Default::default();
        let (v, uuid) = (e.version(), e.handle.uuid());
        let frame = self
            .enc
            .add(|b| pkt::game_event(b, v, game::EVENT_GAME_MODE, mode as u8 as f32))
            .add(|b| game::abilities(b, v, mode))
            .finish();
        e.handle.outbox.push(frame);
        self.broadcast(|enc, v| {
            enc.add(|b| game::player_info_mode(b, v, uuid, mode))
                .finish()
        });
    }

    /// `/gamemode`, checked for permission by the caller. Returns the answer.
    pub fn gamemode_command(
        &mut self,
        from: usize,
        mode: GameMode,
        target: Option<&str>,
    ) -> String {
        let i = match target {
            None => from,
            Some(name) => match self.find(name) {
                Some(i) => i,
                None => return format!("No player called {name} is online."),
            },
        };
        self.set_mode(i, mode);
        if i == from {
            return format!("Your game mode is now {}.", mode.name());
        }
        let text = format!("Your game mode is now {}.", mode.name());
        self.tell(i, &text);
        format!(
            "The game mode of {} is now {}.",
            self.entries[i].handle.name(),
            mode.name()
        )
    }

    fn eye(&self, i: usize) -> [f64; 3] {
        let mut p = self.entries[i].handle.pose().position();
        p[1] += if self.entries[i].state.sneaking {
            1.27
        } else {
            1.62
        };
        p
    }

    /// Throws items the way the player looks.
    fn throw(&mut self, i: usize, items: impl IntoIterator<Item = ItemStack>) {
        let mut items: Vec<_> = items.into_iter().filter(|s| !s.is_empty()).collect();
        let s = &mut self.entries[i].state;
        if !self.features.item_drops && !items.is_empty() {
            // Nothing can lie on the ground, so nothing leaves the inventory.
            if s.mode != GameMode::Creative {
                items.iter_mut().for_each(|item| s.inventory.add(item));
            }
            return self.send_inventory(i);
        }
        if s.mode == GameMode::Creative && !items.is_empty() {
            let until = s.throws_until.max(self.ticks) + THROW_TICKS;
            if until > self.ticks + FREE_THROWS * THROW_TICKS {
                items.clear();
            } else {
                s.throws_until = until;
            }
        }
        let mut from = self.eye(i);
        from[1] -= 0.3;
        let pose = self.entries[i].handle.pose();
        let look = direction(pkt::degrees(pose.yaw), pkt::degrees(pose.pitch));
        for s in items {
            let spread = self.rng.unit() * 0.02;
            let turn = self.rng.unit() * std::f32::consts::TAU;
            let motion = [
                look[0] * 0.3 + turn.cos() * spread,
                look[1] * 0.3 + 0.1 + (self.rng.unit() - self.rng.unit()) * 0.1,
                look[2] * 0.3 + turn.sin() * spread,
            ];
            self.spawn_item(s, from, motion, THROW_DELAY);
        }
    }

    /// Items that come out of a block.
    fn pop(&mut self, pos: BlockPos, s: ItemStack) {
        let mut place = |c: i32| c as f64 + 0.25 + self.rng.unit() as f64 * 0.5;
        let at = [place(pos.x), place(pos.y) - 0.125, place(pos.z)];
        let motion = [
            self.rng.unit() * 0.2 - 0.1,
            0.2,
            self.rng.unit() * 0.2 - 0.1,
        ];
        self.spawn_item(s, at, motion, DROP_DELAY);
    }

    fn acknowledge(&mut self, i: usize, seq: i32) {
        let e = &self.entries[i];
        let v = e.version();
        let frame = self
            .enc
            .add(|b| game::block_changed_ack(b, v, seq))
            .finish();
        e.handle.outbox.push(frame);
    }

    /// Shows the player's client what a block really is.
    fn resend(&mut self, i: usize, pos: BlockPos) {
        let e = &self.entries[i];
        let (v, state) = (e.version(), self.world.block(pos));
        let frame = self
            .enc
            .add(|b| game::block_update(b, v, pos, state))
            .finish();
        e.handle.outbox.push(frame);
    }

    /// Changes one block for everyone who sees it.
    pub fn change(&mut self, pos: BlockPos, state: BlockState) {
        let was = self.world.block(pos);
        if was.block() != state.block() && was.block().entity().is_some() {
            self.spill(pos, was);
        }
        if self.world.set(pos, state).is_none_or(|old| old == state) {
            return;
        }
        self.items.wake(pos);
        self.show_block(pos, None, |enc, v| {
            enc.add(|b| game::block_update(b, v, pos, state)).finish()
        });
    }
}

/// What is left where a block was: its water, or air.
fn emptied(state: BlockState) -> BlockState {
    use crate::data::{Prop, block};
    if state.has_water() && state.get(Prop::Waterlogged).is_some() {
        block::WATER.state()
    } else {
        BlockState::AIR
    }
}

/// The block at a player's feet or eyes, for water, lava and ladders.
pub fn block_at(world: &World, p: [f64; 3]) -> BlockState {
    // Without the chunk there is nothing to drown in for a moment.
    world
        .block_in_memory(BlockPos::at(p))
        .unwrap_or(BlockState::AIR)
}

#[cfg(test)]
mod tests;
