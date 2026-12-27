//! Helpers for the `flow` port job (progression, quests, triggers, house).


use crate::engine::assets;
use crate::engine::scene::{self, CompSlot, Component, GameObject};
use crate::engine::ui::{self, PArg, PTargetLive};
use crate::engine::Gc;
use crate::game::unity_compat as uc;

/// C# `component != null`: None for a missing or destroyed component.
pub fn alive<T: Component>(c: Option<Gc<T>>) -> Option<Gc<T>> {
    c.filter(|c| !c.base().is_destroyed())
}

/// C# `gameObject != null`.
pub fn alive_go(g: Option<Gc<GameObject>>) -> Option<Gc<GameObject>> {
    g.filter(|g| !g.destroyed)
}

/// `behaviour.enabled = v` (runs OnEnable/OnDisable).
pub fn set_comp_enabled<T: Component>(c: &Gc<T>, v: bool) {
    scene::set_enabled(&CompSlot::of(c).c, v);
}

/// `Object.Destroy(component)`.
pub fn destroy_comp<T: Component>(c: &Gc<T>) {
    scene::destroy_component(&CompSlot::of(c));
}

/// `Instantiate(Resources.Load(path))`.
pub fn resources_instantiate(path: &str) -> Option<Gc<GameObject>> {
    let go = assets::resources_find(path)
        .first()
        .and_then(|e| assets::instantiate(assets::Prefab(assets::ObjRef { entry: *e, obj: 0 })));
    if go.is_none() {
        crate::error!("Resources.Load: nothing at '{path}'");
    }
    go
}

/// `UnityEngine.UI.Text.text = v`.
pub fn set_legacy_text(text: &Option<Gc<uc::Text>>, v: &str) {
    if let Some(t) = text {
        t.set_text(v);
    }
}

macro_rules! persistent {
    ($class:literal, $method:literal, $ty:ty, |$s:ident, $a:ident| $body:expr) => {{
        fn handler(t: &PTargetLive, $a: &PArg) -> bool {
            let Some(slot) = t.slot() else { return false };
            let Some($s) = Gc::<$ty>::from_any(&slot.any) else { return false };
            $body;
            true
        }
        ui::register_persistent($class, $method, handler);
    }};
}

/// The methods of this job's classes that serialized UnityEvents (menu buttons, InteractableActions events)
/// call by name. Safe to call any number of times.
// PORT: Rust has no reflection. game/registry.rs is the natural caller; until it calls this, the classes that
// are targets call it when they load.
pub fn register_persistent_calls() {
    use crate::game::assembly_c_sharp::brightness_adjust::BrightnessAdjust;
    use crate::game::assembly_c_sharp::candle::Candle;
    use crate::game::assembly_c_sharp::main_menu::MainMenu;
    use crate::game::assembly_c_sharp::quest_final_jumpscare::QuestFinalJumpscare;
    use crate::game::assembly_c_sharp::quest_waydrive_ending::QuestWaydriveEnding;
    persistent!("MainMenu", "OnPressButtonContinue", MainMenu, |s, _a| s.on_press_button_continue());
    persistent!("MainMenu", "OnPressButtonNewGame", MainMenu, |s, _a| s.on_press_button_new_game());
    persistent!("MainMenu", "OnPressLevelSelectButton", MainMenu, |s, a| s.on_press_level_select_button(a.as_i32().unwrap_or(0)));
    persistent!("MainMenu", "OnPressButtonMemories", MainMenu, |s, _a| s.on_press_button_memories());
    persistent!("MainMenu", "OnPressButtonOptions", MainMenu, |s, _a| s.on_press_button_options());
    persistent!("MainMenu", "OnPressButtonLevelSelect", MainMenu, |s, _a| s.on_press_button_level_select());
    persistent!("MainMenu", "OnPressButtonBack", MainMenu, |s, _a| s.on_press_button_back());
    persistent!("MainMenu", "OnMouseSensitivityPressed", MainMenu, |s, _a| s.on_mouse_sensitivity_pressed());
    persistent!("MainMenu", "OnMotionBlurTogglePressed", MainMenu, |s, _a| s.on_motion_blur_toggle_pressed());
    persistent!("MainMenu", "OnAATogglePressed", MainMenu, |s, _a| s.on_aa_toggle_pressed());
    persistent!("MainMenu", "OnAOTogglePressed", MainMenu, |s, _a| s.on_ao_toggle_pressed());
    persistent!("MainMenu", "OnInvertMouseTogglePressed", MainMenu, |s, _a| s.on_invert_mouse_toggle_pressed());
    persistent!("MainMenu", "OnPressButtonQuit", MainMenu, |s, _a| s.on_press_button_quit());
    persistent!("MainMenu", "OnPressButtonWipeData", MainMenu, |s, _a| s.on_press_button_wipe_data());
    persistent!("MainMenu", "OnConfirmDataWipe", MainMenu, |s, _a| s.on_confirm_data_wipe());
    persistent!("MainMenu", "OnAdjustBrightnessPressed", MainMenu, |s, _a| s.on_adjust_brightness_pressed());
    persistent!("BrightnessAdjust", "OnPressConfirm", BrightnessAdjust, |s, _a| s.on_press_confirm());
    persistent!("Candle", "SetCandle", Candle, |s, a| s.set_candle(a.as_bool().unwrap_or(false)));
    persistent!("QuestFinalJumpscare", "OnOpenedGifts", QuestFinalJumpscare, |s, _a| s.on_opened_gifts());
    persistent!("QuestFinalJumpscare", "OnOpenMomDoor", QuestFinalJumpscare, |s, _a| s.on_open_mom_door());
    persistent!("QuestWaydriveEnding", "OnOpenedGifts", QuestWaydriveEnding, |s, _a| s.on_opened_gifts());
    persistent!("CommercialDirectorPlayable", "OnHitPlayButton", crate::game::assembly_c_sharp::commercial_director_playable::CommercialDirectorPlayable, |s, _a| s.on_hit_play_button());
    persistent!("FrontDoorScare", "Trigger", crate::game::assembly_c_sharp::front_door_scare::FrontDoorScare, |s, _a| s.trigger());
    register_quest_triggers();
}

