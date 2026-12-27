//! VR (Quest 2 port): the player's hands (the flat game never shows any). Hand space: x right, y up, z along the
//! pointing direction, origin at the controller grip. The palm of the right hand faces -x, as a fist around the grip
//! does; the left hand is its mirror.
//!
//! The skin is a hand model (vr_hand_model.rs) with no skeleton of its own: each point follows the fingers' centre
//! lines, from the line measured on the model to the line of the pose.
use crate::engine::{Gc, Quat, Vec3, Vec4};
use crate::engine::render::Mesh;
use super::vr_hand_model::{LINES, TRIS, VERTS};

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

/// The line starts this far behind the knuckle, inside the palm.
const LEAD: f32 = 0.012;
/// The model's fingers are long; posed ones are this much of them.
const FINGER_SCALE: f32 = 0.80;
/// The finished hand, about the grip.
const SIZE: f32 = 1.22;
/// The knuckle sits this far inside the palm from where the model's digit separates.
const SUNK: f32 = 0.008;

fn v3(p: [f32; 3]) -> Vec3 { Vec3::new(p[0], p[1], p[2]) }

/// Evenly spaced points along a path.
fn resample(path: &[Vec3]) -> [Vec3; STEPS] {
    let mut at = vec![0.0f32];
    for w in path.windows(2) { at.push(at[at.len() - 1] + (w[1] - w[0]).length()); }
    let total = at[at.len() - 1];
    let mut pts = [Vec3::ZERO; STEPS];
    let mut j = 0;
    for i in 0..STEPS {
        let s = total * i as f32 / (STEPS - 1) as f32;
        while j + 2 < path.len() && at[j + 1] < s { j += 1; }
        pts[i] = path[j].lerp(path[j + 1], ((s - at[j]) / (at[j + 1] - at[j]).max(1e-6)).clamp(0.0, 1.0));
    }
    pts
}

/// The model's finger `c`: its path (start inside the palm, knuckle, tip) and its length from the knuckle.
fn finger(c: usize) -> (Vec<Vec3>, f32) {
    let m: Vec<Vec3> = LINES[c].iter().rev().map(|&p| v3(p)).collect();
    let dir = (m[2] - m[0]).normalize_or(Vec3::Z);
    let at = m[0] - dir * SUNK;
    let mut path = vec![at - dir * LEAD, at];
    path.extend_from_slice(&m);
    let len = path.windows(2).map(|w| (w[1] - w[0]).length()).sum::<f32>() - LEAD;
    (path, len)
}

/// The model's finger bent further towards the palm (-x) at its three joints; unbent it keeps the model's shape.
fn finger_line(c: usize, curl: f32) -> Line {
    let (path, len) = finger(c);
    let rest = resample(&path);
    let bend = [1.20 * curl, 1.60 * curl, 0.95 * curl];
    let joints = [0.0, 0.46 * len, 0.75 * len];
    let step = (len + LEAD) / (STEPS - 1) as f32;
    // The model's fingers are spread: closing draws them together.
    let out = path[path.len() - 1] - path[1];
    let spread = out.y.atan2(out.z);
    let mut pts = [Vec3::ZERO; STEPS];
    let mut p = rest[0];
    pts[0] = p;
    for i in 1..STEPS {
        // Halfway through the step.
        let s = (i as f32 - 0.5) * step - LEAD;
        let a: f32 = (0..3).map(|j| bend[j] * smoothstep(-0.011, 0.011, s - joints[j])).sum();
        let short = 1.0 + (FINGER_SCALE - 1.0) * smoothstep(-0.008, 0.008, s);
        let together = Quat::from_rotation_x(spread * 0.9 * curl * smoothstep(-0.010, 0.010, s));
        p += Quat::from_rotation_y(-a) * (together * (rest[i] - rest[i - 1])) * short;
        pts[i] = p;
    }
    line(pts)
}
const fn k(x: f32, y: f32, z: f32) -> Vec3 { Vec3::new(x, y, z) }
/// Joints of a thumb closed over the fingers (only their directions are used).
const THUMB_CLOSED: [Vec3; 6] =
    [k(0.016, 0.010, -0.055), k(0.004, 0.024, -0.030), k(-0.012, 0.033, 0.000), k(-0.020, 0.031, 0.011), k(-0.026, 0.024, 0.018), k(-0.029, 0.015, 0.022)];
/// Where the model's thumb turns, in the heel of the hand, and the joint halfway to where it separates.
const THUMB_ROOT: [Vec3; 2] = [k(0.016, 0.010, -0.055), k(0.011, 0.024, -0.027)];

/// The model's thumb as six joints.
fn thumb_rest() -> [Vec3; 6] {
    let m: Vec<Vec3> = LINES[4].iter().rev().map(|&p| v3(p)).collect();
    let fine = resample(&m);
    [THUMB_ROOT[0], THUMB_ROOT[1], fine[0], fine[6], fine[13], fine[STEPS - 1]]
}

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
    line(resample(&fine))
}

fn lines(p: Pose) -> [Line; CURVES] {
    let f = |i: usize| {
        // The little finger leads a little when the hand closes.
        let c = if i == 0 { p.index } else { (p.rest + 0.05 * i as f32 * (1.0 - p.rest)).min(1.0) };
        finger_line(i, c)
    };
    // The thumb keeps the model's shape when open, and turns towards the closed directions.
    let rest = thumb_rest();
    let mut key = rest;
    for i in 1..6 {
        let own = (rest[i] - rest[i - 1]).normalize_or(Vec3::Z);
        let closed = (THUMB_CLOSED[i] - THUMB_CLOSED[i - 1]).normalize_or(own);
        let short = if i >= 3 { FINGER_SCALE } else { 1.0 };
        key[i] = key[i - 1] + own.lerp(closed, p.thumb).normalize_or(own) * (rest[i] - rest[i - 1]).length() * short;
    }
    [f(0), f(1), f(2), f(3), thumb_line(key)]
}

