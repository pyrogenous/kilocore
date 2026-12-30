//! Writes the placeholder 64x64 `server-icon.png`: a rounded dark tile with a "K".

use anyhow::Result;
use std::path::Path;

const K: [(u32, u32); 12] = [
    (2, 1),
    (2, 2),
    (2, 3),
    (2, 4),
    (2, 5),
    (2, 6),
    (3, 3),
    (3, 4),
    (4, 2),
    (4, 5),
    (5, 1),
    (5, 6),
];

fn pixel(x: u32, y: u32) -> [u8; 4] {
    let (cx, cy) = (x.min(63 - x), y.min(63 - y));
    if cx < 4 && cy < 4 && (4 - cx).pow(2) + (4 - cy).pow(2) > 16 {
        return [0; 4];
    }
    if K.contains(&(x / 8, y / 8)) {
        return [90, 200, 255, 255];
    }
    let shade = (30 + (x + y) / 6) as u8;
    [shade / 2, shade / 2 + 6, shade, 255]
}

pub fn write(path: &Path) -> Result<()> {
    let mut encoder = png::Encoder::new(std::fs::File::create(path)?, 64, 64);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let pixels: Vec<u8> = (0..64 * 64).flat_map(|i| pixel(i % 64, i / 64)).collect();
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(())
}
