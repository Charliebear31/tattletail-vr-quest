//! Unity / .NET bits the game's signatures need that engine/ does not provide (yet), and the field loaders
//! the generated `load_serialized` functions call. Written by hand in tools/skelgen/unity_compat_head.rs;
//! the generated stubs at the end of this file are appended by skelgen. Move things into engine/ when the
//! engine grows them (and change the skelgen type table to point there).

use crate::engine::assets::{self, LoadCtx, ObjRef, Prefab, Value};
use crate::engine::scene::{CompSlot, Component, GameObject, Remap, Transform};
use crate::engine::{Gc, Quat, Vec2, Vec3, Vec4};
use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::pin::Pin;
use std::rc::Rc;

// ---------------------------------------------------------------- .NET

/// C# `object`: any reference (null = None). Boxed value types are `Rc<T>` too.
pub type Object = Option<Rc<dyn Any>>;

/// `System.Collections.Generic.Dictionary<K, V>` with .NET's iteration order: entries in insertion order,
/// a removed entry's slot is reused by the next insert (last removed first), as in the BCL's free list.
#[derive(Clone)]
pub struct Dictionary<K, V> {
    slots: Vec<Option<(K, V)>>,
    free: Vec<usize>,
    index: HashMap<K, usize>,
}

impl<K, V> Default for Dictionary<K, V> {
    fn default() -> Self { Dictionary { slots: Vec::new(), free: Vec::new(), index: HashMap::new() } }
}

impl<K: Hash + Eq + Clone, V> Dictionary<K, V> {
    pub fn new() -> Self { Self::default() }
    pub fn count(&self) -> i32 { self.index.len() as i32 }
    pub fn len(&self) -> usize { self.index.len() }
    pub fn is_empty(&self) -> bool { self.index.is_empty() }
    pub fn contains_key(&self, k: &K) -> bool { self.index.contains_key(k) }
    pub fn get(&self, k: &K) -> Option<&V> { self.index.get(k).and_then(|&i| self.slots[i].as_ref().map(|e| &e.1)) }
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        let i = *self.index.get(k)?;
        self.slots[i].as_mut().map(|e| &mut e.1)
    }
    /// `d[k] = v`: replaces in place (keeps the position) or inserts.
    pub fn set(&mut self, k: K, v: V) {
        if let Some(&i) = self.index.get(&k) {
            self.slots[i].as_mut().unwrap().1 = v;
            return;
        }
        let i = match self.free.pop() {
            Some(i) => i,
            None => { self.slots.push(None); self.slots.len() - 1 }
        };
        self.index.insert(k.clone(), i);
        self.slots[i] = Some((k, v));
    }
    /// `d.Add(k, v)`: C# throws if the key exists.
    pub fn add(&mut self, k: K, v: V) {
        if self.index.contains_key(&k) { panic!("Dictionary.Add: duplicate key"); }
        self.set(k, v);
    }
    pub fn try_add(&mut self, k: K, v: V) -> bool {
        if self.index.contains_key(&k) { return false; }
        self.set(k, v);
        true
    }
    pub fn remove(&mut self, k: &K) -> bool {
        match self.index.remove(k) {
            Some(i) => { self.slots[i] = None; self.free.push(i); true }
            None => false,
        }
    }
    pub fn clear(&mut self) { self.slots.clear(); self.free.clear(); self.index.clear(); }
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> { self.slots.iter().filter_map(|e| e.as_ref().map(|(k, v)| (k, v))) }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> { self.slots.iter_mut().filter_map(|e| e.as_mut().map(|(k, v)| (&*k, v))) }
    pub fn keys(&self) -> Vec<K> { self.iter().map(|(k, _)| k.clone()).collect() }
    pub fn values(&self) -> Vec<V> where V: Clone { self.iter().map(|(_, v)| v.clone()).collect() }
}

impl<K: Hash + Eq + Clone, V> std::ops::Index<&K> for Dictionary<K, V> {
    type Output = V;
    fn index(&self, k: &K) -> &V { self.get(k).expect("KeyNotFoundException") }
}

/// `System.Collections.Generic.HashSet<T>` with .NET's iteration order (see Dictionary).
#[derive(Clone)]
pub struct HashSet<T> {
    d: Dictionary<T, ()>,
}
impl<T> Default for HashSet<T> {
    fn default() -> Self { HashSet { d: Dictionary::default() } }
}
impl<T: Hash + Eq + Clone> HashSet<T> {
    pub fn new() -> Self { Self::default() }
    pub fn count(&self) -> i32 { self.d.count() }
    pub fn len(&self) -> usize { self.d.len() }
    pub fn contains(&self, v: &T) -> bool { self.d.contains_key(v) }
    pub fn add(&mut self, v: T) -> bool { self.d.try_add(v, ()) }
    pub fn remove(&mut self, v: &T) -> bool { self.d.remove(v) }
    pub fn clear(&mut self) { self.d.clear() }
    pub fn iter(&self) -> impl Iterator<Item = &T> { self.d.iter().map(|(k, _)| k) }
    pub fn to_vec(&self) -> Vec<T> { self.d.keys() }
}

/// `System.Type` (FullSerializer / `GetType()` / `typeof`): Rust TypeId plus the C# name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Type {
    pub id: Option<TypeId>,
    pub name: &'static str,
}
impl Default for Type {
    fn default() -> Self { Type { id: None, name: "" } }
}
impl Type {
    pub fn of<T: 'static>(name: &'static str) -> Type { Type { id: Some(TypeId::of::<T>()), name } }
}

#[derive(Clone, Debug, Default)]
pub struct Exception {
    pub message: String,
}

/// `System.Random` (seeded .NET Random). PORT: the subtractive generator is not written yet.
#[derive(Clone, Debug, Default)]
pub struct SysRandom {
    pub seed: i32,
}

