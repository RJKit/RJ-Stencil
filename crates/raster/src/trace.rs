//! Raster → closed cut contours. Our own pipeline, in pixel space:
//!
//! 1. foreground mask: luminance (alpha composited on white) after an optional high-pass
//!    (edge) and low-pass (blur) filter, under `threshold`; or, in colour-range mode,
//!    opaque pixels whose hue falls in a range;
//! 2. despeckle: foreground islands and background pinholes smaller than `despeckle`
//!    pixels are dropped; outer-edge mode also fills every hole;
//! 3. boundary following along pixel edges with the foreground on the right, turning
//!    right first at diagonal touches (foreground is 4-connected, the same rule the
//!    despeckle labelling uses), so every contour closes;
//! 4. corner-preserving lattice smoothing (when `smoothing > 0`) followed by collinear
//!    and Douglas–Peucker simplification at `smoothing` pixels;
//! 5. [`contour_path`] keeps vertices that turn at least `corner_threshold` degrees as
//!    corners and rounds the rest with quadratic curves whose deviation from the
//!    vertex is bounded so long straight edges do not bow.
//!
//! Orientation: with y down (document coordinates), outer contours have positive
//! shoelace area and holes negative.

use craft_raster_codecs::common::Pixels as RgbaImage;
use serde::{Deserialize, Serialize};
use stencilcraft_geom::{BezPath, Point};

use crate::{RasterError, bad};

/// Most boundary edges one trace may follow; more is an error asking for despeckle/blur.
const MAX_EDGES: usize = 8_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TraceMode {
    /// Every boundary: outlines and the holes inside them.
    #[default]
    AllEdges,
    /// Outlines only; holes are filled.
    OuterEdge,
    /// Every boundary, and the traced pixels are removed from the image.
    Detach,
}

/// Select foreground by colour instead of brightness.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColourRange {
    /// Hue range in degrees (0–360); `hue_min > hue_max` wraps through red.
    pub hue_min: f64,
    pub hue_max: f64,
    /// Minimum HSV saturation, percent (0–100), so greys are not matched by hue noise.
    #[serde(default)]
    pub min_saturation: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TraceOptions {
    /// Percent of white (0–100): darker pixels are foreground.
    pub threshold: f64,
    /// Islands and pinholes below this area (pixels) are removed.
    pub despeckle: u32,
    /// Low-pass (blur) radius in pixels, 0–50.
    pub low_pass: f64,
    /// High-pass (edge) radius in pixels, 0–50; 0 is off.
    pub high_pass: f64,
    /// Colour-range mode; brightness threshold and filters are ignored when set.
    pub colour_range: Option<ColourRange>,
    /// Simplification tolerance in pixels, 0–50 (0 keeps the pixel staircase).
    pub smoothing: f64,
    /// Vertices turning at least this many degrees (0–180) stay sharp corners.
    pub corner_threshold: f64,
    pub mode: TraceMode,
    /// Trace the opaque area (alpha at least half) whatever its colour: Silhouette's PNG
    /// Autotrace. Brightness, filters and colour range are ignored when set.
    pub alpha: bool,
}

impl Default for TraceOptions {
    fn default() -> Self {
        Self {
            threshold: 50.0,
            despeckle: 4,
            low_pass: 0.0,
            high_pass: 0.0,
            colour_range: None,
            smoothing: 1.0,
            corner_threshold: 60.0,
            mode: TraceMode::AllEdges,
            alpha: false,
        }
    }
}

impl TraceOptions {
    pub fn validate(&self) -> Result<(), RasterError> {
        let ranges = [
            (self.threshold, 0.0, 100.0, "threshold"),
            (self.low_pass, 0.0, 50.0, "low_pass"),
            (self.high_pass, 0.0, 50.0, "high_pass"),
            (self.smoothing, 0.0, 50.0, "smoothing"),
            (self.corner_threshold, 0.0, 180.0, "corner_threshold"),
        ];
        let colour = self.colour_range.map_or([None; 3], |r| {
            [
                Some((r.hue_min, 0.0, 360.0, "hue_min")),
                Some((r.hue_max, 0.0, 360.0, "hue_max")),
                Some((r.min_saturation, 0.0, 100.0, "min_saturation")),
            ]
        });
        for (value, lo, hi, name) in ranges.into_iter().chain(colour.into_iter().flatten()) {
            if !(value.is_finite() && (lo..=hi).contains(&value)) {
                return Err(bad(format!("trace: {name} {value} is outside {lo}–{hi}")));
            }
        }
        Ok(())
    }
}

/// One closed contour in pixel coordinates (start point not repeated).
#[derive(Debug, Clone, PartialEq)]
pub struct Contour {
    pub points: Vec<Point>,
    pub hole: bool,
}

#[derive(Debug, Clone)]
pub struct TraceOutput {
    pub contours: Vec<Contour>,
    /// Detach mode: the image with the traced pixels made transparent.
    pub detached: Option<RgbaImage>,
}

/// The pixels a trace with `options` would take (row-major, `true` = traced): the
/// foreground after filtering and despeckle, with holes filled in outer-edge mode. A live
/// preview paints this.
pub fn trace_mask(pixels: &RgbaImage, options: &TraceOptions) -> Result<Vec<bool>, RasterError> {
    options.validate()?;
    let (w, h) = (pixels.width() as usize, pixels.height() as usize);
    let mut mask = foreground(pixels, options);
    if w > 0 && h > 0 {
        despeckle(
            &mut mask,
            w,
            h,
            options.despeckle as usize,
            options.mode == TraceMode::OuterEdge,
        );
    }
    Ok(mask)
}

