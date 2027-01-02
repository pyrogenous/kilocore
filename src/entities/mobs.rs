//! Animals, monsters and villagers: what each is, how it moves, how it is saved.
//!
//! What they want is decided in [`crate::mechanics`], which knows the players; here is
//! the body. A mob is saved with its chunk, the way the game does it, and everything in
//! the file that Kilocore does not understand is kept and written back.

use super::{Size, path, step};
use crate::data::{Category, ItemId, Mob, block, item, mob};
use crate::net::play::Pose;
use crate::save::nbt::{Compound, Tag};
use crate::world::{BlockPos, ChunkPos, World};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Ticks a dead mob lies there.
pub const DYING: u8 = 20;
/// Ticks of being young.
pub const YOUNG: i32 = 24000;
/// Half a second in which only a harder hit counts.
pub const SAFE_TICKS: u8 = 10;
const SHEARED: u8 = 16;
const GRAVITY: f32 = 0.08;
const JUMP: f32 = 0.42;
/// How high one gets without jumping.
const STEP: f64 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium {
    Ground,
    Water,
    Air,
}

/// How a mob meets players.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Temper {
    /// Attacks whoever it sees.
    Hostile,
    /// Only those who hurt it.
    Neutral,
    /// Runs away.
    Shy,
}

pub fn temper(m: Mob) -> Temper {
    match m {
        mob::SPIDER | mob::CAVE_SPIDER | mob::ENDERMAN | mob::ZOMBIFIED_PIGLIN => Temper::Neutral,
        // It throws potions, which there are none of yet.
        mob::WITCH => Temper::Shy,
        mob::CREEPER => Temper::Hostile,
        _ if m.info().category == Category::Monster && m.info().damage > 0.0 => Temper::Hostile,
        mob::WOLF
        | mob::POLAR_BEAR
        | mob::BEE
        | mob::GOAT
        | mob::PANDA
        | mob::DOLPHIN
        | mob::IRON_GOLEM
        | mob::LLAMA
        | mob::TRADER_LLAMA => Temper::Neutral,
        _ => Temper::Shy,
    }
}

pub fn is_monster(m: Mob) -> bool {
    m.info().category == Category::Monster
}

pub fn medium(m: Mob) -> Medium {
    match m {
        mob::BAT
        | mob::PARROT
        | mob::BEE
        | mob::ALLAY
        | mob::PHANTOM
        | mob::GHAST
        | mob::HAPPY_GHAST
        | mob::BLAZE
        | mob::VEX
        | mob::ENDER_DRAGON
        | mob::WITHER => Medium::Air,
        mob::GUARDIAN
        | mob::ELDER_GUARDIAN
        | mob::NAUTILUS
        | mob::ZOMBIE_NAUTILUS
        | mob::TADPOLE => Medium::Water,
        _ => match m.info().category {
            Category::Axolotls
            | Category::UndergroundWaterCreature
            | Category::WaterCreature
            | Category::WaterAmbient => Medium::Water,
            _ => Medium::Ground,
        },
    }
}

/// Those with a bow or crossbow.
pub fn shoots(m: Mob) -> bool {
    matches!(
        m,
        mob::SKELETON | mob::STRAY | mob::BOGGED | mob::PARCHED | mob::PILLAGER
    )
}

/// What it has in its hand.
pub fn weapon(m: Mob) -> ItemId {
    match m {
        mob::PILLAGER => item::CROSSBOW,
        mob::VINDICATOR => item::IRON_AXE,
        mob::WITHER_SKELETON => item::STONE_SWORD,
        mob::ZOMBIFIED_PIGLIN => item::GOLDEN_SWORD,
        m if shoots(m) => item::BOW,
        _ => item::AIR,
    }
}

pub fn burns_by_day(m: Mob) -> bool {
    matches!(
        m,
        mob::ZOMBIE
            | mob::ZOMBIE_VILLAGER
            | mob::DROWNED
            | mob::SKELETON
            | mob::STRAY
            | mob::BOGGED
            | mob::PHANTOM
    )
}

