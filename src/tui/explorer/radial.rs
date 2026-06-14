//! Radial (concentric-ring) layout for the egocentric explorer: the focus sits
//! at the origin and every other node is placed on a ring whose radius is its
//! BFS hop-distance from the focus. Nodes on a ring are ordered by their
//! parent's angle so children cluster near the parent, which keeps edges short
//! and avoids the hairball clumping that free force-directed layout produces.
//!
//! Pure geometry over indices (no `NodeId`/RocksDB/UI), so it is unit-testable.
//! A light force-directed relaxation (in `mod.rs`) runs on top to add organic
//! spacing while a radial constraint holds each node near its ring.

use super::layout::Vec2;
use std::collections::BTreeMap;

/// Distance between successive rings. Slightly larger than the force layout's
/// ideal edge length so rings read as clearly separated bands.
pub const RING_GAP: f32 = 12.0;

/// Target radius for a node at `distance` from the focus. Unreachable nodes
/// (`None`) are parked one ring beyond the furthest reachable node.
pub fn target_radius(distance: Option<u32>, max_finite: u32, ring_gap: f32) -> f32 {
    match distance {
        Some(d) => d as f32 * ring_gap,
        None => (max_finite + 1) as f32 * ring_gap,
    }
}

/// Compute concentric-ring positions. `dist[i]` is node `i`'s hop-distance from
/// the focus (`None` = unreachable); `adj` is the undirected adjacency used to
/// order each ring by parent angle. The focus (distance 0) lands at the origin.
pub fn layout(n: usize, dist: &[Option<u32>], adj: &[Vec<usize>], ring_gap: f32) -> Vec<Vec2> {
    let mut pos = vec![Vec2::new(0.0, 0.0); n];
    let mut angle = vec![0.0f32; n];
    if n == 0 {
        return pos;
    }

    let max_finite = dist.iter().flatten().copied().max().unwrap_or(0);

    // Bucket node indices by ring (unreachable nodes share an outer limbo ring).
    let mut rings: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, d) in dist.iter().enumerate().take(n) {
        let ring = d.unwrap_or(max_finite + 1);
        rings.entry(ring).or_default().push(i);
    }

    // Ascending ring order means a node's parents (ring-1) are placed before it,
    // so their angles are known when we order this ring.
    for (&ring, nodes) in &rings {
        if ring == 0 {
            for &i in nodes {
                pos[i] = Vec2::new(0.0, 0.0);
                angle[i] = 0.0;
            }
            continue;
        }
        let mut ordered = nodes.clone();
        ordered.sort_by(|&a, &b| {
            let pa = parent_angle(a, ring, dist, adj, &angle);
            let pb = parent_angle(b, ring, dist, adj, &angle);
            pa.partial_cmp(&pb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.cmp(&b))
        });
        let m = ordered.len() as f32;
        let r = ring as f32 * ring_gap;
        // Stagger each ring's starting angle so successive rings don't align
        // radially (which would overlap labels and edges).
        let off = ring as f32 * 0.6;
        for (j, &i) in ordered.iter().enumerate() {
            let a = off + std::f32::consts::TAU * (j as f32) / m;
            angle[i] = a;
            pos[i] = Vec2::new(r * a.cos(), r * a.sin());
        }
    }
    pos
}

/// Angle of a node's first parent (a neighbour one ring closer to the focus),
/// used to order a ring so children sit near their parent. Falls back to 0.
fn parent_angle(
    i: usize,
    ring: u32,
    dist: &[Option<u32>],
    adj: &[Vec<usize>],
    angle: &[f32],
) -> f32 {
    adj[i]
        .iter()
        .find(|&&p| dist[p] == Some(ring - 1))
        .map(|&p| angle[p])
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radius(p: Vec2) -> f32 {
        (p.x * p.x + p.y * p.y).sqrt()
    }

    #[test]
    fn target_radius_by_distance() {
        assert_eq!(target_radius(Some(0), 3, 10.0), 0.0);
        assert_eq!(target_radius(Some(2), 3, 10.0), 20.0);
        // Unreachable parks one ring past the furthest reachable node.
        assert_eq!(target_radius(None, 3, 10.0), 40.0);
    }

    #[test]
    fn focus_at_origin_rings_by_distance() {
        // chain 0-1-2-3
        let dist = vec![Some(0), Some(1), Some(2), Some(3)];
        let adj = vec![vec![1], vec![0, 2], vec![1, 3], vec![2]];
        let pos = layout(4, &dist, &adj, 10.0);
        assert!(radius(pos[0]).abs() < 1e-4, "focus at origin");
        assert!((radius(pos[1]) - 10.0).abs() < 1e-3);
        assert!((radius(pos[2]) - 20.0).abs() < 1e-3);
        assert!((radius(pos[3]) - 30.0).abs() < 1e-3);
    }

    #[test]
    fn star_spreads_leaves_evenly_on_one_ring() {
        // 0 center, 1..4 leaves all at distance 1
        let dist = vec![Some(0), Some(1), Some(1), Some(1), Some(1)];
        let adj = vec![vec![1, 2, 3, 4], vec![0], vec![0], vec![0], vec![0]];
        let pos = layout(5, &dist, &adj, 10.0);
        // All leaves on the same ring radius.
        for (i, p) in pos.iter().enumerate().take(5).skip(1) {
            assert!((radius(*p) - 10.0).abs() < 1e-3, "leaf {i} off ring");
        }
        // And distinct positions (spread out), not clumped.
        for i in 1..5 {
            for j in (i + 1)..5 {
                let d = ((pos[i].x - pos[j].x).powi(2) + (pos[i].y - pos[j].y).powi(2)).sqrt();
                assert!(d > 1.0, "leaves {i},{j} clumped: {d}");
            }
        }
    }

    #[test]
    fn unreachable_node_parked_on_outer_ring() {
        // 0-1 connected; 2 isolated. max_finite = 1 → limbo ring radius = 2*gap.
        let dist = vec![Some(0), Some(1), None];
        let adj = vec![vec![1], vec![0], vec![]];
        let pos = layout(3, &dist, &adj, 10.0);
        assert!((radius(pos[2]) - 20.0).abs() < 1e-3);
    }
}
