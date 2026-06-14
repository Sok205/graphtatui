//! Snapshot state for the node inspector overlay: merges a node's global
//! per-relation breakdown (from RocksDB) with the locally-loaded working-set
//! counts, so the overlay can show `loaded/total` without touching the DB per
//! frame. Pure and unit-testable; the explorer/app layer builds the snapshot.

use crate::models::NodeDegree;
use crate::queries::RelationCounts;

/// Which numbers the inspector shows. Cycled with `m`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CountMode {
    /// `loaded/total` for every count.
    #[default]
    Both,
    /// Totals across the whole dataset only.
    Global,
    /// Only what is currently loaded in the working set.
    Local,
}

impl CountMode {
    /// The next mode in the Both → Global → Local → Both cycle.
    pub fn next(self) -> Self {
        match self {
            CountMode::Both => CountMode::Global,
            CountMode::Global => CountMode::Local,
            CountMode::Local => CountMode::Both,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CountMode::Both => "both",
            CountMode::Global => "global",
            CountMode::Local => "local",
        }
    }

    /// Render a `(loaded, total)` pair for this mode. `total` is `None` when the
    /// global figure is unknown (no degree record), shown as `?`.
    pub fn fmt_pair(self, loaded: u64, total: Option<u64>) -> String {
        let total_str = || total.map(|t| t.to_string()).unwrap_or_else(|| "?".into());
        match self {
            CountMode::Both => format!("{loaded}/{}", total_str()),
            CountMode::Global => total_str(),
            CountMode::Local => loaded.to_string(),
        }
    }
}

/// Which page of the inspector is showing. Toggled with `Tab`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorView {
    /// Per-relation breakdown (counts).
    #[default]
    Relations,
    /// Selectable list of connected nodes, to hop to one.
    Neighbors,
}

impl InspectorView {
    pub fn toggled(self) -> Self {
        match self {
            InspectorView::Relations => InspectorView::Neighbors,
            InspectorView::Neighbors => InspectorView::Relations,
        }
    }
}

/// One connected node, listed in the Neighbors view so it can be hopped to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeighborEntry {
    pub id: String,
    pub label: String,
    pub relation: String,
    /// True for a successor (focus → node), false for a predecessor.
    pub outgoing: bool,
    /// Whether this neighbour is already in the working set.
    pub loaded: bool,
}

/// One relation row: distinct out/in neighbour counts, loaded vs. total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationRow {
    pub relation: String,
    pub out_total: u64,
    pub in_total: u64,
    pub out_loaded: u64,
    pub in_loaded: u64,
}

impl RelationRow {
    /// Total distinct neighbours via this relation (both directions), used for
    /// sorting and the per-row count column.
    fn total(&self) -> u64 {
        self.out_total + self.in_total
    }

    fn loaded(&self) -> u64 {
        self.out_loaded + self.in_loaded
    }

    /// The count shown next to the relation, formatted for `mode`.
    pub fn count_str(&self, mode: CountMode) -> String {
        mode.fmt_pair(self.loaded(), Some(self.total()))
    }
}

/// Immutable snapshot rendered by the inspector overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectorData {
    pub id: String,
    pub label: String,
    /// Whether a degree record was found (false → totals render as `?`).
    pub degree_known: bool,
    pub deg_unique_total: u64,
    pub deg_unique_loaded: u64,
    pub deg_out_total: u64,
    pub deg_in_total: u64,
    pub deg_out_loaded: u64,
    pub deg_in_loaded: u64,
    /// Relation rows, sorted by total desc then relation name asc.
    pub rows: Vec<RelationRow>,
    /// Index of the first visible relation row (scroll offset).
    pub scroll: usize,
    /// Active page (relations vs. neighbours).
    pub view: InspectorView,
    /// Connected nodes, sorted by relation then label.
    pub neighbors: Vec<NeighborEntry>,
    /// Selected index in the neighbour list.
    pub nbr_sel: usize,
}

