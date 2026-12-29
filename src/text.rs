//! Formatted strings to Minecraft JSON text components.
//!
//! Syntax:
//! - `&` codes: `&0`-`&9` `&a`-`&f` colors, `&l` bold, `&o` italic, `&n` underline,
//!   `&m` strikethrough, `&k` obfuscated, `&r` reset, `&#RRGGBB` hex color, `&&` literal `&`.
//! - Gradients: `<gradient:#ff5555:#5555ff>text</gradient>`, two or more stops; a stop is
//!   `#RGB`, `#RRGGBB` or a color name (`gold`, `aqua`, ...). Format codes still apply
//!   inside; the gradient decides the color. A missing `</gradient>` runs to the end.

use serde_json::{Map, Value, json};

/// Vanilla color names and their RGB values, indexed by `&0`..`&f`.
const COLORS: [(&str, [u8; 3]); 16] = [
    ("black", [0x00, 0x00, 0x00]),
    ("dark_blue", [0x00, 0x00, 0xAA]),
    ("dark_green", [0x00, 0xAA, 0x00]),
    ("dark_aqua", [0x00, 0xAA, 0xAA]),
    ("dark_red", [0xAA, 0x00, 0x00]),
    ("dark_purple", [0xAA, 0x00, 0xAA]),
    ("gold", [0xFF, 0xAA, 0x00]),
    ("gray", [0xAA, 0xAA, 0xAA]),
    ("dark_gray", [0x55, 0x55, 0x55]),
    ("blue", [0x55, 0x55, 0xFF]),
    ("green", [0x55, 0xFF, 0x55]),
    ("aqua", [0x55, 0xFF, 0xFF]),
    ("red", [0xFF, 0x55, 0x55]),
    ("light_purple", [0xFF, 0x55, 0xFF]),
    ("yellow", [0xFF, 0xFF, 0x55]),
    ("white", [0xFF, 0xFF, 0xFF]),
];

const GRADIENT_OPEN: &str = "<gradient:";
const GRADIENT_CLOSE: &str = "</gradient>";

#[derive(Clone, Default, PartialEq)]
struct Style {
    color: Option<String>,
    bold: bool,
    italic: bool,
    underlined: bool,
    strikethrough: bool,
    obfuscated: bool,
}

impl Style {
    fn to_component(&self, text: String) -> Value {
        let mut m = Map::new();
        m.insert("text".into(), Value::String(text));
        if let Some(c) = &self.color {
            m.insert("color".into(), Value::String(c.clone()));
        }
        for (key, on) in [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underlined", self.underlined),
            ("strikethrough", self.strikethrough),
            ("obfuscated", self.obfuscated),
        ] {
            if on {
                m.insert(key.into(), Value::Bool(true));
            }
        }
        Value::Object(m)
    }
}

/// True if `b` is exactly six ASCII hex digits (byte-based, so safe to slice afterwards).
fn hex6(b: &[u8]) -> bool {
    b.len() == 6 && b.iter().all(u8::is_ascii_hexdigit)
}

/// Parses a gradient stop: `#RGB`, `#RRGGBB` or a vanilla color name.
fn parse_color(s: &str) -> Option<[u8; 3]> {
    if let Some(hex) = s.strip_prefix('#') {
        let digits: Vec<u8> = match hex.len() {
            3 => hex.bytes().flat_map(|b| [b, b]).collect(),
            6 => hex.bytes().collect(),
            _ => return None,
        };
        if !hex6(&digits) {
            return None;
        }
        let byte =
            |i: usize| u8::from_str_radix(std::str::from_utf8(&digits[i..i + 2]).ok()?, 16).ok();
        return Some([byte(0)?, byte(2)?, byte(4)?]);
    }
    let name = s.to_ascii_lowercase();
    COLORS.iter().find(|(n, _)| *n == name).map(|(_, rgb)| *rgb)
}

/// Parses `<gradient:a:b...>` at the start of `s`. Returns the stops and the tag length.
fn parse_gradient_open(s: &str) -> Option<(Vec<[u8; 3]>, usize)> {
    let rest = s.strip_prefix(GRADIENT_OPEN)?;
    let end = rest.find('>')?;
    let stops: Option<Vec<[u8; 3]>> = rest[..end].split(':').map(parse_color).collect();
    let stops = stops?;
    (stops.len() >= 2).then_some((stops, GRADIENT_OPEN.len() + end + 1))
}

/// Color at position `t` in 0..=1 along evenly spaced stops.
fn sample(stops: &[[u8; 3]], t: f32) -> [u8; 3] {
    let segments = (stops.len() - 1) as f32;
    let pos = (t.clamp(0.0, 1.0) * segments).min(segments);
    let i = (pos.floor() as usize).min(stops.len() - 2);
    let local = pos - i as f32;
    let (a, b) = (stops[i], stops[i + 1]);
    std::array::from_fn(|c| (a[c] as f32 + (b[c] as f32 - a[c] as f32) * local).round() as u8)
}

/// Colors `chars[from..]` along the gradient. Newlines do not take a gradient step.
fn apply_gradient(chars: &mut [(char, Style)], from: usize, stops: &[[u8; 3]]) {
    let visible = chars[from..].iter().filter(|(c, _)| *c != '\n').count();
    let mut step = 0;
    for (c, style) in &mut chars[from..] {
        if *c == '\n' {
            continue;
        }
        let t = if visible > 1 {
            step as f32 / (visible - 1) as f32
        } else {
            0.0
        };
        let [r, g, b] = sample(stops, t);
        style.color = Some(format!("#{r:02x}{g:02x}{b:02x}"));
        step += 1;
    }
}