/// What it eats to have young.
pub fn likes(m: Mob, food: ItemId) -> bool {
    match m {
        mob::COW | mob::MOOSHROOM | mob::SHEEP | mob::GOAT => food == item::WHEAT,
        mob::PIG => matches!(food, item::CARROT | item::POTATO | item::BEETROOT),
        mob::CHICKEN => matches!(
            food,
            item::WHEAT_SEEDS
                | item::MELON_SEEDS
                | item::PUMPKIN_SEEDS
                | item::BEETROOT_SEEDS
                | item::TORCHFLOWER_SEEDS
        ),
        mob::RABBIT => matches!(food, item::CARROT | item::GOLDEN_CARROT | item::DANDELION),
        mob::FOX => matches!(food, item::SWEET_BERRIES | item::GLOW_BERRIES),
        mob::TURTLE => food == item::SEAGRASS,
        mob::PANDA => food == item::BAMBOO,
        mob::BEE => matches!(food, item::DANDELION | item::POPPY | item::CORNFLOWER),
        _ => false,
    }
}

fn can_be_young(m: Mob) -> bool {
    matches!(
        m,
        mob::ZOMBIE | mob::HUSK | mob::DROWNED | mob::ZOMBIE_VILLAGER | mob::VILLAGER | mob::WOLF
    ) || [item::WHEAT, item::CARROT, item::WHEAT_SEEDS]
        .into_iter()
        .any(|f| likes(m, f))
}

/// Slimes and their kind come in sizes.
pub fn is_cube(m: Mob) -> bool {
    matches!(m, mob::SLIME | mob::MAGMA_CUBE)
}

pub struct Creature {
    pub id: i32,
    pub kind: Mob,
    pub pos: [f64; 3],
    pub motion: [f32; 3],
    pub yaw: f32,
    pub on_ground: bool,
    /// Where clients were last told it is.
    pub known: Pose,
    pub health: f32,
    /// The size of a slime; the colour of a sheep, and 16 if it is sheared.
    pub variant: u8,
    /// Below 0 until it is grown up; above, ticks until it can have young again.
    pub age: i32,
    /// Ticks it still looks for a partner.
    pub love: u16,
    /// Ticks it still runs around in fear.
    pub fear: u16,
    /// The player it is after.
    pub target: Option<i32>,
    /// It remembers who hurt it for this long.
    pub anger: u16,
    /// The next places on its way, the next one last.
    pub way: Vec<BlockPos>,
    /// Ticks without getting any nearer.
    pub stuck: u8,
    /// Until it can attack again.
    pub cooldown: u8,
    pub fuse: u8,
    pub burning: u16,
    pub fall: f32,
    /// Ticks in which it can hardly be hurt, and how hard the last hit was.
    pub safe: (u8, f32),
    /// Ticks since which a player hurt it, for what it drops.
    pub player_hit: u8,
    /// Above 0: dead, for this many more ticks.
    pub dying: u8,
    /// Does not vanish when nobody is near.
    pub stays: bool,
    pub other: Option<Arc<Compound>>,
}

impl Creature {
    pub fn new(id: i32, kind: Mob, pos: [f64; 3]) -> Self {
        let info = kind.info();
        Self {
            id,
            kind,
            pos,
            motion: [0.0; 3],
            yaw: 0.0,
            on_ground: false,
            known: Pose::standing_at(pos),
            health: info.health,
            variant: 0,
            age: 0,
            love: 0,
            fear: 0,
            target: None,
            anger: 0,
            way: Vec::new(),
            stuck: 0,
            cooldown: 0,
            fuse: 0,
            burning: 0,
            fall: 0.0,
            safe: (0, 0.0),
            player_hit: 0,
            dying: 0,
            stays: !matches!(
                info.category,
                Category::Monster
                    | Category::Ambient
                    | Category::WaterAmbient
                    | Category::WaterCreature
                    | Category::UndergroundWaterCreature
            ),
            other: None,
        }
    }