fn rest_lines() -> [Line; CURVES] {
    let f = |i: usize| line(resample(&finger(i).0));
    [f(0), f(1), f(2), f(3), thumb_line(thumb_rest())]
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
// ------------------------------------------------------------------ the skin

/// How a skin point follows the lines: per line its weight and place; what is left of 1 stays with the palm.
struct Bind { p: Vec3, w: [f32; CURVES], at: [f32; CURVES] }

pub struct HandSkin { bind: Vec<Bind>, rest: [Line; CURVES], tris: Vec<u32>, color: Vec<Vec4> }

impl HandSkin {
    pub fn new() -> HandSkin {
        let rest = rest_lines();
        let pts: Vec<Vec3> = VERTS.iter().map(|&p| v3(p)).collect();
        let tris: Vec<u32> = TRIS.iter().map(|&i| i as u32).collect();
        let lens: [f32; 4] = std::array::from_fn(|c| finger(c).1);
        let thumb = thumb_rest();
        let meta = (thumb[1] - thumb[0]).length() + (thumb[2] - thumb[1]).length();
        let total: f32 = (1..6).map(|i| (thumb[i] - thumb[i - 1]).length()).sum();
        let mut bind: Vec<Bind> = pts.iter().map(|&p| {
            let (mut near, mut pull, mut at) = ([0.0f32; CURVES], [0.0f32; CURVES], [0.0f32; CURVES]);
            for c in 0..CURVES {
                let (e, t) = nearest(&rest[c], p);
                let along = t / (STEPS - 1) as f32;
                at[c] = t;
                (pull[c], near[c]) = if c < 4 {
                    let s = along * (lens[c] + LEAD) - LEAD;
                    (smoothstep(-0.010, 0.008, s) * smoothstep(0.022, 0.013, e), (e - 0.007).max(0.0))
                } else {
                    (smoothstep(0.008, meta + 0.004, along * total) * smoothstep(0.028, 0.015, e), (e - 0.010).max(0.0))
                };
                near[c] = (0.001 / (near[c] + 0.0012)).powi(5) * pull[c];
            }
            let sum: f32 = near.iter().sum::<f32>().max(1e-12);
            Bind { p, w: std::array::from_fn(|c| near[c] / sum * pull[c]), at }
        }).collect();
        // Weights run smoothly over the skin, so that no seam opens between two digits.
        for _ in 0..6 {
            let mut sum = vec![([0.0f32; CURVES], 0.0f32); bind.len()];
            for t in tris.chunks_exact(3) {
                for i in 0..3 {
                    for j in [1, 2] {
                        let (a, b) = (t[i] as usize, t[(i + j) % 3] as usize);
                        for c in 0..CURVES { sum[a].0[c] += bind[b].w[c]; }
                        sum[a].1 += 1.0;
                    }
                }
            }
            for (b, (w, n)) in bind.iter_mut().zip(sum) {
                if n > 0.0 { for c in 0..CURVES { b.w[c] = 0.5 * b.w[c] + 0.5 * w[c] / n; } }
            }
        }
        // No arm: the model's stub dissolves at the wrist.
        let color = pts.iter().map(|p| Vec4::new(1.0, 1.0, 1.0, smoothstep(-0.066, -0.036, p.z))).collect();
        HandSkin { bind, rest, tris, color }
    }

    /// The skin in a pose, into `m` (made by empty_mesh). `side` 1 = right, -1 = left.
    pub fn pose(&self, m: &mut Mesh, side: f32, pose: Pose) {
        let to = lines(pose);
        // What each step of each line does to the points around it.
        let turn: Vec<[Quat; STEPS]> = (0..CURVES).map(|c| std::array::from_fn(|i| to[c].q[i] * self.rest[c].q[i].inverse())).collect();
        m.vertices.clear();
        for b in &self.bind {
            let mut p = b.p * (1.0 - b.w.iter().sum::<f32>());
            for c in 0..CURVES {
                if b.w[c] <= 0.0 { continue; }
                let i = (b.at[c] as usize).min(STEPS - 2);
                let t = b.at[c] - i as f32;
                let go = |i: usize| to[c].p[i] + turn[c][i] * (b.p - self.rest[c].p[i]);
                p += go(i).lerp(go(i + 1), t) * b.w[c];
            }
            m.vertices.push(Vec3::new(p.x * side, p.y, p.z) * SIZE);
        }
        if m.submeshes[0].is_empty() {
            m.uv = vec![[0.0, 0.0]; self.bind.len()];
            m.colors = self.color.clone();
            m.submeshes[0] = self.tris.clone();
            if side < 0.0 { for t in m.submeshes[0].chunks_exact_mut(3) { t.swap(1, 2); } }
        }
        finish(m);
    }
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

    /// Front faces outwards, no spikes in any pose.
    #[test]
    fn skin_is_sound() {
        let s = HandSkin::new();
        assert!(s.bind.len() > 1000 && s.bind.len() < 9000, "{} points", s.bind.len());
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
                assert!(volume > 1.0e-4 && volume < 9e-4, "volume {volume}");
                assert!(longest < 0.04, "longest edge {longest} at {index} {rest} {thumb}");
            }
        }
    }
}
