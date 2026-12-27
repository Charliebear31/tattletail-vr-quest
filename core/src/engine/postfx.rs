//! UnityEngine.PostProcessing (post-processing stack v1), the parts this game's four profiles switch on:
//! bloom with lens dirt, colour grading (post exposure + neutral tonemapper), chromatic aberration, grain,
//! vignette. SMAA is not run, nor the commercial profile's occlusion and depth of field: the only cameras with that profile are switched off in their scenes.
//! A profile is a shared asset, as in Unity: scripts that change it change it for every camera using it.

use std::cell::RefCell;
use std::collections::HashMap;

use super::assets::{LoadCtx, Value};
use super::graphics;
use super::render::{Material, Texture};
use super::shader_table::{self, POST_BLOOM_BRIGHT, POST_BLUR, POST_UBER};
use super::gc::Gc;
use super::scene::{Base, CompSlot};
use glam::Vec4;

#[derive(Clone, Default)]
pub struct Settings {
    pub bloom_on: bool,
    pub bloom_intensity: f32,
    pub bloom_threshold: f32,
    pub bloom_soft_knee: f32,
    pub dirt_intensity: f32,
    pub dirt: Option<Gc<Texture>>,
    pub grading_on: bool,
    pub post_exposure: f32,
    pub tonemapper: i32,
    pub chroma_on: bool,
    pub chroma_intensity: f32,
    pub grain_on: bool,
    pub grain_intensity: f32,
    pub grain_lum: f32,
    pub vignette_on: bool,
    pub vignette_intensity: f32,
    pub vignette_smoothness: f32,
    pub vignette_roundness: f32,
    pub vignette_rounded: bool,
    pub vignette_color: Vec4,
}

/// C# `PostProcessingProfile`.
#[derive(Clone, Default)]
pub struct PostProcessingProfile {
    pub s: Settings,
}

thread_local! {
    static PROFILES: RefCell<HashMap<(u32, u32), Gc<PostProcessingProfile>>> = RefCell::new(HashMap::new());
}

fn parse(v: &Value, cx: &LoadCtx) -> Settings {
    let on = |k: &str| v.get(k).get("m_Enabled").bool();
    let set = |k: &str| v.get(k).get("m_Settings").clone();
    let bloom = set("bloom");
    let grading = set("colorGrading");
    let grain = set("grain");
    let vig = set("vignette");
    Settings {
        bloom_on: on("bloom"),
        bloom_intensity: bloom.get("bloom").get("intensity").f32(),
        bloom_threshold: bloom.get("bloom").get("threshold").f32(),
        bloom_soft_knee: bloom.get("bloom").get("softKnee").f32(),
        dirt_intensity: bloom.get("lensDirt").get("intensity").f32(),
        dirt: cx.tex(bloom.get("lensDirt").get("texture")),
        grading_on: on("colorGrading"),
        post_exposure: grading.get("basic").get("postExposure").f32(),
        tonemapper: grading.get("tonemapping").get("tonemapper").i32(),
        chroma_on: on("chromaticAberration"),
        chroma_intensity: set("chromaticAberration").get("intensity").f32(),
        grain_on: on("grain"),
        grain_intensity: grain.get("intensity").f32(),
        grain_lum: grain.get("luminanceContribution").f32(),
        vignette_on: on("vignette"),
        vignette_intensity: vig.get("intensity").f32(),
        vignette_smoothness: vig.get("smoothness").f32(),
        vignette_roundness: vig.get("roundness").f32(),
        vignette_rounded: vig.get("rounded").bool(),
        vignette_color: vig.get("color").color(),
    }
}

/// The profile asset a serialized reference points at.
pub fn load_profile(v: &Value, cx: &LoadCtx) -> Option<Gc<PostProcessingProfile>> {
    let r = v.obj_ref()?;
    let key = (r.entry, r.obj);
    if let Some(p) = PROFILES.with(|m| m.borrow().get(&key).cloned()) { return Some(p); }
    let Some((file, i)) = super::assets::object(r) else {
        crate::warn!("post-processing profile reference not found");
        return None;
    };
    let p = Gc::new(PostProcessingProfile { s: parse(&file.objs[i as usize].value, cx) });
    PROFILES.with(|m| m.borrow_mut().insert(key, p.clone()));
    Some(p)
}

