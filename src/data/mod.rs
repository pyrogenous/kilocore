//! What every block, block state and item is like, as constant tables.
//!
//! IDs are the ones of the newest supported Minecraft version; [`crate::net::versions`]
//! translates them for older clients. The tables in `tables.rs` come from `kilotools
//! datagen` and are read in place: nothing is parsed or allocated at run time.
//!
//! Recipes, mobs and block entities are in `rules.rs`, generated the same way; [`game`]
//! reads them.

pub mod game;
mod names;
#[rustfmt::skip]
mod rules;
#[rustfmt::skip]
mod tables;

pub use game::{Category, Cooking, Mob};
use game::{Cook, Craft, Gear, MobDrop, MobInfo, Spawn, craft};
pub use rules::mob;

use tables::{
    BLOCK_SETS, BLOCKS, DROP_LISTS, DROP_RUNS, DROPS, ITEMS, PROPS, SHAPES, STATE_RUNS, STATES,
    TOOLS,
};
pub use tables::{Prop, Value, block, item};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ItemId(pub u16);

/// A block together with the values of its properties. 0 is air.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BlockState(pub u16);

/// How a block chooses its state when a player places it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Simple,
    /// Along the axis of the clicked face: logs, pillars.
    Axis,
    Stairs,
    Slab,
    Door,
    Trapdoor,
    /// Fence gates: facing where the player looks.
    Along,
    /// Anvils: a quarter turn from where the player looks.
    Sideways,
    Bed,
    /// Tall plants: a lower and an upper half.
    DoublePlant,
    /// Buttons and levers: floor, wall or ceiling.
    Attached,
    /// Fences, panes and bars join their neighbours.
    Connected,
    Wall,
    Leaves,
    /// The wall form of torches, signs and the like.
    OnWall,
    ClickedFace,
    /// Facing where the player looks, up and down included.
    Look,
    /// Facing the player, up and down included.
    LookOpposite,
    /// Facing the player.
    Opposite,
    /// Sixteen directions: signs, banners, heads.
    Rotation,
}

/// What must be next to a block for it to stay in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    None,
    /// Ground that plants grow on.
    Soil,
    /// Anything with a solid top.
    Below,
    /// The block behind, against the direction it faces.
    Behind,
    /// Depends on the `face` property.
    Attached,
}

pub struct BlockInfo {
    first: u16,
    default: u16,
    item: u16,
    /// Index into `STATES`, or into `STATE_RUNS` when the states differ.
    states: u16,
    /// The same for `DROP_LISTS` and `DROP_RUNS`.
    drops: u16,
    hardness: f32,
    props: u8,
    place: Place,
    support: Support,
    flags: u8,
}

const NEEDS_TOOL: u8 = 1;
const REPLACEABLE: u8 = 2;
const UNIFORM_STATES: u8 = 4;
const UNIFORM_DROPS: u8 = 8;
const OPENS: u8 = 16;
const CLIMBABLE: u8 = 32;
const SOIL: u8 = 64;

pub struct StateInfo {
    shape: u16,
    light: u8,
    opacity: u8,
    flags: u8,
}

const AIR: u8 = 1;
const SOLID_RENDER: u8 = 2;
const STURDY_TOP: u8 = 4;
const STURDY_SIDE: u8 = 8;
const MOTION: u8 = 16;
const MOTION_NO_LEAVES: u8 = 32;
const WATER: u8 = 64;
const LAVA: u8 = 128;

/// Boxes in 1/32 block, from (x, y, z) to (x, y, z).
pub type Shape = &'static [[i8; 6]];
pub const SHAPE_ONE: f64 = 32.0;

/// One possible drop. Drops up to the next `last` are alternatives: the first whose
/// chance comes up is taken.
#[derive(Debug, Clone, Copy)]
pub struct Drop {
    pub item: ItemId,
    /// Out of 65535.
    pub chance: u16,
    pub min: u8,
    pub max: u8,
    /// This many more, each with a chance of `extra_chance` out of 255.
    pub extra: u8,
    pub extra_chance: u8,
    pub last: bool,
}