/// Whether any pixel of `pixels` is less than fully opaque.
pub fn has_transparency(pixels: &RgbaImage) -> bool {
    pixels.pixels().any(|p| p[3] < 255)
}

pub fn trace(pixels: &RgbaImage, options: &TraceOptions) -> Result<TraceOutput, RasterError> {
    options.validate()?;
    let (w, h) = (pixels.width() as usize, pixels.height() as usize);
    if w == 0 || h == 0 {
        return Ok(TraceOutput {
            contours: Vec::new(),
            detached: None,
        });
    }
    let mask = trace_mask(pixels, options)?;
    let detached = (options.mode == TraceMode::Detach).then(|| {
        let mut out = pixels.clone();
        for (pixel, &fg) in out.pixels_mut().zip(&mask) {
            if fg {
                pixel[3] = 0;
            }
        }
        out
    });
    let contours = follow_boundaries(&mask, w, h)?
        .into_iter()
        .filter_map(|points| {
            let area = stencilcraft_geom::signed_area(&points);
            let mut simplified = simplify(points.clone(), options.smoothing);
            // A contour only a few pixels across can collapse or self-cross under the tolerance;
            // keep its exact pixel outline rather than lose, flip, or twist it.
            let kept = stencilcraft_geom::signed_area(&simplified);
            if kept * area <= 0.0
                || kept.abs() < area.abs() * 0.5
                || (options.smoothing > 0.0 && has_strict_self_intersection(&simplified))
            {
                simplified = simplify(points, 0.0);
            }
            (simplified.len() >= 3).then_some(Contour {
                hole: area < 0.0,
                points: simplified,
            })
        })
        .collect();
    Ok(TraceOutput { contours, detached })
}

fn foreground(pixels: &RgbaImage, options: &TraceOptions) -> Vec<bool> {
    if options.alpha {
        return pixels.pixels().map(|p| p[3] >= 128).collect();
    }
    if let Some(range) = options.colour_range {
        return pixels
            .pixels()
            .map(|p| {
                let (hue, saturation) = hue_saturation(p[0], p[1], p[2]);
                let in_hue = if range.hue_min <= range.hue_max {
                    (range.hue_min..=range.hue_max).contains(&hue)
                } else {
                    hue >= range.hue_min || hue <= range.hue_max
                };
                p[3] >= 128
                    && saturation > 0.0
                    && saturation * 100.0 >= range.min_saturation
                    && in_hue
            })
            .collect();
    }
    let (w, h) = (pixels.width() as usize, pixels.height() as usize);
    let mut lum: Vec<f32> = pixels
        .pixels()
        .map(|p| {
            let y = (0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]))
                / 255.0;
            let a = f32::from(p[3]) / 255.0;
            y * a + (1.0 - a)
        })
        .collect();
    let radius = |r: f64| r.round() as usize;
    if radius(options.high_pass) > 0 {
        let low = blur(&lum, w, h, radius(options.high_pass));
        for (value, low) in lum.iter_mut().zip(low) {
            *value = (0.5 + *value - low).clamp(0.0, 1.0);
        }
    }
    if radius(options.low_pass) > 0 {
        lum = blur(&lum, w, h, radius(options.low_pass));
    }
    let threshold = (options.threshold / 100.0) as f32;
    lum.into_iter().map(|value| value < threshold).collect()
}

fn hue_saturation(r: u8, g: u8, b: u8) -> (f64, f64) {
    let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    if delta <= 0.0 {
        return (0.0, 0.0);
    }
    let hue = if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    (hue, delta / max)
}

/// Two separable box-blur passes (close to a Gaussian), edges clamped.
fn blur(values: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut out = values.to_vec();
    for _ in 0..2 {
        out = box_pass(&out, w, h, radius, 1, w);
        out = box_pass(&out, h, w, radius, w, 1);
    }
    out
}

/// Box filter along lines of `len` samples spaced `step`, lines `line_step` apart.
fn box_pass(
    values: &[f32],
    len: usize,
    lines: usize,
    radius: usize,
    step: usize,
    line_step: usize,
) -> Vec<f32> {
    let mut out = vec![0.0; values.len()];
    let at = |line: usize, i: isize| -> f32 {
        let i = i.clamp(0, len as isize - 1) as usize;
        values
            .get(line * line_step + i * step)
            .copied()
            .unwrap_or(1.0)
    };
    let r = radius as isize;
    let width = (2 * r + 1) as f32;
    for line in 0..lines {
        let mut sum: f32 = (-r..=r).map(|i| at(line, i)).sum();
        for i in 0..len as isize {
            if let Some(slot) = out.get_mut(line * line_step + i as usize * step) {
                *slot = sum / width;
            }
            sum += at(line, i + r + 1) - at(line, i - r);
        }
    }
    out
}

/// Remove 4-connected regions below `min_area`: foreground islands become background
/// and enclosed background pinholes become foreground. `fill_holes` fills every
/// enclosed background region.
fn despeckle(mask: &mut [bool], w: usize, h: usize, min_area: usize, fill_holes: bool) {
    let mut seen = vec![false; mask.len()];
    let mut region = Vec::new();
    let mut stack = Vec::new();
    for start in 0..mask.len() {
        if seen[start] {
            continue;
        }
        let value = mask[start];
        let mut touches_border = false;
        region.clear();
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            region.push(i);
            let (x, y) = (i % w, i / w);
            touches_border |= x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let neighbours = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then(|| i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then(|| i + w),
            ];
            for n in neighbours.into_iter().flatten() {
                if !seen[n] && mask[n] == value {
                    seen[n] = true;
                    stack.push(n);
                }
            }
        }
        let small = region.len() < min_area;
        let flip = if value {
            small
        } else {
            !touches_border && (small || fill_holes)
        };
        if flip {
            for &i in &region {
                mask[i] = !value;
            }
        }
    }
}

