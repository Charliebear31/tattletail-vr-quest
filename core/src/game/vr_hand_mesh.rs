//! VR (Quest 2 port): the player's hands, built in code (the flat game never shows any). Hand space: x right, y up,
//! z along the pointing direction, origin at the controller grip. The palm of the right hand faces -x, as a fist
//! around the grip does; the left hand is its mirror.
//!
//! The hand is one smooth skin: its rest pose (fingers fanned out) is a distance field of rounded bones melted
//! together, turned into a mesh once (surface nets), and then bent along the fingers' centre lines for each pose.

use crate::engine::{Gc, Quat, Vec3, Vec4};
use crate::engine::render::Mesh;

pub fn empty_mesh() -> Mesh {
    let mut m = Mesh::default();
    m.submeshes.push(Vec::new());
    m
}

fn finish(m: &mut Mesh) {
    m.recalculate_normals();
    m.recalculate_bounds();
    m.mark_dirty();
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Bends of a pose, each 0 (straight) .. 1 (fist).
#[derive(Clone, Copy, PartialEq)]
pub struct Pose { pub index: f32, pub rest: f32, pub thumb: f32 }

// ------------------------------------------------------------------ centre lines

const CURVES: usize = 5;
const STEPS: usize = 20;

/// A finger's (or the thumb's) centre line: points and the rotation each has carried from the start.
struct Line { p: [Vec3; STEPS], q: [Quat; STEPS] }

fn line(p: [Vec3; STEPS]) -> Line {
    let mut q = [Quat::IDENTITY; STEPS];
    let dir = |i: usize| (p[(i + 1).min(STEPS - 1)] - p[i.saturating_sub(1)]).normalize_or(Vec3::Z);
    q[0] = Quat::from_rotation_arc(Vec3::Z, dir(0));
    for i in 1..STEPS { q[i] = Quat::from_rotation_arc(dir(i - 1), dir(i)) * q[i - 1]; }
    Line { p, q }
}

/// Knuckle, length, radius at the knuckle, sideways fan (rest pose, open hand).
struct Finger { at: Vec3, len: f32, r: f32, fan: f32, splay: f32 }
const FINGERS: [Finger; 4] = [
    Finger { at: Vec3::new(0.0230, 0.0300, 0.026), len: 0.068, r: 0.0092, fan: 0.17, splay: 0.07 },
    Finger { at: Vec3::new(0.0250, 0.0105, 0.031), len: 0.075, r: 0.0095, fan: 0.04, splay: 0.015 },
    Finger { at: Vec3::new(0.0235, -0.0088, 0.027), len: 0.070, r: 0.0079, fan: -0.09, splay: -0.035 },
    Finger { at: Vec3::new(0.0200, -0.0268, 0.018), len: 0.056, r: 0.0079, fan: -0.23, splay: -0.10 },
];
/// The line starts this far behind the knuckle, inside the palm.
const LEAD: f32 = 0.012;

/// A finger bending towards the palm (-x) at its three joints.
fn finger_line(f: &Finger, curl: f32, splay: f32) -> Line {
    let bend = [1.35 * curl, 1.72 * curl, 1.05 * curl];
    let joints = [0.0, 0.46 * f.len, 0.75 * f.len];
    let step = (f.len + LEAD) / (STEPS - 1) as f32;
    let mut pts = [Vec3::ZERO; STEPS];
    let mut p = f.at - Vec3::Z * LEAD;
    pts[0] = p;
    for i in 1..STEPS {
        // Direction halfway through the step.
        let s = (i as f32 - 0.5) * step - LEAD;
        let a: f32 = (0..3).map(|j| bend[j] * smoothstep(-0.0085, 0.0085, s - joints[j])).sum();
        let y = splay * smoothstep(-0.010, 0.008, s);
        p += Vec3::new(-a.sin(), a.cos() * y.sin(), a.cos() * y.cos()).normalize() * step;
        pts[i] = p;
    }
    line(pts)
}

const THUMB_R: [f32; 6] = [0.0138, 0.0146, 0.0112, 0.0100, 0.0088, 0.0076];
const fn k(x: f32, y: f32, z: f32) -> Vec3 { Vec3::new(x, y, z) }
/// Joints of the thumb: spread (rest pose), open, closed over the fingers.
const THUMB: [[Vec3; 6]; 3] = [
    [k(0.018, 0.010, -0.062), k(0.012, 0.023, -0.046), k(0.000, 0.040, -0.030), k(-0.010, 0.055, -0.014), k(-0.017, 0.066, 0.000), k(-0.023, 0.074, 0.013)],
    [k(0.018, 0.008, -0.062), k(0.017, 0.022, -0.047), k(0.015, 0.035, -0.031), k(0.013, 0.042, -0.015), k(0.010, 0.046, -0.001), k(0.007, 0.048, 0.012)],
    [k(0.018, 0.010, -0.062), k(0.011, 0.022, -0.046), k(0.000, 0.034, -0.027), k(-0.012, 0.040, -0.009), k(-0.026, 0.036, 0.003), k(-0.036, 0.026, 0.010)],
];

/// The joints as a smooth line of evenly spaced points.
fn thumb_line(key: [Vec3; 6]) -> Line {
    let mut fine = Vec::new();
    let g = |i: isize| key[i.clamp(0, 5) as usize];
    for i in 0..5isize {
        let (p0, p1, p2, p3) = (g(i - 1), g(i), g(i + 1), g(i + 2));
        for s in 0..8 {
            let t = s as f32 / 8.0;
            fine.push((p1 * 2.0 + (p2 - p0) * t + (p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3) * t * t
                + (p1 * 3.0 - p0 - p2 * 3.0 + p3) * t * t * t) * 0.5);
        }
    }
    fine.push(key[5]);
    let mut at = vec![0.0f32];
    for w in fine.windows(2) { at.push(at[at.len() - 1] + (w[1] - w[0]).length()); }
    let total = at[at.len() - 1];
    let mut pts = [Vec3::ZERO; STEPS];
    let mut j = 0;
    for i in 0..STEPS {
        let s = total * i as f32 / (STEPS - 1) as f32;
        while j + 2 < fine.len() && at[j + 1] < s { j += 1; }
        pts[i] = fine[j].lerp(fine[j + 1], ((s - at[j]) / (at[j + 1] - at[j]).max(1e-6)).clamp(0.0, 1.0));
    }
    line(pts)
}

fn lines(p: Pose) -> [Line; CURVES] {
    let f = |i: usize| {
        // The little finger leads a little when the hand closes.
        let c = if i == 0 { p.index } else { (p.rest + 0.05 * i as f32 * (1.0 - p.rest)).min(1.0) };
        finger_line(&FINGERS[i], c, FINGERS[i].splay * (1.0 - c))
    };
    let mut key = THUMB[1];
    for i in 0..6 { key[i] = THUMB[1][i].lerp(THUMB[2][i], p.thumb); }
    [f(0), f(1), f(2), f(3), thumb_line(key)]
}

fn rest_lines() -> [Line; CURVES] {
    let f = |i: usize| finger_line(&FINGERS[i], 0.0, FINGERS[i].fan);
    [f(0), f(1), f(2), f(3), thumb_line(THUMB[0])]
}

/// The thickness along a line (`t` 0..1): slimmer bones, fuller joints and fingertip pads.
fn radius(c: usize, t: f32) -> f32 {
    if c == 4 {
        let x = t * 5.0;
        let i = (x as usize).min(4);
        return THUMB_R[i] + (THUMB_R[i + 1] - THUMB_R[i]) * (x - i as f32);
    }
    let f = &FINGERS[c];
    let s = t * (f.len + LEAD) - LEAD;
    let bump = |at: f32, w: f32, h: f32| h * (-((s - at) / w).powi(2)).exp();
    f.r * (1.0 - 0.20 * (s / f.len).max(0.0) + bump(0.0, 0.006, 0.10) + bump(0.46 * f.len, 0.0045, 0.14) + bump(0.75 * f.len, 0.004, 0.10) + bump(0.93 * f.len, 0.007, 0.05))
}

/// Nearest place on a line: (distance to the centre line, position 0..STEPS-1).
fn nearest(l: &Line, p: Vec3) -> (f32, f32) {
    let mut best = (f32::MAX, 0.0);
    for i in 0..STEPS - 1 {
        let d = l.p[i + 1] - l.p[i];
        let t = ((p - l.p[i]).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0);
        let e = (p - (l.p[i] + d * t)).length_squared();
        if e < best.0 { best = (e, i as f32 + t); }
    }
    (best.0.sqrt(), best.1)
}

// ------------------------------------------------------------------ the rest pose's skin

fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// A round bone, thicker at one end.
fn bone(p: Vec3, a: Vec3, b: Vec3, ra: f32, rb: f32) -> f32 {
    let d = b - a;
    let t = ((p - a).dot(d) / d.length_squared()).clamp(0.0, 1.0);
    (p - (a + d * t)).length() - (ra + (rb - ra) * t)
}

const WRIST_END: f32 = -0.084;

fn field(l: &[Line; CURVES], p: Vec3) -> f32 {
    // The hand alone, no arm: it ends at the wrist.
    let mut d = 1.0f32;
    // The back of the hand: a bone to each knuckle, slightly arched.
    for f in &FINGERS {
        let wrist = k(0.0205, f.at.y * 0.24, -0.066);
        d = smin(d, bone(p, wrist, f.at - Vec3::Z * 0.004, 0.0122, f.r * 1.12), 0.008);
    }
    // The heel of the palm below the little finger.
    d = smin(d, bone(p, k(0.0125, -0.0185, -0.050), k(0.0125, -0.0255, -0.008), 0.0130, 0.0098), 0.014);
    // The web between the thumb and the first finger.
    d = smin(d, bone(p, k(0.018, 0.022, -0.042), k(0.022, 0.033, -0.006), 0.0125, 0.0105), 0.014);
    let palm = d;
    if p.z > -0.01 {
        let mut fingers = f32::MAX;
        for c in 0..4 {
            let (e, t) = nearest(&l[c], p);
            fingers = fingers.min(e - radius(c, t / (STEPS - 1) as f32));
        }
        d = smin(d, fingers, 0.005);
    }
    let (e, t) = nearest(&l[4], p);
    d.min(smin(palm, e - radius(4, t / (STEPS - 1) as f32), 0.016))
}

/// How a skin point follows the lines: per line its weight, place, and offset in the rest frame there.
struct Bind { p: Vec3, w: [f32; CURVES], at: [f32; CURVES] }

pub struct HandSkin { bind: Vec<Bind>, rest: [Line; CURVES], tris: Vec<u32>, color: Vec<Vec4> }

const CELL: f32 = 0.0034;

impl HandSkin {
    pub fn new() -> HandSkin {
        let rest = rest_lines();
        let lo = Vec3::new(-0.044, -0.076, WRIST_END - 0.030);
        let hi = Vec3::new(0.052, 0.094, 0.126);
        let n = ((hi - lo) / CELL).ceil();
        let (nx, ny, nz) = (n.x as usize + 1, n.y as usize + 1, n.z as usize + 1);
        let at = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
        let pos = |x: usize, y: usize, z: usize| lo + Vec3::new(x as f32, y as f32, z as f32) * CELL;
        let mut v = vec![0.0f32; nx * ny * nz];
        for z in 0..nz { for y in 0..ny {
            // A step of the field is never longer than its value: far points skip their neighbours.
            let mut x = 0;
            while x < nx {
                let d = field(&rest, pos(x, y, z));
                v[at(x, y, z)] = d;
                x += 1;
                let mut skip = ((d.abs() - 0.010) / CELL) as i32;
                while skip > 0 && x < nx { v[at(x, y, z)] = d; x += 1; skip -= 1; }
            }
        } }
        // Surface nets: one point in every cell the surface crosses.
        let mut cell = vec![u32::MAX; nx * ny * nz];
        let mut pts: Vec<Vec3> = Vec::new();
        for z in 0..nz - 1 { for y in 0..ny - 1 { for x in 0..nx - 1 {
            let corner = |i: usize| v[at(x + (i & 1), y + (i >> 1 & 1), z + (i >> 2 & 1))];
            let inside = (0..8).filter(|&i| corner(i) < 0.0).count();
            if inside == 0 || inside == 8 { continue; }
            let (mut sum, mut cnt) = (Vec3::ZERO, 0.0);
            for a in 0..8usize { for b in [1usize, 2, 4] {
                if a & b != 0 { continue; }
                let (da, db) = (corner(a), corner(a | b));
                if (da < 0.0) == (db < 0.0) { continue; }
                let t = da / (da - db);
                let c = |i: usize| pos(x + (i & 1), y + (i >> 1 & 1), z + (i >> 2 & 1));
                sum += c(a).lerp(c(a | b), t);
                cnt += 1.0;
            } }
            cell[at(x, y, z)] = pts.len() as u32;
            pts.push(sum / cnt);
        } } }
        let mut tris = Vec::new();
        for z in 1..nz - 1 { for y in 1..ny - 1 { for x in 1..nx - 1 {
            let d0 = v[at(x, y, z)];
            for axis in 0..3 {
                let d1 = v[match axis { 0 => at(x + 1, y, z), 1 => at(x, y + 1, z), _ => at(x, y, z + 1) }];
                if (d0 < 0.0) == (d1 < 0.0) { continue; }
                let q = match axis {
                    0 => [at(x, y - 1, z - 1), at(x, y, z - 1), at(x, y, z), at(x, y - 1, z)],
                    1 => [at(x - 1, y, z - 1), at(x - 1, y, z), at(x, y, z), at(x, y, z - 1)],
                    _ => [at(x - 1, y - 1, z), at(x, y - 1, z), at(x, y, z), at(x - 1, y, z)],
                }.map(|i| cell[i]);
                if q.contains(&u32::MAX) { continue; }
                // cross(b - a, c - a) points outwards (the engine's front faces).
                let q = if d0 < 0.0 { q } else { [q[0], q[3], q[2], q[1]] };
                tris.extend_from_slice(&[q[0], q[1], q[2], q[0], q[2], q[3]]);
            }
        } } }
        // Pull the points onto the surface.
        for p in pts.iter_mut() {
            for _ in 0..2 {
                let e = 0.0006;
                let g = |d: Vec3| field(&rest, *p + d) - field(&rest, *p - d);
                let n = Vec3::new(g(Vec3::X * e), g(Vec3::Y * e), g(Vec3::Z * e)).normalize_or_zero();
                let d = field(&rest, *p).clamp(-CELL, CELL);
                *p -= n * d;
            }
        }
        let bind = pts.iter().map(|&p| {
            let (mut w, mut at) = ([0.0f32; CURVES], [0.0f32; CURVES]);
            for c in 0..CURVES {
                let (e, t) = nearest(&rest[c], p);
                let gap = (e - radius(c, t / (STEPS - 1) as f32)).max(0.0) + 0.0012;
                w[c] = (0.001 / gap).powi(5);
                at[c] = t;
            }
            let sum: f32 = w.iter().sum();
            Bind { p, w: w.map(|x| x / sum), at }
        }).collect();
        // The wrist dissolves.
        let color = pts.iter().map(|p| Vec4::new(1.0, 1.0, 1.0, smoothstep(WRIST_END - 0.024, WRIST_END + 0.012, p.z))).collect();
        HandSkin { bind, rest, tris, color }
    }

    /// The skin in a pose, into `m` (made by empty_mesh). `side` 1 = right, -1 = left.
    pub fn pose(&self, m: &mut Mesh, side: f32, pose: Pose) {
        let to = lines(pose);
        // What each step of each line does to the points around it.
        let turn: Vec<[Quat; STEPS]> = (0..CURVES).map(|c| std::array::from_fn(|i| to[c].q[i] * self.rest[c].q[i].inverse())).collect();
        m.vertices.clear();
        for b in &self.bind {
            let mut p = Vec3::ZERO;
            for c in 0..CURVES {
                if b.w[c] < 0.002 { continue; }
                let i = (b.at[c] as usize).min(STEPS - 2);
                let t = b.at[c] - i as f32;
                let go = |i: usize| to[c].p[i] + turn[c][i] * (b.p - self.rest[c].p[i]);
                p += go(i).lerp(go(i + 1), t) * b.w[c];
            }
            let sum: f32 = b.w.iter().filter(|w| **w >= 0.002).sum();
            p /= sum;
            m.vertices.push(Vec3::new(p.x * side, p.y, p.z));
        }
        web_points(&to, side, &mut m.vertices);
        if m.submeshes[0].is_empty() {
            m.uv = vec![[0.0, 0.0]; self.bind.len()];
            m.colors = self.color.clone();
            m.submeshes[0] = self.tris.clone();
            web_tris(self.bind.len() as u32, &mut m.submeshes[0]);
            m.uv.resize(m.vertices.len(), [0.0, 0.0]);
            m.colors.resize(m.vertices.len(), Vec4::ONE);
            if side < 0.0 { for t in m.submeshes[0].chunks_exact_mut(3) { t.swap(1, 2); } }
        }
        finish(m);
    }
}

// ------------------------------------------------------------------ the webbing

/// The skin between the thumb and the first finger: a thick sheet from most of the thumb to the first
/// finger's first joint. It is laid on the posed centre lines, so there is never air between the two.
const WEB: usize = 9;
const WEB_HALF: f32 = 0.0085;

fn web_points(to: &[Line; CURVES], side: f32, out: &mut Vec<Vec3>) {
    let on = |l: &Line, s: f32| {
        let i = (s as usize).min(STEPS - 2);
        l.p[i].lerp(l.p[i + 1], s - i as f32)
    };
    let pair = |i: usize| {
        let f = i as f32 / (WEB - 1) as f32;
        (on(&to[0], 8.5 * f), on(&to[4], 17.0 * f))
    };
    let mut put = |p: Vec3, dx: f32| out.push(Vec3::new((p.x + dx) * side, p.y, p.z));
    // The two faces, then the free edge with points of its own.
    for dx in [WEB_HALF, -WEB_HALF] {
        for i in 0..WEB { let (a, b) = pair(i); put(a, dx); put(b, dx); }
    }
    let (a, b) = pair(WEB - 1);
    for p in [a, b] { put(p, WEB_HALF); put(p, -WEB_HALF); }
}

fn web_tris(first: u32, out: &mut Vec<u32>) {
    let n = WEB as u32;
    for i in 0..n - 1 {
        // (first finger, thumb) at this step and the next, on the +x face and then the -x face.
        let (a, t) = (first + 2 * i, first + 2 * i + 1);
        out.extend_from_slice(&[a, t, a + 2, t, t + 2, a + 2]);
        let (a, t) = (a + 2 * n, t + 2 * n);
        out.extend_from_slice(&[a, a + 2, t, t, a + 2, t + 2]);
    }
    let e = first + 4 * n;
    out.extend_from_slice(&[e, e + 2, e + 3, e, e + 3, e + 1]);
}
/// The pointing dot.
pub fn dot() -> Gc<Mesh> {
    let mut m = empty_mesh();
    const N: u32 = 12;
    const R: u32 = 7;
    for i in 0..=R {
        for j in 0..N {
            let (a, b) = (i as f32 / R as f32 * std::f32::consts::PI, j as f32 / N as f32 * std::f32::consts::TAU);
            m.vertices.push(Vec3::new(a.sin() * b.cos(), a.sin() * b.sin(), -a.cos()) * 0.5);
            m.uv.push([0.0, 0.0]);
            m.colors.push(Vec4::ONE);
        }
    }
    for i in 0..R {
        for j in 0..N {
            let at = |i: u32, j: u32| i * N + j % N;
            let q = [at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j)];
            for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                let v = t.map(|x| m.vertices[x as usize]);
                let out = (v[1] - v[0]).cross(v[2] - v[0]).dot(v[0] + v[1] + v[2]) >= 0.0;
                m.submeshes[0].extend_from_slice(&if out { t } else { [t[0], t[2], t[1]] });
            }
        }
    }
    finish(&mut m);
    Gc::new(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Closed surface, front faces outwards, no spikes in any pose.
    #[test]
    fn skin_is_sound() {
        let s = HandSkin::new();
        assert!(s.bind.len() > 1500 && s.bind.len() < 9000, "{} points", s.bind.len());
        for side in [1.0f32, -1.0] {
            for (index, rest, thumb) in [(0.0, 0.0, 0.0), (0.2, 0.2, 0.2), (0.0, 1.0, 1.0), (1.0, 1.0, 1.0), (0.5, 0.55, 0.55)] {
                let mut m = empty_mesh();
                s.pose(&mut m, side, Pose { index, rest, thumb });
                let (mut volume, mut longest) = (0.0, 0.0f32);
                for t in m.submeshes[0].chunks_exact(3) {
                    let v = [0, 1, 2].map(|i| m.vertices[t[i] as usize]);
                    volume += v[0].dot(v[1].cross(v[2])) / 6.0;
                    for i in 0..3 { longest = longest.max((v[i] - v[(i + 1) % 3]).length()); }
                }
                assert!(volume > 2.5e-4 && volume < 9e-4, "volume {volume}");
                assert!(longest < 0.03, "longest edge {longest} at {index} {rest} {thumb}");
            }
        }
    }
}