    /// Makes it a slime of size 1, 2 or 4.
    pub fn sized(mut self, size: u8) -> Self {
        self.variant = size.clamp(1, 127);
        self.health = self.max_health();
        self
    }

    pub fn max_health(&self) -> f32 {
        if is_cube(self.kind) {
            (self.variant as f32).powi(2)
        } else {
            self.kind.info().health
        }
    }

    pub fn is_young(&self) -> bool {
        self.age < 0 && can_be_young(self.kind)
    }

    pub fn size(&self) -> Size {
        let info = self.kind.info();
        let scale = match self.kind {
            _ if is_cube(self.kind) => self.variant.max(1) as f64,
            _ if self.is_young() => 0.5,
            _ => 1.0,
        };
        Size {
            half: info.width as f64 / 2.0 * scale,
            height: info.height as f64 * scale,
        }
    }

    pub fn eye(&self) -> [f64; 3] {
        let [x, y, z] = self.pos;
        [x, y + self.size().height * 0.85, z]
    }

    pub fn damage(&self) -> f32 {
        match self.kind {
            mob::SLIME if self.variant <= 1 => 0.0,
            _ if is_cube(self.kind) => self.variant as f32,
            _ => self.kind.info().damage,
        }
    }

    pub fn is_sheared(&self) -> bool {
        self.kind == mob::SHEEP && self.variant & SHEARED > 0
    }

    pub fn shear(&mut self) {
        self.variant |= SHEARED;
    }

    pub fn pose(&self) -> Pose {
        Pose {
            yaw: crate::net::play::angle(self.yaw),
            on_ground: self.on_ground,
            ..Pose::standing_at(self.pos)
        }
    }

    /// Whether all blocks it can touch in this tick are in memory.
    fn has_ground(&self, world: &World) -> bool {
        let reach = self.size().half + 1.5;
        let at = |x: f64, z: f64| {
            let p = [self.pos[0] + x, self.pos[1], self.pos[2] + z];
            BlockPos::at(p).chunk()
        };
        let mut corners = vec![
            at(-reach, -reach),
            at(reach, -reach),
            at(-reach, reach),
            at(reach, reach),
        ];
        corners.dedup();
        corners.into_iter().all(|c| world.in_memory(c))
    }

