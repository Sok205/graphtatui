//! Force-directed layout for the explorer's working set: Fruchterman–Reingold
//! with a Barnes–Hut quadtree for the repulsion, so it stays ~O(n log n) and
//! scales to many thousands of nodes.
//!
//! Pure geometry: operates on position arrays and edge index pairs, with no
//! knowledge of `NodeId` or RocksDB, so it is fully unit-testable.
#![allow(dead_code)]

const EPS: f32 = 1e-6;
/// Smallest cell we subdivide to; bodies closer than this merge into one cell.
const BH_MIN_HALF: f32 = 1e-3;

/// A 2D point/vector in the layout's abstract coordinate space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Tunable forces for the layout.
pub struct LayoutParams {
    /// Ideal edge length (`k` in Fruchterman–Reingold).
    pub ideal_len: f32,
    /// Repulsion strength multiplier.
    pub repulsion: f32,
    /// Barnes–Hut opening angle. Larger = faster/coarser; `0.0` = exact O(n²).
    pub theta: f32,
}

impl Default for LayoutParams {
    fn default() -> Self {
        Self {
            ideal_len: 10.0,
            repulsion: 1.0,
            theta: 0.8,
        }
    }
}

/// Apply one Fruchterman–Reingold iteration.
///
/// `positions` and `pinned` are parallel arrays (one entry per node); `edges`
/// holds index pairs into them. Per-node displacement is clamped to `temp` (the
/// cooling temperature); pinned nodes never move.
pub fn step(
    positions: &mut [Vec2],
    edges: &[(usize, usize)],
    pinned: &[bool],
    temp: f32,
    params: &LayoutParams,
) {
    let n = positions.len();
    let k = params.ideal_len.max(EPS);
    let mut dx = vec![0.0f32; n];
    let mut dy = vec![0.0f32; n];

    // Repulsion between nodes via Barnes–Hut: f_r = repulsion * k^2 / d.
    accumulate_repulsion(
        positions,
        k,
        params.repulsion,
        params.theta,
        &mut dx,
        &mut dy,
    );

    // Attraction along edges: f_a = d^2 / k.
    for &(a, b) in edges {
        let ex = positions[a].x - positions[b].x;
        let ey = positions[a].y - positions[b].y;
        let dist = (ex * ex + ey * ey).sqrt().max(EPS);
        let force = dist * dist / k;
        let (ux, uy) = (ex / dist, ey / dist);
        dx[a] -= ux * force;
        dy[a] -= uy * force;
        dx[b] += ux * force;
        dy[b] += uy * force;
    }

    // Apply displacement, clamped to the cooling temperature; pinned nodes hold still.
    for i in 0..n {
        if pinned.get(i).copied().unwrap_or(false) {
            continue;
        }
        let len = (dx[i] * dx[i] + dy[i] * dy[i]).sqrt();
        if len > EPS {
            let scale = len.min(temp) / len;
            positions[i].x += dx[i] * scale;
            positions[i].y += dy[i] * scale;
        }
    }
}

/// One cell of the Barnes–Hut quadtree (arena-allocated; children/body are
/// indices, `-1` = absent).
#[derive(Clone)]
struct Cell {
    cx: f32,
    cy: f32,
    half: f32,
    com_x: f32,
    com_y: f32,
    mass: f32,
    body: i32,
    children: [i32; 4],
}

impl Cell {
    fn new(cx: f32, cy: f32, half: f32) -> Self {
        Self {
            cx,
            cy,
            half,
            com_x: 0.0,
            com_y: 0.0,
            mass: 0.0,
            body: -1,
            children: [-1; 4],
        }
    }
}

struct QuadTree {
    cells: Vec<Cell>,
}

/// Quadrant (0=SW, 1=SE, 2=NW, 3=NE) of `(x, y)` relative to centre `(cx, cy)`.
fn quadrant(cx: f32, cy: f32, x: f32, y: f32) -> usize {
    (x >= cx) as usize + 2 * (y >= cy) as usize
}

