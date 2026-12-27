//! VR (Quest 2 port): the player's head, hands and reach, on top of the ported game scripts (engine/vr.rs).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use crate::engine::{vr, Gc, Mat4, Quat, Vec3, Vec4};
use crate::engine::physics::{self, Collider, QueryTriggerInteraction};
use crate::engine::render::{self, Material, Mesh};
use crate::engine::scene::{Component, Transform};
use crate::game::assembly_c_sharp::gs::GS;
use crate::game::vr_hand_mesh as hand_mesh;
use crate::game::assembly_c_sharp::interactable::Interactable;
use crate::game::assembly_c_sharp::rm::RM;

const RIGHT: usize = 1;
const LEFT: usize = 0;
/// Where the held items sit in the hand (metres, hand space).
/// The barrel crosses the palm at an angle: the hand tilts down at the wrist, the forearm stays behind it.
const TORCH_OFFSET: Vec3 = Vec3::new(-0.033, -0.034, 0.10);
const TORCH_TILT: f32 = 0.70;
const WRIST: Vec3 = Vec3::new(0.026, 0.0, -0.10);
const TORCH_LIFT: Vec3 = Vec3::new(0.0, 0.027, 0.0);
const TOY_OFFSET: Vec3 = Vec3::new(0.0, 0.055, 0.02);
/// Tattletail a little bigger than the flat game has him.
const TOY_SCALE: f32 = 1.15;

/// The player's rig in the world: the game's eye point and facing.
#[derive(Clone, Copy)]
struct Rig {
    pos: Vec3,
    rot: Quat,
    /// Added to a hand's tracked position (the same clamp the head got).
    shift: Vec3,
}

thread_local! {
    static RIG: Cell<Option<Rig>> = const { Cell::new(None) };
    /// Templates' own local rotations (before this module writes hand poses into them).
    static TEMPLATE_ROT: RefCell<HashMap<usize, Quat>> = RefCell::new(HashMap::new());
    static TOY_OWN_SCALE: RefCell<HashMap<usize, Vec3>> = RefCell::new(HashMap::new());
    static RETICLE: Cell<Option<Vec3>> = const { Cell::new(None) };
    static MESHES: RefCell<Option<HandAssets>> = const { RefCell::new(None) };
    static CAMERAS: Cell<(usize, u32)> = const { Cell::new((0, 0)) };
}

/// The first-person camera and the player body, while they exist and are shown.
fn player_camera() -> Option<(Gc<Transform>, usize)> {
    let fps = RM::fps_controller()?;
    if fps.base.is_destroyed() { return None; }
    let cam = fps.m_camera.clone()?;
    if cam.base.is_destroyed() || !cam.base.enabled || !cam.base.game_object().active_in_hierarchy() { return None; }
    Some((cam.base.transform(), cam.addr()))
}

/// Is `addr` the camera whose transform already carries the head?
pub fn is_player_camera(addr: usize) -> bool { player_camera().map_or(false, |c| c.1 == addr) }

/// Puts the head on the player camera (the game's own pose stays underneath).
fn place_camera() {
    let Some((mut t, id)) = player_camera() else { RIG.with(|r| r.set(None)); return };
    let (pos, rot) = vr::compose_camera(id, t.local_position, t.local_rotation);
    t.local_position = pos;
    t.local_rotation = rot;
    let (base_pos, base_rot) = vr::camera_base();
    let (world, facing) = match t.parent() {
        Some(p) => (p.transform_point(base_pos), p.rotation() * vr::yaw_of(base_rot)),
        None => (base_pos, vr::yaw_of(base_rot)),
    };
    let raw = vr::v3(vr::input().head_pos) - vr::consumed();
    RIG.with(|r| r.set(Some(Rig { pos: world, rot: facing, shift: vr::head_offset() - raw })));
}

