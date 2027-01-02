//! Things in the world that are not players.
//!
//! Items, the most numerous kind, keep their data as a structure of arrays, so a tick walks tightly packed
//! memory and only over what moves. All of them share [`step`] for movement.

pub mod arrows;
mod items;
pub mod mobs;
pub mod path;

pub use items::{Items, SavedItem, chunk_of};

use crate::world::{BlockPos, World};

/// Half the width of a box, and its height.
#[derive(Debug, Clone, Copy)]
pub struct Size {
    pub half: f64,
    pub height: f64,
}

pub const PLAYER: Size = Size {
    half: 0.3,
    height: 1.8,
};

/// Calls `f` with the collision boxes, as (from, to), of blocks near a box.
fn boxes(world: &World, from: [f64; 3], to: [f64; 3], mut f: impl FnMut([f64; 3], [f64; 3])) {
    use crate::data::SHAPE_ONE;
    let (a, b) = (BlockPos::at(from), BlockPos::at(to));
    // Fences reach into the block above them.
    for y in a.y - 1..=b.y {
        for z in a.z..=b.z {
            for x in a.x..=b.x {
                let at = [x as f64, y as f64, z as f64];
                for s in world.block(BlockPos::new(x, y, z)).shape() {
                    let corner =
                        |o: usize| std::array::from_fn(|i| at[i] + s[o + i] as f64 / SHAPE_ONE);
                    f(corner(0), corner(3));
                }
            }
        }
    }
}

/// Moves a box through the world, one axis after the other, stopping at blocks. Returns
/// the new position of its feet and which axes were stopped.
pub fn step(
    world: &World,
    size: Size,
    mut pos: [f64; 3],
    motion: [f64; 3],
) -> ([f64; 3], [bool; 3]) {
    let mut hit = [false; 3];
    for axis in [1, 0, 2] {
        let want = motion[axis];
        if want == 0.0 {
            continue;
        }
        let low = [pos[0] - size.half, pos[1], pos[2] - size.half];
        let high = [pos[0] + size.half, pos[1] + size.height, pos[2] + size.half];
        let (mut from, mut to) = (low, high);
        from[axis] += want.min(0.0);
        to[axis] += want.max(0.0);
        let mut can = want;
        boxes(world, from, to, |a, b| {
            let others = (0..3).filter(|i| *i != axis);
            if others
                .into_iter()
                .all(|i| a[i] < high[i] - 1e-7 && b[i] > low[i] + 1e-7)
            {
                if want > 0.0 && a[axis] >= high[axis] - 1e-7 {
                    can = can.min((a[axis] - high[axis]).max(0.0));
                } else if want < 0.0 && b[axis] <= low[axis] + 1e-7 {
                    can = can.max((b[axis] - low[axis]).min(0.0));
                }
            }
        });
        pos[axis] += can;
        hit[axis] = can != want;
    }
    (pos, hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::block;

    #[test]
    fn boxes_stop_at_blocks() {
        let w = World::flat();
        let (p, hit) = step(&w, PLAYER, [0.5, -58.0, 0.5], [0.0, -5.0, 0.0]);
        assert_eq!((p, hit), ([0.5, -60.0, 0.5], [false, true, false]));
        // On the ground nothing holds a sideways move.
        let (p, hit) = step(&w, PLAYER, p, [2.0, 0.0, -1.0]);
        assert_eq!((p, hit), ([2.5, -60.0, -0.5], [false; 3]));

        // A fence is higher than its block.
        w.set(BlockPos::new(4, -60, 0), block::OAK_FENCE.state());
        w.set(BlockPos::new(4, -60, -1), block::OAK_FENCE.state());
        let (p, hit) = step(&w, PLAYER, [2.5, -58.7, 0.5], [3.0, 0.0, 0.0]);
        assert!(hit[0] && p[0] < 4.375 - 0.29, "{p:?}");
        let (_, hit) = step(&w, PLAYER, [2.5, -58.4, 0.5], [3.0, 0.0, 0.0]);
        assert!(!hit[0], "over it");
    }
}
