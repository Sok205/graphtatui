#![allow(dead_code)]

pub mod aggregate;
pub mod density;
pub mod layout;
pub mod lod;
pub mod minimap;
pub mod palette;
pub mod radial;
pub mod stats;

use std::collections::{HashMap, HashSet};

use crate::db::GraphRepository;
use crate::models::{NodeId, TripleId};
use crate::queries;
use palette::RelationPalette;

pub struct NodeView {
    pub id: NodeId,
    pub label: String,
}

pub struct EdgeView {
    pub triple_id: TripleId,
    pub source: NodeId,
    pub target: NodeId,
    pub relation: String,
}

pub struct WorkingSet {
    nodes: Vec<NodeView>,
    index: HashMap<NodeId, usize>,
    edges: Vec<EdgeView>,
    edge_ids: HashSet<TripleId>,
    selected: Option<NodeId>,
    pinned: HashSet<NodeId>,
    cap: usize,
}

pub const DEFAULT_MAX_NODES: usize = 10_000;

impl WorkingSet {
    pub fn new() -> Self {
        Self::with_cap(DEFAULT_MAX_NODES)
    }

    pub fn with_cap(cap: usize) -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::new(),
            edges: Vec::new(),
            edge_ids: HashSet::new(),
            selected: None,
            pinned: HashSet::new(),
            cap,
        }
    }

    /// Number of nodes currently in the working set.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Number of edges currently in the working set.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Whether the working set has reached its node cap (further adds refused).
    pub fn is_full(&self) -> bool {
        self.nodes.len() >= self.cap
    }

    /// All nodes currently in the working set, in insertion order.
    pub fn nodes(&self) -> &[NodeView] {
        &self.nodes
    }

    /// All edges currently in the working set.
    pub fn edges(&self) -> &[EdgeView] {
        &self.edges
    }

    /// Add a node. Re-adding an existing id is a no-op (keeps the first label),
    /// matching the dedup-by-target semantics of the existing finders.
    pub fn add_node(&mut self, id: NodeId, label: impl Into<String>) {
        if self.index.contains_key(&id) {
            return;
        }
        // When full, refuse rather than evict, so nothing already loaded vanishes.
        if self.nodes.len() >= self.cap {
            return;
        }
        self.index.insert(id.clone(), self.nodes.len());
        self.nodes.push(NodeView {
            id,
            label: label.into(),
        });
    }

    /// Add a directed edge. Re-adding the same triple id is a no-op.
    pub fn add_edge(&mut self, edge: EdgeView) {
        if self.edge_ids.insert(edge.triple_id) {
            self.edges.push(edge);
        }
    }

    /// Remove a node and every edge incident to it.
    pub fn remove_node(&mut self, id: &NodeId) {
        if self.index.remove(id).is_none() {
            return;
        }
        // Preserve insertion order so cap eviction is true-LRU, then rebuild the index.
        self.nodes.retain(|n| &n.id != id);
        self.index = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        self.edges.retain(|e| &e.source != id && &e.target != id);
        self.edge_ids = self.edges.iter().map(|e| e.triple_id).collect();
        self.pinned.remove(id);
        if self.selected.as_ref() == Some(id) {
            self.selected = None;
        }
    }

    /// Human-readable label for a node, if present.
    pub fn label(&self, id: &NodeId) -> Option<&str> {
        self.index.get(id).map(|&i| self.nodes[i].label.as_str())
    }

    /// Replace a node's label (used to update a super-node's `×N` count).
    pub fn set_label(&mut self, id: &NodeId, label: impl Into<String>) {
        if let Some(&i) = self.index.get(id) {
            self.nodes[i].label = label.into();
        }
    }

    /// Whether a node id is in the working set.
    pub fn contains_node(&self, id: &NodeId) -> bool {
        self.index.contains_key(id)
    }

    /// The currently selected node, if any.
    pub fn selected(&self) -> Option<&NodeId> {
        self.selected.as_ref()
    }

    /// Select a node by id.
    pub fn select(&mut self, id: NodeId) {
        self.selected = Some(id);
    }

    /// Move selection to the next node in insertion order (wraps).
    /// With nothing selected, selects the first node.
    pub fn select_next(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let next = match self.selected.as_ref().and_then(|id| self.index.get(id)) {
            Some(&i) => (i + 1) % self.nodes.len(),
            None => 0,
        };
        self.selected = Some(self.nodes[next].id.clone());
    }

    /// Move selection to the previous node in insertion order (wraps).
    /// With nothing selected, selects the last node.
    pub fn select_prev(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let len = self.nodes.len();
        let prev = match self.selected.as_ref().and_then(|id| self.index.get(id)) {
            Some(&i) => (i + len - 1) % len,
            None => len - 1,
        };
        self.selected = Some(self.nodes[prev].id.clone());
    }

    /// Pin a node so the cap never evicts it.
    pub fn pin(&mut self, id: NodeId) {
        self.pinned.insert(id);
    }

    /// Remove a node's pin.
    pub fn unpin(&mut self, id: &NodeId) {
        self.pinned.remove(id);
    }

    /// Whether a node is pinned.
    pub fn is_pinned(&self, id: &NodeId) -> bool {
        self.pinned.contains(id)
    }
}

/// Direction of a neighbour expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Out,
    In,
    Both,
}

/// Default number of neighbours a single expansion pulls in before the node is
/// treated as a hub and the result is truncated.
pub const DEFAULT_EXPAND_LIMIT: usize = 50;

/// Explorer screen state: the working set plus the synchronous, degree-guarded
/// expansion logic that grows it from RocksDB on demand.
pub struct Explorer {
    pub ws: WorkingSet,
    pub status: String,
    expand_limit: usize,
    positions: HashMap<NodeId, layout::Vec2>,
    temp: f32,
    params: layout::LayoutParams,
    zoom: f32,
    pan: layout::Vec2,
    palette: RelationPalette,
    /// The semantic centre of the view: the node the radial layout and LOD
    /// distances are computed around. Set when you seed or expand a node (not on
    /// mere cursor movement), so navigating with j/k doesn't reshuffle the graph.
    focus: Option<NodeId>,
    /// BFS hop-distance from the focus over the working-set graph. Rebuilt on
    /// focus/topology changes, read every frame for LOD.
    distances: HashMap<NodeId, u32>,
    /// Metadata for synthetic super-nodes (relation-aggregated neighbour groups),
    /// keyed by their synthetic node id.
    supers: HashMap<NodeId, aggregate::SuperMeta>,
    /// Previous focus nodes, for back-navigation (`u`). Each focus change pushes
    /// the prior focus so you can retrace your exploration.
    history: Vec<NodeId>,
    /// Nodes to draw emphasised (e.g. the result of a palette query); cleared on
    /// the next command or Esc.
    highlight: HashSet<NodeId>,
}