impl QuadTree {
    fn build(positions: &[Vec2]) -> Self {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in positions {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        let cx = (min_x + max_x) / 2.0;
        let cy = (min_y + max_y) / 2.0;
        let half = ((max_x - min_x).max(max_y - min_y) / 2.0).max(1.0) + 1.0;
        let mut tree = QuadTree {
            cells: vec![Cell::new(cx, cy, half)],
        };
        for (i, p) in positions.iter().enumerate() {
            tree.insert(0, i, p.x, p.y);
        }
        tree
    }

    fn ensure_child(&mut self, node: usize, q: usize) -> usize {
        let existing = self.cells[node].children[q];
        if existing >= 0 {
            return existing as usize;
        }
        let (cx, cy, half) = {
            let c = &self.cells[node];
            (c.cx, c.cy, c.half)
        };
        let h = half / 2.0;
        let ccx = if q & 1 == 1 { cx + h } else { cx - h };
        let ccy = if q & 2 == 2 { cy + h } else { cy - h };
        let idx = self.cells.len();
        self.cells.push(Cell::new(ccx, ccy, h));
        self.cells[node].children[q] = idx as i32;
        idx
    }

    fn insert(&mut self, node: usize, body: usize, x: f32, y: f32) {
        let (mass, is_leaf, has_body, cx, cy, half, ex_x, ex_y, ex_body) = {
            let c = &self.cells[node];
            (
                c.mass,
                c.children == [-1; 4],
                c.body >= 0,
                c.cx,
                c.cy,
                c.half,
                c.com_x,
                c.com_y,
                c.body,
            )
        };

        if mass == 0.0 {
            let c = &mut self.cells[node];
            c.body = body as i32;
            c.com_x = x;
            c.com_y = y;
            c.mass = 1.0;
            return;
        }

        if is_leaf {
            if half < BH_MIN_HALF || !has_body {
                // Too small to subdivide (or already a merged bucket): accumulate.
                let c = &mut self.cells[node];
                c.com_x = (c.com_x * c.mass + x) / (c.mass + 1.0);
                c.com_y = (c.com_y * c.mass + y) / (c.mass + 1.0);
                c.mass += 1.0;
                c.body = -1;
                return;
            }
            // Convert this leaf to an internal node: push the existing body down.
            self.cells[node].body = -1;
            let q = quadrant(cx, cy, ex_x, ex_y);
            let child = self.ensure_child(node, q);
            self.insert(child, ex_body as usize, ex_x, ex_y);
        }

        // Internal node: fold the new body into the centre of mass, then descend.
        {
            let c = &mut self.cells[node];
            c.com_x = (c.com_x * c.mass + x) / (c.mass + 1.0);
            c.com_y = (c.com_y * c.mass + y) / (c.mass + 1.0);
            c.mass += 1.0;
        }
        let q = quadrant(cx, cy, x, y);
        let child = self.ensure_child(node, q);
        self.insert(child, body, x, y);
    }
}

/// Accumulate Barnes–Hut repulsion forces into `dx`/`dy`.
fn accumulate_repulsion(
    positions: &[Vec2],
    k: f32,
    repulsion: f32,
    theta: f32,
    dx: &mut [f32],
    dy: &mut [f32],
) {
    let n = positions.len();
    if n < 2 {
        return;
    }
    let tree = QuadTree::build(positions);
    let mut stack: Vec<usize> = Vec::with_capacity(64);
    for i in 0..n {
        let px = positions[i].x;
        let py = positions[i].y;
        stack.clear();
        stack.push(0);
        while let Some(node) = stack.pop() {
            let c = &tree.cells[node];
            if c.mass == 0.0 {
                continue;
            }
            let ddx = px - c.com_x;
            let ddy = py - c.com_y;
            let dist = (ddx * ddx + ddy * ddy).sqrt();
            let is_leaf = c.children == [-1; 4];
            // Treat the cell as a point mass if it is a leaf, or if it is far
            // enough that `cell_width / distance < theta`.
            if is_leaf || c.half * 2.0 < theta * dist {
                if dist < EPS {
                    continue; // self, or coincident bodies
                }
                let force = repulsion * k * k * c.mass / dist;
                dx[i] += ddx / dist * force;
                dy[i] += ddy / dist * force;
            } else {
                for &ch in &c.children {
                    if ch >= 0 {
                        stack.push(ch as usize);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_does_not_move_pinned_nodes() {
        let mut pos = vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0)];
        step(
            &mut pos,
            &[],
            &[true, false],
            10.0,
            &LayoutParams::default(),
        );
        assert_eq!(pos[0], Vec2::new(0.0, 0.0)); // pinned, unchanged
        assert_ne!(pos[1], Vec2::new(1.0, 0.0)); // free, repelled away
    }

    #[test]
    fn disconnected_nodes_move_apart() {
        let mut pos = vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0)];
        let before = (pos[0].x - pos[1].x).abs();
        step(
            &mut pos,
            &[],
            &[false, false],
            10.0,
            &LayoutParams::default(),
        );
        let after = (pos[0].x - pos[1].x).abs();
        assert!(after > before);
    }

    #[test]
    fn connected_far_nodes_move_closer() {
        let mut pos = vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)];
        let before = (pos[0].x - pos[1].x).abs();
        step(
            &mut pos,
            &[(0, 1)],
            &[false, false],
            50.0,
            &LayoutParams::default(),
        );
        let after = (pos[0].x - pos[1].x).abs();
        assert!(after < before);
    }

