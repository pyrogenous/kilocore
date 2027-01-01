//! The functions that say how solid the ground is, and everything else that varies
//! over the world: temperature, erosion, the height of the surface.
//!
//! The game's data describes them as trees. Here the trees become a list of steps in
//! which equal parts exist only once, and each step only works along the axes its
//! result depends on. Values of whole volumes and of single blocks differ in the last
//! bits where something is interpolated, so both ways exist, as in the game.

use super::noise::{Noise, lerp, lerp3};
use super::random::Positional;
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;

pub type Id = usize;

const X: u8 = 1;
const Y: u8 = 2;
const Z: u8 = 4;

/// The blocks at regular distances in a box. Values are ordered by z, x, y.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    pub min: [i32; 3],
    pub step: [i32; 3],
    pub size: [usize; 3],
}

impl Volume {
    fn block(&self, axis: usize, i: usize) -> i32 {
        self.min[axis] + i as i32 * self.step[axis]
    }

    /// Only the axes something depends on; the others stay at 0.
    fn along(&self, axes: u8) -> Self {
        let mut v = *self;
        for axis in 0..3 {
            if axes & 1 << axis == 0 {
                (v.min[axis], v.size[axis]) = (0, 1);
            }
        }
        v
    }

    pub fn len(&self) -> usize {
        self.size.iter().product()
    }

    pub fn index(&self, x: usize, y: usize, z: usize) -> usize {
        (z * self.size[0] + x) * self.size[1] + y
    }
}

/// Values along the axes they depend on.
#[derive(Clone)]
pub struct Values {
    size: [usize; 3],
    values: Rc<Vec<f32>>,
}

impl Values {
    /// By place in the volume it was made for.
    pub fn get(&self, x: usize, y: usize, z: usize) -> f32 {
        self.column(x, z)[if self.size[1] == 1 { 0 } else { y }]
    }

    /// The values along y, or the only one if they are all the same.
    pub fn column(&self, x: usize, z: usize) -> &[f32] {
        let x = if self.size[0] == 1 { 0 } else { x };
        let z = if self.size[2] == 1 { 0 } else { z };
        let start = (z * self.size[0] + x) * self.size[1];
        &self.values[start..start + self.size[1]]
    }
}

#[derive(Debug, Clone, Copy)]
enum Unary {
    Abs,
    Square,
    Cube,
    Negate,
    Half,
    Quarter,
    Squeeze,
}

