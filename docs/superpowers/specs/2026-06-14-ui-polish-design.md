# Explorer UI Polish — Design

**Date:** 2026-06-14
**Branch:** `feat/explorer-ui-polish` (off `feat/explorer-big-graph-ux`)
**Status:** Approved

Three visual features for the graphtatui TUI explorer, layered on the existing
big-graph UX (inspector, LOD zoom, radial layout, super-nodes, density heatmap).
The UX is settled; this pass adds visual punch and at-a-glance widgets.

## Goal

Make the explorer read as a polished, "wow" terminal UI: a **minimap** for
orientation, a **stats dashboard** for at-a-glance composition, and a **theme
system** with a **breathing pulse** on the focused node — all driven by a single
`Theme` color backbone.

## Architecture — `Theme` backbone

Chrome colors (`Color::Cyan`, `Magenta`, `Yellow`, `DarkGray`, …) are currently
hardcoded across ~30 sites in `ui.rs`. All three features touch color, so a
single owner is introduced first.

**`src/tui/theme.rs` (new)**

- `enum ThemeKind { Synthwave, Matrix, Mono }` — `next()` cycles, wrapping;
  `from_config_str(&str) -> Option<ThemeKind>` parses the config default.
- `struct Theme` with named role colors:
  `accent`, `border`, `text`, `dim`, `selection_bg`, `selection_fg`, `badge`,
  `super_node`, `pulse`, `title`.
- `Theme::of(ThemeKind) -> Theme` returns the palette for a kind. Each kind
  yields visibly distinct role colors.
- The relation palette (`palette.rs`) and degree ramp (`color.rs`) stay as-is —
  separate concerns (YAGNI). Theme governs **chrome** only.

`App` gains `theme: ThemeKind` (default from config `[viz] theme = "..."`, else
`Synthwave`). Key **`t`** cycles it. `ui.rs` reads `Theme::of(app.theme).role`
instead of literals at chrome sites (title bars, borders, selection, badges,
super-node boxes, help/inspector/stats accents). Edge/node *data* colors
(relation palette, degree ramp) are unchanged.

### Config

`config.rs` `VizConfig` gains optional `theme: Option<String>`. Invalid/missing →
`Synthwave`. Documented in README.

## Feature 1 — Minimap + viewport

**`src/tui/explorer/minimap.rs` (new, pure)**

```rust
pub struct Minimap {
    pub nodes: Vec<(f64, f64)>,      // downsampled node coords, content space
    pub viewport: [f64; 4],          // [min_x, max_x, min_y, max_y] of main view
    pub bounds: [f64; 4],            // content bounds the minimap spans
}

impl Minimap {
    /// Build from all node positions, the content bounds, and the current main
    /// viewport. `cap` downsamples nodes (deterministic stride) so a 10k-node
    /// set still draws cheaply.
    pub fn build(
        positions: &[(f64, f64)],
        content_bounds: [f64; 4],
        viewport: [f64; 4],
        cap: usize,
    ) -> Minimap;
}
```

Pure geometry, no rendering. `cap = 400`.

**`ui.rs`** draws it as a small bordered `Canvas` (~26 wide × 10 tall) docked at
the **bottom-right** of the graph area (above the relation legend if both show;
legend is top-right, minimap bottom-right, so no overlap). Nodes as
`theme.dim` `Points`; viewport as a `theme.accent` `Rectangle`. Canvas bounds =
`minimap.bounds`.

**Visibility:** auto-show when `ws.node_count() > MINIMAP_AUTO_NODES` (40) **or**
`zoom > 1.0`. `App.minimap_override: Option<bool>`; **`M`** flips it
(`None`→`Some(!auto)`, then toggles the bool). Effective =
`override.unwrap_or(auto)`.

## Feature 2 — Stats dashboard (whole working set)

**`src/tui/explorer/stats.rs` (new, pure)**

```rust
pub struct WorkingSetStats {
    pub node_count: usize,
    pub edge_count: usize,
    pub super_count: usize,
    pub hub_count: usize,            // in-set degree >= HUB_DEGREE (6)
    pub leaf_count: usize,           // in-set degree == 1
    pub relations: Vec<(String, u64)>,   // loaded-edge count per relation, desc
    pub degree_histogram: Vec<u64>,      // bucketed in-set degree, for a sparkline
}

impl WorkingSetStats {
    pub fn compute(ws: &WorkingSet, is_super: impl Fn(&NodeId) -> bool) -> Self;
}
```