/// Max nodes a single palette query may add, to keep a broad filter from
/// flooding the canvas.
const PALETTE_ADD_CAP: usize = 200;

/// Cap on the focus-history stack so deep sessions don't grow it unbounded.
const MAX_HISTORY: usize = 64;

// Start hot enough that a node can travel a full ideal-edge-length per step
// (the old value of 6.0 was below `ideal_len` = 10, so the layout froze before
// it could open up — the root cause of the clumping), and cool gently so it has
// time to relax from the radial seed into an organic shape.
const LAYOUT_RESTART_TEMP: f32 = 12.0;
const LAYOUT_COOLING: f32 = 0.94;
const SETTLE_EPSILON: f32 = 0.05;

/// Manual zoom controls (1.0 = fit all content).
const ZOOM_STEP: f32 = 1.2;
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 8.0;

impl Explorer {
    pub fn new() -> Self {
        Self::with_palette(RelationPalette::default())
    }

    /// Build an explorer whose relation coloring is seeded from the dataset
    /// config's `[viz.relation_colors]` overrides.
    pub fn with_config(cfg: &crate::config::DatasetConfig) -> Self {
        let overrides = palette::overrides_from_config(&cfg.viz.relation_colors);
        Self::with_palette(RelationPalette::with_overrides(overrides))
    }

    fn with_palette(palette: RelationPalette) -> Self {
        Self {
            ws: WorkingSet::new(),
            status: "Press / to search for a node, then e/i/b to expand".to_string(),
            expand_limit: DEFAULT_EXPAND_LIMIT,
            positions: HashMap::new(),
            temp: LAYOUT_RESTART_TEMP,
            params: layout::LayoutParams::default(),
            zoom: 1.0,
            pan: layout::Vec2::new(0.0, 0.0),
            palette,
            focus: None,
            distances: HashMap::new(),
            supers: HashMap::new(),
            history: Vec::new(),
            highlight: HashSet::new(),
        }
    }

    /// Whether a node is in the current highlight set (a palette query result).
    pub fn is_highlighted(&self, id: &NodeId) -> bool {
        self.highlight.contains(id)
    }

    /// Number of highlighted nodes.
    pub fn highlight_count(&self) -> usize {
        self.highlight.len()
    }

    /// Replace the highlight set.
    pub fn set_highlight(&mut self, nodes: HashSet<NodeId>) {
        self.highlight = nodes;
    }

    /// Clear the highlight set (Esc / next command).
    pub fn clear_highlight(&mut self) {
        self.highlight.clear();
    }

