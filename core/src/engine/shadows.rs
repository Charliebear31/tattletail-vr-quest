//! Lamp shadows. Unity gives every shadow-casting pixel light its own shadow map (the house has 14 to 19 such
//! lamps); redrawing that many every frame is out of reach, and the lamps hardly ever change. So one atlas holds
//! them all: the moving spot light (the flashlight) has a block of 512 tiles redrawn every frame, and each lamp
//! has a block of 256 tiles that is drawn once and again only when something within its reach moves. A point
//! light uses the six tiles of its block as cube faces, a spot light the first. The test is in
//! host/glsl/lib_unity.glsl (jg_shadow); host/vr/gfx_vr.c patches the block layout into it.

use std::cell::RefCell;

use glam::{Mat3, Mat4, Quat, Vec3, Vec4};

use super::builtin::PointLight;
use super::gc::Gc;
use super::host::{self, Cmds};
use super::render::{Blend, MeshRenderer};
use super::scene::GameObject;
use super::shader_table::NORMAL_EXTRUSION;
use super::skinning::SkinnedDraw;

const ATLAS: u32 = 3072;
/// Lamp blocks in the atlas (slot 0 is the moving light's).
const LAMPS: usize = 20;
/// Cube faces of lamps drawn in one frame at most.
const FACES_PER_FRAME: usize = 3;
/// Cube faces are a little wider than 90 degrees so the soft taps stay inside their tile.
const FACE_FOV: f32 = 92.0;

#[derive(Default, Clone, Copy)]
struct Lamp {
    used: bool,
    id: usize,
    pos: Vec3,
    dir: Vec3,
    range: f32,
    /// Faces still to draw (bits).
    dirty: u8,
    /// Every face has been drawn since the lamp got this block.
    ready: bool,
    /// What stands within reach (casters_hash).
    hash: u64,
}

#[derive(Default)]
struct State {
    atlas: u32,
    light: usize,
    pos: Vec3,
    next_face: usize,
    lamps: [Lamp; LAMPS],
    check: usize,
    turn: usize,
    /// The sun's map: where it is centred (None: not drawn), its direction, what stood there.
    sun_at: Option<(Vec3, Vec3)>,
    sun_hash: u64,
    sun_age: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static SUN_UNIFORMS: std::cell::Cell<[Vec4; 4]> = const { std::cell::Cell::new([Vec4::ZERO; 4]) };
}

/// Pseudo block of the sun's map: the lamps' part of the atlas, which the headset leaves empty.
const SUN_SLOT: usize = 99;
/// Half the width of ground the sun's map covers round the player, and how far back its "camera" stands.
const SUN_RADIUS: f32 = 18.0;
const SUN_BACK: f32 = 100.0;

/// u_globals[54..58]: the sun's map as jg_sun reads it (gfx_vr.c). All zero: no sun shadows.
pub fn sun_uniforms() -> [Vec4; 4] { SUN_UNIFORMS.with(|s| s.get()) }

pub fn clear_sun() { SUN_UNIFORMS.with(|s| s.set([Vec4::ZERO; 4])) }

/// The sun, if it casts shadows, as a narrow spot light far behind the player: draw_face and the depth test
/// then work as they do for a lamp. PC draws these; without them the sun lights every room through the roof.
/// Headset only (the atlas space is the lamps').
fn sun_caster(centre: Vec3) -> Option<PointLight> {
    if !super::vr::enabled() { return None; }
    let all = super::builtin::lights();
    let sun = super::render_settings::sun().filter(|l| l.kind == 1 && l.intensity > 0.0 && l.base.enabled && l.base.game_object().active_in_hierarchy())
        .or_else(|| all.iter().filter(|l| l.kind == 1 && l.intensity > 0.0).max_by(|a, b| a.intensity.total_cmp(&b.intensity)).cloned())?;
    if sun.shadows == 0 { return None; }
    let q = sun.base.transform().rotation();
    let (f, r, u) = (q * Vec3::Z, q * Vec3::X, q * Vec3::Y);
    let cot = SUN_BACK / SUN_RADIUS;
    Some(PointLight {
        pos: centre - f * SUN_BACK,
        range: SUN_BACK + 40.0,
        color: Vec3::ONE,
        culling_mask: sun.culling_mask,
        spot: [f.extend(cot), r.extend(0.0), u.extend(0.0), Vec4::ZERO, Vec4::ZERO],
        id: sun.base.game_object().addr(),
        // Not the full strength: PC's realtime GI bounces the sunlight round the rooms, which is not ported;
        // the part let through stands in for it.
        shadow: sun.shadow_strength.min(1.0) * 0.75,
        near: SUN_BACK - 40.0,
        cookie: 0,
        beam: None,
    })
}

