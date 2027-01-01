//! Items lying in the world.

use super::{Size, step};
use crate::data::block;
use crate::inventory::ItemStack;
use crate::world::{BlockPos, ChunkPos, World};

const SIZE: Size = Size {
    half: 0.125,
    height: 0.25,
};
/// They vanish after five minutes.
const LIFETIME: u16 = 6000;
/// More than this and the oldest go: a limit on what players can leave behind.
const LIMIT: usize = 4096;
/// Moving items are corrected this often on the clients, which simulate them too.
const SYNC_TICKS: u8 = 20;
/// Items of the same kind this close become one stack.
const MERGE_RANGE: f64 = 0.75;

#[derive(Default)]
pub struct Items {
    pub id: Vec<i32>,
    pub stack: Vec<ItemStack>,
    /// The middle of the item's bottom.
    pub pos: Vec<[f64; 3]>,
    pub motion: Vec<[f32; 3]>,
    age: Vec<u16>,
    /// Ticks until it can be picked up.
    pub delay: Vec<u8>,
    /// Lies still: skipped until a block near it changes.
    resting: Vec<bool>,
    sync: Vec<u8>,
    /// Where clients were last told it is.
    pub known: Vec<[f64; 3]>,
    clock: u32,
}

/// An item as it is kept on disk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedItem {
    pub stack: ItemStack,
    pub pos: [f64; 3],
    pub age: u16,
}

/// Items that lie still are looked at only this often.
const REST_TICKS: u16 = 20;

pub fn chunk_of(p: [f64; 3]) -> ChunkPos {
    BlockPos::at(p).chunk()
}

/// What a tick did, by index; the indices are valid until the next change.
#[derive(Default)]
pub struct Ticked {
    /// To be sent again: moved on, came to rest or changed size.
    pub moved: Vec<usize>,
    pub resized: Vec<usize>,
    /// Gone: too old, fallen out of the world, burnt or merged. In descending order.
    pub gone: Vec<usize>,
}

impl Items {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    /// Adds an item. Returns the id of one that had to go to make room.
    pub fn spawn(
        &mut self,
        id: i32,
        stack: ItemStack,
        pos: [f64; 3],
        motion: [f32; 3],
        delay: u8,
    ) -> Option<i32> {
        let oldest = (self.len() >= LIMIT)
            .then(|| (0..self.len()).max_by_key(|&i| self.age[i]))
            .flatten();
        let removed = oldest.map(|i| {
            let id = self.id[i];
            self.remove(i);
            id
        });
        self.id.push(id);
        self.stack.push(stack);
        self.pos.push(pos);
        self.motion.push(motion);
        self.age.push(0);
        self.delay.push(delay);
        self.resting.push(false);
        self.sync.push(0);
        self.known.push(pos);
        removed
    }

    pub fn saved(&self) -> Vec<SavedItem> {
        (0..self.len())
            .map(|i| SavedItem {
                stack: self.stack[i],
                pos: self.pos[i],
                age: self.age[i],
            })
            .collect()
    }

    /// Puts back an item that was saved.
    pub fn restore(&mut self, id: i32, item: SavedItem) {
        self.spawn(id, item.stack, item.pos, [0.0; 3], 0);
        if let Some(age) = self.age.last_mut() {
            *age = item.age;
        }
    }

    /// The last item takes the index of the removed one.
    pub fn remove(&mut self, i: usize) {
        self.id.swap_remove(i);
        self.stack.swap_remove(i);
        self.pos.swap_remove(i);
        self.motion.swap_remove(i);
        self.age.swap_remove(i);
        self.delay.swap_remove(i);
        self.resting.swap_remove(i);
        self.sync.swap_remove(i);
        self.known.swap_remove(i);
    }

    pub fn shrink(&mut self) {
        if self.len() == 0 {
            *self = Self::default();
        }
    }

