//! Breaking blocks: how long it takes, what drops, and what falls with them.

use super::windows::packed;
use super::{emptied, in_reach, other_half, place};
use crate::data::{BlockState, Place};
use crate::inventory::{ItemStack, Menu};
use crate::net::game::{self, DigStep};
use crate::net::play::GameMode;
use crate::players::Hub;
use crate::world::{BlockPos, menu_of};

/// A client that says it is done may be this far ahead of the server.
const TOLERANCE: f32 = 0.7;
/// Blocks that can break in a row because their support went away.
const MAX_CHAIN: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dig {
    pos: BlockPos,
    started: u32,
    /// Crack stage the others see.
    stage: u8,
    /// The client is done but was too fast: the block breaks when its time is up.
    finishing: bool,
}

impl Hub {
    pub(super) fn dig(&mut self, i: usize, step: DigStep, pos: BlockPos, seq: i32) {
        let mode = self.entries[i].state.mode;
        let allowed = self.features.building
            && matches!(mode, GameMode::Survival | GameMode::Creative)
            && in_reach(self.eye(i), pos, mode);
        match step {
            DigStep::Abort => self.stop_digging(i),
            _ if !allowed => self.resend(i, pos),
            DigStep::Start => {
                self.stop_digging(i);
                let state = self.world.block(pos);
                let speed = self.dig_speed(i, state);
                if mode == GameMode::Creative || speed >= 1.0 {
                    self.break_block(i, pos);
                } else if !state.is_air() {
                    self.entries[i].state.dig = Some(Dig {
                        pos,
                        started: self.ticks,
                        stage: u8::MAX,
                        finishing: false,
                    });
                }
            }
            DigStep::Finish => match self.entries[i].state.dig {
                Some(d) if d.pos == pos => {
                    if self.progress(i, d) >= TOLERANCE {
                        self.stop_digging(i);
                        self.break_block(i, pos);
                    } else if let Some(d) = &mut self.entries[i].state.dig {
                        d.finishing = true;
                    }
                }
                _ => self.resend(i, pos),
            },
        }
        self.acknowledge(i, seq);
    }

    /// Part of the block that is dug away, 1 when it breaks.
    fn progress(&self, i: usize, d: Dig) -> f32 {
        let ticks = self.ticks.wrapping_sub(d.started) + 1;
        self.dig_speed(i, self.world.block(d.pos)) * ticks as f32
    }

    /// Part of a block dug per tick, by vanilla's formula.
    fn dig_speed(&self, i: usize, state: BlockState) -> f32 {
        let e = &self.entries[i];
        let block = state.block();
        let hardness = block.hardness();
        if hardness < 0.0 || state.is_air() {
            return 0.0;
        }
        let inv = &e.state.inventory;
        let (mut speed, correct) = inv.get(inv.hand(false)).item.digs(block);
        if super::block_at(&self.world, self.eye(i)).has_water() {
            speed /= 5.0;
        }
        if !e.handle.pose().on_ground {
            speed /= 5.0;
        }
        speed / hardness / if correct { 30.0 } else { 100.0 }
    }

    fn stop_digging(&mut self, i: usize) {
        if let Some(d) = self.entries[i].state.dig.take()
            && d.stage <= 9
        {
            self.show_cracks(i, d.pos, u8::MAX);
        }
    }

    fn show_cracks(&mut self, i: usize, pos: BlockPos, stage: u8) {
        let id = self.entries[i].handle.entity_id;
        self.show_block(pos, Some(id), |enc, v| {
            enc.add(|b| game::block_cracks(b, v, id, pos, stage))
                .finish()
        });
    }

    /// Goes on digging: cracks for the others, and blocks that are due.
    pub(super) fn tick_digging(&mut self, i: usize) {
        let Some(d) = self.entries[i].state.dig else {
            return;
        };
        let progress = self.progress(i, d);
        if self.world.block(d.pos).is_air() {
            self.stop_digging(i);
        } else if d.finishing && progress >= 1.0 {
            self.stop_digging(i);
            self.break_block(i, d.pos);
            self.sync(i);
        } else {
            let stage = (progress * 10.0).min(9.0) as u8;
            if stage != d.stage {
                if let Some(d) = &mut self.entries[i].state.dig {
                    d.stage = stage;
                }
                self.show_cracks(i, d.pos, stage);
            }
        }
    }