/// Block `slot` in the atlas: left, top, tile size (a block is 3 x 2 tiles).
fn block(slot: usize) -> (u32, u32, u32) {
    match slot {
        SUN_SLOT => (0, 1024, 2048),
        0 => (0, 0, 512),
        1..=4 => { let k = slot as u32 - 1; (1536 + (k % 2) * 768, (k / 2) * 512, 256) }
        _ => { let k = slot as u32 - 5; ((k % 4) * 768, 1024 + (k / 4) * 512, 256) }
    }
}

struct Scene<'a> {
    renderers: &'a [Gc<MeshRenderer>],
    skinned: &'a [SkinnedDraw],
    model_rows: fn(&Mat4) -> [f32; 12],
    outside: fn(&Mat4, &Mat4, Vec3, Vec3) -> bool,
}

fn draw_face(cmds: &mut Cmds, sc: &Scene, atlas: u32, slot: usize, face: usize, l: &PointLight, clear: &mut dyn FnMut(&mut Cmds)) {
    let spot = l.spot[0].w > 0.0;
    let (r, u, f, fov) = if spot {
        let fov = 2.0 * (1.0 / l.spot[0].w).atan().to_degrees();
        (l.spot[1].truncate(), l.spot[2].truncate(), l.spot[0].truncate(), fov)
    } else {
        let (f, u) = match face {
            0 => (Vec3::X, Vec3::Y),
            1 => (Vec3::NEG_X, Vec3::Y),
            2 => (Vec3::Y, Vec3::NEG_Z),
            3 => (Vec3::NEG_Y, Vec3::Z),
            4 => (Vec3::Z, Vec3::Y),
            _ => (Vec3::NEG_Z, Vec3::Y),
        };
        (u.cross(f), u, f, FACE_FOV)
    };
    let view = Mat4::from_rotation_translation(Quat::from_mat3(&Mat3::from_cols(r, u, f)), l.pos).inverse();
    let cot = 1.0 / (fov.to_radians() * 0.5).tan();
    let (n, far) = (l.near.max(0.05), l.range.max(l.near + 0.1));
    let proj = Mat4::from_cols(
        Vec4::new(cot, 0.0, 0.0, 0.0),
        Vec4::new(0.0, cot, 0.0, 0.0),
        Vec4::new(0.0, 0.0, (far + n) / (far - n), 1.0),
        Vec4::new(0.0, 0.0, -2.0 * far * n / (far - n), 0.0),
    );
    let clip = proj * view;
    let (x, y, tile) = block(slot);
    cmds.rtarget(atlas, x + (face as u32 % 3) * tile, y + (face as u32 / 3) * tile, tile, tile);
    clear(cmds);
    cmds.view(&proj.to_cols_array(), &view.to_cols_array(), l.pos.to_array());
    let params = [[1.0, 1.0, 0.0, 0.0], [0.0; 4], [0.0, 0.0, 0.0, 2.0], [l.pos.x, l.pos.y, l.pos.z, 1.0 / l.range]];
    for rend in sc.renderers {
        if !rend.base.enabled || !rend.casts_shadows { continue; }
        let go: Gc<GameObject> = rend.base.game_object();
        if (1u32 << (go.layer as u32 & 31)) & l.culling_mask == 0 || !go.active_in_hierarchy() { continue; }
        let Some(mut mesh) = rend.current_mesh() else { continue };
        let m = go.transform.local_to_world();
        if (sc.outside)(&clip, &m, mesh.bounds_min, mesh.bounds_max) { continue; }
        for (i, mat) in rend.materials.iter().enumerate() {
            if mat.blend != Blend::Opaque { continue; }
            let sub = i.min(mesh.submeshes.len().saturating_sub(1));
            let id = mesh.host_id(sub);
            cmds.draw(id, NORMAL_EXTRUSION, 0, &(sc.model_rows)(&m), &params, &[0]);
        }
    }
    for d in sc.skinned {
        let go = d.r.base.game_object();
        if (1u32 << (go.layer as u32 & 31)) & l.culling_mask == 0 { continue; }
        if (d.model.w_axis.truncate() - l.pos).length() > l.range + 3.0 { continue; }
        for &id in &d.ids {
            cmds.draw(id, NORMAL_EXTRUSION, 0, &(sc.model_rows)(&d.model), &params, &[0]);
        }
    }
}

