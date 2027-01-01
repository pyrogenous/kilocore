//! Caves and canyons that are dug after the surface is built.

use super::aquifer::Aquifer;
use super::random::{Legacy, Random};
use super::surface::{Place, anchor};
use super::{Blocks, density::short};
use crate::data::block;
use crate::world::{HEIGHT, MIN_Y};
use serde_json::Value;
use std::f32::consts::{FRAC_PI_2, PI};

/// Tunnels reach this many chunks far.
const RANGE: i32 = 8;
const LOWEST: i32 = MIN_Y + 1;
const LAYERS: usize = (HEIGHT - 8) as usize;

/// A number that may be random.
pub enum Number {
    Constant(f32),
    Uniform(f32, f32),
    Trapezoid { min: f32, max: f32, plateau: f32 },
}

impl Number {
    pub fn new(v: &Value, default: f32) -> Self {
        let get = |key: &str| v[key].as_f64().unwrap_or(0.0) as f32;
        match v["type"].as_str().map(short) {
            Some("uniform") => Number::Uniform(get("min_inclusive"), get("max_exclusive")),
            Some("trapezoid") => Number::Trapezoid {
                min: get("min"),
                max: get("max"),
                plateau: get("plateau"),
            },
            Some(kind) => panic!("unknown kind of number {kind:?}"),
            None => Number::Constant(v.as_f64().map_or(default, |v| v as f32)),
        }
    }

    pub fn sample(&self, random: &mut impl Random) -> f32 {
        match self {
            Number::Constant(v) => *v,
            Number::Uniform(min, max) => random.float_between(*min, *max),
            Number::Trapezoid { min, max, plateau } => {
                let width = max - min;
                let slope = (width - plateau) / 2.0;
                let flat = width - slope;
                min + random.float() * flat + random.float() * slope
            }
        }
    }
}

/// One kind of cave.
pub struct Carver {
    chance: f32,
    y: [i32; 2],
    kind: Kind,
}

enum Kind {
    Cave {
        count: i32,
        thickness: Number,
        wide: bool,
        room_height: Number,
        horizontal: Number,
        vertical: Number,
        start_vertical: Number,
        floor: Number,
    },
    Canyon {
        rotation: Number,
        height: Number,
        thickness: Number,
        length: Number,
        horizontal: Number,
        smoothness: i32,
        vertical: [f32; 2],
    },
}

impl Carver {
    pub fn new(v: &Value) -> Self {
        let number = |key: &str| Number::new(&v[key], 1.0);
        let y = [&v["y"]["min_inclusive"], &v["y"]["max_inclusive"]].map(anchor);
        let kind = match v["type"].as_str().map(short) {
            Some("cave") => Kind::Cave {
                count: v["count"]["max_inclusive"].as_i64().unwrap_or(0) as i32,
                thickness: number("thickness"),
                wide: v["weird_thickness_bias"].as_bool().unwrap_or(false),
                room_height: number("room_vertical_radius_multiplier"),
                horizontal: number("horizontal_radius_multiplier"),
                vertical: number("vertical_radius_multiplier"),
                start_vertical: number("start_vertical_radius_multiplier"),
                floor: number("floor_level"),
            },
            Some("canyon") => {
                let shape = &v["shape"];
                let part = |key: &str| Number::new(&shape[key], 1.0);
                let factor = |key: &str| shape[key].as_f64().unwrap_or(0.0) as f32;
                Kind::Canyon {
                    rotation: number("vertical_rotation"),
                    height: part("y_scale"),
                    thickness: part("thickness"),
                    length: part("distance_factor"),
                    horizontal: part("horizontal_radius_factor"),
                    smoothness: shape["width_smoothness"].as_i64().unwrap_or(1) as i32,
                    vertical: [
                        factor("vertical_radius_default_factor"),
                        factor("vertical_radius_center_factor"),
                    ],
                }
            }
            kind => panic!("unknown carver {kind:?}"),
        };
        Self {
            chance: v["probability"].as_f64().unwrap_or(0.0) as f32,
            y,
            kind,
        }
    }

