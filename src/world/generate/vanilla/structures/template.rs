//! Templates: blocks that someone built and saved, which are placed as a whole.

use super::super::blocks::Pos;
use crate::data::{BlockId, BlockState, Prop, Value};
use crate::save::nbt::{Compound, Tag, gunzip};
use std::sync::Arc;

/// A box of blocks, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub min: Pos,
    pub max: Pos,
}

impl Bounds {
    pub fn of(a: Pos, b: Pos) -> Self {
        Self {
            min: std::array::from_fn(|i| a[i].min(b[i])),
            max: std::array::from_fn(|i| a[i].max(b[i])),
        }
    }

    pub fn has(&self, p: Pos) -> bool {
        (0..3).all(|i| (self.min[i]..=self.max[i]).contains(&p[i]))
    }

    pub fn holds(&self, o: &Self) -> bool {
        self.has(o.min) && self.has(o.max)
    }

    pub fn meets(&self, o: &Self) -> bool {
        (0..3).all(|i| self.min[i] <= o.max[i] && o.min[i] <= self.max[i])
    }

    pub fn moved(&self, by: Pos) -> Self {
        let add = |p: Pos| std::array::from_fn(|i| p[i] + by[i]);
        Self {
            min: add(self.min),
            max: add(self.max),
        }
    }

    pub fn with(&self, o: &Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(o.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(o.max[i])),
        }
    }

    pub fn tall(&self) -> i32 {
        self.max[1] - self.min[1] + 1
    }
}

/// Quarter turns clockwise, seen from above, around a column of the template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Turn {
    pub by: u8,
    pub around: [i32; 2],
    /// West and east change places first.
    pub mirror: bool,
}

impl Turn {
    pub fn by(by: i32) -> Self {
        Self {
            by: by as u8 & 3,
            ..Self::default()
        }
    }

    pub fn place(self, [x, y, z]: Pos) -> Pos {
        let [a, b] = self.around;
        let x = if self.mirror { -x } else { x };
        match self.by {
            0 => [x, y, z],
            1 => [a + b - z, y, b - a + x],
            2 => [2 * a - x, y, 2 * b - z],
            _ => [a - b + z, y, a + b - x],
        }
    }

    /// The same for a point, which is not in the middle of its block.
    pub fn point(self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [a, b] = self.around.map(f64::from);
        let x = if self.mirror { 1.0 - x } else { x };
        match self.by {
            0 => [x, y, z],
            1 => [a + b + 1.0 - z, y, b - a + x],
            2 => [2.0 * a + 1.0 - x, y, 2.0 * b + 1.0 - z],
            _ => [a - b + z, y, a + b + 1.0 - x],
        }
    }

    pub fn side(self, v: Value) -> Value {
        const ROUND: [Value; 4] = [Value::North, Value::East, Value::South, Value::West];
        match ROUND.iter().position(|r| *r == v) {
            Some(i) => ROUND[(i + self.by as usize) % 4],
            None => v,
        }
    }

    pub fn state(self, s: BlockState) -> BlockState {
        let s = if self.mirror { mirrored(s) } else { s };
        if self.by == 0 {
            return s;
        }
        let mut out = s;
        if let Some(f) = s.get(Prop::Facing) {
            out = out.with(Prop::Facing, self.side(f));
        }
        if self.by & 1 == 1 {
            out = match s.get(Prop::Axis) {
                Some(Value::X) => out.with(Prop::Axis, Value::Z),
                Some(Value::Z) => out.with(Prop::Axis, Value::X),
                _ => out,
            };
        }
        if let Some(r) = s.get(Prop::Rotation)
            && let Some(n) = (0..16).find(|n| super::super::blocks::number(*n) == r)
        {
            let n = (n + 4 * self.by as i32) % 16;
            out = out.with(Prop::Rotation, super::super::blocks::number(n));
        }
        let arms = [Prop::North, Prop::East, Prop::South, Prop::West];
        if s.get(Prop::North).is_some() && s.get(Prop::East).is_some() {
            for (i, arm) in arms.iter().enumerate() {
                if let Some(v) = s.get(*arm) {
                    out = out.with(arms[(i + self.by as usize) % 4], v);
                }
            }
        }
        if let Some(shape) = s.get(Prop::Shape) {
            out = out.with(Prop::Shape, self.rail(shape));
        }
        out
    }

    fn rail(self, shape: Value) -> Value {
        use Value::*;
        const ROUNDS: [[Value; 4]; 3] = [
            [NorthSouth, EastWest, NorthSouth, EastWest],
            [AscendingNorth, AscendingEast, AscendingSouth, AscendingWest],
            [NorthEast, SouthEast, SouthWest, NorthWest],
        ];
        for round in ROUNDS {
            if let Some(i) = round.iter().position(|r| *r == shape) {
                return round[(i + self.by as usize) % 4];
            }
        }
        shape
    }
}