    /// A player breaks a block.
    fn break_block(&mut self, i: usize, pos: BlockPos) {
        let state = self.world.block(pos);
        let mode = self.entries[i].state.mode;
        if state.is_air() || state.has_fluid() && emptied(state) == BlockState::AIR {
            return self.resend(i, pos); // nothing there, or water itself
        }
        if mode != GameMode::Creative && state.block().hardness() < 0.0 {
            return self.resend(i, pos);
        }
        let s = &mut self.entries[i].state;
        let hand = s.inventory.hand(false);
        let tool = s.inventory.get(hand).item;
        let drops = mode == GameMode::Survival && tool.digs(state.block()).1;
        if mode == GameMode::Survival {
            if state.block().hardness() > 0.0 {
                s.inventory.wear_out(hand, tool.dig_damage());
            }
            s.vitals.exhaust(0.005);
        }
        let id = self.entries[i].handle.entity_id;
        self.remove_block(pos, state, Some(id), drops.then_some(tool));
        self.update_around(pos);
    }

    /// Takes a block away together with its other half. `tool`: what it drops for.
    fn remove_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        by: Option<i32>,
        tool: Option<crate::data::ItemId>,
    ) {
        self.show_block(pos, by, |enc, v| {
            enc.add(|b| game::block_break_effect(b, v, pos, state))
                .finish()
        });
        // A shulker box takes along what is in it.
        let shulker = menu_of(state.block()) == Some(Menu::Shulker);
        let inside = self.world.contents(pos).filter(|_| shulker);
        self.change(pos, emptied(state));
        if let Some(inside) = inside {
            let item = ItemStack::new(state.block().item(), 1);
            return self.pop(pos, packed(item, &inside));
        }
        let mut parts = vec![(pos, state)];
        if let Some(step) = other_half(state) {
            let half = pos.offset(step);
            let other = self.world.block(half);
            if other.block() == state.block() && other_half(other) == Some(step.map(|c| -c)) {
                self.change(half, emptied(other));
                self.update_around(half);
                // Both halves of a plant list the drops; of a door or bed only one.
                if state.block().place() != Place::DoublePlant {
                    parts.push((half, other));
                }
            }
        }
        for (at, state) in parts {
            for s in tool.map_or(Vec::new(), |t| self.roll_drops(state, t)) {
                self.pop(at, s);
            }
        }
    }

    /// An explosion breaks a block, which drops something with the given chance.
    pub(super) fn blast(&mut self, pos: BlockPos, chance: f32) {
        let state = self.world.block(pos);
        if state.is_air() {
            return; // went with its other half
        }
        let drops = self.rng.unit() < chance;
        // As if dug with the best tool.
        let tool = drops.then_some(crate::data::item::NETHERITE_PICKAXE);
        self.remove_block(pos, state, None, tool);
        self.update_around(pos);
    }

    fn roll_drops(&mut self, state: BlockState, tool: crate::data::ItemId) -> Vec<ItemStack> {
        let mut out = Vec::new();
        let mut taken = false;
        for d in state.drops(tool) {
            // Of each group of alternatives the first whose chance comes up.
            if !taken && self.rng.next() as u16 <= d.chance {
                taken = true;
                let mut n = d.min as u32 + self.rng.next() % (d.max - d.min + 1) as u32;
                for _ in 0..d.extra {
                    n += (self.rng.next() as u8 <= d.extra_chance) as u32;
                }
                out.push(ItemStack::new(d.item, n.min(255) as u8));
            }
            if d.last {
                taken = false;
            }
        }
        out.retain(|s| !s.is_empty());
        out
    }

    /// Looks at the neighbours of a changed block: fences and stairs take a new shape,
    /// plants, torches and doors that lost their support break.
    pub(super) fn update_around(&mut self, pos: BlockPos) {
        let mut queue = vec![pos];
        let mut at = 0;
        while at < queue.len().min(MAX_CHAIN) {
            for p in queue[at].neighbours() {
                let state = self.world.block(p);
                if state.is_air() {
                    continue;
                }
                if !place::survives(&self.world, p, state) {
                    self.remove_block(p, state, None, Some(crate::data::ItemId(0)));
                    queue.push(p);
                    continue;
                }
                let joined = place::join(&self.world, p, state);
                if joined != state {
                    self.change(p, joined);
                }
            }
            at += 1;
        }
    }
}