#[derive(Clone, Default)]
struct Mats {
    bright: Option<Gc<Material>>,
    blur_h: Option<Gc<Material>>,
    blur_v: Option<Gc<Material>>,
    uber: Option<Gc<Material>>,
}

/// C# `PostProcessingBehaviour` (on a camera).
#[derive(Clone, Default)]
pub struct PostProcessingBehaviour {
    pub base: Base,
    pub profile: Option<Gc<PostProcessingProfile>>,
    mats: Mats,
}

impl crate::engine::scene::Component for PostProcessingBehaviour {
    crate::component_base!(PostProcessingBehaviour, 0);
    fn clone_box(&self) -> Option<Box<dyn crate::engine::scene::Component>> {
        let mut c = PostProcessingBehaviour { profile: self.profile.clone(), ..Default::default() };
        c.base.enabled = self.base.enabled;
        Some(Box::new(c))
    }
}

pub fn ld_behaviour(g: &Gc<PostProcessingBehaviour>, f: &Value, cx: &LoadCtx) {
    g.m().profile = load_profile(f.get("profile"), cx);
}

fn material(id: u32) -> Option<Gc<Material>> {
    let def = shader_table::SHADERS.iter().find(|d| d.id == id)?;
    Some(Gc::new(shader_table::material(def)))
}

fn on_render_image(slot: &CompSlot, src: Option<Gc<Texture>>, dst: Option<Gc<Texture>>) {
    let (Some(g), Some(src)) = (Gc::<PostProcessingBehaviour>::from_any(&slot.any), src) else { return };
    let Some(profile) = g.profile.clone() else { return };
    let p = &profile.s;
    let me = g.m();
    if me.mats.uber.is_none() {
        me.mats = Mats { bright: material(POST_BLOOM_BRIGHT), blur_h: material(POST_BLUR), blur_v: material(POST_BLUR), uber: material(POST_UBER) };
    }
    let (Some(bright), Some(blur_h), Some(blur_v), Some(uber)) =
        (me.mats.bright.clone(), me.mats.blur_h.clone(), me.mats.blur_v.clone(), me.mats.uber.clone()) else { return };
    let (w, h) = (src.width.max(8), src.height.max(8));

    let mut bloom = None;
    if p.bloom_on && p.bloom_intensity > 0.0 {
        let lin = |x: f32| x.max(0.0).powf(2.2);
        let t = lin(p.bloom_threshold);
        let knee = t * p.bloom_soft_knee + 1e-5;
        bright.m().set_vector("_Curve", Vec4::new(t - knee, knee * 2.0, 0.25 / knee, t));
        bright.m().set_vector("_Texel", Vec4::new(1.0 / w as f32, 1.0 / h as f32, 0.0, 0.0));
        // A quarter and an eighth of the frame: the blur's reach stands for the profile's radius.
        let q = graphics::get_temporary_fmt(w / 4, h / 4, 0, true);
        let a = graphics::get_temporary_fmt(w / 8, h / 8, 0, true);
        let b = graphics::get_temporary_fmt(w / 8, h / 8, 0, true);
        graphics::blit(Some(&src), Some(&q), Some(&bright), 0);
        for (i, from) in [&q, &b].into_iter().enumerate() {
            let k = 1.0 + i as f32;
            blur_h.m().set_vector("_Step", Vec4::new(k * 8.0 / w as f32, 0.0, 0.0, 0.0));
            graphics::blit(Some(from), Some(&a), Some(&blur_h), 0);
            blur_v.m().set_vector("_Step", Vec4::new(0.0, k * 8.0 / h as f32, 0.0, 0.0));
            graphics::blit(Some(&a), Some(&b), Some(&blur_v), 0);
        }
        graphics::release_temporary(&q);
        graphics::release_temporary(&a);
        bloom = Some(b);
    }

    {
        let u = uber.m();
        let grade = p.grading_on;
        u.set_float("_Exposure", if grade { p.post_exposure.exp2() } else { 1.0 });
        u.set_float("_Tonemap", if grade && p.tonemapper != 0 { 1.0 } else { 0.0 });
        u.set_float("_Chroma", if p.chroma_on { p.chroma_intensity * 0.03 } else { 0.0 });
        u.set_float("_BloomIntensity", if bloom.is_some() { p.bloom_intensity } else { 0.0 });
        let vi = if p.vignette_on { p.vignette_intensity * 3.0 } else { 0.0 };
        let round = (1.0 - p.vignette_roundness) * 6.0 + p.vignette_roundness;
        u.set_vector("_Vignette", Vec4::new(vi, p.vignette_smoothness * 5.0, round, if p.vignette_rounded { 1.0 } else { 0.0 }));
        u.set_vector("_VignetteColor", p.vignette_color);
        u.set_float("_GrainLum", p.grain_lum);
        u.set_float("_GrainIntensity", if p.grain_on { p.grain_intensity } else { 0.0 });
        u.set_float("_GrainTime", super::time::frame_count() as f32 * 0.618034);
        u.set_float("_DirtIntensity", if p.dirt.is_some() { p.dirt_intensity } else { 0.0 });
        u.set_float("_Aspect", w as f32 / h as f32);
        u.set_texture("_BloomTex", bloom.clone());
        u.set_texture("_DirtTex", p.dirt.clone());
    }
    graphics::blit(Some(&src), dst.as_ref(), Some(&uber), 0);
    if let Some(b) = bloom { graphics::release_temporary(&b); }
}