impl Unary {
    fn of(self, v: f32) -> f32 {
        let leaky = |factor: f32| if v > 0.0 { v } else { v * factor };
        match self {
            Unary::Abs => v.abs(),
            Unary::Square => v * v,
            Unary::Cube => v * v * v,
            Unary::Negate => -v,
            Unary::Half => leaky(0.5),
            Unary::Quarter => leaky(0.25),
            Unary::Squeeze => {
                let c = v.clamp(-1.0, 1.0);
                c / 2.0 - c * c * c / 24.0
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
}

impl Binary {
    fn of(self, a: f32, b: f32) -> f32 {
        match self {
            Binary::Add => a + b,
            Binary::Sub => a - b,
            Binary::Mul => a * b,
            Binary::Div => a / b,
            Binary::Min => a.min(b),
            Binary::Max => a.max(b),
        }
    }
}

#[derive(Debug)]
enum Spline {
    Constant(f32),
    Points {
        /// Index in the list of inputs.
        input: usize,
        points: Vec<(f32, Spline, f32)>,
    },
}

impl Spline {
    fn at(&self, inputs: &mut impl FnMut(usize) -> f32) -> f32 {
        let (input, points) = match self {
            Spline::Constant(v) => return *v,
            Spline::Points { input, points } => (*input, points),
        };
        let v = inputs(input);
        let next = points.partition_point(|p| p.0 <= v);
        if next == 0 || next == points.len() {
            let (place, value, slope) = &points[next.saturating_sub(1)];
            let value = value.at(inputs);
            return if *slope == 0.0 {
                value
            } else {
                value + slope * (v - place)
            };
        }
        let (a, b) = (&points[next - 1], &points[next]);
        let width = b.0 - a.0;
        let t = (v - a.0) / width;
        let (from, to) = (a.1.at(inputs), b.1.at(inputs));
        let rise = a.2 * width - (to - from);
        let fall = -b.2 * width + (to - from);
        lerp(t, from, to) + t * (1.0 - t) * lerp(t, rise, fall)
    }
}

/// One step; the numbers in it are earlier steps.
#[derive(Debug)]
enum Op {
    Constant(f32),
    Gradient {
        axis: usize,
        range: [i32; 2],
        from: i32,
        start: f32,
        factor: f32,
    },
    Noise {
        noise: usize,
        xz: f64,
        y: f64,
        shift: Option<[Id; 2]>,
    },
    ShiftA(usize),
    ShiftB(usize),
    Unary(Unary, Id),
    Binary(Binary, Id, Id),
    Clamp(Id, f32, f32),
    /// How far, from and to.
    Lerp(Id, Id, Id),
    /// Input, lowest, highest, then what it is inside and outside.
    Range(Id, [f32; 2], Id, Id),
    /// Input, limits, and one more result than limits.
    Interval(Id, Vec<f32>, Vec<Id>),
    Spline(Vec<Id>, Spline),
    Interpolated(Id, [i32; 2]),
    TopSurface {
        density: Id,
        top: Id,
        bottom: i32,
        step: i32,
    },
    Slice(Id, usize, i32),
}

/// Every function of a world.
pub struct Graph {
    ops: Vec<(Op, u8)>,
    noises: Vec<Noise>,
}

/// Turns the game's data into a [`Graph`].
pub struct Builder<'a> {
    functions: &'a Value,
    noise_data: &'a Value,
    random: Positional,
    graph: Graph,
    named: HashMap<String, Id>,
    known: HashMap<String, Id>,
    noises: HashMap<String, usize>,
}

/// Without `minecraft:`.
pub fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

fn float(v: &Value) -> f32 {
    v.as_f64().expect("a number in the generator's data") as f32
}

fn int(v: &Value) -> i32 {
    v.as_i64().expect("an integer in the generator's data") as i32
}

impl<'a> Builder<'a> {
    pub fn new(functions: &'a Value, noise_data: &'a Value, random: Positional) -> Self {
        Self {
            functions,
            noise_data,
            random,
            graph: Graph {
                ops: Vec::new(),
                noises: Vec::new(),
            },
            named: HashMap::new(),
            known: HashMap::new(),
            noises: HashMap::new(),
        }
    }

    pub fn finish(self) -> Graph {
        self.graph
    }

    fn axes(&self, id: Id) -> u8 {
        self.graph.ops[id].1
    }

    fn add(&mut self, op: Op, axes: u8) -> Id {
        let key = format!("{op:?}");
        if let Some(id) = self.known.get(&key) {
            return *id;
        }
        self.graph.ops.push((op, axes));
        let id = self.graph.ops.len() - 1;
        self.known.insert(key, id);
        id
    }

    fn noise(&mut self, v: &Value) -> usize {
        let name = v.as_str().expect("the name of a noise");
        if let Some(i) = self.noises.get(name) {
            return *i;
        }
        let noise = make_noise(self.noise_data, self.random, name);
        self.graph.noises.push(noise);
        let i = self.graph.noises.len() - 1;
        self.noises.insert(name.to_owned(), i);
        i
    }

    pub fn function(&mut self, v: &Value) -> Id {
        match v {
            Value::String(name) => {
                if let Some(id) = self.named.get(name) {
                    return *id;
                }
                let functions = self.functions;
                let id = self.function(&functions[short(name)]);
                self.named.insert(name.clone(), id);
                id
            }
            Value::Number(_) => self.add(Op::Constant(float(v)), 0),
            _ => self.operation(v),
        }
    }

    fn binary(&mut self, op: Binary, v: &Value) -> Id {
        let (a, b) = (self.function(&v["left"]), self.function(&v["right"]));
        let axes = self.axes(a) | self.axes(b);
        self.add(Op::Binary(op, a, b), axes)
    }

    fn unary(&mut self, op: Unary, v: &Value) -> Id {
        let input = self.function(&v["input"]);
        let axes = self.axes(input);
        self.add(Op::Unary(op, input), axes)
    }

    fn operation(&mut self, v: &Value) -> Id {
        let kind = short(v["type"].as_str().unwrap_or_default());
        match kind {
            // Equal parts are shared anyway.
            "cache" => self.function(&v["input"]),
            // Only matters next to chunks of versions before 1.18.
            "blend_density" => self.function(&v["input"]),
            "blend_alpha" => self.add(Op::Constant(1.0), 0),
            "blend_offset" => self.add(Op::Constant(0.0), 0),
            // The ground around structures, which are not generated yet.
            "beardifier" => self.add(Op::Constant(0.0), 0),
            "gradient" => {
                let axis = ["x", "y", "z"]
                    .iter()
                    .position(|a| v["axis"] == **a)
                    .expect("an axis");
                let (a, b) = (int(&v["from_coordinate"]), int(&v["to_coordinate"]));
                let (start, end) = (float(&v["from_value"]), float(&v["to_value"]));
                let op = Op::Gradient {
                    axis,
                    range: [a.min(b), a.max(b)],
                    from: a,
                    start,
                    factor: (end - start) / (b - a) as f32,
                };
                self.add(op, 1 << axis)
            }
            "noise" => {
                let noise = self.noise(&v["noise"]);
                let scale = |key: &str| v[key].as_f64().unwrap_or(1.0);
                let (xz, y) = (scale("xz_scale"), scale("y_scale"));
                let shift = v.get("shift_x").map(|x| {
                    assert!(v.get("shift_y").is_none(), "noises shifted along y");
                    [self.function(x), self.function(&v["shift_z"])]
                });
                let axes = shift.iter().flatten().fold(0, |a, s| a | self.axes(*s));
                let own = if xz == 0.0 { 0 } else { X | Z } | if y == 0.0 { 0 } else { Y };
                let op = Op::Noise {
                    noise,
                    xz,
                    y,
                    shift,
                };
                self.add(op, axes | own)
            }
            "shift_a" | "shift_b" => {
                let noise = self.noise(&v["noise"]);
                let op = if kind == "shift_a" {
                    Op::ShiftA(noise)
                } else {
                    Op::ShiftB(noise)
                };
                self.add(op, X | Z)
            }
            "old_blended_noise" => self.blended_noise(v),
            "abs" => self.unary(Unary::Abs, v),
            "square" => self.unary(Unary::Square, v),
            "cube" => self.unary(Unary::Cube, v),
            "negate" => self.unary(Unary::Negate, v),
            "half_negative" => self.unary(Unary::Half, v),
            "quarter_negative" => self.unary(Unary::Quarter, v),
            "squeeze" => self.unary(Unary::Squeeze, v),
            "add" => self.binary(Binary::Add, v),
            "sub" => self.binary(Binary::Sub, v),
            "mul" => self.binary(Binary::Mul, v),
            "div" => self.binary(Binary::Div, v),
            "min" => self.binary(Binary::Min, v),
            "max" => self.binary(Binary::Max, v),
            "clamp" => {
                let input = self.function(&v["input"]);
                let axes = self.axes(input);
                let op = Op::Clamp(input, float(&v["min"]), float(&v["max"]));
                self.add(op, axes)
            }
            "lerp" => {
                let [t, a, b] = ["alpha", "first", "second"].map(|k| self.function(&v[k]));
                self.lerp(t, a, b)
            }
            "range_choice" => {
                let [input, inside, outside] =
                    ["input", "when_in_range", "when_out_of_range"].map(|k| self.function(&v[k]));
                let axes = self.axes(input) | self.axes(inside) | self.axes(outside);
                let range = [float(&v["min_inclusive"]), float(&v["max_exclusive"])];
                self.add(Op::Range(input, range, inside, outside), axes)
            }
            "interval_select" => {
                let input = self.function(&v["input"]);
                let list = |key: &str| v[key].as_array().expect("a list");
                let limits = list("thresholds").iter().map(float).collect();
                let results: Vec<_> = list("functions").iter().map(|f| self.function(f)).collect();
                let axes = results
                    .iter()
                    .fold(self.axes(input), |a, r| a | self.axes(*r));
                self.add(Op::Interval(input, limits, results), axes)
            }
            "spline" => {
                let mut inputs = Vec::new();
                let spline = self.spline(&v["spline"], &mut inputs);
                let axes = inputs.iter().fold(0, |a, i| a | self.axes(*i));
                self.add(Op::Spline(inputs, spline), axes)
            }
            "interpolated" => {
                let input = self.function(&v["input"]);
                let axes = self.axes(input);
                let cell = [int(&v["cell_size_xz"]), int(&v["cell_size_y"])];
                self.add(Op::Interpolated(input, cell), axes)
            }
            "find_top_surface" => {
                let density = self.function(&v["density"]);
                let top = self.function(&v["upper_bound"]);
                let axes = (self.axes(density) | self.axes(top)) & !Y;
                let op = Op::TopSurface {
                    density,
                    top,
                    bottom: int(&v["lower_bound"]),
                    step: int(&v["cell_height"]),
                };
                self.add(op, axes)
            }
            "slice" => {
                let input = self.function(&v["input"]);
                let axis = ["x", "y", "z"]
                    .iter()
                    .position(|a| v["axis"] == **a)
                    .expect("an axis");
                let axes = self.axes(input);
                if axes & 1 << axis == 0 {
                    return input;
                }
                self.add(
                    Op::Slice(input, axis, int(&v["coordinate"])),
                    axes & !(1 << axis),
                )
            }
            _ => panic!("unknown density function {kind:?}"),
        }
    }

    fn lerp(&mut self, t: Id, a: Id, b: Id) -> Id {
        match self.graph.ops[t].0 {
            Op::Constant(0.0) => a,
            Op::Constant(1.0) => b,
            _ => {
                let axes = self.axes(t) | self.axes(a) | self.axes(b);
                self.add(Op::Lerp(t, a, b), axes)
            }
        }
    }

    fn spline(&mut self, v: &Value, inputs: &mut Vec<Id>) -> Spline {
        if v.is_number() {
            return Spline::Constant(float(v));
        }
        let id = self.function(&v["coordinate"]);
        let input = inputs.iter().position(|i| *i == id).unwrap_or_else(|| {
            inputs.push(id);
            inputs.len() - 1
        });
        let points = v["points"].as_array().expect("the points of a spline");
        let points = points
            .iter()
            .map(|p| {
                let value = self.spline(&p["value"], inputs);
                (float(&p["location"]), value, float(&p["derivative"]))
            })
            .collect();
        Spline::Points { input, points }
    }

    /// The noise terrain had before 1.18, still a part of it.
    fn blended_noise(&mut self, v: &Value) -> Id {
        let number = |key: &str| v[key].as_f64().expect("a number");
        let (xz, y) = (684.412 * number("xz_scale"), 684.412 * number("y_scale"));
        let (xz_factor, y_factor) = (number("xz_factor"), number("y_factor"));
        let steps = y * number("smear_scale_multiplier");
        let mut random = self.random.named("minecraft:terrain");
        let first = self.graph.noises.len();
        for (octave, steps, factor) in [
            (-15, steps, 0.999_984_741_210_937_5),
            (-15, steps, 0.999_984_741_210_937_5),
            (-7, steps / y_factor, 12.75),
        ] {
            let noise = Noise::stepped(&mut random, octave, steps, factor);
            self.graph.noises.push(noise);
        }
        let [low, high] = [first, first + 1].map(|noise| {
            let op = Op::Noise {
                noise,
                xz,
                y,
                shift: None,
            };
            self.add(op, X | Y | Z)
        });
        let main = Op::Noise {
            noise: first + 2,
            xz: xz / xz_factor,
            y: y / y_factor,
            shift: None,
        };
        let main = self.add(main, X | Y | Z);
        let half = self.add(Op::Constant(0.5), 0);
        let t = self.add(Op::Binary(Binary::Add, main, half), X | Y | Z);
        let t = self.add(Op::Clamp(t, 0.0, 1.0), X | Y | Z);
        self.lerp(t, low, high)
    }
}

/// A noise by name, made from the world's seed.
pub fn make_noise(data: &Value, random: Positional, name: &str) -> Noise {
    let data = &data[short(name)];
    assert!(data.is_object(), "no noise {name}");
    Noise::new(&mut random.named(name), data)
}

/// Works out values of volumes and remembers them, and the parts they share.
pub struct Sampler<'a> {
    graph: &'a Graph,
    volumes: Vec<(Volume, Vec<Option<Values>>)>,
    /// What the volumes are parts of.
    whole: Option<Volume>,
}

impl<'a> Sampler<'a> {
    pub fn new(graph: &'a Graph) -> Self {
        Self {
            graph,
            volumes: Vec::new(),
            whole: None,
        }
    }

