//! Placing blocks: where they go, which way they face, how they join their neighbours,
//! and what they need to stay.

use super::in_reach;
use super::machines::has_window;
use super::windows::unpacked;
use crate::data::{BlockId, BlockState, Place, Prop, SHAPE_ONE, Support, Value, block};
use crate::entities::PLAYER;
use crate::net::game::UseOn;
use crate::net::play::{self as pkt, GameMode};
use crate::players::Hub;
use crate::world::{BlockPos, Face, HEIGHT, MIN_Y, World};

const HORIZONTAL: [Face; 4] = [Face::North, Face::East, Face::South, Face::West];

fn value(f: Face) -> Value {
    match f {
        Face::Down => Value::Down,
        Face::Up => Value::Up,
        Face::North => Value::North,
        Face::South => Value::South,
        Face::West => Value::West,
        Face::East => Value::East,
    }
}

pub fn face_of(v: Value) -> Face {
    Face::ALL
        .into_iter()
        .find(|f| value(*f) == v)
        .unwrap_or(Face::North)
}

/// One block in the direction of a `facing` value.
pub fn step_of(v: Value) -> [i32; 3] {
    face_of(v).step()
}

fn is_side(f: Face) -> bool {
    !matches!(f, Face::Up | Face::Down)
}

/// A quarter turn seen from above.
pub fn clockwise(f: Face) -> Face {
    let i = HORIZONTAL.iter().position(|h| *h == f).unwrap_or(0);
    HORIZONTAL[(i + 1) % 4]
}

/// The horizontal direction a player looks in.
fn heading(yaw: f32) -> Face {
    let quarter = (yaw / 90.0 + 0.5).floor() as i32 & 3;
    [Face::South, Face::West, Face::North, Face::East][quarter as usize]
}

/// The property that tells whether a fence, pane or wall reaches out to a side.
fn arm(f: Face) -> Prop {
    match f {
        Face::North => Prop::North,
        Face::South => Prop::South,
        Face::West => Prop::West,
        _ => Prop::East,
    }
}

struct Placing<'a> {
    world: &'a World,
    pos: BlockPos,
    /// The side of the neighbour that was clicked: away from it.
    face: Face,
    cursor: [f32; 3],
    yaw: f32,
    pitch: f32,
}