/// Ranges of `DROPS`: (start, length).
pub struct DropList {
    hand: (u16, u8),
    shears: (u16, u8),
}

/// A line of a tool: how fast it digs a set of blocks, and whether they drop.
pub struct Rule {
    blocks: u8,
    speed: Option<f32>,
    correct: Option<bool>,
}

pub struct Tool {
    rules: &'static [Rule],
    /// Durability used per block.
    damage: u8,
}

/// Where a worn item goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wear {
    Head = 1,
    Chest = 2,
    Legs = 3,
    Feet = 4,
}

pub struct ItemInfo {
    block: u16,
    wall: u16,
    max_damage: u16,
    max_stack: u8,
    tool: u8,
    slot: u8,
    nutrition: u8,
    saturation: f32,
    eat_ticks: u8,
    always_eat: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Food {
    pub nutrition: u8,
    pub saturation: f32,
    pub ticks: u8,
    /// Can be eaten without being hungry.
    pub always: bool,
}

// Row constructors that keep the generated tables short.

#[allow(clippy::too_many_arguments)]
const fn b(
    first: u16,
    default: u16,
    item: u16,
    hardness: f32,
    props: u8,
    place: Place,
    support: Support,
    flags: u8,
    states: u16,
    drops: u16,
) -> BlockInfo {
    BlockInfo {
        first,
        default,
        item,
        states,
        drops,
        hardness,
        props,
        place,
        support,
        flags,
    }
}

const fn d(
    item: u16,
    chance: u16,
    min: u8,
    max: u8,
    extra: u8,
    extra_chance: u8,
    last: bool,
) -> Drop {
    Drop {
        item: ItemId(item),
        chance,
        min,
        max,
        extra,
        extra_chance,
        last,
    }
}

#[allow(clippy::too_many_arguments)]
const fn i(
    max_stack: u8,
    max_damage: u16,
    block: u16,
    wall: u16,
    tool: u8,
    slot: u8,
    nutrition: u8,
    saturation: f32,
    eat_ticks: u8,
    always_eat: bool,
) -> ItemInfo {
    ItemInfo {
        block,
        wall,
        max_damage,
        max_stack,
        tool,
        slot,
        nutrition,
        saturation,
        eat_ticks,
        always_eat,
    }
}

impl BlockId {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..BLOCKS.len() as u16).map(Self)
    }

    fn info(self) -> &'static BlockInfo {
        &BLOCKS[self.0 as usize]
    }

    /// The state a block has when nothing else decides it.
    pub const fn state(self) -> BlockState {
        BlockState(BLOCKS[self.0 as usize].default)
    }

    /// Seconds to break by hand times 1.5 (or 5 without the right tool); negative for
    /// blocks that cannot be broken.
    pub fn hardness(self) -> f32 {
        self.info().hardness
    }

    pub fn needs_tool(self) -> bool {
        self.info().flags & NEEDS_TOOL != 0
    }

    /// Placing a block on it takes its place: grass, water, fire.
    pub fn replaceable(self) -> bool {
        self.info().flags & REPLACEABLE != 0
    }

    /// A door, trapdoor or gate that opens by hand.
    pub fn opens(self) -> bool {
        self.info().flags & OPENS != 0
    }

    pub fn climbable(self) -> bool {
        self.info().flags & CLIMBABLE != 0
    }

    pub fn is_soil(self) -> bool {
        self.info().flags & SOIL != 0
    }

    pub fn place(self) -> Place {
        self.info().place
    }

    pub fn support(self) -> Support {
        self.info().support
    }

    /// The item that places it, air if there is none.
    pub fn item(self) -> ItemId {
        ItemId(self.info().item)
    }
}

impl BlockState {
    pub const AIR: BlockState = BlockState(0);

    pub fn block(self) -> BlockId {
        let i = BLOCKS.partition_point(|b| b.first <= self.0);
        BlockId(i.saturating_sub(1) as u16)
    }

