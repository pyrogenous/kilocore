//! What the ground is made of: grass, sand, snow, deepslate, bedrock. The game's data
//! has a tree of rules for it, which is asked about every block of stone.

use super::climate::Temperature;
use super::density::{Graph, Id, Points, Sampler, Values, Volume, make_noise, short};
use super::noise::Noise;
use super::random::{Positional, Random};
use super::{Blocks, Map};
use crate::data::{BlockId, BlockState, block};
use crate::world::{Biome, MIN_Y, SEA_LEVEL};
use serde_json::Value;

/// A set of biomes.
type Set = u128;

/// There are no large veins of ore from here on; a multiple of 8.
const VEINS_TOP: i32 = 56;

enum Rule {
    Block(BlockState),
    First(Vec<Rule>),
    If(Condition, Box<Rule>),
    /// The coloured layers of badlands.
    Bands,
    Vein(Vein),
}

struct Vein {
    density: Id,
    richness: Id,
    gap: Id,
    ore: BlockState,
    raw: BlockState,
    filler: BlockState,
    raw_chance: f32,
}

enum Condition {
    Biome(Set),
    Noise {
        noise: usize,
        range: [f64; 2],
        by_height: bool,
    },
    Not(Box<Condition>),
    /// Where the surface layer is so thin that stone shows.
    Hole,
    Steep,
    AboveSurface,
    Cold,
    Gradient {
        random: Positional,
        always: i32,
        never: i32,
    },
    /// At most this many blocks from the floor or ceiling.
    Depth {
        ceiling: bool,
        offset: i32,
        with_surface: bool,
        secondary: i32,
    },
    Water {
        offset: i32,
        depth: i32,
        with_stone: bool,
    },
    Above {
        y: i32,
        depth: i32,
        with_stone: bool,
    },
}

/// Everything needed to build surfaces.
pub struct Surface {
    rule: Rule,
    /// The noises conditions use.
    noises: Vec<Noise>,
    layer: Noise,
    secondary: Noise,
    pillar: Noise,
    pillar_roof: Noise,
    badlands: Noise,
    iceberg_pillar: Noise,
    iceberg_roof: Noise,
    iceberg: Noise,
    bands_offset: Noise,
    bands: [BlockState; 192],
    random: Positional,
    ores: Positional,
    preliminary: Id,
    temperature: Temperature,
}

/// Turns the game's data into rules.
pub struct Builder<'a> {
    pub rules: &'a Value,
    pub conditions: &'a Value,
    pub noises: &'a Value,
    pub random: Positional,
    pub function: &'a mut dyn FnMut(&Value) -> Id,
    used: Vec<(String, Noise)>,
}

fn int(v: &Value) -> i32 {
    v.as_i64().unwrap_or(0) as i32
}

/// A height given by number or as a distance from the bottom or the top.
pub fn anchor(v: &Value) -> i32 {
    if let Some(y) = v["absolute"].as_i64() {
        y as i32
    } else if let Some(y) = v["above_bottom"].as_i64() {
        MIN_Y + y as i32
    } else {
        319 - int(&v["below_top"])
    }
}

/// A block from its name, or its name and properties.
pub fn state(v: &Value) -> BlockState {
    let name = v.as_str().or_else(|| v["Name"].as_str());
    let name = name.expect("the name of a block");
    let block = BlockId::by_name(name).unwrap_or_else(|| panic!("no block {name}"));
    let properties = v["Properties"].as_object();
    let properties = properties.into_iter().flatten();
    BlockState::named(
        block,
        properties.filter_map(|(k, v)| Some((k.as_str(), v.as_str()?))),
    )
}

impl<'a> Builder<'a> {
    pub fn new(
        rules: &'a Value,
        conditions: &'a Value,
        noises: &'a Value,
        random: Positional,
        function: &'a mut dyn FnMut(&Value) -> Id,
    ) -> Self {
        Self {
            rules,
            conditions,
            noises,
            random,
            function,
            used: Vec::new(),
        }
    }

    pub fn build(mut self, rule: &Value, preliminary: Id) -> Surface {
        let rule = self.rule(rule);
        let noise = |name: &str| make_noise(self.noises, self.random, name);
        Surface {
            rule,
            layer: noise("minecraft:surface"),
            secondary: noise("minecraft:surface_secondary"),
            pillar: noise("minecraft:badlands_pillar"),
            pillar_roof: noise("minecraft:badlands_pillar_roof"),
            badlands: noise("minecraft:badlands_surface"),
            iceberg_pillar: noise("minecraft:iceberg_pillar"),
            iceberg_roof: noise("minecraft:iceberg_pillar_roof"),
            iceberg: noise("minecraft:iceberg_surface"),
            bands_offset: noise("minecraft:clay_bands_offset"),
            bands: bands(&mut self.random.named("minecraft:clay_bands")),
            random: self.random,
            ores: self.random.named("minecraft:ore").fork(),
            preliminary,
            temperature: Temperature::new(),
            noises: self.used.into_iter().map(|u| u.1).collect(),
        }
    }