/// A number that changes when a caster within the lamp's reach appears, goes or moves. Characters animate without
/// moving, so while one is near the number also changes a few times a second.
fn casters_hash(sc: &Scene, l: &PointLight) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut mix = |v: u64| h = (h ^ v).wrapping_mul(0x100000001b3);
    let mut matrix = |mix: &mut dyn FnMut(u64), m: &Mat4| {
        for c in [m.x_axis, m.y_axis, m.z_axis, m.w_axis] {
            for v in [c.x, c.y, c.z] { mix((v * 50.0).round() as i64 as u64); }
        }
    };
    for rend in sc.renderers {
        if !rend.base.enabled || !rend.casts_shadows { continue; }
        let go: Gc<GameObject> = rend.base.game_object();
        if (1u32 << (go.layer as u32 & 31)) & l.culling_mask == 0 || !go.active_in_hierarchy() { continue; }
        let Some(mesh) = rend.current_mesh() else { continue };
        let m = go.transform.local_to_world();
        let c = m.transform_point3((mesh.bounds_min + mesh.bounds_max) * 0.5);
        let s = m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
        let reach = l.range + (mesh.bounds_max - mesh.bounds_min).length() * 0.5 * s;
        if (c - l.pos).length_squared() > reach * reach { continue; }
        mix(go.addr() as u64);
        matrix(&mut mix, &m);
    }
    for d in sc.skinned {
        if (d.model.w_axis.truncate() - l.pos).length() > l.range + 1.0 { continue; }
        matrix(&mut mix, &d.model);
        mix(super::time::frame_count() as u64 / 8);
    }
    h
}

