//! DEV test hook (boot line `testwarp`, scripted GamePad runs): Minus moves the player in front of the next
//! enabled Interactable and looks at it, so a script can play the quests without walking there blind.

use std::cell::Cell;

use crate::engine::{self, input, scene, Vec3};
use crate::engine::gc::Gc;
use crate::engine::physics::{self, QueryTriggerInteraction};
use crate::game::assembly_c_sharp::interactable::Interactable;
use crate::game::assembly_c_sharp::rm::RM;
use crate::game::assembly_c_sharp::game_manager::GameManager;
use crate::game::assembly_c_sharp::level_enum::LevelEnum;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static NEXT: Cell<usize> = const { Cell::new(0) };
}

thread_local! { static AIM: std::cell::RefCell<Option<Gc<physics::Collider>>> = const { std::cell::RefCell::new(None) }; }

/// DEV: what the last warp stood the player before. Test runs use it in place of pointing a hand at it.
pub fn aimed() -> Option<Gc<physics::Collider>> {
    AIM.with(|a| a.borrow().clone()).filter(|c| c.base.enabled && c.base.game_object().active_in_hierarchy())
}

/// Test runs log what the hand touches and uses.
pub fn note(what: &str, name: &str) {
    if ON.with(|o| o.get()) { crate::info!("test: {what} '{name}' frame {} buttons {:x} mouse {}", crate::engine::time::frame_count(), input::buttons_now(), input::get_mouse_button_down(0)); }
}

pub fn enable() { ON.with(|o| o.set(true)) }