    fn rule(&mut self, v: &Value) -> Rule {
        if let Some(name) = v.as_str() {
            let rules = self.rules;
            return self.rule(&rules[short(name)]);
        }
        match short(v["type"].as_str().unwrap_or_default()) {
            "block" => Rule::Block(state(&v["result_state"])),
            "sequence" => {
                let rules = v["sequence"].as_array().expect("a list of rules");
                Rule::First(rules.iter().map(|r| self.rule(r)).collect())
            }
            "condition" => Rule::If(
                self.condition(&v["if_true"]),
                Box::new(self.rule(&v["then_run"])),
            ),
            "bandlands" => Rule::Bands,
            "ore_vein" => Rule::Vein(Vein {
                density: (self.function)(&v["density"]),
                richness: (self.function)(&v["richness"]),
                gap: (self.function)(&v["filler_gap"]),
                ore: state(&v["ore_block"]),
                raw: state(&v["raw_ore_block"]),
                filler: state(&v["filler_block"]),
                raw_chance: v["raw_ore_chance"].as_f64().unwrap_or(0.0) as f32,
            }),
            kind => panic!("unknown surface rule {kind:?}"),
        }
    }

    fn condition(&mut self, v: &Value) -> Condition {
        if let Some(name) = v.as_str() {
            let conditions = self.conditions;
            return self.condition(&conditions[short(name)]);
        }
        let flag = |key: &str| v[key].as_bool().unwrap_or(false);
        match short(v["type"].as_str().unwrap_or_default()) {
            "biome" => Condition::Biome(biomes(&v["biome_is"])),
            "noise_threshold" => {
                let name = v["noise"].as_str().expect("the name of a noise");
                let known = self.used.iter().position(|u| u.0 == name);
                let noise = known.unwrap_or_else(|| {
                    let noise = make_noise(self.noises, self.random, name);
                    self.used.push((name.to_owned(), noise));
                    self.used.len() - 1
                });
                let limit = |key: &str| v[key].as_f64().expect("a limit");
                Condition::Noise {
                    noise,
                    range: [limit("min_threshold"), limit("max_threshold")],
                    by_height: flag("is_3d"),
                }
            }
            "not" => Condition::Not(Box::new(self.condition(&v["invert"]))),
            "hole" => Condition::Hole,
            "steep" => Condition::Steep,
            "above_preliminary_surface" => Condition::AboveSurface,
            "temperature" => Condition::Cold,
            "vertical_gradient" => {
                let name = v["random_name"].as_str().expect("the name of a sequence");
                Condition::Gradient {
                    random: self.random.named(name).fork(),
                    always: anchor(&v["true_at_and_below"]),
                    never: anchor(&v["false_at_and_above"]),
                }
            }
            "stone_depth" => Condition::Depth {
                ceiling: v["surface_type"] == "ceiling",
                offset: int(&v["offset"]),
                with_surface: flag("add_surface_depth"),
                secondary: int(&v["secondary_depth_range"]),
            },
            "water" => Condition::Water {
                offset: int(&v["offset"]),
                depth: int(&v["surface_depth_multiplier"]),
                with_stone: flag("add_stone_depth"),
            },
            "y_above" => Condition::Above {
                y: anchor(&v["anchor"]),
                depth: int(&v["surface_depth_multiplier"]),
                with_stone: flag("add_stone_depth"),
            },
            kind => panic!("unknown surface condition {kind:?}"),
        }
    }
}

fn biomes(v: &Value) -> Set {
    match v {
        Value::Array(names) => names.iter().fold(0, |set, n| set | biomes(n)),
        _ => {
            let name = v.as_str().expect("the name of a biome");
            1 << Biome::by_name(name).expect("a known biome").0
        }
    }
}

