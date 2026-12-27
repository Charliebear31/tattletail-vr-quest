//! Helpers of the `chars` porting job (Unity / .NET calls the engine does not have in one piece).

use crate::engine::assets::{self, LoadCtx, ObjRef, Prefab};
use crate::engine::scene::{Component, GameObject, Transform};
use crate::engine::Gc;
use crate::game::assembly_c_sharp::level_data::LevelData;
use crate::game::assembly_c_sharp::level_flow::LevelFlow;
use crate::game::assembly_c_sharp::gd::GD;
use std::cell::RefCell;

/// `LayerMask.NameToLayer` for the layers of ProjectSettings/TagManager.asset.
// ENGINE-GAP: the engine does not load the TagManager layer names.
pub fn name_to_layer(name: &str) -> i32 {
    const LAYERS: [&str; 14] = ["Default", "TransparentFX", "Ignore Raycast", "", "Water", "UI", "", "", "Item", "Player", "Jumpscare", "Trigger", "SeeThrough", "Carryable"];
    LAYERS.iter().position(|l| *l == name).map(|i| i as i32).unwrap_or(-1)
}

/// Unity `go != null`: a reference that is set and not destroyed.
pub fn go_alive(g: &Option<Gc<GameObject>>) -> bool { g.as_ref().is_some_and(|g| !g.destroyed) }

/// Unity `component != null`.
pub fn alive<T: Component>(c: &Option<Gc<T>>) -> bool { c.as_ref().is_some_and(|c| !Component::base(&**c).is_destroyed()) }

/// `transform.Find`-free parent walk: `t.gameObject`.
pub fn go_of(t: &Gc<Transform>) -> Gc<GameObject> { t.game_object() }

/// `Utils.GetLevelFlow().GetLevelByEnum(GD.currentLevel)`.
pub fn current_level_data() -> Option<Gc<LevelData>> {
    crate::game::assembly_c_sharp::utils::Utils::get_level_flow()?.get_level_by_enum(GD::current_level())
}

thread_local! {
    static LEVEL_FLOW: RefCell<Option<Gc<LevelFlow>>> = const { RefCell::new(None) };
}

/// The main object of a `Resources.Load(path)` asset file: (file entry, object index of `class_id`).
fn resource_object(path: &str, class_id: u16) -> Option<ObjRef> {
    for e in assets::resources_find(path) {
        if assets::entry_kind(e) != assets::KIND_OBJECTS { continue; }
        let Some(f) = assets::objects(e) else { continue };
        if let Some(i) = f.objs.iter().position(|o| o.class_id == class_id) {
            return Some(ObjRef { entry: e, obj: i as u32 });
        }
    }
    None
}

/// `Resources.Load<LevelFlow>("GameLevelFlow")` (one shared instance, like a Unity asset).
pub fn level_flow() -> Option<Gc<LevelFlow>> {
    if let Some(f) = LEVEL_FLOW.with(|l| l.borrow().clone()) { return Some(f); }
    let r = resource_object("GameLevelFlow", 114)?;
    let (file, i) = assets::object(r)?;
    let n = file.objs.len();
    let cx = LoadCtx { file: file.clone(), gos: vec![None; n], comps: vec![None; n], owner: vec![None; n] };
    let flow = Gc::new(LevelFlow::from_serialized(&file.objs[i as usize].value, &cx));
    LEVEL_FLOW.with(|l| *l.borrow_mut() = Some(flow.clone()));
    Some(flow)
}

/// `Resources.Load(path)` of a prefab.
pub fn resource_prefab(path: &str) -> Option<Prefab> {
    for e in assets::resources_find(path) {
        if assets::entry_kind(e) != assets::KIND_OBJECTS { continue; }
        let Some(p) = assets::pack() else { return None };
        let full = p.entries[e as usize].path.clone();
        if let Some(p) = assets::find_prefab(&full) { return Some(p); }
    }
    None
}

/// .NET Framework `System.Random` (Knuth's subtractive generator), for `new System.Random()`.
pub struct NetRandom {
    seed_array: [i32; 56],
    inext: usize,
    inextp: usize,
}