impl Placing<'_> {
    /// Upper or lower half of the position was meant.
    fn upper(&self) -> bool {
        match self.face {
            Face::Up => false,
            Face::Down => true,
            _ => self.cursor[1] > 0.5,
        }
    }

    fn look(&self) -> Face {
        match self.pitch {
            p if p > 45.0 => Face::Down,
            p if p < -45.0 => Face::Up,
            _ => heading(self.yaw),
        }
    }

    /// The state a block takes here, or `None` if it cannot be placed like this.
    fn state(&self, block: BlockId) -> Option<BlockState> {
        let s = block.state();
        let ahead = heading(self.yaw);
        let facing = |f: Face| s.with(Prop::Facing, value(f));
        let half = |s: BlockState, up: Value, down: Value| {
            s.with(Prop::Half, if self.upper() { up } else { down })
        };
        Some(match block.place() {
            Place::Simple | Place::Connected | Place::Wall => s,
            Place::DoublePlant => s.with(Prop::Half, Value::Lower),
            Place::Axis => s.with(
                Prop::Axis,
                match self.face {
                    Face::Up | Face::Down => Value::Y,
                    Face::North | Face::South => Value::Z,
                    Face::West | Face::East => Value::X,
                },
            ),
            Place::Stairs => half(facing(ahead), Value::Top, Value::Bottom),
            Place::Slab => s.with(
                Prop::Type,
                if self.upper() {
                    Value::Top
                } else {
                    Value::Bottom
                },
            ),
            Place::Trapdoor if is_side(self.face) => {
                half(facing(self.face), Value::Top, Value::Bottom)
            }
            Place::Trapdoor => half(facing(ahead.opposite()), Value::Top, Value::Bottom),
            Place::Door => facing(ahead)
                .with(Prop::Half, Value::Lower)
                .with(Prop::Hinge, self.hinge(ahead, block)),
            Place::Along => facing(ahead),
            Place::Sideways => facing(clockwise(ahead)),
            Place::Bed => facing(ahead).with(Prop::Part, Value::Foot),
            Place::Attached => {
                let (on, towards) = match self.face {
                    Face::Up => (Value::Floor, ahead),
                    Face::Down => (Value::Ceiling, ahead),
                    side => (Value::Wall, side),
                };
                facing(towards).with(Prop::Face, on)
            }
            Place::Leaves => s.with(Prop::Persistent, Value::True),
            Place::OnWall => {
                let side = if is_side(self.face) {
                    self.face
                } else {
                    ahead.opposite()
                };
                facing(side)
            }
            Place::ClickedFace => facing(self.face),
            Place::Look => facing(self.look()),
            Place::LookOpposite => facing(self.look().opposite()),
            // Hoppers point into the block they are placed on.
            Place::Opposite if block == block::HOPPER => facing(match self.face {
                Face::Up | Face::Down => Face::Down,
                side => side.opposite(),
            }),
            Place::Opposite => facing(ahead.opposite()),
            Place::Rotation => {
                let turn = (self.yaw + 180.0) * 16.0 / 360.0;
                let steps = (turn + 0.5).floor() as i32 & 15;
                let mut at = s;
                for _ in 0..steps {
                    at = next(at, Prop::Rotation).unwrap_or(s);
                }
                at
            }
        })
    }

    /// Doors open away from a door next to them, else by where they were clicked.
    fn hinge(&self, ahead: Face, door: BlockId) -> Value {
        let beside = |f: Face| self.world.block(self.pos.offset(f.step())).block() == door;
        let right = clockwise(ahead);
        match (beside(right.opposite()), beside(right)) {
            (true, false) => return Value::Right,
            (false, true) => return Value::Left,
            _ => {}
        }
        let [x, _, z] = self.cursor;
        let on_right = match ahead {
            Face::North => x > 0.5,
            Face::South => x < 0.5,
            Face::West => z < 0.5,
            _ => z > 0.5,
        };
        if on_right { Value::Right } else { Value::Left }
    }
}

/// The state with the next value of a property, `None` after the last one.
fn next(s: BlockState, prop: Prop) -> Option<BlockState> {
    let count = [
        Value::N0,
        Value::N1,
        Value::N2,
        Value::N3,
        Value::N4,
        Value::N5,
        Value::N6,
        Value::N7,
        Value::N8,
        Value::N9,
        Value::N10,
        Value::N11,
        Value::N12,
        Value::N13,
        Value::N14,
        Value::N15,
    ];
    let i = count.iter().position(|v| s.is(prop, *v))?;
    let to = s.with(prop, *count.get(i + 1)?);
    (to != s).then_some(to)
}

/// One more of the same block in the same place: snow layers, candles, petals.
fn pile_up(s: BlockState) -> Option<BlockState> {
    [
        Prop::Layers,
        Prop::Candles,
        Prop::Pickles,
        Prop::Eggs,
        Prop::FlowerAmount,
        Prop::SegmentAmount,
    ]
    .into_iter()
    .find(|p| s.get(*p).is_some())
    .and_then(|p| next(s, p))
}

/// Whether a block can stay where it is.
pub fn survives(world: &World, pos: BlockPos, s: BlockState) -> bool {
    let at = |f: Face| world.block(pos.offset(f.step()));
    let block = s.block();
    if s.is(Prop::Half, Value::Upper) {
        return at(Face::Down).block() == block;
    }
    let below = || at(Face::Down);
    match block.support() {
        Support::None => true,
        Support::Below => below().sturdy_top(),
        Support::Behind => match s.get(Prop::Facing) {
            Some(f) => at(face_of(f).opposite()).sturdy_side(),
            None => true,
        },
        Support::Attached => match s.get(Prop::Face) {
            Some(Value::Floor) => below().sturdy_top(),
            Some(Value::Ceiling) => at(Face::Up).sturdy_side(),
            _ => match s.get(Prop::Facing) {
                Some(f) => at(face_of(f).opposite()).sturdy_side(),
                None => true,
            },
        },
        Support::Soil => {
            let ground = below().block();
            match block {
                block::WHEAT
                | block::CARROTS
                | block::POTATOES
                | block::BEETROOTS
                | block::MELON_STEM
                | block::PUMPKIN_STEM
                | block::TORCHFLOWER_CROP
                | block::PITCHER_CROP => ground == block::FARMLAND,
                block::NETHER_WART => ground == block::SOUL_SAND,
                block::SUGAR_CANE | block::CACTUS => ground == block || ground.is_soil(),
                block::BROWN_MUSHROOM | block::RED_MUSHROOM => below().solid(),
                block::SEAGRASS | block::TALL_SEAGRASS => below().sturdy_top(),
                _ => ground.is_soil() || ground == block::FARMLAND || ground == block::CLAY,
            }
        }
    }
}

