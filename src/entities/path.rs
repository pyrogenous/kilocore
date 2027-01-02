//! Ways for mobs: A* over the blocks one can stand on.

use crate::data::{BlockState, SHAPE_ONE, block};
use crate::world::{BlockPos, World};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// Places looked at before the nearest one so far has to do.
const LIMIT: usize = 300;
/// Blocks a mob jumps down on its way.
const DROP: i32 = 3;

fn hurts(s: BlockState) -> bool {
    s.has_lava()
        || matches!(
            s.block(),
            block::FIRE | block::SOUL_FIRE | block::CACTUS | block::SWEET_BERRY_BUSH
        )
}

/// Whether a mob fits through a block. What is not in memory is a wall.
pub fn open(world: &World, p: BlockPos) -> bool {
    world
        .block_in_memory(p)
        .is_some_and(|s| s.shape().is_empty() && !hurts(s))
}

/// Whether one can stand on a block: not on fences, which are higher.
fn floor(world: &World, p: BlockPos) -> bool {
    let Some(s) = world.block_in_memory(p) else {
        return false;
    };
    !hurts(s)
        && (s.has_water() || {
            let tops = s.shape().iter().map(|b| b[4] as f64 / SHAPE_ONE);
            tops.fold(0.0, f64::max) == 1.0
        })
}

/// A place for the feet of something `tall` blocks high.
pub fn stands(world: &World, p: BlockPos, tall: i32) -> bool {
    floor(world, p.offset([0, -1, 0])) && (0..tall).all(|y| open(world, p.offset([0, y, 0])))
}

fn distance(a: BlockPos, b: BlockPos) -> u32 {
    a.x.abs_diff(b.x) + a.y.abs_diff(b.y) + a.z.abs_diff(b.z)
}

/// The steps to `to`, the next one last, or as near as one gets.
pub fn find(world: &World, from: BlockPos, to: BlockPos, tall: i32) -> Vec<BlockPos> {
    let mut came: HashMap<BlockPos, (BlockPos, u32)> = HashMap::new();
    let mut queue = BinaryHeap::new();
    let mut best = (distance(from, to), from);
    came.insert(from, (from, 0));
    let key = |p: BlockPos| (p.x, p.y, p.z);
    queue.push(Reverse((best.0, key(from))));
    while let Some(Reverse((_, (x, y, z)))) = queue.pop() {
        let p = BlockPos::new(x, y, z);
        let left = distance(p, to);
        if left < best.0 {
            best = (left, p);
        }
        if left <= 1 || came.len() > LIMIT {
            break;
        }
        let cost = came[&p].1;
        let headroom = open(world, p.offset([0, tall, 0]));
        for [dx, dz] in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
            let next = p.offset([dx, 0, dz]);
            let up = next.offset([0, 1, 0]);
            let found = if headroom && stands(world, up, tall) {
                Some(up)
            } else if (0..tall).all(|y| open(world, next.offset([0, y, 0]))) {
                (0..=DROP)
                    .map(|d| next.offset([0, -d, 0]))
                    .take_while(|n| open(world, *n))
                    .find(|n| stands(world, *n, tall))
            } else {
                None
            };
            let Some(n) = found else { continue };
            let wet = world.block_in_memory(n).is_some_and(|s| s.has_water());
            let cost = cost + 1 + n.y.abs_diff(p.y) + if wet { 4 } else { 0 };
            if came.get(&n).is_none_or(|c| c.1 > cost) {
                came.insert(n, (p, cost));
                queue.push(Reverse((cost + distance(n, to), key(n))));
            }
        }
    }
    let (mut way, mut p) = (Vec::new(), best.1);
    while p != from {
        way.push(p);
        p = came[&p].0;
    }
    way
}

/// Whether nothing solid is between two points.
pub fn sees(world: &World, a: [f64; 3], b: [f64; 3]) -> bool {
    let d: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
    let steps = (d.iter().map(|c| c * c).sum::<f64>().sqrt() * 2.0).ceil();
    let mut last = None;
    (1..steps as i32).all(|n| {
        let p = BlockPos::at(std::array::from_fn(|i| a[i] + d[i] * n as f64 / steps));
        if last.replace(p) == Some(p) {
            return true;
        }
        world.block_in_memory(p).is_some_and(|s| !s.solid())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn around_a_wall_up_a_step_and_not_into_lava() {
        let w = World::flat();
        let at = |x, z| BlockPos::new(x, -60, z);
        let way = find(&w, at(1, 1), at(5, 1), 2);
        assert_eq!(way.first(), Some(&at(4, 1)));
        assert_eq!(way.len(), 3, "straight");

        for z in -2..=4 {
            for y in -60..-57 {
                w.set(BlockPos::new(3, y, z), block::STONE.state());
            }
        }
        assert!(!sees(&w, [1.5, -58.5, 1.5], [5.5, -58.5, 1.5]));
        let way = find(&w, at(1, 1), at(5, 1), 2);
        assert!(way.iter().any(|p| p.z == 5 || p.z == -3), "{way:?}");

        w.set(at(8, 8), block::STONE.state());
        let way = find(&w, at(7, 8), BlockPos::new(8, -58, 8), 2);
        assert_eq!(way, [BlockPos::new(8, -59, 8)], "on top");

        for (x, z) in [(20, 21), (20, 19), (19, 20), (21, 20)] {
            w.set(at(x, z), block::LAVA.state());
        }
        assert!(find(&w, at(20, 20), at(25, 20), 2).is_empty());
    }
}
