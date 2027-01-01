//! Gradient noise and its sums. Coordinates are doubles and values floats, and the
//! order of every operation matters, as in the game.

use super::random::{Legacy, LegacyNames, Names, Random, Xoroshiro};
use serde_json::Value;

/// How much faster the second half of a noise runs than the first.
const SECOND_HALF: f64 = 1.018_126_888_217_522_7;
const DEVIATION: f64 = 0.270_224_783_124_521_1;
const PERIOD: f64 = 33_554_432.0;

#[rustfmt::skip]
const GRADIENTS: [[f32; 3]; 16] = [
    [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0], [1.0, -1.0, 0.0], [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0], [1.0, 0.0, -1.0], [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0], [0.0, -1.0, 1.0], [0.0, 1.0, -1.0], [0.0, -1.0, -1.0],
    [1.0, 1.0, 0.0], [0.0, -1.0, 1.0], [-1.0, 1.0, 0.0], [0.0, -1.0, -1.0],
];

pub fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

pub fn lerp3(t: [f32; 3], v: [f32; 8]) -> f32 {
    let side = |i: usize| {
        lerp(
            t[1],
            lerp(t[0], v[i], v[i + 1]),
            lerp(t[0], v[i + 2], v[i + 3]),
        )
    };
    lerp(t[2], side(0), side(4))
}

fn smooth(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Keeps far coordinates small enough for the fractions to stay exact.
fn wrap(v: f64) -> f64 {
    const HALF: f64 = (PERIOD / 2.0).next_down();
    if (-HALF..HALF).contains(&v) {
        return v;
    }
    v - (v / PERIOD + 0.5).floor() * PERIOD
}

/// One octave.
struct Perlin {
    offset: [f64; 3],
    table: [u8; 256],
    /// Height of the steps the noise has along y, 0 without.
    steps: f64,
}

/// A coordinate in the lattice.
#[derive(Clone, Copy)]
struct At {
    cell: i32,
    part: f32,
    smooth: f32,
}

impl At {
    fn new(v: f64) -> Self {
        let cell = v.floor() as i32;
        let part = (v - f64::from(cell)) as f32;
        Self {
            cell,
            part,
            smooth: smooth(part),
        }
    }
}

/// The corners of one cell: value at y 0 and change along y.
type Corners = ([f32; 8], [f32; 8]);

impl Perlin {
    fn new(random: &mut impl Random, steps: f64) -> Self {
        let offset = std::array::from_fn(|_| random.double() * 256.0);
        let mut table = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            let j = random.below(256 - i as i32) as usize;
            table.swap(i, i + j);
        }
        Self {
            offset,
            table,
            steps,
        }
    }

    fn look(&self, i: i32) -> i32 {
        i32::from(self.table[(i & 255) as usize])
    }

    fn corners(&self, x: At, y: i32, z: At) -> Corners {
        let (left, right) = (self.look(x.cell), self.look(x.cell + 1));
        let columns = [
            self.look(left + y),
            self.look(right + y),
            self.look(left + y + 1),
            self.look(right + y + 1),
        ];
        let mut out = ([0.0; 8], [0.0; 8]);
        for i in 0..8 {
            let far = (i >> 2) as i32;
            let g = GRADIENTS[(self.look(columns[i & 3] + z.cell + far) & 15) as usize];
            let (dx, dz) = (x.part - (i & 1) as f32, z.part - far as f32);
            out.0[i] = g[0] * dx + g[2] * dz;
            out.1[i] = g[1];
        }
        out
    }

    /// Adds the octave to a column; `at` is the coordinates already scaled.
    fn add_column(&self, out: &mut [f32], x: f64, z: f64, y: impl Fn(usize) -> f64, scale: f32) {
        let x = At::new(wrap(x) + self.offset[0]);
        let z = At::new(wrap(z) + self.offset[2]);
        let mut cell = i32::MIN;
        let mut corners = ([0.0; 8], [0.0; 8]);
        for (i, out) in out.iter_mut().enumerate() {
            let scaled = y(i);
            let y = wrap(scaled) + self.offset[1];
            let floor = y.floor();
            let part = y - floor;
            if floor as i32 != cell {
                cell = floor as i32;
                corners = self.corners(x, cell, z);
            }
            let height = if self.steps == 0.0 {
                part as f32
            } else {
                (part - self.step_below(scaled, part)) as f32
            };
            let (base, rise) = &corners;
            let v = std::array::from_fn(|i| {
                base[i] + rise[i] * (height - if i & 2 == 0 { 0.0 } else { 1.0 })
            });
            *out += scale * lerp3([x.smooth, smooth(part as f32), z.smooth], v);
        }
    }

    fn step_below(&self, y: f64, part: f64) -> f64 {
        let v = if y >= 0.0 && y < part { y } else { part };
        (v / self.steps + 1.000_000_011_686_097_4e-7).floor() * self.steps
    }
}

struct Layer {
    frequency: f64,
    amplitude: f32,
    octave: Perlin,
}

