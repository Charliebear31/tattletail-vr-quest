//! Rays, capsule sweeps, overlaps and push-out against triangle meshes, in the mesh's local space.
//!
//! PORT speed: parry's composite queries cost milliseconds each on the Wii U's CPU (the player's movement step
//! was ~24 ms, a patrol node's sight ray ~1 ms). Each mesh gets a small scalar box tree here instead. The
//! answers are the same geometry: `meshcheck` in the boot text runs both and logs any difference.

use glam::Vec3;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    static CHECK: Cell<bool> = const { Cell::new(false) };
    static CACHE: RefCell<HashMap<(usize, usize), Rc<Mesh>>> = RefCell::new(HashMap::new());
}

pub fn set_check() { CHECK.with(|c| c.set(true)); }
pub fn checking() -> bool { CHECK.with(|c| c.get()) }

/// Counts a comparison with parry and logs the first differences.
pub fn report(what: &str, same: bool, detail: impl FnOnce() -> String) {
    thread_local! { static N: Cell<(u32, u32)> = const { Cell::new((0, 0)) }; }
    N.with(|n| {
        let (mut all, mut bad) = n.get();
        all += 1;
        if !same {
            bad += 1;
            if bad <= 40 { crate::info!("meshcheck DIFF {what}: {}", detail()); }
        }
        if all % 2000 == 0 { crate::info!("meshcheck: {all} compared, {bad} differ"); }
        n.set((all, bad));
    });
}

struct Node {
    min: Vec3,
    max: Vec3,
    /// Leaf: first triangle in `order`; inner node: index of the left child (the right one follows it).
    at: u32,
    /// Triangles in a leaf, 0 for an inner node.
    count: u32,
}

pub struct Mesh {
    nodes: Vec<Node>,
    tris: Vec<[Vec3; 3]>,
    /// Original triangle index of `tris[i]`.
    ids: Vec<u32>,
    first: Vec3,
}

/// The tree for a mesh, built on first use. `key` identifies the vertex and index storage.
pub fn get(key: (usize, usize), first: Vec3, triangles: impl FnOnce() -> Vec<[Vec3; 3]>) -> Rc<Mesh> {
    if let Some(m) = CACHE.with(|c| c.borrow().get(&key).filter(|m| m.first == first).cloned()) { return m; }
    let m = Rc::new(Mesh::build(triangles(), first));
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4000 { c.clear(); }
        c.insert(key, m.clone());
    });
    m
}

