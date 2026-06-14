//! Minimap projection: a downsampled overview of the whole working set plus the
//! rectangle marking the part currently framed in the main canvas. Pure geometry
//! — the rendering (a small corner Canvas) lives in `ui.rs`.

/// Data for drawing the minimap, all in content (layout) coordinate space.
#[derive(Debug, Clone, PartialEq)]
pub struct Minimap {
    /// Node positions to plot (downsampled to at most `cap`).
    pub nodes: Vec<(f64, f64)>,
    /// The main view window: `[min_x, max_x, min_y, max_y]`.
    pub viewport: [f64; 4],
    /// The content bounds the minimap spans: `[min_x, max_x, min_y, max_y]`.
    pub bounds: [f64; 4],
}

impl Minimap {
    /// Build from every node position, the content bounds, and the current main
    /// viewport. When there are more than `cap` nodes they are thinned by a fixed
    /// stride so a 10k-node set still draws a handful of representative dots.
    pub fn build(
        positions: &[(f64, f64)],
        content_bounds: [f64; 4],
        viewport: [f64; 4],
        cap: usize,
    ) -> Minimap {
        let cap = cap.max(1);
        let nodes = if positions.len() <= cap {
            positions.to_vec()
        } else {
            let stride = positions.len().div_ceil(cap).max(1);
            positions
                .iter()
                .copied()
                .step_by(stride)
                .take(cap)
                .collect()
        };
        Minimap {
            nodes,
            viewport,
            bounds: content_bounds,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_through_small_node_sets_and_bounds() {
        let pos = vec![(0.0, 0.0), (10.0, 5.0)];
        let mm = Minimap::build(&pos, [0.0, 10.0, 0.0, 5.0], [2.0, 8.0, 1.0, 4.0], 400);
        assert_eq!(mm.nodes, pos, "small sets are kept verbatim");
        assert_eq!(mm.bounds, [0.0, 10.0, 0.0, 5.0]);
        assert_eq!(mm.viewport, [2.0, 8.0, 1.0, 4.0]);
    }

    #[test]
    fn keeps_a_corner_node() {
        // A node at the content max corner must survive into the minimap.
        let mut pos: Vec<(f64, f64)> = (0..50).map(|i| (i as f64, 0.0)).collect();
        pos.push((100.0, 100.0));
        let mm = Minimap::build(&pos, [0.0, 100.0, 0.0, 100.0], [0.0, 50.0, 0.0, 50.0], 400);
        assert!(mm.nodes.contains(&(100.0, 100.0)));
    }

    #[test]
    fn downsamples_above_cap() {
        let pos: Vec<(f64, f64)> = (0..1000).map(|i| (i as f64, i as f64)).collect();
        let mm = Minimap::build(&pos, [0.0, 999.0, 0.0, 999.0], [0.0, 10.0, 0.0, 10.0], 100);
        assert!(
            mm.nodes.len() <= 100,
            "downsampled to cap, got {}",
            mm.nodes.len()
        );
        assert!(!mm.nodes.is_empty());
    }
}