thread_local! { static LEVEL: Cell<Option<&'static str>> = const { Cell::new(None) }; }

/// Boot line `level <LevelEnum name>` (DEV): after the menu has loaded, start that level as Level Select does.
pub fn set_level(name: &str) {
    if let Some(l) = LevelEnum::from_name(name) { LEVEL.with(|c| c.set(Some(l.name()))); }
}

pub fn tick() {
    if crate::engine::time::frame_count() == 400 {
        if let Some(l) = LEVEL.with(|c| c.take()).and_then(LevelEnum::from_name) { GameManager::play_level(l); }
    }
    // DEV: right stick click gives both items (the console's `flashlight 1` and `tattletail 1`).
    if ON.with(|o| o.get()) && input::pressed(input::BTN_STICKR) {
        for l in scene::find_objects_of_type::<engine::builtin::Light>() { crate::info!("light {} mask {:x} range {} intensity {} kind {} at {:?}", l.base.game_object().name, l.culling_mask, l.range, l.intensity, l.kind, l.base.transform().position()); }
        crate::game::assembly_c_sharp::gs::GS::flashlight(true);
        crate::game::assembly_c_sharp::gs::GS::debug_tattletail(true);
        for go in [RM::flashlight().and_then(|f| f.flashlight.clone()), RM::tattletail().and_then(|t| t.tattletail.clone())].into_iter().flatten() {
            let inv = go.transform.local_to_world().inverse();
            for f in go.get_components_in_children::<engine::builtin::MeshFilter>(true) {
                let Some(m) = f.shared_mesh() else { continue };
                let k = inv * f.base.transform().local_to_world();
                let (a, b) = (k.transform_point3(m.bounds_min), k.transform_point3(m.bounds_max));
                crate::info!("held {}: {} {:?} .. {:?} scale {:?} layer {} collider {}", go.name, f.base.game_object().name, a.min(b), a.max(b), go.transform.lossy_scale(), f.base.game_object().layer, f.base.game_object().get_component::<physics::Collider>().is_some());
            }
        }
    }
    // DEV: flip every switch within 3 m, and say what its lamp did.
    if ON.with(|o| o.get()) && input::pressed(input::BTN_STICKL) {
        let Some(fps) = RM::fps_controller() else { return };
        let me = fps.base.transform().position();
        for s in scene::find_objects_of_type::<crate::game::assembly_c_sharp::lightswitch::Lightswitch>() {
            let go = s.base.game_object();
            if go.transform.position().distance(me) > 3.0 { continue; }
            s.switch_light();
            let lit = s.lamp.as_ref().and_then(|l| l.get_component_in_children::<engine::builtin::Light>(true)).map(|l| (l.base.enabled, l.base.game_object().active_in_hierarchy(), l.intensity, l.range));
            crate::info!("test: flip '{}' its_on {} light {lit:?}", go.name, s.its_on);
        }
    }
    if !ON.with(|o| o.get()) || !input::pressed(input::BTN_MINUS) { return; }
    let Some(fps) = RM::fps_controller() else { return };
    let mut list: Vec<(String, Gc<physics::Collider>)> = scene::find_objects_of_type::<Interactable>().into_iter()
        .filter_map(|i| i._collider.clone().filter(|c| c.base.enabled).map(|c| (i.base.game_object().name.clone(), c)))
        .collect();
    list.extend(scene::find_objects_of_type::<crate::game::assembly_c_sharp::lightswitch::Lightswitch>().into_iter()
        .filter_map(|s| { let go = s.base.game_object(); go.get_component::<physics::Collider>().map(|c| (go.name.clone(), c)) }));
    let names: Vec<String> = list.iter().map(|i| i.0.clone()).collect();
    if list.is_empty() { crate::info!("testwarp: no interactables"); return; }
    let n = NEXT.with(|c| { let v = c.get(); c.set(v + 1); v }) % list.len();
    let target = list[n].1.bounds().center();
    let player = fps.base.transform().position();
    let eye_height = fps.m_camera.as_ref().map_or(0.8, |c| c.base.transform().position().y - player.y);
    let base = Vec3::new(player.x - target.x, 0.0, player.z - target.z).normalize_or_zero();
    let base_yaw = base.x.atan2(base.z);
    let me = Some(list[n].1.clone());
    let floor = |at: Vec3| physics::raycast(at, Vec3::NEG_Y, 6.0, !0, QueryTriggerInteraction::Ignore).map(|h| h.point.y);
    // Height of the player's origin above its floor, to stand on the target's floor (the basement).
    let lift = floor(player).map_or(1.0, |f| player.y - f);
    let mut pick = None;
    // Stand where the game's own interaction ray (1.25 m) reaches this collider first.
    'search: for dist in [0.8f32, 0.55, 1.0] {
        for k in 0..16 {
            let a = base_yaw + k as f32 * std::f32::consts::TAU / 16.0;
            let (x, z) = (target.x + a.sin() * dist, target.z + a.cos() * dist);
            let y = floor(Vec3::new(x, target.y + 0.3, z)).map_or(player.y, |f| f + lift);
            let stand = Vec3::new(x, y, z);
            let eye = stand + Vec3::new(0.0, eye_height, 0.0);
            let dir = (target - eye).normalize_or_zero();
            let hit = physics::raycast(eye, dir, 1.25, !0, QueryTriggerInteraction::UseGlobal);
            let seen = matches!((&hit, &me), (Some(h), Some(c)) if Gc::ptr_eq(&h.collider, c));
            if pick.is_none() { pick = Some((stand, dir, false)); }
            if seen { pick = Some((stand, dir, true)); break 'search; }
        }
    }
    let Some((stand, dir, seen)) = pick else { return };
    AIM.with(|a| *a.borrow_mut() = me.clone());
    crate::info!("testwarp: clear view {seen} stand {stand:?} lift {lift} player {player:?}");
    let euler = Vec3::new(dir.y.clamp(-1.0, 1.0).asin().to_degrees(), dir.x.atan2(dir.z).to_degrees(), 0.0);
    crate::info!("testwarp {n}/{}: '{}' at {target:?}; all: {names:?}", list.len(), names[n]);
    // TeleportPlayer takes the feet (it adds half the controller height), and camera x = -pitch.
    let height = fps.m_character_controller.as_ref().map_or(0.0, |c| c.height);
    fps.teleport_player_2(stand - Vec3::Y * height * 0.5, euler);
    let _ = engine::time::frame_count();
}