#[derive(Clone, Debug, Default)]
pub struct StringBuilder {
    pub s: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DateTime {
    pub ticks: i64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimeSpan {
    pub ticks: i64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Guid(pub u128);
#[derive(Clone, Copy, Debug, Default)]
pub struct Stopwatch {
    pub start: f64,
}

// ---------------------------------------------------------------- coroutines

/// A stored C# `IEnumerator` (a coroutine not started yet, or a `Func<IEnumerator>` result).
#[derive(Clone, Default)]
pub struct IEnumerator(pub Option<Rc<RefCell<Option<Pin<Box<dyn Future<Output = ()>>>>>>>);
impl IEnumerator {
    pub fn new(f: impl Future<Output = ()> + 'static) -> Self { IEnumerator(Some(Rc::new(RefCell::new(Some(Box::pin(f)))))) }
    pub fn is_null(&self) -> bool { self.0.is_none() }
    /// Takes the future out (a C# IEnumerator can only be run once).
    pub fn take(&self) -> Option<Pin<Box<dyn Future<Output = ()>>>> { self.0.as_ref().and_then(|c| c.borrow_mut().take()) }
}

/// `StartCoroutine(IEnumerator)` for a stored enumerator.
pub fn start_ie(owner: &crate::engine::scene::Base, ie: IEnumerator) -> Option<crate::engine::coroutine::CoroutineId> {
    let f = ie.take()?;
    Some(crate::engine::coroutine::start_coroutine(owner, f))
}

/// Unity.Jobs.IJob: the game's job structs implement this; jobs run synchronously here.
pub trait IJob {
    fn execute(&mut self);
}
#[derive(Clone, Copy, Debug, Default)]
pub struct JobHandle {
    pub done: bool,
}

// ---------------------------------------------------------------- Unity value types the engine lacks

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color32 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}
impl Color32 {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self { Color32 { r, g, b, a } }
    pub fn to_color(self) -> Vec4 { Vec4::new(self.r as f32 / 255.0, self.g as f32 / 255.0, self.b as f32 / 255.0, self.a as f32 / 255.0) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Vector3Int {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}
impl Vector3Int {
    pub const fn new(x: i32, y: i32, z: i32) -> Self { Vector3Int { x, y, z } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}
impl Ray {
    pub fn new(origin: Vec3, direction: Vec3) -> Self { Ray { origin, direction: direction.normalize_or_zero() } }
    pub fn get_point(&self, d: f32) -> Vec3 { self.origin + self.direction * d }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Plane {
    pub normal: Vec3,
    pub distance: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Resolution {
    pub width: i32,
    pub height: i32,
    pub refresh_rate: i32,
}

/// SceneManagement.Scene (by name / build index).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub name: String,
    pub build_index: i32,
    pub handle: u32,
}

/// UnityEngine.Random.State (xorshift128 words).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandomState {
    pub s: [u32; 4],
}

/// UnityEngine.Shader: just the name (host shaders are picked from it, see engine/assets.rs material()).
#[derive(Clone, Debug, Default)]
pub struct Shader {
    pub name: String,
}

/// UnityEngine.TextAsset.
#[derive(Clone, Debug, Default)]
pub struct TextAsset {
    pub name: String,
    pub bytes: Vec<u8>,
}
impl TextAsset {
    pub fn text(&self) -> String { String::from_utf8_lossy(&self.bytes).into_owned() }
}

// ---------------------------------------------------------------- prefab assets

/// A prefab referenced from a field is a live, inactive copy (Unity keeps prefab assets loaded as objects
/// too): `ld_go` / `ld_comp` return objects of this copy, and `instantiate` of one of them loads a fresh
/// copy from the pack. Nothing of the copy runs (its root is inactive). Cached per pack entry.
pub struct PrefabAsset {
    pub entry: u32,
    pub loaded: assets::Loaded,
}

thread_local! {
    static PREFABS: RefCell<HashMap<u32, Option<Rc<PrefabAsset>>>> = RefCell::new(HashMap::new());
    static ORIGIN: RefCell<HashMap<usize, ObjRef>> = RefCell::new(HashMap::new());
    static CACHE: RefCell<HashMap<(TypeId, u32, u32), Rc<dyn Any>>> = RefCell::new(HashMap::new());
}

pub fn prefab_asset(entry: u32) -> Option<Rc<PrefabAsset>> {
    if let Some(x) = PREFABS.with(|p| p.borrow().get(&entry).cloned()) {
        if x.is_none() { crate::warn!("unity_compat: prefab entry {entry} references itself while loading"); }
        return x;
    }
    PREFABS.with(|p| p.borrow_mut().insert(entry, None));
    let loaded = assets::load_file(entry, 0, |l| {
        for r in &l.roots { r.m().active_self = false; }
    })?;
    ORIGIN.with(|o| {
        let mut o = o.borrow_mut();
        for (i, g) in loaded.cx.gos.iter().enumerate() {
            if let Some(g) = g { o.insert(g.addr(), ObjRef { entry, obj: i as u32 }); }
        }
        for (i, c) in loaded.cx.comps.iter().enumerate() {
            if let Some(c) = c { o.insert(Rc::as_ptr(&c.any) as *const u8 as usize, ObjRef { entry, obj: i as u32 }); }
        }
    });
    let a = Rc::new(PrefabAsset { entry, loaded });
    PREFABS.with(|p| p.borrow_mut().insert(entry, Some(a.clone())));
    Some(a)
}

/// The prefab an object of a prefab asset copy came from, if it is one.
pub fn prefab_of(addr: usize) -> Option<ObjRef> { ORIGIN.with(|o| o.borrow().get(&addr).copied()) }

/// `Object.Instantiate(go)`: a prefab asset -> fresh copy from the pack. PORT: cloning a live scene object
/// (engine scene.rs clone_box path) is not in the engine yet.
pub fn instantiate(go: &Gc<GameObject>) -> Option<Gc<GameObject>> {
    match prefab_of(go.addr()) {
        Some(r) => assets::instantiate(Prefab(r)),
        None => Some(crate::engine::scene::instantiate_live(go, None, None, false).0),
    }
}
pub fn instantiate_at(go: &Gc<GameObject>, pos: Vec3, rot: Quat, parent: Option<&Gc<Transform>>) -> Option<Gc<GameObject>> {
    match prefab_of(go.addr()) {
        Some(r) => assets::instantiate_at(Prefab(r), pos, rot, parent),
        None => Some(crate::engine::scene::instantiate_live(go, parent, Some((pos, rot)), false).0),
    }
}
/// `Instantiate<T>(component)`.
pub fn instantiate_comp<T: Component>(c: &Gc<T>) -> Option<Gc<T>> {
    match prefab_of(Rc::as_ptr(&c.0) as *const u8 as usize) {
        Some(r) => assets::instantiate_component::<T>(Prefab(r)),
        None => crate::engine::scene::instantiate_live_comp(c, None, None),
    }
}

/// Runs `f` with the LoadCtx that owns the referenced object: this file's, or a prefab asset copy's.
fn with_owner<R>(v: &Value, cx: &LoadCtx, f: impl FnOnce(&LoadCtx) -> Option<R>) -> Option<R> {
    let r = v.obj_ref()?;
    if r.entry == cx.file.entry { return f(cx); }
    if assets::entry_kind(r.entry) != assets::KIND_OBJECTS { return None; }
    let a = prefab_asset(r.entry)?;
    f(&a.loaded.cx)
}

// ---------------------------------------------------------------- field loaders

pub fn ld_vec<T>(v: &Value, mut f: impl FnMut(&Value) -> T) -> Vec<T> {
    if !v.seq().is_empty() || v.is_null() || !v.map().is_empty() { return v.seq().iter().map(|e| f(e)).collect(); }
    // Unity writes int / enum arrays as one hex string (little-endian int32s): "ccae0c11".
    let mut s = v.str();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_hexdigit()) { return Vec::new(); }
    // (A digits-only string may have been read as a number: its leading zeros are gone.)
    while s.len() % 8 != 0 { s.insert(0, '0'); }
    (0..s.len() / 8)
        .map(|i| f(&Value::Int((u32::from_str_radix(&s[i * 8..i * 8 + 8], 16).unwrap_or(0).swap_bytes() as i32) as i64)))
        .collect()
}
pub fn ld_char(v: &Value) -> char { char::from_u32(v.i64() as u32).unwrap_or('\0') }

pub fn ld_go(v: &Value, cx: &LoadCtx) -> Option<Gc<GameObject>> { with_owner(v, cx, |c| c.game_object(v)) }
pub fn ld_transform(v: &Value, cx: &LoadCtx) -> Option<Gc<Transform>> { ld_go(v, cx).map(|g| g.transform.clone()) }
pub fn ld_slot(v: &Value, cx: &LoadCtx) -> Option<CompSlot> { with_owner(v, cx, |c| c.slot(v)) }
pub fn ld_comp<T: Component>(v: &Value, cx: &LoadCtx) -> Option<Gc<T>> { with_owner(v, cx, |c| c.component::<T>(v)) }

pub fn ld_mesh(v: &Value, cx: &LoadCtx) -> Option<Gc<crate::engine::render::Mesh>> { cx.mesh(v).map(|m| m.mesh.clone()) }
pub fn ld_material(v: &Value, cx: &LoadCtx) -> Option<Gc<crate::engine::render::Material>> { cx.material(v) }
pub fn ld_texture(v: &Value, cx: &LoadCtx) -> Option<Gc<crate::engine::render::Texture>> { cx.texture(v).map(|t| t.tex.clone()) }

fn cached<T: 'static>(r: ObjRef, make: impl FnOnce() -> Option<Gc<T>>) -> Option<Gc<T>> {
    let key = (TypeId::of::<T>(), r.entry, r.obj);
    if let Some(a) = CACHE.with(|c| c.borrow().get(&key).cloned()) { return Gc::<T>::from_any(&a); }
    let g = make()?;
    CACHE.with(|c| c.borrow_mut().insert(key, g.clone().into_any()));
    Some(g)
}

pub fn ld_sprite(v: &Value, _cx: &LoadCtx) -> Option<Gc<crate::engine::ui::Sprite>> {
    let r = v.obj_ref()?;
    cached(r, || {
        let s = assets::sprite(r)?;
        let tex = s.texture.as_ref().map(|t| t.tex.clone());
        Some(Gc::new(crate::engine::ui::Sprite {
            name: s.name.clone(),
            texture: tex,
            rect: crate::engine::ui::Rect { x: s.rect.x, y: s.rect.y, width: s.rect.z, height: s.rect.w },
            border: s.border,
            pixels_per_unit: s.pixels_per_unit,
            pivot: s.pivot,
        }))
    })
}

pub fn ld_audio_clip(v: &Value, _cx: &LoadCtx) -> Option<Gc<crate::engine::audio::AudioClip>> {
    let r = v.obj_ref()?;
    cached(ObjRef { entry: r.entry, obj: 0 }, || {
        let c = assets::audio_clip(r.entry)?;
        let data = c.data();
        let res = match c.format.as_str() {
            "ogg" => crate::engine::audio::AudioClip::from_ogg(&c.name, data.to_vec()),
            "wav" => crate::engine::audio::AudioClip::from_wav(&c.name, &data),
            f => Err(format!("unsupported clip format {f}")),
        };
        match res {
            Ok(g) => Some(g),
            Err(e) => { crate::warn!("unity_compat: clip {}: {e}", c.name); None }
        }
    })
}

/// TMP_FontAsset: by asset name from the engine's font table (engine/ui/font.rs).
pub fn ld_font(v: &Value, _cx: &LoadCtx) -> Option<Gc<crate::engine::ui::font::FontAsset>> {
    let r = v.obj_ref()?;
    let (f, i) = assets::object(r)?;
    let name = f.objs[i as usize].value.get("m_Name").str();
    crate::engine::ui::font::get(&name)
}

pub fn ld_physic_material(v: &Value, _cx: &LoadCtx) -> Option<Gc<crate::engine::physics::PhysicMaterial>> {
    let r = v.obj_ref()?;
    cached(r, || {
        let (f, i) = assets::object(r)?;
        let m = &f.objs[i as usize].value;
        use crate::engine::physics::{PhysicMaterial, PhysicMaterialCombine};
        Some(Gc::new(PhysicMaterial {
            name: m.get("m_Name").str(),
            dynamic_friction: m.get("dynamicFriction").f32(),
            static_friction: m.get("staticFriction").f32(),
            bounciness: m.get("bounciness").f32(),
            friction_combine: PhysicMaterialCombine::from_i32(m.get("frictionCombine").i32()),
            bounce_combine: PhysicMaterialCombine::from_i32(m.get("bounceCombine").i32()),
        }))
    })
}

pub fn ld_shader(v: &Value, _cx: &LoadCtx) -> Option<Gc<Shader>> {
    let r = v.obj_ref()?;
    cached(r, || Some(Gc::new(Shader { name: assets::shader_name(r.entry)? })))
}

pub fn ld_text_asset(v: &Value, _cx: &LoadCtx) -> Option<Gc<TextAsset>> {
    let r = v.obj_ref()?;
    cached(r, || {
        let bytes = assets::raw_bytes(r.entry)?;
        let name = assets::pack().and_then(|p| p.entries.get(r.entry as usize).map(|e| e.name.clone())).unwrap_or_default();
        Some(Gc::new(TextAsset { name, bytes }))
    })
}

/// A ScriptableObject asset (shared: one instance per asset, like Unity).
pub fn ld_scriptable<T: 'static>(v: &Value, _cx: &LoadCtx, build: fn(&Value, &LoadCtx) -> T) -> Option<Gc<T>> {
    let r = v.obj_ref()?;
    cached(r, || {
        let (file, i) = assets::object(r)?;
        let n = file.objs.len();
        let cx2 = LoadCtx { file: file.clone(), gos: vec![None; n], comps: vec![None; n], owner: vec![None; n] };
        Some(Gc::new(build(&file.objs[i as usize].value, &cx2)))
    })
}

pub fn ld_color32(v: &Value) -> Color32 {
    if v.has("rgba") {
        let b = v.get("rgba").i64() as u32;
        return Color32::new(b as u8, (b >> 8) as u8, (b >> 16) as u8, (b >> 24) as u8);
    }
    let c = v.color();
    Color32::new((c.x * 255.0) as u8, (c.y * 255.0) as u8, (c.z * 255.0) as u8, (c.w * 255.0) as u8)
}
pub fn ld_v2i(v: &Value) -> crate::unity::Vector2Int { crate::unity::Vector2Int::new(v.get("x").i32(), v.get("y").i32()) }
pub fn ld_v3i(v: &Value) -> Vector3Int { Vector3Int::new(v.get("x").i32(), v.get("y").i32(), v.get("z").i32()) }
pub fn ld_rect_int(v: &Value) -> crate::unity::RectInt {
    crate::unity::RectInt::new(v.get("x").i32(), v.get("y").i32(), v.get("width").i32(), v.get("height").i32())
}
pub fn ld_rect(v: &Value) -> crate::engine::ui::Rect {
    crate::engine::ui::Rect { x: v.get("x").f32(), y: v.get("y").f32(), width: v.get("width").f32(), height: v.get("height").f32() }
}
pub fn ld_bounds(v: &Value) -> crate::engine::physics::Bounds {
    let c = v.get("m_Center").vec3();
    let e = v.get("m_Extent").vec3();
    crate::engine::physics::Bounds { min: c - e, max: c + e }
}
pub fn ld_layer_mask(v: &Value) -> i32 { v.bits() as i32 }
pub fn ld_f2(v: &Value) -> [f32; 2] { [v.get("x").f32(), v.get("y").f32()] }
pub fn ld_f3(v: &Value) -> [f32; 3] { [v.get("x").f32(), v.get("y").f32(), v.get("z").f32()] }
pub fn ld_f4(v: &Value) -> [f32; 4] { [v.get("x").f32(), v.get("y").f32(), v.get("z").f32(), v.get("w").f32()] }
pub fn ld_i2(v: &Value) -> [i32; 2] { [v.get("x").i32(), v.get("y").i32()] }
pub fn ld_i3(v: &Value) -> [i32; 3] { [v.get("x").i32(), v.get("y").i32(), v.get("z").i32()] }
pub fn ld_i4(v: &Value) -> [i32; 4] { [v.get("x").i32(), v.get("y").i32(), v.get("z").i32(), v.get("w").i32()] }
pub fn ld_keyframe(v: &Value) -> crate::engine::curves::Keyframe {
    crate::engine::curves::Keyframe {
        time: v.get("time").f32(),
        value: v.get("value").f32(),
        in_tangent: v.get("inSlope").f32(),
        out_tangent: v.get("outSlope").f32(),
        weighted_mode: v.get("weightedMode").i32() as u8,
        in_weight: if v.has("inWeight") { v.get("inWeight").f32() } else { 1.0 / 3.0 },
        out_weight: if v.has("outWeight") { v.get("outWeight").f32() } else { 1.0 / 3.0 },
    }
}
/// AnimationCurve (same reading as engine/curves.rs from_yaml, over the pack's field tree).
pub fn ld_curve(v: &Value) -> crate::engine::curves::AnimationCurve {
    crate::engine::curves::AnimationCurve::new(v.get("m_Curve").seq().iter().map(ld_keyframe).collect())
}
pub fn ld_gradient(v: &Value) -> crate::engine::curves::Gradient {
    use crate::engine::curves::{Gradient, GradientMode};
    let nc = v.get("m_NumColorKeys").i32().clamp(0, 8) as usize;
    let na = v.get("m_NumAlphaKeys").i32().clamp(0, 8) as usize;
    let mut ck = Vec::with_capacity(nc);
    let mut ak = Vec::with_capacity(na);
    for i in 0..nc {
        let c = v.get(&format!("key{i}")).color();
        ck.push((v.get(&format!("ctime{i}")).f32() / 65535.0, [c.x, c.y, c.z]));
    }
    for i in 0..na {
        let c = v.get(&format!("key{i}")).color();
        ak.push((v.get(&format!("atime{i}")).f32() / 65535.0, c.w));
    }
    ck.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
    ak.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
    let mut g = Gradient::new(ck, ak);
    if v.get("m_Mode").i32() == 1 { g.mode = GradientMode::Fixed; }
    g
}
pub fn ld_rect_offset(v: &Value) -> crate::engine::ui::layout::RectOffset {
    crate::engine::ui::layout::RectOffset::new(v.get("m_Left").f32(), v.get("m_Right").f32(), v.get("m_Top").f32(), v.get("m_Bottom").f32())
}
pub fn ld_joint_drive(v: &Value) -> crate::engine::physics::JointDrive {
    crate::engine::physics::JointDrive {
        position_spring: v.get("positionSpring").f32(),
        position_damper: v.get("positionDamper").f32(),
        maximum_force: v.get("maximumForce").f32(),
    }
}
/// UnityEvent: runtime listeners only. PORT: persistent (inspector) calls in `m_PersistentCalls` are not
/// wired; the scripts that rely on them add listeners in code or need an engine hook.
pub fn ld_unity_event(_v: &Value) -> crate::engine::ui::UnityEvent<()> { Default::default() }

// ---------------------------------------------------------------- Instantiate helpers

/// Deep copy of a [Serializable] class field (Unity copies those by value on Instantiate).
pub fn deep_gc<T: Clone>(g: &Option<Gc<T>>) -> Option<Gc<T>> { g.as_ref().map(|g| Gc::new((**g).clone())) }

pub fn remap_go(x: &mut Option<Gc<GameObject>>, map: &Remap) { if let Some(g) = x { *g = map.go(g); } }
pub fn remap_transform(x: &mut Option<Gc<Transform>>, map: &Remap) { if let Some(t) = x { *t = map.transform(t); } }
pub fn remap_comp<T: Component>(x: &mut Option<Gc<T>>, map: &Remap) { if let Some(c) = x { *c = map.comp(c); } }
pub fn remap_slot(x: &mut Option<CompSlot>, map: &Remap) {
    if let Some(s) = x {
        if let Some((_, n)) = map.comps.iter().find(|(a, _)| *a == s.c.addr()) { *s = n.clone(); }
    }
}
pub fn remap_dyn<D: ?Sized>(x: &mut Option<Gc<D>>, map: &Remap, conv: fn(&CompSlot) -> Option<Gc<D>>) {
    if let Some(g) = x {
        if let Some((_, n)) = map.comps.iter().find(|(a, _)| *a == g.addr()) {
            if let Some(c) = conv(n) { *g = c; }
        }
    }
}

// ================================================================ generated stubs
// External C# types the game names but neither the engine nor the head above provides. Enums carry
// their real values (from the game's Managed/*.dll); everything else is an opaque placeholder.

/// C# `HighlightingSystem.Highlighter` (Class, 2 uses in signatures).
#[derive(Clone, Default)]
pub struct Highlighter {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for Highlighter {
    crate::component_base!(Highlighter, 0);
}

/// C# `HxVolumetricCamera` (Class, 1 uses in signatures).
#[derive(Clone, Default)]
pub struct HxVolumetricCamera {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for HxVolumetricCamera {
    crate::component_base!(HxVolumetricCamera, 0);
}

/// C# `HxVolumetricParticleSystem` (Class, 1 uses in signatures).
#[derive(Clone, Default)]
pub struct HxVolumetricParticleSystem {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for HxVolumetricParticleSystem {
    crate::component_base!(HxVolumetricParticleSystem, 0);
}

/// C# `System.Delegate` (Class, 2 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Delegate {
    pub _opaque: (),
}

/// C# `System.Nullable<T>` (Struct, 4 uses in signatures).
pub struct Nullable<T>(pub core::marker::PhantomData<(T,)>);
impl<T> Default for Nullable<T> { fn default() -> Self { Self(core::marker::PhantomData) } }
impl<T> Clone for Nullable<T> { fn clone(&self) -> Self { Self(core::marker::PhantomData) } }

/// C# `UnityEngine.CanvasRenderer` (Class, 2 uses in signatures).
#[derive(Clone, Default)]
pub struct CanvasRenderer {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for CanvasRenderer {
    crate::component_base!(CanvasRenderer, 0);
}

/// C# `UnityEngine.CharacterController` (Class, 1 uses in signatures).
#[derive(Clone, Default)]
pub struct CharacterController {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for CharacterController {
    crate::component_base!(CharacterController, 0);
}

/// C# `UnityEngine.CharacterInfo` (Struct, 2 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CharacterInfo {
    pub _opaque: (),
}

/// C# `UnityEngine.CollisionFlags` (Enum, 1 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CollisionFlags {
    #[default]
    None = 0,
    Sides = 1,
    Above = 2,
    Below = 4,
}
impl CollisionFlags {
    pub const CollidedSides: Self = Self::Sides;
    pub const CollidedAbove: Self = Self::Above;
    pub const CollidedBelow: Self = Self::Below;
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::None,
            1 => Self::Sides,
            2 => Self::Above,
            4 => Self::Below,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.ControllerColliderHit` (Class, 1 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControllerColliderHit {
    pub _opaque: (),
}

/// C# `UnityEngine.FilterMode` (Enum, 13 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FilterMode {
    #[default]
    Point = 0,
    Bilinear = 1,
    Trilinear = 2,
}
impl FilterMode {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::Point,
            1 => Self::Bilinear,
            2 => Self::Trilinear,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.Font` (Class, 5 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Font {
    pub _opaque: (),
}

/// C# `UnityEngine.FontStyle` (Enum, 8 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontStyle {
    #[default]
    Normal = 0,
    Bold = 1,
    Italic = 2,
    BoldAndItalic = 3,
}
impl FontStyle {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::Normal,
            1 => Self::Bold,
            2 => Self::Italic,
            3 => Self::BoldAndItalic,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.GUIText` (Class, 2 uses in signatures).
#[derive(Clone, Default)]
pub struct GUIText {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for GUIText {
    crate::component_base!(GUIText, 0);
}

/// C# `UnityEngine.KeyCode` (Enum, 6 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyCode {
    #[default]
    None = 0,
    Backspace = 8,
    Delete = 127,
    Tab = 9,
    Clear = 12,
    Return = 13,
    Pause = 19,
    Escape = 27,
    Space = 32,
    Keypad0 = 256,
    Keypad1 = 257,
    Keypad2 = 258,
    Keypad3 = 259,
    Keypad4 = 260,
    Keypad5 = 261,
    Keypad6 = 262,
    Keypad7 = 263,
    Keypad8 = 264,
    Keypad9 = 265,
    KeypadPeriod = 266,
    KeypadDivide = 267,
    KeypadMultiply = 268,
    KeypadMinus = 269,
    KeypadPlus = 270,
    KeypadEnter = 271,
    KeypadEquals = 272,
    UpArrow = 273,
    DownArrow = 274,
    RightArrow = 275,
    LeftArrow = 276,
    Insert = 277,
    Home = 278,
    End = 279,
    PageUp = 280,
    PageDown = 281,
    F1 = 282,
    F2 = 283,
    F3 = 284,
    F4 = 285,
    F5 = 286,
    F6 = 287,
    F7 = 288,
    F8 = 289,
    F9 = 290,
    F10 = 291,
    F11 = 292,
    F12 = 293,
    F13 = 294,
    F14 = 295,
    F15 = 296,
    Alpha0 = 48,
    Alpha1 = 49,
    Alpha2 = 50,
    Alpha3 = 51,
    Alpha4 = 52,
    Alpha5 = 53,
    Alpha6 = 54,
    Alpha7 = 55,
    Alpha8 = 56,
    Alpha9 = 57,
    Exclaim = 33,
    DoubleQuote = 34,
    Hash = 35,
    Dollar = 36,
    Ampersand = 38,
    Quote = 39,
    LeftParen = 40,
    RightParen = 41,
    Asterisk = 42,
    Plus = 43,
    Comma = 44,
    Minus = 45,
    Period = 46,
    Slash = 47,
    Colon = 58,
    Semicolon = 59,
    Less = 60,
    Equals = 61,
    Greater = 62,
    Question = 63,
    At = 64,
    LeftBracket = 91,
    Backslash = 92,
    RightBracket = 93,
    Caret = 94,
    Underscore = 95,
    BackQuote = 96,
    A = 97,
    B = 98,
    C = 99,
    D = 100,
    E = 101,
    F = 102,
    G = 103,
    H = 104,
    I = 105,
    J = 106,
    K = 107,
    L = 108,
    M = 109,
    N = 110,
    O = 111,
    P = 112,
    Q = 113,
    R = 114,
    S = 115,
    T = 116,
    U = 117,
    V = 118,
    W = 119,
    X = 120,
    Y = 121,
    Z = 122,
    Numlock = 300,
    CapsLock = 301,
    ScrollLock = 302,
    RightShift = 303,
    LeftShift = 304,
    RightControl = 305,
    LeftControl = 306,
    RightAlt = 307,
    LeftAlt = 308,
    LeftCommand = 310,
    LeftWindows = 311,
    RightCommand = 309,
    RightWindows = 312,
    AltGr = 313,
    Help = 315,
    Print = 316,
    SysReq = 317,
    Break = 318,
    Menu = 319,
    Mouse0 = 323,
    Mouse1 = 324,
    Mouse2 = 325,
    Mouse3 = 326,
    Mouse4 = 327,
    Mouse5 = 328,
    Mouse6 = 329,
    JoystickButton0 = 330,
    JoystickButton1 = 331,
    JoystickButton2 = 332,
    JoystickButton3 = 333,
    JoystickButton4 = 334,
    JoystickButton5 = 335,
    JoystickButton6 = 336,
    JoystickButton7 = 337,
    JoystickButton8 = 338,
    JoystickButton9 = 339,
    JoystickButton10 = 340,
    JoystickButton11 = 341,
    JoystickButton12 = 342,
    JoystickButton13 = 343,
    JoystickButton14 = 344,
    JoystickButton15 = 345,
    JoystickButton16 = 346,
    JoystickButton17 = 347,
    JoystickButton18 = 348,
    JoystickButton19 = 349,
    Joystick1Button0 = 350,
    Joystick1Button1 = 351,
    Joystick1Button2 = 352,
    Joystick1Button3 = 353,
    Joystick1Button4 = 354,
    Joystick1Button5 = 355,
    Joystick1Button6 = 356,
    Joystick1Button7 = 357,
    Joystick1Button8 = 358,
    Joystick1Button9 = 359,
    Joystick1Button10 = 360,
    Joystick1Button11 = 361,
    Joystick1Button12 = 362,
    Joystick1Button13 = 363,
    Joystick1Button14 = 364,
    Joystick1Button15 = 365,
    Joystick1Button16 = 366,
    Joystick1Button17 = 367,
    Joystick1Button18 = 368,
    Joystick1Button19 = 369,
    Joystick2Button0 = 370,
    Joystick2Button1 = 371,
    Joystick2Button2 = 372,
    Joystick2Button3 = 373,
    Joystick2Button4 = 374,
    Joystick2Button5 = 375,
    Joystick2Button6 = 376,
    Joystick2Button7 = 377,
    Joystick2Button8 = 378,
    Joystick2Button9 = 379,
    Joystick2Button10 = 380,
    Joystick2Button11 = 381,
    Joystick2Button12 = 382,
    Joystick2Button13 = 383,
    Joystick2Button14 = 384,
    Joystick2Button15 = 385,
    Joystick2Button16 = 386,
    Joystick2Button17 = 387,
    Joystick2Button18 = 388,
    Joystick2Button19 = 389,
    Joystick3Button0 = 390,
    Joystick3Button1 = 391,
    Joystick3Button2 = 392,
    Joystick3Button3 = 393,
    Joystick3Button4 = 394,
    Joystick3Button5 = 395,
    Joystick3Button6 = 396,
    Joystick3Button7 = 397,
    Joystick3Button8 = 398,
    Joystick3Button9 = 399,
    Joystick3Button10 = 400,
    Joystick3Button11 = 401,
    Joystick3Button12 = 402,
    Joystick3Button13 = 403,
    Joystick3Button14 = 404,
    Joystick3Button15 = 405,
    Joystick3Button16 = 406,
    Joystick3Button17 = 407,
    Joystick3Button18 = 408,
    Joystick3Button19 = 409,
    Joystick4Button0 = 410,
    Joystick4Button1 = 411,
    Joystick4Button2 = 412,
    Joystick4Button3 = 413,
    Joystick4Button4 = 414,
    Joystick4Button5 = 415,
    Joystick4Button6 = 416,
    Joystick4Button7 = 417,
    Joystick4Button8 = 418,
    Joystick4Button9 = 419,
    Joystick4Button10 = 420,
    Joystick4Button11 = 421,
    Joystick4Button12 = 422,
    Joystick4Button13 = 423,
    Joystick4Button14 = 424,
    Joystick4Button15 = 425,
    Joystick4Button16 = 426,
    Joystick4Button17 = 427,
    Joystick4Button18 = 428,
    Joystick4Button19 = 429,
    Joystick5Button0 = 430,
    Joystick5Button1 = 431,
    Joystick5Button2 = 432,
    Joystick5Button3 = 433,
    Joystick5Button4 = 434,
    Joystick5Button5 = 435,
    Joystick5Button6 = 436,
    Joystick5Button7 = 437,
    Joystick5Button8 = 438,
    Joystick5Button9 = 439,
    Joystick5Button10 = 440,
    Joystick5Button11 = 441,
    Joystick5Button12 = 442,
    Joystick5Button13 = 443,
    Joystick5Button14 = 444,
    Joystick5Button15 = 445,
    Joystick5Button16 = 446,
    Joystick5Button17 = 447,
    Joystick5Button18 = 448,
    Joystick5Button19 = 449,
    Joystick6Button0 = 450,
    Joystick6Button1 = 451,
    Joystick6Button2 = 452,
    Joystick6Button3 = 453,
    Joystick6Button4 = 454,
    Joystick6Button5 = 455,
    Joystick6Button6 = 456,
    Joystick6Button7 = 457,
    Joystick6Button8 = 458,
    Joystick6Button9 = 459,
    Joystick6Button10 = 460,
    Joystick6Button11 = 461,
    Joystick6Button12 = 462,
    Joystick6Button13 = 463,
    Joystick6Button14 = 464,
    Joystick6Button15 = 465,
    Joystick6Button16 = 466,
    Joystick6Button17 = 467,
    Joystick6Button18 = 468,
    Joystick6Button19 = 469,
    Joystick7Button0 = 470,
    Joystick7Button1 = 471,
    Joystick7Button2 = 472,
    Joystick7Button3 = 473,
    Joystick7Button4 = 474,
    Joystick7Button5 = 475,
    Joystick7Button6 = 476,
    Joystick7Button7 = 477,
    Joystick7Button8 = 478,
    Joystick7Button9 = 479,
    Joystick7Button10 = 480,
    Joystick7Button11 = 481,
    Joystick7Button12 = 482,
    Joystick7Button13 = 483,
    Joystick7Button14 = 484,
    Joystick7Button15 = 485,
    Joystick7Button16 = 486,
    Joystick7Button17 = 487,
    Joystick7Button18 = 488,
    Joystick7Button19 = 489,
    Joystick8Button0 = 490,
    Joystick8Button1 = 491,
    Joystick8Button2 = 492,
    Joystick8Button3 = 493,
    Joystick8Button4 = 494,
    Joystick8Button5 = 495,
    Joystick8Button6 = 496,
    Joystick8Button7 = 497,
    Joystick8Button8 = 498,
    Joystick8Button9 = 499,
    Joystick8Button10 = 500,
    Joystick8Button11 = 501,
    Joystick8Button12 = 502,
    Joystick8Button13 = 503,
    Joystick8Button14 = 504,
    Joystick8Button15 = 505,
    Joystick8Button16 = 506,
    Joystick8Button17 = 507,
    Joystick8Button18 = 508,
    Joystick8Button19 = 509,
}
impl KeyCode {
    pub const LeftApple: Self = Self::LeftCommand;
    pub const RightApple: Self = Self::RightCommand;
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::None,
            8 => Self::Backspace,
            127 => Self::Delete,
            9 => Self::Tab,
            12 => Self::Clear,
            13 => Self::Return,
            19 => Self::Pause,
            27 => Self::Escape,
            32 => Self::Space,
            256 => Self::Keypad0,
            257 => Self::Keypad1,
            258 => Self::Keypad2,
            259 => Self::Keypad3,
            260 => Self::Keypad4,
            261 => Self::Keypad5,
            262 => Self::Keypad6,
            263 => Self::Keypad7,
            264 => Self::Keypad8,
            265 => Self::Keypad9,
            266 => Self::KeypadPeriod,
            267 => Self::KeypadDivide,
            268 => Self::KeypadMultiply,
            269 => Self::KeypadMinus,
            270 => Self::KeypadPlus,
            271 => Self::KeypadEnter,
            272 => Self::KeypadEquals,
            273 => Self::UpArrow,
            274 => Self::DownArrow,
            275 => Self::RightArrow,
            276 => Self::LeftArrow,
            277 => Self::Insert,
            278 => Self::Home,
            279 => Self::End,
            280 => Self::PageUp,
            281 => Self::PageDown,
            282 => Self::F1,
            283 => Self::F2,
            284 => Self::F3,
            285 => Self::F4,
            286 => Self::F5,
            287 => Self::F6,
            288 => Self::F7,
            289 => Self::F8,
            290 => Self::F9,
            291 => Self::F10,
            292 => Self::F11,
            293 => Self::F12,
            294 => Self::F13,
            295 => Self::F14,
            296 => Self::F15,
            48 => Self::Alpha0,
            49 => Self::Alpha1,
            50 => Self::Alpha2,
            51 => Self::Alpha3,
            52 => Self::Alpha4,
            53 => Self::Alpha5,
            54 => Self::Alpha6,
            55 => Self::Alpha7,
            56 => Self::Alpha8,
            57 => Self::Alpha9,
            33 => Self::Exclaim,
            34 => Self::DoubleQuote,
            35 => Self::Hash,
            36 => Self::Dollar,
            38 => Self::Ampersand,
            39 => Self::Quote,
            40 => Self::LeftParen,
            41 => Self::RightParen,
            42 => Self::Asterisk,
            43 => Self::Plus,
            44 => Self::Comma,
            45 => Self::Minus,
            46 => Self::Period,
            47 => Self::Slash,
            58 => Self::Colon,
            59 => Self::Semicolon,
            60 => Self::Less,
            61 => Self::Equals,
            62 => Self::Greater,
            63 => Self::Question,
            64 => Self::At,
            91 => Self::LeftBracket,
            92 => Self::Backslash,
            93 => Self::RightBracket,
            94 => Self::Caret,
            95 => Self::Underscore,
            96 => Self::BackQuote,
            97 => Self::A,
            98 => Self::B,
            99 => Self::C,
            100 => Self::D,
            101 => Self::E,
            102 => Self::F,
            103 => Self::G,
            104 => Self::H,
            105 => Self::I,
            106 => Self::J,
            107 => Self::K,
            108 => Self::L,
            109 => Self::M,
            110 => Self::N,
            111 => Self::O,
            112 => Self::P,
            113 => Self::Q,
            114 => Self::R,
            115 => Self::S,
            116 => Self::T,
            117 => Self::U,
            118 => Self::V,
            119 => Self::W,
            120 => Self::X,
            121 => Self::Y,
            122 => Self::Z,
            300 => Self::Numlock,
            301 => Self::CapsLock,
            302 => Self::ScrollLock,
            303 => Self::RightShift,
            304 => Self::LeftShift,
            305 => Self::RightControl,
            306 => Self::LeftControl,
            307 => Self::RightAlt,
            308 => Self::LeftAlt,
            310 => Self::LeftCommand,
            311 => Self::LeftWindows,
            309 => Self::RightCommand,
            312 => Self::RightWindows,
            313 => Self::AltGr,
            315 => Self::Help,
            316 => Self::Print,
            317 => Self::SysReq,
            318 => Self::Break,
            319 => Self::Menu,
            323 => Self::Mouse0,
            324 => Self::Mouse1,
            325 => Self::Mouse2,
            326 => Self::Mouse3,
            327 => Self::Mouse4,
            328 => Self::Mouse5,
            329 => Self::Mouse6,
            330 => Self::JoystickButton0,
            331 => Self::JoystickButton1,
            332 => Self::JoystickButton2,
            333 => Self::JoystickButton3,
            334 => Self::JoystickButton4,
            335 => Self::JoystickButton5,
            336 => Self::JoystickButton6,
            337 => Self::JoystickButton7,
            338 => Self::JoystickButton8,
            339 => Self::JoystickButton9,
            340 => Self::JoystickButton10,
            341 => Self::JoystickButton11,
            342 => Self::JoystickButton12,
            343 => Self::JoystickButton13,
            344 => Self::JoystickButton14,
            345 => Self::JoystickButton15,
            346 => Self::JoystickButton16,
            347 => Self::JoystickButton17,
            348 => Self::JoystickButton18,
            349 => Self::JoystickButton19,
            350 => Self::Joystick1Button0,
            351 => Self::Joystick1Button1,
            352 => Self::Joystick1Button2,
            353 => Self::Joystick1Button3,
            354 => Self::Joystick1Button4,
            355 => Self::Joystick1Button5,
            356 => Self::Joystick1Button6,
            357 => Self::Joystick1Button7,
            358 => Self::Joystick1Button8,
            359 => Self::Joystick1Button9,
            360 => Self::Joystick1Button10,
            361 => Self::Joystick1Button11,
            362 => Self::Joystick1Button12,
            363 => Self::Joystick1Button13,
            364 => Self::Joystick1Button14,
            365 => Self::Joystick1Button15,
            366 => Self::Joystick1Button16,
            367 => Self::Joystick1Button17,
            368 => Self::Joystick1Button18,
            369 => Self::Joystick1Button19,
            370 => Self::Joystick2Button0,
            371 => Self::Joystick2Button1,
            372 => Self::Joystick2Button2,
            373 => Self::Joystick2Button3,
            374 => Self::Joystick2Button4,
            375 => Self::Joystick2Button5,
            376 => Self::Joystick2Button6,
            377 => Self::Joystick2Button7,
            378 => Self::Joystick2Button8,
            379 => Self::Joystick2Button9,
            380 => Self::Joystick2Button10,
            381 => Self::Joystick2Button11,
            382 => Self::Joystick2Button12,
            383 => Self::Joystick2Button13,
            384 => Self::Joystick2Button14,
            385 => Self::Joystick2Button15,
            386 => Self::Joystick2Button16,
            387 => Self::Joystick2Button17,
            388 => Self::Joystick2Button18,
            389 => Self::Joystick2Button19,
            390 => Self::Joystick3Button0,
            391 => Self::Joystick3Button1,
            392 => Self::Joystick3Button2,
            393 => Self::Joystick3Button3,
            394 => Self::Joystick3Button4,
            395 => Self::Joystick3Button5,
            396 => Self::Joystick3Button6,
            397 => Self::Joystick3Button7,
            398 => Self::Joystick3Button8,
            399 => Self::Joystick3Button9,
            400 => Self::Joystick3Button10,
            401 => Self::Joystick3Button11,
            402 => Self::Joystick3Button12,
            403 => Self::Joystick3Button13,
            404 => Self::Joystick3Button14,
            405 => Self::Joystick3Button15,
            406 => Self::Joystick3Button16,
            407 => Self::Joystick3Button17,
            408 => Self::Joystick3Button18,
            409 => Self::Joystick3Button19,
            410 => Self::Joystick4Button0,
            411 => Self::Joystick4Button1,
            412 => Self::Joystick4Button2,
            413 => Self::Joystick4Button3,
            414 => Self::Joystick4Button4,
            415 => Self::Joystick4Button5,
            416 => Self::Joystick4Button6,
            417 => Self::Joystick4Button7,
            418 => Self::Joystick4Button8,
            419 => Self::Joystick4Button9,
            420 => Self::Joystick4Button10,
            421 => Self::Joystick4Button11,
            422 => Self::Joystick4Button12,
            423 => Self::Joystick4Button13,
            424 => Self::Joystick4Button14,
            425 => Self::Joystick4Button15,
            426 => Self::Joystick4Button16,
            427 => Self::Joystick4Button17,
            428 => Self::Joystick4Button18,
            429 => Self::Joystick4Button19,
            430 => Self::Joystick5Button0,
            431 => Self::Joystick5Button1,
            432 => Self::Joystick5Button2,
            433 => Self::Joystick5Button3,
            434 => Self::Joystick5Button4,
            435 => Self::Joystick5Button5,
            436 => Self::Joystick5Button6,
            437 => Self::Joystick5Button7,
            438 => Self::Joystick5Button8,
            439 => Self::Joystick5Button9,
            440 => Self::Joystick5Button10,
            441 => Self::Joystick5Button11,
            442 => Self::Joystick5Button12,
            443 => Self::Joystick5Button13,
            444 => Self::Joystick5Button14,
            445 => Self::Joystick5Button15,
            446 => Self::Joystick5Button16,
            447 => Self::Joystick5Button17,
            448 => Self::Joystick5Button18,
            449 => Self::Joystick5Button19,
            450 => Self::Joystick6Button0,
            451 => Self::Joystick6Button1,
            452 => Self::Joystick6Button2,
            453 => Self::Joystick6Button3,
            454 => Self::Joystick6Button4,
            455 => Self::Joystick6Button5,
            456 => Self::Joystick6Button6,
            457 => Self::Joystick6Button7,
            458 => Self::Joystick6Button8,
            459 => Self::Joystick6Button9,
            460 => Self::Joystick6Button10,
            461 => Self::Joystick6Button11,
            462 => Self::Joystick6Button12,
            463 => Self::Joystick6Button13,
            464 => Self::Joystick6Button14,
            465 => Self::Joystick6Button15,
            466 => Self::Joystick6Button16,
            467 => Self::Joystick6Button17,
            468 => Self::Joystick6Button18,
            469 => Self::Joystick6Button19,
            470 => Self::Joystick7Button0,
            471 => Self::Joystick7Button1,
            472 => Self::Joystick7Button2,
            473 => Self::Joystick7Button3,
            474 => Self::Joystick7Button4,
            475 => Self::Joystick7Button5,
            476 => Self::Joystick7Button6,
            477 => Self::Joystick7Button7,
            478 => Self::Joystick7Button8,
            479 => Self::Joystick7Button9,
            480 => Self::Joystick7Button10,
            481 => Self::Joystick7Button11,
            482 => Self::Joystick7Button12,
            483 => Self::Joystick7Button13,
            484 => Self::Joystick7Button14,
            485 => Self::Joystick7Button15,
            486 => Self::Joystick7Button16,
            487 => Self::Joystick7Button17,
            488 => Self::Joystick7Button18,
            489 => Self::Joystick7Button19,
            490 => Self::Joystick8Button0,
            491 => Self::Joystick8Button1,
            492 => Self::Joystick8Button2,
            493 => Self::Joystick8Button3,
            494 => Self::Joystick8Button4,
            495 => Self::Joystick8Button5,
            496 => Self::Joystick8Button6,
            497 => Self::Joystick8Button7,
            498 => Self::Joystick8Button8,
            499 => Self::Joystick8Button9,
            500 => Self::Joystick8Button10,
            501 => Self::Joystick8Button11,
            502 => Self::Joystick8Button12,
            503 => Self::Joystick8Button13,
            504 => Self::Joystick8Button14,
            505 => Self::Joystick8Button15,
            506 => Self::Joystick8Button16,
            507 => Self::Joystick8Button17,
            508 => Self::Joystick8Button18,
            509 => Self::Joystick8Button19,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.LogType` (Enum, 1 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogType {
    #[default]
    Error = 0,
    Assert = 1,
    Warning = 2,
    Log = 3,
    Exception = 4,
}
impl LogType {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::Error,
            1 => Self::Assert,
            2 => Self::Warning,
            3 => Self::Log,
            4 => Self::Exception,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.MaterialPropertyBlock` (Class, 1 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MaterialPropertyBlock {
    pub _opaque: (),
}

/// C# `UnityEngine.MovieTexture` (Class, 1 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MovieTexture {
    pub _opaque: (),
}

/// C# `UnityEngine.Object` (Class, 1 uses in signatures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UnityEngine_Object {
    pub _opaque: (),
}

/// C# `UnityEngine.PostProcessing.PostProcessingProfile`.
pub use crate::engine::postfx::PostProcessingProfile;

/// C# `UnityEngine.ReflectionProbe` (Class, 1 uses in signatures).
#[derive(Clone, Default)]
pub struct ReflectionProbe {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for ReflectionProbe {
    crate::component_base!(ReflectionProbe, 0);
}

/// C# `UnityEngine.Rendering.ShadowCastingMode` (Enum, 2 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShadowCastingMode {
    #[default]
    Off = 0,
    On = 1,
    TwoSided = 2,
    ShadowsOnly = 3,
}
impl ShadowCastingMode {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::Off,
            1 => Self::On,
            2 => Self::TwoSided,
            3 => Self::ShadowsOnly,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.SceneManagement.LoadSceneMode` (Enum, 1 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LoadSceneMode {
    #[default]
    Single = 0,
    Additive = 1,
}
impl LoadSceneMode {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::Single,
            1 => Self::Additive,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.Space` (Enum, 3 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Space {
    #[default]
    World = 0,
    Self_ = 1,
}
impl Space {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::World,
            1 => Self::Self_,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.TextAnchor` (Enum, 2 uses in signatures).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAnchor {
    #[default]
    UpperLeft = 0,
    UpperCenter = 1,
    UpperRight = 2,
    MiddleLeft = 3,
    MiddleCenter = 4,
    MiddleRight = 5,
    LowerLeft = 6,
    LowerCenter = 7,
    LowerRight = 8,
}
impl TextAnchor {
    pub fn from_i32(v: i32) -> Self {
        match v as i64 {
            0 => Self::UpperLeft,
            1 => Self::UpperCenter,
            2 => Self::UpperRight,
            3 => Self::MiddleLeft,
            4 => Self::MiddleCenter,
            5 => Self::MiddleRight,
            6 => Self::LowerLeft,
            7 => Self::LowerCenter,
            8 => Self::LowerRight,
            _ => Self::default(),
        }
    }
}

/// C# `UnityEngine.TextMesh` (Class, 2 uses in signatures).
#[derive(Clone, Default)]
pub struct TextMesh {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for TextMesh {
    crate::component_base!(TextMesh, 0);
}

/// C# `UnityEngine.UI.InputField` (Class, 1 uses in signatures).
#[derive(Clone, Default)]
pub struct InputField {
    pub base: crate::engine::scene::Base,
}
impl crate::engine::scene::Component for InputField {
    crate::component_base!(InputField, 0);
}

pub use crate::engine::ui::Text;