impl NetRandom {
    pub fn new(seed: i32) -> Self {
        const MBIG: i32 = i32::MAX;
        const MSEED: i32 = 161803398;
        let mut a = [0i32; 56];
        let sub = if seed == i32::MIN { MBIG } else { seed.abs() };
        let mut mj = MSEED - sub;
        a[55] = mj;
        let mut mk: i32 = 1;
        for i in 1..55 {
            let ii = (21 * i) % 55;
            a[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 { mk = mk.wrapping_add(MBIG); }
            mj = a[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                a[i] = a[i].wrapping_sub(a[1 + (i + 30) % 55]);
                if a[i] < 0 { a[i] = a[i].wrapping_add(MBIG); }
            }
        }
        NetRandom { seed_array: a, inext: 0, inextp: 21 }
    }

    fn internal_sample(&mut self) -> i32 {
        let mut inext = self.inext + 1;
        if inext >= 56 { inext = 1; }
        let mut inextp = self.inextp + 1;
        if inextp >= 56 { inextp = 1; }
        let mut r = self.seed_array[inext].wrapping_sub(self.seed_array[inextp]);
        if r == i32::MAX { r -= 1; }
        if r < 0 { r = r.wrapping_add(i32::MAX); }
        self.seed_array[inext] = r;
        self.inext = inext;
        self.inextp = inextp;
        r
    }

    /// `Random.Next(maxValue)`.
    pub fn next(&mut self, max_value: i32) -> i32 {
        (self.internal_sample() as f64 * (1.0 / i32::MAX as f64) * max_value as f64) as i32
    }
}

thread_local! {
    static NET_RNG: RefCell<Option<NetRandom>> = const { RefCell::new(None) };
}

/// `MathUtil.rng.Next(max)`. .NET seeds `new Random()` with Environment.TickCount.
pub fn math_rng_next(max_value: i32) -> i32 {
    NET_RNG.with(|r| {
        r.borrow_mut()
            .get_or_insert_with(|| NetRandom::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i32).unwrap_or(0)))
            .next(max_value)
    })
}

/// ENGINE-GAP: UI Image has no custom material. Stands in for `Herotwin/UIProgressBar` (a TopColor/BottomColor
/// gradient cut off horizontally at `_Cutoff`): the image gets a generated gradient sprite drawn as a
/// horizontally filled Image with fillAmount = cutoff.
pub fn ui_bar_set_cutoff(image: &Option<Gc<crate::engine::ui::Image>>, top: [f32; 3], bottom: [f32; 3], cutoff: f32) {
    use crate::engine::ui::graphic::{FillMethod, ImageType, Sprite};
    let Some(mut image) = image.clone() else { return };
    if image.sprite.is_none() {
        const H: u32 = 32;
        let mut rgba = Vec::with_capacity((H * 4 * 4) as usize);
        for y in 0..H {
            let k = y as f32 / (H - 1) as f32;
            for _ in 0..4 {
                for c in 0..3 {
                    rgba.push(((bottom[c] + (top[c] - bottom[c]) * k) * 255.0 + 0.5) as u8);
                }
                rgba.push(255);
            }
        }
        let tex = crate::engine::render::Texture::from_rgba("UIProgressBar", 4, H, &rgba, false, true);
        let i = image.m();
        i.sprite = Some(Sprite::whole("UIProgressBar", tex, 100.0));
        i.image_type = ImageType::Filled;
        i.fill_method = FillMethod::Horizontal;
        i.fill_origin = 0;
    }
    image.m().fill_amount = cutoff.clamp(0.0, 1.0);
}

/// ENGINE-GAP: `Animation.AddClip(clip, name)`; the engine's legacy Animation finds clips by their own name.
pub fn animation_add_clip(anim: &Gc<crate::engine::animation::Animation>, clip: &Option<Gc<crate::engine::animation::AnimationClip>>, name: &str) {
    let Some(clip) = clip else { return };
    let mut named = (**clip).clone();
    named.name = name.to_string();
    anim.clone().m().clips.push(Gc::new(named));
}
/// ENGINE-GAP: `Animation.Rewind(name)`.
pub fn animation_rewind(anim: &Gc<crate::engine::animation::Animation>, name: &str) {
    if let Some(state) = anim.clone().m().get_state(name) {
        state.time = 0.0;
    }
}
