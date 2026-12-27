//! Unity's "Skybox/6 Sided" for the active scene's RenderSettings skybox (the game's night sky): six textured
//! faces around the camera, drawn before the scene without depth. Other skybox shaders are left to the
//! camera's clear colour.

use std::cell::RefCell;
use std::collections::HashMap;

use super::assets::{self, Value};
use super::gc::Gc;
use super::host::{self, Cmds, Vertex};
use super::render::Texture;

struct Sky {
    faces: [Option<Gc<Texture>>; 6],
    colour: [f32; 4],
    rotation: f32,
}

thread_local! {
    static SKIES: RefCell<HashMap<(u32, u32), Option<std::rc::Rc<Sky>>>> = RefCell::new(HashMap::new());
    static FACES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

const NAMES: [&str; 6] = ["_FrontTex", "_BackTex", "_LeftTex", "_RightTex", "_UpTex", "_DownTex"];
/// (centre, right, up) of each face as seen from inside, in the order of NAMES (+Z, -Z, +X, -X, +Y, -Y).
const AXES: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
    ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
    ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
];

fn prop(list: &Value, name: &str) -> Option<Value> {
    assets::prop_list(list).into_iter().find(|(k, _)| &k[..] == name).map(|(_, v)| v.clone())
}

fn load(r: assets::ObjRef) -> Option<Sky> {
    let (file, i) = assets::object(r)?;
    let props = file.objs[i as usize].value.get("m_SavedProperties").clone();
    let textures = props.get("m_TexEnvs");
    let mut faces: [Option<Gc<Texture>>; 6] = Default::default();
    for (k, name) in NAMES.iter().enumerate() {
        faces[k] = prop(textures, name)
            .and_then(|t| t.get("m_Texture").obj_ref())
            .and_then(|t| assets::texture_asset(t.entry))
            .map(|t| t.tex.clone());
    }
    faces[0].as_ref()?;
    let float = |n: &str, d: f32| prop(props.get("m_Floats"), n).map(|v| v.f32()).unwrap_or(d);
    let tint = prop(props.get("m_Colors"), "_Tint").map(|v| v.color()).unwrap_or(glam::Vec4::new(0.5, 0.5, 0.5, 0.5));
    // Linear colour space: tex_lin * tint_lin * 4.59479 * exposure, expressed on the gamma picture.
    let exposure = float("_Exposure", 1.0).max(0.0);
    let g = |t: f32| (t.max(0.0).powf(2.2) * 4.59479 * exposure).powf(1.0 / 2.2);
    Some(Sky { faces, colour: [g(tint.x), g(tint.y), g(tint.z), 1.0], rotation: float("_Rotation", 0.0).to_radians() })
}

fn face_meshes() -> Vec<u32> {
    FACES.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_empty() {
            for (c, r, u) in AXES {
                let v = |x: f32, y: f32| {
                    let p = std::array::from_fn(|a| c[a] + r[a] * (2.0 * x - 1.0) + u[a] * (2.0 * y - 1.0));
                    Vertex { pos: p, normal: [0.0, 0.0, 1.0], uv: [x, y], color: [1.0; 4] }
                };
                f.push(host::mesh_create(&[v(0.0, 0.0), v(1.0, 0.0), v(1.0, 1.0), v(0.0, 1.0)], &[0, 1, 2, 0, 2, 3]));
            }
        }
        f.clone()
    })
}

/// Draws the active scene's sky around `eye` (the view and projection are already set in `cmds`).
pub fn draw(cmds: &mut Cmds, eye: glam::Vec3, far: f32) {
    let Some(r) = assets::scene_settings().skybox else { return };
    let sky = SKIES.with(|m| m.borrow_mut().entry((r.entry, r.obj)).or_insert_with(|| load(r).map(std::rc::Rc::new)).clone());
    let Some(sky) = sky else { return };
    let size = far * 0.5;
    let (s, c) = sky.rotation.sin_cos();
    let rows = [size * c, 0.0, -size * s, eye.x, 0.0, size, 0.0, eye.y, size * s, 0.0, size * c, eye.z];
    let state = host::STATE_NO_DEPTH_TEST | host::STATE_NO_DEPTH_WRITE | host::STATE_CULL_NONE;
    for (mesh, tex) in face_meshes().into_iter().zip(sky.faces.iter()) {
        let Some(tex) = tex else { continue };
        let id = tex.m().gpu_id();
        cmds.draw(mesh, super::render::shader::UNLIT_COLOR, state, &rows, &[sky.colour], &[id]);
    }
}