    fn info(self) -> &'static StateInfo {
        let b = self.block().info();
        let kind = if b.flags & UNIFORM_STATES != 0 {
            b.states
        } else {
            STATE_RUNS[(b.states + (self.0 - b.first)) as usize]
        };
        &STATES[kind as usize]
    }

    /// The properties of the state's block, slowest changing first, with how far apart
    /// two neighbouring values are.
    fn props(self) -> impl Iterator<Item = (Prop, &'static [Value], u16)> {
        let set = PROPS[self.block().info().props as usize];
        let mut stride: u16 = set.iter().map(|p| p.1.len() as u16).product();
        set.iter().map(move |&(p, values)| {
            stride /= values.len() as u16;
            (p, values, stride)
        })
    }

    pub fn get(self, prop: Prop) -> Option<Value> {
        let index = self.0 - self.block().info().first;
        let (_, values, stride) = self.props().find(|p| p.0 == prop)?;
        Some(values[(index / stride) as usize % values.len()])
    }

    /// The same block with another value. Unchanged if it has no such property or value.
    pub fn with(self, prop: Prop, value: Value) -> BlockState {
        let index = self.0 - self.block().info().first;
        let Some((_, values, stride)) = self.props().find(|p| p.0 == prop) else {
            return self;
        };
        let Some(to) = values.iter().position(|v| *v == value) else {
            return self;
        };
        let from = (index / stride) % values.len() as u16;
        BlockState(self.0 - from * stride + to as u16 * stride)
    }

    pub fn is(self, prop: Prop, value: Value) -> bool {
        self.get(prop) == Some(value)
    }

    pub fn is_air(self) -> bool {
        self.info().flags & AIR != 0
    }

    pub fn has_water(self) -> bool {
        self.info().flags & WATER != 0
    }

    pub fn has_lava(self) -> bool {
        self.info().flags & LAVA != 0
    }

    pub fn has_fluid(self) -> bool {
        self.info().flags & (WATER | LAVA) != 0
    }

    /// Counts for the client's "motion blocking" heightmap; the second is the one that
    /// ignores leaves.
    pub fn blocks_motion(self) -> (bool, bool) {
        let f = self.info().flags;
        (f & MOTION != 0, f & MOTION_NO_LEAVES != 0)
    }

    /// Hides what is behind it: a full opaque cube.
    pub fn solid(self) -> bool {
        self.info().flags & SOLID_RENDER != 0
    }

    pub fn sturdy_top(self) -> bool {
        self.info().flags & STURDY_TOP != 0
    }

    pub fn sturdy_side(self) -> bool {
        self.info().flags & STURDY_SIDE != 0
    }

    /// Light it gives off, 0 to 15.
    pub fn light(self) -> u8 {
        self.info().light
    }

    /// Light it takes away, 0 to 15.
    pub fn opacity(self) -> u8 {
        self.info().opacity
    }

    pub fn shape(self) -> Shape {
        SHAPES[self.info().shape as usize]
    }

    /// What it leaves when dug with a tool that can harvest it.
    pub fn drops(self, tool: ItemId) -> &'static [Drop] {
        let b = self.block().info();
        let list = if b.flags & UNIFORM_DROPS != 0 {
            b.drops
        } else {
            DROP_RUNS[(b.drops + (self.0 - b.first)) as usize]
        };
        let list = &DROP_LISTS[list as usize];
        let (at, n) = if tool == item::SHEARS {
            list.shears
        } else {
            list.hand
        };
        &DROPS[at as usize..at as usize + n as usize]
    }
}

impl ItemId {
    /// The item with this number, if there is one.
    pub fn new(id: u16) -> Option<Self> {
        ((id as usize) < ITEMS.len()).then_some(Self(id))
    }