    /// Lets items near a changed block move again.
    pub fn wake(&mut self, at: BlockPos) {
        let middle = [at.x, at.y, at.z].map(|c| c as f64 + 0.5);
        for (rest, p) in self.resting.iter_mut().zip(&self.pos) {
            if *rest && (0..3).all(|i| (p[i] - middle[i]).abs() < 2.0) {
                *rest = false;
            }
        }
    }

    /// Where items are that do not lie still.
    pub fn moving(&self) -> impl Iterator<Item = [f64; 3]> {
        let all = self.pos.iter().zip(&self.resting);
        all.filter(|(_, resting)| !**resting).map(|(pos, _)| *pos)
    }

    /// Moves everything by one tick. Items in chunks where `active` is false wait.
    pub fn tick(&mut self, world: &World, active: impl Fn(ChunkPos) -> bool) -> Ticked {
        let mut out = Ticked::default();
        self.clock = self.clock.wrapping_add(1);
        let look = self.clock.is_multiple_of(REST_TICKS as u32);
        for i in 0..self.len() {
            // Most items lie still: this is all they cost.
            let still = self.resting[i] && self.delay[i] == 0;
            if still && !look || !active(chunk_of(self.pos[i])) {
                continue;
            }
            self.age[i] += if still { REST_TICKS } else { 1 };
            self.delay[i] = self.delay[i].saturating_sub(1);
            if self.age[i] >= LIFETIME {
                out.gone.push(i);
                continue;
            }
            if self.resting[i] || !world.in_memory(chunk_of(self.pos[i])) {
                continue;
            }
            if !self.fall(world, i) {
                out.gone.push(i);
                continue;
            }
            self.sync[i] += 1;
            if self.resting[i] || self.sync[i] >= SYNC_TICKS {
                self.sync[i] = 0;
                out.moved.push(i);
            }
            if self.resting[i] {
                self.merge(i, &mut out);
            }
        }
        out.gone.sort_unstable_by(|a, b| b.cmp(a));
        out.gone.dedup();
        out.moved.retain(|i| !out.gone.contains(i));
        out.resized.retain(|i| !out.gone.contains(i));
        out
    }

    /// One tick of falling and sliding. False if that was the end of it.
    fn fall(&mut self, world: &World, i: usize) -> bool {
        let mut m = self.motion[i];
        let inside = world.block(BlockPos::at(self.pos[i]));
        if inside.has_lava() {
            return false;
        }
        if inside.has_water() {
            // Slows down and drifts up slowly.
            m = [
                m[0] * 0.99,
                m[1] + if m[1] < 0.06 { 5e-4 } else { 0.0 },
                m[2] * 0.99,
            ];
        } else {
            m[1] -= 0.04;
        }
        let (pos, hit) = step(world, SIZE, self.pos[i], m.map(f64::from));
        let ground = hit[1] && m[1] < 0.0;
        for (axis, hit) in hit.into_iter().enumerate() {
            if hit {
                m[axis] = 0.0;
            }
        }
        let mut drag = 0.98;
        if ground {
            let below = world.block(BlockPos::at([pos[0], pos[1] - 0.5, pos[2]]));
            let ice = [block::ICE, block::PACKED_ICE].contains(&below.block());
            drag *= if ice { 0.98 } else { 0.6 };
        }
        m = [m[0] * drag, m[1] * 0.98, m[2] * drag];
        let still = ground && m[0].abs() < 0.003 && m[2].abs() < 0.003;
        self.resting[i] = still;
        self.motion[i] = if still { [0.0; 3] } else { m };
        self.pos[i] = pos;
        pos[1] > crate::world::MIN_Y as f64 - 64.0
    }