    /// Marks what the caves that start in the chunk `from` dig out of the chunk `at`.
    fn mark(&self, random: &mut Legacy, at: [i32; 2], from: [i32; 2], mask: &mut Mask) {
        if random.float() > self.chance {
            return;
        }
        let near = |v: i32, random: &mut Legacy| f64::from(v * 16 + random.below(16));
        match &self.kind {
            Kind::Cave {
                count,
                thickness,
                wide,
                room_height,
                horizontal,
                vertical,
                start_vertical,
                floor,
            } => {
                let count = random.below(count + 1);
                let count = random.below(count + 1);
                let count = random.below(count + 1);
                for _ in 0..count {
                    let x = near(from[0], random);
                    let y = f64::from(random.between(self.y[0], self.y[1]));
                    let z = near(from[1], random);
                    let scale = [horizontal, vertical].map(|n| f64::from(n.sample(random)));
                    let start = f64::from(start_vertical.sample(random));
                    let floor = f64::from(floor.sample(random));
                    let mut dig = |p: [f64; 3], radius: [f64; 2]| {
                        mask.ellipsoid(at, p, radius, |x, y, z, _| {
                            y > floor && x * x + y * y + z * z < 1.0
                        });
                    };
                    let mut tunnels = 1;
                    if random.below(4) == 0 {
                        let height = f64::from(room_height.sample(random));
                        let width = 1.0 + random.float() * 6.0;
                        let width = 1.5 + f64::from(sin(f64::from(FRAC_PI_2)) * width);
                        dig([x + 1.0, y, z], [width, width * height]);
                        tunnels += random.below(4);
                    }
                    for _ in 0..tunnels {
                        let yaw = random.float() * (PI * 2.0);
                        let pitch = (random.float() - 0.5) / 4.0;
                        let mut thickness = thickness.sample(random);
                        if *wide && random.below(10) == 0 {
                            thickness *= random.float() * random.float() * 3.0 + 1.0;
                        }
                        let length = (RANGE - 1) * 16;
                        let length = length - random.below(length / 4);
                        let tunnel = Tunnel {
                            at: [x, y, z],
                            yaw,
                            pitch,
                            thickness,
                            steps: 0..length,
                            height: start,
                        };
                        tunnel.dig(random.next_long(), at, scale, &mut dig);
                    }
                }
            }
            Kind::Canyon {
                rotation,
                height,
                thickness,
                length,
                horizontal,
                smoothness,
                vertical,
            } => {
                let x = near(from[0], random);
                let y = f64::from(random.between(self.y[0], self.y[1]));
                let z = near(from[1], random);
                let mut yaw = random.float() * (PI * 2.0);
                let mut pitch = rotation.sample(random);
                let height = f64::from(height.sample(random));
                let thickness = thickness.sample(random);
                let steps = (((RANGE - 1) * 16) as f32 * length.sample(random)) as i32;
                let mut random = Legacy::new(random.next_long());

                let mut widths = [0.0f32; HEIGHT as usize];
                let mut width = 1.0;
                for (i, w) in widths.iter_mut().enumerate() {
                    if i == 0 || random.below(*smoothness) == 0 {
                        width = 1.0 + random.float() * random.float();
                    }
                    *w = width * width;
                }
                let mut p = [x, y, z];
                let (mut yaw_change, mut pitch_change) = (0.0, 0.0);
                for step in 0..steps {
                    let way = f64::from(step as f32 * PI / steps as f32);
                    let radius = 1.5 + f64::from(sin(way) * thickness);
                    let across = radius * f64::from(horizontal.sample(&mut random));
                    let middle = 1.0 - (0.5 - step as f32 / steps as f32).abs() * 2.0;
                    let factor = f64::from(vertical[0] + vertical[1] * middle);
                    let up =
                        factor * (radius * height) * f64::from(random.float_between(0.75, 1.0));
                    advance(&mut p, yaw, pitch);
                    pitch *= 0.7;
                    pitch += pitch_change * 0.05;
                    yaw += yaw_change * 0.05;
                    pitch_change *= 0.8;
                    yaw_change *= 0.5;
                    pitch_change += change(&mut random) * 2.0;
                    yaw_change += change(&mut random) * 4.0;
                    if random.below(4) == 0 {
                        continue;
                    }
                    if !reaches(at, p, step, steps, thickness) {
                        return;
                    }
                    mask.ellipsoid(at, p, [across, up], |x, y, z, layer| {
                        let width = f64::from(widths[(layer - MIN_Y - 1) as usize]);
                        (x * x + z * z) * width + y * y / 6.0 < 1.0
                    });
                }
            }
        }
    }
}