/// A sum of octaves.
pub struct Noise(Vec<Layer>);

impl Noise {
    /// A noise from the game's data.
    pub fn new(random: &mut Xoroshiro, data: &Value) -> Self {
        Self::from_halves(&[random.fork(), random.fork()], data)
    }

    /// A noise of its own that does not depend on the world's seed.
    pub fn with_seed(seed: i64, data: &Value) -> Self {
        let mut r = Legacy::new(seed);
        Self::from_halves(&[LegacyNames::new(&mut r), LegacyNames::new(&mut r)], data)
    }

    fn from_halves<N: Names>(halves: &[N; 2], data: &Value) -> Self {
        let number = |key: &str| data[key].as_f64();
        let first = number("base_octave").unwrap_or(0.0) as i32;
        let count = number("octave_count").unwrap_or(1.0) as i32;
        let base = number("base_amplitude").unwrap_or(1.0);
        let modifiers = data["amplitude_modifiers"].as_array();

        let mut frequency = 2f64.powi(first);
        let mut amplitude = base * (0.5f64.powi(1 - count) / (0.5f64.powi(-count) - 1.0));
        let mut octaves = Vec::new();
        for i in 0..count {
            let modifier = modifiers.map_or(1.0, |m| m[i as usize].as_f64().unwrap_or(1.0));
            if modifier != 0.0 {
                octaves.push((first + i, frequency, amplitude * modifier));
            }
            frequency *= 2.0;
            amplitude *= 0.5;
        }
        let sum: f64 = octaves.iter().map(|o| o.2.abs()).sum();
        let deviation = octaves
            .iter()
            .map(|o| (DEVIATION * o.2.abs()).powi(2))
            .sum::<f64>()
            .sqrt();
        let normal = sum * 0.333_333_333_333_333_3 / (deviation * 2f64.sqrt());

        let mut layers = Vec::new();
        for (index, frequency, amplitude) in octaves {
            for (half, faster) in halves.iter().zip([1.0, SECOND_HALF]) {
                let mut random = half.called(&format!("octave_{index}"));
                layers.push(Layer {
                    frequency: frequency * faster,
                    amplitude: (normal * amplitude) as f32,
                    octave: Perlin::new(&mut random, 0.0),
                });
            }
        }
        Self(layers)
    }

    /// Octaves with steps along y, whose frequencies go down.
    pub fn stepped(random: &mut impl Random, first: i32, steps: f64, factor: f64) -> Self {
        let count = 1 - first;
        let mut amplitude = factor / (2f64.powi(count) - 1.0);
        let mut frequency = 1.0;
        let layers = (0..count).map(|_| {
            let layer = Layer {
                frequency,
                amplitude: amplitude as f32,
                octave: Perlin::new(random, steps * frequency),
            };
            frequency /= 2.0;
            amplitude *= 2.0;
            layer
        });
        Self(layers.collect())
    }

    /// Adds the noise to a column of blocks.
    pub fn add_column(&self, out: &mut [f32], x: f64, z: f64, y: impl Fn(usize) -> f64) {
        for l in &self.0 {
            let f = l.frequency;
            l.octave
                .add_column(out, x * f, z * f, |i| y(i) * f, l.amplitude);
        }
    }

    pub fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        let mut out = [0.0];
        self.add_column(&mut out, x, z, |_| y);
        out[0]
    }
}

/// Two-dimensional simplex noise, used for temperatures.
pub struct Simplex([u8; 256]);

impl Simplex {
    pub fn new(random: &mut impl Random) -> Self {
        Self(Perlin::new(random, 0.0).table)
    }

    pub fn get(&self, x: f64, z: f64) -> f32 {
        let root = 3f64.sqrt();
        let (skew, unskew) = (0.5 * (root - 1.0), (3.0 - root) / 6.0);
        let s = (x + z) * skew;
        let (i, j) = ((x + s).floor() as i32, (z + s).floor() as i32);
        let t = f64::from(i + j) * unskew;
        let (x0, z0) = (x - (f64::from(i) - t), z - (f64::from(j) - t));
        let (di, dj) = if x0 > z0 { (1, 0) } else { (0, 1) };
        let look = |i: i32| i32::from(self.0[(i & 255) as usize]);
        let (i, j) = (i & 255, j & 255);
        let corner = |di: i32, dj: i32, x: f64, z: f64| {
            let g = GRADIENTS[(look(i + di + look(j + dj)) % 12) as usize];
            let near = 0.5 - x * x - z * z;
            if near < 0.0 {
                return 0.0;
            }
            let near = near * near;
            near * near * (f64::from(g[0]) * x + f64::from(g[1]) * z)
        };
        let sum = corner(0, 0, x0, z0)
            + corner(
                di,
                dj,
                x0 - f64::from(di) + unskew,
                z0 - f64::from(dj) + unskew,
            )
            + corner(1, 1, x0 - 1.0 + 2.0 * unskew, z0 - 1.0 + 2.0 * unskew);
        (70.0 * sum) as f32
    }
}