    fn info(self) -> &'static ItemInfo {
        &ITEMS[self.0 as usize]
    }

    pub fn max_stack(self) -> u8 {
        self.info().max_stack
    }

    /// Uses before it breaks, 0 if it does not wear out.
    pub fn max_damage(self) -> u16 {
        self.info().max_damage
    }

    /// The block it places, if it is a block.
    pub fn block(self) -> Option<BlockId> {
        Some(self.info().block).filter(|&b| b != 0).map(BlockId)
    }

    /// The other block it places when put on a wall: torches, signs.
    pub fn wall_block(self) -> Option<BlockId> {
        Some(self.info().wall).filter(|&b| b != 0).map(BlockId)
    }

    pub fn food(self) -> Option<Food> {
        let i = self.info();
        (i.eat_ticks > 0).then_some(Food {
            nutrition: i.nutrition,
            saturation: i.saturation,
            ticks: i.eat_ticks,
            always: i.always_eat,
        })
    }

    pub fn wear(self) -> Option<Wear> {
        Some(match self.info().slot {
            1 => Wear::Head,
            2 => Wear::Chest,
            3 => Wear::Legs,
            4 => Wear::Feet,
            _ => return None,
        })
    }

    /// How fast it digs the block, and whether the block then drops something.
    pub fn digs(self, block: BlockId) -> (f32, bool) {
        let (mut speed, mut correct) = (None, None);
        for r in TOOLS[self.info().tool as usize].rules {
            let set = &BLOCK_SETS[r.blocks as usize];
            if set[block.0 as usize / 64] >> (block.0 % 64) & 1 != 0 {
                speed = speed.or(r.speed);
                correct = correct.or(r.correct);
            }
        }
        (
            speed.unwrap_or(1.0),
            !block.needs_tool() || correct.unwrap_or(false),
        )
    }

    /// Durability a tool loses per block, 0 for other items.
    pub fn dig_damage(self) -> u8 {
        TOOLS[self.info().tool as usize].damage
    }
}

#[cfg(test)]
mod tests {
    use super::tables::STATE_COUNT;
    use super::*;

    #[test]
    fn states_and_blocks_convert_both_ways() {
        assert_eq!(BlockState::AIR.block(), block::AIR);
        assert!(BlockState::AIR.is_air() && BlockState::AIR.shape().is_empty());
        for (i, info) in BLOCKS.iter().enumerate() {
            let id = BlockId(i as u16);
            assert_eq!(BlockState(info.first).block(), id);
            assert_eq!(id.state().block(), id);
            assert!(info.first <= info.default && info.default < STATE_COUNT);
        }
        // Every index in every table is in range, for every state and item.
        for s in (0..STATE_COUNT).map(BlockState) {
            assert!(s.light() <= 15 && s.opacity() <= 15);
            for d in s.drops(item::AIR).iter().chain(s.drops(item::SHEARS)) {
                assert!(ItemId::new(d.item.0).is_some() && d.item != item::AIR);
                assert!(d.min <= d.max && (d.max > 0 || d.extra > 0));
            }
            for b in s.shape() {
                assert!((0..3).all(|a| b[a] < b[a + 3]), "{s:?} {b:?}");
            }
            for (p, values, _) in s.props() {
                let v = s.get(p).unwrap();
                assert!(values.contains(&v));
                assert_eq!(s.with(p, v), s);
                for &other in values {
                    let t = s.with(p, other);
                    assert_eq!((t.block(), t.get(p)), (s.block(), Some(other)));
                    assert_eq!(t.with(p, v), s, "only {p:?} changes");
                }
            }
        }
        assert_eq!(ItemId::new(ITEMS.len() as u16), None);
        for i in (0..ITEMS.len() as u16).map(ItemId) {
            assert!((1..=99).contains(&i.max_stack()));
            i.digs(block::STONE);
            assert!(i.max_damage() == 0 || i.max_stack() == 1);
        }
    }