fn mirrored(s: BlockState) -> BlockState {
    use Value::*;
    let other = |v: Value| match v {
        East => West,
        West => East,
        Left => Right,
        Right => Left,
        InnerLeft => InnerRight,
        InnerRight => InnerLeft,
        OuterLeft => OuterRight,
        OuterRight => OuterLeft,
        v => v,
    };
    let mut out = s;
    for p in [Prop::Facing, Prop::Shape, Prop::Hinge, Prop::Type] {
        if let Some(v) = s.get(p) {
            out = out.with(p, other(v));
        }
    }
    if let (Some(west), Some(east)) = (s.get(Prop::West), s.get(Prop::East)) {
        out = out.with(Prop::West, east).with(Prop::East, west);
    }
    out
}

/// A block that connects two templates.
#[derive(Debug, Clone)]
pub struct Jigsaw {
    pub at: Pos,
    /// Where the next template goes, and what is up there.
    pub front: Value,
    pub top: Value,
    pub name: String,
    pub target: String,
    pub pool: String,
    pub rollable: bool,
    /// Higher ones are tried, and built on, first.
    pub selection: i32,
    pub placement: i32,
}

pub struct Part {
    pub at: Pos,
    pub state: BlockState,
    pub data: Option<Arc<Compound>>,
    /// Placed even if it is air and the template's air is not.
    pub always: bool,
}

#[derive(Default)]
pub struct Template {
    pub size: Pos,
    pub blocks: Vec<Part>,
    pub jigsaws: Vec<Jigsaw>,
    /// Places with a name, where the game's code adds something.
    pub markers: Vec<(Pos, String)>,
    pub mobs: Vec<([f64; 3], Arc<Compound>)>,
}

/// Names of blocks that changed since a template or world was made.
pub fn block_named(name: &str) -> Option<BlockId> {
    BlockId::by_name(name).or_else(|| {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        BlockId::by_name(match name {
            "grass" => "short_grass",
            "grass_path" => "dirt_path",
            "chain" => "iron_chain",
            "sign" => "oak_sign",
            "wall_sign" => "oak_wall_sign",
            _ => return None,
        })
    })
}

/// A state as it is in a palette, in any of the ways the game has written it.
pub fn state_of(c: &Compound) -> Option<BlockState> {
    let name = c.str("Name").or_else(|| c.str("id"))?;
    let block = block_named(name)?;
    let properties = c
        .compound("Properties")
        .or_else(|| c.compound("properties"));
    let properties = properties.into_iter().flat_map(|p| p.iter());
    let properties = properties.filter_map(|(n, v)| Some((n, v.str()?)));
    Some(BlockState::named(block, properties))
}

/// `minecraft:oak_stairs[facing=east,half=top]`
pub fn state_from(text: &str) -> Option<BlockState> {
    let (name, properties) = text.split_once('[').unwrap_or((text, ""));
    let properties = properties.trim_end_matches(']').split(',');
    let properties = properties.filter_map(|p| p.split_once('='));
    Some(BlockState::named(block_named(name)?, properties))
}

pub fn three<T>(t: Option<&Tag>, f: impl Fn(&Tag) -> Option<T>) -> Option<[T; 3]> {
    let list: Vec<T> = match t? {
        Tag::Ints(v) => v.iter().filter_map(|i| f(&Tag::Int(*i))).collect(),
        t => t.list()?.iter().filter_map(f).collect(),
    };
    list.try_into().ok()
}

fn place(t: Option<&Tag>) -> Option<Pos> {
    three(t, |t| t.int().map(|v| v as i32))
}

