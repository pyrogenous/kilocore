//! The random sequences vanilla worlds are made from. Every result has to be bit for
//! bit the same as in the game, or the same seed gives another world.

use md5::{Digest, Md5};

const GOLDEN: u64 = 0x9e37_79b9_7f4a_7c15;
const SILVER: u64 = 0x6a09_e667_f3bc_c909;

fn mix(mut v: u64) -> u64 {
    v = (v ^ v >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v = (v ^ v >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ v >> 31
}

/// What the game asks of a random sequence.
pub trait Random {
    /// The next `n` (at most 32) bits.
    fn bits(&mut self, n: u32) -> i32;
    fn next_long(&mut self) -> i64 {
        let high = i64::from(self.bits(32)) << 32;
        high.wrapping_add(i64::from(self.bits(32)))
    }

    /// From 0 to `bound` (which must be positive), without `bound` itself.
    fn below(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.bits(31))) >> 31) as i32;
        }
        loop {
            let bits = self.bits(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    /// From 0 to 1, without 1 itself.
    fn float(&mut self) -> f32 {
        self.bits(24) as f32 * 5.960_464_5e-8
    }

    fn double(&mut self) -> f64 {
        let high = i64::from(self.bits(26)) << 27;
        (high + i64::from(self.bits(27))) as f64 * 1.110_223_024_625_156_5e-16
    }

    fn boolean(&mut self) -> bool {
        self.bits(1) != 0
    }

    /// Where the second half of a pair of normally distributed numbers waits.
    fn spare(&mut self) -> &mut Option<f64>;

    /// Normally distributed with a deviation of 1.
    fn gaussian(&mut self) -> f64 {
        if let Some(v) = self.spare().take() {
            return v;
        }
        loop {
            let a = 2.0 * self.double() - 1.0;
            let b = 2.0 * self.double() - 1.0;
            let r = a * a + b * b;
            if r < 1.0 && r != 0.0 {
                let m = (-2.0 * r.ln() / r).sqrt();
                *self.spare() = Some(b * m);
                return a * m;
            }
        }
    }

    /// Both ends are possible. Takes a number even if they are the same.
    fn within(&mut self, min: i32, max: i32) -> i32 {
        self.below(max - min + 1) + min
    }

    /// Both ends are possible; `min` if there is nothing between them.
    fn between(&mut self, min: i32, max: i32) -> i32 {
        if min >= max {
            return min;
        }
        self.below(max - min + 1) + min
    }

    fn float_between(&mut self, min: f32, max: f32) -> f32 {
        self.float() * (max - min) + min
    }
}

/// Xoroshiro128++.
#[derive(Debug, Clone)]
pub struct Xoroshiro {
    lo: u64,
    hi: u64,
    spare: Option<f64>,
}

impl Xoroshiro {
    pub fn new(seed: i64) -> Self {
        let lo = seed as u64 ^ SILVER;
        Self::from_parts(mix(lo), mix(lo.wrapping_add(GOLDEN)))
    }

    fn from_parts(lo: u64, hi: u64) -> Self {
        let (lo, hi) = if lo | hi == 0 {
            (GOLDEN, SILVER)
        } else {
            (lo, hi)
        };
        Self {
            lo,
            hi,
            spare: None,
        }
    }

    fn next(&mut self) -> u64 {
        let (lo, mut hi) = (self.lo, self.hi);
        let out = lo.wrapping_add(hi).rotate_left(17).wrapping_add(lo);
        hi ^= lo;
        self.lo = lo.rotate_left(49) ^ hi ^ hi << 21;
        self.hi = hi.rotate_left(28);
        out
    }

    pub fn fork(&mut self) -> Positional {
        Positional {
            lo: self.next(),
            hi: self.next(),
        }
    }
}

impl Random for Xoroshiro {
    fn bits(&mut self, n: u32) -> i32 {
        (self.next() >> (64 - n)) as i32
    }

    fn next_long(&mut self) -> i64 {
        self.next() as i64
    }

    fn below(&mut self, bound: i32) -> i32 {
        let bound = bound as u32;
        let mut product = u64::from(self.next() as u32) * u64::from(bound);
        if (product as u32) < bound {
            let uneven = bound.wrapping_neg() % bound;
            while (product as u32) < uneven {
                product = u64::from(self.next() as u32) * u64::from(bound);
            }
        }
        (product >> 32) as i32
    }

    fn float(&mut self) -> f32 {
        (self.next() >> 40) as f32 * 5.960_464_5e-8
    }

    fn double(&mut self) -> f64 {
        (self.next() >> 11) as f64 * 1.110_223_024_625_156_5e-16
    }

    fn boolean(&mut self) -> bool {
        self.next() & 1 != 0
    }

    fn spare(&mut self) -> &mut Option<f64> {
        &mut self.spare
    }
}

/// Makes the sequence that belongs to a position or a name.
#[derive(Debug, Clone, Copy)]
pub struct Positional {
    lo: u64,
    hi: u64,
}

impl Positional {
    pub fn at(self, x: i32, y: i32, z: i32) -> Xoroshiro {
        Xoroshiro::from_parts(position_seed(x, y, z) as u64 ^ self.lo, self.hi)
    }

    pub fn named(self, name: &str) -> Xoroshiro {
        let hash = Md5::digest(name.as_bytes());
        let part = |i: usize| u64::from_be_bytes(std::array::from_fn(|j| hash[i + j]));
        Xoroshiro::from_parts(part(0) ^ self.lo, part(8) ^ self.hi)
    }
}

pub fn position_seed(x: i32, y: i32, z: i32) -> i64 {
    let v = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    v.wrapping_mul(v)
        .wrapping_mul(42_317_861)
        .wrapping_add(v.wrapping_mul(11))
        >> 16
}

/// The generator of `java.util.Random`, which older parts of the game still use.
#[derive(Debug, Clone)]
pub struct Legacy {
    state: u64,
    spare: Option<f64>,
}

impl Legacy {
    const MULTIPLIER: u64 = 25_214_903_917;
    const MASK: u64 = (1 << 48) - 1;

    pub fn new(seed: i64) -> Self {
        Self {
            state: (seed as u64 ^ Self::MULTIPLIER) & Self::MASK,
            spare: None,
        }
    }

    /// The sequence for something large, such as a cave, that starts in this chunk.
    pub fn for_large_feature(seed: i64, x: i32, z: i32) -> Self {
        let mut r = Self::new(seed);
        let (a, b) = (r.next_long(), r.next_long());
        Self::new(i64::from(x).wrapping_mul(a) ^ i64::from(z).wrapping_mul(b) ^ seed)
    }
}

impl Random for Legacy {
    fn bits(&mut self, n: u32) -> i32 {
        self.state = self.state.wrapping_mul(Self::MULTIPLIER).wrapping_add(11) & Self::MASK;
        (self.state >> (48 - n)) as i32
    }

    fn spare(&mut self) -> &mut Option<f64> {
        &mut self.spare
    }
}

/// The sequence that places trees, ores and the like: numbers of the new generator, cut
/// into results the old way.
pub struct Dice {
    source: Xoroshiro,
    spare: Option<f64>,
}

impl Dice {
    /// For a chunk, by the block where it begins. Also returns the seed that the
    /// sequences of its features are made from.
    pub fn for_chunk(seed: i64, x: i32, z: i32) -> (Self, i64) {
        let mut dice = Self {
            source: Xoroshiro::new(seed),
            spare: None,
        };
        let (a, b) = (dice.next_long() | 1, dice.next_long() | 1);
        let (x, z) = (i64::from(x), i64::from(z));
        let own = x.wrapping_mul(a).wrapping_add(z.wrapping_mul(b)) ^ seed;
        (dice, own)
    }

    pub fn start_feature(&mut self, chunk_seed: i64, index: usize, step: usize) {
        let seed = chunk_seed.wrapping_add((index + 10_000 * step) as i64);
        self.source = Xoroshiro::new(seed);
    }
}

impl Random for Dice {
    fn bits(&mut self, n: u32) -> i32 {
        (self.source.next_long() as u64 >> (64 - n)) as i32
    }

    fn spare(&mut self) -> &mut Option<f64> {
        &mut self.spare
    }
}

/// A source of sequences that are found by name.
pub trait Names {
    type Random: Random;
    fn called(&self, name: &str) -> Self::Random;
}

impl Names for Positional {
    type Random = Xoroshiro;
    fn called(&self, name: &str) -> Xoroshiro {
        self.named(name)
    }
}

/// The same for the old generator.
pub struct LegacyNames(i64);

impl LegacyNames {
    pub fn new(random: &mut Legacy) -> Self {
        Self(random.next_long())
    }
}

impl Names for LegacyNames {
    type Random = Legacy;
    fn called(&self, name: &str) -> Legacy {
        let hash = name.encode_utf16().fold(0i32, |h, c| {
            h.wrapping_mul(31).wrapping_add(i32::from(c as i16))
        });
        Legacy::new(i64::from(hash) ^ self.0)
    }
}