    #[test]
    fn known_blocks() {
        assert_eq!(block::STONE.hardness(), 1.5);
        assert_eq!(block::BEDROCK.hardness(), -1.0);
        assert!(block::STONE.needs_tool() && !block::DIRT.needs_tool());
        assert!(block::SHORT_GRASS.replaceable() && block::WATER.replaceable());
        assert!(!block::STONE.replaceable());
        assert!(block::OAK_DOOR.opens() && !block::IRON_DOOR.opens());
        assert!(block::LADDER.climbable());
        assert!(block::GRASS_BLOCK.is_soil() && !block::STONE.is_soil());
        assert_eq!(block::STONE.item(), item::STONE);
        assert_eq!(item::TORCH.block(), Some(block::TORCH));
        assert_eq!(item::TORCH.wall_block(), Some(block::WALL_TORCH));
        assert_eq!(block::TORCH.state().light(), 14);
        assert_eq!(block::STONE.state().opacity(), 15);
        assert!(block::STONE.state().solid() && !block::GLASS.state().solid());
        assert_eq!(block::STONE.state().shape(), &[[0, 0, 0, 32, 32, 32]]);
        assert_eq!(
            block::OAK_FENCE.state().shape()[0][4],
            48,
            "a block and a half"
        );

        let stairs = block::OAK_STAIRS.state();
        assert!(stairs.is(Prop::Facing, Value::North));
        assert!(stairs.is(Prop::Waterlogged, Value::False) && !stairs.has_water());
        assert!(stairs.with(Prop::Waterlogged, Value::True).has_water());
        assert_eq!(
            stairs.with(Prop::Age, Value::N1),
            stairs,
            "no such property"
        );
        assert_eq!(block::WATER.state().get(Prop::Level), Some(Value::N0));
        assert!(block::LAVA.state().has_lava());
    }

    #[test]
    fn known_drops() {
        let one = |s: BlockState, tool| {
            let d = s.drops(tool);
            assert_eq!(d.len(), 1, "{d:?}");
            (d[0].item, d[0].min, d[0].max)
        };
        let hand = item::AIR;
        assert_eq!(one(block::STONE.state(), hand), (item::COBBLESTONE, 1, 1));
        assert_eq!(one(block::GRASS_BLOCK.state(), hand), (item::DIRT, 1, 1));
        assert_eq!(
            one(block::REDSTONE_ORE.state(), hand),
            (item::REDSTONE, 4, 5)
        );
        let slab = block::OAK_SLAB.state();
        assert_eq!(one(slab, hand), (item::OAK_SLAB, 1, 1));
        let double = slab.with(Prop::Type, Value::Double);
        assert_eq!(one(double, hand), (item::OAK_SLAB, 2, 2));
        let door = block::OAK_DOOR.state();
        assert_eq!(one(door, hand).0, item::OAK_DOOR);
        let upper = door.with(Prop::Half, Value::Upper);
        assert!(upper.drops(hand).is_empty(), "only one half drops the door");
        assert!(block::GLASS.state().drops(hand).is_empty());

        // Leaves: whole with shears, otherwise a sapling, sticks or an apple at times.
        let leaves = block::OAK_LEAVES.state();
        assert_eq!(leaves.drops(item::SHEARS)[0].item, item::OAK_LEAVES);
        let d = leaves.drops(hand);
        assert_eq!(d.len(), 3);
        assert_eq!((d[0].item, d[0].chance), (item::OAK_SAPLING, 3277));
        // Gravel: flint one time in ten, otherwise gravel.
        let d = block::GRAVEL.state().drops(hand);
        assert_eq!((d[0].item, d[0].last), (item::FLINT, false));
        assert_eq!((d[1].item, d[1].chance), (item::GRAVEL, u16::MAX));
    }

    #[test]
    fn known_items() {
        let pick = item::IRON_PICKAXE;
        assert_eq!((pick.max_stack(), pick.max_damage()), (1, 250));
        assert_eq!(pick.digs(block::STONE), (6.0, true));
        assert_eq!(pick.digs(block::DIRT), (1.0, true));
        assert_eq!(pick.digs(block::OBSIDIAN), (6.0, false));
        assert_eq!(item::DIAMOND_PICKAXE.digs(block::OBSIDIAN), (8.0, true));
        assert_eq!(item::AIR.digs(block::STONE), (1.0, false));
        assert_eq!((pick.dig_damage(), item::STONE.dig_damage()), (1, 0));
        assert_eq!(item::ENDER_PEARL.max_stack(), 16);
        let bread = item::BREAD.food().unwrap();
        assert_eq!((bread.nutrition, bread.ticks, bread.always), (5, 32, false));
        assert_eq!(bread.saturation, 6.0);
        assert!(item::GOLDEN_APPLE.food().unwrap().always);
        assert_eq!(item::STONE.food(), None);
        assert_eq!(item::IRON_HELMET.wear(), Some(Wear::Head));
        assert_eq!(item::STONE.wear(), None);
    }
}
