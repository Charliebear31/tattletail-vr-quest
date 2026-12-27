//! Meshes, materials, MeshRenderer, Camera, Light, and the per-frame draw list sent to the host.
//! Shaders are a fixed set implemented by the host (PC GLSL / Wii U GX2), one per game shader family;
//! a Material carries the shader id, its vec4 parameters and up to 8 textures.

use super::gc::Gc;
use super::host::{self, Cmds, Vertex};
use super::scene::{world, Base, Component, GameObject};
use glam::{Mat4, Quat, Vec3, Vec4};

/// Host shader ids. 0, 1, 3, 4 are the DEV shaders in host/shaders.h; the game's own shaders (translated
/// from the Unity build, host/shaders_game.h) and their material slot tables are in shader_table.rs.
pub mod shader {
    pub use super::super::shader_table::*;
    pub const UNLIT_COLOR: u32 = 0;
    pub const LIT: u32 = 1;
    pub const SKY: u32 = 3;
    pub const UI: u32 = 4;
    // Engine shaders after the game table (host/shaders.h JG_SHADER_*; ids 96+ so the generated table can
    // grow (BTB2 took it to 67); shader_table tests check it stays below FIRST_ENGINE_SHADER).
    pub const FIRST_ENGINE_SHADER: u32 = 96;
    /// glTFast's default glTF material (gltf_import.rs): tex0 * color * vertex color, alpha cutoff.
    pub const GLTF_LIT: u32 = 96;
    /// Unity built-in Particles/Standard Unlit + Surface (particles.rs particle_material_from_yaml).
    pub const PARTICLE: u32 = 97;
    /// TextMeshPro SDF text (ui/draw.rs documents the params).
    pub const UI_SDF: u32 = 98;
    /// VR: the player's hands (vr_player.rs).
    pub const GHOST: u32 = 99;
}

thread_local! {
    static MESHES_TO_DESTROY: std::cell::RefCell<Vec<Gc<Mesh>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs the `Object.Destroy(mesh)` calls of this frame.
pub fn flush_destroyed_meshes() {
    let l = MESHES_TO_DESTROY.with(|l| std::mem::take(&mut *l.borrow_mut()));
    for m in l { m.m().destroy(); }
}

/// UnityEngine.Mesh (CPU copy + the host's GPU copy, uploaded lazily).
#[derive(Default)]
pub struct Mesh {
    pub name: String,
    pub vertices: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uv: Vec<[f32; 2]>,
    /// `mesh.uv2` (second UV set). Stored for the scripts; no shader the ports draw reads TEXCOORD1, so it is
    /// not uploaded (PORT: the host vertex format has one UV set).
    pub uv2: Vec<[f32; 2]>,
    pub colors: Vec<Vec4>,
    /// One index list per submesh.
    pub submeshes: Vec<Vec<u32>>,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    /// Skinning data (Mesh.bindposes / boneWeights / blend shapes), used by SkinnedMeshRenderer.
    pub bindposes: Vec<Mat4>,
    pub bone_weights: Vec<super::skinning::BoneWeight>,
    pub blend_shapes: Vec<super::skinning::BlendShape>,
    host_ids: Vec<u32>,
    dirty: bool,
    /// `bounds_min/max` match the vertices (a culled mesh stays `dirty`, never uploaded: without this its
    /// bounds were recalculated from every vertex every frame).
    bounds_fresh: bool,
    /// `Object.Destroy(mesh)` ran: the mesh draws nothing (`destroy()`); Unity's `mesh == null` is true for it.
    pub destroyed: bool,
}

impl Mesh {
    pub fn new() -> Gc<Mesh> {
        let mut m = Mesh::default();
        m.dirty = true; m.bounds_fresh = false;
        Gc::new(m)
    }
    pub fn set_triangles(&mut self, tris: Vec<u32>, sub: usize) {
        if self.submeshes.len() <= sub { self.submeshes.resize(sub + 1, Vec::new()); }
        self.submeshes[sub] = tris;
        self.dirty = true; self.bounds_fresh = false;
    }
    pub fn mark_dirty(&mut self) { self.dirty = true; self.bounds_fresh = false; }
    /// `Object.Instantiate(mesh)` / MeshFilter.mesh's first-access copy: same data, its own GPU copy.
    pub fn clone_mesh(&self) -> Gc<Mesh> {
        Gc::new(Mesh {
            name: self.name.clone(),
            vertices: self.vertices.clone(),
            normals: self.normals.clone(),
            uv: self.uv.clone(),
            uv2: self.uv2.clone(),
            colors: self.colors.clone(),
            submeshes: self.submeshes.clone(),
            bounds_min: self.bounds_min,
            bounds_max: self.bounds_max,
            bindposes: self.bindposes.clone(),
            bone_weights: self.bone_weights.clone(),
            blend_shapes: self.blend_shapes.clone(),
            host_ids: Vec::new(),
            dirty: true,
            bounds_fresh: false,
            destroyed: false,
        })
    }
    /// `mesh.Clear()`.
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.normals.clear();
        self.uv.clear();
        self.uv2.clear();
        self.colors.clear();
        self.submeshes.clear();
        self.bone_weights.clear();
        self.dirty = true; self.bounds_fresh = false;
    }
    /// `mesh.subMeshCount`.
    pub fn sub_mesh_count(&self) -> usize { self.submeshes.len() }
    /// `mesh.triangles` (all submeshes concatenated, like Unity's getter).
    pub fn triangles(&self) -> Vec<u32> { self.submeshes.concat() }
    /// `mesh.vertices = v` and friends mark the GPU copy stale.
    pub fn set_vertices(&mut self, v: Vec<Vec3>) { self.vertices = v; self.dirty = true; self.bounds_fresh = false; }
    pub fn set_normals(&mut self, v: Vec<Vec3>) { self.normals = v; self.dirty = true; self.bounds_fresh = false; }
    pub fn set_uv(&mut self, v: Vec<[f32; 2]>) { self.uv = v; self.dirty = true; self.bounds_fresh = false; }
    /// `mesh.uv2 = v` (Unity checks the length against the vertex count, like `uv`).
    pub fn set_uv2(&mut self, v: Vec<[f32; 2]>) {
        if !v.is_empty() && v.len() != self.vertices.len() {
            crate::error!("Mesh.uv2 is out of bounds. The supplied array needs to be the same size as the Mesh.vertices array.");
            return;
        }
        self.uv2 = v;
    }
    /// `Object.DestroyImmediate(mesh)`: frees the data; renderers that still hold it draw nothing.
    pub fn destroy(&mut self) {
        self.clear();
        self.destroyed = true;
    }
    /// `Object.Destroy(mesh)`: destroyed at the end of the frame, with the other deferred destroys
    /// (`flush_destroyed_meshes`, engine tick).
    pub fn destroy_later(m: &Gc<Mesh>) { MESHES_TO_DESTROY.with(|l| l.borrow_mut().push(m.clone())); }
    pub fn set_colors(&mut self, v: Vec<Vec4>) { self.colors = v; self.dirty = true; self.bounds_fresh = false; }
    pub fn recalculate_bounds(&mut self) {
        self.bounds_fresh = true;
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for v in &self.vertices { lo = lo.min(*v); hi = hi.max(*v); }
        if self.vertices.is_empty() { lo = Vec3::ZERO; hi = Vec3::ZERO; }
        self.bounds_min = lo;
        self.bounds_max = hi;
    }
    pub fn recalculate_normals(&mut self) {
        let mut n = vec![Vec3::ZERO; self.vertices.len()];
        for sm in &self.submeshes {
            for t in sm.chunks_exact(3) {
                let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
                let f = (self.vertices[b] - self.vertices[a]).cross(self.vertices[c] - self.vertices[a]);
                n[a] += f;
                n[b] += f;
                n[c] += f;
            }
        }
        self.normals = n.into_iter().map(|v| v.normalize_or_zero()).collect();
        self.dirty = true; self.bounds_fresh = false;
    }
    /// The host mesh for a submesh, uploading if changed.
    pub fn host_id(&mut self, sub: usize) -> u32 {
        if self.dirty {
            for id in self.host_ids.drain(..) { host::mesh_free(id); }
            let verts: Vec<Vertex> = (0..self.vertices.len())
                .map(|i| Vertex {
                    pos: self.vertices[i].to_array(),
                    normal: self.normals.get(i).copied().unwrap_or(Vec3::Y).to_array(),
                    uv: self.uv.get(i).copied().unwrap_or([0.0, 0.0]),
                    color: self.colors.get(i).copied().unwrap_or(Vec4::ONE).to_array(),
                })
                .collect();
            for sm in &self.submeshes {
                self.host_ids.push(host::mesh_create(&verts, sm));
            }
            self.dirty = false;
        }
        self.host_ids.get(sub).copied().unwrap_or(0)
    }
}

impl Drop for Mesh {
    fn drop(&mut self) { for id in self.host_ids.drain(..) { host::mesh_free(id); } }
}

/// UnityEngine.Texture2D (RGBA8), and RenderTexture (`render_target`, see `Texture::render_texture`).
pub struct Texture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub host_id: u32,
    /// CPU copy (RGBA8, bottom row first like Unity's GetPixels) for textures made by script
    /// (`new Texture2D`, SetPixel(s) + Apply). Pack textures keep none (not readable).
    pub pixels: Option<Vec<u8>>,
    /// FilterMode.Point.
    pub point: bool,
    /// TextureWrapMode.Clamp.
    pub clamp: bool,
    pub mips: bool,
    /// A RenderTexture: `host_id` is a host render target (host::rt_create), made on first use by `gpu_id`
    /// (so filterMode/wrapMode/size set right after `new RenderTexture` apply), drawn into by cameras with it as
    /// `target_texture` and by Graphics.Blit, sampled like any texture.
    pub render_target: bool,
    /// RenderTexture depth bits (0, 16, 24).
    pub depth: u32,
    /// RenderTextureFormat.ARGBHalf / DefaultHDR (host RGBA16F target): the buffer of an HDR camera with image
    /// effects, so values over 1 reach the effects (ScreenFilter's saturation) like in Unity.
    pub hdr: bool,
    /// What the host copy was made with: (width, height, flags) for a render target, flags for a texture.
    host_made: (u32, u32, u32),
}

impl Texture {
    /// A texture record with no host texture yet.
    pub fn blank(name: &str, w: u32, h: u32) -> Texture {
        Texture { name: name.into(), width: w, height: h, host_id: 0, pixels: None, point: false, clamp: false, mips: false, render_target: false, depth: 0, hdr: false, host_made: (0, 0, 0) }
    }
    fn sample_flags(&self) -> u32 { (if self.clamp { host::TEX_CLAMP } else { 0 }) | (if self.point { host::TEX_POINT } else { 0 }) }
    /// The host texture id to draw with. A RenderTexture's target is created here on first use (and made again
    /// when its size or depth changed or it was `release`d); changed filter/wrap bits are sent to the host.
    pub fn gpu_id(&mut self) -> u32 {
        let flags = self.sample_flags();
        if self.render_target {
            let want = flags | if self.depth > 0 { host::RT_DEPTH } else { 0 } | if self.hdr { host::RT_HALF } else { 0 };
            let (w, h) = (self.width.max(1), self.height.max(1));
            if self.host_id != 0 && (self.host_made.0 != w || self.host_made.1 != h || (self.host_made.2 ^ want) & (host::RT_DEPTH | host::RT_HALF) != 0) {
                host::tex_free(self.host_id);
                self.host_id = 0;
            }
            if self.host_id == 0 {
                self.host_id = host::rt_create(w, h, want);
                self.host_made = (w, h, want);
                if self.host_id == 0 { crate::warn!("RenderTexture '{}' {w}x{h}: the host could not make it", self.name); }
            } else if self.host_made.2 != want {
                host::tex_flags(self.host_id, flags);
                self.host_made.2 = want;
            }
        } else if self.host_id != 0 && self.host_made.2 != flags {
            host::tex_flags(self.host_id, flags);
            self.host_made.2 = flags;
        }
        self.host_id
    }
    /// `RenderTexture.Release()`: frees the GPU target (made again when next drawn into or shown).
    pub fn release(&mut self) {
        if self.render_target && self.host_id != 0 {
            host::tex_free(self.host_id);
            self.host_id = 0;
        }
    }
    /// `RenderTexture.IsCreated()`.
    pub fn is_created(&self) -> bool { self.host_id != 0 }
    /// `RenderTexture.Create()`.
    pub fn create(&mut self) -> bool { self.gpu_id() != 0 }
    pub fn from_rgba(name: &str, w: u32, h: u32, rgba: &[u8], mips: bool, clamp: bool) -> Gc<Texture> {
        let mut t = Texture::blank(name, w, h);
        t.host_id = host::tex_create(w, h, rgba, mips, clamp);
        t.mips = mips;
        t.clamp = clamp;
        t.host_made.2 = t.sample_flags();
        Gc::new(t)
    }
    /// from_rgba for normal maps and masks (host::tex_create_data).
    pub fn from_rgba_data(name: &str, w: u32, h: u32, rgba: &[u8], mips: bool, clamp: bool) -> Gc<Texture> {
        let mut t = Texture::blank(name, w, h);
        t.host_id = host::tex_create_data(w, h, rgba, mips, clamp);
        t.mips = mips;
        t.clamp = clamp;
        t.host_made.2 = t.sample_flags();
        Gc::new(t)
    }
    /// FilterMode.Point, no mips (pixel-font atlases).
    pub fn from_rgba_point(name: &str, w: u32, h: u32, rgba: &[u8], clamp: bool) -> Gc<Texture> {
        let mut t = Texture::blank(name, w, h);
        t.host_id = host::tex_create_point(w, h, rgba, clamp);
        t.point = true;
        t.clamp = clamp;
        t.host_made.2 = t.sample_flags();
        Gc::new(t)
    }
    /// `new Texture2D(w, h)` (RGBA32, mipChain true, readable). Unity fills a new texture with
    /// (205, 205, 205, 205) before the first SetPixels; nothing is on the GPU until `apply()`.
    pub fn new_2d(w: u32, h: u32) -> Gc<Texture> { Self::new_2d_opts(w, h, true) }
    /// `new Texture2D(w, h, format, mipChain)`.
    pub fn new_2d_opts(w: u32, h: u32, mips: bool) -> Gc<Texture> {
        let px = vec![205u8; (w * h * 4) as usize];
        let mut t = Texture::blank("", w, h);
        t.pixels = Some(px);
        t.mips = mips;
        let t = Gc::new(t);
        t.m().apply();
        t
    }
    /// `new RenderTexture(w, h, depth)`. PORT: wrap Clamp (bilinear edges of a pixel-art picture never wrap).
    pub fn render_texture(w: u32, h: u32, depth: u32) -> Gc<Texture> {
        let mut t = Texture::blank("", w, h);
        t.render_target = true;
        t.clamp = true;
        t.depth = depth;
        Gc::new(t)
    }
    /// `texture is RenderTexture`.
    pub fn is_render_texture(&self) -> bool { self.render_target }
    /// `filterMode = Point / Bilinear` (applies at the next upload).
    pub fn set_filter_point(&mut self, point: bool) { if self.point != point { self.point = point; self.reupload(); } }
    /// `wrapMode = Clamp / Repeat` (applies at the next upload).
    pub fn set_clamp(&mut self, clamp: bool) { if self.clamp != clamp { self.clamp = clamp; self.reupload(); } }
    fn reupload(&mut self) { if self.pixels.is_some() { self.apply(); } }
    /// The CPU copy (RGBA8, bottom row first), made (grey) when missing: Texture2D.ReadPixels writes here.
    pub fn cpu_pixels(&mut self) -> &mut Vec<u8> { self.px() }
    fn px(&mut self) -> &mut Vec<u8> {
        let n = (self.width * self.height * 4) as usize;
        let p = self.pixels.get_or_insert_with(|| vec![205u8; n]);
        if p.len() != n { p.resize(n, 205); }
        p
    }
    /// `SetPixel(x, y, color)` (x, y from the bottom-left; Repeat wraps, Clamp clamps, like Unity).
    pub fn set_pixel(&mut self, x: i32, y: i32, c: Vec4) {
        let (w, h) = (self.width as i32, self.height as i32);
        if w == 0 || h == 0 { return; }
        let (x, y) = if self.clamp { (x.clamp(0, w - 1), y.clamp(0, h - 1)) } else { (x.rem_euclid(w), y.rem_euclid(h)) };
        let i = ((y * w + x) * 4) as usize;
        let b = color_to_rgba8(c);
        self.px()[i..i + 4].copy_from_slice(&b);
    }
    /// `GetPixel(x, y)`.
    pub fn get_pixel(&mut self, x: i32, y: i32) -> Vec4 {
        let (w, h) = (self.width as i32, self.height as i32);
        if w == 0 || h == 0 { return Vec4::ZERO; }
        let (x, y) = if self.clamp { (x.clamp(0, w - 1), y.clamp(0, h - 1)) } else { (x.rem_euclid(w), y.rem_euclid(h)) };
        let i = ((y * w + x) * 4) as usize;
        let p = &self.px()[i..i + 4];
        Vec4::new(p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0)
    }
    /// `GetPixelBilinear(u, v)`.
    pub fn get_pixel_bilinear(&mut self, u: f32, v: f32) -> Vec4 {
        let fx = u * self.width as f32 - 0.5;
        let fy = v * self.height as f32 - 0.5;
        let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let a = self.get_pixel(x0, y0).lerp(self.get_pixel(x0 + 1, y0), tx);
        let b = self.get_pixel(x0, y0 + 1).lerp(self.get_pixel(x0 + 1, y0 + 1), tx);
        a.lerp(b, ty)
    }
    /// `SetPixels(colors)` (whole texture, bottom row first).
    pub fn set_pixels(&mut self, colors: &[Vec4]) {
        let p = self.px();
        for (i, c) in colors.iter().enumerate().take(p.len() / 4) { p[i * 4..i * 4 + 4].copy_from_slice(&color_to_rgba8(*c)); }
    }
    /// `SetPixels(x, y, w, h, colors)`.
    pub fn set_pixels_rect(&mut self, x: i32, y: i32, bw: i32, bh: i32, colors: &[Vec4]) {
        for j in 0..bh { for i in 0..bw { if let Some(c) = colors.get((j * bw + i) as usize) { self.set_pixel(x + i, y + j, *c); } } }
    }
    /// `SetPixels32(colors)` (RGBA bytes per pixel).
    pub fn set_pixels32(&mut self, colors: &[[u8; 4]]) {
        let p = self.px();
        for (i, c) in colors.iter().enumerate().take(p.len() / 4) { p[i * 4..i * 4 + 4].copy_from_slice(c); }
    }
    /// `GetPixels()`.
    pub fn get_pixels(&mut self) -> Vec<Vec4> {
        self.px().chunks_exact(4).map(|p| Vec4::new(p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0)).collect()
    }
    /// `Resize(w, h)` / `Reinitialize` (contents undefined -> grey).
    pub fn resize(&mut self, w: u32, h: u32) {
        self.width = w;
        self.height = h;
        self.pixels = Some(vec![205u8; (w * h * 4) as usize]);
    }
    /// `Apply()`: uploads the CPU copy (bottom row first, the pack's order too: converter/src/tex.rs).
    pub fn apply(&mut self) {
        if self.render_target { return; }
        let (w, h) = (self.width, self.height);
        if w == 0 || h == 0 { return; }
        let px = self.px().clone();
        host::tex_free(self.host_id);
        self.host_id = if self.point { host::tex_create_point(w, h, &px, self.clamp) } else { host::tex_create(w, h, &px, self.mips, self.clamp) };
        self.host_made.2 = self.sample_flags();
    }
}
impl Drop for Texture {
    fn drop(&mut self) { host::tex_free(self.host_id) }
}

