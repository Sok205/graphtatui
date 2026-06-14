//! Chrome color theme for the TUI. One owner for the explorer's UI colors
//! (borders, titles, selection, badges, super-node boxes, the focus pulse), so
//! the whole interface re-skins from a single switch. Edge/node *data* colors —
//! the relation palette and the degree ramp — are deliberately left out: those
//! encode information and are owned by `palette.rs` / `color.rs`.

use ratatui::style::{Color, Modifier};
use ratatui::symbols::Marker;
use ratatui::widgets::BorderType;

/// The selectable themes. `Synthwave` is the default (pink/cyan on dark).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeKind {
    #[default]
    Synthwave,
    Matrix,
    Mono,
}

impl ThemeKind {
    /// Next theme in the cycle (wraps), for the `t` key.
    pub fn next(self) -> ThemeKind {
        match self {
            ThemeKind::Synthwave => ThemeKind::Matrix,
            ThemeKind::Matrix => ThemeKind::Mono,
            ThemeKind::Mono => ThemeKind::Synthwave,
        }
    }

    /// Short human label, shown in the status line on a theme switch.
    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Synthwave => "synthwave",
            ThemeKind::Matrix => "matrix",
            ThemeKind::Mono => "mono",
        }
    }

    /// Parse a config `[viz] theme = "..."` value (case-insensitive). Unknown
    /// names return `None` so the caller can fall back to the default.
    pub fn from_config_str(s: &str) -> Option<ThemeKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "synthwave" => Some(ThemeKind::Synthwave),
            "matrix" => Some(ThemeKind::Matrix),
            "mono" => Some(ThemeKind::Mono),
            _ => None,
        }
    }
}

/// Resolved chrome styling for one theme. `Copy` so it can be freely moved into
/// the Canvas paint closure. Beyond colors, each theme varies its border shape,
/// canvas marker, text emphasis, and panel background so the themes read as
/// distinct interfaces, not recolors.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub accent: Color,
    pub border: Color,
    pub title: Color,
    pub text: Color,
    pub dim: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub badge: Color,
    pub super_node: Color,
    pub pulse: Color,
    /// Border shape for panels and overlays.
    pub border_type: BorderType,
    /// Canvas marker used to rasterize the graph (and minimap).
    pub marker: Marker,
    /// Emphasis applied to panel/overlay titles.
    pub title_modifier: Modifier,
    /// Emphasis applied to on-canvas node labels.
    pub label_modifier: Modifier,
    /// Optional fill behind overlays; `None` keeps the terminal background.
    pub panel_bg: Option<Color>,
}

impl Theme {
    /// The palette for a theme kind.
    pub fn of(kind: ThemeKind) -> Theme {
        match kind {
            // Soft neon: rounded borders, smooth Braille graph, italic titles, a
            // deep-purple panel surface.
            ThemeKind::Synthwave => Theme {
                accent: Color::Rgb(255, 110, 199),
                border: Color::Rgb(180, 90, 200),
                title: Color::Rgb(255, 128, 223),
                text: Color::Rgb(240, 240, 255),
                dim: Color::Rgb(120, 100, 150),
                selection_bg: Color::Rgb(255, 110, 199),
                selection_fg: Color::Rgb(20, 10, 30),
                badge: Color::Rgb(255, 225, 120),
                super_node: Color::Rgb(120, 220, 255),
                pulse: Color::Rgb(0, 240, 255),
                border_type: BorderType::Rounded,
                marker: Marker::Braille,
                title_modifier: Modifier::BOLD.union(Modifier::ITALIC),
                label_modifier: Modifier::empty(),
                panel_bg: Some(Color::Rgb(28, 18, 40)),
            },
            // CRT digital-rain: heavy borders, chunky HalfBlock graph, bold
            // monochrome-green text on a near-black surface.
            ThemeKind::Matrix => Theme {
                accent: Color::Rgb(0, 255, 90),
                border: Color::Rgb(0, 200, 70),
                title: Color::Rgb(120, 255, 140),
                text: Color::Rgb(150, 255, 150),
                dim: Color::Rgb(0, 110, 50),
                selection_bg: Color::Rgb(0, 255, 90),
                selection_fg: Color::Rgb(0, 20, 0),
                badge: Color::Rgb(190, 255, 120),
                super_node: Color::Rgb(0, 230, 140),
                pulse: Color::Rgb(180, 255, 190),
                border_type: BorderType::Thick,
                marker: Marker::HalfBlock,
                title_modifier: Modifier::BOLD,
                label_modifier: Modifier::BOLD,
                panel_bg: Some(Color::Rgb(2, 12, 2)),
            },
            // Minimal classic terminal: double borders, sparse Dot graph,
            // dimmed grayscale, no panel fill.
            ThemeKind::Mono => Theme {
                accent: Color::Rgb(235, 235, 235),
                border: Color::Rgb(160, 160, 160),
                title: Color::Rgb(255, 255, 255),
                text: Color::Rgb(220, 220, 220),
                dim: Color::Rgb(110, 110, 110),
                selection_bg: Color::Rgb(225, 225, 225),
                selection_fg: Color::Rgb(15, 15, 15),
                badge: Color::Rgb(255, 255, 255),
                super_node: Color::Rgb(185, 185, 185),
                pulse: Color::Rgb(255, 255, 255),
                border_type: BorderType::Double,
                marker: Marker::Dot,
                title_modifier: Modifier::BOLD,
                label_modifier: Modifier::DIM,
                panel_bg: None,
            },
        }
    }
}

