# Super-nodes (Relation Aggregation) — Design Spec

**Date:** 2026-06-14
**Status:** Approved (brainstorm), ready for implementation
**Feature:** big-graph aggregation — collapse high-degree fan-outs into
expandable per-relation super-nodes.

## Goal

Tame high-degree hubs in the explorer: when expanding a node would add more than
a threshold of neighbors via one relation, add a single **super-node**
(`▣ relation ×N`) instead of N individual nodes. Selecting a super-node and
pressing `e`/Enter materializes its members in pages. This keeps the working set
small and the canvas readable on graphs like YAGO3-10, and — by counting via a
prefix scan rather than fetching members — a 10k-degree hub never loads 10k nodes.

## Decisions (locked in brainstorm)

- Group **by relation type** (one super per relation+direction).
- Collapse **automatically** when a relation contributes **> 15** neighbors.
- Open a super-node with **`e`/`i`/`b`/Enter**; it materializes the next
  `expand_limit` (50) members and keeps a smaller super for the remainder.

## Model

A super-node is a synthetic node in the working set plus side metadata:

```rust
// src/tui/explorer/aggregate.rs
pub const SUPER_THRESHOLD: usize = 15;
pub const SUPER_PREFIX: char = '\u{1}'; // control char → cannot collide with real ids

pub struct SuperMeta {
    pub parent: NodeId,
    pub relation: String,
    pub outgoing: bool,
    pub remaining: usize, // members not yet materialized
}

/// Deterministic synthetic id so re-expanding the same parent+relation+dir maps
/// to the same super-node.
pub fn super_id(parent: &str, relation: &str, outgoing: bool) -> NodeId;
/// Display label, e.g. "▣ isAffiliatedTo ×340".
pub fn super_label(relation: &str, remaining: usize) -> String;
/// Decide, from per-relation counts, which (relation, dir) groups collapse.
/// Returns groups to collapse (> threshold) and groups to expand individually.
pub fn plan_groups(counts: &[RelationCounts], dir: Dir, threshold: usize)
    -> (Vec<GroupPlan>, Vec<GroupPlan>); // (collapse, individual)
```

`GroupPlan { relation, outgoing, count }`. `plan_groups` is pure and the core of
the unit tests.

The explorer holds `supers: HashMap<NodeId, SuperMeta>`. A super-node also appears
in `WorkingSet` as a normal `NodeView` (id = `super_id`, label = `super_label`)
with an edge `parent → super` (synthetic `triple_id`), so layout / radial / LOD /
selection treat it like any node with **no special-casing**.

## Expansion flow (`expand_selected`, rewritten)

Driven by per-relation counts, not member fetches:

1. `counts = queries::relation_breakdown(repo, center)` — cheap prefix scan,
   per-relation distinct out/in counts, **no member materialization**.
2. `(collapse, individual) = aggregate::plan_groups(&counts, dir, SUPER_THRESHOLD)`.
3. For each `individual` group: fetch its members with the direction-aware
   `queries::neighbors_by_relation_dir(repo, center, relation, outgoing)`
   (targeted `relation_index` scan) and add them as normal nodes + edges
   (reusing the existing absorb logic).
4. For each `collapse` group: subtract any members already loaded as real nodes
   from the count; if the adjusted count is still > 0, add/update a super-node
   (`super_id`) with `remaining = adjusted`, plus an edge `parent →(R) super`
   (orientation by direction). If a member is later added individually, it is
   deduped by node id; the super count is not retroactively changed (acceptable).
5. `self.focus = Some(center); self.refocus();` as today.

Hub safety: a 10k-degree node performs one `relation_breakdown` scan and adds a
handful of super-nodes — it never enumerates 10k neighbors.

## Opening a super-node (`expand_super`)

On `e`/`i`/`b`/Enter when the selected node is a super:

1. `members = queries::neighbors_by_relation_dir(repo, parent, relation, outgoing)`
   (targeted scan of just this relation).
2. Skip members already in the working set; take the next `expand_limit` (50);
   add them as real nodes + edges `parent →(R) member`.
3. `remaining = members.len() - already_loaded - materialized`.
   - `remaining > 0` → update `SuperMeta.remaining` and the node label.
   - `remaining == 0` → remove the super-node (`ws.remove_node` + drop from
     `supers`).
4. `refocus()`.

