//! A fixed-resolution density grid for drawing many nodes at once.
//!
//! Instead of issuing one draw call per node/edge (which overdraws the terminal
//! canvas's fixed pixel grid), we splat points into bins, then draw the occupied
//! bins bucketed by density — the Datashader idea adapted to the Braille grid.
//! Pure: no terminal dependency, so it is fully unit-testable.
#![allow(dead_code)]

/// Accumulates point counts into a `width × height` grid covering a world-space
/// bounding box, then buckets occupied bins by density for batched drawing.
pub struct DensityGrid {
    width: usize,
    height: usize,
    x_bounds: [f64; 2],
    y_bounds: [f64; 2],
    bins: Vec<u32>,
    max_count: u32,
}

impl DensityGrid {
    pub fn new(width: usize, height: usize, x_bounds: [f64; 2], y_bounds: [f64; 2]) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            x_bounds,
            y_bounds,
            bins: vec![0; w * h],
            max_count: 0,
        }
    }

    /// Bin index for a world position, or `None` if it falls outside the bounds.
    fn bin(&self, x: f64, y: f64) -> Option<usize> {
        let [x0, x1] = self.x_bounds;
        let [y0, y1] = self.y_bounds;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let fx = (x - x0) / (x1 - x0);
        let fy = (y1 - y) / (y1 - y0); // world y points up; grid rows go down
        if !(0.0..1.0).contains(&fx) || !(0.0..1.0).contains(&fy) {
            return None;
        }
        let gx = ((fx * self.width as f64) as usize).min(self.width - 1);
        let gy = ((fy * self.height as f64) as usize).min(self.height - 1);
        Some(gy * self.width + gx)
    }

    /// World-space centre of bin `(gx, gy)`.
    fn cell_center(&self, gx: usize, gy: usize) -> (f64, f64) {
        let [x0, x1] = self.x_bounds;
        let [y0, y1] = self.y_bounds;
        let x = x0 + (gx as f64 + 0.5) / self.width as f64 * (x1 - x0);
        let y = y1 - (gy as f64 + 0.5) / self.height as f64 * (y1 - y0);
        (x, y)
    }

    /// Add a point at world `(x, y)`; out-of-bounds points are ignored.
    pub fn splat(&mut self, x: f64, y: f64) {
        if let Some(idx) = self.bin(x, y) {
            self.bins[idx] += 1;
            self.max_count = self.max_count.max(self.bins[idx]);
        }
    }

    /// Highest count in any single bin.
    pub fn max_count(&self) -> u32 {
        self.max_count
    }

    /// Group occupied bins into `levels` density buckets (0 = sparsest). Each
    /// bucket holds the world-space centres of its bins, ready to draw as one
    /// batched `Points` call per level.
    pub fn buckets(&self, levels: usize) -> Vec<Vec<(f64, f64)>> {
        let levels = levels.max(1);
        let mut out = vec![Vec::new(); levels];
        if self.max_count == 0 {
            return out;
        }
        let span = self.max_count.saturating_sub(1) as f64;
        for (i, &count) in self.bins.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let level = if span <= 0.0 {
                levels - 1
            } else {
                (((count - 1) as f64 / span) * (levels as f64 - 1.0)).round() as usize
            }
            .min(levels - 1);
            let gx = i % self.width;
            let gy = i / self.width;
            out[level].push(self.cell_center(gx, gy));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_grid_has_no_counts() {
        let g = DensityGrid::new(4, 4, [0.0, 4.0], [0.0, 4.0]);
        assert_eq!(g.max_count(), 0);
        assert!(g.buckets(8).iter().all(|b| b.is_empty()));
    }

    #[test]
    fn splatting_same_point_accumulates_one_bin() {
        let mut g = DensityGrid::new(4, 4, [0.0, 4.0], [0.0, 4.0]);
        g.splat(1.0, 1.0);
        g.splat(1.0, 1.0);
        g.splat(1.0, 1.0);
        assert_eq!(g.max_count(), 3);
        let total: usize = g.buckets(8).iter().map(|b| b.len()).sum();
        assert_eq!(total, 1); // one occupied bin
    }

    #[test]
    fn denser_bin_lands_in_a_higher_bucket() {
        let mut g = DensityGrid::new(4, 4, [0.0, 4.0], [0.0, 4.0]);
        for _ in 0..4 {
            g.splat(0.5, 0.5); // hot bin, count 4 (== max)
        }
        g.splat(3.5, 3.5); // cold bin, count 1
        let b = g.buckets(2);
        assert_eq!(b[0].len(), 1); // cold -> level 0
        assert_eq!(b[1].len(), 1); // hot  -> level 1
    }

    #[test]
    fn out_of_bounds_points_are_ignored() {
        let mut g = DensityGrid::new(4, 4, [0.0, 4.0], [0.0, 4.0]);
        g.splat(100.0, 100.0);
        g.splat(-5.0, 2.0);
        assert_eq!(g.max_count(), 0);
    }

    #[test]
    fn bucket_centres_are_inside_the_bounds_and_near_the_point() {
        let mut g = DensityGrid::new(8, 8, [0.0, 16.0], [0.0, 16.0]);
        g.splat(10.0, 6.0);
        let centres: Vec<(f64, f64)> = g.buckets(4).into_iter().flatten().collect();
        assert_eq!(centres.len(), 1);
        let (x, y) = centres[0];
        assert!((0.0..=16.0).contains(&x) && (0.0..=16.0).contains(&y));
        // a bin is 2 world units wide here; the centre stays within one bin.
        assert!((x - 10.0).abs() <= 2.0 && (y - 6.0).abs() <= 2.0);
    }
}
