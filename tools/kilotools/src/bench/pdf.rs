//! A small PDF writer: text in the built-in Helvetica fonts, tables, and line and bar
//! charts. Enough for the reports, without a PDF library.
//!
//! Positions are in points (1/72 inch) from the top left corner of the page.

use std::fmt::Write as _;
use std::path::Path;

const A4: (f64, f64) = (595.0, 842.0);
/// The frame of the page header, and everything below it, spans this width.
pub const LEFT: f64 = 56.7;
pub const RIGHT: f64 = 538.3;
/// Where the heading of a page goes.
const HEADING: f64 = 110.0;

// Reports are printed in grayscale.
pub const BLACK: u32 = 0x000000;
pub const LIGHT: u32 = 0xbbbbbb;
const GRAY: u32 = 0x777777;
const GRID: u32 = 0xd0d0d0;
const SHADE: u32 = 0xeeeeee;

/// Drawn as a black bar. Hidden text is replaced by this, so it is not in the file at
/// all, and all bars are equally long.
pub const HIDDEN: &str = "\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}";
const BLOCK: char = '\u{2588}';

/// The letters KILO of the logo: lines and curves, 2293 wide and 690 high.
const LOGO: [&str; 4] = [
    "M108 400L108 680L0 680L0 10L108 10L108 296L311 296L507 10L635 10L401 341L634 680L506 680L313 400Z",
    "M853 10L853 680L745 680L745 10Z",
    "M1484 583L1484 680L963 680L963 10L1071 10L1071 583Z",
    "M1943 690Q1785 690 1690 596Q1594 501 1594 345Q1594 189 1690 95Q1785 0 1943 0Q2102 0 2198 94Q2293 188 2293 345Q2293 502 2198 596Q2102 690 1943 690ZM1766 528Q1823 586 1943 586Q2063 586 2121 528Q2179 469 2179 345Q2179 220 2121 162Q2063 103 1943 103Q1823 103 1766 162Q1708 220 1708 345Q1708 470 1766 528Z",
];

#[derive(Clone, Copy, PartialEq)]
pub enum Font {
    Regular,
    Bold,
    Italic,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Helvetica widths of ASCII 32..=126 in 1/1000 of the font size.
#[rustfmt::skip]
const WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

pub fn text_width(s: &str, size: f64, bold: bool) -> f64 {
    let units: f64 = s
        .chars()
        .map(|c| match c {
            ' '..='~' => WIDTHS[c as usize - 32] as f64,
            _ => 556.0,
        })
        .sum();
    // Helvetica-Bold is about 6% wider.
    units / 1000.0 * size * if bold { 1.06 } else { 1.0 }
}

/// Breaks at spaces, and inside words that are too long on their own (paths).
fn wrap(s: &str, size: f64, width: f64) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in s.split(' ') {
        let line = lines.last_mut().unwrap();
        let joined = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if text_width(&joined, size, false) <= width {
            *line = joined;
            continue;
        }
        if !line.is_empty() {
            lines.push(String::new());
        }
        for c in word.chars() {
            let line = lines.last_mut().unwrap();
            if !line.is_empty() && text_width(&format!("{line}{c}"), size, false) > width {
                lines.push(c.into());
            } else {
                line.push(c);
            }
        }
    }
    lines
}

pub struct Page {
    ops: String,
}

impl Page {
    fn color(&mut self, c: u32, op: &str) {
        let part = |shift: u32| (c >> shift & 0xff) as f64 / 255.0;
        let _ = writeln!(
            self.ops,
            "{:.3} {:.3} {:.3} {op}",
            part(16),
            part(8),
            part(0)
        );
    }

    pub fn text(&mut self, x: f64, y: f64, size: f64, font: Font, align: Align, s: &str) {
        let bold = font == Font::Bold;
        let mut x = match align {
            Align::Left => x,
            Align::Center => x - text_width(s, size, bold) / 2.0,
            Align::Right => x - text_width(s, size, bold),
        };
        let font = match font {
            Font::Regular => "F1",
            Font::Bold => "F2",
            Font::Italic => "F3",
        };
        for part in s.split_inclusive(BLOCK) {
            let (visible, hidden) = match part.strip_suffix(BLOCK) {
                Some(v) => (v, true),
                None => (part, false),
            };
            if !visible.is_empty() {
                self.color(BLACK, "rg");
                let text = escape(visible);
                let _ = writeln!(
                    self.ops,
                    "BT /{font} {size} Tf {x:.2} {:.2} Td ({text}) Tj ET",
                    A4.1 - y
                );
                x += text_width(visible, size, bold);
            }
            if hidden {
                let width = text_width("\u{2588}", size, bold);
                // A little wider, so that no gaps show between neighbours.
                self.rect(x, y - size * 0.78, width + 0.3, size, BLACK);
                x += width;
            }
        }
    }