/// The state with its shape made to fit the blocks around it.
pub fn join(world: &World, pos: BlockPos, s: BlockState) -> BlockState {
    let at = |f: Face| world.block(pos.offset(f.step()));
    match s.block().place() {
        Place::Connected => HORIZONTAL.into_iter().fold(s, |s, f| {
            let on = connects(s.block(), at(f), f);
            s.with(arm(f), if on { Value::True } else { Value::False })
        }),
        Place::Wall => {
            let above = at(Face::Up);
            let tall = !above.is_air() && above.block().place() != Place::Wall;
            let mut reach = [false; 4];
            let mut out = s;
            for (f, on) in HORIZONTAL.into_iter().zip(&mut reach) {
                *on = connects(s.block(), at(f), f);
                let height = match (*on, tall) {
                    (false, _) => Value::None,
                    (true, false) => Value::Low,
                    (true, true) => Value::Tall,
                };
                out = out.with(arm(f), height);
            }
            // A straight piece needs no post, unless something stands on it.
            let straight = reach[0] == reach[2] && reach[1] == reach[3] && reach[0] != reach[1];
            let post = !straight || above.is(Prop::Up, Value::True);
            out.with(Prop::Up, if post { Value::True } else { Value::False })
        }
        Place::Stairs => {
            let (Some(facing), Some(half)) = (s.get(Prop::Facing), s.get(Prop::Half)) else {
                return s;
            };
            // Another stair of the same half whose direction crosses this one's.
            let corner = |f: Face| {
                let n = at(f);
                let turned = n.get(Prop::Facing).map(face_of)?;
                let crosses = n.block().place() == Place::Stairs
                    && n.is(Prop::Half, half)
                    && turned != face_of(facing)
                    && turned != face_of(facing).opposite();
                crosses.then_some(turned)
            };
            // The corner is only free if the stairs do not go on straight there.
            let free = |f: Face| {
                let n = at(f);
                !(n.block().place() == Place::Stairs
                    && n.is(Prop::Facing, facing)
                    && n.is(Prop::Half, half))
            };
            let ahead = face_of(facing);
            let left = clockwise(ahead).opposite();
            let shape = match (corner(ahead), corner(ahead.opposite())) {
                (Some(t), _) if free(t.opposite()) => {
                    if t == left {
                        Value::OuterLeft
                    } else {
                        Value::OuterRight
                    }
                }
                (_, Some(t)) if free(t) => {
                    if t == left {
                        Value::InnerLeft
                    } else {
                        Value::InnerRight
                    }
                }
                _ => Value::Straight,
            };
            s.with(Prop::Shape, shape)
        }
        Place::Opposite if s.get(Prop::Type).is_some() => join_chest(world, pos, s),
        _ => s,
    }
}

/// The sides where a chest can have its other half, and what that makes it.
fn chest_sides(s: BlockState) -> Option<[(Face, Value, Value); 2]> {
    let right = clockwise(face_of(s.get(Prop::Facing)?));
    Some([
        (right, Value::Left, Value::Right),
        (right.opposite(), Value::Right, Value::Left),
    ])
}

/// A chest goes with the one next to it that wants to, or is a single one.
fn join_chest(world: &World, pos: BlockPos, s: BlockState) -> BlockState {
    let Some(sides) = chest_sides(s) else {
        return s;
    };
    for (side, own, other) in sides {
        let next = world.block(pos.offset(side.step()));
        let goes = next.block() == s.block()
            && next.get(Prop::Facing) == s.get(Prop::Facing)
            && next.is(Prop::Type, other);
        // Two that already belong together keep together.
        if goes && (s.is(Prop::Type, own) || s.is(Prop::Type, Value::Single)) {
            return s.with(Prop::Type, own);
        }
    }
    s.with(Prop::Type, Value::Single)
}