/// Real steps: the body follows the head once it leaves the lean range.
fn walk_with_head() {
    let Some(rig) = RIG.with(|r| r.get()) else { return };
    if !GS::accept_input() { return; }
    let Some(fps) = RM::fps_controller() else { return };
    let Some(cc) = fps.m_character_controller.clone() else { return };
    if !cc.base.enabled { return; }
    let off = vr::v3(vr::input().head_pos) - vr::consumed();
    let flat = Vec3::new(off.x, 0.0, off.z);
    let len = flat.length();
    if len <= vr::LEAN { return; }
    // Tracking jumps (the headset put back on) move nobody.
    if len > 1.5 { vr::add_consumed(flat); return; }
    let excess = flat * (1.0 - vr::LEAN / len);
    let body = fps.base.transform();
    let before = body.position();
    let mut hits = Vec::new();
    cc.move_(rig.rot * excess, &mut hits);
    for hit in &hits { fps.on_controller_collider_hit(hit); }
    let moved = rig.rot.inverse() * (body.position() - before);
    let done = Vec3::new(moved.x, 0.0, moved.z);
    // Only what was asked for (depenetration must not be read as walking).
    let k = (done.dot(excess) / excess.length_squared()).clamp(0.0, 1.0);
    vr::add_consumed(excess * k);
}

/// A hand's world pose (grip position, pointing rotation).
fn hand(i: usize) -> Option<(Vec3, Quat)> {
    let rig = RIG.with(|r| r.get())?;
    let h = vr::input().hand[i];
    if h.valid == 0 { return None; }
    let local = vr::v3(h.grip_pos) - vr::consumed() + rig.shift;
    Some((rig.pos + rig.rot * local, rig.rot * vr::quat(h.aim_rot)))
}

fn template_rot(t: &Gc<Transform>) -> Quat {
    let key = &**t as *const Transform as usize;
    TEMPLATE_ROT.with(|m| *m.borrow_mut().entry(key).or_insert(t.local_rotation))
}

fn set_pose(t: &Gc<Transform>, pos: Vec3, rot: Quat) {
    let mut t = t.clone();
    t.set_position(pos);
    t.set_rotation(rot);
}

/// The toy at TOY_SCALE times its own size (carried or not).
fn grow_toy() {
    let Some(obj) = RM::tattletail().and_then(|tt| tt.tattletail.clone()) else { return };
    let mut t = obj.transform.clone();
    let key = &*t as *const Transform as usize;
    let own = TOY_OWN_SCALE.with(|m| *m.borrow_mut().entry(key).or_insert(t.local_scale));
    t.local_scale = own * TOY_SCALE;
}

/// The hands hold what the game holds: the "templates" the items chase are moved to the hands.
fn place_templates() {
    if let (Some(fl), Some((pos, rot))) = (RM::flashlight(), hand(RIGHT)) {
        for t in [fl.flashlight_template.clone(), fl.flashlight_shake_template.clone()].into_iter().flatten() {
            template_rot(&t);
            // The barrel lies between the palm and the fingers, held by its middle.
            set_pose(&t, pos + rot * TORCH_OFFSET, rot);
        }
    }
    if let (Some(tt), Some((pos, rot))) = (RM::tattletail(), hand(LEFT)) {
        if let Some(t) = tt.tattletail_template.clone() {
            let own = template_rot(&t);
            set_pose(&t, pos + rot * TOY_OFFSET, rot * own);
        }
    }
}