impl Mesh {
    fn build(src: Vec<[Vec3; 3]>, first: Vec3) -> Mesh {
        let n = src.len();
        let mut order: Vec<u32> = (0..n as u32).collect();
        let mid: Vec<Vec3> = src.iter().map(|t| (t[0] + t[1] + t[2]) / 3.0).collect();
        let mut nodes = vec![Node { min: Vec3::ZERO, max: Vec3::ZERO, at: 0, count: n as u32 }];
        let mut work = vec![0usize];
        while let Some(k) = work.pop() {
            let (at, count) = (nodes[k].at as usize, nodes[k].count as usize);
            let mut min = Vec3::splat(f32::MAX);
            let mut max = Vec3::splat(f32::MIN);
            let (mut cmin, mut cmax) = (min, max);
            for &i in &order[at..at + count] {
                for v in src[i as usize] { min = min.min(v); max = max.max(v); }
                cmin = cmin.min(mid[i as usize]);
                cmax = cmax.max(mid[i as usize]);
            }
            nodes[k].min = min;
            nodes[k].max = max;
            if count <= 4 { continue; }
            let e = cmax - cmin;
            let axis = if e.x >= e.y && e.x >= e.z { 0 } else if e.y >= e.z { 1 } else { 2 };
            let half = count / 2;
            order[at..at + count].select_nth_unstable_by(half, |&a, &b| mid[a as usize][axis].total_cmp(&mid[b as usize][axis]));
            let left = nodes.len();
            nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, at: at as u32, count: half as u32 });
            nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, at: (at + half) as u32, count: (count - half) as u32 });
            nodes[k].at = left as u32;
            nodes[k].count = 0;
            work.push(left);
            work.push(left + 1);
        }
        let tris = order.iter().map(|&i| src[i as usize]).collect();
        Mesh { nodes, tris, ids: order, first }
    }

    /// Calls `f` for every triangle whose leaf box meets `lo..hi`; stops when `f` returns false.
    fn in_box(&self, lo: Vec3, hi: Vec3, mut f: impl FnMut(&[Vec3; 3], u32) -> bool) {
        let mut stack = [0u32; 64];
        let mut n = 1;
        while n > 0 {
            n -= 1;
            let node = &self.nodes[stack[n] as usize];
            if node.min.x > hi.x || node.max.x < lo.x || node.min.y > hi.y || node.max.y < lo.y || node.min.z > hi.z || node.max.z < lo.z {
                continue;
            }
            if node.count == 0 {
                stack[n] = node.at;
                stack[n + 1] = node.at + 1;
                n += 2;
            } else {
                for i in node.at..node.at + node.count {
                    if !f(&self.tris[i as usize], self.ids[i as usize]) { return; }
                }
            }
        }
    }

    /// Nearest hit of a ray: (distance, normal facing the ray, triangle). `cull`: front faces only.
    pub fn ray(&self, o: Vec3, d: Vec3, max: f32, cull: bool) -> Option<(f32, Vec3, u32)> {
        let inv = d.recip();
        let mut best = max;
        let mut hit = None;
        let enter = |node: &Node, best: f32| -> f32 {
            let a = (node.min - o) * inv;
            let b = (node.max - o) * inv;
            let near = a.min(b).max_element().max(0.0);
            let far = a.max(b).min_element();
            if near <= far * 1.000_01 && near <= best { near } else { f32::MAX }
        };
        let mut stack = [(0u32, 0.0f32); 64];
        let mut n = 1;
        stack[0] = (0, enter(&self.nodes[0], best));
        while n > 0 {
            n -= 1;
            let (k, near) = stack[n];
            if near > best { continue; }
            let node = &self.nodes[k as usize];
            if node.count == 0 {
                let (l, r) = (node.at, node.at + 1);
                let (dl, dr) = (enter(&self.nodes[l as usize], best), enter(&self.nodes[r as usize], best));
                // Push the farther child first so the nearer one is searched first.
                let (first, second) = if dl <= dr { ((l, dl), (r, dr)) } else { ((r, dr), (l, dl)) };
                if second.1 < f32::MAX { stack[n] = second; n += 1; }
                if first.1 < f32::MAX { stack[n] = first; n += 1; }
                continue;
            }
            for i in node.at..node.at + node.count {
                let t = &self.tris[i as usize];
                let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
                let p = d.cross(e2);
                let det = e1.dot(p);
                // det > 0: the ray meets the front face (normal e1 x e2 points back along the ray).
                if det == 0.0 || (cull && det < 0.0) { continue; }
                let s = o - t[0];
                let u = s.dot(p) / det;
                if !(-1.0e-5..=1.000_01).contains(&u) { continue; }
                let q = s.cross(e1);
                let v = d.dot(q) / det;
                if v < -1.0e-5 || u + v > 1.000_01 { continue; }
                let toi = e2.dot(q) / det;
                if toi < 0.0 || toi > best { continue; }
                best = toi;
                let normal = e1.cross(e2).normalize_or_zero();
                hit = Some((toi, if det < 0.0 { -normal } else { normal }, self.ids[i as usize]));
            }
        }
        hit
    }

    /// Does the capsule (segment `a`..`b`, radius `r`) touch the mesh?
    pub fn overlaps(&self, a: Vec3, b: Vec3, r: f32) -> bool {
        let mut any = false;
        self.in_box(a.min(b) - r, a.max(b) + r, |t, _| {
            any = segment_triangle(a, b, t).0 <= r;
            !any
        });
        any
    }

    /// First contact of the capsule moving along the unit `d`, up to `max`: (distance, normal from the mesh
    /// towards the capsule, contact point on the mesh). The capsule must not overlap the mesh at the start.
    pub fn sweep(&self, a: Vec3, b: Vec3, r: f32, d: Vec3, max: f32) -> Option<(f32, Vec3, Vec3)> {
        let end = d * max;
        let lo = a.min(b).min((a + end).min(b + end)) - r;
        let hi = a.max(b).max((a + end).max(b + end)) + r;
        let mut best = max;
        let mut hit = None;
        self.in_box(lo, hi, |tri, _| {
            // The distance between two convex shapes, one translating, is convex in time: stepping along its
            // tangent never passes the first contact, and a distance that stops shrinking never shrinks again.
            let mut t = 0.0f32;
            for _ in 0..32 {
                let (dist, on_seg, on_tri) = segment_triangle(a + d * t, b + d * t, tri);
                let n = if dist > 1.0e-6 { (on_seg - on_tri) / dist } else { -d };
                let closing = -d.dot(n);
                if closing <= 1.0e-6 { break; }
                let gap = dist - r;
                if gap <= 5.0e-5 {
                    if t <= best { best = t; hit = Some((t, n, on_tri)); }
                    break;
                }
                t += gap / closing;
                if t > best { break; }
            }
            true
        });
        hit
    }

    /// The deepest overlap of the capsule with the mesh: the direction to move the capsule and how far.
    pub fn penetration(&self, a: Vec3, b: Vec3, r: f32) -> Option<(Vec3, f32)> {
        let mut best: Option<(Vec3, f32)> = None;
        self.in_box(a.min(b) - r, a.max(b) + r, |tri, _| {
            let (dist, on_seg, on_tri) = segment_triangle(a, b, tri);
            if dist < r {
                let (n, depth) = if dist > 1.0e-6 {
                    ((on_seg - on_tri) / dist, r - dist)
                } else {
                    // The segment crosses the triangle: leave on the front face's side.
                    let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalize_or_zero();
                    let below = (a - tri[0]).dot(n).min((b - tri[0]).dot(n)).min(0.0);
                    (n, r - below)
                };
                if best.map_or(true, |(_, d)| depth > d) { best = Some((n, depth)); }
            }
            true
        });
        best
    }
}