/// Whether a fence, pane or wall joins its neighbour in a direction.
fn connects(from: BlockId, to: BlockState, towards: Face) -> bool {
    let other = to.block();
    let gate = other.place() == Place::Along
        && to
            .get(Prop::Facing)
            .is_some_and(|f| face_of(f) != towards && face_of(f) != towards.opposite());
    // Fences are a block and a half high, panes are not.
    let fence = |b: BlockId| b.state().shape().first().is_some_and(|s| s[4] > 32);
    match (from.place(), other.place()) {
        (Place::Wall, Place::Wall) => return true,
        (Place::Connected, Place::Connected) if fence(from) => {
            // Nether brick fences keep to themselves.
            let nether = |b| b == block::NETHER_BRICK_FENCE;
            return fence(other) && nether(from) == nether(other);
        }
        (Place::Connected, Place::Connected) => return !fence(other),
        (Place::Connected, Place::Wall) if !fence(from) => return true,
        (Place::Wall, Place::Connected) => return !fence(other),
        _ => {}
    }
    let takes_gates = from.place() == Place::Wall || fence(from);
    gate && takes_gates
        || to.sturdy_side()
            && other.place() != Place::Leaves
            && !matches!(other, block::PUMPKIN | block::MELON | block::BARRIER)
}

/// Whether a block's boxes would be inside a player standing at `feet`.
fn overlaps(s: BlockState, pos: BlockPos, feet: [f64; 3]) -> bool {
    let at = [pos.x, pos.y, pos.z].map(f64::from);
    let low = [feet[0] - PLAYER.half, feet[1], feet[2] - PLAYER.half];
    let high = [
        feet[0] + PLAYER.half,
        feet[1] + PLAYER.height,
        feet[2] + PLAYER.half,
    ];
    s.shape().iter().any(|b| {
        (0..3).all(|a| {
            let (from, to) = (b[a] as f64 / SHAPE_ONE, b[a + 3] as f64 / SHAPE_ONE);
            at[a] + from < high[a] - 1e-4 && at[a] + to > low[a] + 1e-4
        })
    })
}

impl Hub {
    pub(super) fn use_on(&mut self, i: usize, u: UseOn) {
        let target = u.pos.offset(u.face.step());
        if !self.try_use_on(i, u) {
            // The client may have guessed something else: show it what is there.
            self.resend(i, u.pos);
            self.resend(i, target);
        }
        self.acknowledge(i, u.seq);
    }

    /// False if nothing happened.
    fn try_use_on(&mut self, i: usize, u: UseOn) -> bool {
        let s = &self.entries[i].state;
        let (mode, slot) = (s.mode, s.inventory.hand(u.off));
        let held = s.inventory.get(slot);
        let hands_free = held.is_empty() && s.inventory.get(s.inventory.hand(!u.off)).is_empty();
        let sneaking = s.sneaking && !hands_free;
        if mode == GameMode::Spectator || !in_reach(self.eye(i), u.pos, mode) {
            return false;
        }
        let clicked = self.world.block(u.pos);
        if !sneaking && has_window(clicked) && self.open(i, u.pos, clicked) {
            return true;
        }
        if !self.features.building {
            return false;
        }
        if clicked.block().opens() && !sneaking {
            self.toggle(u.pos, clicked);
            return true;
        }
        let Some(block) = held.item.block() else {
            return false;
        };
        if mode == GameMode::Adventure {
            return false;
        }
        let Some((pos, state)) = self.placement(i, u, block, clicked) else {
            return false;
        };
        if self.anyone_inside(pos, state) {
            return false;
        }
        self.change(pos, state);
        if held.extra > 0
            && let Some(contents) = unpacked(held)
        {
            self.world.set_contents(pos, contents);
        }
        self.start_working(pos);
        // The second half of doors, tall plants and beds.
        if let Some(step) = super::other_half(state) {
            let half = pos.offset(step);
            let other = match state.block().place() {
                Place::Bed => state.with(Prop::Part, Value::Head),
                _ => state.with(Prop::Half, Value::Upper),
            };
            self.change(half, other);
            self.update_around(half);
        }
        self.update_around(pos);
        if mode != GameMode::Creative {
            let inv = &mut self.entries[i].state.inventory;
            inv.use_one(slot);
        }
        true
    }