/// After the game's late update: held items sit in the hands, without the flat game's spring lag.
fn snap_held() {
    let mut fl_on = false;
    if let Some(fl) = RM::flashlight() {
        if fl.get_is_carrying() && hand(RIGHT).is_some() {
            fl_on = true;
            let held = [fl.flashlight_template.clone(), fl.flashlight_shake_template.clone()].into_iter().flatten()
                .any(|t| fl.current_target.as_ref().map_or(false, |c| Gc::ptr_eq(c, &t)));
            if let (true, Some(target), Some(obj)) = (held, fl.current_target.clone(), fl.flashlight.clone()) {
                if let Some(s) = &fl.position_spring { s.m().current_pos = target.position(); }
                set_pose(&obj.transform, target.position(), target.rotation());
                // The lamp sits behind the glass and burns its own body out to white, which the flat view hides:
                // the model goes to the layer (8, Item) that this light's culling mask already leaves out.
                if fl.spotlight.as_ref().map_or(false, |l| l.culling_mask & (1 << 8) == 0) {
                    for f in obj.get_components_in_children::<crate::engine::builtin::MeshFilter>(true) {
                        let go = f.base.game_object();
                        if go.layer == 0 && go.get_component::<Collider>().is_none() { go.m().layer = 8; }
                    }
                }
            }
        }
    }
    vr::set_out_flag(vr::OUT_FLASHLIGHT, fl_on);
    let mut tt_on = false;
    if let Some(tt) = RM::tattletail() {
        if tt.get_is_carrying() && hand(LEFT).is_some() {
            tt_on = true;
            let held = tt.tattletail_template.as_ref().zip(tt.current_target.as_ref()).map_or(false, |(a, b)| Gc::ptr_eq(a, b));
            if let (true, Some(target), Some(obj)) = (held, tt.current_target.clone(), tt.tattletail.clone()) {
                let pos = target.position();
                if let Some(s) = &tt.position_spring { s.m().current_pos = pos; }
                // His scared tremble, a sharp 1 cm buzz, reads as a tracking fault in a real hand: a quarter of it.
                set_pose(&obj.transform, pos + tt._shake_offset * 0.25, target.rotation());
            }
        }
    }
    vr::set_out_flag(vr::OUT_TATTLETAIL, tt_on);
}

/// Start of a tick (before the game's scripts).
pub fn pre_update() {
    if !vr::enabled() { return; }
    vr::begin_tick();
    place_camera();
    walk_with_head();
    place_camera();
    place_templates();
}

/// After LateUpdate: the frame that will be drawn.
pub fn post_update() {
    if !vr::enabled() { return; }
    place_camera();
    place_templates();
    grow_toy();
    snap_held();
    let playing = player_camera().is_some() && GS::accept_input();
    vr::set_out_flag(vr::OUT_GAMEPLAY, playing);
    vr::set_out_flag(vr::OUT_LOADING, loading_screen());
    // Also while the loading screen is up: the menu must never ride on the head, however long that screen lingers.
    vr::set_out_flag(vr::OUT_MENU, player_camera().is_none());
    // No pointer beam over the date card or a jumpscare: neither is a menu.
    let card = !GS::accept_input() && RM::hud().map_or(false, |h| h.title_holder.as_ref().map_or(false, |g| g.active_in_hierarchy()));
    vr::set_out_flag(vr::OUT_CARD, card || RM::jumpscare().is_some_and(|j| !j.base.is_destroyed() && j.jump_scare.is_some()));
    if !playing { RETICLE.with(|r| r.set(None)); vr::set_out_flag(vr::OUT_HOVER, false); }
    if playing && crate::engine::input::get_button_down("Interact") { use_switch(); }
}

/// The VHS filter of a camera that draws to the eyes (postVHSPro: the kaleidoscope levels, the tapes): its colour
/// signal settings, for the host's resolve pass. Its jitter, twitch, stretch and fisheye move the whole picture,
/// which is sickening in a headset, so they are left out.
/// [1 + gamma, Y scale, I scale, Q scale, I offset, Q offset, noise, bleed] (host/vr/gfx_vr.c u_tape).
pub fn tape_look(go: &Gc<crate::engine::scene::GameObject>) -> Option<[f32; 8]> {
    let v = go.get_component::<crate::game::assembly_c_sharp::post_vhs_pro::postVHSPro>()?;
    if !v.base.enabled { return None; }
    let noise = if v.signal_noise_on { v.signal_noise_amount } else { 0.0 };
    let bleed = if v.bleed_on { v.bleed_length as f32 * v.bleed_amount } else { 0.0 };
    let k = v.signal_tweak_on;
    // The original adds, then scales: the products are what the shader needs.
    let (sy, si, sq) = if k { (v.signal_shift_y, v.signal_shift_i, v.signal_shift_q) } else { (1.0, 1.0, 1.0) };
    let (ai, aq) = if k { (v.signal_adjust_i * si, v.signal_adjust_q * sq) } else { (0.0, 0.0) };
    let gamma = if k { v.gamma_corection } else { 1.0 };
    // 1 + gamma: 0 stays "no tape".
    Some([1.0 + gamma, sy, si, sq, ai, aq, noise, bleed])
}

