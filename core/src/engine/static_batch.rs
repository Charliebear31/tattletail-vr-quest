//! Unity static batching: a build's scene renderers point at a "Combined Mesh" whose vertices are in world
//! space, and each draws only the submeshes [firstSubMesh, firstSubMesh + subMeshCount) of it. At load, each
//! such renderer gets its own mesh: just those submeshes, taken back into the object's local space, so it
//! draws, culls and lights like any other renderer.

use std::collections::HashMap;

use super::assets::Loaded;
use super::builtin::MeshFilter;
use super::gc::Gc;
use super::render::{Mesh, MeshRenderer};
use glam::{Mat3, Vec3};

pub fn apply(loaded: &Loaded) {
    let cx = &loaded.cx;
    let mut done = 0usize;
    for (i, o) in cx.file.objs.iter().enumerate() {
        if o.class_id != 23 { continue; }
        let info = o.value.get("m_StaticBatchInfo");
        let (first, count) = (info.get("firstSubMesh").u32() as usize, info.get("subMeshCount").u32() as usize);
        if count == 0 { continue; }
        let Some(r) = cx.comps[i].as_ref().and_then(|s| Gc::<MeshRenderer>::from_any(&s.any)) else { continue };
        let go = r.base.game_object();
        let Some(filter) = go.get_component::<MeshFilter>() else { continue };
        let Some(combined) = filter.mesh.clone() else { continue };
        let world = go.transform.local_to_world();
        let det = world.determinant();
        if det.abs() < 1e-12 { continue; }
        let inv = world.inverse();
        let normal_to_local = Mat3::from_mat4(world).transpose();
        let mut m = Mesh::default();
        m.name = combined.name.clone();
        let mut remap: HashMap<u32, u32> = HashMap::new();
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for sub in combined.submeshes.iter().skip(first).take(count) {
            let mut tris = Vec::with_capacity(sub.len());
            for &v in sub {
                let n = match remap.get(&v) {
                    Some(&n) => n,
                    None => {
                        let k = v as usize;
                        let n = m.vertices.len() as u32;
                        let p = inv.transform_point3(combined.vertices.get(k).copied().unwrap_or(Vec3::ZERO));
                        lo = lo.min(p);
                        hi = hi.max(p);
                        m.vertices.push(p);
                        if let Some(&nr) = combined.normals.get(k) { m.normals.push((normal_to_local * nr).normalize_or_zero()); }
                        if let Some(&uv) = combined.uv.get(k) { m.uv.push(uv); }
                        if let Some(&c) = combined.colors.get(k) { m.colors.push(c); }
                        remap.insert(v, n);
                        n
                    }
                };
                tris.push(n);
            }
            // Batching flips the winding of mirrored objects; drawing with the mirrored matrix needs it back.
            if det < 0.0 { for t in tris.chunks_exact_mut(3) { t.swap(1, 2); } }
            m.submeshes.push(tris);
        }
        if m.vertices.is_empty() { continue; }
        m.bounds_min = lo;
        m.bounds_max = hi;
        let mesh = Mesh::new();
        let target = mesh.m();
        target.name = m.name.clone();
        target.vertices = std::mem::take(&mut m.vertices);
        target.normals = std::mem::take(&mut m.normals);
        target.uv = std::mem::take(&mut m.uv);
        target.colors = std::mem::take(&mut m.colors);
        target.submeshes = std::mem::take(&mut m.submeshes);
        target.bounds_min = lo;
        target.bounds_max = hi;
        filter.m().mesh = Some(mesh);
        done += 1;
    }
    if done > 0 { crate::info!("static batches: {done} renderers given their own mesh"); }
}