/// Turns formatted text into (char, style) pairs.
fn parse(input: &str) -> Vec<(char, Style)> {
    let mut out: Vec<(char, Style)> = Vec::with_capacity(input.len());
    let mut style = Style::default();
    let mut gradient: Option<(Vec<[u8; 3]>, usize)> = None;
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < input.len() {
        let rest = &input[i..];

        if bytes[i] == b'<' {
            if gradient.is_none()
                && let Some((stops, len)) = parse_gradient_open(rest)
            {
                gradient = Some((stops, out.len()));
                i += len;
                continue;
            }
            if rest.starts_with(GRADIENT_CLOSE)
                && let Some((stops, from)) = gradient.take()
            {
                apply_gradient(&mut out, from, &stops);
                i += GRADIENT_CLOSE.len();
                continue;
            }
        }

        if bytes[i] == b'&' && i + 1 < input.len() {
            let next = bytes[i + 1].to_ascii_lowercase();
            if next == b'#' && i + 8 <= input.len() && hex6(&bytes[i + 2..i + 8]) {
                style = Style {
                    color: Some(format!("#{}", input[i + 2..i + 8].to_ascii_lowercase())),
                    ..Style::default()
                };
                i += 8;
                continue;
            }
            let handled = match next {
                b'&' => {
                    out.push(('&', style.clone()));
                    true
                }
                b'0'..=b'9' | b'a'..=b'f' => {
                    let idx = (next as char).to_digit(16).unwrap() as usize;
                    style = Style {
                        color: Some(COLORS[idx].0.into()),
                        ..Style::default()
                    };
                    true
                }
                b'k' => {
                    style.obfuscated = true;
                    true
                }
                b'l' => {
                    style.bold = true;
                    true
                }
                b'm' => {
                    style.strikethrough = true;
                    true
                }
                b'n' => {
                    style.underlined = true;
                    true
                }
                b'o' => {
                    style.italic = true;
                    true
                }
                b'r' => {
                    style = Style::default();
                    true
                }
                _ => false,
            };
            if handled {
                i += 2;
                continue;
            }
        }

        let ch = rest.chars().next().unwrap();
        out.push((ch, style.clone()));
        i += ch.len_utf8();
    }

    if let Some((stops, from)) = gradient {
        apply_gradient(&mut out, from, &stops);
    }
    out
}

/// Converts formatted text into a JSON text component (runs of equal style are merged).
pub fn to_component(input: &str) -> Value {
    let mut extra: Vec<Value> = Vec::new();
    let mut run = String::new();
    let mut run_style: Option<Style> = None;
    for (ch, style) in parse(input) {
        if run_style.as_ref() != Some(&style) {
            if let Some(s) = run_style.take() {
                extra.push(s.to_component(std::mem::take(&mut run)));
            }
            run_style = Some(style);
        }
        run.push(ch);
    }
    if let Some(s) = run_style {
        extra.push(s.to_component(run));
    }
    match extra.len() {
        0 => json!({ "text": "" }),
        1 => extra.pop().unwrap(),
        _ => json!({ "text": "", "extra": extra }),
    }
}

/// The visible text without any formatting (legacy ping, logs).
pub fn plain(input: &str) -> String {
    parse(input).into_iter().map(|(c, _)| c).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text() {
        assert_eq!(
            to_component("KC Powered Minecraft Server"),
            json!({"text": "KC Powered Minecraft Server"})
        );
    }

    #[test]
    fn colors_and_formats() {
        let v = to_component("&aGreen &lBold&r plain");
        assert_eq!(
            v,
            json!({"text": "", "extra": [
                {"text": "Green ", "color": "green"},
                {"text": "Bold", "color": "green", "bold": true},
                {"text": " plain"}
            ]})
        );
    }

    #[test]
    fn hex_and_escape() {
        let v = to_component("&#FFaa00A && B");
        assert_eq!(v, json!({"text": "A & B", "color": "#ffaa00"}));
    }

    #[test]
    fn gradient_two_stops() {
        let v = to_component("<gradient:#ff0000:#0000ff>abc</gradient>!");
        assert_eq!(
            v,
            json!({"text": "", "extra": [
                {"text": "a", "color": "#ff0000"},
                {"text": "b", "color": "#800080"},
                {"text": "c", "color": "#0000ff"},
                {"text": "!"}
            ]})
        );
    }

    #[test]
    fn gradient_multi_stop_names_bold_unclosed() {
        let parsed = parse("&l<gradient:red:#0f0:blue>abcde");
        let colors: Vec<_> = parsed
            .iter()
            .map(|(_, s)| s.color.clone().unwrap())
            .collect();
        assert_eq!(colors[0], "#ff5555");
        assert_eq!(colors[2], "#00ff00");
        assert_eq!(colors[4], "#5555ff");
        assert!(parsed.iter().all(|(_, s)| s.bold));
    }

    #[test]
    fn gradient_skips_newline() {
        let parsed = parse("<gradient:#000:#fff>a\nb</gradient>");
        assert_eq!(parsed[0].1.color.as_deref(), Some("#000000"));
        assert_eq!(parsed[1].1.color, None);
        assert_eq!(parsed[2].1.color.as_deref(), Some("#ffffff"));
    }

    #[test]
    fn invalid_gradient_is_literal() {
        assert_eq!(plain("<gradient:nope>x"), "<gradient:nope>x");
        assert_eq!(plain("a < b"), "a < b");
    }

    #[test]
    fn plain_strips_everything() {
        assert_eq!(
            plain("&#ffaa00Hi &lthere&& <gradient:red:blue>you</gradient> &z"),
            "Hi there& you &z"
        );
    }
}