/// The rest of the VHS filter for the host (host.rs OP_GRADE [28..40]): [noise picture, its strength, screen lines,
/// floating lines speed, line jitter H, colour jitter V, its speed, stretch, noise power, time, vignette, its speed].
/// Left out: the whole-picture twitch, which nothing in the game switches on.
pub fn tape_extra(cmds: &mut crate::engine::host::Cmds, go: &Gc<crate::engine::scene::GameObject>, w: u32, h: u32) -> [f32; 12] {
    let mut o = [0.0; 12];
    let Some(v) = go.get_component::<crate::game::assembly_c_sharp::post_vhs_pro::postVHSPro>() else { return o };
    if !v.base.enabled { return o; }
    if let Some(t) = v.vr_tape_noise(cmds, w, h) { o[0] = t.m().gpu_id() as f32; }
    let on = |b: bool, x: f32| if b { x } else { 0.0 };
    o[1] = on(v.tape_noise_on, v.tape_noise_amount);
    o[2] = if v.screen_lines_num > 0.0 { v.screen_lines_num } else { h as f32 };
    o[3] = on(v.lines_float_on, v.lines_float_speed);
    o[4] = on(v.jitter_h_on, v.jitter_h_amount);
    o[5] = on(v.jitter_v_on, v.jitter_v_amount);
    o[6] = v.jitter_v_speed;
    o[7] = on(v.stretch_on, 1.0);
    o[8] = v.signal_noise_power;
    o[9] = crate::engine::time::time();
    o[10] = on(v.vignette_on, v.vignette_amount);
    o[11] = v.vignette_speed;
    o
}

/// The filter's brightness offset (`signalAdjustY`, scaled as the shader does).
/// The screen curve and the tape's smear (host.rs OP_GRADE [40..48]): [bend of the fisheye (0 = off), smear
/// amount (0 = off), its fade, its threshold, its colour, -].
pub fn tape_screen(go: &Gc<crate::engine::scene::GameObject>) -> [f32; 8] {
    let mut o = [0.0; 8];
    let Some(v) = go.get_component::<crate::game::assembly_c_sharp::post_vhs_pro::postVHSPro>() else { return o };
    if !v.base.enabled { return o; }
    if v.fisheye_on && v.fisheye_type as i32 == 0 { o[0] = v.fisheye_size * v.fisheye_bend; }
    if v.feedback_on {
        o[1] = v.feedback_amount;
        o[2] = v.feedback_fade;
        o[3] = v.feedback_thresh;
        o[4..7].copy_from_slice(&[v.feedback_color.x, v.feedback_color.y, v.feedback_color.z]);
    }
    o
}

/// The loading screen is up: the eyes show nothing but black (and the panel with its text).
pub fn loading_screen() -> bool {
    RM::loader().map_or(false, |l| l.graphics_holder.as_ref().map_or(false, |g| g.active_in_hierarchy()))
}

pub fn tape_luma_offset(go: &Gc<crate::engine::scene::GameObject>) -> f32 {
    go.get_component::<crate::game::assembly_c_sharp::post_vhs_pro::postVHSPro>()
        .filter(|v| v.base.enabled && v.signal_tweak_on).map_or(0.0, |v| v.signal_adjust_y * v.signal_shift_y)
}

/// The host recentres the view when another camera takes over.
pub fn camera_taken(addr: usize) {
    CAMERAS.with(|c| {
        let (last, n) = c.get();
        if last != addr {
            c.set((addr, n + 1));
            vr::set_out_camera(n + 1);
        }
    });
}

fn interactable_of(c: &Gc<Collider>) -> bool {
    let go = c.base.game_object();
    go.get_component::<Interactable>().is_some() || go.get_component::<crate::game::assembly_c_sharp::lightswitch::Lightswitch>().is_some()
}

