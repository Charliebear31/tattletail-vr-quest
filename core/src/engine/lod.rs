//! UnityEngine.LODGroup (class 205): each camera draws only the detail level that matches how tall the group
//! appears on screen; below the last level nothing is drawn.

use super::Gc;
use super::assets::{LoadCtx, LoadFields, Value};
use super::render::MeshRenderer;
use super::scene::{Base, Component};
use glam::Vec3;
use std::collections::HashSet;

/// QualitySettings.lodBias of the game's "Quality" level (the PC default).
const LOD_BIAS: f32 = 2.0;

struct Level {
    screen_height: f32,
    renderers: Vec<Gc<MeshRenderer>>,
}

#[derive(Default)]
pub struct LodGroup {
    pub base: Base,
    reference: Vec3,
    size: f32,
    levels: Vec<Level>,
}

impl Component for LodGroup {
    crate::component_base!(LodGroup, 0);
}

impl LoadFields for LodGroup {
    fn load_fields(self: &Gc<Self>, f: &Value, cx: &LoadCtx) {
        let s = self.m();
        s.reference = f.get("m_LocalReferencePoint").vec3();
        s.size = f.get("m_Size").f32();
        if f.has("m_Enabled") { s.base.enabled = f.get("m_Enabled").bool(); }
        s.levels = f.get("m_LODs").seq().iter().map(|l| Level {
            screen_height: l.get("screenRelativeHeight").f32(),
            renderers: l.get("renderers").seq().iter().filter_map(|r| cx.component::<MeshRenderer>(r.get("renderer"))).collect(),
        }).collect();
    }
}

pub fn register() {
    super::assets::register_builtin::<LodGroup>(205);
}

/// A set of object addresses (asked once per renderer per camera, so without the default slow hash).
pub type AddrSet = HashSet<usize, std::hash::BuildHasherDefault<super::scene::AddrHasher>>;

/// The renderers (by address) that LODGroups keep from a camera at `cam_pos` with vertical field of view
/// `fov_deg`.
pub fn hidden(cam_pos: Vec3, fov_deg: f32) -> AddrSet {
    let mut out = AddrSet::default();
    let half = (fov_deg.to_radians() * 0.5).tan();
    for g in super::scene::find_objects_of_type::<LodGroup>() {
        if !g.base.enabled { continue; }
        let t = g.base.transform();
        let scale = t.lossy_scale().abs().max_element();
        let distance = (t.local_to_world().transform_point3(g.reference) - cam_pos).length();
        let height = g.size * scale * 0.5 / (distance * half).max(1.0e-6) * LOD_BIAS;
        let chosen = g.levels.iter().position(|l| height >= l.screen_height);
        for (i, l) in g.levels.iter().enumerate() {
            if Some(i) != chosen { out.extend(l.renderers.iter().map(|r| r.addr())); }
        }
        // A renderer shared with the chosen level stays.
        if let Some(c) = chosen {
            for r in &g.levels[c].renderers { out.remove(&r.addr()); }
        }
    }
    out
}