    /// Joins an item that came to rest with others of its kind around it.
    fn merge(&mut self, i: usize, out: &mut Ticked) {
        for j in 0..self.len() {
            if self.stack[i].count >= self.stack[i].item.max_stack() {
                return;
            }
            let near = (0..3).all(|a| (self.pos[i][a] - self.pos[j][a]).abs() < MERGE_RANGE);
            if i == j || !near || !self.resting[j] || out.gone.contains(&j) {
                continue;
            }
            let mut other = self.stack[j];
            if other.stacks_with(self.stack[i]) {
                self.stack[i].fill(&mut other, u8::MAX);
                self.stack[j] = other;
                self.age[i] = self.age[i].min(self.age[j]);
                self.delay[i] = self.delay[i].max(self.delay[j]);
                out.resized.push(i);
                if other.is_empty() {
                    out.gone.push(j);
                } else {
                    out.resized.push(j);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::item;

    fn stone(n: u8) -> ItemStack {
        ItemStack::new(item::STONE, n)
    }

    fn run(items: &mut Items, w: &World, ticks: u32) -> Vec<i32> {
        let mut gone = Vec::new();
        for _ in 0..ticks {
            for i in items.tick(w, |_| true).gone {
                gone.push(items.id[i]);
                items.remove(i);
            }
        }
        gone
    }

    #[test]
    fn falls_rests_and_vanishes() {
        let w = World::flat();
        let mut items = Items::default();
        items.spawn(1, stone(1), [0.5, -55.0, 0.5], [0.2, 0.0, 0.0], 10);
        run(&mut items, &w, 100);
        assert!(items.resting[0]);
        assert_eq!((items.pos[0][1], items.delay[0]), (-60.0, 0));
        assert!((2.0..5.0).contains(&items.pos[0][0]), "{:?}", items.pos[0]);

        // Without ground it goes on falling, until the world ends.
        let under = BlockPos::at(items.pos[0]);
        for y in 1..=4 {
            w.set(under.offset([0, -y, 0]), Default::default());
        }
        run(&mut items, &w, 3);
        assert!(items.resting[0], "not woken yet");
        items.wake(under.offset([0, -1, 0]));
        assert_eq!(run(&mut items, &w, 200), [1]);

        items.spawn(2, stone(1), [8.5, -60.0, 0.5], [0.0; 3], 0);
        assert!(run(&mut items, &w, LIFETIME as u32 - 40).is_empty());
        assert_eq!(run(&mut items, &w, 60), [2]);
    }

    #[test]
    fn waits_where_nobody_is_and_burns_in_lava() {
        let w = World::flat();
        let mut items = Items::default();
        items.spawn(1, stone(1), [0.5, -50.0, 0.5], [0.0; 3], 0);
        for _ in 0..10_000 {
            assert!(items.tick(&w, |_| false).gone.is_empty());
        }
        assert_eq!(items.pos[0][1], -50.0);
        w.set(BlockPos::new(0, -60, 0), block::LAVA.state());
        assert_eq!(run(&mut items, &w, 60), [1]);
    }

    #[test]
    fn same_items_merge() {
        let w = World::flat();
        let mut items = Items::default();
        for (id, n, x) in [(1, 40, 0.5), (2, 40, 0.7), (3, 1, 5.5)] {
            items.spawn(id, stone(n), [x, -60.0, 0.5], [0.0; 3], 0);
        }
        items.spawn(
            4,
            ItemStack::new(item::DIRT, 1),
            [0.5; 3].map(|c| c),
            [0.0; 3],
            0,
        );
        items.pos[3] = [0.6, -60.0, 0.5];
        run(&mut items, &w, 5);
        let mut left: Vec<_> = items.stack.iter().map(|s| (s.item, s.count)).collect();
        left.sort();
        assert_eq!(
            left,
            [
                (item::STONE, 1),
                (item::STONE, 16),
                (item::STONE, 64),
                (item::DIRT, 1)
            ]
        );
    }

    #[test]
    fn the_number_is_limited() {
        let mut items = Items::default();
        for id in 0..LIMIT as i32 {
            assert_eq!(items.spawn(id, stone(1), [0.0; 3], [0.0; 3], 0), None);
        }
        items.age[7] = 50;
        assert_eq!(items.spawn(-1, stone(1), [0.0; 3], [0.0; 3], 0), Some(7));
        assert_eq!(items.len(), LIMIT);
    }
}