    /// Goes where its way leads, at a part of its speed, and falls. Returns the damage
    /// of hitting the ground.
    pub fn walk(&mut self, world: &World, pace: f32) -> f32 {
        if !self.has_ground(world) {
            return 0.0;
        }
        let size = self.size();
        let feet = BlockPos::at(self.pos);
        let here = world.block(feet);
        let wet = here.has_water();
        let medium = medium(self.kind);
        let swims = medium == Medium::Water;
        let floats = medium == Medium::Air || swims && wet;

        let mut towards = [0.0f32; 3];
        if let Some(&next) = self.way.last() {
            let goal = [next.x as f64 + 0.5, next.y as f64, next.z as f64 + 0.5];
            let d: [f64; 3] = std::array::from_fn(|i| goal[i] - self.pos[i]);
            let flat = d[0].hypot(d[2]);
            let near = if floats { 0.8 } else { 0.35 };
            if flat < near && d[1].abs() < 1.2 {
                self.way.pop();
                self.stuck = 0;
            } else {
                self.stuck = self.stuck.saturating_add(1);
                if self.stuck > 60 {
                    self.way.clear();
                    self.stuck = 0;
                }
            }
            if flat > 0.01 {
                towards = [(d[0] / flat) as f32, 0.0, (d[2] / flat) as f32];
                self.yaw = (-d[0]).atan2(d[2]).to_degrees() as f32;
            }
            if floats {
                towards[1] = (d[1] as f32).clamp(-1.0, 1.0);
            }
        }
        // The game multiplies the speed with itself on the ground.
        let speed = self.kind.info().speed * pace;
        let push = match (medium, self.on_ground) {
            (Medium::Ground, true) if is_cube(self.kind) => 0.0,
            (Medium::Ground, true) => speed * speed,
            (Medium::Ground, false) if is_cube(self.kind) => 0.03,
            (Medium::Ground, false) => 0.02,
            _ => speed.min(0.3) * 0.08,
        };
        for (m, t) in self.motion.iter_mut().zip(towards) {
            *m += t * push;
        }

        let before = self.pos;
        let (mut pos, mut hit) = step(world, size, self.pos, self.motion.map(f64::from));
        if (hit[0] || hit[2]) && self.on_ground && !floats {
            // Up a slab or a stair.
            let (up, _) = step(world, size, self.pos, [0.0, STEP, 0.0]);
            let flat = [self.motion[0] as f64, 0.0, self.motion[2] as f64];
            let (over, side) = step(world, size, up, flat);
            let (down, _) = step(world, size, over, [0.0, -STEP, 0.0]);
            let went = |p: [f64; 3]| (p[0] - before[0]).hypot(p[2] - before[2]);
            if went(down) > went(pos) + 1e-4 {
                (pos, hit) = (down, [side[0], true, side[2]]);
            }
        }
        self.pos = pos;
        self.on_ground = hit[1] && self.motion[1] <= 0.0;
        let blocked = hit[0] || hit[2];
        for (motion, hit) in self.motion.iter_mut().zip(hit) {
            if hit {
                *motion = 0.0;
            }
        }
        let mut damage = 0.0;
        let went = (pos[1] - before[1]) as f32;
        if self.on_ground || wet || floats || here.block().climbable() {
            let soft = wet || floats || matches!(self.kind, mob::CHICKEN | mob::IRON_GOLEM);
            if self.fall > 3.0 && !soft && !is_cube(self.kind) {
                damage = (self.fall - 3.0).ceil();
            }
            self.fall = 0.0;
        } else {
            self.fall = (self.fall - went).max(0.0);
        }

        if floats {
            self.motion = self.motion.map(|m| m * 0.9);
            if medium == Medium::Air && self.way.is_empty() && !self.on_ground {
                self.motion[1] -= 0.005;
            }
            return 0.0;
        }
        let drag = if self.on_ground { 0.546 } else { 0.91 };
        let (drag, fall) = if wet || here.has_lava() {
            (0.8, 0.8)
        } else {
            (drag, 0.98)
        };
        self.motion[0] *= drag;
        self.motion[2] *= drag;
        let gravity = if wet && !swims { 0.02 } else { GRAVITY };
        self.motion[1] = (self.motion[1] - gravity) * fall;
        if self.kind == mob::CHICKEN {
            self.motion[1] = self.motion[1].max(-0.1);
        }
        let climbs = matches!(self.kind, mob::SPIDER | mob::CAVE_SPIDER);
        if wet && !swims {
            // Keeps its head up, and gets out at the shore.
            self.motion[1] += if blocked { 0.12 } else { 0.06 };
        } else if blocked && climbs {
            self.motion[1] = 0.2;
        } else if self.on_ground && !self.way.is_empty() {
            let higher = self.way.last().is_some_and(|n| n.y > feet.y);
            if is_cube(self.kind) {
                if self.cooldown == 0 {
                    self.motion[1] = JUMP;
                    self.cooldown = 10 + (self.id as u8 & 15);
                }
            } else if blocked && higher || blocked && self.stuck > 10 {
                self.motion[1] = JUMP;
            }
        } else if swims && self.on_ground {
            // A fish on land.
            self.motion[1] = 0.3;
        }
        damage
    }