    /// For looking at a box in parts, which takes less memory: see [`Self::next_part`].
    pub fn of_parts(mut self, whole: Volume) -> Self {
        self.whole = Some(whole);
        self
    }

    pub fn volume(&mut self, id: Id, volume: Volume) -> Values {
        let v = self.place(volume);
        self.get(id, v)
    }

    fn place(&mut self, volume: Volume) -> usize {
        if let Some(i) = self.volumes.iter().position(|v| v.0 == volume) {
            return i;
        }
        self.volumes
            .push((volume, vec![None; self.graph.ops.len()]));
        self.volumes.len() - 1
    }

    fn get(&mut self, id: Id, v: usize) -> Values {
        if let Some(values) = &self.volumes[v].1[id] {
            return values.clone();
        }
        let values = self.work_out(id, v);
        self.volumes[v].1[id] = Some(values.clone());
        values
    }

    fn work_out(&mut self, id: Id, v: usize) -> Values {
        let graph = self.graph;
        let (op, axes) = &graph.ops[id];
        let volume = self.volumes[v].0.along(*axes);
        let size = volume.size;
        // One column after the other.
        let each = |f: &mut dyn FnMut(usize, usize, &mut [f32])| {
            let mut out = vec![0.0; volume.len()];
            for (i, column) in out.chunks_exact_mut(size[1]).enumerate() {
                f(i % size[0], i / size[0], column);
            }
            Values {
                size,
                values: Rc::new(out),
            }
        };
        let y_of = |i: usize| volume.block(1, i);
        match op {
            Op::Constant(c) => each(&mut |_, _, out| out.fill(*c)),
            Op::Gradient { axis, .. } => each(&mut |x, z, out| {
                for (y, out) in out.iter_mut().enumerate() {
                    *out = op.gradient(volume.block(*axis, [x, y, z][*axis]));
                }
            }),
            Op::Noise {
                noise,
                xz,
                y: y_scale,
                shift,
            } => {
                let shift = shift.map(|s| s.map(|s| self.get(s, v)));
                each(&mut |x, z, out| {
                    let mut at = [(0, x), (2, z)].map(|(a, i)| f64::from(volume.block(a, i)) * xz);
                    if let Some(shift) = &shift {
                        at[0] += f64::from(shift[0].get(x, 0, z));
                        at[1] += f64::from(shift[1].get(x, 0, z));
                    }
                    graph.noises[*noise]
                        .add_column(out, at[0], at[1], |i| f64::from(y_of(i)) * y_scale);
                })
            }
            Op::ShiftA(_) | Op::ShiftB(_) => each(&mut |x, z, out| {
                out.fill(graph.shift(op, volume.block(0, x), volume.block(2, z)));
            }),
            Op::Unary(f, a) => {
                let a = self.get(*a, v);
                each(&mut |x, z, out| {
                    for (out, a) in out.iter_mut().zip(a.column(x, z)) {
                        *out = f.of(*a);
                    }
                })
            }
            Op::Clamp(a, min, max) => {
                let a = self.get(*a, v);
                each(&mut |x, z, out| {
                    for (out, a) in out.iter_mut().zip(a.column(x, z)) {
                        *out = a.clamp(*min, *max);
                    }
                })
            }
            Op::Binary(f, a, b) => {
                let (a, b) = (self.get(*a, v), self.get(*b, v));
                each(&mut |x, z, out| match (a.column(x, z), b.column(x, z)) {
                    ([a], b) => zip(out, b, |b| f.of(*a, b)),
                    (a, [b]) => zip(out, a, |a| f.of(a, *b)),
                    (a, b) => {
                        for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
                            *out = f.of(*a, *b);
                        }
                    }
                })
            }
            Op::Lerp(t, a, b) => {
                let [t, a, b] = [t, a, b].map(|i| self.get(*i, v));
                each(&mut |x, z, out| {
                    for (y, out) in out.iter_mut().enumerate() {
                        *out = match t.get(x, y, z) {
                            0.0 => a.get(x, y, z),
                            1.0 => b.get(x, y, z),
                            t => lerp(t, a.get(x, y, z), b.get(x, y, z)),
                        };
                    }
                })
            }
            Op::Range(input, range, inside, outside) => {
                let values = [input, inside, outside].map(|i| self.get(*i, v));
                let within = |v: f32| v >= range[0] && v < range[1];
                each(&mut |x, z, out| {
                    let [input, inside, outside] = values.each_ref().map(|v| v.column(x, z));
                    if let [input] = input {
                        let from = if within(*input) { inside } else { outside };
                        match from {
                            [v] => out.fill(*v),
                            from => out.copy_from_slice(from),
                        }
                        return;
                    }
                    match (inside, outside) {
                        ([a], [b]) => zip(out, input, |v| if within(v) { *a } else { *b }),
                        ([a], b) => zip2(out, input, b, |v, b| if within(v) { *a } else { b }),
                        (a, [b]) => zip2(out, input, a, |v, a| if within(v) { a } else { *b }),
                        (a, b) => {
                            out.copy_from_slice(b);
                            for ((out, a), v) in out.iter_mut().zip(a).zip(input) {
                                if within(*v) {
                                    *out = *a;
                                }
                            }
                        }
                    }
                })
            }
            Op::Interval(input, limits, results) => {
                let input = self.get(*input, v);
                let results: Vec<_> = results.iter().map(|r| self.get(*r, v)).collect();
                each(&mut |x, z, out| {
                    for (y, out) in out.iter_mut().enumerate() {
                        *out = results[interval(limits, input.get(x, y, z))].get(x, y, z);
                    }
                })
            }
            Op::Spline(inputs, spline) => {
                let inputs: Vec<_> = inputs.iter().map(|i| self.get(*i, v)).collect();
                each(&mut |x, z, out| {
                    for (y, out) in out.iter_mut().enumerate() {
                        *out = spline.at(&mut |i| inputs[i].get(x, y, z));
                    }
                })
            }
            Op::Interpolated(input, [xz, y]) => self.interpolate(*input, volume, [*xz, *y, *xz]),
            Op::TopSurface { .. } => {
                let mut points = Points::new(graph);
                each(&mut |x, z, out| {
                    out.fill(points.get(id, volume.block(0, x), 0, volume.block(2, z)));
                })
            }
            Op::Slice(input, axis, at) => {
                let mut flat = self.volumes[v].0;
                (flat.min[*axis], flat.size[*axis]) = (*at, 1);
                self.volume(*input, flat)
            }
        }
    }

