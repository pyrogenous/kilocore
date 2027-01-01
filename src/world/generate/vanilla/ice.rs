//! Icebergs.

use super::blocks::{Pos, Side, add, up};
use super::features::is_water;
use super::random::{Dice, Random};
use super::region::{Region, SEA};
use crate::data::{BlockState, block};
use std::f64::consts::{FRAC_PI_2, PI};

fn squared(v: i32) -> f32 {
    (v * v) as f32
}

/// How wide a round iceberg is at a height.
fn round(r: &mut Dice, y: i32, height: i32, width: i32) -> i32 {
    let steep = 3.5 - r.float();
    let mut size = (1.0 - squared(y) / (height as f32 * steep)) * width as f32;
    if height > 15 + r.below(5) {
        let y = if y < 3 + r.below(6) { y / 2 } else { y };
        size = (1.0 - y as f32 / (height as f32 * steep * 0.4)) * width as f32;
    }
    (size / 2.0).ceil() as i32
}

fn long(y: i32, height: i32, width: i32) -> i32 {
    let size = (1.0 - squared(y) / height as f32) * width as f32;
    (size / 2.0).ceil() as i32
}

/// The same under water.
fn below(r: &mut Dice, y: i32, height: i32, width: i32) -> i32 {
    let steep = 1.0 + r.float() / 2.0;
    let size = (1.0 - y as f32 / (height as f32 * steep)) * width as f32;
    (size / 2.0).ceil() as i32
}

/// Less than zero inside.
fn ellipse(x: i32, z: i32, middle: [i32; 2], size: [i32; 2], angle: f64) -> f64 {
    let (x, z) = (f64::from(x - middle[0]), f64::from(z - middle[1]));
    let (sin, cos) = (angle.sin(), angle.cos());
    let a = (x * cos - z * sin) / f64::from(size[0]);
    let b = (x * sin + z * cos) / f64::from(size[1]);
    a * a + b * b - 1.0
}

fn is_ice(s: BlockState) -> bool {
    matches!(
        s.block(),
        block::PACKED_ICE | block::SNOW_BLOCK | block::BLUE_ICE
    )
}

/// The shape of an iceberg.
struct Berg {
    ice: BlockState,
    snow: bool,
    long: bool,
    angle: f64,
    size: [i32; 2],
}

pub fn iceberg(ice: BlockState, w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let p = [p[0], SEA, p[2]];
    let snow = r.double() > 0.7;
    let angle = r.double() * 2.0 * PI;
    let size = [11 - r.below(5), 3 + r.below(3)];
    let is_long = r.double() > 0.7;
    let mut height = if is_long {
        r.below(6) + 6
    } else {
        r.below(15) + 3
    };
    if !is_long && r.double() > 0.9 {
        height += r.below(19) + 7;
    }
    let depth = (height + r.below(11)).min(18);
    let width = (height + r.below(7) - r.below(5)).min(11);
    let reach = if is_long { size[0] } else { 11 };
    let berg = Berg {
        ice,
        snow,
        long: is_long,
        angle,
        size,
    };
    for x in -reach..reach {
        for z in -reach..reach {
            for y in 0..height {
                let radius = if is_long {
                    long(y, height, width)
                } else {
                    round(r, y, height, width)
                };
                if is_long || x < radius {
                    berg.block(w, r, p, [x, y, z], height, radius, reach);
                }
            }
        }
    }
    smooth(w, p, height, if is_long { size[0] } else { width / 2 });
    for x in -reach..reach {
        for z in -reach..reach {
            for y in (1 - depth..=-1).rev() {
                let wide = if is_long {
                    let part = 1.0 - squared(y) / (depth as f32 * 8.0);
                    (reach as f32 * part).ceil() as i32
                } else {
                    reach
                };
                let radius = below(r, -y, depth, width);
                if x < radius {
                    berg.block(w, r, p, [x, y, z], depth, radius, wide);
                }
            }
        }
    }
    if r.double() > if is_long { 0.1 } else { 0.7 } {
        berg.cut(w, r, p, width, height);
    }
    true
}