    /// Whether nothing would change if it was not ticked.
    pub fn rests(&self) -> bool {
        self.on_ground
            && self.way.is_empty()
            && self.motion[0].abs() < 0.003
            && self.motion[2].abs() < 0.003
            && medium(self.kind) == Medium::Ground
            && !is_cube(self.kind)
    }

    /// Sends it to a place on foot.
    pub fn go(&mut self, world: &World, to: BlockPos) {
        let size = self.size();
        self.stuck = 0;
        if medium(self.kind) != Medium::Ground || is_cube(self.kind) {
            self.way = vec![to];
            return;
        }
        let mut from = BlockPos::at(self.pos);
        if !path::open(world, from) {
            from = from.offset([0, 1, 0]); // on a slab
        }
        self.way = path::find(world, from, to, size.height.ceil() as i32);
    }

    pub fn encode(&self) -> Compound {
        let doubles = |v: [f64; 3]| v.map(Tag::Double).to_vec();
        let mut c = match &self.other {
            Some(other) => Compound::clone(other),
            None => Compound::default(),
        };
        c.set("id", format!("minecraft:{}", self.kind.name()));
        c.set("Pos", doubles(self.pos));
        c.set("Motion", doubles(self.motion.map(f64::from)));
        c.set("Rotation", vec![Tag::Float(self.yaw), Tag::Float(0.0)]);
        c.set("OnGround", self.on_ground);
        c.set("fall_distance", self.fall as f64);
        c.set("Fire", self.burning as i16);
        c.set("Health", self.health);
        c.set("PersistenceRequired", self.stays && is_monster(self.kind));
        if c.get("UUID").is_none() {
            let r = self.id.wrapping_mul(0x9e37_79b9u32 as i32);
            let t = crate::save::now() as i32;
            c.set("UUID", vec![t, r & 0xffff | 0x4000, r | i32::MIN, self.id]);
        }
        if can_be_young(self.kind) {
            c.set("Age", self.age);
            c.set("InLove", self.love as i32);
            if is_monster(self.kind) {
                c.set("IsBaby", self.is_young());
            }
        }
        if self.kind == mob::SHEEP {
            c.set("Color", (self.variant & 15) as i8);
            c.set("Sheared", self.is_sheared());
        } else if is_cube(self.kind) {
            c.set("Size", self.variant.max(1) as i32 - 1);
        }
        c
    }

    pub fn decode(id: i32, mut c: Compound) -> Result<Self, Compound> {
        let read = |c: &Compound| {
            let kind = Mob::by_name(c.str("id")?)?;
            let three = |name: &str| -> Option<[f64; 3]> {
                let v: Vec<f64> = c.list(name)?.iter().filter_map(Tag::number).collect();
                v.try_into()
                    .ok()
                    .filter(|v: &[f64; 3]| v.iter().all(|c| c.is_finite()))
            };
            let mut m = Creature::new(id, kind, three("Pos")?);
            m.motion = three("Motion")
                .unwrap_or_default()
                .map(|c| c.clamp(-4.0, 4.0) as f32);
            let turn = c.list("Rotation").and_then(|r| r.first()?.number());
            m.yaw = turn.filter(|y| y.is_finite()).unwrap_or(0.0) as f32;
            m.age = c.int("Age").unwrap_or(0) as i32;
            if c.int("IsBaby") == Some(1) {
                m.age = -YOUNG;
            }
            m.love = c.int("InLove").unwrap_or(0).clamp(0, 600) as u16;
            m.burning = c.int("Fire").unwrap_or(0).clamp(0, 600) as u16;
            if kind == mob::SHEEP {
                m.variant = c.int("Color").unwrap_or(0) as u8 & 15;
                if c.int("Sheared") == Some(1) {
                    m.shear();
                }
            } else if is_cube(kind) {
                m = m.sized(c.int("Size").unwrap_or(0).clamp(0, 126) as u8 + 1);
            }
            let health = c.number("Health").unwrap_or(f64::MAX) as f32;
            m.health = health.clamp(1.0, m.max_health());
            m.stays |= c.int("PersistenceRequired") == Some(1) || c.get("CustomName").is_some();
            m.known = m.pose();
            Some(m)
        };
        let Some(mut m) = read(&c) else {
            return Err(c);
        };
        for name in ["id", "Pos", "Motion", "Rotation", "Health", "OnGround"] {
            c.remove(name);
        }
        if c.iter().next().is_some() {
            m.other = Some(Arc::new(c));
        }
        Ok(m)
    }
}

