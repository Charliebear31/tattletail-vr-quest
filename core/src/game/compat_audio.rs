//! Helpers for the audio job's files (AudioToolkit and the sound scripts).

use crate::engine::assets;
use crate::engine::audio::AudioClip;
use crate::engine::messages;
use crate::engine::physics::Collider;
use crate::engine::render::MeshRenderer;
use crate::engine::skinning::SkinnedMeshRenderer;
use crate::engine::scene::{self, CompSlot, Component, GameObject, Transform};
use crate::engine::Gc;
use crate::game::assembly_c_sharp::audio_object::AudioObject;
use crate::game::assembly_c_sharp::location_sound_filter::LocationSoundFilter;
use crate::game::assembly_c_sharp::poolable_object::PoolableObject;
use crate::game::assembly_c_sharp::registered_component::RegisteredComponentVirtual;
use crate::game::unity_compat as uc;

/// C# `component != null` (false for null and for a destroyed component).
pub fn alive<T: Component>(c: &Option<Gc<T>>) -> bool {
    c.as_ref().is_some_and(|c| !c.base().is_destroyed())
}

/// C# `gameObject != null`.
pub fn go_alive(go: &Option<Gc<GameObject>>) -> bool {
    go.as_ref().is_some_and(|g| !g.destroyed)
}

/// C# `transform != null`.
pub fn transform_alive(t: &Option<Gc<Transform>>) -> bool {
    t.as_ref().is_some_and(|t| t.game_object.upgrade().is_some_and(|g| !g.destroyed))
}

/// `Object.Instantiate(go)` for a prefab asset or a live scene object.
pub fn instantiate(go: &Gc<GameObject>) -> Option<Gc<GameObject>> {
    if uc::prefab_of(go.addr()).is_some() {
        return uc::instantiate(go);
    }
    Some(scene::instantiate_live(go, None, None, false).0)
}

/// `Object.Instantiate(go, position, rotation)`.
pub fn instantiate_at(go: &Gc<GameObject>, position: crate::engine::Vec3, rotation: crate::engine::Quat) -> Option<Gc<GameObject>> {
    if uc::prefab_of(go.addr()).is_some() {
        return uc::instantiate_at(go, position, rotation, None);
    }
    Some(scene::instantiate_live(go, None, Some((position, rotation)), false).0)
}

/// Methods the game calls by name (SendMessage / BroadcastMessage). The engine only delivers registered
/// ones; the object pool re-sends Awake / Start / OnDestroy to the pooled AudioObjects when it reuses them,
/// and Unity sends OnApplicationPause to AudioObject.
pub fn register_messages() {
    thread_local!(static DONE: core::cell::Cell<bool> = const { core::cell::Cell::new(false) });
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    messages::register_method::<AudioObject>("AudioObject", "Awake", |s, _| {
        if let Some(g) = Gc::<AudioObject>::from_any(&s.any) {
            <AudioObject as RegisteredComponentVirtual>::awake(g);
        }
    });
    messages::register_method::<AudioObject>("AudioObject", "OnDestroy", |s, _| {
        if let Some(g) = Gc::<AudioObject>::from_any(&s.any) {
            <AudioObject as RegisteredComponentVirtual>::on_destroy(g);
        }
    });
    messages::register_method::<AudioObject>("AudioObject", "OnApplicationPause", |s, arg| {
        let paused = arg.as_ref().and_then(|a| a.downcast_ref::<bool>().copied()).unwrap_or(false);
        if let Some(g) = Gc::<AudioObject>::from_any(&s.any) {
            g.on_application_pause(paused);
        }
    });
    messages::register_method::<PoolableObject>("PoolableObject", "Start", |s, _| {
        if let Some(g) = Gc::<PoolableObject>::from_any(&s.any) {
            g.start();
        }
    });
    messages::register_method::<PoolableObject>("PoolableObject", "OnDestroy", |s, _| {
        if let Some(g) = Gc::<PoolableObject>::from_any(&s.any) {
            g.on_destroy();
        }
    });
    messages::register_method::<LocationSoundFilter>("LocationSoundFilter", "Start", |s, _| {
        if let Some(g) = Gc::<LocationSoundFilter>::from_any(&s.any) {
            g.start();
        }
    });
}

/// `GetComponent<Renderer>().enabled = v` (a missing renderer is left alone).
pub fn set_renderer_enabled(go: &Gc<GameObject>, v: bool) {
    if let Some(r) = go.get_component::<MeshRenderer>() {
        scene::set_enabled(&CompSlot::of(&r).c, v);
        return;
    }
    if let Some(r) = go.get_component::<SkinnedMeshRenderer>() {
        scene::set_enabled(&CompSlot::of(&r).c, v);
    }
}

/// `other.transform.root.gameObject == go`.
pub fn is_root_of(other: &Option<Gc<Collider>>, go: &Gc<GameObject>) -> bool {
    let Some(other) = other else { return false };
    let mut t = other.base.transform();
    while let Some(p) = t.parent() {
        t = p;
    }
    Gc::ptr_eq(&t.game_object(), go)
}

/// `Mathf.InverseLerp(a, b, value)`.
pub fn inverse_lerp(a: f32, b: f32, value: f32) -> f32 {
    if a != b { ((value - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 }
}

/// `Mathf.Lerp(a, b, t)`.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// `Resources.Load(path) as AudioClip`.
// ENGINE-GAP: there is no engine Resources.Load for audio clips; this decodes the pack entry as
// unity_compat::ld_audio_clip does (not shared with its cache).
pub fn resources_load_audio_clip(path: &str) -> Option<Gc<AudioClip>> {
    for e in assets::resources_find(path) {
        let Some(c) = assets::audio_clip(e) else { continue };
        let data = c.data();
        let res = match c.format.as_str() {
            "ogg" => AudioClip::from_ogg(&c.name, data.to_vec()),
            "wav" => AudioClip::from_wav(&c.name, &data),
            f => Err(format!("unsupported clip format {f}")),
        };
        match res {
            Ok(g) => return Some(g),
            Err(err) => crate::warn!("clip {}: {err}", c.name),
        }
    }
    None
}