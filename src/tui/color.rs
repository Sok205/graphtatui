//! Perceptual color ramps for the explorer, with a truecolor → 256-color
//! fallback so degree/heat coloring stays legible on terminals without 24-bit
//! color (crossterm does not auto-downsample `Color::Rgb`).

use ratatui::style::Color;
use std::sync::OnceLock;

/// Whether the terminal advertises 24-bit color via `COLORTERM`. Cached once.
fn supports_truecolor() -> bool {
    static SUPPORTS: OnceLock<bool> = OnceLock::new();
    *SUPPORTS.get_or_init(|| {
        std::env::var("COLORTERM")
            .map(|v| v.contains("truecolor") || v.contains("24bit"))
            .unwrap_or(false)
    })
}

/// Convert an sRGB triple to a ratatui color: truecolor when available, else the
/// nearest xterm-256 cube/grayscale index (near-universal).
pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    if supports_truecolor() {
        Color::Rgb(r, g, b)
    } else {
        Color::Indexed(rgb_to_xterm256(r, g, b))
    }
}

/// Map a `colorous::Gradient` sample at `t` in `[0, 1]` to a ratatui color.
pub fn ramp(gradient: colorous::Gradient, t: f64) -> Color {
    let c = gradient.eval_continuous(t.clamp(0.0, 1.0));
    rgb(c.r, c.g, c.b)
}

/// Color a node by its degree on a perceptual (viridis) ramp. Degree is mapped
/// through a log scale so the common low-degree nodes still spread across the
/// ramp while hubs saturate at the top.
pub fn degree_color(unique_neighbor_count: u32) -> Color {
    let t = (f64::from(unique_neighbor_count) + 1.0).ln() / (1000.0_f64).ln();
    ramp(colorous::VIRIDIS, t)
}

/// Map an sRGB triple to the nearest xterm-256 palette index. Uses the 6×6×6
/// color cube (indices 16..=231) or the grayscale ramp (232..=255), whichever
/// is closer.
fn rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
    let to_cube = |v: u8| -> u8 {
        // xterm cube levels: 0, 95, 135, 175, 215, 255.
        match v {
            0..=47 => 0,
            48..=114 => 1,
            115..=154 => 2,
            155..=194 => 3,
            195..=234 => 4,
            _ => 5,
        }
    };
    let cube_level = [0u16, 95, 135, 175, 215, 255];
    let (cr, cg, cb) = (to_cube(r), to_cube(g), to_cube(b));
    let cube_idx = 16 + 36 * cr + 6 * cg + cb;
    let cube_err = sq(cube_level[cr as usize], r)
        + sq(cube_level[cg as usize], g)
        + sq(cube_level[cb as usize], b);

    // Grayscale ramp (232..=255): levels 8, 18, ..., 238.
    let gray = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let gray_step = ((gray as i32 - 8).clamp(0, 238) / 10) as u16;
    let gray_level = (8 + gray_step * 10) as u8;
    let gray_idx = (232 + gray_step).min(255) as u8;
    let gray_err =
        sq(u16::from(gray_level), r) + sq(u16::from(gray_level), g) + sq(u16::from(gray_level), b);

    if gray_err < cube_err {
        gray_idx
    } else {
        cube_idx
    }
}

fn sq(level: u16, v: u8) -> u32 {
    let d = i32::from(level) - i32::from(v);
    (d * d) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degree_color_is_monotone_endpoints() {
        // Low and high degree should land at different ends of the ramp.
        let low = degree_color(1);
        let high = degree_color(5000);
        assert_ne!(low, high);
    }

    #[test]
    fn xterm256_pure_colors_land_in_cube() {
        assert_eq!(rgb_to_xterm256(255, 0, 0), 196); // bright red
        assert_eq!(rgb_to_xterm256(0, 0, 0), 16); // black corner of cube
    }

    #[test]
    fn ramp_is_deterministic() {
        assert_eq!(ramp(colorous::VIRIDIS, 0.5), ramp(colorous::VIRIDIS, 0.5));
    }
}