/// The layers of badlands from the bottom up, again and again.
fn bands(random: &mut impl Random) -> [BlockState; 192] {
    let mut bands = [block::TERRACOTTA.state(); 192];
    let mut y = 0;
    while y < bands.len() {
        y += random.below(5) as usize + 1;
        if let Some(b) = bands.get_mut(y) {
            *b = block::ORANGE_TERRACOTTA.state();
        }
        y += 1;
    }
    for (colour, width) in [
        (block::YELLOW_TERRACOTTA, 1),
        (block::BROWN_TERRACOTTA, 2),
        (block::RED_TERRACOTTA, 1),
    ] {
        for _ in 0..random.between(6, 15) {
            let width = (width + random.below(3)) as usize;
            let start = random.below(192) as usize;
            for b in bands.iter_mut().skip(start).take(width) {
                *b = colour.state();
            }
        }
    }
    let count = random.between(9, 15);
    let mut y = 0;
    for _ in 0..count {
        if y >= bands.len() {
            break;
        }
        bands[y] = block::WHITE_TERRACOTTA.state();
        if y > 1 && random.boolean() {
            bands[y - 1] = block::LIGHT_GRAY_TERRACOTTA.state();
        }
        if y + 1 < bands.len() && random.boolean() {
            bands[y + 1] = block::LIGHT_GRAY_TERRACOTTA.state();
        }
        y += random.below(16) as usize + 4;
    }
    bands
}

/// The block a rule is asked about.
pub struct Place<'a> {
    surface: &'a Surface,
    map: &'a Map<'a>,
    points: Points<'a>,
    sampler: Sampler<'a>,
    /// The volume of the chunk, for the values of ore veins.
    volume: Volume,
    veins: Vec<(Id, Values)>,
    preliminary: Values,
    possible: Set,
    at: [i32; 3],
    steep: bool,
    depth: i32,
    /// Noises of the column.
    noises: Vec<Option<f64>>,
    secondary: Option<f64>,
    biome: Option<Biome>,
    above: i32,
    below: i32,
    water: Option<i32>,
}

impl<'a> Place<'a> {
    pub fn new(surface: &'a Surface, graph: &'a Graph, map: &'a Map<'a>, volume: Volume) -> Self {
        let mut sampler = Sampler::new(graph);
        let mut flat = volume;
        (flat.min[1], flat.size[1]) = (0, 1);
        Self {
            surface,
            map,
            points: Points::new(graph),
            preliminary: sampler.volume(surface.preliminary, flat),
            sampler,
            volume,
            veins: Vec::new(),
            possible: map.cells.iter().fold(0, |set, b| set | 1 << b.0),
            at: [0; 3],
            steep: false,
            depth: 0,
            noises: vec![None; surface.noises.len()],
            secondary: None,
            biome: None,
            above: 0,
            below: 0,
            water: None,
        }
    }

    /// Goes to another column; `x` and `z` are in the chunk.
    pub fn column(&mut self, blocks: &Blocks, x: usize, z: usize) {
        let height = |x: usize, z: usize| blocks.height(x, z);
        let along_x = height((x + 1).min(15), z) - height(x.saturating_sub(1), z);
        let along_z = height(x, (z + 1).min(15)) - height(x, z.saturating_sub(1));
        self.steep = along_x <= -4 || along_z >= 4;
        self.at = [
            self.volume.min[0] + x as i32,
            0,
            self.volume.min[2] + z as i32,
        ];
        self.noises.fill(None);
        self.secondary = None;
        let [x, _, z] = self.at;
        let noise = self.surface.layer.get(f64::from(x), 0.0, f64::from(z));
        let random = self.surface.random.at(x, 0, z).double();
        self.depth = (f64::from(noise) * 2.75 + 3.0 + random * 0.25) as i32;
    }

    fn preliminary(&self) -> i32 {
        let [x, _, z] = self.at;
        let [x, z] = [x - self.volume.min[0], z - self.volume.min[2]];
        let level = self.preliminary.get(x as usize, 0, z as usize);
        level.floor() as i32 + self.depth - 8
    }

    /// The block `y` turns into. `above` and `below` are the blocks of stone up to the
    /// next air or water, `water` is the height of water above.
    pub fn block(
        &mut self,
        y: i32,
        above: i32,
        below: i32,
        water: Option<i32>,
    ) -> Option<BlockState> {
        self.at[1] = y;
        (self.above, self.below, self.water) = (above, below, water);
        self.biome = None;
        self.apply(&self.surface.rule)
    }

    fn apply(&mut self, rule: &Rule) -> Option<BlockState> {
        match rule {
            Rule::Block(state) => Some(*state),
            Rule::First(rules) => rules.iter().find_map(|r| self.apply(r)),
            Rule::If(condition, then) => {
                if self.test(condition) {
                    self.apply(then)
                } else {
                    None
                }
            }
            Rule::Bands => {
                let [x, y, z] = self.at;
                let noise = self
                    .surface
                    .bands_offset
                    .get(f64::from(x), 0.0, f64::from(z));
                let moved = (noise * 4.0 + 0.5).floor() as i32;
                Some(self.surface.bands[((y + moved + 192) % 192) as usize])
            }
            Rule::Vein(vein) => self.vein(vein),
        }
    }