    /// Text rotated to read upwards, centered on `y`.
    fn vertical_text(&mut self, x: f64, y: f64, size: f64, s: &str) {
        self.color(BLACK, "rg");
        let y = A4.1 - y - text_width(s, size, false) / 2.0;
        let text = escape(s);
        let _ = writeln!(
            self.ops,
            "BT /F1 {size} Tf 0 1 -1 0 {x:.2} {y:.2} Tm ({text}) Tj ET"
        );
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, fill: u32) {
        self.color(fill, "rg");
        let y = A4.1 - y - h;
        let _ = writeln!(self.ops, "{x:.2} {y:.2} {w:.2} {h:.2} re f");
    }

    fn path(&mut self, points: &[(f64, f64)], color: u32, width: f64) {
        if points.len() < 2 {
            return;
        }
        self.color(color, "RG");
        let _ = write!(self.ops, "{width} w 1 j ");
        for (i, (x, y)) in points.iter().enumerate() {
            let op = if i == 0 { "m" } else { "l" };
            let _ = write!(self.ops, "{x:.2} {:.2} {op} ", A4.1 - y);
        }
        self.ops.push_str("S\n");
    }

    /// A framed rectangle without filling.
    fn frame(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let (r, b) = (x + w, y + h);
        self.path(&[(x, y), (r, y), (r, b), (x, b), (x, y)], BLACK, 0.8);
    }

    /// Fills the outlines of the logo, `w` wide.
    fn logo(&mut self, x: f64, y: f64, w: f64) {
        let scale = w / 2293.0;
        self.color(BLACK, "rg");
        for letter in LOGO {
            let mut at = (0.0, 0.0);
            for (op, points) in commands(letter) {
                let points: Vec<(f64, f64)> = points
                    .iter()
                    .map(|p| (x + p.0 * scale, A4.1 - y - p.1 * scale))
                    .collect();
                let _ = match (op, &points[..]) {
                    ('M', [p]) => writeln!(self.ops, "{:.3} {:.3} m", p.0, p.1),
                    ('L', [p]) => writeln!(self.ops, "{:.3} {:.3} l", p.0, p.1),
                    // PDF only has cubic curves.
                    ('Q', [c, p]) => {
                        let near = |e: (f64, f64)| {
                            (e.0 + (c.0 - e.0) * 2.0 / 3.0, e.1 + (c.1 - e.1) * 2.0 / 3.0)
                        };
                        let (a, b) = (near(at), near(*p));
                        writeln!(
                            self.ops,
                            "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c",
                            a.0, a.1, b.0, b.1, p.0, p.1
                        )
                    }
                    _ => writeln!(self.ops, "h"),
                };
                at = points.last().copied().unwrap_or(at);
            }
            self.ops.push_str("f*\n");
        }
    }

    /// Labels with their shade, right-aligned at `x`.
    pub fn legend(&mut self, mut x: f64, y: f64, items: &[(&str, u32)]) {
        for (label, color) in items.iter().rev() {
            self.text(x, y, 8.0, Font::Regular, Align::Right, label);
            x -= text_width(label, 8.0, false) + 12.0;
            self.rect(x, y - 6.5, 8.0, 7.0, *color);
            x -= 12.0;
        }
    }

