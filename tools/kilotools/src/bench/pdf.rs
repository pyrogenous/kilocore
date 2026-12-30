//! A small PDF writer: text in the built-in Helvetica fonts, tables, and line and bar
//! charts. Enough for the reports, without a PDF library.
//!
//! Positions are in points (1/72 inch) from the top left corner of the page.

use std::fmt::Write as _;
use std::path::Path;

pub const A4: (f64, f64) = (595.0, 842.0);
pub const A4_LANDSCAPE: (f64, f64) = (842.0, 595.0);

pub const ACCENT: u32 = 0x2a6f97;
pub const GREEN: u32 = 0x5b8e7d;
pub const ORANGE: u32 = 0xe07a1f;
pub const RED: u32 = 0xa23e48;
pub const BLACK: u32 = 0x222222;
pub const GRAY: u32 = 0x777777;
const GRID: u32 = 0xdddddd;
const HEADER: u32 = 0xeef4f8;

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
    size: (f64, f64),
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

    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        x: f64,
        y: f64,
        size: f64,
        bold: bool,
        color: u32,
        align: Align,
        s: &str,
    ) {
        let x = match align {
            Align::Left => x,
            Align::Center => x - text_width(s, size, bold) / 2.0,
            Align::Right => x - text_width(s, size, bold),
        };
        let text = escape(s);
        self.color(color, "rg");
        let font = if bold { "F2" } else { "F1" };
        let y = self.size.1 - y;
        let _ = writeln!(
            self.ops,
            "BT /{font} {size} Tf {x:.2} {y:.2} Td ({text}) Tj ET"
        );
    }

    /// Text rotated to read upwards, centered on `y`.
    fn vertical_text(&mut self, x: f64, y: f64, size: f64, s: &str) {
        self.color(BLACK, "rg");
        let y = self.size.1 - y - text_width(s, size, false) / 2.0;
        let text = escape(s);
        let _ = writeln!(
            self.ops,
            "BT /F1 {size} Tf 0 1 -1 0 {x:.2} {y:.2} Tm ({text}) Tj ET"
        );
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, fill: u32) {
        self.color(fill, "rg");
        let y = self.size.1 - y - h;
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
            let _ = write!(self.ops, "{x:.2} {:.2} {op} ", self.size.1 - y);
        }
        self.ops.push_str("S\n");
    }

    /// Colored labels, right-aligned at `x`.
    pub fn legend(&mut self, mut x: f64, y: f64, items: &[(&str, u32)]) {
        for (label, color) in items.iter().rev() {
            self.text(x, y, 8.0, false, BLACK, Align::Right, label);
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
            self.text(x0 - 5.0, y + 2.8, 8.0, false, BLACK, Align::Right, &label);
        }
        let step = nice_step((x_range.1 - x_range.0) / 9.0).max(x_range.2);
        for (v, label) in ticks(x_range.0, x_range.1, step) {
            let x = ax.point(v, 0.0).0;
            self.path(&[(x, y0 + h), (x, y0 + h + 3.0)], GRAY, 0.6);
            self.text(x, y0 + h + 12.0, 8.0, false, BLACK, Align::Center, &label);
        }
        self.path(&[(x0, y0), (x0, y0 + h), (x0 + w, y0 + h)], GRAY, 0.8);
        let mid = x0 + w / 2.0;
        self.text(
            mid,
            y0 + h + 25.0,
            8.5,
            false,
            BLACK,
            Align::Center,
            x_label,
        );
        self.vertical_text(x0 - 48.0, y0 + h / 2.0, 8.5, y_label);
        ax
    }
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

    pub fn vertical(&self, page: &mut Page, x: f64, color: u32) {
        let points = [self.point(x, 0.0), self.point(x, self.max)];
        page.path(&points, color, 1.2);
    }

    /// Shades an x range; draw it before the data.
    pub fn shade(&self, page: &mut Page, from: f64, to: f64) {
        let (left, top) = self.point(from, self.max);
        let (right, bottom) = self.point(to, 0.0);
        page.rect(left, top, right - left, bottom - top, HEADER);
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
    pub fn page(&self, size: (f64, f64)) -> Page {
        Page {
            size,
            ops: String::new(),
        }
    }

    pub fn add(&mut self, page: Page) {
        self.pages.push(page);
    }

    fn render(&self) -> Vec<u8> {
        // Objects: 1 catalog, 2 page tree, 3 and 4 fonts, then page and contents pairs.
        let kids: Vec<String> = (0..self.pages.len())
            .map(|i| format!("{} 0 R", 5 + 2 * i))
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
        ];
        for (i, p) in self.pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R \
                 /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>",
                p.size.0,
                p.size.1,
                6 + 2 * i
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

pub fn title_page(pdf: &mut Pdf, title: &str, subtitle: &str, info: &[(String, String)]) {
    let mut p = pdf.page(A4);
    p.text(48.0, 84.0, 24.0, true, ACCENT, Align::Left, title);
    p.text(48.0, 110.0, 11.0, false, GRAY, Align::Left, subtitle);
    let now = chrono::Local::now().format("Generated %Y-%m-%d %H:%M:%S");
    p.text(48.0, 130.0, 9.0, false, GRAY, Align::Left, &now.to_string());
    let mut y = 180.0;
    for (k, v) in info {
        p.text(48.0, y, 10.0, true, BLACK, Align::Left, k);
        for line in wrap(v, 10.0, 400.0) {
            p.text(150.0, y, 10.0, false, BLACK, Align::Left, &line);
            y += 14.0;
        }
        y += 9.0;
    }
    pdf.add(p);
}

/// Heading, column names, rows.
pub type Section<'a> = (&'a str, &'a [&'a str], Vec<Vec<String>>);