    /// Palette `neighbors`/`expand`: pull `node`'s neighbours that match the
    /// relation filters (empty = all relations) out to `depth` hops, adding them
    /// to the working set and highlighting the newly added nodes. Returns the
    /// number added (capped by [`PALETTE_ADD_CAP`]).
    pub fn run_neighbors(
        &mut self,
        repo: &GraphRepository,
        node: NodeId,
        filters: &[crate::tui::palette::RelFilter],
        depth: u32,
    ) -> usize {
        if !self.ws.contains_node(&node) {
            let label = queries::get_node_label(repo, &node.0).unwrap_or_else(|| node.0.clone());
            self.ws.add_node(node.clone(), label);
            self.positions
                .entry(node.clone())
                .or_insert(layout::Vec2::new(0.0, 0.0));
        }
        let mut added: HashSet<NodeId> = HashSet::new();
        let mut frontier = vec![node.clone()];
        'outer: for _ in 0..depth.max(1) {
            let mut next = Vec::new();
            for cur in &frontier.clone() {
                for (member, relation, outgoing) in self.filtered_neighbors(repo, cur, filters) {
                    let nid = NodeId(member);
                    if nid == *cur {
                        continue;
                    }
                    if self.ws.contains_node(&nid) {
                        self.add_edge_between(cur, &relation, outgoing, &nid);
                    } else {
                        self.add_member(repo, cur, &relation, outgoing, nid.clone());
                        added.insert(nid.clone());
                    }
                    next.push(nid);
                    if added.len() >= PALETTE_ADD_CAP {
                        break 'outer;
                    }
                }
            }
            frontier = next;
        }
        self.record_history(&node);
        self.focus = Some(node);
        self.refocus();
        self.set_highlight(added.clone());
        added.len()
    }

    /// Palette `path`: add every node of a precomputed path plus the real edges
    /// connecting consecutive nodes, then highlight the whole path.
    pub fn run_path(&mut self, repo: &GraphRepository, nodes: &[String]) -> usize {
        if nodes.is_empty() {
            return 0;
        }
        let ids: Vec<NodeId> = nodes.iter().map(|n| NodeId(n.clone())).collect();
        for (k, id) in ids.iter().enumerate() {
            if !self.ws.contains_node(id) {
                let label = queries::get_node_label(repo, &id.0).unwrap_or_else(|| id.0.clone());
                self.ws.add_node(id.clone(), label);
                if k > 0 {
                    self.place_near(&ids[k - 1], id);
                } else {
                    self.positions
                        .entry(id.clone())
                        .or_insert(layout::Vec2::new(0.0, 0.0));
                }
            }
        }
        for w in ids.windows(2) {
            if let Some((relation, outgoing)) = self.connecting_edge(repo, &w[0], &w[1]) {
                self.add_edge_between(&w[0], &relation, outgoing, &w[1]);
            }
        }
        self.record_history(&ids[0]);
        self.focus = Some(ids[0].clone());
        self.refocus();
        self.set_highlight(ids.iter().cloned().collect());
        ids.len()
    }

    /// Neighbours of `node` matching the relation filters, as
    /// `(member_id, relation, outgoing)`. Empty filters = every relation, both
    /// directions.
    fn filtered_neighbors(
        &self,
        repo: &GraphRepository,
        node: &NodeId,
        filters: &[crate::tui::palette::RelFilter],
    ) -> Vec<(String, String, bool)> {
        let mut out = Vec::new();
        if filters.is_empty() {
            for e in queries::find_successors(repo, &node.0).unwrap_or_default() {
                out.push((e.target.0, e.relation, true));
            }
            for e in queries::find_predecessors(repo, &node.0).unwrap_or_default() {
                out.push((e.target.0, e.relation, false));
            }
        } else {
            for f in filters {
                let dirs: &[bool] = match f.dir {
                    crate::tui::palette::Dir::Out => &[true],
                    crate::tui::palette::Dir::In => &[false],
                    crate::tui::palette::Dir::Both => &[true, false],
                };
                for &outgoing in dirs {
                    let members =
                        queries::neighbors_by_relation_dir(repo, &node.0, &f.relation, outgoing)
                            .unwrap_or_default();
                    for m in members {
                        out.push((m, f.relation.clone(), outgoing));
                    }
                }
            }
        }
        out
    }

    /// The real edge connecting `u` and `v`, as `(relation, outgoing_from_u)`.
    fn connecting_edge(
        &self,
        repo: &GraphRepository,
        u: &NodeId,
        v: &NodeId,
    ) -> Option<(String, bool)> {
        for e in queries::find_successors(repo, &u.0).unwrap_or_default() {
            if e.target == *v {
                return Some((e.relation, true));
            }
        }
        for e in queries::find_predecessors(repo, &u.0).unwrap_or_default() {
            if e.target == *v {
                return Some((e.relation, false));
            }
        }
        None
    }

    /// Add a real edge between two already-loaded nodes (dedup by synthetic id).
    fn add_edge_between(&mut self, u: &NodeId, relation: &str, outgoing: bool, v: &NodeId) {
        let (source, target) = if outgoing {
            (u.clone(), v.clone())
        } else {
            (v.clone(), u.clone())
        };
        let tid = aggregate::member_edge_tid(&source.0, relation, &target.0);
        self.ws.add_edge(EdgeView {
            triple_id: TripleId::synthetic(tid),
            source,
            target,
            relation: relation.to_string(),
        });
    }

    /// Record a focus change for back-navigation, pushing the current focus when
    /// it differs from the node we're moving to.
    fn record_history(&mut self, next: &NodeId) {
        if let Some(cur) = self.focus.clone()
            && &cur != next
        {
            self.history.push(cur);
            if self.history.len() > MAX_HISTORY {
                self.history.remove(0);
            }
        }
    }

    /// Go back to the previously focused node still present in the working set,
    /// re-centring on it. Returns the node, or `None` when history is empty.
    pub fn back(&mut self) -> Option<NodeId> {
        while let Some(prev) = self.history.pop() {
            if self.ws.contains_node(&prev) {
                self.ws.select(prev.clone());
                self.focus = Some(prev.clone());
                self.reset_pan();
                self.refocus();
                self.status = format!("Back to '{}'", prev.0);
                return Some(prev);
            }
        }
        self.status = "No earlier node to go back to".into();
        None
    }

    /// Whether there is any back-history to return to.
    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    /// The relation palette (config overrides + deterministic auto-coloring).
    pub fn palette(&self) -> &RelationPalette {
        &self.palette
    }

    /// Degree-bucketed color for a node, used to make hubs stand out. Falls back
    /// to a neutral color when the node has no stored degree.
    pub fn node_color(&self, repo: &GraphRepository, id: &NodeId) -> ratatui::style::Color {
        match queries::get_degree(repo, &id.0).map(|d| d.unique_neighbor_count) {
            Some(n) => crate::tui::color::degree_color(n),
            None => ratatui::style::Color::DarkGray,
        }
    }

    /// Resolve free-text input to a node, add it to the working set and select
    /// it. Returns the resolved node id, or `None` for empty input.
    pub fn seed(&mut self, repo: &GraphRepository, input: &str) -> Option<NodeId> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let resolved = queries::resolve_node_id(trimmed);
        // A node is in the dataset iff it has a degree record (built for every
        // node at import). Warn instead of silently seeding a dangling node that
        // will expand to nothing — usually a sign the wrong --config is open.
        let in_dataset = queries::get_degree(repo, &resolved).is_some();
        let label = queries::get_node_label(repo, &resolved).unwrap_or_else(|| resolved.clone());
        let node = NodeId(resolved);
        self.ws.add_node(node.clone(), label);
        self.ws.select(node.clone());
        self.positions
            .entry(node.clone())
            .or_insert(layout::Vec2::new(0.0, 0.0));
        self.record_history(&node);
        self.focus = Some(node.clone());
        self.refocus();
        self.status = if in_dataset {
            format!("Seeded '{}' — e/i/b to expand", node.0)
        } else {
            format!(
                "'{}' not found in this dataset (check --config?) — nothing to expand",
                node.0
            )
        };
        Some(node)
    }

    /// Expand the selected node's neighbours in `dir`. Neighbours are grouped by
    /// relation: small groups are added as individual nodes; any relation with
    /// more than [`aggregate::SUPER_THRESHOLD`] neighbours collapses into a
    /// single expandable super-node, so a high-degree hub never enumerates all of
    /// its neighbours. Returns `true` if any group was collapsed.
    pub fn expand_selected(&mut self, repo: &GraphRepository, dir: Dir) -> bool {
        let Some(center) = self.ws.selected().cloned() else {
            self.status = "Nothing selected to expand".to_string();
            return false;
        };
        // Super-nodes expand differently — materialise members, not neighbours.
        if self.is_super(&center) {
            self.expand_super(repo, &center);
            return false;
        }

        // Per-relation counts come from a cheap prefix scan; no member fetch for
        // collapsed groups, so a 10k-degree hub stays cheap.
        let counts = queries::relation_breakdown(repo, &center.0).unwrap_or_default();
        let (collapse, individual) = aggregate::plan_groups(
            &counts,
            dir,
            aggregate::SUPER_THRESHOLD,
            aggregate::INDIVIDUAL_BUDGET,
        );
        let collapsed = !collapse.is_empty();

        for g in individual {
            let members =
                queries::neighbors_by_relation_dir(repo, &center.0, &g.relation, g.outgoing)
                    .unwrap_or_default();
            self.absorb_members(repo, &center, &g.relation, g.outgoing, members);
        }
        for g in collapse {
            self.add_super(repo, &center, &g.relation, g.outgoing, g.count);
        }

        self.status = if self.ws.is_full() {
            format!(
                "Working set full ({} nodes) — dismiss nodes with x to load more",
                self.ws.node_count()
            )
        } else if collapsed {
            format!(
                "Expanded '{}' (large groups collapsed — select ▣ then e)",
                center.0
            )
        } else {
            format!("Expanded '{}'", center.0)
        };
        // Expanding a node re-centres the view on it (radial layout + LOD).
        self.record_history(&center);
        self.focus = Some(center);
        self.refocus();
        collapsed
    }

    /// Whether a working-set node is a synthetic super-node.
    pub fn is_super(&self, id: &NodeId) -> bool {
        aggregate::is_super_id(id)
    }

    /// Materialise the next page of a super-node's members into real nodes,
    /// shrinking (or removing) the super-node.
    pub fn expand_super(&mut self, repo: &GraphRepository, super_id: &NodeId) {
        let Some(meta) = self.supers.get(super_id).cloned() else {
            return;
        };
        let members =
            queries::neighbors_by_relation_dir(repo, &meta.parent.0, &meta.relation, meta.outgoing)
                .unwrap_or_default();
        let total = members.len();

        let mut added = 0usize;
        for m in members {
            if added >= self.expand_limit {
                break;
            }
            let nid = NodeId(m);
            if nid == meta.parent || self.ws.contains_node(&nid) {
                continue;
            }
            self.add_member(repo, &meta.parent, &meta.relation, meta.outgoing, nid);
            added += 1;
        }

        // Remaining = all members minus those now loaded as real nodes.
        let loaded = self.count_loaded_group(&meta.parent, &meta.relation, meta.outgoing);
        let remaining = total.saturating_sub(loaded);
        if remaining == 0 {
            self.ws.remove_node(super_id);
            self.supers.remove(super_id);
            let short = meta.relation.rsplit('/').next().unwrap_or(&meta.relation);
            self.status = format!("Expanded group '{short}' ({total} members)");
        } else {
            if let Some(m) = self.supers.get_mut(super_id) {
                m.remaining = remaining;
            }
            let label = aggregate::super_label(&meta.relation, remaining, &meta.sample);
            self.ws.set_label(super_id, label.clone());
            self.status = format!("Materialised {added} — {label} left");
        }
        self.record_history(&meta.parent);
        self.focus = Some(meta.parent);
        self.refocus();
    }

    /// Add a single aggregated member node + its synthetic edge to/from `center`.
    fn add_member(
        &mut self,
        repo: &GraphRepository,
        center: &NodeId,
        relation: &str,
        outgoing: bool,
        member: NodeId,
    ) {
        let label = queries::get_node_label(repo, &member.0).unwrap_or_else(|| member.0.clone());
        self.ws.add_node(member.clone(), label);
        self.place_near(center, &member);
        let (source, target) = if outgoing {
            (center.clone(), member.clone())
        } else {
            (member.clone(), center.clone())
        };
        let tid = aggregate::member_edge_tid(&source.0, relation, &target.0);
        self.ws.add_edge(EdgeView {
            triple_id: TripleId::synthetic(tid),
            source,
            target,
            relation: relation.to_string(),
        });
    }

    /// Add a batch of individual members for one (relation, direction) group.
    fn absorb_members(
        &mut self,
        repo: &GraphRepository,
        center: &NodeId,
        relation: &str,
        outgoing: bool,
        members: Vec<String>,
    ) {
        for m in members {
            let nid = NodeId(m);
            if nid == *center {
                continue;
            }
            self.add_member(repo, center, relation, outgoing, nid);
        }
    }

    /// Add (or refresh) a super-node for a collapsed relation group. A few member
    /// names are sampled (cheap, capped scan) so the label says what's inside.
    fn add_super(
        &mut self,
        repo: &GraphRepository,
        center: &NodeId,
        relation: &str,
        outgoing: bool,
        count: usize,
    ) {
        // Subtract members already loaded individually so the count is honest.
        let loaded = self.count_loaded_group(center, relation, outgoing);
        let remaining = count.saturating_sub(loaded);
        if remaining == 0 {
            return;
        }
        let sample: Vec<String> =
            queries::sample_neighbors_by_relation_dir(repo, &center.0, relation, outgoing, 3)
                .unwrap_or_default()
                .iter()
                .map(|id| queries::get_node_label(repo, id).unwrap_or_else(|| id.clone()))
                .collect();
        let sid = aggregate::super_id(&center.0, relation, outgoing);
        let label = aggregate::super_label(relation, remaining, &sample);
        if self.ws.contains_node(&sid) {
            self.ws.set_label(&sid, label);
        } else {
            self.ws.add_node(sid.clone(), label);
            self.place_near(center, &sid);
            let (source, target) = if outgoing {
                (center.clone(), sid.clone())
            } else {
                (sid.clone(), center.clone())
            };
            let tid = aggregate::super_edge_tid(&sid);
            self.ws.add_edge(EdgeView {
                triple_id: TripleId::synthetic(tid),
                source,
                target,
                relation: relation.to_string(),
            });
        }
        self.supers.insert(
            sid,
            aggregate::SuperMeta {
                parent: center.clone(),
                relation: relation.to_string(),
                outgoing,
                remaining,
                sample,
            },
        );
    }

    /// Count distinct real (non-super) members of `center` already loaded for one
    /// (relation, direction) group.
    fn count_loaded_group(&self, center: &NodeId, relation: &str, outgoing: bool) -> usize {
        let mut set = std::collections::HashSet::new();
        for e in self.ws.edges() {
            if e.relation != relation {
                continue;
            }
            let (c, other) = if outgoing {
                (&e.source, &e.target)
            } else {
                (&e.target, &e.source)
            };
            if c == center && !aggregate::is_super_id(other) {
                set.insert(other.0.clone());
            }
        }
        set.len()
    }

    /// Seed a new node's layout position near `center` so it doesn't start at the
    /// origin on top of the focus.
    fn place_near(&mut self, center: &NodeId, node: &NodeId) {
        if self.positions.contains_key(node) {
            return;
        }
        let base = self
            .positions
            .get(center)
            .copied()
            .unwrap_or(layout::Vec2::new(0.0, 0.0));
        let off = seed_offset(self.positions.len());
        self.positions.insert(
            node.clone(),
            layout::Vec2::new(base.x + off.x, base.y + off.y),
        );
    }

    /// Advance the force-directed layout by one iteration, then cool down.
    pub fn layout_tick(&mut self) {
        if self.ws.node_count() == 0 {
            return;
        }
        let ids: Vec<NodeId> = self.ws.nodes().iter().map(|node| node.id.clone()).collect();
        let idx: HashMap<NodeId, usize> = ids
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        // Pin the focus at the centre so the neighbourhood arranges organically
        // around it (egocentric), and respect any user-pinned nodes.
        let focus_idx = self.focus.as_ref().and_then(|f| idx.get(f).copied());
        let pinned: Vec<bool> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| self.ws.is_pinned(id) || Some(i) == focus_idx)
            .collect();
        let edges: Vec<(usize, usize)> = self
            .ws
            .edges()
            .iter()
            .filter_map(|e| Some((*idx.get(&e.source)?, *idx.get(&e.target)?)))
            .collect();
        let mut pos: Vec<layout::Vec2> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                self.positions
                    .get(id)
                    .copied()
                    .unwrap_or_else(|| seed_offset(i))
            })
            .collect();

        layout::step(&mut pos, &edges, &pinned, self.temp, &self.params);

        for (id, p) in ids.iter().zip(pos) {
            self.positions.insert(id.clone(), p);
        }
        self.temp *= LAYOUT_COOLING;
    }

    /// Reset the layout temperature so the graph re-settles after a change.
    pub fn reheat(&mut self) {
        self.temp = LAYOUT_RESTART_TEMP;
    }

    /// Whether the layout is still moving. Once settled it stops updating so the
    /// graph holds still instead of jittering at rest.
    pub fn is_settling(&self) -> bool {
        self.ws.node_count() > 0 && self.temp > SETTLE_EPSILON
    }

    /// Position of a node in the layout's coordinate space, if known.
    pub fn position(&self, id: &NodeId) -> Option<layout::Vec2> {
        self.positions.get(id).copied()
    }

    /// All known node positions.
    pub fn positions(&self) -> &HashMap<NodeId, layout::Vec2> {
        &self.positions
    }

    /// The semantic focus node (radial centre), if any.
    pub fn focus(&self) -> Option<&NodeId> {
        self.focus.as_ref()
    }

    /// Set the focus to `id` and rebuild distances + radial layout around it.
    pub fn set_focus(&mut self, id: NodeId) {
        self.focus = Some(id);
        self.refocus();
    }

    /// Rebuild the hop-distance map and the radial layout around the current
    /// focus. Cheap (≤ cap nodes); call on focus or topology changes, not per
    /// frame. Builds the undirected adjacency once and reuses it for both.
    pub fn refocus(&mut self) {
        self.distances.clear();

        let ids: Vec<NodeId> = self.ws.nodes().iter().map(|n| n.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let idx: HashMap<&NodeId, usize> = ids.iter().enumerate().map(|(i, id)| (id, i)).collect();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
        for e in self.ws.edges() {
            if let (Some(&a), Some(&b)) = (idx.get(&e.source), idx.get(&e.target)) {
                adj[a].push(b);
                adj[b].push(a);
            }
        }

        let Some(focus_idx) = self.focus.as_ref().and_then(|f| idx.get(f).copied()) else {
            return;
        };

        let dist = lod::bfs_distances(ids.len(), focus_idx, &adj);
        // Radial placement is only the *initial spread*: it seeds the force
        // layout from a clump-free starting point (nodes already separated by
        // hop-distance), then relaxation below shapes it into an organic graph.
        let pos = radial::layout(ids.len(), &dist, &adj, radial::RING_GAP);

        for (i, id) in ids.iter().enumerate() {
            if let Some(d) = dist[i] {
                self.distances.insert(id.clone(), d);
            }
            self.positions.insert(id.clone(), pos[i]);
        }
        self.reheat();
    }

    /// Remove a node from the working set, keeping the focus valid: if the focus
    /// itself was dismissed, fall back to the current cursor (or none), then
    /// rebuild distances + radial layout.
    pub fn dismiss(&mut self, id: &NodeId) {
        self.ws.remove_node(id);
        self.supers.remove(id);
        if self.focus.as_ref() == Some(id) {
            self.focus = self.ws.selected().cloned();
        }
        self.refocus();
        self.status = format!("Dismissed '{}'", id.0);
    }

    /// Hop-distance of a node from the focus, if reachable.
    pub fn distance(&self, id: &NodeId) -> Option<u32> {
        self.distances.get(id).copied()
    }

    /// Active detail radius: `None` (overview) when there is no focus, otherwise
    /// derived from the current zoom factor.
    pub fn effective_radius(&self) -> Option<u32> {
        if self.focus.is_none() {
            None
        } else {
            lod::detail_radius(self.zoom)
        }
    }

    /// LOD classification for one node under the active radius.
    pub fn lod_for(&self, id: &NodeId) -> lod::NodeLod {
        lod::classify(self.distance(id), self.effective_radius())
    }

    /// Count of unreachable nodes (not connected to the focus in the working
    /// set), shown as a "+K elsewhere" note in focused tiers.
    pub fn unreachable_count(&self) -> usize {
        if self.focus.is_none() {
            return 0;
        }
        self.ws.node_count().saturating_sub(self.distances.len())
    }

    /// For each boundary node (at distance == radius), the number of distinct
    /// working-set neighbours hidden just beyond it. Empty in overview.
    pub fn lod_badges(&self) -> HashMap<NodeId, u32> {
        let mut badges: HashMap<NodeId, u32> = HashMap::new();
        let Some(r) = self.effective_radius() else {
            return badges;
        };
        let mut hidden: HashMap<NodeId, HashSet<NodeId>> = HashMap::new();
        for e in self.ws.edges() {
            let ds = self.distance(&e.source);
            let dt = self.distance(&e.target);
            // Undirected: a boundary endpoint (d == r) whose partner is hidden
            // (d > r or unreachable) accrues that partner as a hidden neighbour.
            for (node, here, there, partner) in [
                (&e.source, ds, dt, &e.target),
                (&e.target, dt, ds, &e.source),
            ] {
                if here == Some(r) {
                    let partner_hidden = there.is_none_or(|d| d > r);
                    if partner_hidden {
                        hidden
                            .entry(node.clone())
                            .or_default()
                            .insert(partner.clone());
                    }
                }
            }
        }
        for (id, set) in hidden {
            badges.insert(id, set.len() as u32);
        }
        badges
    }

    /// Current zoom factor (1.0 fits the whole graph).
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn zoom_in(&mut self) {
        self.zoom = (self.zoom * ZOOM_STEP).min(MAX_ZOOM);
    }

    pub fn zoom_out(&mut self) {
        self.zoom = (self.zoom / ZOOM_STEP).max(MIN_ZOOM);
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan.x += dx;
        self.pan.y += dy;
    }

    /// Re-centre the view by clearing the pan offset, so the zoom anchor (the
    /// selected node) sits in the middle again. Called on selection changes so
    /// moving to a node frames it.
    pub fn reset_pan(&mut self) {
        self.pan = layout::Vec2::new(0.0, 0.0);
    }

    /// Reset zoom and pan so the whole graph is framed again.
    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = layout::Vec2::new(0.0, 0.0);
    }

    pub fn view_bounds(&self, content: [f64; 4]) -> ([f64; 2], [f64; 2]) {
        self.view_bounds_anchored(content, None)
    }

    /// View window for the canvas. When zoomed in, the window centres on
    /// `anchor` (the selected node's position) instead of the content centroid,
    /// so zooming drills into the selection rather than the middle of the graph.
    /// At zoom 1.0 the whole graph is framed regardless of the anchor.
    pub fn view_bounds_anchored(
        &self,
        content: [f64; 4],
        anchor: Option<(f64, f64)>,
    ) -> ([f64; 2], [f64; 2]) {
        let [min_x, max_x, min_y, max_y] = content;
        let centroid = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
        let hx = (max_x - min_x) / 2.0;
        let hy = (max_y - min_y) / 2.0;
        let z = self.zoom as f64;
        // Only follow the selection once zoomed past the fit-all level.
        let (fx, fy) = if z > 1.0 {
            anchor.unwrap_or(centroid)
        } else {
            centroid
        };
        let vcx = fx + self.pan.x as f64;
        let vcy = fy + self.pan.y as f64;
        ([vcx - hx / z, vcx + hx / z], [vcy - hy / z, vcy + hy / z])
    }
}