/// Pixel-edge boundaries of the mask as closed vertex loops (start not repeated).
fn follow_boundaries(mask: &[bool], w: usize, h: usize) -> Result<Vec<Vec<Point>>, RasterError> {
    let fg = |x: isize, y: isize| -> bool {
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && mask[y as usize * w + x as usize]
    };
    let gw = w + 1;
    // Outgoing edge directions per lattice vertex: bit 0 east, 1 south, 2 west, 3 north.
    let mut edges = vec![0_u8; gw * (h + 1)];
    let mut total = 0_usize;
    for y in 0..h as isize {
        for x in 0..w as isize {
            if !fg(x, y) {
                continue;
            }
            let (ux, uy) = (x as usize, y as usize);
            for (open, vertex, dir) in [
                (!fg(x, y - 1), uy * gw + ux, 0),
                (!fg(x + 1, y), uy * gw + ux + 1, 1),
                (!fg(x, y + 1), (uy + 1) * gw + ux + 1, 2),
                (!fg(x - 1, y), (uy + 1) * gw + ux, 3),
            ] {
                if open {
                    edges[vertex] |= 1 << dir;
                    total += 1;
                }
            }
            if total > MAX_EDGES {
                return Err(bad(
                    "trace: the image is too detailed (over 8 million boundary edges); raise despeckle or blur",
                ));
            }
        }
    }
    let step = |vertex: usize, dir: u8| -> usize {
        match dir {
            0 => vertex + 1,
            1 => vertex + gw,
            2 => vertex - 1,
            _ => vertex - gw,
        }
    };
    // Each edge has exactly one successor (turn right first, then straight, then left;
    // at a diagonal touch the two arrivals turn to different exits), so walking from
    // any edge returns to it. `remaining` marks edges not yet on a contour.
    let mut remaining = edges.clone();
    let mut contours = Vec::new();
    for start in 0..edges.len() {
        while remaining[start] != 0 {
            let start_dir = remaining[start].trailing_zeros() as u8;
            let (mut vertex, mut dir) = (start, start_dir);
            let mut points = Vec::new();
            loop {
                points.push(Point::new((vertex % gw) as f64, (vertex / gw) as f64));
                remaining[vertex] &= !(1 << dir);
                vertex = step(vertex, dir);
                let Some(next) = [1_u8, 0, 3]
                    .iter()
                    .map(|t| (dir + t) % 4)
                    .find(|d| edges[vertex] & (1 << d) != 0)
                else {
                    return Err(bad("trace: an open boundary (internal error)"));
                };
                if vertex == start && next == start_dir {
                    break;
                }
                dir = next;
                if points.len() > total {
                    return Err(bad("trace: a boundary did not close (internal error)"));
                }
            }
            contours.push(points);
        }
    }
    Ok(contours)
}

/// Passes of box-clamped Taubin smoothing applied to pixel staircases before simplification.
const RELAX_PASSES: usize = 8;
const TAUBIN_LAMBDA: f64 = 0.5;
const TAUBIN_MU: f64 = -0.52;
/// Maximum coordinate displacement from the original pixel lattice point (pixels).
const MAX_RELAX_DRIFT_PX: f64 = 0.5;

/// Return `true` when `step_dir` repeats for at least `min_steps` consecutive edges from `idx`
/// moving backwards (`back = true`) or forwards (`back = false`).
fn has_straight_run(
    points: &[Point],
    idx: usize,
    step_dir: stencilcraft_geom::Vec2,
    back: bool,
    min_steps: usize,
) -> bool {
    let n = points.len();
    if n <= min_steps {
        return false;
    }
    for k in 1..min_steps {
        let (a, b) = if back {
            ((idx + n - k - 1) % n, (idx + n - k) % n)
        } else {
            ((idx + k) % n, (idx + k + 1) % n)
        };
        if (points[b] - points[a]) != step_dir {
            return false;
        }
    }
    true
}

/// Smooth pixel-lattice staircases with box-clamped Taubin passes while locking true
/// axis-aligned corners (90-degree turns flanked by straight runs of at least 3 px on each side).
fn relax_lattice(points: &[Point]) -> Vec<Point> {
    let n = points.len();
    if n < 8 {
        return points.to_vec();
    }
    let mut locked = vec![false; n];
    for i in 0..n {
        let d1 = points[i] - points[(i + n - 1) % n];
        let d2 = points[(i + 1) % n] - points[i];
        if d1.cross(d2) != 0.0
            && has_straight_run(points, i, d1, true, 3)
            && has_straight_run(points, i, d2, false, 3)
        {
            locked[i] = true;
        }
    }
    let mut cur = points.to_vec();
    let mut next = cur.clone();
    for _ in 0..RELAX_PASSES {
        for factor in [TAUBIN_LAMBDA, TAUBIN_MU] {
            for i in 0..n {
                if locked[i] {
                    next[i] = cur[i];
                    continue;
                }
                let prev = cur[(i + n - 1) % n];
                let curr = cur[i];
                let after = cur[(i + 1) % n];
                let lap_x = 0.5 * (prev.x + after.x) - curr.x;
                let lap_y = 0.5 * (prev.y + after.y) - curr.y;
                let orig = points[i];
                let x = (curr.x + factor * lap_x)
                    .clamp(orig.x - MAX_RELAX_DRIFT_PX, orig.x + MAX_RELAX_DRIFT_PX);
                let y = (curr.y + factor * lap_y)
                    .clamp(orig.y - MAX_RELAX_DRIFT_PX, orig.y + MAX_RELAX_DRIFT_PX);
                next[i] = Point::new(x, y);
            }
            std::mem::swap(&mut cur, &mut next);
        }
    }
    cur
}