    /// Draws a chart frame with ticks and grid. `area` is x, y, width, height; the
    /// value axis runs from 0 to at least `max`. `x_range` is from, to and the smallest
    /// tick step.
    pub fn axes(
        &mut self,
        area: [f64; 4],
        x_range: (f64, f64, f64),
        max: f64,
        x_label: &str,
        y_label: &str,
    ) -> Axes {
        let max = if max.is_finite() && max > 0.0 {
            max
        } else {
            1.0
        };
        let [x0, y0, w, h] = area;
        let step = nice_step(max / 5.0);
        let ax = Axes {
            area,
            x: (x_range.0, x_range.1),
            max: (max / step).ceil() * step,
        };
        for (v, label) in ticks(0.0, ax.max, step) {
            let y = ax.point(ax.x.0, v).1;
            self.path(&[(x0, y), (x0 + w, y)], GRID, 0.5);
            self.text(x0 - 5.0, y + 2.8, 8.0, Font::Regular, Align::Right, &label);
        }
        let step = nice_step((x_range.1 - x_range.0) / 9.0).max(x_range.2);
        for (v, label) in ticks(x_range.0, x_range.1, step) {
            let x = ax.point(v, 0.0).0;
            self.path(&[(x, y0 + h), (x, y0 + h + 3.0)], GRAY, 0.6);
            self.text(x, y0 + h + 12.0, 8.0, Font::Regular, Align::Center, &label);
        }
        self.path(&[(x0, y0), (x0, y0 + h), (x0 + w, y0 + h)], GRAY, 0.8);
        let mid = x0 + w / 2.0;
        self.text(
            mid,
            y0 + h + 25.0,
            8.5,
            Font::Regular,
            Align::Center,
            x_label,
        );
        self.vertical_text(x0 - 48.0, y0 + h / 2.0, 8.5, y_label);
        ax
    }
}

/// The commands of an outline with their points.
fn commands(outline: &str) -> Vec<(char, Vec<(f64, f64)>)> {
    let mut out = Vec::new();
    let mut rest = outline;
    while let Some(op) = rest.chars().next() {
        let end = rest[1..]
            .find(|c: char| c.is_ascii_uppercase())
            .map_or(rest.len(), |i| i + 1);
        let n: Vec<f64> = rest[1..end]
            .split_ascii_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        out.push((
            op,
            n.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).collect(),
        ));
        rest = &rest[end..];
    }
    out
}

/// 1, 2 or 5 times a power of ten, at least `raw`.
fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let base = 10f64.powf(raw.log10().floor());
    let factor = [1.0, 2.0, 5.0, 10.0];
    base * factor
        .into_iter()
        .find(|f| base * f >= raw * 0.999)
        .unwrap_or(10.0)
}

fn ticks(from: f64, to: f64, step: f64) -> Vec<(f64, String)> {
    let digits = (-step.log10().floor()).max(0.0) as usize;
    let first = (from / step).ceil() as i64;
    let last = (to / step + 1e-6).floor() as i64;
    (first..=last)
        .map(|i| (i as f64 * step, super::stats::fmt(i as f64 * step, digits)))
        .collect()
}

pub struct Axes {
    area: [f64; 4],
    x: (f64, f64),
    max: f64,
}

impl Axes {
    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let [x0, y0, w, h] = self.area;
        let fx = ((x - self.x.0) / (self.x.1 - self.x.0)).clamp(0.0, 1.0);
        let fy = (y / self.max).clamp(0.0, 1.0);
        (x0 + fx * w, y0 + h - fy * h)
    }

    pub fn line(&self, page: &mut Page, points: &[(f64, f64)], color: u32, width: f64) {
        let points: Vec<_> = points.iter().map(|&(x, y)| self.point(x, y)).collect();
        page.path(&points, color, width);
    }

    /// Bars centered on their x value; `width` is in x units.
    pub fn bars(&self, page: &mut Page, points: &[(f64, f64)], width: f64, color: u32) {
        for &(x, y) in points {
            let (left, top) = self.point(x - width / 2.0, y);
            let (right, bottom) = self.point(x + width / 2.0, 0.0);
            page.rect(left, top, right - left, bottom - top, color);
        }
    }

    /// A line with its label `row` text lines below the top.
    pub fn vertical(&self, page: &mut Page, x: f64, row: usize, label: &str) {
        let points = [self.point(x, 0.0), self.point(x, self.max)];
        page.path(&points, BLACK, 1.0);
        let (x, top) = points[1];
        let y = top + 10.0 + 12.0 * row as f64;
        let align = if x > (LEFT + RIGHT) / 2.0 {
            Align::Right
        } else {
            Align::Left
        };
        let gap = if align == Align::Right { -4.0 } else { 4.0 };
        page.text(x + gap, y, 8.0, Font::Bold, align, label);
    }

    /// Shades an x range; draw it before the data.
    pub fn shade(&self, page: &mut Page, from: f64, to: f64) {
        let (left, top) = self.point(from, self.max);
        let (right, bottom) = self.point(to, 0.0);
        page.rect(left, top, right - left, bottom - top, SHADE);
    }
}