/// Draws what changed. Returns (light id, what ObjLights puts in the light's up.w: 2 * block + strength).
pub fn render(
    cmds: &mut Cmds,
    renderers: &[Gc<MeshRenderer>],
    skinned: &[SkinnedDraw],
    lights: &[PointLight],
    eye: Vec3,
    model_rows: fn(&Mat4) -> [f32; 12],
    clear: &mut dyn FnMut(&mut Cmds),
    outside: fn(&Mat4, &Mat4, Vec3, Vec3) -> bool,
) -> Vec<(usize, f32)> {
    cmds.shadow_tex = 0;
    clear_sun();
    let sc = Scene { renderers, skinned, model_rows, outside };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let distance = |l: &PointLight| (l.pos - eye).length_squared() / (l.range * l.range);
        let casting: Vec<&PointLight> = lights.iter().filter(|l| l.shadow > 0.0).collect();
        let sun = sun_caster(eye);
        if casting.is_empty() && sun.is_none() { return Vec::new(); }
        if s.atlas == 0 {
            s.atlas = host::rt_create(ATLAS, ATLAS, host::RT_DEPTH | host::TEX_CLAMP | host::TEX_POINT);
            if s.atlas == 0 { return Vec::new(); }
            s.light = 0;
        }
        let atlas = s.atlas;
        let mut out = Vec::new();
        super::scene::matrix_cache(true);

        // The sun's map stands still while the player stays near its middle; it is drawn again when they have
        // walked on, the sun has turned, or (looked at every two seconds) something in it has moved.
        match sun {
            None => s.sun_at = None,
            Some(mut l) => {
                let dir = l.spot[0].truncate();
                let kept = s.sun_at.filter(|(c, d)| c.distance_squared(eye) < 36.0 && d.distance_squared(dir) < 0.0001);
                let centre = kept.map_or(eye, |k| k.0);
                l.pos = centre - dir * SUN_BACK;
                s.sun_age += 1;
                let mut draw = kept.is_none();
                if draw || s.sun_age >= 144 {
                    s.sun_age = 0;
                    let hash = casters_hash(&sc, &l);
                    draw |= hash != s.sun_hash;
                    s.sun_hash = hash;
                }
                if draw {
                    draw_face(cmds, &sc, atlas, SUN_SLOT, 0, &l, clear);
                    s.sun_at = Some((centre, dir));
                }
                let [f, r, u, ..] = l.spot;
                SUN_UNIFORMS.with(|v| v.set([l.pos.extend(1.0 / (l.range * l.range)), f, r, u.truncate().extend(l.shadow)]));
            }
        }

        // The moving light: a spot near the eye, the one already drawn kept unless another clearly beats it.
        let score = |l: &PointLight| {
            let lum = 0.299 * l.color.x + 0.587 * l.color.y + 0.114 * l.color.z;
            (if l.id == s.light { 1.3 } else { 1.0 }) * lum / (1.0 + 8.0 * distance(l))
        };
        let moving = casting
            .iter()
            .filter(|l| l.spot[0].w > 0.0 && distance(l) <= 2.25)
            .max_by(|a, b| score(a).total_cmp(&score(b)))
            .map(|l| **l);
        if let Some(l) = moving {
            draw_face(cmds, &sc, atlas, 0, 0, &l, clear);
            s.light = l.id;
            out.push((l.id, l.shadow.min(1.0)));
        }

        // The lamps, nearest first; each keeps its block for as long as it is among them.
        let mut wanted: Vec<&PointLight> = casting.iter().copied().filter(|l| Some(l.id) != moving.map(|m| m.id)).collect();
        wanted.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        // Not in the headset: with the lamps casting, rooms the player wants lit go nearly black.
        wanted.truncate(if super::vr::enabled() { 0 } else { LAMPS });
        let ids: Vec<usize> = wanted.iter().map(|l| l.id).collect();
        let mut at = Vec::with_capacity(wanted.len());
        for l in &wanted {
            let slot = match s.lamps.iter().position(|m| m.used && m.id == l.id) {
                Some(k) => k,
                None => {
                    let Some(k) = s.lamps.iter().position(|m| !m.used).or_else(|| s.lamps.iter().position(|m| !ids.contains(&m.id))) else { continue };
                    let dirty = if l.spot[0].w > 0.0 { 1 } else { 63 };
                    s.lamps[k] = Lamp { used: true, id: l.id, pos: l.pos, dir: l.spot[0].truncate(), range: l.range, dirty, ready: false, hash: casters_hash(&sc, l) };
                    k
                }
            };
            let m = &mut s.lamps[slot];
            if (m.pos - l.pos).length_squared() > 0.0004 || (m.dir - l.spot[0].truncate()).length_squared() > 0.0004 || (m.range - l.range).abs() > 0.05 {
                (m.pos, m.dir, m.range) = (l.pos, l.spot[0].truncate(), l.range);
                m.dirty = if l.spot[0].w > 0.0 { 1 } else { 63 };
                m.ready = false;
            }
            at.push((slot, **l));
        }
        // One lamp a frame is looked at again: a door that opened, something carried past.
        if !at.is_empty() {
            s.check = (s.check + 1) % at.len();
            let (slot, l) = at[s.check];
            let hash = casters_hash(&sc, &l);
            if hash != s.lamps[slot].hash {
                s.lamps[slot].hash = hash;
                s.lamps[slot].dirty = if l.spot[0].w > 0.0 { 1 } else { 63 };
            }
        }
        // New lamps first (nearest first), then the changed ones in turn.
        let mut budget = FACES_PER_FRAME;
        let start = if at.is_empty() { 0 } else { s.turn % at.len() };
        for new in [true, false] {
            for k in 0..at.len() {
                let (slot, l) = at[if new { k } else { (start + k) % at.len() }];
                if new == s.lamps[slot].ready { continue; }
                while budget > 0 && s.lamps[slot].dirty != 0 {
                    let face = s.lamps[slot].dirty.trailing_zeros() as usize;
                    draw_face(cmds, &sc, atlas, slot + 1, face, &l, clear);
                    s.lamps[slot].dirty &= !(1 << face);
                    budget -= 1;
                }
                if s.lamps[slot].dirty == 0 { s.lamps[slot].ready = true; }
            }
        }
        s.turn = s.turn.wrapping_add(1);
        for &(slot, l) in &at {
            if s.lamps[slot].ready { out.push((l.id, 2.0 * (slot as f32 + 1.0) + l.shadow.min(1.0))); }
        }
        super::scene::matrix_cache(false);
        cmds.shadow_tex = atlas;
        out
    })
}