    /// How many blocks up from the bottom of a volume something may be above 0, a
    /// multiple of 8. Knows the shape of what makes the ground solid: the least of some
    /// functions, of which one is interpolated and far below 0 in the sky.
    pub fn solid_part(&mut self, id: Id, volume: Volume) -> usize {
        let graph = self.graph;
        match &graph.ops[id].0 {
            Op::Binary(Binary::Min, a, b) => {
                let a = self.solid_part(*a, volume);
                a.min(self.solid_part(*b, volume))
            }
            Op::Binary(Binary::Add, a, b) if matches!(graph.ops[*b].0, Op::Constant(0.0)) => {
                self.solid_part(*a, volume)
            }
            Op::Binary(Binary::Mul, a, b) => match (&graph.ops[*a].0, &graph.ops[*b].0) {
                (Op::Constant(c), _) if *c > 0.0 => self.solid_part(*b, volume),
                (_, Op::Constant(c)) if *c > 0.0 => self.solid_part(*a, volume),
                _ => volume.size[1],
            },
            Op::Unary(Unary::Squeeze | Unary::Half | Unary::Quarter, a) => {
                self.solid_part(*a, volume)
            }
            Op::Interpolated(input, [xz, 8]) => {
                let step = [*xz, 8, *xz];
                let corners = Volume {
                    min: volume.min,
                    step,
                    size: std::array::from_fn(|a| volume.size[a] / step[a] as usize + 1),
                };
                let values = self.volume(*input, corners);
                let columns = values.values.chunks_exact(values.size[1]);
                let top = columns.filter_map(|c| c.iter().rposition(|v| *v > -0.001));
                let top = top.max().map_or(0, |top| (top + 1) * 8);
                top.min(volume.size[1])
            }
            _ => volume.size[1],
        }
    }