/// Relax staircases when `tolerance > 0`, drop collinear vertices, then Douglas–Peucker on the
/// closed loop.
fn simplify(points: Vec<Point>, tolerance: f64) -> Vec<Point> {
    let points = if tolerance > 0.0 {
        relax_lattice(&points)
    } else {
        points
    };
    let n = points.len();
    let mut corners: Vec<Point> = (0..n)
        .filter_map(|i| {
            let prev = points[(i + n - 1) % n];
            let cur = points[i];
            let next = points[(i + 1) % n];
            let cross = (cur - prev).cross(next - cur);
            (cross.abs() > 1e-9).then_some(cur)
        })
        .collect();
    if tolerance <= 0.0 || corners.len() <= 4 {
        return corners;
    }
    // Two-pass farthest-point split picks true diameter endpoints instead of the scan start.
    let far1 = (0..corners.len())
        .max_by(|&a, &b| {
            let da = corners[a].distance_squared(corners[0]);
            let db = corners[b].distance_squared(corners[0]);
            da.total_cmp(&db)
        })
        .unwrap_or(0);
    let far2 = (0..corners.len())
        .max_by(|&a, &b| {
            let da = corners[a].distance_squared(corners[far1]);
            let db = corners[b].distance_squared(corners[far1]);
            da.total_cmp(&db)
        })
        .unwrap_or(0);
    corners.rotate_left(far1);
    let corner_count = corners.len();
    let mut far = (far2 + corner_count - far1) % corner_count;
    if far == 0 {
        far = corner_count / 2;
    }
    corners.push(corners[0]);
    let mut keep = vec![false; corners.len()];
    keep[0] = true;
    keep[far] = true;
    let last = corners.len() - 1;
    keep[last] = true;
    let mut stack = vec![(0, far), (far, last)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (corners[a], corners[b]);
        let (mut worst, mut worst_d) = (a, 0.0);
        for (i, p) in corners.iter().enumerate().take(b).skip(a + 1) {
            let d = segment_distance(*p, pa, pb);
            if d > worst_d {
                worst = i;
                worst_d = d;
            }
        }
        if worst_d > tolerance {
            keep[worst] = true;
            stack.push((a, worst));
            stack.push((worst, b));
        }
    }
    corners.pop();
    corners
        .into_iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(p))
        .collect()
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    if len2 <= 0.0 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

const CROSS_EPS: f64 = 1e-9;

fn opposite_signs(a: f64, b: f64) -> bool {
    (a > CROSS_EPS && b < -CROSS_EPS) || (a < -CROSS_EPS && b > CROSS_EPS)
}

fn segments_strictly_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    let ab = b - a;
    let o1 = ab.cross(c - a);
    let o2 = ab.cross(d - a);
    if !opposite_signs(o1, o2) {
        return false;
    }
    let cd = d - c;
    let o3 = cd.cross(a - c);
    let o4 = cd.cross(b - c);
    opposite_signs(o3, o4)
}

#[derive(Clone, Copy)]
struct EdgeBox {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    edge: usize,
}