/// `QuestBase.Trigger()` wired as a UnityEvent target (2_scene).
fn register_quest_triggers() {
    use crate::game::assembly_c_sharp::quest_base::QuestBase;
    macro_rules! quests {
        ($($m:ident::$t:ident),*) => {$(
            persistent!(stringify!($t), "Trigger", crate::game::assembly_c_sharp::$m::$t, |s, _a| QuestBase::trigger(&s));
        )*};
    }
    macro_rules! persistent {
        ($class:expr, $method:literal, $ty:ty, |$s:ident, $a:ident| $body:expr) => {{
            fn handler(t: &PTargetLive, $a: &PArg) -> bool {
                let Some(slot) = t.slot() else { return false };
                let Some($s) = Gc::<$ty>::from_any(&slot.any) else { return false };
                $body;
                true
            }
            ui::register_persistent($class, $method, handler);
        }};
    }
    quests!(
        quest_base::QuestBase, quest_cycle_facts::QuestCycleFacts, quest_final_jumpscare::QuestFinalJumpscare,
        quest_finish_seance::QuestFinishSeance, quest_hide::QuestHide, quest_interactable::QuestInteractable,
        quest_interrupt_seance::QuestInterruptSeance, quest_mama_los::QuestMamaLOS,
        quest_restart_seance::QuestRestartSeance, quest_seek::QuestSeek, quest_start_seance::QuestStartSeance,
        quest_trigger::QuestTrigger, quest_trigger_waydrive_finale::QuestTriggerWaydriveFinale,
        quest_waydrive_ending::QuestWaydriveEnding
    );
}


/// `GetComponent<QuestBase>()` / `GetComponentsInChildren<QuestBase>()` must find QuestBase's subclasses.
// PORT: game/registry.rs is the natural caller of register_interface; called before every lookup until it is.
pub fn register_interfaces() {
    use crate::engine::scene::register_interface;
    use crate::game::assembly_c_sharp as a;
    use a::quest_base::QuestBaseVirtual as Q;
    macro_rules! quests { ($($m:ident::$t:ident),*) => {$( register_interface::<dyn Q, a::$m::$t>(); )*}; }
    quests!(
        quest_base::QuestBase, quest_cycle_facts::QuestCycleFacts, quest_final_jumpscare::QuestFinalJumpscare,
        quest_finish_seance::QuestFinishSeance, quest_hide::QuestHide, quest_interactable::QuestInteractable,
        quest_interrupt_seance::QuestInterruptSeance, quest_mama_los::QuestMamaLOS,
        quest_restart_seance::QuestRestartSeance, quest_seek::QuestSeek, quest_start_seance::QuestStartSeance,
        quest_trigger::QuestTrigger, quest_trigger_waydrive_finale::QuestTriggerWaydriveFinale,
        quest_waydrive_ending::QuestWaydriveEnding
    );

}