fn color_to_rgba8(c: Vec4) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    [q(c.x), q(c.y), q(c.z), q(c.w)]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Blend {
    #[default]
    Opaque,
    /// SrcAlpha, OneMinusSrcAlpha
    Alpha,
    /// SrcAlpha, One
    Add,
    /// One, One
    AddOne,
    /// One, OneMinusSrcAlpha
    Premultiply,
    /// DstColor, One
    DstColorOne,
    /// SrcAlpha, One, reverse subtract (Particles/Standard "Subtractive").
    Sub,
    /// DstColor, Zero (Particles/Standard "Modulate").
    Mul,
    /// One, OneMinusSrcColor (Unity 4 Particles/Additive (Soft)).
    SoftAdd,
}

/// UnityEngine.Material: shader + named properties, flattened into the shader's parameter slots.
#[derive(Clone)]
pub struct Material {
    pub name: String,
    pub shader: u32,
    pub blend: Blend,
    pub cull: u32,
    pub depth_write: bool,
    pub ztest_always: bool,
    pub render_queue: i32,
    pub params: [[f32; 4]; 16],
    pub textures: [Option<Gc<Texture>>; 8],
    /// Property name -> param slot / texture slot (shader_table.rs). A slot below 16 is a whole vec4
    /// (Floats in .x); 16 + 4 * n + lane is one float lane of params[n].
    pub slots: &'static [(&'static str, u8)],
    pub tex_slots: &'static [(&'static str, u8)],
    /// Properties set by script that the host shader has no slot for (Unity keeps them in the material's
    /// property sheet, so Get* returns them): vectors / colours / floats / ints (ints are floats, Unity 2019).
    pub extra: std::collections::BTreeMap<String, Vec4>,
    pub extra_tex: std::collections::BTreeMap<String, Option<Gc<Texture>>>,
    /// SetVectorArray / SetFloatArray / SetMatrix values (the host shaders read none: PORT).
    pub arrays: std::collections::BTreeMap<String, Vec<Vec4>>,
    pub matrices: std::collections::BTreeMap<String, Mat4>,
    /// Shader keywords switched on by script (EnableKeyword), for IsKeywordEnabled.
    pub keywords: Vec<String>,
    /// The Unity shader name (Shader.Find / material.shader.name).
    pub shader_name: String,
}

impl Default for Material {
    fn default() -> Self {
        let mut params = [[0.0; 4]; 16];
        params[0] = [1.0; 4];
        Material {
            name: String::new(),
            shader: shader::LIT,
            blend: Blend::Opaque,
            cull: 2,
            depth_write: true,
            ztest_always: false,
            render_queue: 2000,
            params,
            textures: Default::default(),
            slots: &[("_Color", 0)],
            tex_slots: &[("_MainTex", 0)],
            extra: Default::default(),
            extra_tex: Default::default(),
            arrays: Default::default(),
            matrices: Default::default(),
            keywords: Vec::new(),
            shader_name: String::new(),
        }
    }
}

