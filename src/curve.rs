//! Slider path construction (linear, perfect circle, bezier, catmull).

use crate::beatmap::Vec2;
use std::f32::consts::TAU;

#[derive(Clone, Debug)]
pub struct SliderPath {
    pub pts: Vec<Vec2>,
    /// Cumulative distance at every vertex (same length as `pts`).
    pub cum: Vec<f32>,
}

impl SliderPath {
    pub fn length(&self) -> f32 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// Position after travelling `d` pixels along the path (clamped to the ends).
    pub fn pos_at(&self, d: f32) -> Vec2 {
        if self.pts.len() < 2 {
            return self.pts.first().copied().unwrap_or_default();
        }
        if d <= 0.0 {
            return self.pts[0];
        }
        let total = self.length();
        if d >= total {
            return *self.pts.last().unwrap();
        }
        // binary search for the segment containing d
        let i = match self.cum.binary_search_by(|c| c.partial_cmp(&d).unwrap()) {
            Ok(i) => return self.pts[i],
            Err(i) => i, // cum[i-1] < d < cum[i]
        };
        let (c0, c1) = (self.cum[i - 1], self.cum[i]);
        let t = if c1 > c0 { (d - c0) / (c1 - c0) } else { 0.0 };
        self.pts[i - 1].lerp(self.pts[i], t)
    }

    /// Slice of the path between two distances (used to render partially consumed sliders).
    pub fn sub_polyline(&self, from: f32, to: f32) -> Vec<Vec2> {
        let mut out = vec![self.pos_at(from)];
        for (p, c) in self.pts.iter().zip(&self.cum) {
            if *c > from && *c < to {
                out.push(*p);
            }
        }
        out.push(self.pos_at(to));
        out
    }
}

/// Builds the path. `ctrl` must include the slider head as its first element.
pub fn build_path(curve_type: char, ctrl: &[Vec2], expected_len: f64) -> SliderPath {
    let mut poly: Vec<Vec2> = match curve_type {
        'L' => ctrl.to_vec(),
        'P' if ctrl.len() == 3 => circle_arc(ctrl[0], ctrl[1], ctrl[2]).unwrap_or_else(|| bezier_multi(ctrl)),
        'C' => catmull(ctrl),
        _ => bezier_multi(ctrl),
    };

    // drop consecutive duplicates
    poly.dedup_by(|b, a| a.dist(*b) < 1e-4);
    if poly.is_empty() {
        poly.push(ctrl.first().copied().unwrap_or_default());
    }
    if poly.len() == 1 {
        poly.push(poly[0]);
    }

    let mut cum = Vec::with_capacity(poly.len());
    let mut acc = 0.0f32;
    cum.push(0.0);
    for w in poly.windows(2) {
        acc += w[0].dist(w[1]);
        cum.push(acc);
    }

    let expected = expected_len as f32;
    if expected > 0.0 {
        if acc > expected {
            // truncate
            let mut i = 1;
            while i < cum.len() && cum[i] < expected {
                i += 1;
            }
            let i = i.min(cum.len() - 1);
            let seg = cum[i] - cum[i - 1];
            let t = if seg > 0.0 { (expected - cum[i - 1]) / seg } else { 0.0 };
            let end = poly[i - 1].lerp(poly[i], t);
            poly.truncate(i);
            cum.truncate(i);
            poly.push(end);
            cum.push(expected);
        } else if acc < expected - 1e-3 {
            // extend along the last segment unless the author doubled the last anchor
            let doubled_end = ctrl.len() >= 2 && ctrl[ctrl.len() - 1] == ctrl[ctrl.len() - 2];
            if !doubled_end && poly.len() >= 2 {
                let n = poly.len();
                let dir = poly[n - 1] - poly[n - 2];
                let dl = dir.len();
                if dl > 1e-6 {
                    let end = poly[n - 1] + dir * ((expected - acc) / dl);
                    poly.push(end);
                    cum.push(expected);
                }
            }
        }
    }

    SliderPath { pts: poly, cum }
}