impl EdgeBox {
    fn from_edge(a: Point, b: Point, edge: usize) -> Self {
        Self {
            x0: a.x.min(b.x),
            x1: a.x.max(b.x),
            y0: a.y.min(b.y),
            y1: a.y.max(b.y),
            edge,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    fn cx(self) -> f64 {
        self.x0 + 0.5 * (self.x1 - self.x0)
    }

    fn cy(self) -> f64 {
        self.y0 + 0.5 * (self.y1 - self.y0)
    }
}

struct BvhNode {
    bounds: EdgeBox,
    start: usize,
    count: usize,
    left: usize,
    right: usize,
}

const BVH_LEAF_SIZE: usize = 8;

fn union_bounds(edges: &[EdgeBox]) -> EdgeBox {
    let mut x0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y0 = f64::INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for e in edges {
        x0 = x0.min(e.x0);
        x1 = x1.max(e.x1);
        y0 = y0.min(e.y0);
        y1 = y1.max(e.y1);
    }
    EdgeBox {
        x0,
        x1,
        y0,
        y1,
        edge: 0,
    }
}

fn build_bvh(edges: &mut [EdgeBox], start: usize, nodes: &mut Vec<BvhNode>) -> usize {
    let bounds = union_bounds(edges);
    let node_idx = nodes.len();
    nodes.push(BvhNode {
        bounds,
        start,
        count: 0,
        left: 0,
        right: 0,
    });
    if edges.len() <= BVH_LEAF_SIZE {
        nodes[node_idx].count = edges.len();
        return node_idx;
    }
    let (mut cx0, mut cx1) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut cy0, mut cy1) = (f64::INFINITY, f64::NEG_INFINITY);
    for e in edges.iter() {
        let (cx, cy) = (e.cx(), e.cy());
        cx0 = cx0.min(cx);
        cx1 = cx1.max(cx);
        cy0 = cy0.min(cy);
        cy1 = cy1.max(cy);
    }
    let mid = edges.len() / 2;
    if (cx1 - cx0) >= (cy1 - cy0) {
        edges.select_nth_unstable_by(mid, |a, b| a.cx().total_cmp(&b.cx()));
    } else {
        edges.select_nth_unstable_by(mid, |a, b| a.cy().total_cmp(&b.cy()));
    }
    let (left_edges, right_edges) = edges.split_at_mut(mid);
    let left = build_bvh(left_edges, start, nodes);
    let right = build_bvh(right_edges, start + mid, nodes);
    nodes[node_idx].left = left;
    nodes[node_idx].right = right;
    node_idx
}

/// Return `true` if any two non-adjacent edges of the closed polygon strictly cross.
fn has_strict_self_intersection(points: &[Point]) -> bool {
    let n = points.len();
    if n < 4 || points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return false;
    }
    let mut edges: Vec<EdgeBox> = (0..n)
        .map(|i| EdgeBox::from_edge(points[i], points[(i + 1) % n], i))
        .collect();
    let mut nodes = Vec::with_capacity((2 * n) / BVH_LEAF_SIZE + 1);
    let root = build_bvh(&mut edges, 0, &mut nodes);
    let mut stack = Vec::with_capacity(64);
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % n];
        let query = EdgeBox::from_edge(a, b, i);
        stack.clear();
        stack.push(root);
        while let Some(node_idx) = stack.pop() {
            let node = &nodes[node_idx];
            if !node.bounds.overlaps(query) {
                continue;
            }
            if node.count > 0 {
                for &other in &edges[node.start..node.start + node.count] {
                    let j = other.edge;
                    if j <= i || !query.overlaps(other) {
                        continue;
                    }
                    if (i + 1) % n == j || (j + 1) % n == i {
                        continue;
                    }
                    let c = points[j];
                    let d = points[(j + 1) % n];
                    if segments_strictly_cross(a, b, c, d) {
                        return true;
                    }
                }
            } else {
                stack.push(node.left);
                stack.push(node.right);
            }
        }
    }
    false
}

/// Maximum distance (in pixels) that a rounded non-corner vertex may pull away from the
/// simplified contour vertex. Smooth curves naturally stay below this at edge midpoints,
/// while long straight polygon sides meeting at moderate angles (below `corner_threshold`)
/// stay straight instead of bowing deeply across the shape.
const MAX_ROUND_DEV_PX: f64 = 1.0;

/// A contour as a closed path through `map` (pixel → document), with corners kept
/// sharp and gentler vertices rounded by quadratic curves whose deviation from the
/// vertex is bounded by [`MAX_ROUND_DEV_PX`] so long straight edges do not bow.
pub fn contour_path(
    contour: &Contour,
    corner_threshold: f64,
    map: impl Fn(Point) -> Point,
) -> BezPath {
    let p = &contour.points;
    let n = p.len();
    let mut path = BezPath::new();
    if n < 3 {
        return path;
    }
    let info: Vec<(bool, f64, f64)> = (0..n)
        .map(|i| {
            let a = p[i] - p[(i + n - 1) % n];
            let b = p[(i + 1) % n] - p[i];
            let la = a.hypot();
            let lb = b.hypot();
            if !(la.is_finite() && lb.is_finite()) || la <= 1e-12 || lb <= 1e-12 {
                return (true, 0.0, 0.0);
            }
            let turn_rad = a.cross(b).atan2(a.dot(b)).abs();
            let sharp = !turn_rad.is_finite() || turn_rad.to_degrees() >= corner_threshold;
            if sharp {
                (true, 0.0, 0.0)
            } else {
                let sin_half = (turn_rad * 0.5).sin();
                let d_cap = if sin_half > 1e-6 {
                    2.0 * MAX_ROUND_DEV_PX / sin_half
                } else {
                    f64::INFINITY
                };
                (false, (0.5 * la).min(d_cap), (0.5 * lb).min(d_cap))
            }
        })
        .collect();
    if info.iter().all(|(sharp, _, _)| *sharp) {
        path.move_to(map(p[0]));
        for q in &p[1..] {
            path.line_to(map(*q));
        }
        path.close_path();
        return path;
    }
    let pt_before = |i: usize, d: f64| -> Point {
        let prev = p[(i + n - 1) % n];
        let cur = p[i];
        let v = cur - prev;
        let len = v.hypot();
        if len <= 1e-12 || d <= 0.0 {
            cur
        } else {
            cur - v * (d / len)
        }
    };
    let pt_after = |i: usize, d: f64| -> Point {
        let cur = p[i];
        let next = p[(i + 1) % n];
        let v = next - cur;
        let len = v.hypot();
        if len <= 1e-12 || d <= 0.0 {
            cur
        } else {
            cur + v * (d / len)
        }
    };
    let start_px = if info[n - 1].0 {
        p[n - 1]
    } else {
        pt_after(n - 1, info[n - 1].2)
    };
    path.move_to(map(start_px));
    let mut cur_px = start_px;
    for (i, &(sharp, d_in, d_out)) in info.iter().enumerate() {
        if sharp {
            if p[i].distance(cur_px) > 1e-9 {
                path.line_to(map(p[i]));
            }
            cur_px = p[i];
        } else {
            let p_in = pt_before(i, d_in);
            let p_out = pt_after(i, d_out);
            if p_in.distance(cur_px) > 1e-9 {
                path.line_to(map(p_in));
            }
            path.quad_to(map(p[i]), map(p_out));
            cur_px = p_out;
        }
    }
    if start_px.distance(cur_px) > 1e-9 {
        path.line_to(map(start_px));
    }
    path.close_path();
    path
}