fn change(random: &mut Legacy) -> f32 {
    (random.float() - random.float()) * random.float()
}

/// One step forward.
fn advance(p: &mut [f64; 3], yaw: f32, pitch: f32) {
    let (yaw, pitch) = (f64::from(yaw), f64::from(pitch));
    let flat = cos(pitch);
    p[0] += f64::from(cos(yaw) * flat);
    p[1] += f64::from(sin(pitch));
    p[2] += f64::from(sin(yaw) * flat);
}

struct Tunnel {
    at: [f64; 3],
    yaw: f32,
    pitch: f32,
    thickness: f32,
    steps: std::ops::Range<i32>,
    height: f64,
}

impl Tunnel {
    fn dig(
        mut self,
        seed: i64,
        chunk: [i32; 2],
        scale: [f64; 2],
        dig: &mut impl FnMut([f64; 3], [f64; 2]),
    ) {
        let mut random = Legacy::new(seed);
        let end = self.steps.end;
        let fork = random.below(end / 2) + end / 4;
        let steep = random.below(6) == 0;
        let (mut yaw_change, mut pitch_change) = (0.0, 0.0);
        for step in self.steps.clone() {
            let way = f64::from(PI * step as f32 / end as f32);
            let radius = 1.5 + f64::from(sin(way) * self.thickness);
            let up = radius * self.height;
            advance(&mut self.at, self.yaw, self.pitch);
            self.pitch *= if steep { 0.92 } else { 0.7 };
            self.pitch += pitch_change * 0.1;
            self.yaw += yaw_change * 0.1;
            pitch_change *= 0.9;
            yaw_change *= 0.75;
            pitch_change += change(&mut random) * 2.0;
            yaw_change += change(&mut random) * 4.0;
            if step == fork && self.thickness > 1.0 {
                for turn in [-FRAC_PI_2, FRAC_PI_2] {
                    let seed = random.next_long();
                    let branch = Tunnel {
                        at: self.at,
                        yaw: self.yaw + turn,
                        pitch: self.pitch / 3.0,
                        thickness: random.float() * 0.5 + 0.5,
                        steps: step..end,
                        height: 1.0,
                    };
                    branch.dig(seed, chunk, scale, dig);
                }
                return;
            }
            if random.below(4) == 0 {
                continue;
            }
            if !reaches(chunk, self.at, step, end, self.thickness) {
                return;
            }
            dig(self.at, [radius * scale[0], up * scale[1]]);
        }
    }
}

/// The game looks sines up in a table with 65,536 entries.
pub fn sin(v: f64) -> f32 {
    table((v * 10_430.378_350_470_453) as i64)
}

pub fn cos(v: f64) -> f32 {
    table((v * 10_430.378_350_470_453 + 16_384.0) as i64)
}

fn table(i: i64) -> f32 {
    ((i & 65_535) as f64 / 10_430.378_350_470_453).sin() as f32
}

fn middle(chunk: [i32; 2]) -> [f64; 2] {
    chunk.map(|c| f64::from(c * 16 + 8))
}

/// Whether the rest of a tunnel can still get into the chunk.
fn reaches(chunk: [i32; 2], p: [f64; 3], step: i32, end: i32, thickness: f32) -> bool {
    let [x, z] = middle(chunk);
    let (x, z) = (p[0] - x, p[2] - z);
    let left = f64::from(end - step);
    let reach = f64::from(thickness + 2.0 + 16.0);
    x * x + z * z - left * left <= reach * reach
}

