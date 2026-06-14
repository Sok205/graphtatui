//! Semantic level-of-detail for the explorer: maps the geometric zoom factor to
//! a discrete "detail radius" (how many hops from the focused node are shown),
//! and classifies each node by its hop-distance from the focus. Pure geometry +
//! graph BFS, no `NodeId`/RocksDB/UI, so it is fully unit-testable.

use std::collections::VecDeque;

/// What detail a node is rendered at, given its distance from the focus and the
/// active detail radius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeLod {
    /// The focused node itself.
    Focus,
    /// Inside the radius: full detail (circle, colored edges, label).
    Full,
    /// Exactly at the radius: drawn as a dot, may carry a `+N` badge.
    Boundary,
    /// Beyond the radius (or unreachable): not drawn.
    Hidden,
}

/// Map the geometric zoom factor to a semantic detail radius.
/// `None` means "overview" — show the whole graph (no hop filtering).
pub fn detail_radius(zoom: f32) -> Option<u32> {
    if zoom < 1.5 {
        None
    } else if zoom < 2.3 {
        Some(3)
    } else if zoom < 3.5 {
        Some(2)
    } else {
        Some(1)
    }
}

/// Human-readable name for a tier, shown in the canvas title.
pub fn tier_label(radius: Option<u32>) -> String {
    match radius {
        None => "overview".to_string(),
        Some(1) => "focus+ring".to_string(),
        Some(n) => format!("{n} hops"),
    }
}

/// Classify a node by its `distance` from the focus (`None` = unreachable) under
/// the active `radius` (`None` = overview, everything visible).
pub fn classify(distance: Option<u32>, radius: Option<u32>) -> NodeLod {
    match radius {
        // Overview: everything is full detail; the focus is still distinguished.
        None => match distance {
            Some(0) => NodeLod::Focus,
            _ => NodeLod::Full,
        },
        Some(r) => match distance {
            None => NodeLod::Hidden,
            Some(0) => NodeLod::Focus,
            Some(d) if d < r => NodeLod::Full,
            Some(d) if d == r => NodeLod::Boundary,
            Some(_) => NodeLod::Hidden,
        },
    }
}

/// BFS hop-distances from `focus` over an undirected adjacency list. Returns one
/// entry per node: `Some(hops)` if reachable, `None` otherwise.
pub fn bfs_distances(n: usize, focus: usize, adj: &[Vec<usize>]) -> Vec<Option<u32>> {
    let mut dist = vec![None; n];
    if focus >= n {
        return dist;
    }
    dist[focus] = Some(0);
    let mut queue = VecDeque::new();
    queue.push_back(focus);
    while let Some(u) = queue.pop_front() {
        let du = dist[u].unwrap();
        for &v in &adj[u] {
            if dist[v].is_none() {
                dist[v] = Some(du + 1);
                queue.push_back(v);
            }
        }
    }
    dist
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_radius_thresholds() {
        assert_eq!(detail_radius(1.0), None);
        assert_eq!(detail_radius(1.49), None);
        assert_eq!(detail_radius(1.5), Some(3));
        assert_eq!(detail_radius(2.2), Some(3));
        assert_eq!(detail_radius(2.3), Some(2));
        assert_eq!(detail_radius(3.4), Some(2));
        assert_eq!(detail_radius(3.5), Some(1));
        assert_eq!(detail_radius(8.0), Some(1));
    }

    #[test]
    fn tier_labels() {
        assert_eq!(tier_label(None), "overview");
        assert_eq!(tier_label(Some(1)), "focus+ring");
        assert_eq!(tier_label(Some(2)), "2 hops");
        assert_eq!(tier_label(Some(3)), "3 hops");
    }

    #[test]
    fn classify_overview_shows_all_full_with_focus() {
        assert_eq!(classify(Some(0), None), NodeLod::Focus);
        assert_eq!(classify(Some(5), None), NodeLod::Full);
        assert_eq!(classify(None, None), NodeLod::Full);
    }

    #[test]
    fn classify_by_radius() {
        let r = Some(2);
        assert_eq!(classify(Some(0), r), NodeLod::Focus);
        assert_eq!(classify(Some(1), r), NodeLod::Full);
        assert_eq!(classify(Some(2), r), NodeLod::Boundary);
        assert_eq!(classify(Some(3), r), NodeLod::Hidden);
        assert_eq!(classify(None, r), NodeLod::Hidden);
    }

    #[test]
    fn bfs_on_a_chain() {
        // 0 - 1 - 2 - 3
        let adj = vec![vec![1], vec![0, 2], vec![1, 3], vec![2]];
        let d = bfs_distances(4, 0, &adj);
        assert_eq!(d, vec![Some(0), Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn bfs_on_a_star() {
        // 0 center, 1/2/3 leaves
        let adj = vec![vec![1, 2, 3], vec![0], vec![0], vec![0]];
        let d = bfs_distances(4, 0, &adj);
        assert_eq!(d, vec![Some(0), Some(1), Some(1), Some(1)]);
    }

    #[test]
    fn bfs_marks_disconnected_as_none() {
        // 0 - 1 ; 2 isolated
        let adj = vec![vec![1], vec![0], vec![]];
        let d = bfs_distances(3, 0, &adj);
        assert_eq!(d, vec![Some(0), Some(1), None]);
    }

    #[test]
    fn bfs_out_of_range_focus_is_all_none() {
        let adj = vec![vec![1], vec![0]];
        assert_eq!(bfs_distances(2, 9, &adj), vec![None, None]);
    }
}