/// Tables stacked from top to bottom. The first column is a left-aligned label.
pub fn table_page(pdf: &mut Pdf, title: &str, sections: &[Section<'_>]) {
    const ROW: f64 = 18.5;
    let (left, width) = (48.0, 500.0);
    let mut p = pdf.page(A4);
    p.text(left, 52.0, 16.0, true, ACCENT, Align::Left, title);
    let mut y = 85.0;
    for (heading, cols, rows) in sections {
        p.text(left, y, 11.0, true, BLACK, Align::Left, heading);
        y += 9.0;
        let first = width * if cols.len() > 2 { 0.40 } else { 0.45 };
        let rest = (width - first) / (cols.len() - 1).max(1) as f64;
        let bottom = y + ROW * (rows.len() + 1) as f64;
        p.rect(left, y, width, ROW, HEADER);
        for i in 0..=rows.len() + 1 {
            let y = y + ROW * i as f64;
            p.path(&[(left, y), (left + width, y)], GRID, 0.6);
        }
        for i in 0..=cols.len() {
            let x = match i {
                0 => left,
                i => left + first + rest * (i - 1) as f64,
            };
            p.path(&[(x, y), (x, bottom)], GRID, 0.6);
        }
        let mut row = |cells: &mut dyn Iterator<Item = &str>, bold: bool| {
            for (i, cell) in cells.enumerate() {
                let (x, align, room) = if i == 0 {
                    (left + 5.0, Align::Left, first)
                } else {
                    (left + first + rest * i as f64 - 5.0, Align::Right, rest)
                };
                // Shrink what does not fit instead of drawing over the next cell.
                let fit = (room - 8.0) / text_width(cell, 9.0, bold).max(1.0);
                let size = (9.0 * fit.min(1.0) * 100.0).floor() / 100.0;
                p.text(x, y + 12.5, size, bold, BLACK, align, cell);
            }
            y += ROW;
        };
        row(&mut cols.iter().copied(), true);
        for r in rows {
            row(&mut r.iter().map(String::as_str), false);
        }
        y += 38.0;
    }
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
        title_page(
            &mut pdf,
            "T (1)",
            "caf\u{e9} \u{2192}",
            &[("k".into(), "v".into())],
        );
        table_page(
            &mut pdf,
            "t",
            &[("h", &["a", "b"], vec![vec!["1".into(), "2".into()]])],
        );
        let bytes = pdf.render();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("T \\(1\\)") && text.contains("caf\\351 ?"));
        let table = &text[text.rfind("\nxref\n").unwrap()..];
        for (i, line) in table.lines().skip(4).take(8).enumerate() {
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
