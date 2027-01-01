//! What generation has to know about blocks beyond the tables of the server: the game's
//! sets of blocks, and which of their faces are solid.

use crate::data::{BlockId, BlockState, Prop, Value, block};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::sync::Arc;

pub type Pos = [i32; 3];

pub fn add(a: Pos, b: Pos) -> Pos {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn up(p: Pos, by: i32) -> Pos {
    [p[0], p[1] + by, p[2]]
}

/// Steps along the axes between two blocks.
pub fn steps_between(a: Pos, b: Pos) -> i32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).sum()
}

pub fn distance_squared(a: Pos, b: Pos) -> f64 {
    let sum = (0..3).map(|i| f64::from(a[i] - b[i]).powi(2));
    sum.sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Side {
    pub const ALL: [Side; 6] = [
        Side::Down,
        Side::Up,
        Side::North,
        Side::South,
        Side::West,
        Side::East,
    ];
    pub const AROUND: [Side; 4] = [Side::North, Side::East, Side::South, Side::West];

    pub fn by_name(name: &str) -> Self {
        match name {
            "down" => Side::Down,
            "up" => Side::Up,
            "north" => Side::North,
            "south" => Side::South,
            "west" => Side::West,
            _ => Side::East,
        }
    }

    pub fn step(self) -> Pos {
        match self {
            Side::Down => [0, -1, 0],
            Side::Up => [0, 1, 0],
            Side::North => [0, 0, -1],
            Side::South => [0, 0, 1],
            Side::West => [-1, 0, 0],
            Side::East => [1, 0, 0],
        }
    }

    pub fn from(self, p: Pos) -> Pos {
        add(p, self.step())
    }

    pub fn far(self, p: Pos, n: i32) -> Pos {
        add(p, self.step().map(|v| v * n))
    }

    pub fn opposite(self) -> Self {
        Side::ALL[self as usize ^ 1]
    }

    /// The next one to the right; only for the sides around.
    pub fn clockwise(self) -> Self {
        match self {
            Side::North => Side::East,
            Side::East => Side::South,
            Side::South => Side::West,
            _ => Side::North,
        }
    }

    pub fn vertical(self) -> bool {
        matches!(self, Side::Down | Side::Up)
    }

    pub fn axis(self) -> Value {
        match self {
            Side::Down | Side::Up => Value::Y,
            Side::North | Side::South => Value::Z,
            Side::West | Side::East => Value::X,
        }
    }

    pub fn value(self) -> Value {
        match self {
            Side::Down => Value::Down,
            Side::Up => Value::Up,
            Side::North => Value::North,
            Side::South => Value::South,
            Side::West => Value::West,
            Side::East => Value::East,
        }
    }

    /// The property of vines and the like that says whether they cling to this side.
    pub fn prop(self) -> Prop {
        match self {
            Side::Down => Prop::Down,
            Side::Up => Prop::Up,
            Side::North => Prop::North,
            Side::South => Prop::South,
            Side::West => Prop::West,
            Side::East => Prop::East,
        }
    }
}

pub fn truth(v: bool) -> Value {
    if v { Value::True } else { Value::False }
}

/// 0 to 25 as the value of a property.
pub fn number(n: i32) -> Value {
    use Value::*;
    const ALL: [Value; 26] = [
        N0, N1, N2, N3, N4, N5, N6, N7, N8, N9, N10, N11, N12, N13, N14, N15, N16, N17, N18, N19,
        N20, N21, N22, N23, N24, N25,
    ];
    ALL[n.clamp(0, 25) as usize]
}

/// Water that does not flow, alone or in another block.
pub fn water_source(s: BlockState) -> bool {
    s.has_water() && (s.block() != block::WATER || s.is(Prop::Level, Value::N0))
}

/// A set of block states.
#[derive(Clone)]
pub struct Set(Arc<[u64]>);

impl Set {
    fn of(blocks: impl IntoIterator<Item = BlockId>, states: usize) -> Self {
        let mut bits = vec![0u64; states.div_ceil(64)];
        for b in blocks {
            let first = (0..=b.state().0)
                .rev()
                .take_while(|s| BlockState(*s).block() == b);
            let rest = (b.state().0..states as u16).take_while(|s| BlockState(*s).block() == b);
            for s in first.chain(rest) {
                bits[s as usize / 64] |= 1 << (s % 64);
            }
        }
        Self(bits.into())
    }

    pub fn has(&self, s: BlockState) -> bool {
        let word = self.0.get(s.0 as usize / 64);
        word.is_some_and(|w| w >> (s.0 % 64) & 1 != 0)
    }
}

const SOLID: u8 = 1;
const STURDY: u8 = 2;
const CUBE: u8 = 128;

/// The facts themselves.
pub struct Facts {
    flags: Vec<u8>,
    tags: HashMap<String, Vec<BlockId>>,
    pub known: Known,
}

/// Sets that the rules of generation name themselves.
pub struct Known {
    pub trees_replace: Set,
    pub leaves: Set,
    pub logs: Set,
    pub vegetation: Set,
    pub dry_vegetation: Set,
    pub azalea: Set,
    pub bamboo: Set,
    pub big_dripleaf: Set,
    pub small_dripleaf: Set,
    pub sugar_cane: Set,
    pub cactus: Set,
    pub propagule: Set,
    pub hanging_propagule: Set,
    pub cocoa: Set,
    pub lily_pad: Set,
    pub no_kelp: Set,
    pub no_seagrass: Set,
    pub no_snow: Set,
    pub snow_anyway: Set,
    pub mushroom_light: Set,
    pub snow: Set,
    pub mushrooms_replace: Set,
    pub keep: Set,
    pub podzol_under_bamboo: Set,
    pub base_stone: Set,
    /// What lies in the ground in veins and blobs, and only takes the place of stone.
    pub veins: Set,
    pub sculk_replaces: Set,
    pub sculk_replaces_first: Set,
    pub sculk_limits: Set,
}

fn id(name: &str) -> BlockId {
    BlockId::by_name(name).unwrap_or_else(|| panic!("no block {name}"))
}

impl Facts {
    /// From the packed data: `tags` has lists of blocks by name, `states` two
    /// hexadecimal digits for every state.
    pub fn new(tags: &Json, states: &Json) -> Self {
        let text = states.as_str().unwrap_or_default().as_bytes();
        let digit = |c: u8| char::from(c).to_digit(16).unwrap_or(0) as u8;
        let flags: Vec<u8> = text
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| digit(c[0]) << 4 | digit(c[1]))
            .collect();
        let tags: HashMap<_, _> = tags
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, blocks)| {
                let blocks = blocks.as_array().into_iter().flatten();
                let blocks = blocks.filter_map(|b| BlockId::by_name(b.as_str()?));
                (name.clone(), blocks.collect::<Vec<_>>())
            })
            .collect();
        let set = |name: &str| {
            let blocks = tags.get(name).unwrap_or_else(|| panic!("no tag {name}"));
            Set::of(blocks.iter().copied(), flags.len())
        };
        let known = Known {
            trees_replace: set("replaceable_by_trees"),
            leaves: set("leaves"),
            logs: set("logs"),
            vegetation: set("supports_vegetation"),
            dry_vegetation: set("supports_dry_vegetation"),
            azalea: set("supports_azalea"),
            bamboo: set("supports_bamboo"),
            big_dripleaf: set("supports_big_dripleaf"),
            small_dripleaf: set("supports_small_dripleaf"),
            sugar_cane: set("supports_sugar_cane"),
            cactus: set("supports_cactus"),
            propagule: set("supports_mangrove_propagule"),
            hanging_propagule: set("supports_hanging_mangrove_propagule"),
            cocoa: set("supports_cocoa"),
            lily_pad: set("supports_lily_pad"),
            no_kelp: set("cannot_support_kelp"),
            no_seagrass: set("cannot_support_seagrass"),
            no_snow: set("cannot_support_snow_layer"),
            snow_anyway: set("support_override_snow_layer"),
            mushroom_light: set("overrides_mushroom_light_requirement"),
            snow: set("snow"),
            mushrooms_replace: set("replaceable_by_mushrooms"),
            keep: set("features_cannot_replace"),
            podzol_under_bamboo: set("beneath_bamboo_podzol_replaceable"),
            base_stone: set("base_stone_overworld"),
            veins: {
                let rocks = [
                    block::GRANITE,
                    block::DIORITE,
                    block::ANDESITE,
                    block::TUFF,
                    block::DIRT,
                    block::GRAVEL,
                    block::DRIPSTONE_BLOCK,
                ];
                let ores = BlockId::all().filter(|b| b.name().ends_with("_ore"));
                Set::of(ores.chain(rocks), flags.len())
            },
            sculk_replaces: set("sculk_replaceable"),
            sculk_replaces_first: set("sculk_replaceable_world_gen"),
            sculk_limits: set("sculk_growth_inhibitors"),
        };
        Self { flags, tags, known }
    }

    /// A tag.
    pub fn tag(&self, name: &str) -> Set {
        Set::of(self.blocks(name).iter().copied(), self.flags.len())
    }

    /// The blocks of a tag, in order.
    pub fn blocks(&self, name: &str) -> &[BlockId] {
        let name = name.trim_start_matches('#');
        let name = name.trim_start_matches("minecraft:");
        let blocks = self.tags.get(name);
        blocks.unwrap_or_else(|| panic!("no tag {name}"))
    }

    /// Blocks given as a name, a list of names or a tag with `#`.
    pub fn list(&self, v: &Json) -> Vec<BlockId> {
        match v {
            Json::String(s) if s.starts_with('#') => self.blocks(s).to_vec(),
            Json::String(s) => vec![id(s)],
            _ => {
                let names = v.as_array().into_iter().flatten();
                names.filter_map(Json::as_str).map(id).collect()
            }
        }
    }

    pub fn set(&self, v: &Json) -> Set {
        Set::of(self.list(v), self.flags.len())
    }

    fn flags(&self, s: BlockState) -> u8 {
        self.flags.get(s.0 as usize).copied().unwrap_or(0)
    }

    pub fn solid(&self, s: BlockState) -> bool {
        self.flags(s) & SOLID != 0
    }

    /// The whole face can carry something.
    pub fn sturdy(&self, s: BlockState, face: Side) -> bool {
        self.flags(s) & STURDY << face as u8 != 0
    }

    /// A full cube for everything that bumps into it.
    pub fn cube(&self, s: BlockState) -> bool {
        self.flags(s) & CUBE != 0
    }

    /// Vines and lichen can cling to it, on the face that looks at them.
    pub fn clings(&self, s: BlockState, face: Side) -> bool {
        self.sturdy(s, face) || self.cube(s)
    }

    /// Stops whoever walks or falls into it.
    pub fn stops(&self, s: BlockState) -> bool {
        self.solid(s) && !matches!(s.block(), block::COBWEB | block::BAMBOO_SAPLING)
    }
}