/// WinAnsi string contents; characters outside Latin-1 become `?`.
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            '\u{a0}'..='\u{ff}' => {
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            _ => out.push('?'),
        }
    }
    out
}

#[derive(Default)]
pub struct Pdf {
    pages: Vec<Page>,
}

impl Pdf {
    /// A page with the header, its number and a heading.
    pub fn page(&self, heading: &str) -> Page {
        const TOP: f64 = 35.5;
        const HEIGHT: f64 = 50.0;
        let mut p = self.layer();
        p.frame(LEFT, TOP, RIGHT - LEFT, HEIGHT);
        for x in [134.7, 454.0] {
            p.path(&[(x, TOP), (x, TOP + HEIGHT)], BLACK, 0.8);
        }
        p.logo(74.5, 54.0, 42.5);
        let date = chrono::Local::now().format("%d/%m/%Y").to_string();
        for (x, y, font, text) in [
            (294.3, 64.5, Font::Bold, "Kilocore Performance Report"),
            (496.1, 52.5, Font::Regular, "Executed on:"),
            (496.1, 77.5, Font::Bold, &date),
            (
                297.5,
                790.0,
                Font::Regular,
                &(self.pages.len() + 1).to_string(),
            ),
        ] {
            p.text(x, y, 11.0, font, Align::Center, text);
        }
        p.text(LEFT, HEADING, 11.0, Font::Bold, Align::Left, heading);
        p
    }

    /// Something to draw on that is not a page of its own.
    pub fn layer(&self) -> Page {
        Page { ops: String::new() }
    }

    pub fn add(&mut self, page: Page) {
        self.pages.push(page);
    }

    fn render(&self) -> Vec<u8> {
        // Objects: 1 catalog, 2 page tree, 3 to 5 fonts, then page and contents pairs.
        let kids: Vec<String> = (0..self.pages.len())
            .map(|i| format!("{} 0 R", 6 + 2 * i))
            .collect();
        let font = |name| {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>"
            )
        };
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                kids.len()
            ),
            font("Helvetica"),
            font("Helvetica-Bold"),
            font("Helvetica-Oblique"),
        ];
        for (i, p) in self.pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R \
                 /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >> >> >>",
                A4.0,
                A4.1,
                7 + 2 * i
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{}endstream",
                p.ops.len(),
                p.ops
            ));
        }
        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            let _ = write!(out, "{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let xref = out.len();
        let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for o in offsets {
            let _ = writeln!(out, "{o:010} 00000 n ");
        }
        let _ = write!(
            out,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        );
        out.into_bytes()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.render())
    }
}

/// The first page: what was measured, and on which machine.
pub fn title_page(pdf: &mut Pdf, info: &[(&str, String)]) {
    let mut p = pdf.page("");
    let intro = "The following benchmark has been performed on this machine";
    p.text(297.5, HEADING, 11.0, Font::Italic, Align::Center, intro);
    let mut y = 133.0;
    for (k, v) in info {
        p.text(LEFT, y, 11.0, Font::Bold, Align::Left, k);
        for (i, line) in wrap(v, 10.0, RIGHT - 190.0).iter().enumerate() {
            y += if i > 0 { 13.0 } else { 0.0 };
            p.text(190.0, y, 10.0, Font::Regular, Align::Left, line);
        }
        y += 22.7;
    }
    y += 4.0;
    p.frame(LEFT, y, RIGHT - LEFT, 38.0);
    let note = [
        &[
            (
                Font::Regular,
                "Note that every machine is unique and results ",
            ),
            (Font::Bold, "may vary"),
            (Font::Regular, ". Kilocore is still in "),
            (Font::Bold, "active"),
        ][..],
        &[
            (Font::Bold, "development"),
            (Font::Regular, " and bugs/errors may occur"),
        ],
    ];
    for (i, line) in note.into_iter().enumerate() {
        let mut x = LEFT + 8.0;
        for (font, text) in line {
            p.text(
                x,
                y + 14.5 + 14.8 * i as f64,
                11.0,
                *font,
                Align::Left,
                text,
            );
            x += text_width(text, 11.0, *font == Font::Bold);
        }
    }
    pdf.add(p);
}