    /// What is known about a volume that only differs in reaching higher up.
    fn in_higher(&self, id: Id, volume: Volume) -> Option<Values> {
        let known = self.volumes.iter().find(|(v, known)| {
            let same = v.min == volume.min && v.step == volume.step;
            let wide = v.size[0] == volume.size[0] && v.size[2] == volume.size[2];
            same && wide && v.size[1] >= volume.size[1] && known[id].is_some()
        });
        known.and_then(|(_, known)| known[id].clone())
    }

    /// Goes on to another part of the same box. What the parts share are only the
    /// corners between which values are interpolated; the rest is forgotten.
    pub fn next_part(&mut self) {
        self.volumes.retain(|(v, _)| v.step != [1; 3]);
    }

    fn interpolate(&mut self, input: Id, volume: Volume, cell: [i32; 3]) -> Values {
        let on_corners = (0..3).all(|a| {
            (volume.step[a] == cell[a] || volume.size[a] == 1) && volume.min[a] % cell[a] == 0
        });
        if on_corners {
            return self.volume(input, volume);
        }
        assert_eq!(volume.step, [1; 3], "interpolated values of spread blocks");
        let whole = self.whole.unwrap_or(volume);
        let first =
            |v: &Volume| -> [i32; 3] { std::array::from_fn(|a| v.min[a].div_euclid(cell[a])) };
        let end = |v: &Volume, a: usize| v.min[a] + v.size[a] as i32 - 1;
        let start = first(&whole);
        let known: [usize; 3] = std::array::from_fn(|a| {
            let end = end(&whole, a);
            let more = i32::from(end.rem_euclid(cell[a]) != 0);
            (end.div_euclid(cell[a]) - start[a] + 1 + more) as usize
        });
        let corners = Volume {
            min: std::array::from_fn(|a| start[a] * cell[a]),
            step: cell,
            size: known,
        };
        let higher = self.in_higher(input, corners);
        let corners = higher.unwrap_or_else(|| self.volume(input, corners));
        // The volume's first cell, among the known ones.
        let first = first(&volume);
        let cells_up = end(&volume, 1).div_euclid(cell[1]) - first[1] + 1;
        let first: [usize; 3] = std::array::from_fn(|a| (first[a] - start[a]) as usize);
        let [cx, cy, cz] = cell.map(|c| c as usize);
        let [per_x, per_y, per_z] = cell.map(|c| 1.0 / c as f32);
        // Where the volume starts in the first cell.
        let skip: [usize; 3] = std::array::from_fn(|a| volume.min[a].rem_euclid(cell[a]) as usize);
        let mut out = vec![0.0; volume.len()];
        let last = |a: usize, i: usize| (i + 1).min(known[a] - 1);
        for z in 0..volume.size[2] {
            let (z_cell, z_part) = (first[2] + (z + skip[2]) / cz, (z + skip[2]) % cz);
            let tz = z_part as f32 * per_z;
            for x in 0..volume.size[0] {
                let (x_cell, x_part) = (first[0] + (x + skip[0]) / cx, (x + skip[0]) % cx);
                let tx = x_part as f32 * per_x;
                let sides = [
                    corners.column(x_cell, z_cell),
                    corners.column(last(0, x_cell), z_cell),
                    corners.column(x_cell, last(2, z_cell)),
                    corners.column(last(0, x_cell), last(2, z_cell)),
                ];
                let level = |y: usize| {
                    let [a, b, c, d] = sides.map(|s| s[if s.len() == 1 { 0 } else { y }]);
                    lerp(tx, lerp(tz, a, c), lerp(tz, b, d))
                };
                let start = volume.index(x, 0, z);
                let column = &mut out[start..start + volume.size[1]];
                let mut below = level(first[1]);
                let mut y = 0;
                for y_cell in 0..cells_up as usize {
                    let above = level(last(1, first[1] + y_cell));
                    let step = (above - below) * per_y;
                    let part = if y_cell == 0 { skip[1] } else { 0 };
                    // Small steps instead of products, with the errors that adds up to.
                    let mut value = below + step * part as f32;
                    for out in column.iter_mut().skip(y).take(cy - part) {
                        *out = value;
                        value += step;
                    }
                    y += cy - part;
                    below = above;
                }
            }
        }
        Values {
            size: volume.size,
            values: Rc::new(out),
        }
    }
}