#[cfg(test)]
mod tests {

    #[test]
    fn alpha_trace_follows_the_opaque_area_whatever_its_colour() {
        // A white square (invisible to a brightness trace) on a transparent background.
        let mut img = RgbaImage::from_pixel(20, 20, Pixel([255, 255, 255, 0]));
        for y in 5..15 {
            for x in 5..15 {
                img.put_pixel(x, y, Pixel([255, 255, 255, 255]));
            }
        }
        assert!(has_transparency(&img));
        let brightness = trace(&img, &TraceOptions::default()).unwrap();
        assert!(brightness.contours.is_empty());
        let alpha = trace(
            &img,
            &TraceOptions {
                alpha: true,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(alpha.contours.len(), 1);
        let area = stencilcraft_geom::signed_area(&alpha.contours[0].points).abs();
        assert!((area - 100.0).abs() < 1.0, "{area}");
        assert!(!has_transparency(&RgbaImage::from_pixel(
            2,
            2,
            Pixel([0, 0, 0, 255])
        )));
    }

    use super::*;
    use craft_raster_codecs::common::Pixel;

    const BLACK: Pixel<u8> = Pixel([0, 0, 0, 255]);
    const WHITE: Pixel<u8> = Pixel([255, 255, 255, 255]);

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> bool) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| if f(x, y) { BLACK } else { WHITE })
    }

    fn near(p: Point, x: f64, y: f64) -> bool {
        (p.x - x).abs() <= 1.0 && (p.y - y).abs() <= 1.0
    }

    #[test]
    fn filled_square_is_one_contour_with_four_corners() {
        let img = image(40, 40, |x, y| {
            (10..30).contains(&x) && (10..30).contains(&y)
        });
        let out = trace(&img, &TraceOptions::default()).unwrap();
        assert_eq!(out.contours.len(), 1);
        let c = &out.contours[0];
        assert!(!c.hole);
        assert_eq!(c.points.len(), 4, "{:?}", c.points);
        for (x, y) in [(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)] {
            assert!(
                c.points.iter().any(|p| near(*p, x, y)),
                "corner {x},{y}: {:?}",
                c.points
            );
        }
        assert!(
            stencilcraft_geom::signed_area(&c.points) > 0.0,
            "outer is positive"
        );
        let path = contour_path(c, 60.0, |p| p);
        assert_eq!(
            stencilcraft_geom::path_to_polylines(&path, 4)[0]
                .points
                .len(),
            4
        );
    }

    #[test]
    fn ring_gives_outer_and_hole_and_outer_mode_drops_the_hole() {
        let ring = |x: u32, y: u32| {
            let d = (x as f64 - 20.0).hypot(y as f64 - 20.0);
            (8.0..16.0).contains(&d)
        };
        let img = image(40, 40, ring);
        let out = trace(&img, &TraceOptions::default()).unwrap();
        assert_eq!(out.contours.len(), 2);
        assert_eq!(out.contours.iter().filter(|c| c.hole).count(), 1);
        let outer = trace(
            &img,
            &TraceOptions {
                mode: TraceMode::OuterEdge,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(outer.contours.len(), 1);
        assert!(!outer.contours[0].hole);
        // A smooth ring is rounded, not left as a staircase.
        let path = contour_path(&out.contours[0], 60.0, |p| p);
        assert!(
            path.elements()
                .iter()
                .any(|e| matches!(e, kurbo::PathEl::QuadTo(..)))
        );
    }

    #[test]
    fn despeckle_removes_noise_and_pinholes() {
        let img = image(40, 40, |x, y| {
            let square = (10..30).contains(&x) && (10..30).contains(&y);
            let pinhole = x == 20 && y == 20;
            let speck = (x == 2 && y == 2) || (x == 35 && (35..37).contains(&y));
            (square && !pinhole) || speck
        });
        let noisy = trace(
            &img,
            &TraceOptions {
                despeckle: 0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(noisy.contours.len(), 4);
        let clean = trace(
            &img,
            &TraceOptions {
                despeckle: 3,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(clean.contours.len(), 1);
    }

    #[test]
    fn diagonal_touching_pixels_close_separately() {
        let img = image(4, 4, |x, y| (x, y) == (1, 1) || (x, y) == (2, 2));
        let out = trace(
            &img,
            &TraceOptions {
                despeckle: 0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(out.contours.len(), 2);
        assert!(out.contours.iter().all(|c| c.points.len() == 4 && !c.hole));
        // And the inverse: a background saddle inside foreground.
        let img = image(4, 4, |x, y| !((x, y) == (1, 1) || (x, y) == (2, 2)));
        let out = trace(
            &img,
            &TraceOptions {
                despeckle: 0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(out.contours.iter().filter(|c| c.hole).count(), 1);
    }

    #[test]
    fn threshold_colour_range_filters_and_detach() {
        let grey = RgbaImage::from_pixel(5, 5, Pixel([100, 100, 100, 255]));
        let at = |t: f64| {
            trace(
                &grey,
                &TraceOptions {
                    threshold: t,
                    ..TraceOptions::default()
                },
            )
            .unwrap()
            .contours
            .len()
        };
        assert_eq!(at(30.0), 0);
        assert_eq!(at(50.0), 1);
        // Red square on blue: only the red is in the 340–20 hue range.
        let img = RgbaImage::from_fn(20, 20, |x, y| {
            if (5..15).contains(&x) && (5..15).contains(&y) {
                Pixel([220, 10, 10, 255])
            } else {
                Pixel([10, 10, 220, 255])
            }
        });
        let range = ColourRange {
            hue_min: 340.0,
            hue_max: 20.0,
            min_saturation: 50.0,
        };
        let out = trace(
            &img,
            &TraceOptions {
                colour_range: Some(range),
                mode: TraceMode::Detach,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(out.contours.len(), 1);
        let detached = out.detached.unwrap();
        assert_eq!(detached.get_pixel(10, 10)[3], 0);
        assert_eq!(detached.get_pixel(0, 0)[3], 255);
        // High-pass keeps edges of a large dark area, so the result is a band: outer + hole.
        let big = image(60, 60, |x, y| {
            (10..50).contains(&x) && (10..50).contains(&y)
        });
        let edges = trace(
            &big,
            &TraceOptions {
                high_pass: 3.0,
                threshold: 45.0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert!(
            edges.contours.iter().any(|c| c.hole),
            "{}",
            edges.contours.len()
        );
        let blurred = trace(
            &big,
            &TraceOptions {
                low_pass: 4.0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(blurred.contours.len(), 1);
        assert!(
            TraceOptions {
                threshold: 101.0,
                ..TraceOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            TraceOptions {
                smoothing: f64::NAN,
                ..TraceOptions::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn full_and_empty_images_are_fine() {
        assert!(
            trace(&image(3, 3, |_, _| false), &TraceOptions::default())
                .unwrap()
                .contours
                .is_empty()
        );
        let all = trace(&image(3, 3, |_, _| true), &TraceOptions::default()).unwrap();
        assert_eq!(all.contours.len(), 1);
    }

    fn aa_image(w: u32, h: u32, inside: impl Fn(f64, f64) -> bool) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let mut hits = 0_u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    if inside(
                        f64::from(x) + (f64::from(sx) + 0.5) / 4.0,
                        f64::from(y) + (f64::from(sy) + 0.5) / 4.0,
                    ) {
                        hits += 1;
                    }
                }
            }
            let v = (255 - hits * 255 / 16) as u8;
            Pixel([v, v, v, 255])
        })
    }

    fn sharp_corner_count(points: &[Point], threshold_deg: f64) -> usize {
        let n = points.len();
        (0..n)
            .filter(|&i| {
                let a = points[i] - points[(i + n - 1) % n];
                let b = points[(i + 1) % n] - points[i];
                a.cross(b).atan2(a.dot(b)).abs().to_degrees() >= threshold_deg
            })
            .count()
    }

    fn star_inside(x: f64, y: f64) -> bool {
        let (cx, cy) = (x - 100.0, y - 100.0);
        let r = cx.hypot(cy);
        let ang = cy.atan2(cx) + std::f64::consts::FRAC_PI_2;
        let sector = 2.0 * std::f64::consts::PI / 5.0;
        let mut a = ang.rem_euclid(sector);
        if a > sector / 2.0 {
            a = sector - a;
        }
        let (outer, inner) = (80.0_f64, 32.0_f64);
        let (x1, y1) = (outer, 0.0);
        let (x2, y2) = (inner * (sector / 2.0).cos(), inner * (sector / 2.0).sin());
        let (px, py) = (r * a.cos(), r * a.sin());
        (x2 - x1) * (py - y1) - (y2 - y1) * (px - x1) >= 0.0
    }

    #[test]
    fn circle_has_no_staircase_spikes_at_high_quality() {
        let circles = [
            (
                "r60",
                aa_image(200, 200, |x, y| (x - 100.0).hypot(y - 100.0) <= 60.0),
            ),
            (
                "r180",
                aa_image(400, 400, |x, y| (x - 200.0).hypot(y - 200.0) <= 180.0),
            ),
        ];
        for (name, img) in &circles {
            for smoothing in [1.0, 0.5, 0.25] {
                let out = trace(
                    img,
                    &TraceOptions {
                        smoothing,
                        ..TraceOptions::default()
                    },
                )
                .unwrap();
                assert_eq!(out.contours.len(), 1, "{name} smoothing={smoothing}");
                let contour = &out.contours[0];
                let sharp = sharp_corner_count(&contour.points, 60.0);
                assert_eq!(
                    sharp, 0,
                    "{name} smoothing={smoothing} produced {sharp} sharp corners"
                );
                let path = contour_path(contour, 60.0, |p| p);
                let quads = path
                    .elements()
                    .iter()
                    .filter(|e| matches!(e, kurbo::PathEl::QuadTo(..)))
                    .count();
                let lines = path
                    .elements()
                    .iter()
                    .filter(|e| matches!(e, kurbo::PathEl::LineTo(..)))
                    .count();
                assert!(quads > 0, "{name} smoothing={smoothing} expected QuadTo");
                assert_eq!(
                    lines, 0,
                    "{name} smoothing={smoothing} expected no LineTo, got {lines}"
                );
            }
        }
    }

    #[test]
    fn rotated_diamond_stays_four_sharp_corners_through_quality_four() {
        let diamond = aa_image(200, 200, |x, y| {
            (x - 100.0).abs() + (y - 100.0).abs() <= 70.0
        });
        for smoothing in [2.0, 1.5, 1.0, 0.5] {
            let out = trace(
                &diamond,
                &TraceOptions {
                    smoothing,
                    ..TraceOptions::default()
                },
            )
            .unwrap();
            assert_eq!(out.contours.len(), 1, "smoothing={smoothing}");
            let c = &out.contours[0];
            assert_eq!(c.points.len(), 4, "smoothing={smoothing}: {:?}", c.points);
            assert_eq!(
                sharp_corner_count(&c.points, 60.0),
                4,
                "smoothing={smoothing}: {:?}",
                c.points
            );
        }
    }

    #[test]
    fn zero_smoothing_still_keeps_pixel_staircase() {
        let diamond = image(40, 40, |x, y| {
            (x as i32 - 20).abs() + (y as i32 - 20).abs() <= 10
        });
        let out = trace(
            &diamond,
            &TraceOptions {
                smoothing: 0.0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(out.contours.len(), 1);
        let pts = &out.contours[0].points;
        assert!(
            pts.len() > 4,
            "expected staircase, got {} points",
            pts.len()
        );
        assert!(
            pts.iter()
                .all(|p| (p.x - p.x.round()).abs() < 1e-12 && (p.y - p.y.round()).abs() < 1e-12),
            "expected integer lattice coordinates: {pts:?}"
        );
    }

    #[test]
    fn five_point_star_stays_clean_at_high_quality() {
        let star = aa_image(200, 200, star_inside);
        let q3 = trace(
            &star,
            &TraceOptions {
                smoothing: 1.0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(q3.contours.len(), 1);
        let p3 = &q3.contours[0].points;
        assert!(p3.len() <= 20, "q3 verts={}", p3.len());
        assert_eq!(
            sharp_corner_count(p3, 60.0),
            10,
            "q3 sharp corners: {:?}",
            p3
        );

        let q4 = trace(
            &star,
            &TraceOptions {
                smoothing: 0.5,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert_eq!(q4.contours.len(), 1);
        let p4 = &q4.contours[0].points;
        assert!(p4.len() <= 60, "q4 verts={}", p4.len());
        let sharp4 = sharp_corner_count(p4, 60.0);
        assert!(sharp4 <= 12, "q4 sharp={sharp4}");
    }

    #[test]
    fn contour_path_does_not_bow_long_straight_edges() {
        let radius = 200.0;
        let points: Vec<Point> = (0..8)
            .map(|i| {
                let angle = f64::from(i) * std::f64::consts::FRAC_PI_4;
                Point::new(radius * angle.cos(), radius * angle.sin())
            })
            .collect();
        let contour = Contour {
            points: points.clone(),
            hole: false,
        };
        let path = contour_path(&contour, 60.0, |p| p);
        let polylines = stencilcraft_geom::path_to_polylines(&path, 8);
        assert_eq!(polylines.len(), 1);
        let sampled = &polylines[0].points;
        for vertex in &points {
            let min_dist = sampled
                .iter()
                .map(|p| p.distance(*vertex))
                .fold(f64::INFINITY, f64::min);
            assert!(
                min_dist <= 1.5,
                "octagon vertex {vertex:?} deviated by {min_dist:.2} px"
            );
        }
    }

    #[test]
    fn contour_path_handles_duplicate_vertices_without_degenerate_quads() {
        let contour = Contour {
            points: vec![
                Point::new(0.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(20.0, 5.0),
                Point::new(10.0, 15.0),
            ],
            hole: false,
        };
        let path = contour_path(&contour, 60.0, |p| p);
        assert!(path.elements().iter().all(|el| match el {
            kurbo::PathEl::QuadTo(c, p) => c.distance(*p) > 1e-12,
            _ => true,
        }));
    }

    #[test]
    fn self_crossing_simplified_contour_falls_back_to_noncrossing_outline() {
        let rows = ["#####.", ".##.##", "##..##", "#.#.#.", "###..#", "##.###"];
        let img = image(6, 6, |x, y| rows[y as usize].as_bytes()[x as usize] == b'#');
        let out = trace(
            &img,
            &TraceOptions {
                smoothing: 2.0,
                despeckle: 0,
                ..TraceOptions::default()
            },
        )
        .unwrap();
        assert!(!out.contours.is_empty());
        for contour in &out.contours {
            assert!(
                !has_strict_self_intersection(&contour.points),
                "traced contour self-intersects: {:?}",
                contour.points
            );
        }
    }

    #[test]
    fn self_intersection_2d_broad_phase_handles_tall_and_wide_combs() {
        let teeth = 500u32;
        let mut vertical = Vec::with_capacity((teeth * 4 + 4) as usize);
        vertical.push(Point::new(0.0, 0.0));
        vertical.push(Point::new(3.0, 0.0));
        for j in 1..=teeth {
            let y0 = f64::from((j - 1) * 6 + 3);
            let y1 = y0 + 3.0;
            let depth = f64::from(3 * (2 + j.trailing_zeros()));
            vertical.push(Point::new(3.0, y0));
            vertical.push(Point::new(3.0 + depth, y0));
            vertical.push(Point::new(3.0 + depth, y1));
            vertical.push(Point::new(3.0, y1));
        }
        let max_y = f64::from(teeth * 6 + 3);
        vertical.push(Point::new(3.0, max_y));
        vertical.push(Point::new(0.0, max_y));

        assert!(!has_strict_self_intersection(&vertical));

        let horizontal: Vec<Point> = vertical.iter().map(|p| Point::new(p.y, p.x)).collect();
        assert!(!has_strict_self_intersection(&horizontal));

        let mut crossing = vertical;
        crossing[3].y += 10.0;
        crossing[4].y += 10.0;
        assert!(has_strict_self_intersection(&crossing));
    }
}