/// Breathing radius for the selected node's halo: oscillates from `base` up to
/// `base * 1.35` and back over a fixed period, driven by the animation frame
/// counter. Always within `[base, base * 1.35]`.
pub fn pulse_radius(base: f64, frame: u64) -> f64 {
    const PERIOD: f64 = 16.0;
    const AMP: f64 = 0.35;
    let phase = (frame % PERIOD as u64) as f64 / PERIOD * std::f64::consts::TAU;
    // 0.5*(1 - cos) sweeps 0..1, so the factor sweeps 1.0 .. 1.0+AMP.
    base * (1.0 + AMP * 0.5 * (1.0 - phase.cos()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_cycles_through_all_kinds_and_wraps() {
        let mut k = ThemeKind::Synthwave;
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(k);
            k = k.next();
        }
        assert_eq!(
            seen,
            vec![ThemeKind::Synthwave, ThemeKind::Matrix, ThemeKind::Mono]
        );
        assert_eq!(k, ThemeKind::Synthwave, "cycle wraps back to start");
    }

    #[test]
    fn of_gives_distinct_accent_per_kind() {
        let a = Theme::of(ThemeKind::Synthwave).accent;
        let b = Theme::of(ThemeKind::Matrix).accent;
        let c = Theme::of(ThemeKind::Mono).accent;
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
    }

    #[test]
    fn themes_differ_beyond_color() {
        let s = Theme::of(ThemeKind::Synthwave);
        let m = Theme::of(ThemeKind::Matrix);
        let o = Theme::of(ThemeKind::Mono);
        // Distinct border shapes, markers, and panel backgrounds give each theme
        // its own identity beyond foreground color.
        assert_ne!(s.border_type, m.border_type);
        assert_ne!(m.border_type, o.border_type);
        assert_ne!(s.marker, m.marker);
        assert_ne!(m.marker, o.marker);
        assert!(s.panel_bg.is_some() && m.panel_bg.is_some());
        assert!(o.panel_bg.is_none());
        assert!(s.title_modifier.contains(Modifier::ITALIC));
        assert!(m.label_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn from_config_str_parses_known_names_case_insensitively() {
        assert_eq!(
            ThemeKind::from_config_str("synthwave"),
            Some(ThemeKind::Synthwave)
        );
        assert_eq!(
            ThemeKind::from_config_str("  MATRIX "),
            Some(ThemeKind::Matrix)
        );
        assert_eq!(ThemeKind::from_config_str("Mono"), Some(ThemeKind::Mono));
        assert_eq!(ThemeKind::from_config_str("nonsense"), None);
    }

    #[test]
    fn pulse_radius_stays_within_bounds() {
        let base = 10.0;
        for frame in 0..64 {
            let r = pulse_radius(base, frame);
            assert!(r >= base - 1e-9, "frame {frame}: {r} < base");
            assert!(r <= base * 1.35 + 1e-9, "frame {frame}: {r} > base*1.35");
        }
    }

    #[test]
    fn pulse_radius_starts_at_base_and_varies() {
        let base = 10.0;
        assert!(
            (pulse_radius(base, 0) - base).abs() < 1e-9,
            "frame 0 is base"
        );
        // Half a period later it reaches the peak.
        assert!(
            (pulse_radius(base, 8) - base * 1.35).abs() < 1e-9,
            "frame 8 is peak"
        );
        assert!(pulse_radius(base, 4) > base, "mid-rise is above base");
    }
}
