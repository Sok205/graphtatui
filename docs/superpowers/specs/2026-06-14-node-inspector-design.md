# Node Inspector — Design Spec

**Date:** 2026-06-14
**Status:** Approved (brainstorm), ready for implementation plan
**Feature:** 1 of 3 in the "pro graph-UX" batch (inspector → pathfinding viz → relation filter)

## Goal

Add a floating, toggleable **node inspector** overlay to the explorer TUI that shows
the selected node's identity, degree, and a per-relation breakdown — so the explorer
answers "what is this node and what does it connect to" the way Neo4j Bloom /
Linkurious property panels do, without leaving the terminal.

## Scope

In scope:
- A floating overlay (same machinery as the existing `?` help overlay) bound to a
  toggle key, showing the currently selected node.
- Per-relation breakdown with counts, colored by the existing relation palette.
- Three count modes (Both / Global / Local) cycled by a key; default Both; mode
  persists across opens within a session.
- Scrolling when the relation list overflows the box.

Out of scope (later batches): pathfinding visualization, interactive relation
filtering, editing node data, multi-node selection.

## User-facing behavior

### Keys (explorer screen only)
- `Enter` — toggle the inspector for the currently selected node (open if closed,
  close if open). If nothing is selected, set status `"Select a node first (j/k)"`
  and do not open.
- While the inspector is open:
  - `m` — cycle count mode: Both → Global → Local → Both.
  - `↑` / `↓` (and `k` / `j`) — scroll the relation list when it overflows.
  - `Esc` or `Enter` — close. Esc closes the inspector **before** any other global
    Esc handling.
  - The inspector swallows the next key after opening is not required — unlike help,
    it is interactive, so keys are routed to it explicitly while open.

### Layout (floating, centered)
```
┌─ Albert_Einstein ──────────────┐
│ id    Albert_Einstein          │
│ label Albert Einstein          │
│ degree  5/47   (2/12↑  3/35↓)  │
│                                │
│ Relations            loaded/tot│
│  ● isAffiliatedTo      3/12    │
│  ● influences          2/8     │
│  ● wasBornIn           0/1     │
│  ● diedIn              0/1     │
│           [m] mode: both       │
└────────────────────────────────┘
```
- Title = node label (or id when label is empty/equal to id).
- `id` row always shows the raw id. `label` row omitted when label == id.
- `degree` row: `unique/total` plus `(out↑ in↓)` using the same mode formatting.
- `●` glyph colored via `RelationPalette` (same color the edges use), so the panel
  doubles as a per-node legend.
- Relations sorted by **total** count descending, then relation name ascending for
  determinism.
- Mode line `[m] mode: both|global|local`.

### Count modes
- **Both** (default): each number rendered `loaded/total` (e.g. `3/12`).
- **Global**: only totals (`12`). Header reads `total`.
- **Local**: only loaded (`3`). Header reads `loaded`.

## Data model

### Global numbers (from RocksDB, computed once per open)
- Degree totals: existing `queries::get_degree()` → `NodeDegree { successor_count,
  predecessor_count, unique_neighbor_count }`.
- Relation breakdown: new `queries::relation_breakdown()`. It reuses the existing
  deduped adjacency (`find_successors` / `find_predecessors`, which already dedup by
  target) and buckets the resulting edges by `Edge::relation`, counting distinct
  out-neighbors and in-neighbors per relation. This matches the `unique_neighbor`
  semantics already used elsewhere.

```rust
// src/queries/mod.rs
/// Per-relation count of distinct out- and in-neighbors for one node.
/// Buckets the deduped successor/predecessor edges by relation.
pub struct RelationCounts {
    pub relation: String,
    pub out: u64, // distinct successors via this relation
    pub in_: u64, // distinct predecessors via this relation
}

pub fn relation_breakdown(
    repo: &GraphRepository,
    node_id: &str,
) -> Result<Vec<RelationCounts>, Box<dyn std::error::Error>>;
```

### Local numbers (from the working set, no DB)
- Counted from `explorer.ws.edges()` incident to the node, bucketed by relation, with
  out/in determined by whether the node is the edge source or target.

### Snapshot built on open
The overlay holds an immutable snapshot so rendering stays pure (no per-frame DB hits):

```rust
// src/tui/inspector.rs
pub enum CountMode { Both, Global, Local }
impl CountMode { pub fn next(self) -> Self; pub fn label(self) -> &'static str; }

pub struct RelationRow {
    pub relation: String,
    pub out_total: u64,  pub in_total: u64,
    pub out_loaded: u64, pub in_loaded: u64,
}

pub struct InspectorData {
    pub id: String,
    pub label: String,
    pub deg_unique_total: u64, pub deg_unique_loaded: u64,
    pub deg_out_total: u64, pub deg_in_total: u64,
    pub deg_out_loaded: u64, pub deg_in_loaded: u64,
    pub rows: Vec<RelationRow>, // sorted total desc, name asc
    pub scroll: usize,          // first visible relation row
}

impl InspectorData {
    /// Merge global breakdown + degree with the local working-set edge counts.
    pub fn build(
        id: String, label: String, degree: Option<NodeDegree>,
        global: Vec<RelationCounts>, local: Vec<RelationCounts>,
    ) -> Self;
    pub fn scroll_down(&mut self, page: usize);
    pub fn scroll_up(&mut self);
}
```