    #[test]
    fn coincident_nodes_do_not_produce_nan() {
        let mut pos = vec![Vec2::new(0.0, 0.0), Vec2::new(0.0, 0.0)];
        step(
            &mut pos,
            &[],
            &[false, false],
            10.0,
            &LayoutParams::default(),
        );
        assert!(pos[0].x.is_finite() && pos[0].y.is_finite());
        assert!(pos[1].x.is_finite() && pos[1].y.is_finite());
    }

    /// Brute-force O(n²) repulsion, for cross-checking Barnes–Hut.
    fn brute_repulsion(positions: &[Vec2], k: f32, repulsion: f32) -> Vec<(f32, f32)> {
        let n = positions.len();
        let mut f = vec![(0.0f32, 0.0f32); n];
        for i in 0..n {
            for j in 0..n {
                if i == j {
                    continue;
                }
                let ddx = positions[i].x - positions[j].x;
                let ddy = positions[i].y - positions[j].y;
                let dist = (ddx * ddx + ddy * ddy).sqrt();
                if dist < EPS {
                    continue;
                }
                let force = repulsion * k * k / dist;
                f[i].0 += ddx / dist * force;
                f[i].1 += ddy / dist * force;
            }
        }
        f
    }

    #[test]
    fn barnes_hut_matches_brute_force_at_theta_zero() {
        let positions = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(10.0, 5.0),
            Vec2::new(-3.0, 8.0),
            Vec2::new(5.0, -7.0),
            Vec2::new(12.0, 2.0),
            Vec2::new(-8.0, -4.0),
            Vec2::new(20.0, -15.0),
        ];
        let k = 10.0;
        let brute = brute_repulsion(&positions, k, 1.0);
        let mut dx = vec![0.0f32; positions.len()];
        let mut dy = vec![0.0f32; positions.len()];
        accumulate_repulsion(&positions, k, 1.0, 0.0, &mut dx, &mut dy);
        for i in 0..positions.len() {
            assert!(
                (brute[i].0 - dx[i]).abs() < 1e-2,
                "node {i} fx: brute {} vs bh {}",
                brute[i].0,
                dx[i]
            );
            assert!(
                (brute[i].1 - dy[i]).abs() < 1e-2,
                "node {i} fy: brute {} vs bh {}",
                brute[i].1,
                dy[i]
            );
        }
    }

    #[test]
    fn barnes_hut_handles_a_thousand_nodes_without_nan() {
        // Deterministic pseudo-spread so the tree actually branches.
        let positions: Vec<Vec2> = (0..1000)
            .map(|i| {
                let a = i as f32 * 2.399_963_2;
                let r = (i as f32).sqrt();
                Vec2::new(a.cos() * r, a.sin() * r)
            })
            .collect();
        let mut dx = vec![0.0f32; positions.len()];
        let mut dy = vec![0.0f32; positions.len()];
        accumulate_repulsion(&positions, 10.0, 1.0, 0.8, &mut dx, &mut dy);
        assert!(dx.iter().chain(dy.iter()).all(|v| v.is_finite()));
    }
}