fn seed_offset(k: usize) -> layout::Vec2 {
    let a = k as f32 * 2.399_963_2;
    let r = 2.0 * (k as f32 + 1.0).sqrt();
    layout::Vec2::new(a.cos() * r, a.sin() * r)
}

impl Default for Explorer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{CF_DEGREES, connect_to_db};
    use crate::models::NodeDegree;

    fn edge(tid: u64, src: &str, tgt: &str) -> EdgeView {
        EdgeView {
            triple_id: TripleId(tid),
            source: NodeId(src.into()),
            target: NodeId(tgt.into()),
            relation: "/r/RelatedTo".into(),
        }
    }

    /// Temp DB where "hub" has `n` outgoing neighbours via one relation, stored
    /// in the successors CF (enough for relation_breakdown to count them).
    fn hub_fixture(tag: &str, n: usize) -> GraphRepository {
        use crate::db::CF_SUCCESSORS;
        use crate::models::{Edge, KEY_SEPARATOR};
        let path = std::env::temp_dir().join(format!("gt-hub-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        let cf = db.cf_handle(CF_SUCCESSORS).unwrap();
        for i in 0..n {
            let tid = i as u64 + 1;
            let mut key = b"hub".to_vec();
            key.push(KEY_SEPARATOR);
            key.extend_from_slice(&bincode::serialize(&TripleId(tid)).unwrap());
            let e = Edge {
                triple_id: TripleId(tid),
                target: NodeId(format!("t{i}")),
                relation: "/r/knows".into(),
            };
            db.put_cf(cf, key, bincode::serialize(&e).unwrap()).unwrap();
        }
        GraphRepository::new(db)
    }

    #[test]
    fn large_fan_out_collapses_to_one_super_node() {
        let repo = hub_fixture("collapse", 20); // 20 > SUPER_THRESHOLD (15)
        let mut ex = Explorer::new();
        ex.ws.add_node(NodeId("hub".into()), "hub");
        ex.ws.select(NodeId("hub".into()));

        ex.expand_selected(&repo, Dir::Out);

        // hub + exactly one super-node, not 20 real nodes.
        assert_eq!(ex.ws.node_count(), 2, "expected hub + 1 super");
        let super_id = aggregate::super_id("hub", "/r/knows", true);
        assert!(ex.ws.contains_node(&super_id));
        assert!(ex.is_super(&super_id));
        assert_eq!(ex.supers.get(&super_id).map(|m| m.remaining), Some(20));
    }

    #[test]
    fn small_fan_out_stays_individual() {
        // Build a fixture with both successors and relation_index so the small
        // group can be materialised.
        use crate::db::{CF_RELATION_INDEX, CF_SUCCESSORS};
        use crate::models::{DIRECTION_OUTGOING, Edge, KEY_SEPARATOR};
        let path = std::env::temp_dir().join(format!("gt-small-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        let succ = db.cf_handle(CF_SUCCESSORS).unwrap();
        let ri = db.cf_handle(CF_RELATION_INDEX).unwrap();
        for i in 0..3 {
            let tid = i as u64 + 1;
            let mut k = b"hub".to_vec();
            k.push(KEY_SEPARATOR);
            k.extend_from_slice(&bincode::serialize(&TripleId(tid)).unwrap());
            let e = Edge {
                triple_id: TripleId(tid),
                target: NodeId(format!("t{i}")),
                relation: "/r/knows".into(),
            };
            db.put_cf(succ, k, bincode::serialize(&e).unwrap()).unwrap();
            // relation_index: hub \0 rel \0 t{i} = OUTGOING
            let mut rk = b"hub".to_vec();
            rk.push(KEY_SEPARATOR);
            rk.extend_from_slice(b"/r/knows");
            rk.push(KEY_SEPARATOR);
            rk.extend_from_slice(format!("t{i}").as_bytes());
            db.put_cf(ri, rk, bincode::serialize(&DIRECTION_OUTGOING).unwrap())
                .unwrap();
        }
        let repo = GraphRepository::new(db);
        let mut ex = Explorer::new();
        ex.ws.add_node(NodeId("hub".into()), "hub");
        ex.ws.select(NodeId("hub".into()));

        ex.expand_selected(&repo, Dir::Out);

        // hub + 3 real nodes, no super-node.
        assert_eq!(ex.ws.node_count(), 4);
        assert!(ex.supers.is_empty());
    }

    /// Temp DB whose `degrees` CF knows only node "present".
    fn seed_fixture(tag: &str) -> GraphRepository {
        let path = std::env::temp_dir().join(format!("gt-seed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        let cf = db.cf_handle(CF_DEGREES).unwrap();
        let deg = NodeDegree {
            successor_count: 1,
            predecessor_count: 0,
            unique_neighbor_count: 1,
        };
        db.put_cf(cf, b"present", bincode::serialize(&deg).unwrap())
            .unwrap();
        GraphRepository::new(db)
    }

    #[test]
    fn seed_known_node_reports_ready_to_expand() {
        let repo = seed_fixture("known");
        let mut ex = Explorer::new();
        ex.seed(&repo, "present").expect("seed adds node");
        assert!(ex.status.contains("Seeded"));
        assert!(!ex.status.contains("not found"));
    }

    #[test]
    fn seed_missing_node_warns_not_found() {
        let repo = seed_fixture("missing");
        let mut ex = Explorer::new();
        ex.seed(&repo, "absent").expect("seed still adds the node");
        assert!(ex.status.contains("not found"), "status was: {}", ex.status);
    }

    #[test]
    fn add_node_stores_id_and_label() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "Alpha");

        assert_eq!(ws.node_count(), 1);
        assert_eq!(ws.label(&NodeId("a".into())), Some("Alpha"));
        assert!(ws.contains_node(&NodeId("a".into())));
    }

    #[test]
    fn re_adding_node_id_dedups_and_keeps_first_label() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "Alpha");
        ws.add_node(NodeId("a".into()), "Different");

        assert_eq!(ws.node_count(), 1);
        assert_eq!(ws.label(&NodeId("a".into())), Some("Alpha"));
    }

    #[test]
    fn add_edge_dedups_by_triple_id() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");

        ws.add_edge(edge(1, "a", "b"));
        ws.add_edge(edge(1, "a", "b"));

        assert_eq!(ws.edge_count(), 1);
    }

    #[test]
    fn remove_node_drops_node_and_incident_edges() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");
        ws.add_node(NodeId("c".into()), "C");
        ws.add_edge(edge(1, "a", "b"));
        ws.add_edge(edge(2, "b", "c"));

        ws.remove_node(&NodeId("b".into()));

        assert_eq!(ws.node_count(), 2);
        assert!(!ws.contains_node(&NodeId("b".into())));
        assert!(ws.contains_node(&NodeId("a".into())));
        assert!(ws.contains_node(&NodeId("c".into())));
        assert_eq!(ws.edge_count(), 0);
    }

    #[test]
    fn select_sets_the_selected_node() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");

        ws.select(NodeId("b".into()));
        assert_eq!(ws.selected(), Some(&NodeId("b".into())));
    }

    #[test]
    fn select_next_cycles_in_insertion_order() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");
        ws.add_node(NodeId("c".into()), "C");

        ws.select_next(); // nothing selected -> first
        assert_eq!(ws.selected(), Some(&NodeId("a".into())));
        ws.select_next();
        assert_eq!(ws.selected(), Some(&NodeId("b".into())));
        ws.select_next();
        assert_eq!(ws.selected(), Some(&NodeId("c".into())));
        ws.select_next(); // wraps
        assert_eq!(ws.selected(), Some(&NodeId("a".into())));
    }

    #[test]
    fn select_prev_cycles_in_insertion_order() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");
        ws.add_node(NodeId("c".into()), "C");

        ws.select_prev(); // nothing selected -> last
        assert_eq!(ws.selected(), Some(&NodeId("c".into())));
        ws.select_prev();
        assert_eq!(ws.selected(), Some(&NodeId("b".into())));
        ws.select_prev();
        assert_eq!(ws.selected(), Some(&NodeId("a".into())));
        ws.select_prev(); // wraps
        assert_eq!(ws.selected(), Some(&NodeId("c".into())));
    }

    #[test]
    fn removing_selected_node_clears_selection() {
        let mut ws = WorkingSet::new();
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");
        ws.select(NodeId("a".into()));

        ws.remove_node(&NodeId("a".into()));
        assert_eq!(ws.selected(), None);
    }

    #[test]
    fn pin_and_unpin_toggle_pinned_state() {
        let mut ws = WorkingSet::with_cap(10);
        ws.add_node(NodeId("a".into()), "A");

        assert!(!ws.is_pinned(&NodeId("a".into())));
        ws.pin(NodeId("a".into()));
        assert!(ws.is_pinned(&NodeId("a".into())));
        ws.unpin(&NodeId("a".into()));
        assert!(!ws.is_pinned(&NodeId("a".into())));
    }

    #[test]
    fn adding_beyond_cap_is_refused_keeping_existing_nodes() {
        let mut ws = WorkingSet::with_cap(2);
        ws.add_node(NodeId("a".into()), "A");
        ws.add_node(NodeId("b".into()), "B");
        ws.add_node(NodeId("c".into()), "C"); // full -> refused, nothing evicted

        assert!(ws.is_full());
        assert_eq!(ws.node_count(), 2);
        assert!(ws.contains_node(&NodeId("a".into())));
        assert!(ws.contains_node(&NodeId("b".into())));
        assert!(!ws.contains_node(&NodeId("c".into())));
    }

    #[test]
    fn layout_tick_keeps_positions_finite_and_distinct() {
        let mut ex = Explorer::new();
        ex.ws.add_node(NodeId("a".into()), "A");
        ex.ws.add_node(NodeId("b".into()), "B");
        for _ in 0..30 {
            ex.layout_tick();
        }
        let pa = ex.position(&NodeId("a".into())).expect("a positioned");
        let pb = ex.position(&NodeId("b".into())).expect("b positioned");
        assert!(pa.x.is_finite() && pa.y.is_finite());
        assert!(pb.x.is_finite() && pb.y.is_finite());
        let dist = ((pa.x - pb.x).powi(2) + (pa.y - pb.y).powi(2)).sqrt();
        assert!(dist > 0.5, "repulsion should separate nodes, dist={dist}");
    }

    #[test]
    fn layout_settles_and_stops_after_enough_ticks() {
        let mut ex = Explorer::new();
        ex.ws.add_node(NodeId("a".into()), "A");
        ex.reheat();
        assert!(ex.is_settling());
        for _ in 0..200 {
            ex.layout_tick();
        }
        assert!(
            !ex.is_settling(),
            "layout should cool below the settle epsilon"
        );
    }

    #[test]
    fn default_view_bounds_equal_content() {
        let ex = Explorer::new();
        let (xb, yb) = ex.view_bounds([0.0, 100.0, 0.0, 50.0]);
        assert_eq!(xb, [0.0, 100.0]);
        assert_eq!(yb, [0.0, 50.0]);
    }

    #[test]
    fn zoom_in_shrinks_view_around_centre() {
        let mut ex = Explorer::new();
        ex.zoom_in();
        let (xb, _) = ex.view_bounds([0.0, 100.0, 0.0, 50.0]);
        assert!(xb[0] > 0.0 && xb[1] < 100.0, "view should be a sub-window");
        assert!(
            ((xb[0] + xb[1]) / 2.0 - 50.0).abs() < 1e-6,
            "centre preserved"
        );
    }

    #[test]
    fn palette_neighbors_adds_and_highlights() {
        // hub has 20 successors via /r/knows; an unfiltered neighbours query adds
        // them all and highlights the new nodes.
        let repo = hub_fixture("pal-nbr", 20);
        let mut ex = Explorer::new();
        ex.ws.add_node(NodeId("hub".into()), "hub");
        let added = ex.run_neighbors(&repo, NodeId("hub".into()), &[], 1);
        assert_eq!(added, 20);
        assert_eq!(ex.highlight_count(), 20);
        assert!(ex.is_highlighted(&NodeId("t0".into())));
        assert_eq!(ex.focus(), Some(&NodeId("hub".into())));
    }

    #[test]
    fn palette_path_adds_nodes_and_connecting_edges() {
        // hub -> t0 exists in the fixture; a 2-node path adds both + the edge.
        let repo = hub_fixture("pal-path", 5);
        let mut ex = Explorer::new();
        let n = ex.run_path(&repo, &["hub".to_string(), "t0".to_string()]);
        assert_eq!(n, 2);
        assert_eq!(ex.ws.node_count(), 2);
        assert_eq!(ex.ws.edge_count(), 1);
        assert!(ex.is_highlighted(&NodeId("hub".into())));
        assert!(ex.is_highlighted(&NodeId("t0".into())));
    }

    #[test]
    fn back_navigation_returns_to_prior_focus() {
        let mut ex = Explorer::new();
        for id in ["a", "b"] {
            ex.ws.add_node(NodeId(id.into()), id);
        }
        ex.set_focus(NodeId("a".into()));
        // Move focus a -> b, recording the change.
        ex.record_history(&NodeId("b".into()));
        ex.focus = Some(NodeId("b".into()));
        assert!(ex.can_go_back());

        assert_eq!(ex.back(), Some(NodeId("a".into())));
        assert_eq!(ex.focus(), Some(&NodeId("a".into())));
        assert!(!ex.can_go_back(), "history exhausted");
        assert_eq!(ex.back(), None);
    }

    #[test]
    fn recompute_distances_bfs_over_working_set() {
        // chain a - b - c - d, focus a
        let mut ex = Explorer::new();
        for id in ["a", "b", "c", "d"] {
            ex.ws.add_node(NodeId(id.into()), id);
        }
        ex.ws.add_edge(edge(1, "a", "b"));
        ex.ws.add_edge(edge(2, "b", "c"));
        ex.ws.add_edge(edge(3, "c", "d"));
        ex.set_focus(NodeId("a".into()));

        assert_eq!(ex.distance(&NodeId("a".into())), Some(0));
        assert_eq!(ex.distance(&NodeId("b".into())), Some(1));
        assert_eq!(ex.distance(&NodeId("c".into())), Some(2));
        assert_eq!(ex.distance(&NodeId("d".into())), Some(3));
    }

    #[test]
    fn lod_badges_count_hidden_neighbours_at_boundary() {
        // chain a - b - c - d, focus a, radius 1 (focus+ring): b is the boundary
        // and hides c, so it carries a "+1" badge.
        let mut ex = Explorer::new();
        for id in ["a", "b", "c", "d"] {
            ex.ws.add_node(NodeId(id.into()), id);
        }
        ex.ws.add_edge(edge(1, "a", "b"));
        ex.ws.add_edge(edge(2, "b", "c"));
        ex.ws.add_edge(edge(3, "c", "d"));
        ex.set_focus(NodeId("a".into()));
        for _ in 0..7 {
            ex.zoom_in(); // push zoom past 3.5 → radius Some(1)
        }
        assert_eq!(ex.effective_radius(), Some(1));

        let badges = ex.lod_badges();
        assert_eq!(badges.get(&NodeId("b".into())), Some(&1));
        assert!(!badges.contains_key(&NodeId("a".into())));
        // c and d are hidden, never boundary, so no badge.
        assert!(!badges.contains_key(&NodeId("c".into())));
    }

    #[test]
    fn no_selection_forces_overview_radius() {
        let mut ex = Explorer::new();
        ex.ws.add_node(NodeId("a".into()), "a");
        for _ in 0..7 {
            ex.zoom_in();
        }
        // Even fully zoomed, with nothing selected we stay in overview.
        assert_eq!(ex.effective_radius(), None);
    }

    #[test]
    fn zoomed_view_centres_on_anchor_not_centroid() {
        let mut ex = Explorer::new();
        ex.zoom_in(); // zoom > 1.0 so the anchor is followed
        // Anchor off-centre from the content centroid (50, 25).
        let (xb, yb) = ex.view_bounds_anchored([0.0, 100.0, 0.0, 50.0], Some((80.0, 10.0)));
        assert!(
            ((xb[0] + xb[1]) / 2.0 - 80.0).abs() < 1e-6,
            "x centre on anchor"
        );
        assert!(
            ((yb[0] + yb[1]) / 2.0 - 10.0).abs() < 1e-6,
            "y centre on anchor"
        );
    }

    #[test]
    fn anchor_ignored_at_fit_all_zoom() {
        let ex = Explorer::new(); // zoom == 1.0
        let (xb, _) = ex.view_bounds_anchored([0.0, 100.0, 0.0, 50.0], Some((80.0, 10.0)));
        // At fit-all zoom the whole graph is framed regardless of the anchor.
        assert_eq!(xb, [0.0, 100.0]);
    }

    #[test]
    fn pan_shifts_view_centre() {
        let mut ex = Explorer::new();
        ex.pan_by(10.0, 0.0);
        let (xb, _) = ex.view_bounds([0.0, 100.0, 0.0, 50.0]);
        assert!(((xb[0] + xb[1]) / 2.0 - 60.0).abs() < 1e-6);
    }

    #[test]
    #[ignore = "requires the real ./data/rocksdb; run with: cargo test smoke -- --ignored --nocapture"]
    fn smoke_seed_and_expand_against_real_db() {
        use crate::db::{ROCKS_DB_PATH, connect_read_optimized};
        let db = connect_read_optimized(ROCKS_DB_PATH).unwrap();
        let repo = GraphRepository::new(db);
        let mut ex = Explorer::new();

        let seeded = ex.seed(&repo, "/c/en/dog").expect("seed should add a node");
        let before = ex.ws.node_count();
        let truncated = ex.expand_selected(&repo, Dir::Both);

        eprintln!(
            "seeded='{}' truncated={} nodes={} edges={}",
            seeded.0,
            truncated,
            ex.ws.node_count(),
            ex.ws.edge_count()
        );
        assert!(ex.ws.node_count() >= before);
    }
}