    fn in_chunk(&mut self, id: Id) -> f32 {
        // No need to work out heights that have no veins at all.
        let mut volume = self.volume;
        volume.size[1] = (VEINS_TOP - volume.min[1]) as usize;
        let i = self.veins.iter().position(|v| v.0 == id);
        let i = i.unwrap_or_else(|| {
            self.veins.push((id, self.sampler.volume(id, volume)));
            self.veins.len() - 1
        });
        let [x, y, z] = std::array::from_fn(|a| (self.at[a] - self.volume.min[a]) as usize);
        self.veins[i].1.get(x, y, z)
    }

    fn vein(&mut self, vein: &Vein) -> Option<BlockState> {
        if self.at[1] >= VEINS_TOP {
            return None;
        }
        let density = self.in_chunk(vein.density);
        if density <= 0.0 {
            return None;
        }
        let [x, y, z] = self.at;
        let mut random = self.surface.ores.at(x, y, z);
        if random.float() > density {
            return None;
        }
        let richness = self.in_chunk(vein.richness);
        if random.float() < richness && self.points.get(vein.gap, x, y, z) < 0.0 {
            let raw = random.float() < vein.raw_chance;
            return Some(if raw { vein.raw } else { vein.ore });
        }
        Some(vein.filler)
    }

    fn biome(&mut self) -> Biome {
        let at = self.at;
        *self
            .biome
            .get_or_insert_with(|| self.map.biome(at[0], at[1], at[2]))
    }

    fn test(&mut self, condition: &Condition) -> bool {
        let y = self.at[1];
        let above = |with: bool| if with { self.above } else { 0 };
        match condition {
            Condition::Biome(set) => {
                if self.possible & set == 0 {
                    return false;
                }
                self.possible & !set == 0 || set & 1 << self.biome().0 != 0
            }
            Condition::Noise {
                noise,
                range,
                by_height,
            } => {
                let [x, y, z] = self.at.map(f64::from);
                let source = &self.surface.noises[*noise];
                let v = if *by_height {
                    f64::from(source.get(x, y, z))
                } else {
                    *self.noises[*noise].get_or_insert_with(|| f64::from(source.get(x, 0.0, z)))
                };
                (range[0]..=range[1]).contains(&v)
            }
            Condition::Not(c) => !self.test(c),
            Condition::Hole => self.depth <= 0,
            Condition::Steep => self.steep,
            Condition::AboveSurface => y >= self.preliminary(),
            Condition::Cold => {
                let traits = self.map.traits(self.biome());
                self.surface.temperature.snows(traits, self.at, SEA_LEVEL)
            }
            Condition::Gradient {
                random,
                always,
                never,
            } => {
                if y <= *always || y >= *never {
                    return y <= *always;
                }
                let t = f64::from(y - always) / f64::from(never - always);
                let chance = 1.0 + t * (0.0 - 1.0);
                f64::from(random.at(self.at[0], y, self.at[2]).float()) < chance
            }
            Condition::Depth {
                ceiling,
                offset,
                with_surface,
                secondary,
            } => {
                let distance = if *ceiling { self.below } else { self.above };
                let layer = if *with_surface { self.depth } else { 0 };
                let more = if *secondary == 0 {
                    0
                } else {
                    let [x, _, z] = self.at.map(f64::from);
                    let noise = *self
                        .secondary
                        .get_or_insert_with(|| f64::from(self.surface.secondary.get(x, 0.0, z)));
                    ((noise + 1.0) / 2.0 * f64::from(*secondary)) as i32
                };
                distance <= 1 + offset + layer + more
            }
            Condition::Water {
                offset,
                depth,
                with_stone,
            } => self
                .water
                .is_none_or(|w| y + above(*with_stone) >= w + offset + self.depth * depth),
            Condition::Above {
                y: least,
                depth,
                with_stone,
            } => y + above(*with_stone) >= least + self.depth * depth,
        }
    }
}

impl Surface {
    /// Replaces the stone of a chunk.
    pub fn build(&self, place: &mut Place, blocks: &mut Blocks) {
        for x in 0..16 {
            for z in 0..16 {
                self.column(place, blocks, x, z);
            }
        }
    }