/// VR: this camera's bloom (curve, then intensity), for the host's own bloom passes (host.rs OP_GRADE).
pub fn bloom_of(go: &Gc<super::scene::GameObject>) -> [f32; 8] {
    let mut out = [0.0; 8];
    let Some(b) = go.get_component::<PostProcessingBehaviour>() else { return out };
    if !b.base.enabled { return out; }
    let Some(p) = b.profile.as_ref().map(|p| &p.s) else { return out };
    // Colour fringes and lens dirt (strength, texture) are the host's too.
    out[5] = if p.chroma_on { p.chroma_intensity * 0.03 } else { 0.0 };
    if let Some(d) = &p.dirt { out[6] = p.dirt_intensity; out[7] = d.m().gpu_id() as f32; }
    if !p.bloom_on || p.bloom_intensity <= 0.0 { return out; }
    let t = super::render::gamma_to_linear(p.bloom_threshold.max(0.0));
    let knee = t * p.bloom_soft_knee + 1e-5;
    out[..5].copy_from_slice(&[t - knee, knee * 2.0, 0.25 / knee, t, p.bloom_intensity]);
    out
}

/// VR: the grade of this camera's post-processing profile (host.rs OP_GRADE).
pub fn grade_of(go: &Gc<super::scene::GameObject>) -> Option<[f32; 12]> {
    let b = go.get_component::<PostProcessingBehaviour>()?;
    if !b.base.enabled { return None; }
    let p = &b.profile.as_ref()?.s;
    let grade = p.grading_on;
    let vi = if p.vignette_on { p.vignette_intensity * 3.0 } else { 0.0 };
    let round = (1.0 - p.vignette_roundness) * 6.0 + p.vignette_roundness;
    Some([
        if grade { p.post_exposure.exp2() } else { 1.0 },
        if grade { p.tonemapper as f32 } else { 0.0 }, // 1 = ACES, 2 = Neutral
        if p.grain_on { p.grain_intensity } else { 0.0 },
        p.grain_lum,
        vi, p.vignette_smoothness * 5.0, round, if p.vignette_rounded { 1.0 } else { 0.0 },
        p.vignette_color.x, p.vignette_color.y, p.vignette_color.z, p.vignette_color.w,
    ])
}

pub fn register() {
    super::scene::register_render_image::<PostProcessingBehaviour>("PostProcessingBehaviour", None, on_render_image);
}