/// Light switches. No scene of the PC game has the script that would operate them (Interactions), so there they
/// never answer; here they do: what a hand touches, else what the right hand points at.
fn hand_hit(ray_dist: f32, mask: i32) -> Option<Gc<Collider>> {
    let (cam, _) = player_camera()?;
    let head = cam.position();
    for i in [RIGHT, LEFT] {
        let Some((pos, rot)) = hand(i) else { continue };
        let tip = pos + rot * Vec3::Z * 0.05;
        if tip.distance(head) > ray_dist + 0.3 { continue; }
        let touched = |c: &Gc<Collider>| {
            let go = c.base.game_object();
            go.get_component::<crate::game::assembly_c_sharp::lightswitch::Lightswitch>().is_some()
        };
        if let Some(c) = physics::overlap_sphere(tip, 0.08, mask, QueryTriggerInteraction::UseGlobal).into_iter().find(touched) {
            return Some(c);
        }
    }
    let (origin, dir) = match hand(RIGHT) {
        Some((pos, rot)) => (pos, rot * Vec3::Z),
        None => (head, cam.rotation() * Vec3::Z),
    };
    let hit = physics::raycast(origin, dir, ray_dist + 0.4, mask, QueryTriggerInteraction::UseGlobal)?;
    (hit.point.distance(head) <= ray_dist + 0.3).then(|| hit.collider.clone())
}

/// What the player is reaching for: something a hand touches, else what the right hand (or, without
/// controllers, the head) points at. The reach is the game's ray distance, measured from the head.
pub fn interact_target(ray_dist: f32, mask: i32) -> Option<Gc<Collider>> {
    RETICLE.with(|r| r.set(None));
    vr::set_out_flag(vr::OUT_HOVER, false);
    let (cam, _) = player_camera()?;
    let head = cam.position();
    if let Some(c) = crate::game::compat_testwarp::aimed() { return Some(c); }
    let found = |c: Gc<Collider>, at: Vec3, dot: bool| {
        if interactable_of(&c) {
            vr::set_out_flag(vr::OUT_HOVER, true);
            if dot { RETICLE.with(|r| r.set(Some(at))); }
        }
        Some(c)
    };
    for i in [RIGHT, LEFT] {
        let Some((pos, rot)) = hand(i) else { continue };
        let tip = pos + rot * Vec3::Z * 0.05;
        if tip.distance(head) > ray_dist + 0.3 { continue; }
        if let Some(c) = physics::overlap_sphere(tip, 0.08, mask, QueryTriggerInteraction::UseGlobal).into_iter().find(|c| interactable_of(c)) {
            return found(c, tip, false);
        }
    }
    let (origin, dir) = match hand(RIGHT) {
        Some((pos, rot)) => (pos, rot * Vec3::Z),
        None => (head, cam.rotation() * Vec3::Z),
    };
    let hit = physics::raycast(origin, dir, ray_dist + 0.4, mask, QueryTriggerInteraction::UseGlobal)?;
    if hit.point.distance(head) > ray_dist + 0.3 { return None; }
    found(hit.collider.clone(), hit.point, true)
}

fn use_switch() {
    use crate::game::assembly_c_sharp::lightswitch::Lightswitch;
    let Some(c) = hand_hit(1.25, physics::DEFAULT_RAYCAST_LAYERS) else { return };
    let go = c.base.game_object();
    if let Some(switch) = go.get_component::<Lightswitch>() {
        crate::game::compat_testwarp::note("switch", &go.name);
        switch.switch_light();
    }
}

// ------------------------------------------------------------------ the drawn hands

struct HandAssets {
    skin: hand_mesh::HandSkin,
    /// One mesh a hand, bent again when its pose changes.
    hand: [Gc<Mesh>; 2],
    posed: [Option<hand_mesh::Pose>; 2],
    ghost: Gc<Material>,
    dot: Gc<Mesh>,
    dot_mat: Gc<Material>,
    /// Current bends (index, other fingers, thumb), eased.
    curl: [[f32; 3]; 2],
}