fn zip2(out: &mut [f32], a: &[f32], b: &[f32], f: impl Fn(f32, f32) -> f32) {
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        *out = f(*a, *b);
    }
}

fn zip(out: &mut [f32], a: &[f32], f: impl Fn(f32) -> f32) {
    for (out, a) in out.iter_mut().zip(a) {
        *out = f(*a);
    }
}

fn interval(limits: &[f32], v: f32) -> usize {
    limits.iter().position(|l| v < *l).unwrap_or(limits.len())
}

impl Op {
    fn gradient(&self, at: i32) -> f32 {
        let Op::Gradient {
            range,
            from,
            start,
            factor,
            ..
        } = self
        else {
            return 0.0;
        };
        start + (at.clamp(range[0], range[1]) - from) as f32 * factor
    }
}

impl Graph {
    fn shift(&self, op: &Op, x: i32, z: i32) -> f32 {
        let [x, z] = [x, z].map(|v| f64::from(v) * 0.25);
        4.0 * match op {
            Op::ShiftA(n) => self.noises[*n].get(x, 0.0, z),
            Op::ShiftB(n) => self.noises[*n].get(z, x, 0.0),
            _ => 0.0,
        }
    }
}

/// Works out values of single blocks. Columns are often asked for again and again, so
/// the last values of steps without height are kept.
pub struct Points<'a> {
    graph: &'a Graph,
    last: Vec<(i32, i32, f32)>,
}