impl Berg {
    #[expect(
        clippy::too_many_arguments,
        reason = "a place in a shape of its own size"
    )]
    fn block(
        &self,
        w: &mut Region,
        r: &mut Dice,
        p: Pos,
        [x, y, z]: Pos,
        height: i32,
        radius: i32,
        reach: i32,
    ) {
        let (inside, skin) = if self.long {
            let mut wide = self.size[1];
            if y > 0 && height - y <= 3 {
                wide -= 4 - (height - y);
            }
            let inside = ellipse(x, z, [0, 0], [reach, wide], self.angle);
            (inside, -0.5)
        } else {
            let rough = 10.0 * r.float().clamp(0.2, 0.8) / radius as f32;
            let inside =
                f64::from(rough) + f64::from(x * x) + f64::from(z * z) - f64::from(radius * radius);
            (inside, 0.0)
        };
        if inside >= 0.0 {
            return;
        }
        let skin = if self.long {
            skin
        } else {
            f64::from(-6 - r.below(3))
        };
        if inside > skin && r.double() > 0.9 {
            return;
        }
        let p = add(p, [x, y, z]);
        let there = w.get(p);
        let free = there.is_air()
            || matches!(there.block(), block::SNOW_BLOCK | block::ICE | block::WATER);
        if !free {
            return;
        }
        let covered = !self.long || r.double() > 0.05;
        let part = if self.long { 3 } else { 2 };
        let from_top = f64::from(height - y);
        let snow = self.snow
            && !is_water(there)
            && from_top <= f64::from(r.below((height / part).max(1))) + f64::from(height) * 0.6
            && covered;
        w.set(
            p,
            if snow {
                block::SNOW_BLOCK.state()
            } else {
                self.ice
            },
        );
    }

    /// Takes a piece out of it.
    fn cut(&self, w: &mut Region, r: &mut Dice, p: Pos, width: i32, height: i32) {
        let mut sign = || if r.boolean() { -1 } else { 1 };
        let signs = [sign(), sign()];
        let half = width / 2;
        let mut off = || {
            let near = r.below((half - 2).max(1));
            if r.boolean() {
                half + 1 - r.below((width - half - 1).max(1))
            } else {
                near
            }
        };
        let mut middle = [off(), off()];
        if self.long {
            middle = [r.below((self.size[0] - 5).max(1)); 2];
        }
        let middle = [signs[0] * middle[0], signs[1] * middle[1]];
        let angle = if self.long {
            self.angle + FRAC_PI_2
        } else {
            r.double() * 2.0 * PI
        };
        for y in 0..height - 3 {
            let radius = round(r, y, height, width);
            self.carve(w, p, y, radius, angle, middle);
        }
        let mut y = -1;
        while y > -height + r.below(5) {
            let radius = below(r, -y, height, width);
            self.carve(w, p, y, radius, angle, middle);
            y -= 1;
        }
    }

    fn carve(&self, w: &mut Region, p: Pos, y: i32, radius: i32, angle: f64, middle: [i32; 2]) {
        let wide = radius + 1 + self.size[0] / 3;
        let narrow = (radius - 3).min(3) + self.size[1] / 2 - 1;
        for x in -wide..wide {
            for z in -wide..wide {
                if ellipse(x, z, middle, [wide, narrow], angle) >= 0.0 {
                    continue;
                }
                let p = add(p, [x, y, z]);
                if !is_ice(w.get(p)) {
                    continue;
                }
                if y < 0 {
                    w.set(p, block::WATER.state());
                } else {
                    w.set(p, BlockState::AIR);
                    if w.get(up(p, 1)).block() == block::SNOW {
                        w.set(up(p, 1), BlockState::AIR);
                    }
                }
            }
        }
    }
}

/// Takes away blocks that hang in the air or stand out.
fn smooth(w: &mut Region, p: Pos, height: i32, size: i32) {
    for x in -size..=size {
        for z in -size..=size {
            for y in 0..=height {
                let p = add(p, [x, y, z]);
                let s = w.get(p);
                if !is_ice(s) && s.block() != block::SNOW {
                    continue;
                }
                if w.is_air(up(p, -1)) {
                    w.set(p, BlockState::AIR);
                    w.set(up(p, 1), BlockState::AIR);
                } else if is_ice(s) {
                    let open = Side::AROUND.iter().filter(|d| !is_ice(w.get(d.from(p))));
                    if open.count() >= 3 {
                        w.set(p, BlockState::AIR);
                    }
                }
            }
        }
    }
}

/// Blue ice under packed ice.
pub fn blue_ice(w: &mut Region, r: &mut Dice, p: Pos) -> bool {
    let block_at = |w: &Region, p: Pos| w.get(p).block();
    if p[1] > SEA - 1 || !is_water(w.get(p)) && !is_water(w.get(up(p, -1))) {
        return false;
    }
    let mut sides = Side::ALL.iter().filter(|d| **d != Side::Down);
    if !sides.any(|d| block_at(w, d.from(p)) == block::PACKED_ICE) {
        return false;
    }
    let blue = block::BLUE_ICE.state();
    w.set(p, blue);
    for _ in 0..200 {
        let y = r.below(5) - r.below(6);
        let wide = if y < 2 { 3 + y / 2 } else { 3 };
        if wide < 1 {
            continue;
        }
        let x = r.below(wide) - r.below(wide);
        let at = add(p, [x, y, r.below(wide) - r.below(wide)]);
        let s = w.get(at);
        let free = s.is_air() || matches!(s.block(), block::WATER | block::PACKED_ICE | block::ICE);
        let blue_near = Side::ALL
            .iter()
            .any(|d| block_at(w, d.from(at)) == block::BLUE_ICE);
        if free && blue_near {
            w.set(at, blue);
        }
    }
    true
}