/// Closest point of triangle `t` to `p` (Ericson, Real-Time Collision Detection 5.1.5).
fn point_triangle(p: Vec3, t: &[Vec3; 3]) -> Vec3 {
    let [a, b, c] = *t;
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 { return a; }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 { return b; }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 { return a + ab * (d1 / (d1 - d3)); }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 { return c; }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 { return a + ac * (d2 / (d2 - d6)); }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 { return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6))); }
    let sum = va + vb + vc;
    if sum == 0.0 { return a; }
    a + ab * (vb / sum) + ac * (vc / sum)
}

/// Closest points of the segments `p1`..`q1` and `p2`..`q2` (Ericson 5.1.9).
fn segment_segment(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (Vec3, Vec3) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.length_squared(), d2.length_squared(), d2.dot(r));
    let (s, t);
    if a <= 1.0e-12 && e <= 1.0e-12 {
        return (p1, p2);
    }
    if a <= 1.0e-12 {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e <= 1.0e-12 {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let s0 = if denom > 0.0 { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
            let t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            } else {
                t = t0;
                s = s0;
            }
        }
    }
    (p1 + d1 * s, p2 + d2 * t)
}

/// Distance between a segment and a triangle, and the closest point on each.
fn segment_triangle(a: Vec3, b: Vec3, t: &[Vec3; 3]) -> (f32, Vec3, Vec3) {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    let (da, db) = ((a - t[0]).dot(n), (b - t[0]).dot(n));
    if da * db < 0.0 {
        let p = a + (b - a) * (da / (da - db));
        let inside = (0..3).all(|i| (t[(i + 1) % 3] - t[i]).cross(p - t[i]).dot(n) >= 0.0);
        if inside { return (0.0, p, p); }
    }
    let ca = point_triangle(a, t);
    let mut best = ((a - ca).length_squared(), a, ca);
    if a != b {
        let cb = point_triangle(b, t);
        let d = (b - cb).length_squared();
        if d < best.0 { best = (d, b, cb); }
        for i in 0..3 {
            let (s, e) = segment_segment(a, b, t[i], t[(i + 1) % 3]);
            let d = (s - e).length_squared();
            if d < best.0 { best = (d, s, e); }
        }
    }
    (best.0.sqrt(), best.1, best.2)
}