const NOWHERE: i32 = i32::MIN;

impl<'a> Points<'a> {
    pub fn new(graph: &'a Graph) -> Self {
        Self {
            graph,
            last: vec![(NOWHERE, NOWHERE, 0.0); graph.ops.len()],
        }
    }

    pub fn get(&mut self, id: Id, x: i32, y: i32, z: i32) -> f32 {
        let (op, axes) = &self.graph.ops[id];
        if axes & Y != 0 || matches!(op, Op::Constant(_)) {
            return self.work_out(op, x, y, z);
        }
        let (last_x, last_z, value) = self.last[id];
        if (last_x, last_z) == (x, z) {
            return value;
        }
        let value = self.work_out(op, x, 0, z);
        self.last[id] = (x, z, value);
        value
    }

    fn work_out(&mut self, op: &Op, x: i32, y: i32, z: i32) -> f32 {
        match op {
            Op::Constant(c) => *c,
            Op::Gradient { axis, .. } => op.gradient([x, y, z][*axis]),
            Op::Noise {
                noise,
                xz,
                y: y_scale,
                shift,
            } => {
                let mut at = [x, z].map(|v| f64::from(v) * xz);
                if let Some([dx, dz]) = shift {
                    at[0] += f64::from(self.get(*dx, x, y, z));
                    at[1] += f64::from(self.get(*dz, x, y, z));
                }
                self.graph.noises[*noise].get(at[0], f64::from(y) * y_scale, at[1])
            }
            Op::ShiftA(_) | Op::ShiftB(_) => self.graph.shift(op, x, z),
            Op::Unary(f, a) => f.of(self.get(*a, x, y, z)),
            Op::Clamp(a, min, max) => self.get(*a, x, y, z).clamp(*min, *max),
            Op::Binary(f, a, b) => {
                let a = self.get(*a, x, y, z);
                if a == 0.0 && matches!(f, Binary::Mul | Binary::Div) {
                    return 0.0;
                }
                f.of(a, self.get(*b, x, y, z))
            }
            Op::Lerp(t, a, b) => match self.get(*t, x, y, z) {
                0.0 => self.get(*a, x, y, z),
                1.0 => self.get(*b, x, y, z),
                t => lerp(t, self.get(*a, x, y, z), self.get(*b, x, y, z)),
            },
            Op::Range(input, range, inside, outside) => {
                let within = (range[0]..range[1]).contains(&self.get(*input, x, y, z));
                self.get(if within { *inside } else { *outside }, x, y, z)
            }
            Op::Interval(input, limits, results) => {
                let i = interval(limits, self.get(*input, x, y, z));
                self.get(results[i], x, y, z)
            }
            Op::Spline(inputs, spline) => spline.at(&mut |i| self.get(inputs[i], x, y, z)),
            Op::Interpolated(input, [xz, height]) => {
                let cell = [*xz, *height, *xz];
                let part = [x.rem_euclid(*xz), y.rem_euclid(*height), z.rem_euclid(*xz)];
                if part == [0; 3] {
                    return self.get(*input, x, y, z);
                }
                let corners = std::array::from_fn(|i| {
                    let at =
                        |axis: usize, v: i32| v - part[axis] + (i >> axis & 1) as i32 * cell[axis];
                    self.get(*input, at(0, x), at(1, y), at(2, z))
                });
                lerp3(
                    std::array::from_fn(|a| part[a] as f32 / cell[a] as f32),
                    corners,
                )
            }
            Op::TopSurface {
                density,
                top,
                bottom,
                step,
            } => {
                let top = self.get(*top, x, y, z);
                let mut at = (top / *step as f32).floor() as i32 * step;
                while at > *bottom {
                    if self.get(*density, x, at, z) > 0.0 {
                        return at as f32;
                    }
                    at -= step;
                }
                *bottom as f32
            }
            Op::Slice(input, axis, at) => {
                let mut place = [x, y, z];
                place[*axis] = *at;
                self.get(*input, place[0], place[1], place[2])
            }
        }
    }
}
