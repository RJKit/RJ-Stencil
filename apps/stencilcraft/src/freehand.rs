//! Freehand and Smooth Freehand drawing, following Silhouette Studio: the stroke follows the
//! pointer until release and closes when it ends on its start. Freehand keeps the stroke's
//! shape (dropping points that add nothing); Smooth Freehand simplifies it further and passes a
//! smooth curve through what is left, so it has no sharp angles.

use stencilcraft_geom::{BezPath, Point};

use crate::click_draw::{curve_through, polyline};

/// The most samples one stroke keeps, so a long scribble stays bounded.
pub const MAX_SAMPLES: usize = 20_000;

/// Simplification tolerance in screen pixels for freehand strokes.
pub const SIMPLIFY_PX: f64 = 0.75;

/// Auto-close radius in screen pixels when closing a freehand stroke on its start.
pub const AUTO_CLOSE_RADIUS_PX: f64 = 16.0;

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Auto-close readiness for a freehand stroke relative to its start point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseState {
    /// Auto-close is disabled or the stroke has not left its start yet.
    Inactive,
    /// The stroke has left its start and will close if it returns in range.
    Armed,
    /// Releasing now will close the stroke onto its start point.
    Ready,
}

/// Result of previewing a freehand stroke before release.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub path: BezPath,
    pub close_state: CloseState,
}

fn max_distance_from_first(points: &[Point], extra: Option<Point>) -> f64 {
    let Some(first) = points.first() else {
        return 0.0;
    };
    points
        .iter()
        .copied()
        .chain(extra)
        .map(|p| (p - *first).hypot())
        .filter(|d| d.is_finite())
        .fold(0.0_f64, f64::max)
}

fn point_at(points: &[Point], live_end: Option<Point>, index: usize) -> Option<Point> {
    if index < points.len() {
        points.get(index).copied()
    } else if index == points.len() {
        live_end
    } else {
        None
    }
}

fn trimmed_len_for_close(
    points: &[Point],
    live_end: Option<Point>,
    base_tolerance: f64,
    close_radius: f64,
    max_dist: f64,
) -> Option<usize> {
    let n = points.len() + usize::from(live_end.is_some());
    if close_radius <= 0.0 || n < 4 || max_dist <= close_radius * 0.25 {
        return None;
    }
    let first = point_at(points, live_end, 0)?;
    let last = point_at(points, live_end, n.checked_sub(1)?)?;
    if (last - first).hypot() > close_radius.min(max_dist * 0.5) {
        return None;
    }
    // Only trim tiny trailing hooks right on top of the start so a larger close radius
    // does not chew off the final closing arc.
    let hook_radius = close_radius
        .min(max_dist * 0.25)
        .min((base_tolerance * 4.0).max(close_radius * 0.25));
    let mut trimmed_len = n;
    while trimmed_len > 3
        && point_at(points, live_end, trimmed_len - 1)
            .is_some_and(|p| (p - first).hypot() <= hook_radius)
    {
        trimmed_len -= 1;
    }
    Some(trimmed_len)
}

fn closes_after_trimming(
    points: &[Point],
    live_end: Option<Point>,
    smooth: bool,
    base_tolerance: f64,
    close_radius: f64,
    max_dist: f64,
) -> bool {
    let Some(trimmed_len) =
        trimmed_len_for_close(points, live_end, base_tolerance, close_radius, max_dist)
    else {
        return false;
    };
    let (Some(first), Some(last)) = (
        point_at(points, live_end, 0),
        point_at(points, live_end, trimmed_len - 1),
    ) else {
        return false;
    };
    let tolerance = if smooth {
        base_tolerance * 8.0
    } else {
        base_tolerance
    };
    (1..trimmed_len - 1).any(|i| {
        point_at(points, live_end, i)
            .is_some_and(|p| distance_to_segment(p, first, last) > tolerance)
    })
}