    fn column(&self, place: &mut Place, blocks: &mut Blocks, x: usize, z: usize) {
        let at = [
            place.volume.min[0] + x as i32,
            place.volume.min[2] + z as i32,
        ];
        let first_top = blocks.height(x, z) + 1;
        let biome = place.map.biome(at[0], first_top, at[1]);
        if biome.name() == "minecraft:eroded_badlands" {
            self.raise_pillars(blocks, x, z, at, first_top);
        }
        let top = blocks.height(x, z) + 1;
        place.column(blocks, x, z);
        let (mut above, mut water) = (0, None);
        let mut floor = i32::MAX;
        for y in (MIN_Y..=top).rev() {
            let old = blocks.get(x, y, z);
            if old.is_air() {
                (above, water) = (0, None);
                continue;
            }
            if old.has_fluid() {
                water.get_or_insert(y + 1);
                continue;
            }
            if floor >= y {
                let solid = |b: BlockState| !b.is_air() && !b.has_fluid();
                floor = (MIN_Y - 1..y)
                    .rev()
                    .find(|&y| !solid(blocks.get(x, y, z)))
                    .map_or(-32_512, |y| y + 1);
            }
            above += 1;
            if y > 319 {
                continue;
            }
            if let Some(new) = place.block(y, above, y - floor + 1, water) {
                blocks.set(x, y, z, new);
            }
        }
        if ["minecraft:frozen_ocean", "minecraft:deep_frozen_ocean"].contains(&biome.name()) {
            let lowest = place.preliminary();
            self.add_iceberg(place.map, blocks, [x, z], at, biome, lowest, first_top);
        }
    }

    /// The stone pillars of eroded badlands.
    fn raise_pillars(&self, blocks: &mut Blocks, x: usize, z: usize, at: [i32; 2], top: i32) {
        let get = |noise: &Noise, scale: f64| {
            let [x, z] = at.map(|v| f64::from(v) * scale);
            noise.get(x, 0.0, z)
        };
        let height = (f64::from(get(&self.badlands, 1.0)) * 8.25)
            .abs()
            .min(f64::from(get(&self.pillar, 0.2) * 15.0));
        if height <= 0.0 {
            return;
        }
        let roof = (f64::from(get(&self.pillar_roof, 0.75)) * 1.5).abs();
        let height = 64.0 + (height * height * 2.5).min((roof * 50.0).ceil() + 24.0);
        let height = height.floor() as i32;
        if top > height {
            return;
        }
        for y in (MIN_Y..=height).rev() {
            let b = blocks.get(x, y, z);
            if b.block() == block::STONE {
                break;
            }
            if b.block() == block::WATER {
                return;
            }
        }
        for y in (MIN_Y..=height).rev() {
            if !blocks.get(x, y, z).is_air() {
                break;
            }
            blocks.set(x, y, z, block::STONE.state());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_iceberg(
        &self,
        map: &Map,
        blocks: &mut Blocks,
        [x, z]: [usize; 2],
        at: [i32; 2],
        biome: Biome,
        lowest: i32,
        top: i32,
    ) {
        let get = |noise: &Noise, scale: f64| {
            let [x, z] = at.map(|v| f64::from(v) * scale);
            noise.get(x, 0.0, z)
        };
        let size = (f64::from(get(&self.iceberg, 1.0)) * 8.25)
            .abs()
            .min(f64::from(get(&self.iceberg_pillar, 1.28) * 15.0));
        if size <= 1.8 {
            return;
        }
        let roof = (f64::from(get(&self.iceberg_roof, 1.17)) * 1.5).abs();
        let mut height = (size * size * 1.2).min((roof * 40.0).ceil() + 14.0);
        let sea = SEA_LEVEL;
        if self
            .temperature
            .at(map.traits(biome), [at[0], sea, at[1]], sea)
            > 0.1
        {
            height -= 2.0;
        }
        if height <= 2.0 {
            return;
        }
        let bottom = (f64::from(sea) - height - 7.0) as i32;
        let height = (height + f64::from(sea)) as i32;
        let mut random = self.random.at(at[0], 0, at[1]);
        let snow_count = 2 + random.below(4);
        let snow_from = sea + 18 + random.below(10);
        let mut snow = 0;
        for y in (lowest..=top.max(height + 1)).rev() {
            let b = blocks.get(x, y, z);
            let in_air = b.is_air() && y < height && random.double() > 0.01;
            let in_water = !in_air
                && b.block() == block::WATER
                && y > bottom
                && y < sea
                && random.double() > 0.15;
            if !in_air && !in_water {
                continue;
            }
            let ice = if snow <= snow_count && y > snow_from {
                snow += 1;
                block::SNOW_BLOCK
            } else {
                block::PACKED_ICE
            };
            blocks.set(x, y, z, ice.state());
        }
    }
}