impl InspectorData {
    /// Merge the global breakdown + degree with the local working-set counts.
    ///
    /// `unique_loaded` is the count of distinct neighbour nodes currently in the
    /// working set (a neighbour reached both ways counts once), which is why it
    /// is passed in rather than summed from `local`.
    pub fn build(
        id: String,
        label: String,
        degree: Option<NodeDegree>,
        global: Vec<RelationCounts>,
        local: Vec<RelationCounts>,
        unique_loaded: u64,
        neighbors: Vec<NeighborEntry>,
    ) -> Self {
        use std::collections::BTreeMap;

        // Gather every relation seen globally or locally.
        let mut map: BTreeMap<String, RelationRow> = BTreeMap::new();
        for g in global {
            let row = map
                .entry(g.relation.clone())
                .or_insert_with(|| RelationRow {
                    relation: g.relation.clone(),
                    out_total: 0,
                    in_total: 0,
                    out_loaded: 0,
                    in_loaded: 0,
                });
            row.out_total = g.out;
            row.in_total = g.in_;
        }
        for l in local {
            let row = map
                .entry(l.relation.clone())
                .or_insert_with(|| RelationRow {
                    relation: l.relation.clone(),
                    out_total: 0,
                    in_total: 0,
                    out_loaded: 0,
                    in_loaded: 0,
                });
            row.out_loaded = l.out;
            row.in_loaded = l.in_;
        }

        let mut rows: Vec<RelationRow> = map.into_values().collect();
        // Sort by total desc, then name asc (BTreeMap already gives name order,
        // so a stable sort by total-desc yields the desired ordering).
        rows.sort_by(|a, b| {
            b.total()
                .cmp(&a.total())
                .then_with(|| a.relation.cmp(&b.relation))
        });

        let deg_out_loaded = rows.iter().map(|r| r.out_loaded).sum();
        let deg_in_loaded = rows.iter().map(|r| r.in_loaded).sum();

        let (degree_known, deg_unique_total, deg_out_total, deg_in_total) = match degree {
            Some(d) => (
                true,
                d.unique_neighbor_count as u64,
                d.successor_count as u64,
                d.predecessor_count as u64,
            ),
            None => (false, 0, 0, 0),
        };

        InspectorData {
            id,
            label,
            degree_known,
            deg_unique_total,
            deg_unique_loaded: unique_loaded,
            deg_out_total,
            deg_in_total,
            deg_out_loaded,
            deg_in_loaded,
            rows,
            scroll: 0,
            view: InspectorView::Relations,
            neighbors,
            nbr_sel: 0,
        }
    }

    /// Toggle between the relations and neighbours pages.
    pub fn toggle_view(&mut self) {
        self.view = self.view.toggled();
    }

    /// Move the neighbour selection (wraps); no-op with no neighbours.
    pub fn nbr_next(&mut self) {
        if !self.neighbors.is_empty() {
            self.nbr_sel = (self.nbr_sel + 1) % self.neighbors.len();
        }
    }

    pub fn nbr_prev(&mut self) {
        if !self.neighbors.is_empty() {
            self.nbr_sel = (self.nbr_sel + self.neighbors.len() - 1) % self.neighbors.len();
        }
    }

    /// Id of the currently selected neighbour, if any.
    pub fn selected_neighbor_id(&self) -> Option<&str> {
        self.neighbors.get(self.nbr_sel).map(|n| n.id.as_str())
    }

    /// A window of at most `max` neighbours as `(entry, is_selected)`, scrolled
    /// so the selection stays in view.
    pub fn neighbor_window(&self, max: usize) -> Vec<(&NeighborEntry, bool)> {
        if self.neighbors.is_empty() || max == 0 {
            return Vec::new();
        }
        let start = if self.nbr_sel < max {
            0
        } else {
            self.nbr_sel - max + 1
        };
        self.neighbors
            .iter()
            .enumerate()
            .skip(start)
            .take(max)
            .map(|(i, n)| (n, i == self.nbr_sel))
            .collect()
    }

    /// Total to display, or `None` when no degree record is known (renders `?`).
    fn total_or_unknown(&self, value: u64) -> Option<u64> {
        self.degree_known.then_some(value)
    }

    /// The degree line, e.g. `5/47   (2/12↑  3/35↓)`, formatted for `mode`.
    pub fn degree_str(&self, mode: CountMode) -> String {
        let unique = mode.fmt_pair(
            self.deg_unique_loaded,
            self.total_or_unknown(self.deg_unique_total),
        );
        let out = mode.fmt_pair(
            self.deg_out_loaded,
            self.total_or_unknown(self.deg_out_total),
        );
        let in_ = mode.fmt_pair(self.deg_in_loaded, self.total_or_unknown(self.deg_in_total));
        format!("{unique}   ({out}↑  {in_}↓)")
    }

    /// Scroll the relation list down by `page` rows, clamped so the offset never
    /// runs past the last row.
    pub fn scroll_down(&mut self, page: usize) {
        let max = self.rows.len().saturating_sub(1);
        self.scroll = (self.scroll + page.max(1)).min(max);
    }

    /// Scroll the relation list up by one row.
    pub fn scroll_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rc(rel: &str, out: u64, in_: u64) -> RelationCounts {
        RelationCounts {
            relation: rel.into(),
            out,
            in_,
        }
    }

    fn degree(s: u32, p: u32, u: u32) -> NodeDegree {
        NodeDegree {
            successor_count: s,
            predecessor_count: p,
            unique_neighbor_count: u,
        }
    }

    #[test]
    fn count_mode_cycles_both_global_local() {
        assert_eq!(CountMode::Both.next(), CountMode::Global);
        assert_eq!(CountMode::Global.next(), CountMode::Local);
        assert_eq!(CountMode::Local.next(), CountMode::Both);
    }