fn finalize_points(
    points: &[Point],
    smooth: bool,
    base_tolerance: f64,
    close_radius: f64,
    max_dist: f64,
) -> Option<(Vec<Point>, bool)> {
    let trimmed_len = trimmed_len_for_close(points, None, base_tolerance, close_radius, max_dist);
    let closed_candidate = trimmed_len.is_some();
    let pts = trimmed_len.map_or(points, |len| points.get(..len).unwrap_or(points));
    let tolerance = if smooth {
        base_tolerance * 8.0
    } else {
        base_tolerance
    };
    let mut kept = simplify(pts, tolerance);
    // Simplifying always keeps the first sample; on a closed loop that start is just a
    // seam, so drop it when the loop passes close enough without it.
    if closed_candidate
        && kept.len() > 4
        && let (Some(start), Some(before), Some(after)) = (kept.first(), kept.last(), kept.get(1))
        && distance_to_segment(*start, *before, *after) <= tolerance
    {
        kept.remove(0);
    }
    if kept.len() < 2 {
        return None;
    }
    let closed = closed_candidate && kept.len() >= 3;
    Some((kept, closed))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stroke {
    pub points: Vec<Point>,
}

impl Stroke {
    /// Add a pointer sample, skipping ones closer than `min_step` (mm) to the last.
    pub fn push(&mut self, at: Point, min_step: f64) {
        if !(at.x.is_finite() && at.y.is_finite()) || self.points.len() >= MAX_SAMPLES {
            return;
        }
        let min_step = sanitize_non_negative(min_step);
        if self
            .points
            .last()
            .is_some_and(|last| (at - *last).hypot() < min_step)
        {
            return;
        }
        self.points.push(at);
    }

    /// Preview the stroke geometry and auto-close state for an optional live pointer `end`.
    /// Shares the same finalization rules and [`MAX_SAMPLES`] cap as [`Self::push`] and
    /// [`Self::finish`], so the indicator only reports `Ready` when releasing produces a closed
    /// path.
    pub fn preview(
        &self,
        end: Option<Point>,
        smooth: bool,
        tolerance: f64,
        close_radius: f64,
    ) -> Preview {
        let base_tolerance = sanitize_non_negative(tolerance);
        let close_radius = sanitize_non_negative(close_radius);
        let Some(first) = self.points.first().copied() else {
            return Preview {
                path: BezPath::new(),
                close_state: CloseState::Inactive,
            };
        };
        let live_end = (self.points.len() < MAX_SAMPLES)
            .then_some(end)
            .flatten()
            .filter(|p| p.x.is_finite() && p.y.is_finite());
        let max_dist = max_distance_from_first(&self.points, live_end);
        let close_state = if close_radius <= 0.0 || max_dist <= close_radius * 0.25 {
            CloseState::Inactive
        } else {
            let prospective_len = self.points.len() + usize::from(live_end.is_some());
            let check_end = live_end.or_else(|| self.points.last().copied());
            let in_range = prospective_len >= 4
                && check_end
                    .is_some_and(|e| (e - first).hypot() <= close_radius.min(max_dist * 0.5));
            if !in_range {
                CloseState::Armed
            } else if closes_after_trimming(
                &self.points,
                live_end,
                smooth,
                base_tolerance,
                close_radius,
                max_dist,
            ) {
                CloseState::Ready
            } else {
                CloseState::Armed
            }
        };
        let path = if close_state == CloseState::Ready {
            let mut preview_pts = self.points.clone();
            if let Some(end) = live_end
                && preview_pts
                    .last()
                    .is_none_or(|last| (end - *last).hypot() > 1e-6)
            {
                preview_pts.push(end);
            }
            polyline(&preview_pts, true)
        } else {
            polyline(&self.points, false)
        };
        Preview { path, close_state }
    }

    /// Whether the stroke has moved meaningfully away from its start point relative to `close_radius`.
    #[cfg(test)]
    pub fn has_left_start(&self, close_radius: f64) -> bool {
        !matches!(
            self.preview(None, false, 0.1, close_radius).close_state,
            CloseState::Inactive
        )
    }

    /// Whether the stroke's current end is in range to close on its start.
    #[cfg(test)]
    pub fn can_close(&self, close_radius: f64) -> bool {
        self.preview(None, false, 0.1, close_radius).close_state == CloseState::Ready
    }

    /// The finished path: `tolerance` (mm) is how far the result may stray from the samples;
    /// the stroke closes when its end is within `close_radius` (mm) of its start after leaving it.
    /// `None` when the stroke is too short to be a line.
    pub fn finish(&self, smooth: bool, tolerance: f64, close_radius: f64) -> Option<BezPath> {
        let base_tolerance = sanitize_non_negative(tolerance);
        let close_radius = sanitize_non_negative(close_radius);
        let max_dist = max_distance_from_first(&self.points, None);
        let (kept, closed) =
            finalize_points(&self.points, smooth, base_tolerance, close_radius, max_dist)?;
        Some(if smooth {
            curve_through(&kept, closed)
        } else {
            polyline(&kept, closed)
        })
    }
}

/// Ramer–Douglas–Peucker: the fewest points (keeping both ends) whose polyline stays within
/// `tolerance` of the original. Iterative, so a long stroke cannot overflow the stack.
pub fn simplify(points: &[Point], tolerance: f64) -> Vec<Point> {
    let n = points.len();
    if n <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut spans = vec![(0usize, n - 1)];
    while let Some((a, b)) = spans.pop() {
        let (Some(pa), Some(pb)) = (points.get(a), points.get(b)) else {
            continue;
        };
        let mut farthest = None;
        let mut worst = tolerance;
        for (i, p) in points.iter().enumerate().take(b).skip(a + 1) {
            let d = distance_to_segment(*p, *pa, *pb);
            if d > worst {
                worst = d;
                farthest = Some(i);
            }
        }
        if let Some(i) = farthest {
            if let Some(flag) = keep.get_mut(i) {
                *flag = true;
            }
            spans.push((a, i));
            spans.push((i, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    if len2 == 0.0 {
        return (p - a).hypot();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).hypot()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(points: impl IntoIterator<Item = (f64, f64)>) -> Stroke {
        let mut s = Stroke::default();
        for (x, y) in points {
            s.push(Point::new(x, y), 0.0);
        }
        s
    }

    #[test]
    fn a_straight_scribble_simplifies_to_its_ends() {
        let s = stroke((0..=100).map(|i| (f64::from(i), 0.001 * f64::from(i % 2))));
        let path = s.finish(false, 0.1, 1.0).expect("line");
        assert_eq!(path.elements().len(), 2, "{path:?}");
    }

    #[test]
    fn ending_on_the_start_closes_the_shape() {
        let square = [
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.3, 0.2),
        ];
        let path = stroke(square).finish(false, 0.1, 1.0).expect("square");
        assert!(
            path.elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "closed"
        );
        let open = stroke(square.iter().copied().take(4))
            .finish(false, 0.1, 1.0)
            .expect("open");
        assert!(
            open.elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "open"
        );
    }

    #[test]
    fn smooth_freehand_is_made_of_curves_through_kept_points() {
        let zigzag = (0..=40).map(|i| {
            let x = f64::from(i);
            (x, if i % 10 < 5 { x % 5.0 } else { 5.0 - x % 5.0 })
        });
        let path = stroke(zigzag).finish(true, 0.1, 0.5).expect("smooth");
        assert!(path.segments().count() >= 2);
        for segment in path.segments() {
            let cubic = segment.to_cubic();
            assert!(
                cubic.p1 != cubic.p0 || cubic.p2 != cubic.p3,
                "every segment is a curve with handles: {cubic:?}"
            );
        }
    }

    #[test]
    fn samples_are_bounded_and_hostile_points_are_dropped() {
        let mut s = Stroke::default();
        s.push(Point::new(f64::NAN, 0.0), 0.0);
        s.push(Point::new(0.0, 0.0), f64::NAN);
        s.push(Point::new(0.0, 0.1), 1.0);
        assert_eq!(s.points.len(), 1, "NaN and too-close samples skipped");
        for i in 0..(MAX_SAMPLES + 50) {
            s.push(Point::new(i as f64, 0.0), 0.0);
        }
        assert_eq!(s.points.len(), MAX_SAMPLES);
        assert!(Stroke::default().finish(true, 0.1, 1.0).is_none());
        assert!(stroke([(1.0, 1.0)]).finish(false, 0.1, 1.0).is_none());
        let _ = s.finish(true, f64::INFINITY, f64::NAN);
    }

    #[test]
    fn short_open_stroke_inside_close_radius_stays_open() {
        let dash = stroke([(0.0, 0.0), (1.0, 0.2), (2.0, 0.1), (3.0, 0.0), (3.5, 0.0)]);
        assert!(!dash.has_left_start(16.0));
        assert!(!dash.can_close(16.0));
        let path = dash.finish(false, 0.1, 16.0).expect("dash");
        assert!(
            path.elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "short dash inside close radius must stay open"
        );
    }

    #[test]
    fn loop_returning_within_close_radius_closes_without_eating_the_arc() {
        let radius = 20.0;
        let close_radius = 16.0;
        let start = Point::new(radius, 0.0);
        let mut s = Stroke::default();
        let steps = 60;
        // Stop about 10 mm before closing (inside 16 mm close radius, outside old 8 mm radius).
        let end_angle = std::f64::consts::TAU - 0.5;
        for i in 0..=steps {
            let a = end_angle * f64::from(i) / f64::from(steps);
            s.push(Point::new(radius * a.cos(), radius * a.sin()), 0.0);
        }
        let last = *s.points.last().expect("last point");
        let gap = (last - start).hypot();
        assert!(gap > 8.0 && gap < close_radius, "gap={gap}");
        assert!(s.has_left_start(close_radius));
        assert!(s.can_close(close_radius));

        let path = s.finish(false, 0.1, close_radius).expect("closed arc");
        assert!(
            path.elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "arc returning within close radius should close"
        );
        // Ensure the last arc sample was preserved rather than popped by the full 16 mm radius.
        let kept_end = path
            .elements()
            .iter()
            .rev()
            .find_map(|e| e.end_point())
            .expect("last endpoint");
        assert!(
            (kept_end - last).hypot() < 2.0,
            "closing arc was trimmed too aggressively: kept_end={kept_end:?}, last={last:?}"
        );
    }

    #[test]
    fn small_loop_closes_when_it_returns_to_start() {
        let radius = 6.0; // 12 mm diameter, smaller than close_radius = 16 mm
        let mut s = Stroke::default();
        for i in 0..=24 {
            let a = (std::f64::consts::TAU * 0.94) * f64::from(i) / 24.0;
            s.push(Point::new(radius * a.cos(), radius * a.sin()), 0.0);
        }
        assert!(s.has_left_start(16.0));
        assert!(s.can_close(16.0));
        let closed = s.finish(false, 0.1, 16.0).expect("small closed loop");
        assert!(
            closed
                .elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "small loop should close with auto-close enabled"
        );

        assert!(!s.can_close(0.0));
        let open = s.finish(false, 0.1, 0.0).expect("small open loop");
        assert!(
            open.elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "auto-close disabled should leave small loop open"
        );
    }

    fn is_closed(path: &BezPath) -> bool {
        path.elements()
            .last()
            .is_some_and(|e| e.end_point().is_none())
    }

    #[test]
    fn preview_readiness_matches_release_closure_across_cases() {
        let mut s = Stroke::default();
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Inactive
        );
        s.push(Point::new(0.0, 0.0), 0.0);
        s.push(Point::new(2.0, 0.0), 0.0);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Inactive
        );
        s.push(Point::new(20.0, 0.0), 0.0);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Armed
        );
        s.push(Point::new(20.0, 20.0), 0.0);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Armed
        );
        assert_eq!(
            s.preview(
                Some(Point::new(1.0, 1.0)),
                false,
                SIMPLIFY_PX,
                AUTO_CLOSE_RADIUS_PX
            )
            .close_state,
            CloseState::Ready
        );
        assert_eq!(
            s.preview(Some(Point::new(1.0, 1.0)), false, SIMPLIFY_PX, 0.0)
                .close_state,
            CloseState::Inactive
        );

        let check = |pts: &[(f64, f64)], end: Option<(f64, f64)>, smooth: bool, radius: f64| {
            let s = stroke(pts.iter().copied());
            let end_pt = end.map(|(x, y)| Point::new(x, y));
            let preview = s.preview(end_pt, smooth, SIMPLIFY_PX, radius);
            let mut released = s.clone();
            if let Some(p) = end_pt {
                released.push(p, 0.0);
            }
            let finished_closed = released
                .finish(smooth, SIMPLIFY_PX, radius)
                .is_some_and(|p| is_closed(&p));
            assert_eq!(
                preview.close_state == CloseState::Ready,
                finished_closed,
                "preview vs release mismatch for smooth={smooth}, radius={radius}, pts={pts:?}, end={end:?}"
            );
            assert_eq!(
                is_closed(&preview.path),
                finished_closed,
                "preview path topology mismatch for smooth={smooth}, radius={radius}"
            );
        };

        // Open dash inside close radius.
        check(
            &[(0.0, 0.0), (1.0, 0.2), (2.0, 0.1), (3.0, 0.0)],
            Some((3.5, 0.0)),
            false,
            AUTO_CLOSE_RADIUS_PX,
        );
        // Three samples + release sample forming a closed triangle.
        check(
            &[(0.0, 0.0), (20.0, 0.0), (0.0, 8.0)],
            Some((0.0, 8.0)),
            false,
            AUTO_CLOSE_RADIUS_PX,
        );
        // Narrow Smooth Freehand loop simplified to two points (open).
        check(
            &[(0.0, 0.0), (4.0, 0.0), (4.0, 8.0), (0.0, 8.0)],
            Some((0.0, 0.0)),
            true,
            AUTO_CLOSE_RADIUS_PX,
        );
        // Smooth Freehand closed circle (interior point exceeds 8x tolerance).
        let circle: Vec<(f64, f64)> = (0..24)
            .map(|i| {
                let a = std::f64::consts::TAU * 0.94 * f64::from(i) / 24.0;
                (20.0 * a.cos(), 20.0 * a.sin())
            })
            .collect();
        check(&circle, Some((20.0, 0.0)), true, AUTO_CLOSE_RADIUS_PX);
        // Auto-close disabled.
        check(
            &[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)],
            Some((0.0, 1.0)),
            false,
            0.0,
        );
    }

    #[test]
    fn capped_stroke_ignores_live_end_in_both_state_and_preview_geometry() {
        // Capped stroke ending far from start with live end near start -> Armed, open path.
        let mut far_tail = Stroke::default();
        for i in 0..MAX_SAMPLES {
            far_tail.push(Point::new(i as f64, 0.0), 0.0);
        }
        assert_eq!(far_tail.points.len(), MAX_SAMPLES);
        let far_preview = far_tail.preview(
            Some(Point::new(0.0, 0.0)),
            false,
            SIMPLIFY_PX,
            AUTO_CLOSE_RADIUS_PX,
        );
        assert_eq!(far_preview.close_state, CloseState::Armed);
        assert!(!is_closed(&far_preview.path));

        // Capped stroke ending near start with live end moved far away -> Ready, closed path,
        // and preview geometry must not include the rejected live endpoint.
        let mut near_tail = Stroke::default();
        for i in 0..MAX_SAMPLES {
            let a = std::f64::consts::TAU * (i as f64) / (MAX_SAMPLES as f64);
            near_tail.push(Point::new(30.0 * a.cos(), 30.0 * a.sin()), 0.0);
        }
        assert_eq!(near_tail.points.len(), MAX_SAMPLES);
        let rejected = Point::new(500.0, 500.0);
        let near_preview =
            near_tail.preview(Some(rejected), false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(near_preview.close_state, CloseState::Ready);
        assert!(is_closed(&near_preview.path));
        assert!(
            near_preview
                .path
                .elements()
                .iter()
                .filter_map(|e| e.end_point())
                .all(|p| p.x < 100.0 && p.y < 100.0),
            "capped preview path must not include the live endpoint"
        );
    }

    #[test]
    fn narrow_smooth_loop_does_not_promise_closure_when_finish_stays_open() {
        let s = stroke([(0.0, 0.0), (4.0, 0.0), (4.0, 8.0), (0.0, 8.0), (0.0, 0.0)]);
        let preview = s.preview(None, true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(preview.close_state, CloseState::Armed);
        assert!(!is_closed(&preview.path));
        let finished = s
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("path");
        assert!(!is_closed(&finished));
    }
}