`build()` is pure and fully unit-testable: given global + local count vectors it
produces the merged, sorted `rows` and the degree fields (`*_loaded` summed from
`local`, `*_total` from degree/global).

## Components and responsibilities

| Unit | Responsibility |
|------|----------------|
| `queries::relation_breakdown` | One DB read → per-relation distinct neighbor counts. Pure of UI. |
| `tui/inspector.rs` (`InspectorData`, `CountMode`, `RelationRow`) | Hold the snapshot, merge global+local, sort, scroll, cycle mode. No DB, no rendering. |
| `tui/app.rs` | Own `inspector: Option<InspectorData>` + `count_mode: CountMode`. `open_inspector()` gathers data from repo+explorer and builds the snapshot; `close_inspector()` clears it. |
| `tui/event.rs` | Route `Enter`/`Esc`/`m`/scroll while open; gate open on a selection. |
| `tui/ui.rs` | `render_inspector_overlay(f, area, &InspectorData, mode, &palette)` — pure draw from the snapshot. |

## Data flow

```
Enter pressed (explorer, node selected)
  └─ App::open_inspector()
       ├─ id/label  ← ws.selected() + ws.label()/get_node_label()
       ├─ degree    ← queries::get_degree()
       ├─ global    ← queries::relation_breakdown()
       ├─ local     ← count ws.edges() incident to node
       └─ InspectorData::build(...) → stored in App.inspector
Frame render
  └─ if let Some(data) = &app.inspector { render_inspector_overlay(... app.count_mode ...) }
m pressed        → app.count_mode = app.count_mode.next(); needs_redraw
↑/↓ pressed      → data.scroll_up()/scroll_down(page); needs_redraw
Esc/Enter        → App::close_inspector(); needs_redraw
```

`count_mode` lives on `App` (not the snapshot) so it persists across opens. `scroll`
lives on the snapshot (resets each open, which is the desired behavior).

## Error handling & edge cases
- **Nothing selected** → status hint, overlay not opened.
- **Node with no edges** → `rows` empty; body shows `no relations`.
- **`get_degree` returns None** (node absent / dangling) → totals shown as `?`; local
  counts still render. (Mirrors the existing seed() "not found" handling.)
- **`relation_breakdown` DB error** → `open_inspector` sets status with the error and
  does not open; never panics in the render path.
- **Long relation names / narrow terminal** → relation name column truncated with `…`;
  overlay width clamped to terminal like `centered_rect` already does.
- **Esc precedence** → inspector close handled before global/back Esc so one Esc
  doesn't also pop the screen.

## Testing

Pure unit tests (no DB):
- `CountMode::next` cycles Both→Global→Local→Both; `label` strings correct.
- `InspectorData::build` merges: totals from degree/global, loaded from local; a
  relation present locally but (impossibly) absent globally still appears; rows sorted
  total-desc then name-asc; degree `*_loaded` = sum of local out/in.
- `scroll_down`/`scroll_up` clamp at both ends; `scroll_down` by a page never exceeds
  `rows.len().saturating_sub(1)`.

DB-backed tests (temp fixture DB, same pattern as `explorer::tests::seed_fixture`):
- `relation_breakdown` on a node with two relations returns correct out/in distinct
  counts; empty for an isolated node; relations sorted/grouped correctly.

Manual smoke (documented, not automated): open inspector on `Albert_Einstein` in
YAGO3-10, verify `m` cycles modes and totals match `query count-neighbors`.

## Files

- Create: `src/tui/inspector.rs`
- Create: `docs/superpowers/specs/2026-06-14-node-inspector-design.md` (this file)
- Modify: `src/queries/mod.rs` (add `RelationCounts`, `relation_breakdown` + tests)
- Modify: `src/tui/mod.rs` (declare `mod inspector;`)
- Modify: `src/tui/app.rs` (inspector/count_mode fields + open/close)
- Modify: `src/tui/event.rs` (key routing)
- Modify: `src/tui/ui.rs` (render_inspector_overlay)
- Modify: `README.md` (document `Enter` inspector + `m` mode in the TUI key list)

## Non-goals / YAGNI
- No caching of breakdown across opens (one prefix scan is cheap; correctness over a
  stale cache).
- No config knobs for the inspector layout in this batch.
- No mouse interaction inside the overlay (keyboard only), matching the help overlay.