fn circle_arc(a: Vec2, b: Vec2, c: Vec2) -> Option<Vec<Vec2>> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-4 {
        return None;
    }
    let a2 = a.x * a.x + a.y * a.y;
    let b2 = b.x * b.x + b.y * b.y;
    let c2 = c.x * c.x + c.y * c.y;
    let ux = (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d;
    let uy = (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d;
    let center = Vec2::new(ux, uy);
    let r = center.dist(a);
    if !r.is_finite() || r > 20000.0 {
        return None;
    }
    let ang = |p: Vec2| (p.y - center.y).atan2(p.x - center.x);
    let (ta, tb, tc) = (ang(a), ang(b), ang(c));
    let norm = |x: f32| x.rem_euclid(TAU);
    let range_ac = norm(tc - ta);
    let mid = norm(tb - ta);
    let (dir, total) = if mid <= range_ac { (1.0f32, range_ac) } else { (-1.0f32, TAU - range_ac) };
    let n = ((total * r / 2.0).ceil() as usize).clamp(8, 4000);
    Some(
        (0..=n)
            .map(|i| {
                let th = ta + dir * total * (i as f32 / n as f32);
                Vec2::new(center.x + r * th.cos(), center.y + r * th.sin())
            })
            .collect(),
    )
}

fn bezier_multi(ctrl: &[Vec2]) -> Vec<Vec2> {
    // A repeated point splits the curve into independent bezier segments.
    let mut out: Vec<Vec2> = Vec::new();
    let mut seg: Vec<Vec2> = Vec::new();
    let flush = |seg: &mut Vec<Vec2>, out: &mut Vec<Vec2>| {
        if seg.len() >= 2 {
            let pts = bezier(seg);
            if out.is_empty() {
                out.extend(pts);
            } else {
                out.extend(pts.into_iter().skip(1));
            }
        }
        seg.clear();
    };
    for (i, p) in ctrl.iter().enumerate() {
        if i > 0 && ctrl[i - 1] == *p {
            seg.push(*p);
            flush(&mut seg, &mut out);
            seg.push(*p);
            continue;
        }
        seg.push(*p);
    }
    flush(&mut seg, &mut out);
    if out.is_empty() {
        out.extend_from_slice(ctrl);
    }
    out
}

fn bezier(ctrl: &[Vec2]) -> Vec<Vec2> {
    let n = ctrl.len();
    if n == 2 {
        return ctrl.to_vec();
    }
    let approx: f32 = ctrl.windows(2).map(|w| w[0].dist(w[1])).sum();
    let steps = ((approx / 2.0).ceil() as usize).clamp(4, 2500);
    let mut tmp = vec![Vec2::default(); n];
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            tmp.copy_from_slice(ctrl);
            for k in 1..n {
                for j in 0..n - k {
                    tmp[j] = tmp[j].lerp(tmp[j + 1], t);
                }
            }
            tmp[0]
        })
        .collect()
}

fn catmull(ctrl: &[Vec2]) -> Vec<Vec2> {
    let n = ctrl.len();
    let mut out = Vec::new();
    for i in 0..n.saturating_sub(1) {
        let v1 = if i > 0 { ctrl[i - 1] } else { ctrl[i] };
        let v2 = ctrl[i];
        let v3 = if i + 1 < n { ctrl[i + 1] } else { v2 + (v2 - v1) };
        let v4 = if i + 2 < n { ctrl[i + 2] } else { v3 + (v3 - v2) };
        for c in 0..50 {
            let t = c as f32 / 50.0;
            out.push(cr(v1, v2, v3, v4, t));
        }
        if i + 2 >= n {
            out.push(cr(v1, v2, v3, v4, 1.0));
        }
    }
    if out.is_empty() {
        out.extend_from_slice(ctrl);
    }
    out
}

