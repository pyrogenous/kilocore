//! Arrows in flight and in the ground.

use super::{Size, step};
use crate::world::{BlockPos, World};

const SIZE: Size = Size {
    half: 0.02,
    height: 0.04,
};
/// An arrow in the ground vanishes after a minute.
const LIFETIME: u16 = 1200;
const LIMIT: usize = 1024;

#[derive(Debug, Clone)]
pub struct Arrow {
    pub id: i32,
    pub pos: [f64; 3],
    pub motion: [f32; 3],
    /// Entity id of who shot it, and their name for the chat line.
    pub owner: i32,
    pub by: String,
    pub by_player: bool,
    /// Half a heart per block and tick of its speed.
    pub damage: f32,
    pub critical: bool,
    /// Someone may pick it up once it lies.
    pub keep: bool,
    pub age: u16,
    pub stuck: bool,
}

#[derive(Default)]
pub struct Arrows(pub Vec<Arrow>);

impl Arrows {
    /// Adds one; returns the id of one that had to go.
    pub fn add(&mut self, a: Arrow) -> Option<i32> {
        let gone = (self.0.len() >= LIMIT).then(|| self.0.remove(0).id);
        self.0.push(a);
        gone
    }
}

impl Arrow {
    /// Flies on for a tick. Returns where it was; `None` when it is over.
    pub fn tick(&mut self, world: &World) -> Option<[f64; 3]> {
        self.age += 1;
        let from = self.pos;
        if self.age > LIFETIME || from[1] < crate::world::MIN_Y as f64 - 64.0 {
            return None;
        }
        if self.stuck {
            // Falls again if the block is gone.
            if self.age.is_multiple_of(20) {
                let near = (0..6).any(|i| {
                    let mut p = from;
                    p[i / 2] += if i % 2 == 0 { 0.1 } else { -0.1 };
                    let s = world.block_in_memory(BlockPos::at(p));
                    s.is_none_or(|s| !s.shape().is_empty())
                });
                self.stuck = near;
            }
            return Some(from);
        }
        let to = std::array::from_fn::<_, 3, _>(|i| from[i] + self.motion[i] as f64);
        if !world.in_memory(BlockPos::at(from).chunk())
            || !world.in_memory(BlockPos::at(to).chunk())
        {
            return Some(from); // waits
        }
        let (pos, hit) = step(world, SIZE, from, self.motion.map(f64::from));
        self.pos = pos;
        if hit.contains(&true) {
            self.stuck = true;
            self.motion = [0.0; 3];
            self.age = 0;
            return Some(from);
        }
        let wet = world
            .block_in_memory(BlockPos::at(pos))
            .is_some_and(|s| s.has_water());
        let drag = if wet { 0.6 } else { 0.99 };
        self.motion = self.motion.map(|c| c * drag);
        self.motion[1] -= 0.05;
        Some(from)
    }
}

/// Where a line enters a box, as a part of its length.
pub fn enters(a: [f64; 3], b: [f64; 3], low: [f64; 3], high: [f64; 3]) -> Option<f64> {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for i in 0..3 {
        let d = b[i] - a[i];
        if d.abs() < 1e-9 {
            if a[i] < low[i] || a[i] > high[i] {
                return None;
            }
            continue;
        }
        let (x, y) = ((low[i] - a[i]) / d, (high[i] - a[i]) / d);
        t0 = t0.max(x.min(y));
        t1 = t1.min(x.max(y));
    }
    (t0 <= t1).then_some(t0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{BlockState, block};

    #[test]
    fn flies_sticks_and_falls_again() {
        let w = World::flat();
        let wall = [-60, -59].map(|y| BlockPos::new(10, y, 0));
        for p in wall {
            w.set(p, block::STONE.state());
        }
        let mut a = Arrow {
            id: 1,
            pos: [0.5, -58.4, 0.5],
            motion: [1.5, 0.05, 0.0],
            owner: 2,
            by: String::new(),
            by_player: true,
            damage: 2.0,
            critical: false,
            keep: true,
            age: 0,
            stuck: false,
        };
        for _ in 0..20 {
            a.tick(&w);
        }
        assert!(a.stuck);
        assert!((a.pos[0] - 9.98).abs() < 0.01, "{:?}", a.pos);
        for p in wall {
            w.set(p, BlockState::AIR);
        }
        for _ in 0..40 {
            a.tick(&w);
        }
        assert!(a.stuck && a.pos[1] < -59.9, "{:?}", a.pos);
        let left = (0..LIFETIME + 2).take_while(|_| a.tick(&w).is_some());
        assert!(left.count() < LIFETIME as usize + 1);
    }

    #[test]
    fn lines_and_boxes() {
        let (low, high) = ([1.0; 3], [2.0; 3]);
        assert_eq!(
            enters([0.0, 1.5, 1.5], [4.0, 1.5, 1.5], low, high),
            Some(0.25)
        );
        assert_eq!(enters([0.0, 1.5, 1.5], [0.5, 1.5, 1.5], low, high), None);
        assert_eq!(enters([0.0, 3.0, 1.5], [4.0, 3.0, 1.5], low, high), None);
    }
}
