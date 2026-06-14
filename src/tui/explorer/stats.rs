//! Whole-working-set statistics for the stats dashboard: relation mix, degree
//! distribution, and headline counts. Pure aggregation over the working set —
//! the rendering (BarChart-style bars + Sparkline) lives in `ui.rs`.

use std::collections::HashMap;

use super::WorkingSet;
use crate::models::NodeId;

/// In-set degree at or above which a node counts as a "hub".
pub const HUB_DEGREE: usize = 6;
/// Number of buckets in the degree-distribution sparkline.
pub const DEGREE_BUCKETS: usize = 12;

/// Aggregate stats over everything currently loaded on the canvas. Super-nodes
/// (synthetic relation groups) are excluded from the per-node figures but
/// reported separately as `super_count`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingSetStats {
    /// Real (non-super) node count.
    pub node_count: usize,
    pub edge_count: usize,
    pub super_count: usize,
    /// Real nodes whose in-set degree is `>= HUB_DEGREE`.
    pub hub_count: usize,
    /// Real nodes whose in-set degree is exactly 1.
    pub leaf_count: usize,
    /// Loaded-edge count per relation, sorted by count descending then name.
    pub relations: Vec<(String, u64)>,
    /// In-set degree distribution of real nodes, bucketed for a sparkline.
    pub degree_histogram: Vec<u64>,
}

impl WorkingSetStats {
    /// Compute the stats. `is_super` decides which working-set nodes are
    /// synthetic group boxes rather than real graph nodes.
    pub fn compute(ws: &WorkingSet, is_super: impl Fn(&NodeId) -> bool) -> Self {
        // Relation mix across every loaded edge.
        let mut rel: HashMap<String, u64> = HashMap::new();
        for e in ws.edges() {
            *rel.entry(e.relation.clone()).or_insert(0) += 1;
        }
        let mut relations: Vec<(String, u64)> = rel.into_iter().collect();
        relations.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        // In-set degree per real node (both directions). Super-nodes are tracked
        // separately and never enter the degree figures.
        let mut idx: HashMap<NodeId, usize> = HashMap::new();
        let mut degs: Vec<usize> = Vec::new();
        let mut super_count = 0usize;
        for n in ws.nodes() {
            if is_super(&n.id) {
                super_count += 1;
                continue;
            }
            idx.insert(n.id.clone(), degs.len());
            degs.push(0);
        }
        for e in ws.edges() {
            if let Some(&i) = idx.get(&e.source) {
                degs[i] += 1;
            }
            if let Some(&i) = idx.get(&e.target) {
                degs[i] += 1;
            }
        }

        let hub_count = degs.iter().filter(|&&d| d >= HUB_DEGREE).count();
        let leaf_count = degs.iter().filter(|&&d| d == 1).count();
        let degree_histogram = bucketize(&degs, DEGREE_BUCKETS);

        WorkingSetStats {
            node_count: degs.len(),
            edge_count: ws.edge_count(),
            super_count,
            hub_count,
            leaf_count,
            relations,
            degree_histogram,
        }
    }
}

/// Bin degrees linearly into `buckets` buckets over `0..=max`. The top bucket
/// catches the max. An all-zero (or empty) input puts everything in bucket 0.
fn bucketize(degs: &[usize], buckets: usize) -> Vec<u64> {
    let buckets = buckets.max(1);
    let mut hist = vec![0u64; buckets];
    let maxd = degs.iter().copied().max().unwrap_or(0);
    if maxd == 0 {
        hist[0] = degs.len() as u64;
        return hist;
    }
    for &d in degs {
        let b = (d * (buckets - 1)) / maxd;
        hist[b.min(buckets - 1)] += 1;
    }
    hist
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TripleId;
    use crate::tui::explorer::EdgeView;

    fn ws_with(nodes: &[&str], edges: &[(u64, &str, &str, &str)]) -> WorkingSet {
        let mut ws = WorkingSet::new();
        for n in nodes {
            ws.add_node(NodeId((*n).into()), *n);
        }
        for (tid, s, t, rel) in edges {
            ws.add_edge(EdgeView {
                triple_id: TripleId(*tid),
                source: NodeId((*s).into()),
                target: NodeId((*t).into()),
                relation: (*rel).into(),
            });
        }
        ws
    }

    // Mark the literal node "GROUP" as a super-node for tests.
    fn is_super(id: &NodeId) -> bool {
        id.0 == "GROUP"
    }

    #[test]
    fn relations_counted_and_sorted_desc() {
        let ws = ws_with(
            &["a", "b", "c", "d"],
            &[
                (1, "a", "b", "knows"),
                (2, "a", "c", "knows"),
                (3, "a", "d", "likes"),
            ],
        );
        let s = WorkingSetStats::compute(&ws, is_super);
        assert_eq!(s.relations, vec![("knows".into(), 2), ("likes".into(), 1)]);
        assert_eq!(s.edge_count, 3);
    }

    #[test]
    fn hub_and_leaf_counts_use_in_set_degree() {
        // Star: "hub" linked to 6 leaves => hub degree 6 (a hub), each leaf 1.
        let leaves = ["l0", "l1", "l2", "l3", "l4", "l5"];
        let mut nodes = vec!["hub"];
        nodes.extend_from_slice(&leaves);
        let edges: Vec<(u64, &str, &str, &str)> = leaves
            .iter()
            .enumerate()
            .map(|(i, l)| (i as u64 + 1, "hub", *l, "knows"))
            .collect();
        let ws = ws_with(&nodes, &edges);
        let s = WorkingSetStats::compute(&ws, is_super);
        assert_eq!(s.node_count, 7);
        assert_eq!(s.hub_count, 1, "hub has degree 6 >= HUB_DEGREE");
        assert_eq!(s.leaf_count, 6, "each leaf has degree 1");
    }

    #[test]
    fn super_nodes_excluded_from_degree_but_counted() {
        // "a" connects to a real node and a group box.
        let ws = ws_with(
            &["a", "b", "GROUP"],
            &[(1, "a", "b", "knows"), (2, "a", "GROUP", "knows")],
        );
        let s = WorkingSetStats::compute(&ws, is_super);
        assert_eq!(s.super_count, 1);
        assert_eq!(s.node_count, 2, "GROUP not counted as a real node");
        // Degree histogram totals only the real nodes.
        let total: u64 = s.degree_histogram.iter().sum();
        assert_eq!(total, 2);
    }

    #[test]
    fn empty_working_set_is_all_zeros() {
        let ws = WorkingSet::new();
        let s = WorkingSetStats::compute(&ws, is_super);
        assert_eq!(s.node_count, 0);
        assert_eq!(s.edge_count, 0);
        assert_eq!(s.super_count, 0);
        assert_eq!(s.hub_count, 0);
        assert_eq!(s.leaf_count, 0);
        assert!(s.relations.is_empty());
        assert_eq!(s.degree_histogram.len(), DEGREE_BUCKETS);
    }
}
