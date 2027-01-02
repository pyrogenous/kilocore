//! How the ground makes room for structures: it rises to their floors and gives way
//! above them.

use super::template::Bounds;
use std::sync::LazyLock;

/// What a structure does to the ground around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapt {
    None,
    Thin,
    Box,
    Bury,
    Encapsulate,
}

impl Adapt {
    pub fn by_name(name: Option<&str>) -> Self {
        match name {
            Some("beard_thin") => Adapt::Thin,
            Some("beard_box") => Adapt::Box,
            Some("bury") => Adapt::Bury,
            Some("encapsulate") => Adapt::Encapsulate,
            _ => Adapt::None,
        }
    }
}

pub const REACH: i32 = 12;
const WIDE: usize = 24;

/// By z, x and y.
static KERNEL: LazyLock<Vec<f32>> = LazyLock::new(|| {
    let far = |i: usize| (i as i32 - REACH) as f64;
    let all = (0..WIDE * WIDE * WIDE).map(|i| {
        let (z, x, y) = (i / WIDE / WIDE, i / WIDE % WIDE, i % WIDE);
        let squares = far(x).powi(2) + (far(y) + 0.5).powi(2) + far(z).powi(2);
        (-squares / 16.0).exp() as f32
    });
    all.collect()
});

#[derive(Default)]
pub struct Beard {
    pub boxes: Vec<(Bounds, Adapt, i32)>,
    pub joints: Vec<[i32; 3]>,
}

fn kernel(x: i32, y: i32, z: i32, height: i32) -> f64 {
    let at = [z, x, y].map(|v| usize::try_from(v + REACH).ok().filter(|v| *v < WIDE));
    let [Some(k), Some(i), Some(j)] = at else {
        return 0.0;
    };
    let h = f64::from(height) + 0.5;
    let squares = f64::from(x * x) + h * h + f64::from(z * z);
    let slope = -h / (squares / 2.0).sqrt() / 2.0;
    slope * f64::from(KERNEL[(k * WIDE + i) * WIDE + j])
}

fn bury(x: f64, y: f64, z: f64) -> f64 {
    let far = (x * x + y * y + z * z).sqrt();
    1.0 - (far / 6.0).clamp(0.0, 1.0)
}

impl Beard {
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty() && self.joints.is_empty()
    }

    /// Above this it changes nothing that is not air already.
    pub fn top(&self) -> i32 {
        let boxes = self.boxes.iter().map(|(b, adapt, _)| match adapt {
            Adapt::Encapsulate | Adapt::Bury => b.max[1] + REACH,
            _ => b.min[1] + REACH,
        });
        let joints = self.joints.iter().map(|j| j[1] + REACH);
        boxes.chain(joints).max().unwrap_or(i32::MIN)
    }

    /// What is added to the density of a block.
    pub fn at(&self, x: i32, y: i32, z: i32) -> f32 {
        let mut sum = 0.0;
        for (b, adapt, floor) in &self.boxes {
            let out = |i: usize, v: i32| (b.min[i] - v).max(v - b.max[i]).max(0);
            let (dx, dz) = (out(0, x), out(2, z));
            let up = y - (b.min[1] + floor);
            let [fx, fz] = [dx, dz].map(f64::from);
            sum += match adapt {
                Adapt::None => 0.0,
                Adapt::Bury => bury(fx, f64::from(up) / 2.0, fz),
                Adapt::Thin => kernel(dx, up, dz, up) * 0.8,
                Adapt::Box => {
                    let dy = (-up).max(y - b.max[1]).max(0);
                    kernel(dx, dy, dz, up) * 0.8
                }
                Adapt::Encapsulate => {
                    let dy = f64::from(out(1, y));
                    bury(fx / 2.0, dy / 2.0, fz / 2.0) * 0.8
                }
            };
        }
        for [jx, jy, jz] in &self.joints {
            sum += kernel(x - jx, y - jy, z - jz, y - jy) * 0.4;
        }
        sum as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ground_rises_to_the_floor() {
        let b = Beard {
            boxes: vec![(Bounds::of([0, 70, 0], [9, 80, 9]), Adapt::Thin, 1)],
            joints: Vec::new(),
        };
        assert!(b.at(5, 69, 5) > 0.3 && b.at(5, 73, 5) < -0.1);
        assert!(b.at(14, 69, 5) > 0.0 && b.at(14, 69, 5) < b.at(5, 69, 5));
        assert_eq!(b.at(30, 69, 5), 0.0);
        assert_eq!(b.at(5, b.top() + 1, 5).max(0.0), 0.0);
    }
}