/// Everything alive, and the chunks it was loaded for.
#[derive(Default)]
pub struct Mobs {
    pub all: Vec<Creature>,
    /// Chunks near players whose mobs are here; with the entities in them that Kilocore
    /// does not know.
    pub chunks: HashMap<ChunkPos, Vec<Compound>>,
    /// Chunks whose mobs are being read.
    pub loading: HashSet<ChunkPos>,
}

impl Mobs {
    pub fn index_of(&self, id: i32) -> Option<usize> {
        self.all.iter().position(|m| m.id == id)
    }
}

/// Whether a block is one that animals appear on.
pub fn is_meadow(b: crate::data::BlockId) -> bool {
    matches!(
        b,
        block::GRASS_BLOCK | block::SNOW_BLOCK | block::PODZOL | block::SAND | block::MYCELIUM
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walks(world: &World, m: &mut Creature, ticks: u32) {
        for _ in 0..ticks {
            m.walk(world, 1.0);
            m.cooldown = m.cooldown.saturating_sub(1);
        }
    }

    #[test]
    fn a_zombie_walks_at_its_speed_and_jumps_up_a_block() {
        let w = World::flat();
        let mut z = Creature::new(1, mob::ZOMBIE, [0.5, -60.0, 0.5]);
        walks(&w, &mut z, 2);
        assert!(z.on_ground && z.rests());
        z.go(&w, BlockPos::new(13, -60, 0));
        walks(&w, &mut z, 40);
        // 2.3 blocks a second.
        assert!((4.0..5.2).contains(&z.pos[0]), "{:?}", z.pos);

        for z in -3..4 {
            w.set(BlockPos::new(8, -60, z), block::STONE.state());
        }
        z.go(&w, BlockPos::new(13, -60, 0));
        walks(&w, &mut z, 160);
        assert!(z.pos[0] > 11.0, "over it: {:?}", z.pos);
        assert_eq!(z.pos[1], -60.0);
    }

    #[test]
    fn falling_hurts_but_not_chickens() {
        let w = World::flat();
        let fall = |kind| {
            let mut m = Creature::new(1, kind, [0.5, -50.0, 0.5]);
            (0..200).map(|_| m.walk(&w, 1.0)).sum::<f32>()
        };
        assert_eq!(fall(mob::COW), 7.0);
        assert_eq!(fall(mob::CHICKEN), 0.0);
    }

    #[test]
    fn saved_and_read_again() {
        let mut m = Creature::new(4, mob::SHEEP, [1.5, 70.0, -3.5]);
        (m.variant, m.age, m.health) = (14, -500, 3.0);
        m.shear();
        m.other = Some(Arc::new(Compound::default().with("Tags", "x")));
        let back = Creature::decode(5, m.encode()).ok().unwrap();
        assert_eq!((back.pos, back.health, back.age), (m.pos, 3.0, -500));
        assert!(back.is_sheared() && back.is_young() && back.stays);
        assert_eq!(back.encode().str("Tags"), Some("x"));
        assert_eq!(back.encode().get("UUID"), m.encode().get("UUID"));

        let slime = Creature::new(1, mob::SLIME, [0.0; 3]).sized(4);
        let back = Creature::decode(5, slime.encode()).ok().unwrap();
        assert_eq!((back.variant, back.health, back.stays), (4, 16.0, false));
        let frame = Compound::default().with("id", "minecraft:item_frame");
        assert!(Creature::decode(1, frame).is_err());
    }
}