    /// Where the block goes and its state, if it fits there.
    fn placement(
        &self,
        i: usize,
        u: UseOn,
        block: BlockId,
        clicked: BlockState,
    ) -> Option<(BlockPos, BlockState)> {
        let same = clicked.block() == block;
        if same && let Some(more) = pile_up(clicked) {
            return Some((u.pos, more));
        }
        // A slab completes the one it is put on.
        let half = |v| same && block.place() == Place::Slab && clicked.is(Prop::Type, v);
        if half(Value::Bottom) && u.face == Face::Up || half(Value::Top) && u.face == Face::Down {
            return Some((u.pos, clicked.with(Prop::Type, Value::Double)));
        }
        let pos = if clicked.block().replaceable() && !same {
            u.pos
        } else {
            u.pos.offset(u.face.step())
        };
        if !(MIN_Y..MIN_Y + HEIGHT).contains(&pos.y) {
            return None;
        }
        let there = self.world.block(pos);
        if there.block() == block
            && block.place() == Place::Slab
            && !there.is(Prop::Type, Value::Double)
        {
            return Some((pos, there.with(Prop::Type, Value::Double)));
        }
        if !there.block().replaceable() {
            return None;
        }
        let pose = self.entries[i].handle.pose();
        let how = Placing {
            world: &self.world,
            pos,
            face: u.face,
            cursor: u.cursor,
            yaw: pkt::degrees(pose.yaw),
            pitch: pkt::degrees(pose.pitch),
        };
        // Torches and signs have a second block for walls.
        let held = self.entries[i]
            .state
            .inventory
            .get(self.entries[i].state.inventory.hand(u.off));
        let on_wall = held
            .item
            .wall_block()
            .filter(|_| is_side(u.face))
            .and_then(|b| how.state(b))
            .filter(|s| survives(&self.world, pos, *s));
        let mut state = on_wall.or_else(|| how.state(block))?;
        if there.block() == block::WATER && there.is(Prop::Level, Value::N0) {
            state = state.with(Prop::Waterlogged, Value::True);
        }
        if !survives(&self.world, pos, state) {
            return None;
        }
        if let Some(step) = super::other_half(state) {
            let other = pos.offset(step);
            let free = self.world.block(other).block().replaceable();
            if !free || !(MIN_Y..MIN_Y + HEIGHT).contains(&other.y) {
                return None;
            }
        }
        if state.is(Prop::Type, Value::Single)
            && !self.entries[i].state.sneaking
            && let Some(sides) = chest_sides(state)
        {
            // Becomes the other half of a single chest that looks the same way.
            let alone = |f: Face| {
                let next = self.world.block(pos.offset(f.step()));
                next.block() == block
                    && next.is(Prop::Type, Value::Single)
                    && next.get(Prop::Facing) == state.get(Prop::Facing)
            };
            if let Some((_, own, _)) = sides.into_iter().find(|s| alone(s.0)) {
                return Some((pos, state.with(Prop::Type, own)));
            }
        }
        Some((pos, join(&self.world, pos, state)))
    }

    fn anyone_inside(&self, pos: BlockPos, state: BlockState) -> bool {
        self.entries.iter().any(|e| {
            e.state.mode != GameMode::Spectator
                && !e.state.vitals.dead
                && overlaps(state, pos, e.handle.pose().position())
        })
    }

    /// Opens or closes a door, trapdoor or gate.
    fn toggle(&mut self, pos: BlockPos, s: BlockState) {
        let open = if s.is(Prop::Open, Value::True) {
            Value::False
        } else {
            Value::True
        };
        self.change(pos, s.with(Prop::Open, open));
        if s.block().place() == Place::Door
            && let Some(step) = super::other_half(s)
        {
            let half = pos.offset(step);
            let other = self.world.block(half);
            if other.block() == s.block() {
                self.change(half, other.with(Prop::Open, open));
            }
        }
    }
}