thread_local! {
    /// Material instances made by `renderer.material(s)`: material address -> (the material, owning renderer
    /// address). Unity copies a renderer's material once; later `.material` calls return that same copy until
    /// a script assigns another (shared) material.
    static INSTANCES: std::cell::RefCell<std::collections::HashMap<usize, (super::gc::WeakGc<Material>, usize)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

impl Material {
    pub fn clone_gc(m: &Gc<Material>) -> Gc<Material> { Gc::new((**m).clone()) }
    /// `renderer.material` / `renderer.materials[i]` for renderer `owner` (its component address): `m` itself
    /// when it already is this renderer's instance, else a new copy recorded as its instance.
    pub fn instance_for(owner: usize, m: &Gc<Material>) -> Gc<Material> {
        let mine = INSTANCES.with(|t| {
            let mut t = t.borrow_mut();
            match t.get(&m.addr()) {
                Some((w, o)) => match w.upgrade() {
                    Some(x) if Gc::ptr_eq(&x, m) => *o == owner,
                    _ => { t.remove(&m.addr()); false }
                },
                None => false,
            }
        });
        if mine { return m.clone(); }
        let c = Material::clone_gc(m);
        INSTANCES.with(|t| {
            let mut t = t.borrow_mut();
            if t.len() > 4096 { t.retain(|_, (w, _)| w.upgrade().is_some()); }
            t.insert(c.addr(), (c.downgrade(), owner));
        });
        c
    }
    /// `new Material(source)`.
    pub fn new_from(src: &Material) -> Gc<Material> { Gc::new(src.clone()) }
    /// `material.shader = shader` for the Unity shader `name`: the host shader that stands for it, its pass
    /// state and render queue. Like Unity, property values the material already holds are kept by name;
    /// properties new to it get the shader's defaults. No host shader: only the name changes (logged).
    pub fn set_shader_named(&mut self, name: &str) {
        let Some(def) = super::assets::shader_def_for(name) else {
            crate::warn!("material.shader = {name}: no host shader");
            self.shader_name = name.to_string();
            return;
        };
        let mut vals: Vec<(&'static str, Vec4)> = Vec::new();
        for &(n, _) in self.slots.iter() { vals.push((n, self.get_vector(n))); }
        let mut texs: Vec<(&'static str, Option<Gc<Texture>>)> = Vec::new();
        for &(n, _) in self.tex_slots.iter() { texs.push((n, self.get_texture(n))); }
        let fresh = super::shader_table::material(def);
        self.shader = fresh.shader;
        self.blend = fresh.blend;
        self.cull = fresh.cull;
        self.depth_write = fresh.depth_write;
        self.ztest_always = fresh.ztest_always;
        self.render_queue = fresh.render_queue;
        self.params = fresh.params;
        self.slots = fresh.slots;
        self.tex_slots = fresh.tex_slots;
        self.textures = Default::default();
        self.shader_name = name.to_string();
        // Extras the old shader had no slot for may have one now.
        let extra = std::mem::take(&mut self.extra);
        let extra_tex = std::mem::take(&mut self.extra_tex);
        for (n, v) in vals { self.set_vector(n, v); }
        for (n, t) in texs { self.set_texture(n, t); }
        for (n, v) in extra { self.set_vector(&n, v); }
        for (n, t) in extra_tex { self.set_texture(&n, t); }
    }
    fn slot(&self, name: &str) -> Option<(usize, Option<usize>)> {
        self.slots.iter().find(|(n, _)| *n == name).map(|(_, s)| {
            if *s < 16 { (*s as usize, None) } else { let k = (*s - 16) as usize; (k / 4, Some(k % 4)) }
        })
    }
    pub fn set_vector(&mut self, name: &str, v: Vec4) {
        match self.slot(name) {
            Some((s, None)) => self.params[s] = v.to_array(),
            Some((s, Some(l))) => self.params[s][l] = v.x,
            None => { self.extra.insert(name.to_string(), v); }
        }
    }
    pub fn get_vector(&self, name: &str) -> Vec4 {
        match self.slot(name) {
            Some((s, None)) => Vec4::from_array(self.params[s]),
            Some((s, Some(l))) => Vec4::new(self.params[s][l], 0.0, 0.0, 0.0),
            None => self.extra.get(name).copied().unwrap_or(Vec4::ZERO),
        }
    }
    pub fn set_color(&mut self, name: &str, c: Vec4) { self.set_vector(name, c) }
    pub fn get_color(&self, name: &str) -> Vec4 { self.get_vector(name) }
    /// `material.color` (`_Color`).
    pub fn color(&self) -> Vec4 { self.get_vector("_Color") }
    pub fn set_main_color(&mut self, c: Vec4) { self.set_vector("_Color", c) }
    pub fn set_float(&mut self, name: &str, f: f32) {
        match self.slot(name) {
            Some((s, l)) => self.params[s][l.unwrap_or(0)] = f,
            None => { self.extra.insert(name.to_string(), Vec4::new(f, 0.0, 0.0, 0.0)); }
        }
    }
    pub fn get_float(&self, name: &str) -> f32 {
        match self.slot(name) {
            Some((s, l)) => self.params[s][l.unwrap_or(0)],
            None => self.extra.get(name).map(|v| v.x).unwrap_or(0.0),
        }
    }
    /// `SetInt` / `GetInt` (stored as floats, like Unity 2019).
    pub fn set_int(&mut self, name: &str, v: i32) { self.set_float(name, v as f32) }
    pub fn get_int(&self, name: &str) -> i32 { self.get_float(name) as i32 }
    /// `HasProperty(name)`: a host shader slot, or a value set by script.
    pub fn has_property(&self, name: &str) -> bool {
        self.slot(name).is_some() || self.tex_slots.iter().any(|(n, _)| *n == name) || self.extra.contains_key(name) || self.extra_tex.contains_key(name)
    }
    /// Material.EnableKeyword / DisableKeyword for the keywords the host shader reads (shader_table.rs).
    pub fn set_keyword(&mut self, name: &str, on: bool) {
        self.keywords.retain(|k| k != name);
        if on { self.keywords.push(name.to_string()); }
        if self.slot(name).is_some() { self.set_float(name, if on { 1.0 } else { 0.0 }) }
    }
    pub fn enable_keyword(&mut self, name: &str) { self.set_keyword(name, true) }
    pub fn disable_keyword(&mut self, name: &str) { self.set_keyword(name, false) }
    pub fn is_keyword_enabled(&self, name: &str) -> bool {
        self.keywords.iter().any(|k| k == name) || (self.slot(name).is_some() && self.get_float(name) != 0.0)
    }
    pub fn set_texture(&mut self, name: &str, t: Option<Gc<Texture>>) {
        match self.tex_slots.iter().find(|(n, _)| *n == name) {
            Some((_, s)) => self.textures[*s as usize] = t,
            None => { self.extra_tex.insert(name.to_string(), t); }
        }
    }
    /// `GetTexture(name)`.
    pub fn get_texture(&self, name: &str) -> Option<Gc<Texture>> {
        match self.tex_slots.iter().find(|(n, _)| *n == name) {
            Some((_, s)) => self.textures[*s as usize].clone(),
            None => self.extra_tex.get(name).cloned().flatten(),
        }
    }
    /// `material.mainTexture` (`_MainTex`).
    pub fn main_texture(&self) -> Option<Gc<Texture>> { self.get_texture("_MainTex") }
    pub fn set_main_texture(&mut self, t: Option<Gc<Texture>>) { self.set_texture("_MainTex", t) }
    /// `GetTextureScale(name)`: the xy of `<name>_ST` (1, 1 when never set).
    pub fn get_texture_scale(&self, name: &str) -> glam::Vec2 {
        let st = format!("{name}_ST");
        if self.has_property(&st) { self.get_vector(&st).truncate().truncate() } else { glam::Vec2::ONE }
    }
    /// `GetTextureOffset(name)`: the zw of `<name>_ST`.
    pub fn get_texture_offset(&self, name: &str) -> glam::Vec2 {
        let st = format!("{name}_ST");
        if self.has_property(&st) { let v = self.get_vector(&st); glam::Vec2::new(v.z, v.w) } else { glam::Vec2::ZERO }
    }
    pub fn set_texture_scale(&mut self, name: &str, s: glam::Vec2) {
        let o = self.get_texture_offset(name);
        self.set_vector(&format!("{name}_ST"), Vec4::new(s.x, s.y, o.x, o.y));
    }
    pub fn set_texture_offset(&mut self, name: &str, o: glam::Vec2) {
        let s = self.get_texture_scale(name);
        self.set_vector(&format!("{name}_ST"), Vec4::new(s.x, s.y, o.x, o.y));
    }
    /// `mainTextureScale` / `mainTextureOffset`.
    pub fn main_texture_scale(&self) -> glam::Vec2 { self.get_texture_scale("_MainTex") }
    pub fn set_main_texture_scale(&mut self, s: glam::Vec2) { self.set_texture_scale("_MainTex", s) }
    pub fn main_texture_offset(&self) -> glam::Vec2 { self.get_texture_offset("_MainTex") }
    pub fn set_main_texture_offset(&mut self, o: glam::Vec2) { self.set_texture_offset("_MainTex", o) }
    /// `SetVectorArray` / `GetVectorArray` (PORT: no host shader reads arrays; kept for scripts).
    pub fn set_vector_array(&mut self, name: &str, v: &[Vec4]) { self.arrays.insert(name.to_string(), v.to_vec()); }
    pub fn get_vector_array(&self, name: &str) -> Vec<Vec4> { self.arrays.get(name).cloned().unwrap_or_default() }
    /// `SetFloatArray` (as x lanes of a vector array).
    pub fn set_float_array(&mut self, name: &str, v: &[f32]) { self.arrays.insert(name.to_string(), v.iter().map(|f| Vec4::new(*f, 0.0, 0.0, 0.0)).collect()); }
    pub fn get_float_array(&self, name: &str) -> Vec<f32> { self.arrays.get(name).map(|a| a.iter().map(|v| v.x).collect()).unwrap_or_default() }
    /// `SetMatrix` / `GetMatrix`.
    pub fn set_matrix(&mut self, name: &str, m: Mat4) { self.matrices.insert(name.to_string(), m); }
    pub fn get_matrix(&self, name: &str) -> Mat4 { self.matrices.get(name).copied().unwrap_or(Mat4::IDENTITY) }
    /// `material.renderQueue`.
    pub fn set_render_queue(&mut self, q: i32) { self.render_queue = q; }
    /// `CopyPropertiesFromMaterial(src)`: every value, keeping this material's shader.
    pub fn copy_properties_from(&mut self, src: &Material) {
        if self.shader == src.shader { self.params = src.params; self.textures = src.textures.clone(); }
        else {
            for (n, _) in src.slots { let v = src.get_vector(n); self.set_vector(n, v); }
            for (n, _) in src.tex_slots { let t = src.get_texture(n); self.set_texture(n, t); }
        }
        for (k, v) in &src.extra { self.extra.insert(k.clone(), *v); }
        for (k, v) in &src.extra_tex { self.extra_tex.insert(k.clone(), v.clone()); }
        self.arrays.extend(src.arrays.iter().map(|(k, v)| (k.clone(), v.clone())));
        self.matrices.extend(src.matrices.iter().map(|(k, v)| (k.clone(), *v)));
        self.keywords = src.keywords.clone();
    }
    /// `Lerp(a, b, t)`: colours and floats of the host slots.
    pub fn lerp(&mut self, a: &Material, b: &Material, t: f32) {
        for i in 0..16 { for l in 0..4 { self.params[i][l] = a.params[i][l] + (b.params[i][l] - a.params[i][l]) * t; } }
    }
    /// Applies a MaterialPropertyBlock over this material's values (draw-time copy).
    pub fn with_block(&self, b: &MaterialPropertyBlock) -> Material {
        let mut m = self.clone();
        for (k, v) in &b.values { m.set_vector(k, *v); }
        for (k, t) in &b.textures { m.set_texture(k, t.clone()); }
        m
    }
    /// Host draw state bits (blend, depth write, cull).
    pub fn render_state(&self) -> u32 { self.state() }
    /// Host draw state bits (blend, depth write, depth test, cull).
    pub fn state(&self) -> u32 {
        let mut s = match self.blend {
            Blend::Opaque => 0,
            Blend::Alpha => host::STATE_BLEND_ALPHA,
            Blend::Add => host::STATE_BLEND_ADD,
            Blend::AddOne => host::STATE_BLEND_ONE_ONE,
            Blend::Premultiply => host::STATE_BLEND_PREMUL,
            Blend::DstColorOne => host::STATE_BLEND_DSTCOLOR_ONE,
            Blend::Sub => host::STATE_BLEND_SUB,
            Blend::Mul => host::STATE_BLEND_MUL,
            Blend::SoftAdd => host::STATE_BLEND_SOFT_ADD,
        };
        if !self.depth_write { s |= host::STATE_NO_DEPTH_WRITE; }
        if self.ztest_always { s |= host::STATE_NO_DEPTH_TEST; }
        // Unity Cull: 0 Off, 1 Front, 2 Back (the default).
        s |= match self.cull { 0 => host::STATE_CULL_NONE, 1 => host::STATE_CULL_FRONT, _ => 0 };
        s
    }
}

// ---------------------------------------------------------------- MaterialPropertyBlock

/// UnityEngine.MaterialPropertyBlock: per-renderer overrides applied over the shared material at draw time
/// (`Renderer.SetPropertyBlock`), so renderers share one material but draw with their own values.
#[derive(Clone, Default)]
pub struct MaterialPropertyBlock {
    pub values: std::collections::BTreeMap<String, Vec4>,
    pub textures: std::collections::BTreeMap<String, Option<Gc<Texture>>>,
    pub arrays: std::collections::BTreeMap<String, Vec<Vec4>>,
}

impl MaterialPropertyBlock {
    pub fn new() -> Self { Self::default() }
    pub fn set_float(&mut self, name: &str, f: f32) { self.values.insert(name.into(), Vec4::new(f, 0.0, 0.0, 0.0)); }
    pub fn set_int(&mut self, name: &str, v: i32) { self.set_float(name, v as f32) }
    pub fn set_vector(&mut self, name: &str, v: Vec4) { self.values.insert(name.into(), v); }
    pub fn set_color(&mut self, name: &str, c: Vec4) { self.set_vector(name, c) }
    pub fn set_texture(&mut self, name: &str, t: Option<Gc<Texture>>) { self.textures.insert(name.into(), t); }
    pub fn set_vector_array(&mut self, name: &str, v: &[Vec4]) { self.arrays.insert(name.into(), v.to_vec()); }
    pub fn get_float(&self, name: &str) -> f32 { self.values.get(name).map(|v| v.x).unwrap_or(0.0) }
    pub fn get_int(&self, name: &str) -> i32 { self.get_float(name) as i32 }
    pub fn get_vector(&self, name: &str) -> Vec4 { self.values.get(name).copied().unwrap_or(Vec4::ZERO) }
    pub fn get_color(&self, name: &str) -> Vec4 { self.get_vector(name) }
    pub fn get_texture(&self, name: &str) -> Option<Gc<Texture>> { self.textures.get(name).cloned().flatten() }
    pub fn clear(&mut self) { self.values.clear(); self.textures.clear(); self.arrays.clear(); }
    pub fn is_empty(&self) -> bool { self.values.is_empty() && self.textures.is_empty() && self.arrays.is_empty() }
}

thread_local! {
    /// Renderer address -> its property block (Renderer.SetPropertyBlock).
    static BLOCKS: core::cell::RefCell<std::collections::HashMap<usize, MaterialPropertyBlock, std::hash::BuildHasherDefault<super::scene::AddrHasher>>> = core::cell::RefCell::new(Default::default());
}

/// `renderer.SetPropertyBlock(block)` (None or an empty block clears it). `renderer` = the component address.
pub fn set_property_block(renderer: usize, b: Option<&MaterialPropertyBlock>) {
    BLOCKS.with(|m| {
        let mut m = m.borrow_mut();
        match b {
            Some(b) if !b.is_empty() => { m.insert(renderer, b.clone()); }
            _ => { m.remove(&renderer); }
        }
    })
}
/// `renderer.GetPropertyBlock(block)`: fills `out` with the renderer's block (empty when none).
pub fn get_property_block(renderer: usize, out: &mut MaterialPropertyBlock) {
    *out = BLOCKS.with(|m| m.borrow().get(&renderer).cloned()).unwrap_or_default();
}
pub fn has_property_block(renderer: usize) -> bool { BLOCKS.with(|m| m.borrow().contains_key(&renderer)) }

/// One draw of `mesh` with `mat`, the renderer's property block applied when it has one.
pub fn draw_material(cmds: &mut Cmds, mesh: u32, mat: &Material, renderer: usize, rows: &[f32; 12]) {
    let blocked = BLOCKS.with(|m| { let m = m.borrow(); if m.is_empty() { None } else { m.get(&renderer).map(|b| mat.with_block(b)) } });
    let m = blocked.as_ref().unwrap_or(mat);
    let mut tex = [0u32; 16];
    let n = m.textures.len().min(tex.len());
    for (slot, t) in tex.iter_mut().zip(m.textures.iter()) { *slot = t.as_ref().map(|t| t.m().gpu_id()).unwrap_or(0); }
    cmds.draw(mesh, m.shader, m.state(), rows, &m.params, &tex[..n]);
}

// ---------------------------------------------------------------- Shader (globals, property ids)

thread_local! {
    static PROP_IDS: core::cell::RefCell<Vec<String>> = const { core::cell::RefCell::new(Vec::new()) };
    static SHADER_GLOBALS: core::cell::RefCell<std::collections::BTreeMap<String, Vec4>> = core::cell::RefCell::new(Default::default());
    static SHADER_GLOBAL_TEX: core::cell::RefCell<std::collections::BTreeMap<String, Option<Gc<Texture>>>> = core::cell::RefCell::new(Default::default());
    static SHADER_GLOBAL_MAT: core::cell::RefCell<std::collections::BTreeMap<String, Mat4>> = core::cell::RefCell::new(Default::default());
    static SHADER_GLOBAL_ARR: core::cell::RefCell<std::collections::BTreeMap<String, Vec<Vec4>>> = core::cell::RefCell::new(Default::default());
}

/// UnityEngine.Shader statics. Global values are stored by name (PORT: the host shaders read their
/// lighting/fog globals from render::Globals, not from these; scripts can still read back what they set).
pub mod shader_globals {
    use super::*;
    /// `Shader.PropertyToID(name)`: a stable id per name (ids start at 1).
    pub fn property_to_id(name: &str) -> i32 {
        PROP_IDS.with(|p| {
            let mut p = p.borrow_mut();
            match p.iter().position(|n| n == name) {
                Some(i) => i as i32 + 1,
                None => { p.push(name.to_string()); p.len() as i32 }
            }
        })
    }
    /// The name behind a `property_to_id` id.
    pub fn id_to_name(id: i32) -> String { PROP_IDS.with(|p| p.borrow().get((id - 1).max(0) as usize).cloned().unwrap_or_default()) }
    pub fn set_global_vector(name: &str, v: Vec4) { SHADER_GLOBALS.with(|g| { g.borrow_mut().insert(name.into(), v); }) }
    pub fn set_global_color(name: &str, c: Vec4) { set_global_vector(name, c) }
    pub fn set_global_float(name: &str, f: f32) { set_global_vector(name, Vec4::new(f, 0.0, 0.0, 0.0)) }
    pub fn set_global_int(name: &str, v: i32) { set_global_float(name, v as f32) }
    pub fn get_global_vector(name: &str) -> Vec4 { SHADER_GLOBALS.with(|g| g.borrow().get(name).copied().unwrap_or(Vec4::ZERO)) }
    pub fn get_global_color(name: &str) -> Vec4 { get_global_vector(name) }
    pub fn get_global_float(name: &str) -> f32 { get_global_vector(name).x }
    pub fn get_global_int(name: &str) -> i32 { get_global_float(name) as i32 }
    pub fn set_global_texture(name: &str, t: Option<Gc<Texture>>) { SHADER_GLOBAL_TEX.with(|g| { g.borrow_mut().insert(name.into(), t); }) }
    pub fn get_global_texture(name: &str) -> Option<Gc<Texture>> { SHADER_GLOBAL_TEX.with(|g| g.borrow().get(name).cloned().flatten()) }
    pub fn set_global_matrix(name: &str, m: Mat4) { SHADER_GLOBAL_MAT.with(|g| { g.borrow_mut().insert(name.into(), m); }) }
    pub fn get_global_matrix(name: &str) -> Mat4 { SHADER_GLOBAL_MAT.with(|g| g.borrow().get(name).copied().unwrap_or(Mat4::IDENTITY)) }
    pub fn set_global_vector_array(name: &str, v: &[Vec4]) { SHADER_GLOBAL_ARR.with(|g| { g.borrow_mut().insert(name.into(), v.to_vec()); }) }
    pub fn get_global_vector_array(name: &str) -> Vec<Vec4> { SHADER_GLOBAL_ARR.with(|g| g.borrow().get(name).cloned().unwrap_or_default()) }
    /// By id (`Shader.SetGlobalVector(int, ...)`).
    pub fn set_global_vector_id(id: i32, v: Vec4) { set_global_vector(&id_to_name(id), v) }
    pub fn set_global_float_id(id: i32, f: f32) { set_global_float(&id_to_name(id), f) }
    pub fn get_global_vector_id(id: i32) -> Vec4 { get_global_vector(&id_to_name(id)) }
    pub fn get_global_float_id(id: i32) -> f32 { get_global_float(&id_to_name(id)) }
    /// `Shader.EnableKeyword` / `DisableKeyword` / `IsKeywordEnabled` (global keywords).
    pub fn enable_keyword(name: &str) { set_global_float(&format!("#kw:{name}"), 1.0) }
    pub fn disable_keyword(name: &str) { set_global_float(&format!("#kw:{name}"), 0.0) }
    pub fn is_keyword_enabled(name: &str) -> bool { get_global_float(&format!("#kw:{name}")) != 0.0 }
}

/// UnityEngine.MeshRenderer. The mesh it draws is its MeshFilter's (builtin::MeshFilter on the same
/// GameObject, read every frame like Unity); `mesh` is used when there is no MeshFilter (engine/dev code
/// that builds a renderer directly).
#[derive(Clone)]
pub struct MeshRenderer {
    pub base: Base,
    pub mesh: Option<Gc<Mesh>>,
    pub materials: Vec<Gc<Material>>,
    pub visible_layer_mask: u32,
    /// m_CastShadows is not Off (shadows.rs).
    pub casts_shadows: bool,
}

impl Component for MeshRenderer {
    crate::component_base!(MeshRenderer, 0);
    fn clone_box(&self) -> Option<Box<dyn Component>> { Some(Box::new(MeshRenderer { base: Base { enabled: self.base.enabled, ..Base::default() }, ..self.clone() })) }
}

impl MeshRenderer {
    pub fn new(mesh: Gc<Mesh>, mat: Gc<Material>) -> Self {
        MeshRenderer { base: Base::default(), mesh: Some(mesh), materials: vec![mat], visible_layer_mask: !0, casts_shadows: true }
    }
    /// An empty renderer (AddComponent<MeshRenderer>()): no materials, mesh from the MeshFilter.
    pub fn empty() -> Self { MeshRenderer { base: Base::default(), mesh: None, materials: Vec::new(), visible_layer_mask: !0, casts_shadows: true } }
    /// The mesh drawn this frame: the sibling MeshFilter's, else `mesh`.
    pub fn current_mesh(&self) -> Option<Gc<Mesh>> {
        let go = self.base.game_object.upgrade()?;
        for s in &go.comps {
            if let Some(f) = (*s.any).downcast_ref::<core::cell::UnsafeCell<super::builtin::MeshFilter>>() {
                // SAFETY: the same single-threaded interior access `Gc::m` gives.
                let f = unsafe { &*f.get() };
                if !f.base.destroyed { return f.mesh.clone().or_else(|| self.mesh.clone()); }
            }
        }
        self.mesh.clone()
    }
    /// `renderer.sharedMaterial`.
    pub fn shared_material(&self) -> Option<Gc<Material>> { self.materials.first().cloned() }
    /// `renderer.sharedMaterial = m`.
    pub fn set_shared_material(&mut self, m: Option<Gc<Material>>) {
        match m {
            Some(m) => { if self.materials.is_empty() { self.materials.push(m) } else { self.materials[0] = m } }
            None => { if !self.materials.is_empty() { self.materials.remove(0); } }
        }
    }
    pub fn material(&mut self) -> Gc<Material> {
        // Unity's .material makes a per-renderer copy on first access.
        if self.materials.is_empty() { self.materials.push(super::assets::default_material()); }
        let m = Material::instance_for(self as *const Self as *const u8 as usize, &self.materials[0]);
        self.materials[0] = m.clone();
        m
    }
}

/// UnityEngine.CameraClearFlags values.
pub mod clear_flags {
    pub const SKYBOX: i32 = 1;
    pub const SOLID_COLOR: i32 = 2;
    pub const DEPTH: i32 = 3;
    pub const NOTHING: i32 = 4;
}

#[derive(Clone)]
pub struct Camera {
    pub base: Base,
    pub fov: f32,
    pub near: f32,
    pub far: f32,
    pub clear_color: Vec4,
    pub depth: f32,
    pub culling_mask: u32,
    /// CameraClearFlags (`clear_flags::*`). PORT: Skybox clears with `clear_color` (the sky is drawn by
    /// the game's sky meshes/shaders).
    pub clear_flags: i32,
    pub orthographic: bool,
    pub orthographic_size: f32,
    /// Normalized viewport rect (x, y, width, height), bottom-left origin.
    pub rect: Vec4,
    /// Camera.targetTexture (a `Texture::render_texture`): the camera draws into that render target, before the
    /// screen cameras (render_frame); None = the screen.
    pub target_texture: Option<Gc<Texture>>,
    /// Camera.allowHDR / allowMSAA / useOcclusionCulling (kept for scripts).
    pub allow_hdr: bool,
    pub allow_msaa: bool,
    pub use_occlusion_culling: bool,
    /// Camera.layerCullDistances (0 = far plane).
    pub layer_cull_distances: [f32; 32],
    /// Camera.depthTextureMode bits.
    pub depth_texture_mode: i32,
    /// A projection set through `camera.projectionMatrix = m` (already in the engine's view space, see
    /// `set_projection_matrix`); None = built from fov/orthographic/near/far.
    pub custom_projection: Option<Mat4>,
}

impl Component for Camera {
    crate::component_base!(Camera, 0);
    fn clone_box(&self) -> Option<Box<dyn Component>> { Some(Box::new(Camera { base: Base { enabled: self.base.enabled, ..Base::default() }, ..self.clone() })) }
}

impl Camera {
    pub fn new() -> Self {
        Camera {
            base: Base::default(),
            fov: 60.0,
            near: 0.3,
            far: 1000.0,
            clear_color: Vec4::new(0.19, 0.3, 0.47, 1.0),
            depth: 0.0,
            culling_mask: !0,
            clear_flags: clear_flags::SKYBOX,
            orthographic: false,
            orthographic_size: 5.0,
            rect: Vec4::new(0.0, 0.0, 1.0, 1.0),
            target_texture: None,
            allow_hdr: true,
            allow_msaa: true,
            use_occlusion_culling: true,
            layer_cull_distances: [0.0; 32],
            depth_texture_mode: 0,
            custom_projection: None,
        }
    }
    /// Unity: left-handed view space looking down +Z; projection like D3D but with GL depth [-1, 1].
    pub fn projection(&self, aspect: f32) -> Mat4 {
        if let Some(m) = self.custom_projection { return m; }
        if self.orthographic {
            let (n, fa) = (self.near, self.far);
            let (h, w) = (self.orthographic_size.max(1e-6), self.orthographic_size.max(1e-6) * aspect);
            return Mat4::from_cols(
                Vec4::new(1.0 / w, 0.0, 0.0, 0.0),
                Vec4::new(0.0, 1.0 / h, 0.0, 0.0),
                Vec4::new(0.0, 0.0, 2.0 / (fa - n), 0.0),
                Vec4::new(0.0, 0.0, -(fa + n) / (fa - n), 1.0),
            );
        }
        let f = 1.0 / (self.fov.to_radians() * 0.5).tan();
        let (n, fa) = (self.near, self.far);
        Mat4::from_cols(
            Vec4::new(f / aspect, 0.0, 0.0, 0.0),
            Vec4::new(0.0, f, 0.0, 0.0),
            Vec4::new(0.0, 0.0, (fa + n) / (fa - n), 1.0),
            Vec4::new(0.0, 0.0, -2.0 * fa * n / (fa - n), 0.0),
        )
    }
    /// The size of what the camera draws into: its target texture, else the screen.
    pub fn target_size(&self) -> (f32, f32) {
        match &self.target_texture {
            Some(t) => (t.width.max(1) as f32, t.height.max(1) as f32),
            None => { let (w, h) = screen_size(); (w.max(1) as f32, h.max(1) as f32) }
        }
    }
    /// `camera.pixelRect` (x, y, width, height in target pixels, bottom-left origin).
    pub fn pixel_rect(&self) -> Vec4 {
        let (w, h) = self.target_size();
        let r = self.rect;
        let x0 = (r.x.clamp(0.0, 1.0) * w).round();
        let y0 = (r.y.clamp(0.0, 1.0) * h).round();
        let x1 = ((r.x + r.z).clamp(0.0, 1.0) * w).round();
        let y1 = ((r.y + r.w).clamp(0.0, 1.0) * h).round();
        Vec4::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
    pub fn pixel_width(&self) -> i32 { self.pixel_rect().z as i32 }
    pub fn pixel_height(&self) -> i32 { self.pixel_rect().w as i32 }
    /// `camera.aspect`.
    pub fn aspect(&self) -> f32 { let r = self.pixel_rect(); if r.w > 0.0 { r.z / r.w } else { 1.0 } }
    /// `camera.worldToCameraMatrix` in this engine's convention (view space +Z forward; position and
    /// rotation only, like Unity).
    pub fn world_to_camera(&self) -> Mat4 {
        let t = self.base.transform();
        Mat4::from_rotation_translation(t.rotation(), t.position()).inverse()
    }
    /// `camera.projectionMatrix` (this engine's convention, see `projection`).
    pub fn projection_matrix(&self) -> Mat4 { self.projection(self.aspect()) }
    /// `camera.projectionMatrix = m` (a Unity matrix: right-handed camera space looking down -Z). The engine's
    /// view space looks down +Z, so the matrix is stored as m * diag(1, 1, -1, 1). Like Unity, it is used as is
    /// (fov, aspect, size and clip planes no longer apply) until `reset_projection_matrix`.
    pub fn set_projection_matrix(&mut self, m: Mat4) {
        self.custom_projection = Some(m * Mat4::from_diagonal(Vec4::new(1.0, 1.0, -1.0, 1.0)));
    }
    /// `camera.ResetProjectionMatrix()`.
    pub fn reset_projection_matrix(&mut self) { self.custom_projection = None; }
    /// `WorldToViewportPoint(p)`: x, y in 0..1 over the camera rect, z = distance in front of the camera.
    pub fn world_to_viewport_point(&self, p: Vec3) -> Vec3 {
        let v = self.world_to_camera().transform_point3(p);
        let c = self.projection_matrix() * v.extend(1.0);
        let w = if c.w.abs() < 1e-12 { 1e-12 } else { c.w };
        Vec3::new(c.x / w * 0.5 + 0.5, c.y / w * 0.5 + 0.5, v.z)
    }
    /// `WorldToScreenPoint(p)`: pixels (bottom-left origin), z = distance in front of the camera.
    pub fn world_to_screen_point(&self, p: Vec3) -> Vec3 {
        let v = self.world_to_viewport_point(p);
        let r = self.pixel_rect();
        Vec3::new(r.x + v.x * r.z, r.y + v.y * r.w, v.z)
    }
    /// `ViewportToWorldPoint(v)`: v.z = distance in front of the camera.
    pub fn viewport_to_world_point(&self, v: Vec3) -> Vec3 {
        let (o, d) = self.viewport_ray_raw(v.x, v.y);
        if self.orthographic { return o + d * (v.z - self.near); }
        // A point at view-space depth z on the ray through (x, y).
        let fwd = self.base.transform().rotation() * Vec3::Z;
        let cos = d.dot(fwd).max(1e-6);
        let cam = self.base.transform().position();
        cam + d * (v.z / cos)
    }
    /// `ScreenToWorldPoint(p)` (pixels, z = distance).
    pub fn screen_to_world_point(&self, p: Vec3) -> Vec3 {
        let r = self.pixel_rect();
        self.viewport_to_world_point(Vec3::new((p.x - r.x) / r.z.max(1.0), (p.y - r.y) / r.w.max(1.0), p.z))
    }
    /// `ScreenToViewportPoint` / `ViewportToScreenPoint`.
    pub fn screen_to_viewport_point(&self, p: Vec3) -> Vec3 {
        let r = self.pixel_rect();
        Vec3::new((p.x - r.x) / r.z.max(1.0), (p.y - r.y) / r.w.max(1.0), p.z)
    }
    pub fn viewport_to_screen_point(&self, v: Vec3) -> Vec3 {
        let r = self.pixel_rect();
        Vec3::new(r.x + v.x * r.z, r.y + v.y * r.w, v.z)
    }
    /// The ray through viewport (x, y): origin on the near plane, unit direction.
    fn viewport_ray_raw(&self, x: f32, y: f32) -> (Vec3, Vec3) {
        let inv = (self.projection_matrix() * self.world_to_camera()).inverse();
        let (nx, ny) = (x * 2.0 - 1.0, y * 2.0 - 1.0);
        let a = inv * Vec4::new(nx, ny, -1.0, 1.0);
        let b = inv * Vec4::new(nx, ny, 1.0, 1.0);
        let (a, b) = (a.truncate() / a.w, b.truncate() / b.w);
        (a, (b - a).normalize_or_zero())
    }
    /// `ViewportPointToRay(v)`: (origin on the near plane, unit direction).
    pub fn viewport_point_to_ray(&self, v: Vec3) -> (Vec3, Vec3) { self.viewport_ray_raw(v.x, v.y) }
    /// `ScreenPointToRay(p)` (pixels, bottom-left origin).
    pub fn screen_point_to_ray(&self, p: Vec3) -> (Vec3, Vec3) {
        let v = self.screen_to_viewport_point(p);
        self.viewport_ray_raw(v.x, v.y)
    }
    /// `Camera.main`: the first enabled camera tagged "MainCamera" (Unity's choice among several is
    /// unspecified; scene order here).
    pub fn main() -> Option<Gc<Camera>> {
        thread_local! { static MAIN: std::cell::RefCell<Option<(u64, Gc<Camera>)>> = const { std::cell::RefCell::new(None) }; }
        let is_main = |c: &Gc<Camera>| {
            !c.base.destroyed && c.base.enabled && c.base.game_object.upgrade().map(|g| g.active_in_hierarchy() && g.tag == "MainCamera").unwrap_or(false)
        };
        // Scripts ask many times a frame (PatrolNode: dozens per node): searching the scene each time cost
        // most of a second per frame on the console. Searched once a frame, or when the last one stops being main.
        let frame = super::time::frame_count();
        if let Some(c) = MAIN.with(|m| m.borrow().as_ref().filter(|(f, c)| *f == frame && is_main(c)).map(|(_, c)| c.clone())) { return Some(c); }
        let found = super::scene::find_objects_of_type::<Camera>().into_iter().find(|c| is_main(c));
        MAIN.with(|m| *m.borrow_mut() = found.clone().map(|c| (frame, c)));
        found
    }
    /// `Camera.allCameras` (enabled cameras on active objects).
    pub fn all_cameras() -> Vec<Gc<Camera>> {
        super::scene::find_objects_of_type::<Camera>().into_iter().filter(|c| c.base.enabled && c.base.game_object.upgrade().map(|g| g.active_in_hierarchy()).unwrap_or(false)).collect()
    }
    pub fn all_cameras_count() -> i32 { Self::all_cameras().len() as i32 }
}

/// Global lighting/fog values the shaders read (LightingSystem fills these). Sent as u_globals[32]; the
/// slot layout is documented in host/glsl/lib_unity.glsl and shader_table::GLOBAL_* (`to_array`).
#[derive(Clone, Copy)]
pub struct Globals {
    /// Direction to the sun (_WorldSpaceLightPos0).
    pub sun_dir: Vec3,
    /// _LightColor0 (colour * intensity).
    pub sun_color: Vec4,
    /// UNITY_LIGHTMODEL_AMBIENT (RenderSettings.ambientLight), for the few shaders that read it.
    pub ambient: Vec4,
    /// RenderSettings.fogColor (Unity fog).
    pub fog_color: Vec4,
    /// Sky Fog effect (SkyFog.cs / LightingSystem): x = _LinDistMin, y = _LinDistRange, z = _Density,
    /// w = _ExpDistOffset.
    pub fog: Vec4,
    /// DEV gradient sky (shader 3) top; also SIMPLE_SKY's _SimpleColor.
    pub sky_top: Vec4,
    pub sky_horizon: Vec4,
    pub time: f32,
    /// Unity fog: 0 off, 1 Linear, 2 Exponential, 3 ExponentialSquared (RenderSettings.fogMode + fog).
    pub unity_fog_mode: f32,
    /// unity_FogParams (see `unity_fog_params`).
    pub unity_fog_params: Vec4,
    /// unity_SHAr, SHAg, SHAb, SHBr, SHBg, SHBb, SHC (`ambient_sh_trilight`).
    pub sh: [Vec4; 7],
    /// Reflection probe radiance (rgb) standing in for unity_SpecCube0 (0 = RenderSettings.reflectionIntensity 0).
    pub probe: Vec4,
    /// VR: the reflection probe of the object being drawn: position + intensity (0 = none), box min + box
    /// projection flag, box max.
    pub probe_box: [Vec4; 3],
    /// One point light for the forward-add pass: xyz position, w = 1 / range^2 (0 = none).
    pub point_light_pos: Vec4,
    pub point_light_color: Vec4,
    pub point_light_spot: [Vec4; 5],
    /// The second pixel light (position w = 1/range^2, colour, spot data as above).
    pub light2_pos: Vec4,
    pub light2_color: Vec4,
    pub light2_spot: [Vec4; 5],
    /// VR: the third and fourth pixel light (position, colour, spot data).
    pub more_lights: [(Vec4, Vec4, [Vec4; 5]); 2],
    /// Sky Fog: _DistanceOffset, _FogHueShift, _Exposure, _HorizonExposure.
    pub sky_distance_offset: f32,
    pub sky_fog_hue_shift: f32,
    pub sky_exposure: f32,
    pub sky_horizon_exposure: f32,
    /// Sky Fog _HSVOffset (xyz), _AxiiHueShift, _WarpArgs (xyz), _CubemapMult (xyz).
    pub sky_hsv_offset: Vec3,
    pub sky_axii_hue_shift: Vec4,
    pub sky_warp_args: Vec3,
    pub sky_cubemap_mult: Vec3,
    /// 0 = no sky fog effect, 1 = full sky, 2 = SIMPLE_SKY (colour = sky_top).
    pub sky_mode: f32,
    /// Unity 4 scenes with a second directional light (BTB2 PlayScene): its direction / colour * intensity
    /// (u_globals[26] / [27]; colour 0 = none). See builtin::apply_lights.
    pub sun2_dir: Vec3,
    pub sun2_color: Vec4,
}

impl Default for Globals {
    fn default() -> Self {
        Globals {
            sun_dir: Vec3::new(0.3, 0.8, 0.5).normalize(),
            sun_color: Vec4::new(1.0, 0.95, 0.85, 1.0),
            ambient: Vec4::new(0.35, 0.3, 0.4, 1.0),
            fog_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
            fog: Vec4::new(100.0, 1320.0, 0.002, -600.0),
            sky_top: Vec4::new(0.55, 0.05, 0.6, 1.0),
            sky_horizon: Vec4::new(0.85, 0.1, 0.3, 1.0),
            time: 0.0,
            unity_fog_mode: 0.0,
            unity_fog_params: Vec4::ZERO,
            sh: ambient_sh_trilight(Vec3::new(0.2352, 0.2549, 0.2784), Vec3::new(0.114, 0.125, 0.133), Vec3::new(0.047, 0.043, 0.035)),
            probe: Vec4::ZERO,
            probe_box: [Vec4::ZERO; 3],
            point_light_pos: Vec4::ZERO,
            point_light_color: Vec4::ZERO,
            point_light_spot: [Vec4::ZERO; 5],
            light2_pos: Vec4::ZERO,
            light2_color: Vec4::ZERO,
            light2_spot: [Vec4::ZERO; 5],
            more_lights: [(Vec4::ZERO, Vec4::ZERO, [Vec4::ZERO; 5]); 2],
            sky_distance_offset: 0.0,
            sky_fog_hue_shift: 0.0,
            sky_exposure: 1.0,
            sky_horizon_exposure: 0.0,
            sky_hsv_offset: Vec3::ZERO,
            sky_axii_hue_shift: Vec4::ZERO,
            sky_warp_args: Vec3::new(0.0, 1.0, 0.0),
            sky_cubemap_mult: Vec3::ZERO,
            sky_mode: 0.0,
            sun2_dir: Vec3::Y,
            sun2_color: Vec4::ZERO,
        }
    }
}

impl Globals {
    /// The u_globals[32] array (layout: host/glsl/lib_unity.glsl header).
    pub fn to_array(&self, near: f32, far: f32) -> [[f32; 4]; 61] {
        let t = self.time;
        let mut g = [[0.0f32; 4]; 61];
        for (k, v) in self.probe_box.iter().enumerate() { g[58 + k] = v.to_array(); }
        for (k, v) in super::shadows::sun_uniforms().iter().enumerate() { g[54 + k] = v.to_array(); }
        // _ScreenParams: the size of what is drawn into (a camera's render target, else the screen).
        let (sw, sh) = TARGET_SIZE.with(|t| t.get()).unwrap_or_else(screen_size);
        let (sw, sh) = (sw.max(1) as f32, sh.max(1) as f32);
        g[24] = [sw, sh, 1.0 + 1.0 / sw, 1.0 + 1.0 / sh];
        g[25] = [near, far, 0.0, 0.0];
        g[0] = self.sun_dir.extend(0.0).to_array();
        g[1] = self.sun_color.to_array();
        g[2] = self.ambient.to_array();
        g[3] = self.fog_color.to_array();
        g[4] = self.unity_fog_params.to_array();
        g[5] = self.sky_top.to_array();
        g[6] = self.sky_horizon.to_array();
        g[7] = [t / 20.0, t, t * 2.0, t * 3.0];
        for i in 0..7 { g[8 + i] = self.sh[i].to_array(); }
        g[15] = [self.probe.x, self.probe.y, self.probe.z, self.unity_fog_mode];
        g[16] = self.point_light_pos.to_array();
        g[17] = self.point_light_color.to_array();
        for i in 0..5 { g[28 + i] = self.point_light_spot[i].to_array(); }
        g[33] = self.light2_pos.to_array();
        g[34] = self.light2_color.to_array();
        for i in 0..5 { g[35 + i] = self.light2_spot[i].to_array(); }
        for (k, (pos, color, spot)) in self.more_lights.iter().enumerate() {
            g[40 + k * 7] = pos.to_array();
            g[41 + k * 7] = color.to_array();
            for i in 0..5 { g[42 + k * 7 + i] = spot[i].to_array(); }
        }
        g[18] = [self.sky_distance_offset, self.fog.z, self.fog.w, self.fog.x];
        g[19] = [self.fog.y, self.sky_fog_hue_shift, self.sky_exposure, self.sky_horizon_exposure];
        g[20] = self.sky_hsv_offset.extend(near).to_array();
        g[21] = self.sky_axii_hue_shift.to_array();
        g[22] = self.sky_warp_args.extend(self.sky_mode).to_array();
        g[23] = self.sky_cubemap_mult.extend(0.0).to_array();
        g[26] = self.sun2_dir.extend(0.0).to_array();
        g[27] = self.sun2_color.to_array();
        g
    }
}

/// unity_FogParams for RenderSettings fog (UnityCG: x = density/sqrt(ln 2), y = density/ln 2,
/// z = -1/(end-start), w = end/(end-start)).
pub fn unity_fog_params(density: f32, start: f32, end: f32) -> Vec4 {
    let r = 1.0 / (end - start).max(1e-6);
    Vec4::new(density * 1.2011224, density * 1.442695, -r, end * r)
}

/// RenderSettings ambientMode = Trilight as the ambient probe the shaders read (unity_SH*): the sky
/// (up) / equator / ground (down) gradient projected onto L2 spherical harmonics, convolved with the cosine
/// lobe and normalised so a constant colour gives that colour (Unity's convention: ShadeSH9 of a flat
/// ambient = the ambient colour). Colours are converted gamma -> linear first, the shader converts back
/// (Gamma colour space project). The gradient shape (linear in the normal's y) is an approximation of
/// Unity's internal trilight projection.
pub fn ambient_sh_trilight(sky: Vec3, equator: Vec3, ground: Vec3) -> [Vec4; 7] {
    let g2l = |c: Vec3| Vec3::new(gamma_to_linear(c.x), gamma_to_linear(c.y), gamma_to_linear(c.z));
    let (sky, equator, ground) = (g2l(sky), g2l(equator), g2l(ground));
    // The gradient is linear in the three colours (y > 0: equator (1 - y) + sky y; y <= 0: equator (1 + y) +
    // ground (-y)), so its projection is sky * W0 + equator * W1 + ground * W2 with the three weight
    // functions' convolved coefficients integrated once (TRILIGHT_W). LightingSystem.SetLighting sets the
    // trilight colours every time the lighting changes (overworld zones: every frame), so this must be cheap.
    let w = TRILIGHT_W.with(|w| *w);
    let mut e = [Vec3::ZERO; 9];
    for k in 0..9 { e[k] = sky * w[0][k] + equator * w[1][k] + ground * w[2][k]; }
    pack_sh(&e)
}

/// Adds a light from direction `dir` (unit, towards the light) with linear colour `c` to a probe, as Unity
/// does for a renderer's non-important lights (SHAddDirectionalLight): the clamped-cosine irradiance
/// c * max(n.dir, 0) projected onto L2 SH (A0 = pi, A1 = 2pi/3, A2 = pi/4 on the delta's coefficients, in the
/// probe's "irradiance / pi" units, so a light facing the normal gives ~c).
pub fn sh_add_directional(sh: &mut [Vec4; 7], dir: Vec3, c: Vec3) {
    // PORT (speed): the nine-coefficient projection (basis * cosine lobe) then pack_sh, worked out on paper.
    const PI: f32 = core::f32::consts::PI;
    const L1: f32 = 0.488603 * 0.488603 * 2.0 * PI / 3.0;
    const L2: f32 = 1.092548 * 1.092548 * PI / 4.0;
    let (x, y, z) = (dir.x, dir.y, dir.z);
    let zz = 3.0 * z * z - 1.0;
    let a = Vec4::new(L1 * x, L1 * y, L1 * z, 0.282095 * 0.282095 * PI - 0.315392 * 0.315392 * PI / 4.0 * zz);
    let b = Vec4::new(L2 * x * y, L2 * y * z, 0.946176 * 0.315392 * PI / 4.0 * zz, L2 * x * z);
    sh[0] += a * c.x;
    sh[1] += a * c.y;
    sh[2] += a * c.z;
    sh[3] += b * c.x;
    sh[4] += b * c.y;
    sh[5] += b * c.z;
    sh[6] += (c * (0.546274 * 0.546274 * PI / 4.0 * (x * x - y * y))).extend(0.0);
}
/// The 9 L2 coefficients (per colour, already convolved) -> unity_SHAr..SHC as ShadeSH9 reads them.
fn pack_sh(e: &[Vec3; 9]) -> [Vec4; 7] {
    let ch = |c: usize| -> [f32; 9] { let mut o = [0.0; 9]; for k in 0..9 { o[k] = e[k][c]; } o };
    let mut out = [Vec4::ZERO; 7];
    for c in 0..3 {
        let s = ch(c);
        out[c] = Vec4::new(0.488603 * s[3], 0.488603 * s[1], 0.488603 * s[2], 0.282095 * s[0] - 0.315392 * s[6]);
        out[3 + c] = Vec4::new(1.092548 * s[4], 1.092548 * s[5], 0.946176 * s[6], 1.092548 * s[7]);
    }
    out[6] = Vec4::new(0.546274 * e[8].x, 0.546274 * e[8].y, 0.546274 * e[8].z, 0.0);
    out
}

/// The trilight weight functions (sky max(y, 0), equator 1 - |y|, ground max(-y, 0)) projected onto L2 SH
/// over the sphere (48 x 96 midpoint quadrature) and convolved with the cosine lobe / pi (A0 = 1, A1 = 2/3,
/// A2 = 1/4).
fn trilight_weights() -> [[f32; 9]; 3] {
    let mut e = [[0.0f32; 9]; 3];
    let (nt, np) = (48, 96);
    for i in 0..nt {
        let th = (i as f32 + 0.5) / nt as f32 * core::f32::consts::PI;
        let (st, ct) = (libm::sinf(th), libm::cosf(th));
        let dw = st * (core::f32::consts::PI / nt as f32) * (2.0 * core::f32::consts::PI / np as f32);
        for j in 0..np {
            let ph = (j as f32 + 0.5) / np as f32 * 2.0 * core::f32::consts::PI;
            let (x, y, z) = (st * libm::cosf(ph), ct, st * libm::sinf(ph));
            let wf = [y.max(0.0), 1.0 - y.abs(), (-y).max(0.0)];
            let basis = [
                0.282095, 0.488603 * y, 0.488603 * z, 0.488603 * x,
                1.092548 * x * y, 1.092548 * y * z, 0.315392 * (3.0 * z * z - 1.0), 1.092548 * x * z, 0.546274 * (x * x - y * y),
            ];
            for c in 0..3 { for k in 0..9 { e[c][k] += wf[c] * basis[k] * dw; } }
        }
    }
    let a = [1.0, 2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 0.25, 0.25, 0.25, 0.25, 0.25];
    for c in 0..3 { for k in 0..9 { e[c][k] *= a[k]; } }
    e
}

thread_local! {
    static TRILIGHT_W: [[f32; 9]; 3] = trilight_weights();
}

/// Mathf.GammaToLinearSpace.
pub fn gamma_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else if c < 1.0 { libm::powf((c + 0.055) / 1.055, 2.4) } else { libm::powf(c, 2.2) }
}

thread_local! {
    static GLOBALS: core::cell::Cell<Globals> = core::cell::Cell::new(Globals::default());
    static SCREEN: core::cell::Cell<(u32, u32)> = const { core::cell::Cell::new((1280, 720)) };
}
pub fn globals() -> Globals { GLOBALS.with(|g| g.get()) }
pub fn set_globals(g: Globals) { GLOBALS.with(|x| x.set(g)) }
pub fn screen_size() -> (u32, u32) { SCREEN.with(|s| s.get()) }
thread_local! {
    /// The render target size while drawing into one (None = the screen); Globals::to_array reports it.
    static TARGET_SIZE: core::cell::Cell<Option<(u32, u32)>> = const { core::cell::Cell::new(None) };
}
pub(crate) fn set_target_size(s: Option<(u32, u32)>) { TARGET_SIZE.with(|t| t.set(s)) }
thread_local! {
    static CAMLOG: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}
/// Boot line `camlog`: every 30 frames, one log line per camera drawn (debugging).
pub fn set_camlog(on: bool) { CAMLOG.with(|c| c.set(on)) }
pub(crate) fn set_screen_size(w: u32, h: u32) { SCREEN.with(|s| s.set((w, h))) }

fn model_rows(m: &Mat4) -> [f32; 12] {
    let r = m.transpose();
    let a = r.to_cols_array();
    [a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9], a[10], a[11]]
}

/// One `Graphics.DrawMesh` call: drawn this frame by every camera that sees its layer (or only by `camera`).
struct DrawMeshCall {
    mesh: Gc<Mesh>,
    matrix: Mat4,
    /// Where the mesh is when the frame is drawn, instead of where it was when queued.
    follow: Option<Gc<super::scene::Transform>>,
    material: Material,
    layer: i32,
    camera: Option<usize>,
}

thread_local! {
    static DRAW_MESH: core::cell::RefCell<Vec<DrawMeshCall>> = const { core::cell::RefCell::new(Vec::new()) };
}

/// `Graphics.DrawMesh(mesh, matrix, material, layer, camera, 0, properties)`: queued for this frame's cameras
/// and drawn with the scene's renderers (sorted with them when transparent), then dropped at the end of the
/// frame, as in Unity. `color` is a property block's `_Color`.
pub fn draw_mesh(mesh: &Gc<Mesh>, matrix: Mat4, material: &Gc<Material>, layer: i32, camera: Option<&Gc<Camera>>, color: Option<Vec4>) {
    let mut material: Material = (**material).clone();
    if let Some(c) = color { material.set_main_color(c); }
    DRAW_MESH.with(|d| d.borrow_mut().push(DrawMeshCall { mesh: mesh.clone(), matrix, follow: None, material, layer, camera: camera.map(|c| c.addr()) }));
}

/// draw_mesh with a material made for this one call (a layer of fur), taken without copying it.
/// `follow`: the transform the mesh rides on. In VR a held toy is moved to the hand after its script has run,
/// so a layer placed with the matrix of that moment would trail behind the body and shake.
pub fn draw_mesh_owned(mesh: &Gc<Mesh>, follow: Gc<super::scene::Transform>, material: Material, layer: i32) {
    let matrix = follow.local_to_world();
    DRAW_MESH.with(|d| d.borrow_mut().push(DrawMeshCall { mesh: mesh.clone(), matrix, follow: Some(follow), material, layer, camera: None }));
}

/// What every camera of this frame shares (built once in render_frame).
pub struct FrameCtx {
    cams: Vec<Gc<Camera>>,
    cam_views: Vec<(Mat4, u32)>,
    renderers: Vec<Gc<MeshRenderer>>,
    skinned: Vec<super::skinning::SkinnedDraw>,
    globals: Globals,
    /// The lights with shadows this frame: (light, 2 * atlas block + strength) (shadows.rs).
    shadows: Vec<(usize, f32)>,
    probes: Vec<ProbeUse>,
}

/// A camera's aspect when it draws into a `w` x `h` pixel viewport.
fn cam_aspect(w: f32, h: f32) -> f32 { w / h.max(1.0) }

thread_local! {
    static CLEAR_QUAD: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// Where a camera draws: the screen (TV picture) or a render target (host id, width, height).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tgt {
    Screen,
    /// VR: the flat menu / HUD layer shown on a panel in the world.
    Layer,
    Rt(u32, u32, u32),
}

impl Tgt {
    fn size(self) -> (u32, u32) {
        match self {
            Tgt::Screen | Tgt::Layer => screen_size(),
            Tgt::Rt(_, w, h) => (w, h),
        }
    }
    /// Binds this target with viewport `vp` (x, y, w, h from its top-left) and reports its size to the globals.
    fn bind(self, cmds: &mut Cmds, vp: (u32, u32, u32, u32)) {
        match self {
            Tgt::Screen => { cmds.target(0, vp.0, vp.1, vp.2, vp.3); set_target_size(None); }
            Tgt::Layer => { cmds.target(2, vp.0, vp.1, vp.2, vp.3); set_target_size(None); }
            Tgt::Rt(id, w, h) => { cmds.rtarget(id, vp.0, vp.1, vp.2, vp.3); set_target_size(Some((w, h))); }
        }
    }
}

/// Clears colour (when `color` is Some) and depth inside the current viewport only: OP_CLEAR covers the
/// whole target on both hosts, so this draws a viewport-sized quad at the far plane with depth ALWAYS.
fn clear_viewport(cmds: &mut Cmds, color: Option<Vec4>) {
    let id = CLEAR_QUAD.with(|q| {
        if q.get() == 0 {
            let v = |x: f32, y: f32| Vertex { pos: [x, y, 1.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 0.0], color: [1.0; 4] };
            q.set(host::mesh_create(&[v(-1.0, -1.0), v(1.0, -1.0), v(1.0, 1.0), v(-1.0, 1.0)], &[0, 1, 2, 0, 2, 3]));
        }
        q.get()
    });
    let ident = Mat4::IDENTITY.to_cols_array();
    cmds.view(&ident, &ident, [0.0, 0.0, 0.0]);
    let rows = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let c = color.unwrap_or(Vec4::ZERO);
    // UI shader: params[0] tint, params[1] clip (none). Without a colour clear, alpha 0 + alpha blend keeps
    // the colour and still writes depth.
    let mut state = host::STATE_DEPTH_ALWAYS | host::STATE_CULL_NONE;
    if color.is_none() { state |= host::STATE_BLEND_ALPHA; }
    let params = [c.to_array(), [0.0, 0.0, -1.0, -1.0], [0.0; 4], [0.0; 4]];
    cmds.draw(id, shader::UI, state, &rows, &params, &[0]);
}

/// Per-renderer point/spot lights, as Unity's forward renderer picks them: for each renderer the lights whose
/// range reaches its bounds are sorted by importance (luminance * the light's falloff at the bounds centre);
/// the most important is the renderer's per-pixel light (the ForwardAdd pass; here the point_light globals
/// every lit shader adds), the others are added to the renderer's ambient probe as directional lights from
/// their direction (Unity: vertex lights / SH lights of a renderer, both diffuse-only).
/// PORT: one pixel light per renderer (Unity "Medium"; the game's default "High" draws 2 pixel lights + up to
/// 4 per-vertex lights): the 2nd pixel light would cost a second full BRDF per pixel on the Wii U, and folding it
/// into the probe keeps its diffuse light. The globals are re-sent only when a renderer's set differs from the
/// previous draw's (both hosts upload the globals with every draw anyway).
struct ObjLights {
    lights: Vec<super::builtin::PointLight>,
    /// Per light: linear colour and luminance, worked out once (powf per object was most of the cost).
    cooked: Vec<(Vec3, f32)>,
    base: Globals,
    near: f32,
    far: f32,
    last: Option<[[f32; 4]; 61]>,
    probes: Vec<ProbeUse>,
}

impl ObjLights {
    fn new(lights: Vec<super::builtin::PointLight>, base: Globals, near: f32, far: f32) -> Self {
        let cooked = lights
            .iter()
            .map(|l| {
                let lin = Vec3::new(gamma_to_linear(l.color.x), gamma_to_linear(l.color.y), gamma_to_linear(l.color.z));
                (lin, 0.299 * l.color.x + 0.587 * l.color.y + 0.114 * l.color.z)
            })
            .collect();
        ObjLights { lights, cooked, base, near, far, last: None, probes: Vec::new() }
    }
    fn send(&mut self, cmds: &mut Cmds, g: &Globals) {
        let a = g.to_array(self.near, self.far);
        if self.last.as_ref() != Some(&a) {
            cmds.globals(&a);
            self.last = Some(a);
        }
    }
    /// The camera's globals without point lights (particles, lines, canvases, unlit draws).
    fn emit_base(&mut self, cmds: &mut Cmds) { cmds.probe_tex = 0; let b = self.base; self.send(cmds, &b); }
    /// The probe whose box holds c (the most important, then the smallest), into g and slot 11.
    fn pick_probe(&self, cmds: &mut Cmds, c: Vec3, g: &mut Globals) -> bool {
        let inside = |p: &&ProbeUse| c.cmpge(p.min.truncate()).all() && c.cmple(p.max.truncate()).all();
        let best = self.probes.iter().filter(inside).min_by(|a, b| b.importance.cmp(&a.importance).then(a.volume.total_cmp(&b.volume)));
        cmds.probe_tex = best.map_or(0, |p| p.tex);
        if let Some(p) = best { g.probe_box = [p.pos, p.min, p.max]; }
        best.is_some()
    }
    fn emit_for_mesh(&mut self, cmds: &mut Cmds, m: &Mat4, mesh: &Mesh, layer: i32) {
        if self.lights.is_empty() && self.probes.is_empty() { return self.emit_base(cmds); }
        let lo = mesh.bounds_min;
        let hi = mesh.bounds_max;
        let c = m.transform_point3((lo + hi) * 0.5);
        let s = m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
        self.emit_for(cmds, c, (hi - lo).length() * 0.5 * s, layer);
    }
    fn emit_for_box(&mut self, cmds: &mut Cmds, lo: Vec3, hi: Vec3, layer: i32) {
        if self.lights.is_empty() && self.probes.is_empty() { return self.emit_base(cmds); }
        self.emit_for(cmds, (lo + hi) * 0.5, (hi - lo).length() * 0.5, layer);
    }
    fn emit_for(&mut self, cmds: &mut Cmds, c: Vec3, radius: f32, layer: i32) {
        let bit = 1u32 << (layer as u32 & 31);
        // (importance, falloff, light index); the first 32 lights in reach.
        let mut hits = [(0.0f32, 0.0f32, 0usize); 32];
        let mut n = 0;
        for (i, l) in self.lights.iter().enumerate() {
            if l.culling_mask & bit == 0 || n == hits.len() { continue; }
            let d2_world = (l.pos - c).length_squared();
            let reach = l.range + radius;
            if d2_world >= reach * reach { continue; }
            let fwd = l.spot[0];
            if fwd.w > 0.0 && d2_world > radius * radius {
                // The object's sphere against the cone (a square beam reaches sqrt(2) wider in its corners).
                let v = c - l.pos;
                let z = v.dot(fwd.truncate());
                let cot = if l.spot[1].w > 0.5 { fwd.w * core::f32::consts::FRAC_1_SQRT_2 } else { fwd.w };
                let sin = 1.0 / (1.0 + cot * cot).sqrt();
                let side = (d2_world - z * z).max(0.0).sqrt();
                if side * cot * sin - z * sin > radius { continue; }
            }
            let d2 = d2_world / (l.range * l.range);
            // The shaders' point falloff (lib_unity.glsl jg_brdf1_point: Unity's _LightTexture0 curve).
            let falloff = if d2 < 1.0 { (1.0 / (1.0 + 25.0 * d2)) * ((1.0 - d2) * 5.0).clamp(0.0, 1.0) } else { 0.0 };
            hits[n] = (self.cooked[i].1 * (1.0 / (1.0 + 25.0 * d2.min(1.0))), falloff, i);
            n += 1;
        }
        let mut g = self.base;
        if !self.pick_probe(cmds, c, &mut g) && n == 0 { return self.emit_base(cmds); }
        // VR: the game is deferred (every light is per pixel); up to four are here, the most important first.
        if n > 1 { hits[..n].sort_unstable_by(|a, b| b.0.total_cmp(&a.0)); }
        for (k, &(_, falloff, i)) in hits[..n].iter().enumerate() {
            let l = &self.lights[i];
            let (pos, color) = (l.pos.extend(1.0 / (l.range * l.range)), l.color.extend(1.0));
            match k {
                0 => { g.point_light_pos = pos; g.point_light_color = color; g.point_light_spot = l.spot; }
                1 => { g.light2_pos = pos; g.light2_color = color; g.light2_spot = l.spot; }
                2 | 3 => g.more_lights[k - 2] = (pos, color, l.spot),
                _ => {
                    let dir = (l.pos - c).normalize_or_zero();
                    if falloff > 0.0 && dir != Vec3::ZERO { sh_add_directional(&mut g.sh, dir, self.cooked[i].0 * falloff); }
                }
            }
        }
        self.send(cmds, &g);
    }
}


/// True when the local box `lo..hi` under `m` is entirely outside one side of the clip volume of `clip`
/// (proj * view, GL clip space). A box with no extent (bounds never computed) is never culled.
pub(crate) fn outside_view(clip: &Mat4, m: &Mat4, lo: Vec3, hi: Vec3) -> bool {
    if lo == hi || !lo.is_finite() || !hi.is_finite() { return false; }
    let cm = *clip * *m;
    let (c, e) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    let w = cm.row(3);
    // All corners are outside a side exactly when the corner nearest to it is (speed: no corner is transformed).
    for i in 0..3 {
        let row = cm.row(i);
        for p in [w + row, w - row] {
            if p.x * c.x + p.y * c.y + p.z * c.z + p.w + p.x.abs() * e.x.abs() + p.y.abs() * e.y.abs() + p.z.abs() * e.z.abs() < 0.0 {
                return true;
            }
        }
    }
    false
}

/// `outside_view` for a point set (all points outside one side). No points: not culled.
fn outside_view_pts(clip: &Mat4, m: &Mat4, pts: &[Vec3]) -> bool {
    if pts.is_empty() { return false; }
    let cm = *clip * *m;
    let mut out = [true; 6];
    for p in pts {
        let c = cm * p.extend(1.0);
        out[0] &= c.x < -c.w;
        out[1] &= c.x > c.w;
        out[2] &= c.y < -c.w;
        out[3] &= c.y > c.w;
        out[4] &= c.z < -c.w;
        out[5] &= c.z > c.w;
        if !out.iter().any(|&o| o) { return false; }
    }
    out.iter().any(|&o| o)
}

/// Draws camera `ci` of the frame into target `tgt`, viewport `vp` (x, y, w, h: target pixels from the top-left).
fn draw_camera(cmds: &mut Cmds, fc: &FrameCtx, ci: usize, tgt: Tgt, vp: (u32, u32, u32, u32)) {
    // VR: the perspective screen cameras are seen with both eyes (also through their image-effect buffers).
    let stereo = stereo_camera(&fc.cams[ci]);
    let (tw, th) = tgt.size();
    let cam = fc.cams[ci].clone();
    let full = vp.0 == 0 && vp.1 == 0 && vp.2 >= tw && vp.3 >= th;
    let aspect = cam_aspect(vp.2 as f32, vp.3 as f32);
    let t = cam.base.transform();
    // Position and rotation only, as Unity: the loading screen's camera is scaled, and its text moved off screen.
    let mut view = cam.world_to_camera();
    let mut proj = cam.projection(aspect);
    let mut cp = t.position();
    if stereo {
        if !crate::game::vr_player::is_player_camera(cam.addr()) {
            (cp, view) = super::vr::compose_view(cp, t.rotation());
        }
        proj = super::vr::cull_projection(cam.near, cam.far);
    }
    let set_view = |cmds: &mut Cmds| if stereo {
        cmds.stereo_view(&view.to_cols_array(), cam.near, cam.far, cp.to_array());
    } else {
        cmds.view(&proj.to_cols_array(), &view.to_cols_array(), cp.to_array());
    };
    tgt.bind(cmds, vp);
    // Before the clear, so the host knows the target takes two eyes.
    if stereo { set_view(cmds); }
    let color = match cam.clear_flags { clear_flags::DEPTH | clear_flags::NOTHING => None, _ => Some(cam.clear_color) };
    if cam.clear_flags != clear_flags::NOTHING {
        if full { cmds.clear(color.unwrap_or(Vec4::ZERO).to_array(), color.is_some(), true); } else { clear_viewport(cmds, color); }
    }
    let mut mark = std::time::Instant::now();
    set_view(cmds);
    if cam.clear_flags == clear_flags::SKYBOX && !cam.orthographic { super::skybox::draw(cmds, cp, cam.far); }
    // Scene Lights -> the sun globals (builtin::Light); point/spot lights per renderer (ObjLights).
    let mut g = fc.globals;
    super::builtin::apply_lights(&mut g, cp, cam.culling_mask);
    let mut lights = super::builtin::point_lights(cam.culling_mask);
    for l in &mut lights {
        if let Some(&(_, v)) = fc.shadows.iter().find(|(id, _)| *id == l.id) { l.spot[2].w = v; }
    }
    // Slot 9 holds one pattern: a point light's, else the noise of a spot light (which otherwise stays round).
    let point = lights.iter().map(|l| l.cookie).find(|&c| c != 0);
    let spot = |slot: u8| lights.iter().filter_map(|l| l.beam).find(|b| b.1 == slot).map(|b| b.0);
    cmds.cookie_tex = point.or_else(|| spot(9)).unwrap_or(0);
    cmds.beam_tex = spot(10).unwrap_or(0);
    let mut lights = lights;
    if point.is_some() {
        for l in lights.iter_mut().filter(|l| l.beam.map_or(false, |b| b.1 == 9)) { l.spot[1].w = 0.0; }
    }    let mut ol = ObjLights::new(lights, g, cam.near, cam.far);
    ol.probes = fc.probes.clone();
    ol.emit_base(cmds);
    super::guard::since("c:setup lights", &mut mark);
    // Opaque first, then transparent back to front.
    // Transparent sort key: squared distance to the camera, or (orthographic camera) depth along its view
    // (Unity's default transparency sort mode follows the camera's projection). Unity 4 legacy particle
    // systems are sorted together with the meshes.
    let ortho_fwd = if cam.orthographic { Some(t.rotation() * Vec3::Z) } else { None };
    let sort_key = |p: Vec3| match ortho_fwd { Some(f) => (p - cp).dot(f), None => (p - cp).length_squared() };
    enum Tr {
        Mesh(Gc<MeshRenderer>, usize, Gc<Mesh>),
        Legacy(usize),
        Shuriken(usize),
        Skinned(usize, usize),
        DrawMesh(usize),
    }
    // World matrices are cached from here to the end of the gather (particles ask for them too).
    super::scene::matrix_cache(true);
    let pctx = super::particles::ViewCtx { clip: proj * view, pos: cp, rot: t.rotation(), fov: cam.fov, aspect, ortho_size: if cam.orthographic { cam.orthographic_size } else { 0.0 }, culling_mask: cam.culling_mask, slot: ci };
    let legacy = super::legacy_particles::prepare_camera(&pctx, if cam.orthographic { Some(cam.orthographic_size) } else { None });
    super::guard::since("c:legacy particles", &mut mark);
    // Shuriken particle batches join the same sort (Unity: a ParticleSystemRenderer is a transparent renderer
    // sorted by distance like any other). PORT: they were drawn after every mesh, so BTB2's classroom chalk
    // (HighSchoolChalkDrawPS at z 1) showed over the boss (z -0.5).
    let shuriken = super::particles::prepare_camera(&pctx);
    super::guard::since("c:shuriken", &mut mark);
    // (sort key, straight distance to the camera as the tie-break, item).
    let mut transparent: Vec<(f32, f32, Tr)> = Vec::new();
    // Boot line `camlog` also lists, every 30 frames, each renderer this camera sees (debugging).
    if CAMLOG.with(|c| c.get()) && super::time::frame_count() % 30 == 0 {
        for r in &fc.renderers {
            let go: Gc<GameObject> = r.base.game_object();
            if (1u32 << (go.layer as u32 & 31)) & cam.culling_mask == 0 { continue; }
            let mesh = r.current_mesh();
            let mats: Vec<String> = r.materials.iter().map(|m| format!("{}[{}] st {:x} q {} tex {}", m.shader_name, m.shader, m.state(), m.render_queue,
                m.textures[0].as_ref().map(|t| format!("{}x{}", t.width, t.height)).unwrap_or_else(|| "-".into()))).collect();
            crate::info!("drawlog f{} '{}': '{}' en {} verts {} pos {:?} mats {:?}", super::time::frame_count(), cam.base.game_object().name,
                go.name, r.base.enabled, mesh.as_ref().map(|m| m.vertices.len()).unwrap_or(0), go.transform.position(), mats);
            if let Some(m) = &mesh { crate::info!("drawlog   sub {:?} bounds {:?}..{:?} lossy {:?} uv0 {:?} col0 {:?}", m.submeshes.iter().map(|s| s.len()).collect::<Vec<_>>(), m.bounds_min, m.bounds_max, go.transform.lossy_scale(), if m.uv.len() <= 4 { m.uv.clone() } else { m.uv[..1].to_vec() }, m.colors.first()); }
        }
    }
    // Frustum culling (Unity culls every renderer whose world bounds are outside the camera's view; the port drew
    // them all: BTB1's off-screen store/weapon menus were thousands of draws a frame, ~16 ms of the core's 20).
    let clip = proj * view;
    let lod_hidden = super::lod::hidden(cp, cam.fov);
    super::guard::since("c:lod", &mut mark);
    for r in &fc.renderers {
        let go: Gc<GameObject> = r.base.game_object();
        if !r.base.enabled || (!lod_hidden.is_empty() && lod_hidden.contains(&r.addr())) { continue; }
        if (1u32 << (go.layer as u32 & 31)) & cam.culling_mask == 0 { continue; }
        let Some(mut mesh) = r.current_mesh() else { continue };
        let m = go.transform.local_to_world();
        // Sprites/quads (few vertices) are tested by their vertices (a set_vertices does not refresh the stored
        // bounds); bigger meshes by their bounds, refreshed while the vertices are newer than the GPU copy (a
        // text mesh rebuilt bigger must not be culled by its old box).
        let off = {
            if mesh.dirty && !mesh.bounds_fresh { mesh.m().recalculate_bounds(); }
            outside_view(&clip, &m, mesh.bounds_min, mesh.bounds_max)
        };
        super::prof::count_draw(off);
        if off { continue; }
        let mut lit = false;
        for (i, mat) in r.materials.iter().enumerate() {
            if mat.blend != Blend::Opaque {
                let center = (mesh.bounds_min + mesh.bounds_max) * 0.5;
                let wc = m.transform_point3(center);
                transparent.push((sort_key(wc), (wc - cp).length_squared(), Tr::Mesh(r.clone(), i, mesh.clone())));
                continue;
            }
            if !lit { ol.emit_for_mesh(cmds, &m, &mesh, go.layer); lit = true; }
            let sub = i.min(mesh.submeshes.len().saturating_sub(1));
            let id = mesh.host_id(sub);
            draw_material(cmds, id, mat, r.addr(), &model_rows(&m));
        }
    }
    super::guard::since("c:opaque loop", &mut mark);
    let outlines = super::outline::current();
    if !outlines.is_empty() {
        for r in &fc.renderers {
            let go: Gc<GameObject> = r.base.game_object();
            if !r.base.enabled || (1u32 << (go.layer as u32 & 31)) & cam.culling_mask == 0 { continue; }
            let Some(color) = super::outline::color_for(&outlines, &go) else { continue };
            let Some(mut mesh) = r.current_mesh() else { continue };
            let m = go.transform.local_to_world();
            let center = (mesh.bounds_min + mesh.bounds_max) * 0.5;
            for sub in 0..mesh.submeshes.len() {
                let id = mesh.host_id(sub);
                super::outline::draw(cmds, id, &m, center, cp, color, &model_rows(&m));
            }
        }
    }
    // Graphics.DrawMesh calls of this frame.
    let mut draw_meshes: Vec<(Gc<Mesh>, Mat4, Material, i32)> = DRAW_MESH.with(|d| d.borrow().iter()
        .filter(|c| c.camera.map_or(true, |a| a == cam.addr()) && (1u32 << (c.layer as u32 & 31)) & cam.culling_mask != 0)
        .map(|c| (c.mesh.clone(), c.follow.as_ref().map_or(c.matrix, |t| t.local_to_world()), c.material.clone(), c.layer)).collect());
    for (k, (mesh, m, mat, layer)) in draw_meshes.iter_mut().enumerate() {
        if mesh.vertices.is_empty() { continue; }
        // Unity culls DrawMesh calls by their bounds too (30 layers of fur per toy, most of them out of view).
        if outside_view(&clip, m, mesh.bounds_min, mesh.bounds_max) { continue; }
        if mat.blend != Blend::Opaque {
            if mesh.dirty && !mesh.bounds_fresh { mesh.m().recalculate_bounds(); }
            let wc = m.transform_point3((mesh.bounds_min + mesh.bounds_max) * 0.5);
            transparent.push((sort_key(wc), (wc - cp).length_squared(), Tr::DrawMesh(k)));
            continue;
        }
        ol.emit_for_mesh(cmds, m, mesh, *layer);
        let id = mesh.m().host_id(0);
        draw_material(cmds, id, mat, 0, &model_rows(m));
    }
    let skinned_transparent = super::skinning::draw_for_camera(cmds, &fc.skinned, &cam, &fc.cam_views[ci].0, cp, model_rows,
        &mut |cmds: &mut Cmds, lo: Vec3, hi: Vec3, layer: i32| ol.emit_for_box(cmds, lo, hi, layer));
    if !outlines.is_empty() {
        for d in &fc.skinned {
            let go = d.r.base.game_object();
            if (1u32 << (go.layer as u32 & 31)) & cam.culling_mask == 0 { continue; }
            let Some(color) = super::outline::color_for(&outlines, &go) else { continue };
            let center = d.model.inverse().transform_point3((d.r.cache.world_min + d.r.cache.world_max) * 0.5);
            for &id in &d.ids {
                super::outline::draw(cmds, id, &d.model, center, cp, color, &model_rows(&d.model));
            }
        }
    }
    // Opaque legacy particle batches after the opaque meshes; the rest join the transparent sort.
    for (k, d) in legacy.iter().enumerate() {
        if d.opaque {
            ol.emit_base(cmds);
            super::legacy_particles::draw(cmds, d);
        } else {
            transparent.push((d.dist, d.dist, Tr::Legacy(k)));
        }
    }
    for (k, d) in shuriken.iter().enumerate() {
        if d.opaque {
            ol.emit_base(cmds);
            super::particles::draw_prepared(cmds, d);
        } else {
            transparent.push((sort_key(d.center), (d.center - cp).length_squared(), Tr::Shuriken(k)));
        }
    }
    super::guard::since("c:drawmesh+skinned", &mut mark);
    // Transparent skinned meshes join the same back-to-front sort, as in Unity (one transparent queue per camera).
    // PORT: drawing them after every other transparent renderer put BTB2's bosses (skinned) in front of the
    // Haunted House coffin lid that closes over him (user play test 2026-12-16).
    for (c, k, i) in skinned_transparent {
        transparent.push((sort_key(c), (c - cp).length_squared(), Tr::Skinned(k, i)));
    }
    // Equal depth on an orthographic camera (EZ GUI / tk2d labels on their buttons share z): the farther one by
    // straight distance first, which puts BTB1's menu tab labels on their tabs as in the original.
    transparent.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(core::cmp::Ordering::Equal).then(b.1.partial_cmp(&a.1).unwrap_or(core::cmp::Ordering::Equal)));
    // GrabPass "Refraction" (the kaleidoscope portal and shards): one copy of the picture so far, per camera.
    // Only a camera drawing into a texture can be sampled; the kaleidoscope levels' camera always does (VHS).
    let mut grabbed = None;
    if let Tgt::Rt(src, w, h) = tgt {
        let wants = |m: &Material| m.shader == 77 || m.shader == 78;
        let users: Vec<Gc<Material>> = transparent.iter()
            .filter_map(|e| match &e.2 { Tr::Mesh(r, i, _) if wants(&r.materials[*i]) => Some(r.materials[*i].clone()), _ => None })
            .collect();
        if !users.is_empty() {
            grabbed = super::graphics::grab(cmds, src, w, h, cam.allow_hdr);
            if let Some(copy) = &grabbed {
                for m in users { m.m().set_texture("Refraction", Some(copy.clone())); }
                tgt.bind(cmds, vp);
                set_view(cmds);
            }
        }
    }
    for (_, _, tr) in transparent {
        match tr {
            Tr::Mesh(r, i, mut mesh) => {
                let m = r.base.transform().local_to_world();
                let mat = &r.materials[i];
                ol.emit_for_mesh(cmds, &m, &mesh, r.base.game_object().layer);
                let sub = i.min(mesh.submeshes.len().saturating_sub(1));
                let id = mesh.host_id(sub);
                draw_material(cmds, id, mat, r.addr(), &model_rows(&m));
            }
            Tr::Legacy(k) => {
                ol.emit_base(cmds);
                super::legacy_particles::draw(cmds, &legacy[k]);
            }
            Tr::Shuriken(k) => {
                ol.emit_base(cmds);
                super::particles::draw_prepared(cmds, &shuriken[k]);
            }
            Tr::Skinned(k, i) => {
                let d = &fc.skinned[k];
                ol.emit_for_box(cmds, d.r.cache.world_min, d.r.cache.world_max, d.r.base.game_object().layer);
                super::skinning::draw_one(cmds, d, i, model_rows);
            }
            Tr::DrawMesh(k) => {
                let (mesh, m, mat, layer) = &draw_meshes[k];
                ol.emit_for_mesh(cmds, m, mesh, *layer);
                let id = mesh.m().host_id(0);
                draw_material(cmds, id, mat, 0, &model_rows(m));
            }
        }
    }
    if let Some(copy) = grabbed { super::graphics::release_temporary(&copy); }
    super::guard::since("c:transparent", &mut mark);
    super::scene::matrix_cache(false);
    ol.emit_base(cmds);
    // Line renderers (CPU-built batches), after the camera's meshes. (Particle systems are in the sort above.)
    let ctx = super::particles::ViewCtx { clip: proj * view, pos: cp, rot: t.rotation(), fov: cam.fov, aspect, ortho_size: if cam.orthographic { cam.orthographic_size } else { 0.0 }, culling_mask: cam.culling_mask, slot: ci };
    super::lines::render_camera(cmds, &ctx);
    // Screen Space Camera / world canvases of this camera.
    super::ui::draw::render_camera(cmds, &cam, &proj, &view, &set_view);
    super::guard::since("c:lines+ui", &mut mark);
    set_target_size(None);
}

// ---------------------------------------------------------------- reflection probes (VR)

/// Side of one face of a room picture; six lie in a 3 x 2 atlas (a render target, mips made by the host).
const PROBE_FACE: u32 = 64;

struct ProbeState { tex: Gc<Texture>, faces_done: u32, next: u32, age: u32 }

thread_local! {
    static PROBES: std::cell::RefCell<std::collections::HashMap<usize, ProbeState>> = Default::default();
}

/// ReflectionProbe.RenderProbe(): draw this probe's six faces again.
pub fn probe_dirty(addr: usize) {
    PROBES.with(|p| if let Some(s) = p.borrow_mut().get_mut(&addr) { s.next = 0; });
}

/// A probe whose picture can be sampled: what a renderer inside its box reflects.
#[derive(Clone, Copy)]
struct ProbeUse { tex: u32, pos: Vec4, min: Vec4, max: Vec4, importance: i32, volume: f32 }

/// The room pictures, one face a frame. Returns the finished probes.
/// Drawn once when the level is up, and again on RenderProbe (the room's light switch).
fn render_probes(cmds: &mut Cmds, fc: &FrameCtx) -> Vec<ProbeUse> {
    // Every probe object is switched off in the game's scenes (the PC game shows no room reflections): an extra
    // here, so the inactive ones are used too, as long as their parent is there.
    let mut probes = super::scene::find_objects_of_type_all::<super::builtin::ReflectionProbe>();
    probes.retain(|p| p.base.enabled && p.base.game_object.upgrade().map(|g| g.transform.parent().map_or(true, |t| t.game_object().active_in_hierarchy())).unwrap_or(false));
    PROBES.with(|s| s.borrow_mut().retain(|k, _| probes.iter().any(|p| p.addr() == *k)));
    let mut drawn = false;
    let mut out = Vec::new();
    for p in &probes {
        let pos = p.base.transform().position();
        let (tex, face) = PROBES.with(|s| {
            let mut s = s.borrow_mut();
            let e = s.entry(p.addr()).or_insert_with(|| ProbeState { tex: Texture::render_texture(PROBE_FACE * 3, PROBE_FACE * 2, 24), faces_done: 0, next: 0, age: 0 });
            e.age = e.age.saturating_add(1);
            // A little after the level appears, so its scripts have set the lights.
            let face = if !drawn && e.age > 30 && e.next < 6 { e.next += 1; Some(e.next - 1) } else { None };
            (e.tex.clone(), face)
        });
        let id = tex.m().gpu_id();
        if id == 0 { continue; }
        if let Some(face) = face {
            drawn = true;
            draw_probe_face(cmds, fc, p, pos, id, face);
            PROBES.with(|s| if let Some(e) = s.borrow_mut().get_mut(&p.addr()) { e.faces_done |= 1 << face; });
        }
        if PROBES.with(|s| s.borrow().get(&p.addr()).map_or(false, |e| e.faces_done == 63)) {
            let c = pos + p.center;
            out.push(ProbeUse {
                tex: id,
                pos: pos.extend(p.intensity),
                min: (c - p.size * 0.5).extend(if p.box_projection { 1.0 } else { 0.0 }),
                max: (c + p.size * 0.5).extend(0.0),
                importance: p.importance,
                volume: p.size.x * p.size.y * p.size.z,
            });
        }
    }
    out
}

/// One face: the opaque renderers as a 90 degree camera at the probe sees them.
fn draw_probe_face(cmds: &mut Cmds, fc: &FrameCtx, p: &super::builtin::ReflectionProbe, pos: Vec3, id: u32, face: u32) {
    let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
    // (forward, right, up), as jg_refl in host\vr\gfx_vr.c reads them.
    let (f, r, u) = [(x, -z, y), (-x, z, y), (y, x, -z), (-y, x, z), (z, x, y), (-z, -x, y)][face as usize];
    let view = Mat4::from_rotation_translation(Quat::from_mat3(&glam::Mat3::from_cols(r, u, f)), pos).inverse();
    let (n, fa) = (p.near_clip_plane.max(0.05), p.far_clip_plane.max(1.0));
    let proj = Mat4::from_cols(
        Vec4::new(1.0, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 1.0, 0.0, 0.0),
        Vec4::new(0.0, 0.0, (fa + n) / (fa - n), 1.0),
        Vec4::new(0.0, 0.0, -2.0 * fa * n / (fa - n), 0.0),
    );
    let vp = (face % 3 * PROBE_FACE, face / 3 * PROBE_FACE, PROBE_FACE, PROBE_FACE);
    Tgt::Rt(id, PROBE_FACE * 3, PROBE_FACE * 2).bind(cmds, vp);
    cmds.cookie_tex = 0;
    cmds.beam_tex = 0;
    cmds.probe_tex = 0;
    clear_viewport(cmds, Some(Vec4::new(0.0, 0.0, 0.0, 1.0)));
    cmds.view(&proj.to_cols_array(), &view.to_cols_array(), pos.to_array());
    let mut g = fc.globals;
    super::builtin::apply_lights(&mut g, pos, p.culling_mask);
    let mut lights = super::builtin::point_lights(p.culling_mask);
    for l in &mut lights {
        if let Some(&(_, v)) = fc.shadows.iter().find(|(s, _)| *s == l.id) { l.spot[2].w = v; }
    }
    let mut ol = ObjLights::new(lights, g, n, fa);
    let clip = proj * view;
    for rd in &fc.renderers {
        let go: Gc<GameObject> = rd.base.game_object();
        if !rd.base.enabled || (1u32 << (go.layer as u32 & 31)) & p.culling_mask == 0 { continue; }
        let Some(mut mesh) = rd.current_mesh() else { continue };
        let m = go.transform.local_to_world();
        if mesh.dirty && !mesh.bounds_fresh { mesh.m().recalculate_bounds(); }
        if outside_view(&clip, &m, mesh.bounds_min, mesh.bounds_max) { continue; }
        let mut lit = false;
        for (i, mat) in rd.materials.iter().enumerate() {
            if mat.blend != Blend::Opaque { continue; }
            if !lit { ol.emit_for_mesh(cmds, &m, &mesh, go.layer); lit = true; }
            let sub = i.min(mesh.submeshes.len().saturating_sub(1));
            let mid = mesh.host_id(sub);
            draw_material(cmds, mid, mat, rd.addr(), &model_rows(&m));
        }
    }
    set_target_size(None);
}

fn stereo_camera(cam: &Camera) -> bool {
    super::vr::enabled() && !cam.orthographic && cam.target_texture.is_none()
}

/// One camera: into its target texture or the screen, through its OnRenderImage chain when it has one
/// (Unity: the camera draws into a temporary target the size of its viewport; each image effect, in component
/// order, gets (source, destination); the last destination is the camera's own target, None = the screen).
fn render_camera_full(cmds: &mut Cmds, fc: &FrameCtx, ci: usize) {
    let cam = fc.cams[ci].clone();
    let tgt = match &cam.target_texture {
        Some(t) => {
            let id = t.m().gpu_id();
            if id == 0 { return; }
            Tgt::Rt(id, t.width.max(1), t.height.max(1))
        }
        // VR: flat (orthographic) screen cameras belong to the menu / HUD layer.
        None if super::vr::enabled() && cam.orthographic => Tgt::Layer,
        None => Tgt::Screen,
    };
    // VR: no full-screen effect chain for the eyes (it would cost two extra full-resolution passes and warp the
    // picture between them); the host applies the camera's colour grade in its one resolve pass instead.
    if stereo_camera(&cam) {
        if crate::game::vr_player::loading_screen() {
            let (w, h) = screen_size();
            let t = cam.base.transform();
            tgt.bind(cmds, (0, 0, w, h));
            cmds.stereo_view(&cam.world_to_camera().to_cols_array(), cam.near, cam.far, t.position().to_array());
            cmds.clear([0.0, 0.0, 0.0, 1.0], true, true);
            return;
        }
        let go = cam.base.game_object();
        let grade = super::postfx::grade_of(&go);
        let tape = crate::game::vr_player::tape_look(&go);
        if grade.is_some() || tape.is_some() {
            let mut g = [0.0; 48];
            g[20..28].copy_from_slice(&super::postfx::bloom_of(&go));
            g[..12].copy_from_slice(&grade.unwrap_or([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]));
            g[12..20].copy_from_slice(&tape.unwrap_or([0.0; 8]));
            g[11] = crate::game::vr_player::tape_luma_offset(&go);
            let (w, h) = screen_size();
            g[28..40].copy_from_slice(&crate::game::vr_player::tape_extra(cmds, &go, w, h));
            g[40..48].copy_from_slice(&crate::game::vr_player::tape_screen(&go));
                        cmds.grade(&g);
        }
        let (w, h) = screen_size();
        draw_camera(cmds, fc, ci, tgt, (0, 0, w, h));
        return;
    }
    let (_, th) = tgt.size();
    // pixel_rect is bottom-left based; target viewports are top-left based.
    let r = cam.pixel_rect();
    let vp = (r.x as u32, (th as f32 - r.y - r.w).max(0.0) as u32, r.z.max(1.0) as u32, r.w.max(1.0) as u32);
    let effects = super::scene::render_image_handlers(&cam.base.game_object());
    if effects.is_empty() {
        draw_camera(cmds, fc, ci, tgt, vp);
        return;
    }
    // Unity: an HDR camera (allowHDR, the game's cameras all have m_HDR 1) with image effects renders into a
    // DefaultHDR (ARGBHalf) buffer, and the effects' intermediate buffers keep that format; only the last
    // effect writes the camera's own (8-bit) target. ScreenFilter's "Saturate" pass then sees values over 1
    // (additive logo/lasers/particles) as colours instead of a clipped white.
    let hdr = cam.allow_hdr;
    let src = super::graphics::get_temporary_fmt(vp.2, vp.3, 24, hdr);
    let sid = src.m().gpu_id();
    if sid == 0 {
        draw_camera(cmds, fc, ci, tgt, vp);
        return;
    }
    draw_camera(cmds, fc, ci, Tgt::Rt(sid, vp.2, vp.3), (0, 0, vp.2, vp.3));
    let final_dst = cam.target_texture.clone();
    super::graphics::begin_chain(final_dst.clone(), vp, cam.near, cam.far);
    let mut cur = src;
    let n = effects.len();
    for (k, (class, slot, f)) in effects.into_iter().enumerate() {
        let last = k + 1 == n;
        let dst = if last { final_dst.clone() } else { Some(super::graphics::get_temporary_fmt(vp.2, vp.3, 0, hdr)) };
        super::graphics::reset_blits();
        let (s2, d2) = (cur.clone(), dst.clone());
        super::graphics::install_frame(cmds, || {
            super::guard::call(class, "OnRenderImage", || f(&slot, Some(s2), d2));
        });
        if super::graphics::blits() == 0 {
            // Unity would show whatever was in the destination; keep the picture instead (one log per class).
            super::graphics::warn_once(&format!("noblit-{class}"), &format!("OnRenderImage on {class} drew nothing into its destination: the source is copied"));
            super::graphics::blit_in(cmds, &cur, dst.as_ref());
        }
        super::graphics::release_temporary(&cur);
        match dst {
            Some(d) => cur = d,
            None => break,
        }
    }
    super::graphics::end_chain();
    set_target_size(None);
}

/// Draws every active camera's view of the scene: cameras with a target texture first (Unity renders
/// off-screen cameras before the screen ones), each group by depth; then the overlay canvases.
pub fn render_frame(cmds: &mut Cmds) {
    let (sw, sh) = screen_size();
    let aspect = sw as f32 / sh.max(1) as f32;
    super::prof::sub_start();
    let mut cams = super::scene::find_objects_of_type::<Camera>();
    cams.retain(|c| c.base.enabled && c.base.game_object.upgrade().map(|g| g.active_in_hierarchy()).unwrap_or(false));
    cams.sort_by(|a, b| a.depth.partial_cmp(&b.depth).unwrap_or(core::cmp::Ordering::Equal));
    super::ui::draw::begin_frame();
    let renderers = super::scene::find_objects_of_type::<MeshRenderer>();
    // Property blocks of renderers that are gone.
    if BLOCKS.with(|b| !b.borrow().is_empty()) {
        let mut live: std::collections::HashSet<usize> = renderers.iter().map(|r| r.addr()).collect();
        live.extend(super::scene::find_objects_of_type::<super::skinning::SkinnedMeshRenderer>().iter().map(|r| r.addr()));
        BLOCKS.with(|b| b.borrow_mut().retain(|k, _| live.contains(k)));
    }
    // SkinnedMeshRenderers: skinned once per frame if any camera sees them (skinning.rs).
    let cam_views: Vec<(Mat4, u32)> = cams
        .iter()
        .map(|c| {
            let a = match &c.target_texture { Some(t) => cam_aspect(t.width as f32 * c.rect.z, t.height as f32 * c.rect.w), None => aspect * c.rect.z / c.rect.w.max(1e-6) };
            if stereo_camera(c) {
                let t = c.base.transform();
                let view = if crate::game::vr_player::is_player_camera(c.addr()) { c.world_to_camera() } else { super::vr::compose_view(t.position(), t.rotation()).1 };
                return (super::vr::cull_projection(c.near, c.far) * view, c.culling_mask);
            }
            (c.projection(a) * c.world_to_camera(), c.culling_mask)
        })
        .collect();
    super::prof::sub_lap(12);
    let skinned = super::skinning::prepare_frame(&cam_views);
    super::prof::sub_lap(13);
    let fc = FrameCtx { cams, cam_views, renderers, skinned, globals: globals(), shadows: Vec::new(), probes: Vec::new() };
    let mut fc = fc;
    // Shadows for what the last screen camera with a perspective view sees.
    if let Some(eye) = fc.cams.iter().rev().find(|c| c.target_texture.is_none() && !c.orthographic).map(|c| (c.base.transform().position(), c.culling_mask)) {
        let lights = super::builtin::point_lights(eye.1);
        fc.shadows = super::guard::timed("shadows", || super::shadows::render(cmds, &fc.renderers, &fc.skinned, &lights, eye.0, model_rows,
            &mut |cmds: &mut Cmds| clear_viewport(cmds, Some(Vec4::ONE)), outside_view));
    } else {
        cmds.shadow_tex = 0;
        super::shadows::clear_sun();
    }
    cmds.probe_tex = 0;
    if super::vr::enabled() { fc.probes = super::guard::timed("probes", || render_probes(cmds, &fc)); }
    let rt_cams: Vec<usize> = (0..fc.cams.len()).filter(|&i| fc.cams[i].target_texture.is_some()).collect();
    let screen_cams: Vec<usize> = (0..fc.cams.len()).filter(|&i| fc.cams[i].target_texture.is_none()).collect();
    if CAMLOG.with(|c| c.get()) && super::time::frame_count() % 30 == 0 {
        for c in &fc.cams {
            let fx: Vec<&str> = super::scene::render_image_handlers(&c.base.game_object()).iter().map(|h| h.0).collect();
            crate::info!("camlog f{}: '{}' depth {} target {:?} rect {:?} clear {} mask {:x} fov {} far {} effects {:?}", super::time::frame_count(), c.base.game_object().name, c.depth,
                c.target_texture.as_ref().map(|t| (t.width, t.height, t.point)), c.rect.to_array(), c.clear_flags, c.culling_mask, c.fov, c.far, fx);
            crate::info!("camlog f{}: '{}' pos {:?} rot {:?} ortho {} size {} near {} enabled {}", super::time::frame_count(), c.base.game_object().name, c.base.transform().position(), c.base.transform().rotation(), c.orthographic, c.orthographic_size, c.near, c.base.enabled);
        }
        let g = &fc.globals;
        crate::info!("camlog f{}: sky fog {:?} mode {} hsv {:?} exp {} hor {} hue {}", super::time::frame_count(), g.fog, g.sky_mode, g.sky_hsv_offset,
            g.sky_exposure, g.sky_horizon_exposure, g.sky_fog_hue_shift);
        crate::info!("camlog f{}: unity fog mode {} params {:?} colour {:?} ambient sky {:?} sh0 {:?}", super::time::frame_count(), g.unity_fog_mode, g.unity_fog_params, g.fog_color,
            super::render_settings::ambient_sky_color(), g.sh[0]);
        for l in super::builtin::lights() {
            crate::info!("camlog f{}: light '{}' kind {} pos {:?} range {} intensity {} colour {:?} mask {:x}", super::time::frame_count(), l.base.game_object().name, l.kind,
                l.base.transform().position(), l.range, l.intensity, l.color, l.culling_mask);
        }
    }
    for ci in rt_cams { render_camera_full(cmds, &fc, ci); }
    cmds.target(0, 0, 0, sw, sh);
    // Nothing guarantees the first camera clears (Depth / Nothing flags, or a camera rect): start black.
    let first_clears_all = screen_cams.first().map(|&i| {
        let c = &fc.cams[i];
        matches!(c.clear_flags, clear_flags::SKYBOX | clear_flags::SOLID_COLOR) && c.rect == Vec4::new(0.0, 0.0, 1.0, 1.0)
    });
    if first_clears_all != Some(true) {
        cmds.clear([0.0, 0.0, 0.0, 1.0], true, true);
    }
    if super::vr::enabled() {
        // The flat layers start empty; the host shows them in the world (2) and over the whole view (3).
        for layer in [2, 3] {
            cmds.target(layer, 0, 0, sw, sh);
            cmds.clear([0.0; 4], true, true);
        }
        cmds.target(0, 0, 0, sw, sh);
        if let Some(&ci) = screen_cams.iter().rev().find(|&&i| stereo_camera(&fc.cams[i])) {
            crate::game::vr_player::camera_taken(fc.cams[ci].addr());
        }
    }
    for ci in screen_cams { render_camera_full(cmds, &fc, ci); }
    super::graphics::draw_side_frame(cmds);
    super::prof::sub_lap(14);
    // Screen Space Overlay canvases on top of everything (a RawImage showing a RenderTexture samples it).
    cmds.target(if super::vr::enabled() { 2 } else { 0 }, 0, 0, sw, sh);
    set_target_size(None);
    super::ui::draw::render_overlay(cmds);
    super::graphics::draw_screen_hook(cmds);
    super::prof::sub_lap(15);
    super::graphics::end_frame();
    DRAW_MESH.with(|d| d.borrow_mut().clear());
    let _ = world();
}