fn cr(v1: Vec2, v2: Vec2, v3: Vec2, v4: Vec2, t: f32) -> Vec2 {
    let t2 = t * t;
    let t3 = t2 * t;
    let f = |a: f32, b: f32, c: f32, d: f32| {
        0.5 * (2.0 * b + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3)
    };
    Vec2::new(f(v1.x, v2.x, v3.x, v4.x), f(v1.y, v2.y, v3.y, v4.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    #[test]
    fn linear_path_has_expected_length() {
        let p = build_path('L', &[v(0.0, 0.0), v(100.0, 0.0)], 100.0);
        assert!((p.length() - 100.0).abs() < 1e-3);
        assert_eq!(p.pos_at(50.0), v(50.0, 0.0));
    }

    #[test]
    fn truncates_and_extends_to_expected_length() {
        let cut = build_path('L', &[v(0.0, 0.0), v(100.0, 0.0)], 60.0);
        assert!((cut.length() - 60.0).abs() < 1e-3);
        assert!((cut.pos_at(60.0).x - 60.0).abs() < 1e-3);
        let ext = build_path('L', &[v(0.0, 0.0), v(100.0, 0.0)], 150.0);
        assert!((ext.length() - 150.0).abs() < 1e-3);
        assert!((ext.pos_at(150.0).x - 150.0).abs() < 1e-3);
    }

    #[test]
    fn perfect_circle_quarter_arc() {
        // Quarter of the circle with radius 100 around the origin: (100,0) -> (70.71,70.71) -> (0,100)
        let r = 100.0f32;
        let s = (0.5f32).sqrt() * r;
        let arc_len = std::f64::consts::FRAC_PI_2 * r as f64;
        let p = build_path('P', &[v(r, 0.0), v(s, s), v(0.0, r)], arc_len);
        assert!((p.length() as f64 - arc_len).abs() < 0.5, "len {}", p.length());
        let mid = p.pos_at((arc_len / 2.0) as f32);
        assert!(mid.dist(v(s, s)) < 0.5, "mid {:?}", mid);
        // every vertex stays on the circle
        assert!(p.pts.iter().all(|q| (q.len() - r).abs() < 0.3));
    }

    #[test]
    fn perfect_circle_goes_the_long_way_when_middle_point_is_opposite() {
        // start (100,0), via (-100,0), end (0,100) -> 270 degree arc
        let r = 100.0f32;
        let arc_len = 1.5 * std::f64::consts::PI * r as f64;
        let p = build_path('P', &[v(r, 0.0), v(-r, 0.0), v(0.0, r)], arc_len);
        assert!((p.length() as f64 - arc_len).abs() < 1.0, "len {}", p.length());
    }

    #[test]
    fn bezier_endpoints_and_red_anchor_split() {
        let c = [v(0.0, 0.0), v(50.0, 80.0), v(100.0, 0.0)];
        let p = build_path('B', &c, 0.0);
        assert_eq!(p.pts[0], v(0.0, 0.0));
        assert!(p.pts.last().unwrap().dist(v(100.0, 0.0)) < 1e-3);
        // Doubled middle point creates two straight segments (a "corner"):
        let c2 = [v(0.0, 0.0), v(100.0, 0.0), v(100.0, 0.0), v(100.0, 100.0)];
        let q = build_path('B', &c2, 200.0);
        assert!((q.length() - 200.0).abs() < 0.5);
        assert!(q.pos_at(100.0).dist(v(100.0, 0.0)) < 0.5);
    }

    #[test]
    fn collinear_circle_falls_back() {
        let p = build_path('P', &[v(0.0, 0.0), v(50.0, 0.0), v(100.0, 0.0)], 100.0);
        assert!((p.length() - 100.0).abs() < 0.5);
    }

    #[test]
    fn degenerate_slider_is_safe() {
        let p = build_path('L', &[v(10.0, 10.0)], 0.0);
        assert_eq!(p.pos_at(5.0), v(10.0, 10.0));
        assert_eq!(p.length(), 0.0);
    }
}