/// `quest != null`.
pub fn alive_quest(q: &Option<Gc<dyn crate::game::assembly_c_sharp::quest_base::QuestBaseVirtual>>) -> bool {
    q.as_ref().map_or(false, |q| !q.quest_base().base.is_destroyed())
}

/// `questA == questB`.
pub fn same_quest(
    a: &Gc<dyn crate::game::assembly_c_sharp::quest_base::QuestBaseVirtual>,
    b: &Gc<dyn crate::game::assembly_c_sharp::quest_base::QuestBaseVirtual>,
) -> bool {
    std::ptr::addr_eq(a.quest_base(), b.quest_base())
}

/// `GetComponent<Interactable>().quest + "\n" + ...task`.
pub fn quest_and_task(go: &Gc<GameObject>) -> String {
    match go.get_component::<crate::game::assembly_c_sharp::interactable::Interactable>() {
        Some(i) => format!("{}\n{}", i.quest, i.task),
        None => {
            crate::error!("NullReferenceException: {} has no Interactable", go.name);
            String::new()
        }
    }
}

/// `RM.fpsController.transform`.
pub fn fps_transform() -> Option<Gc<crate::engine::scene::Transform>> {
    crate::game::assembly_c_sharp::rm::RM::fps_controller().map(|f| f.base.transform())
}

/// `RM.fpsController.GetComponentInChildren<Camera>()`.
pub fn player_camera() -> Option<Gc<crate::engine::render::Camera>> {
    crate::game::assembly_c_sharp::rm::RM::fps_controller()
        .and_then(|f| f.base.game_object().get_component_in_children(false))
}

/// `Camera.main.transform`.
pub fn main_camera_transform() -> Option<Gc<crate::engine::scene::Transform>> {
    crate::engine::render::Camera::main().map(|c| c.base.transform())
}

/// `other.transform.root.gameObject == RM.fpsController.gameObject` (false without a player).
pub fn is_player(other: &Option<Gc<crate::engine::physics::Collider>>) -> bool {
    let Some(fps) = alive(crate::game::assembly_c_sharp::rm::RM::fps_controller()) else { return false };
    let Some(other) = other else { return false };
    let mut t = other.base.transform();
    while let Some(p) = t.parent() {
        t = p;
    }
    Gc::ptr_eq(&t.game_object(), &fps.base.game_object())
}

/// `GetComponent<Renderer>()`.
pub fn renderer_of(go: &Gc<GameObject>) -> Option<crate::engine::generic::RendererRef> {
    go.comps.iter().find_map(crate::engine::generic::RendererRef::of_slot)
}
/// `go.SetActive(v)` on a serialized field.
pub fn set_go(go: &Option<Gc<GameObject>>, v: bool) {
    match go {
        Some(g) => scene::set_active(g, v),
        None => crate::error!("UnassignedReferenceException: SetActive"),
    }
}

/// `camera.transform` of a serialized field.
pub fn this_transform(c: &Option<Gc<crate::engine::render::Camera>>) -> Option<Gc<crate::engine::scene::Transform>> {
    c.as_ref().map(|c| c.base.transform())
}

/// On-screen text with the PC key / mouse button names replaced by the GamePad buttons (PORTING.md GamePad table).
// PORT: the console has no keyboard or mouse.
pub fn gamepad_text(s: &str) -> String {
    crate::game::compat_text::wiiu_text(s)
}

/// SuperTextMesh.onCompleteEvent in Player.unity.
pub fn register_hud_calls() {
    fn handler(t: &PTargetLive, _a: &PArg) -> bool {
        let Some(slot) = t.slot() else { return false };
        let Some(s) = Gc::<crate::game::assembly_c_sharp::hud::HUD>::from_any(&slot.any) else { return false };
        s.on_item_text_complete();
        true
    }
    ui::register_persistent("HUD", "OnItemTextComplete", handler);
}