fn assets() -> HandAssets {
    let mut ghost: Material = (*crate::engine::assets::default_material()).clone();
    ghost.name = "VRGhostHand".into();
    ghost.shader = render::shader::GHOST;
    ghost.blend = render::Blend::Alpha;
    // After the other see-through things: the fingers lie over the flashlight they hold.
    ghost.render_queue = 3100;
    ghost.params[1] = [0.0; 4];
    ghost.set_main_color(Vec4::new(0.58, 0.78, 0.92, 1.0));
    let mut dot_mat: Material = (*crate::engine::assets::default_material()).clone();
    dot_mat.shader = render::shader::UNLIT_COLOR;
    dot_mat.set_main_color(Vec4::new(1.0, 0.95, 0.75, 1.0));
    HandAssets {
        skin: hand_mesh::HandSkin::new(),
        hand: [Gc::new(hand_mesh::empty_mesh()), Gc::new(hand_mesh::empty_mesh())],
        posed: [None; 2],
        ghost: Gc::new(ghost),
        dot: hand_mesh::dot(),
        dot_mat: Gc::new(dot_mat),
        curl: [[0.2; 3]; 2],
    }
}

/// The hands and the pointing dot, queued as DrawMesh calls of this frame.
pub fn draw_hands() {
    if !vr::enabled() || player_camera().is_none() { return; }
    let dt = crate::engine::time::unscaled_delta_time();
    let torch = RM::flashlight().map_or(false, |f| f.get_is_carrying());
    let toy = RM::tattletail().map_or(false, |t| t.get_is_carrying());
    MESHES.with(|slot| {
        let mut slot = slot.borrow_mut();
        let a = slot.get_or_insert_with(assets);
        for i in [LEFT, RIGHT] {
            let Some((pos, rot)) = hand(i) else { continue };
            let h = vr::input().hand[i];
            let mut m = Mat4::from_rotation_translation(rot, pos);
            let want = if i == RIGHT && torch {
                m = m * Mat4::from_translation(TORCH_LIFT) * Mat4::from_translation(WRIST) * Mat4::from_rotation_x(TORCH_TILT) * Mat4::from_translation(-WRIST);
                [0.55, 0.62, 0.65]
            } else if i == LEFT && toy {
                // The palm turned up under the toy's feet.
                m = m * Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
                [0.12 + 0.2 * h.trigger, 0.14 + 0.2 * h.grip, 0.1]
            } else {
                // Trigger bends the index finger, grip the others; reaching for something points at it.
                let hover = i == RIGHT && RETICLE.with(|r| r.get()).is_some();
                [(0.14 + 0.80 * h.trigger) * if hover && h.trigger < 0.3 { 0.25 } else { 1.0 },
                 (0.17 + 0.79 * h.grip).max(if hover { 0.82 } else { 0.0 }),
                 (0.14 + 0.86 * h.grip).max(if hover { 0.75 } else { 0.0 })]
            };
            let k = (dt * 18.0).min(1.0);
            for j in 0..3 { a.curl[i][j] += (want[j] - a.curl[i][j]) * k; }
            // In steps too small to see, so a still hand is not rebuilt.
            let q = a.curl[i].map(|c| (c * 64.0).round() / 64.0);
            let pose = hand_mesh::Pose { index: q[0], rest: q[1], thumb: q[2] };
            if a.posed[i] != Some(pose) {
                a.posed[i] = Some(pose);
                a.skin.pose(a.hand[i].m(), if i == LEFT { -1.0 } else { 1.0 }, pose);
            }
            // The scene is exposed many times over for the dark house: undone here, so the hands only shimmer
            // faintly instead of glowing white.
            let exposure = RM::fps_controller().and_then(|f| f.m_camera.clone())
                .and_then(|c| crate::engine::postfx::grade_of(&c.base.game_object())).map_or(1.0, |g| g[0]).max(1.0);
            let s = 0.45 / exposure;
            a.ghost.m().set_main_color(Vec4::new(0.58 * s, 0.78 * s, 0.92 * s, 1.0));
            render::draw_mesh(&a.hand[i], m, &a.ghost, 0, None, None);
        }
        if let Some(at) = RETICLE.with(|r| r.get()) {
            render::draw_mesh(&a.dot, Mat4::from_translation(at) * Mat4::from_scale(Vec3::splat(0.012)), &a.dot_mat, 0, None, None);
        }
    });
}