- **relations**: count loaded edges by relation, sort by count desc.
- **in-set degree**: number of loaded edges incident to a node (both directions).
  Super-nodes excluded from the histogram and hub/leaf counts (they are not real
  nodes), but counted in `super_count`.
- **degree_histogram**: `DEGREE_BUCKETS` (12) linear buckets from 1..=max in-set
  degree; the last bucket catches the tail.

**`ui.rs`** renders a floating overlay (toggle **`s`**, same `Clear`+centered
pattern as the inspector/help — does not reflow the canvas). Layout inside:

- Title `Working set`.
- Relations via ratatui **`BarChart`** (top `STATS_REL_ROWS` = 6 relations,
  short relation names, bars colored `theme.accent`).
- Degree spread via ratatui **`Sparkline`** over `degree_histogram`.
- Footer line: `N nodes · H hubs · L leaves` and, if any, `· S super-nodes`.

Empty working set → a `(no nodes loaded)` hint instead of charts.

## Feature 3 — Focus pulse + animation tick

**Event loop (`src/tui/mod.rs` run loop):** the crossterm poll already exists;
its timeout is set to **100 ms** so the loop wakes ~10×/s even with no input.
Each wake bumps `App.anim_frame: u64` and redraws. (The existing
`layout_tick`/settling logic is preserved and runs on the same wake.)

**Pulse:** pure helper in `theme.rs`:

```rust
/// Selected-node halo radius, breathing around `base` with a fixed period.
pub fn pulse_radius(base: f64, frame: u64) -> f64; // base*(1.0 .. 1.35)
```

`ui.rs` uses `pulse_radius(halo_r, app.anim_frame)` for the selected node's halo
and draws it in `theme.pulse`. Bounded so it never exceeds `base * 1.35`.

## Files

| File | Change |
|---|---|
| `src/tui/theme.rs` | **new** — `ThemeKind`, `Theme`, `Theme::of`, `pulse_radius` |
| `src/tui/explorer/minimap.rs` | **new** — pure `Minimap::build` |
| `src/tui/explorer/stats.rs` | **new** — pure `WorkingSetStats::compute` |
| `src/tui/ui.rs` | render minimap + stats overlay; thread theme through chrome; pulse halo |
| `src/tui/app.rs` | fields `theme`, `show_stats`, `minimap_override`, `anim_frame`; toggles `cycle_theme`, `toggle_stats`, `toggle_minimap`; read config theme |
| `src/tui/event.rs` | bind `s` / `M` / `t`; ignore-but-redraw on tick |
| `src/tui/mod.rs` | module decls; 100 ms poll tick → bump `anim_frame` |
| `src/tui/explorer/mod.rs` | `pub mod minimap; pub mod stats;`; expose `WorkingSet` accessors if missing |
| `src/config.rs` | `VizConfig.theme: Option<String>` |
| `README.md` | document `s` / `M` / `t`, themes, config key |

## Constants

- `MINIMAP_AUTO_NODES = 40`, minimap node `cap = 400`, size 26×10.
- `HUB_DEGREE = 6`, `DEGREE_BUCKETS = 12`, `STATS_REL_ROWS = 6`.
- Animation tick = 100 ms; `pulse_radius` peak = `base * 1.35`, period ~16 frames.

## Testing

- **theme**: `ThemeKind::next` wraps through all kinds; `Theme::of` gives
  distinct `accent` per kind; `from_config_str` parses known names, rejects junk.
- **pulse_radius**: stays in `[base, base*1.35]`; varies with frame; period
  returns near `base`.
- **minimap**: `build` maps a node at content-bounds corner to the matching
  minimap corner; viewport array passes through; node count respects `cap`.
- **stats**: relations counted and sorted desc; in-set degree → correct hub/leaf
  counts; super-nodes excluded from histogram but counted in `super_count`;
  empty working set → zeros.

No new dependencies (`BarChart`, `Sparkline` ship with ratatui). Suite stays
green; `cargo check`/`clippy`/`test` clean.

## Out of scope

Directional edge arrowheads (considered, deferred), per-relation theme palettes,
animated theme cross-fades, minimap click-to-pan.