/// Heading, column names, rows.
pub type Section<'a> = (&'a str, &'a [&'a str], Vec<Vec<String>>);

/// Draws tables below the heading and returns where they end. The first column is a
/// left-aligned label.
pub fn tables(p: &mut Page, sections: &[Section<'_>]) -> f64 {
    const ROW: f64 = 17.5;
    let (left, width) = (LEFT, RIGHT - LEFT);
    let mut y = HEADING + 26.0;
    for (heading, cols, rows) in sections {
        p.text(left, y, 10.0, Font::Bold, Align::Left, heading);
        y += 8.0;
        let first = width * if cols.len() > 2 { 0.36 } else { 0.45 };
        let rest = (width - first) / (cols.len() - 1).max(1) as f64;
        let bottom = y + ROW * (rows.len() + 1) as f64;
        p.rect(left, y, width, ROW, SHADE);
        for i in 0..=rows.len() + 1 {
            let y = y + ROW * i as f64;
            p.path(&[(left, y), (left + width, y)], GRAY, 0.5);
        }
        for i in 0..=cols.len() {
            let x = match i {
                0 => left,
                i => left + first + rest * (i - 1) as f64,
            };
            p.path(&[(x, y), (x, bottom)], GRAY, 0.5);
        }
        let mut row = |cells: &mut dyn Iterator<Item = &str>, font: Font| {
            for (i, cell) in cells.enumerate() {
                let (x, align, room) = if i == 0 {
                    (left + 5.0, Align::Left, first)
                } else {
                    (left + first + rest * i as f64 - 5.0, Align::Right, rest)
                };
                // Shrink what does not fit instead of drawing over the next cell.
                let fit = (room - 8.0) / text_width(cell, 9.0, font == Font::Bold).max(1.0);
                let size = (9.0 * fit.min(1.0) * 100.0).floor() / 100.0;
                p.text(x, y + 12.0, size, font, align, cell);
            }
            y += ROW;
        };
        row(&mut cols.iter().copied(), Font::Bold);
        for r in rows {
            row(&mut r.iter().map(String::as_str), Font::Regular);
        }
        y += 28.0;
    }
    y
}

/// A page with only tables.
pub fn table_page(pdf: &mut Pdf, heading: &str, sections: &[Section<'_>]) {
    let mut p = pdf.page(heading);
    tables(&mut p, sections);
    pdf.add(p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_ticks() {
        assert_eq!(nice_step(0.7), 1.0);
        assert_eq!(nice_step(13.0), 20.0);
        assert_eq!(nice_step(0.03), 0.05);
        let labels: Vec<_> = ticks(0.0, 1.0, 0.5).into_iter().map(|t| t.1).collect();
        assert_eq!(labels, ["0.0", "0.5", "1.0"]);
    }

    #[test]
    fn offsets_in_the_cross_reference_table_are_right() {
        let mut pdf = Pdf::default();
        title_page(&mut pdf, &[("k", format!("v{HIDDEN}"))]);
        table_page(
            &mut pdf,
            "T (1) caf\u{e9} \u{2192}",
            &[("h", &["a", "b"], vec![vec!["1".into(), "2".into()]])],
        );
        let bytes = pdf.render();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("T \\(1\\)") && text.contains("caf\\351 ?"));
        let table = &text[text.rfind("\nxref\n").unwrap()..];
        for (i, line) in table.lines().skip(4).take(9).enumerate() {
            let at: usize = line[..10].parse().unwrap();
            assert!(
                text[at..].starts_with(&format!("{} 0 obj", i + 1)),
                "{line}"
            );
        }
    }

    #[test]
    fn wraps_long_words() {
        let lines = wrap("ab cd eeeeeeeeeeeeeeeeeeee", 10.0, 40.0);
        assert!(lines.len() > 2);
        assert!(lines.iter().all(|l| text_width(l, 10.0, false) <= 40.0));
    }
}
