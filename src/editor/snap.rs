//! Smart guides: snap a moving or resizing rect to its siblings' and parent's edges and centres,
//! to equal spacing between siblings, and Alt-measure distances. All in world coordinates.
use crate::geom::{Pos2, Rect};

/// Which lines of the moving rect may snap on one axis: (min, centre, max).
pub type Lines = [bool; 3];
pub const ALL: Lines = [true, true, true];

fn span(r: Rect, x: bool) -> [f32; 3] {
    if x {
        [r.min.x, r.center().x, r.max.x]
    } else {
        [r.min.y, r.center().y, r.max.y]
    }
}

/// Rects that overlap `r` across the other axis, i.e. sit in the same row (x) or column (y).
fn row(r: Rect, others: &[Rect], x: bool) -> Vec<Rect> {
    let mut v: Vec<Rect> = others
        .iter()
        .copied()
        .filter(|o| {
            if x {
                o.y_range().intersects(r.y_range())
            } else {
                o.x_range().intersects(r.x_range())
            }
        })
        .collect();
    v.sort_by(|a, b| span(*a, x)[0].total_cmp(&span(*b, x)[0]));
    v
}

/// Correction along one axis that brings an active line of `r` within `tol` of a target, smallest wins.
fn axis(r: Rect, others: &[Rect], tol: f32, lines: Lines, spacing: bool, x: bool) -> f32 {
    let m = span(r, x);
    let mut pairs: Vec<(f32, f32)> = vec![];
    for o in others {
        let t = span(*o, x);
        for i in (0..3).filter(|&i| lines[i]) {
            pairs.extend(t.iter().map(|&t| (m[i], t)));
        }
    }
    if spacing {
        // Equal gaps: continue a gap between two neighbours, or sit centred between two of them.
        let row = row(r, others, x);
        let len = m[2] - m[0];
        for (i, a) in row.iter().enumerate() {
            for b in &row[i + 1..] {
                let (a, b) = (span(*a, x), span(*b, x));
                let gap = b[0] - a[2];
                if gap <= 0.0 {
                    continue;
                }
                pairs.push((m[0], b[2] + gap));
                pairs.push((m[2], a[0] - gap));
                pairs.push((m[0], a[2] + (gap - len) / 2.0));
            }
        }
    }
    pairs
        .into_iter()
        .map(|(m, t)| t - m)
        .filter(|d| d.abs() <= tol)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0)
}

/// How far to shift `r` so it snaps (x, y), within `tol` world units.
pub fn snap(
    r: Rect,
    others: &[Rect],
    tol: f32,
    xs: Lines,
    ys: Lines,
    spacing: bool,
) -> crate::geom::Vec2 {
    crate::geom::Vec2::new(
        axis(r, others, tol, xs, spacing, true),
        axis(r, others, tol, ys, spacing, false),
    )
}

#[derive(Default, Debug)]
pub struct Guides {
    /// Alignment lines: an edge or centre of `r` matches one of another rect.
    pub lines: Vec<[Pos2; 2]>,
    /// Equal-spacing hints: the gaps (in a row or column) that all have the same size as one next to `r`.
    pub gaps: Vec<[Pos2; 2]>,
}

/// The guides to draw for `r` where it is now.
pub fn guides(r: Rect, others: &[Rect]) -> Guides {
    let mut g = Guides::default();
    let close = |a: f32, b: f32| (a - b).abs() < 0.5;
    for o in others {
        for x in [true, false] {
            let (m, t) = (span(r, x), span(*o, x));
            let (lo, hi) = (
                span(r, !x)[0].min(span(*o, !x)[0]),
                span(r, !x)[2].max(span(*o, !x)[2]),
            );
            for v in m.iter().filter(|&&v| t.iter().any(|&t| close(v, t))) {
                g.lines.push(if x {
                    [Pos2::new(*v, lo), Pos2::new(*v, hi)]
                } else {
                    [Pos2::new(lo, *v), Pos2::new(hi, *v)]
                });
            }
        }
    }
    for x in [true, false] {
        let mut row = row(r, others, x);
        row.push(r);
        row.sort_by(|a, b| span(*a, x)[0].total_cmp(&span(*b, x)[0]));
        let gaps: Vec<(f32, f32, Rect, Rect)> = row
            .windows(2)
            .map(|w| (span(w[0], x)[2], span(w[1], x)[0], w[0], w[1]))
            .filter(|g| g.1 > g.0)
            .collect();
        let mine: Vec<f32> = gaps
            .iter()
            .filter(|g| g.2 == r || g.3 == r)
            .map(|g| g.1 - g.0)
            .collect();
        let equal: Vec<_> = gaps
            .iter()
            .filter(|g| mine.iter().any(|&s| close(g.1 - g.0, s)))
            .collect();
        if equal.len() >= 2 {
            for (a, b, ra, rb) in equal {
                // Draw across the middle of where the two rects overlap.
                let mid = (span(*ra, !x)[0].max(span(*rb, !x)[0])
                    + span(*ra, !x)[2].min(span(*rb, !x)[2]))
                    / 2.0;
                g.gaps.push(if x {
                    [Pos2::new(*a, mid), Pos2::new(*b, mid)]
                } else {
                    [Pos2::new(mid, *a), Pos2::new(mid, *b)]
                });
            }
        }
    }
    g
}

