//! Relation-aware coloring for the explorer: each relation type gets a stable
//! color (config override first, else a deterministic palette pick), so an
//! arbitrary dataset's edges are legible at a glance.

use ratatui::style::Color;
use std::collections::HashMap;

/// The cycle of colors auto-assigned to relations without an explicit override.
const PALETTE: &[Color] = &[
    Color::Cyan,
    Color::Yellow,
    Color::Green,
    Color::Magenta,
    Color::Blue,
    Color::Red,
    Color::LightGreen,
    Color::LightBlue,
    Color::LightMagenta,
    Color::LightYellow,
];

#[derive(Default)]
pub struct RelationPalette {
    overrides: HashMap<String, Color>,
}

impl RelationPalette {
    /// Build a palette seeded with explicit relation -> color overrides.
    pub fn with_overrides(overrides: HashMap<String, Color>) -> Self {
        Self { overrides }
    }

    /// Stable color for a relation: config override, else a deterministic palette
    /// pick keyed by a hash of the relation string (same color every run). Pure,
    /// so it can be called freely from the immutable render path.
    pub fn color(&self, relation: &str) -> Color {
        if let Some(c) = self.overrides.get(relation) {
            return *c;
        }
        PALETTE[(fnv1a(relation) as usize) % PALETTE.len()]
    }
}

/// Map a config color name to a ratatui [`Color`]. Returns `None` for unknown
/// names so the caller can fall back to auto-assignment.
pub fn parse_color(name: &str) -> Option<Color> {
    let c = match name.trim().to_ascii_lowercase().as_str() {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" => Color::DarkGray,
        "white" => Color::White,
        "lightred" => Color::LightRed,
        "lightgreen" => Color::LightGreen,
        "lightyellow" => Color::LightYellow,
        "lightblue" => Color::LightBlue,
        "lightmagenta" => Color::LightMagenta,
        "lightcyan" => Color::LightCyan,
        _ => return None,
    };
    Some(c)
}

/// Build the override map from the dataset config's `[viz.relation_colors]`,
/// silently skipping any unrecognized color names.
pub fn overrides_from_config(colors: &HashMap<String, String>) -> HashMap<String, Color> {
    colors
        .iter()
        .filter_map(|(rel, name)| parse_color(name).map(|c| (rel.clone(), c)))
        .collect()
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_is_deterministic_across_calls() {
        let p = RelationPalette::default();
        assert_eq!(p.color("/r/IsA"), p.color("/r/IsA"));
    }

    #[test]
    fn override_takes_precedence() {
        let mut o = HashMap::new();
        o.insert("/r/IsA".to_string(), Color::Red);
        let p = RelationPalette::with_overrides(o);
        assert_eq!(p.color("/r/IsA"), Color::Red);
    }

    #[test]
    fn distinct_relations_are_independent() {
        let p = RelationPalette::default();
        // Not asserting inequality (hash collisions are legal), only that each
        // relation resolves to a color in the palette deterministically.
        assert!(PALETTE.contains(&p.color("/r/PartOf")));
        assert!(PALETTE.contains(&p.color("/r/Synonym")));
    }

    #[test]
    fn parses_basic_color_names() {
        assert_eq!(parse_color("green"), Some(Color::Green));
        assert_eq!(parse_color("LightBlue"), Some(Color::LightBlue));
        assert_eq!(parse_color("nonsense"), None);
    }

    #[test]
    fn overrides_from_config_skips_unknown() {
        let mut cfg = HashMap::new();
        cfg.insert("/r/IsA".to_string(), "green".to_string());
        cfg.insert("/r/Bad".to_string(), "chartreuse".to_string());
        let o = overrides_from_config(&cfg);
        assert_eq!(o.len(), 1);
        assert_eq!(o.get("/r/IsA"), Some(&Color::Green));
    }
}