    #[test]
    fn fmt_pair_per_mode() {
        assert_eq!(CountMode::Both.fmt_pair(3, Some(12)), "3/12");
        assert_eq!(CountMode::Global.fmt_pair(3, Some(12)), "12");
        assert_eq!(CountMode::Local.fmt_pair(3, Some(12)), "3");
        assert_eq!(CountMode::Both.fmt_pair(3, None), "3/?");
        assert_eq!(CountMode::Global.fmt_pair(3, None), "?");
    }

    #[test]
    fn build_merges_totals_and_loaded_and_sorts() {
        let global = vec![rc("influences", 8, 0), rc("isAffiliatedTo", 0, 12)];
        let local = vec![rc("influences", 2, 0), rc("isAffiliatedTo", 0, 3)];
        let data = InspectorData::build(
            "Einstein".into(),
            "Albert Einstein".into(),
            Some(degree(8, 12, 47)),
            global,
            local,
            5,
            vec![],
        );

        // isAffiliatedTo (total 12) sorts before influences (total 8).
        assert_eq!(data.rows[0].relation, "isAffiliatedTo");
        assert_eq!(data.rows[0].in_total, 12);
        assert_eq!(data.rows[0].in_loaded, 3);
        assert_eq!(data.rows[1].relation, "influences");
        assert_eq!(data.rows[1].out_total, 8);
        assert_eq!(data.rows[1].out_loaded, 2);

        // Degree fields.
        assert!(data.degree_known);
        assert_eq!(data.deg_unique_total, 47);
        assert_eq!(data.deg_unique_loaded, 5);
        assert_eq!(data.deg_out_loaded, 2);
        assert_eq!(data.deg_in_loaded, 3);
    }

    #[test]
    fn build_keeps_relation_present_only_locally() {
        let data = InspectorData::build(
            "n".into(),
            "n".into(),
            Some(degree(0, 0, 1)),
            vec![],
            vec![rc("knows", 1, 0)],
            1,
            vec![],
        );
        assert_eq!(data.rows.len(), 1);
        assert_eq!(data.rows[0].out_loaded, 1);
        assert_eq!(data.rows[0].out_total, 0);
    }

    #[test]
    fn unknown_degree_renders_question_mark() {
        let data = InspectorData::build("n".into(), "n".into(), None, vec![], vec![], 0, vec![]);
        assert!(!data.degree_known);
        assert!(data.degree_str(CountMode::Global).contains('?'));
        assert!(data.degree_str(CountMode::Both).contains("/?"));
    }

    #[test]
    fn scroll_clamps_at_both_ends() {
        let mut data = InspectorData::build(
            "n".into(),
            "n".into(),
            Some(degree(0, 0, 3)),
            vec![rc("a", 1, 0), rc("b", 1, 0), rc("c", 1, 0)],
            vec![],
            0,
            vec![],
        );
        data.scroll_up(); // already at 0
        assert_eq!(data.scroll, 0);
        data.scroll_down(100); // clamp to last row index
        assert_eq!(data.scroll, data.rows.len() - 1);
        data.scroll_up();
        assert_eq!(data.scroll, data.rows.len() - 2);
    }

    fn nbr(id: &str, rel: &str, outgoing: bool) -> NeighborEntry {
        NeighborEntry {
            id: id.into(),
            label: id.into(),
            relation: rel.into(),
            outgoing,
            loaded: false,
        }
    }

    #[test]
    fn neighbor_navigation_wraps_and_reports_selection() {
        let mut data = InspectorData::build(
            "n".into(),
            "n".into(),
            Some(degree(0, 0, 2)),
            vec![],
            vec![],
            0,
            vec![nbr("a", "knows", true), nbr("b", "knows", false)],
        );
        assert_eq!(data.selected_neighbor_id(), Some("a"));
        data.nbr_next();
        assert_eq!(data.selected_neighbor_id(), Some("b"));
        data.nbr_next(); // wraps
        assert_eq!(data.selected_neighbor_id(), Some("a"));
        data.nbr_prev(); // wraps back to last
        assert_eq!(data.selected_neighbor_id(), Some("b"));
    }

    #[test]
    fn neighbor_window_follows_selection() {
        let nbrs: Vec<NeighborEntry> = (0..20)
            .map(|i| nbr(&format!("n{i:02}"), "rel", true))
            .collect();
        let mut data = InspectorData::build("n".into(), "n".into(), None, vec![], vec![], 0, nbrs);
        for _ in 0..12 {
            data.nbr_next();
        }
        let win = data.neighbor_window(5);
        assert_eq!(win.len(), 5);
        assert!(win.last().unwrap().1, "selection at bottom of window");
        assert_eq!(win.last().unwrap().0.id, "n12");
    }

    #[test]
    fn toggle_view_flips_pages() {
        let mut data =
            InspectorData::build("n".into(), "n".into(), None, vec![], vec![], 0, vec![]);
        assert_eq!(data.view, InspectorView::Relations);
        data.toggle_view();
        assert_eq!(data.view, InspectorView::Neighbors);
        data.toggle_view();
        assert_eq!(data.view, InspectorView::Relations);
    }
}