/// Alt-measure from the selection `s` to the hovered rect `h`: segments whose length is the distance.
/// Inside (or around) each other: the four edge-to-edge distances. Apart: the gap on each separated axis.
pub fn measure(s: Rect, h: Rect) -> Vec<[Pos2; 2]> {
    let (cx, cy) = (s.center().x, s.center().y);
    let mut out = vec![];
    if h.contains_rect(s) || s.contains_rect(h) {
        let (inner, outer) = if h.contains_rect(s) { (s, h) } else { (h, s) };
        let (cx, cy) = (inner.center().x, inner.center().y);
        out.push([Pos2::new(outer.min.x, cy), Pos2::new(inner.min.x, cy)]);
        out.push([Pos2::new(inner.max.x, cy), Pos2::new(outer.max.x, cy)]);
        out.push([Pos2::new(cx, outer.min.y), Pos2::new(cx, inner.min.y)]);
        out.push([Pos2::new(cx, inner.max.y), Pos2::new(cx, outer.max.y)]);
    } else {
        // Measure along the middle of the overlap when there is one, else from the selection's centre.
        let y = if s.y_range().intersects(h.y_range()) {
            (s.min.y.max(h.min.y) + s.max.y.min(h.max.y)) / 2.0
        } else {
            cy
        };
        let x = if s.x_range().intersects(h.x_range()) {
            (s.min.x.max(h.min.x) + s.max.x.min(h.max.x)) / 2.0
        } else {
            cx
        };
        if h.min.x > s.max.x {
            out.push([Pos2::new(s.max.x, y), Pos2::new(h.min.x, y)]);
        } else if h.max.x < s.min.x {
            out.push([Pos2::new(h.max.x, y), Pos2::new(s.min.x, y)]);
        }
        if h.min.y > s.max.y {
            out.push([Pos2::new(x, s.max.y), Pos2::new(x, h.min.y)]);
        } else if h.max.y < s.min.y {
            out.push([Pos2::new(x, h.max.y), Pos2::new(x, s.min.y)]);
        }
    }
    out.retain(|[a, b]| a.distance(*b) > 0.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec2;

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
    }

    #[test]
    fn snaps_edges_centres_and_spacing() {
        let others = [r(0.0, 0.0, 100.0, 100.0), r(200.0, 0.0, 100.0, 100.0)];
        // Left edge 3 units right of a right edge (300): pulled back; y centre 2 off: pulled in.
        assert_eq!(
            snap(r(303.0, 52.0, 50.0, 0.0), &others, 4.0, ALL, ALL, false),
            Vec2::new(-3.0, -2.0)
        );
        // Too far: nothing.
        assert_eq!(
            snap(r(310.0, 300.0, 50.0, 50.0), &others, 4.0, ALL, ALL, false),
            Vec2::ZERO
        );
        // Only the active line snaps (resize dragging the right edge).
        assert_eq!(
            snap(
                r(150.0, 0.0, 48.0, 10.0),
                &others,
                4.0,
                [false, false, true],
                [false; 3],
                false
            )
            .x,
            2.0
        );
        // Equal spacing: gap 100 between the two, so a third one snaps to x = 400.
        assert_eq!(
            snap(
                r(397.0, 10.0, 50.0, 50.0),
                &others,
                4.0,
                ALL,
                [false; 3],
                true
            )
            .x,
            3.0
        );
        let g = guides(r(400.0, 0.0, 50.0, 50.0), &others);
        assert_eq!(
            g.gaps,
            [
                [Pos2::new(100.0, 50.0), Pos2::new(200.0, 50.0)],
                [Pos2::new(300.0, 25.0), Pos2::new(400.0, 25.0)]
            ]
        );
        assert!(
            g.lines
                .contains(&[Pos2::new(0.0, 0.0), Pos2::new(450.0, 0.0)]),
            "top edges line up, spanning both: {:?}",
            g.lines
        );
    }

    #[test]
    fn measures_gaps_and_insets() {
        let s = r(0.0, 0.0, 100.0, 50.0);
        assert_eq!(
            measure(s, r(130.0, 10.0, 20.0, 20.0)),
            [[Pos2::new(100.0, 20.0), Pos2::new(130.0, 20.0)]]
        );
        assert_eq!(
            measure(s, r(10.0, 80.0, 20.0, 20.0)),
            [[Pos2::new(20.0, 50.0), Pos2::new(20.0, 80.0)]]
        );
        let inset = measure(r(10.0, 10.0, 20.0, 20.0), r(0.0, 0.0, 100.0, 100.0));
        let lens: Vec<f32> = inset.iter().map(|[a, b]| a.distance(*b)).collect();
        assert_eq!(lens, [10.0, 70.0, 10.0, 70.0]);
    }
}