## New / changed queries

```rust
// src/queries/mod.rs
/// Neighbours of `node` via `relation` in one direction. Reads the relation
/// index and keeps only entries whose stored direction byte matches `outgoing`
/// (the index stores both directions under node\0relation\0other keys).
pub fn neighbors_by_relation_dir(
    repo: &GraphRepository, node_id: &str, relation: &str, outgoing: bool,
) -> Result<Vec<String>, Box<dyn std::error::Error>>;
```

Direction filter: value `DIRECTION_OUTGOING` means `node → other` (successor),
`DIRECTION_INCOMING` means `other → node` (predecessor).

## Rendering (`ui.rs`)

- Super-nodes draw as a small filled **Rectangle** (Canvas shape) in a bright,
  distinct color (e.g. `Color::LightMagenta`), so they read differently from the
  degree-colored dots.
- They are **always labeled** `▣ short_rel ×N` (few of them, never label-culled).
- They sit on their distance ring like any node; LOD hides/badges them by
  distance exactly as it does real nodes.

## Interaction (`event.rs`)

In `handle_explorer_navigating`, when the selected node is a super-node
(`app.explorer.is_super(&sel)`):
- `e` / `i` / `b` / `Enter` → `app.explorer.expand_super(repo, &sel)`.
Otherwise unchanged (`e/i/b` expand a real node; `Enter` opens the inspector).

`app.open_inspector`: if the selected node is a super-node, do not open — set a
status hint ("Expand this group with e"), since a super-node has no DB record.

## Integration with existing features

- **Distance / LOD / radial:** automatic — a super is a node+edge, so BFS
  distance, ring placement, and `lod_for` work unchanged. A super beyond the
  detail radius hides and is counted in `+N` badges like any node.
- **Dismiss (`x`):** `dismiss` also drops the id from `supers`.
- **Fuzzy finder / neighbor-hop:** operate on real nodes only; supers are skipped
  (their synthetic ids never come from `load_all_nodes` or the DB).

## Error handling & edge cases

- Member already individually loaded → subtracted from the super count on
  collapse; deduped by id on materialize (no double nodes/edges).
- Relation with exactly 15 neighbors → stays individual (strict `>`).
- Expanding a super whose members are all already present → `remaining` hits 0 →
  super removed.
- `neighbors_by_relation_dir` DB error → expansion logs status, adds nothing,
  never panics.
- Synthetic id collision with a real id → prevented by the `\u{1}` prefix (real
  dataset ids are printable).

## Testing

Pure unit tests (`aggregate.rs`, no DB):
- `plan_groups`: a relation with 16 collapses, 15 stays individual; out/in split
  honored for `Dir::Out` / `Dir::In` / `Dir::Both`; empty counts → empty plans.
- `super_id` is deterministic and stable across calls; differs by parent /
  relation / direction.
- `super_label` formats `▣ rel ×N` with the short relation name.
- Pagination math: 340 remaining, materialize 50 → 290 → … → 0 (helper that
  mirrors `expand_super`'s remainder computation).

DB-backed test (temp fixture, existing pattern):
- A node with a >15 single-relation fan-out: `expand_selected` adds **one**
  super-node (not 16+ real nodes) and a parent→super edge.
- `neighbors_by_relation_dir` returns only the matching-direction neighbours on a
  fixture with both directions stored.

## Files

- Create: `src/tui/explorer/aggregate.rs`
- Create: `docs/superpowers/specs/2026-06-14-super-nodes-design.md` (this file)
- Modify: `src/queries/mod.rs` (`neighbors_by_relation_dir` + test)
- Modify: `src/tui/explorer/mod.rs` (`supers` map; rewrite `expand_selected`;
  `expand_super`, `is_super`; `dismiss` cleanup; declare `mod aggregate`)
- Modify: `src/tui/event.rs` (route expand keys for supers)
- Modify: `src/tui/app.rs` (`open_inspector` skips supers; `goto`/click unaffected)
- Modify: `src/tui/ui.rs` (draw super-node rectangles + labels)
- Modify: `README.md` (document super-nodes + `e` to expand a group)

## YAGNI / non-goals

- Community-based grouping (relation grouping only).
- Configurable threshold (constant `15` for now).
- Nested super-nodes (a super inside a super).
- Super-nodes in the fuzzy finder or inspector neighbor list.