impl Template {
    pub fn read(data: &[u8]) -> Option<Self> {
        let c = Compound::from_bytes(&gunzip(data).ok()?).ok()?;
        let palette = match c.list("palette") {
            Some(p) => p,
            // One of several that only differ in their wood.
            None => c.list("palettes")?.first()?.list()?,
        };
        let mut out = Self {
            size: place(c.get("size"))?,
            ..Default::default()
        };
        let mut void = Vec::new();
        let states: Vec<Option<BlockState>> = palette
            .iter()
            .map(|t| {
                let c = t.compound()?;
                let name = c.str("Name").or_else(|| c.str("id")).unwrap_or_default();
                void.push(name.ends_with("structure_void"));
                let state = state_of(c);
                if state.is_none() {
                    tracing::warn!("a structure has the unknown block {name}");
                }
                state
            })
            .collect();
        let mut blocks = Vec::new();
        for b in c.list("blocks")?.iter().filter_map(Tag::compound) {
            let i = b.int("state")? as usize;
            if let Some(Some(state)) = states.get(i)
                && !void.get(i).is_some_and(|v| *v)
            {
                let data = b.compound("nbt").cloned().map(Arc::new);
                blocks.push((place(b.get("pos"))?, *state, data));
            }
        }
        blocks.sort_by_key(|(p, ..)| (p[1], p[0], p[2]));
        for (at, state, data) in blocks {
            match (state.block().name(), &data) {
                ("jigsaw", Some(d)) => {
                    let orientation = state.properties().find(|p| p.0 == "orientation");
                    let (front, top) = orientation?.1.split_once('_')?;
                    let side = |name| {
                        Some(match name {
                            "north" => Value::North,
                            "south" => Value::South,
                            "west" => Value::West,
                            "east" => Value::East,
                            "up" => Value::Up,
                            "down" => Value::Down,
                            _ => return None,
                        })
                    };
                    let text = |name: &str| {
                        let text = d.str(name).unwrap_or("minecraft:empty");
                        text.strip_prefix("minecraft:").unwrap_or(text).to_owned()
                    };
                    let flat = !matches!(front, "up" | "down");
                    out.jigsaws.push(Jigsaw {
                        at,
                        front: side(front)?,
                        top: side(top)?,
                        name: text("name"),
                        target: text("target"),
                        pool: text("pool"),
                        rollable: match d.str("joint") {
                            Some(j) => j == "rollable",
                            None => !flat,
                        },
                        selection: d.int("selection_priority").unwrap_or(0) as i32,
                        placement: d.int("placement_priority").unwrap_or(0) as i32,
                    });
                    // What it becomes once everything is built.
                    let last = d.str("final_state").unwrap_or("minecraft:air");
                    if let Some(state) = state_from(last)
                        && !last.ends_with("structure_void")
                    {
                        out.blocks.push(Part {
                            at,
                            state,
                            data: None,
                            always: true,
                        });
                    }
                }
                ("structure_block", Some(d)) => {
                    let name = d.str("metadata").unwrap_or_default();
                    out.markers.push((at, name.to_owned()));
                }
                ("structure_block" | "jigsaw", None) => {}
                _ => out.blocks.push(Part {
                    at,
                    state,
                    data,
                    always: false,
                }),
            }
        }
        for e in c.list("entities").unwrap_or_default() {
            let e = e.compound()?;
            if let (Some(pos), Some(nbt)) =
                (three(e.get("pos"), Tag::number), e.compound("nbt").cloned())
            {
                out.mobs.push((pos, Arc::new(nbt)));
            }
        }
        Some(out)
    }

    /// The blocks it takes at a place.
    pub fn bounds(&self, at: Pos, turn: Turn) -> Bounds {
        let end = self.size.map(|s| (s - 1).max(0));
        Bounds::of(turn.place([0; 3]), turn.place(end)).moved(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::block;

    #[test]
    fn four_turns_are_none() {
        let stairs = state_from("minecraft:oak_stairs[facing=east,half=top]").unwrap();
        assert!(stairs.is(Prop::Facing, Value::East) && stairs.is(Prop::Half, Value::Top));
        let fence = state_from("oak_fence[north=true,east=true]").unwrap();
        let sign = state_from("oak_sign[rotation=3]").unwrap();
        let rail = state_from("rail[shape=north_east]").unwrap();
        let log = state_from("oak_log[axis=x]").unwrap();
        for s in [stairs, fence, sign, rail, log, block::STONE.state()] {
            let once = Turn::by(1);
            let back = (0..4).fold(s, |s, _| once.state(s));
            assert_eq!(back, s);
            assert_eq!(once.state(once.state(s)), Turn::by(2).state(s));
        }
        assert!(Turn::by(1).state(stairs).is(Prop::Facing, Value::South));
        assert!(Turn::by(1).state(rail).is(Prop::Shape, Value::SouthEast));
        let turned = Turn::by(3).state(fence);
        assert!(turned.is(Prop::North, Value::True) && turned.is(Prop::West, Value::True));
    }

    #[test]
    fn turning_keeps_points_in_their_blocks() {
        for by in 0..4 {
            let turn = Turn {
                by,
                around: [4, 7],
                mirror: false,
            };
            assert_eq!(turn.place([4, 1, 7]), [4, 1, 7]);
            let block = turn.place([2, 0, 9]).map(f64::from);
            let point = turn.point([2.5, 0.0, 9.5]);
            assert_eq!(point, [block[0] + 0.5, 0.0, block[2] + 0.5]);
        }
        let b = Bounds::of([0; 3], [3, 4, 5]);
        assert!(b.holds(&Bounds::of([1; 3], [3; 3])) && b.meets(&b.moved([3, 0, 0])));
        assert!(!b.meets(&b.moved([4, 0, 0])) && b.tall() == 5);
    }
}