/// The blocks to dig out, by x, z and y.
struct Mask(Vec<u64>);

impl Mask {
    fn new() -> Self {
        Self(vec![0; (256 * LAYERS).div_ceil(64)])
    }

    fn get(&self, x: usize, y: i32, z: usize) -> bool {
        let i = (x * 16 + z) * LAYERS + (y - LOWEST) as usize;
        self.0[i / 64] >> (i % 64) & 1 != 0
    }

    /// `inside` is asked with the position from -1 to 1 and the block's height.
    fn ellipsoid(
        &mut self,
        chunk: [i32; 2],
        p: [f64; 3],
        [across, up]: [f64; 2],
        inside: impl Fn(f64, f64, f64, i32) -> bool,
    ) {
        let [mx, mz] = middle(chunk);
        let near = 16.0 + across * 2.0;
        if (p[0] - mx).abs() > near || (p[2] - mz).abs() > near {
            return;
        }
        let min = chunk.map(|c| c * 16);
        let blocks = |p: f64, min: i32| {
            let from = ((p - across).floor() as i32 - min - 1).max(0);
            from..=((p + across).floor() as i32 - min).min(15)
        };
        let bottom = ((p[1] - up).floor() as i32 - 1).max(LOWEST);
        let top = ((p[1] + up).floor() as i32 + 1).min(LOWEST + LAYERS as i32 - 1);
        for x in blocks(p[0], min[0]) {
            let dx = (f64::from(min[0] + x) + 0.5 - p[0]) / across;
            for z in blocks(p[2], min[1]) {
                let dz = (f64::from(min[1] + z) + 0.5 - p[2]) / across;
                if dx * dx + dz * dz >= 1.0 {
                    continue;
                }
                for y in (bottom + 1..=top).rev() {
                    let dy = (f64::from(y) - 0.5 - p[1]) / up;
                    if inside(dx, dy, dz, y) {
                        let i = (x as usize * 16 + z as usize) * LAYERS + (y - LOWEST) as usize;
                        self.0[i / 64] |= 1 << (i % 64);
                    }
                }
            }
        }
    }
}

/// Digs the caves of a chunk.
pub fn carve(
    carvers: &[Carver],
    seed: i64,
    chunk: [i32; 2],
    blocks: &mut Blocks,
    aquifer: &mut Aquifer,
    place: &mut Place,
) {
    let mut mask = Mask::new();
    for dx in -RANGE..=RANGE {
        for dz in -RANGE..=RANGE {
            let from = [chunk[0] + dx, chunk[1] + dz];
            for (i, carver) in carvers.iter().enumerate() {
                let seed = seed.wrapping_add(i as i64);
                let mut random = Legacy::for_large_feature(seed, from[0], from[1]);
                carver.mark(&mut random, chunk, from, &mut mask);
            }
        }
    }
    for x in 0..16 {
        for z in 0..16 {
            let (block_x, block_z) = (chunk[0] * 16 + x as i32, chunk[1] * 16 + z as i32);
            let mut under_grass = false;
            for y in (LOWEST..LOWEST + LAYERS as i32).rev() {
                if !mask.get(x, y, z) {
                    under_grass = false;
                    continue;
                }
                let old = blocks.get(x, y, z).block();
                if old == block::BEDROCK {
                    continue;
                }
                under_grass |= old == block::GRASS_BLOCK || old == block::MYCELIUM;
                let Some(new) = aquifer.block(block_x, y, block_z, 0.0) else {
                    continue;
                };
                blocks.set(x, y, z, new);
                if under_grass && blocks.get(x, y - 1, z).block() == block::DIRT {
                    place.column(blocks, x, z);
                    let water = new.has_fluid().then_some(y);
                    if let Some(top) = place.block(y - 1, 1, 1, water) {
                        blocks.set(x, y - 1, z, top);
                    }
                }
            }
        }
    }
}
