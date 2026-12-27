//! VR (Quest 2 port). The host (host/vr) writes `VrInput` each frame and reads `VrOut`; layouts match
//! host/vr/vr_shared.h. All poses are in the engine's space (left-handed: x right, y up, z forward) and relative
//! to the "rig": the player's neutral eye position, facing the recentred forward direction. The game code decides
//! where the rig is (the player camera, or a cinematic camera), this module composes head and hands onto it.

use std::cell::{Cell, RefCell};
use glam::{Mat4, Quat, Vec3};

pub const IN_ENABLED: u32 = 1;
pub const IN_RECENTERED: u32 = 2;

pub const OUT_GAMEPLAY: u32 = 1;
pub const OUT_HOVER: u32 = 2;
pub const OUT_FLASHLIGHT: u32 = 4;
pub const OUT_TATTLETAIL: u32 = 8;
/// Requests to the host, which clears them when it reads them.
pub const OUT_OPTIONS: u32 = 16;
pub const OUT_RECENTRE: u32 = 32;
pub const OUT_LOADING: u32 = 64;
/// No player on screen: the main menu (its panel stands in the world; in a level the HUD is locked to the view).
pub const OUT_MENU: u32 = 128;
/// A level's countdown card is up: nothing to point at, so no pointer beam.
pub const OUT_CARD: u32 = 256;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HandIn {
    pub valid: u32,
    pub grip_pos: [f32; 3],
    pub grip_rot: [f32; 4],
    pub aim_pos: [f32; 3],
    pub aim_rot: [f32; 4],
    /// Trigger and grip, 0..1 (the drawn hands curl with them).
    pub trigger: f32,
    pub grip: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VrInput {
    pub flags: u32,
    pub head_pos: [f32; 3],
    pub head_rot: [f32; 4],
    pub hand: [HandIn; 2],
    /// Body turn this frame in degrees (snap or smooth turning, done by the host).
    pub turn_deg: f32,
    /// Half extents (tangents) of a symmetric view that covers both eyes, for culling.
    pub cull_x: f32,
    pub cull_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VrOut {
    pub flags: u32,
    /// Changes when another camera takes over (the host recentres the view yaw).
    pub camera: u32,
}

const NO_HAND: HandIn = HandIn { valid: 0, grip_pos: [0.0; 3], grip_rot: [0.0, 0.0, 0.0, 1.0], aim_pos: [0.0; 3], aim_rot: [0.0, 0.0, 0.0, 1.0], trigger: 0.0, grip: 0.0 };
const EMPTY: VrInput = VrInput { flags: 0, head_pos: [0.0; 3], head_rot: [0.0, 0.0, 0.0, 1.0], hand: [NO_HAND; 2], turn_deg: 0.0, cull_x: 1.0, cull_y: 1.0 };

/// Written by the host before jg_tick / jg_render.
static mut INPUT: VrInput = EMPTY;
static mut OUTPUT: VrOut = VrOut { flags: 0, camera: 0 };

thread_local! {
    static TURN: Cell<f32> = const { Cell::new(0.0) };
    /// Room-scale walking already given to the body (rig space, horizontal).
    static CONSUMED: Cell<Vec3> = const { Cell::new(Vec3::ZERO) };
    static CAM_STATE: RefCell<CamState> = const { RefCell::new(CamState { id: 0, base_pos: Vec3::ZERO, base_rot: Quat::IDENTITY, set_pos: Vec3::ZERO, set_rot: Quat::IDENTITY }) };
}

struct CamState {
    id: usize,
    base_pos: Vec3,
    base_rot: Quat,
    set_pos: Vec3,
    set_rot: Quat,
}

#[no_mangle]
pub extern "C" fn jg_vr_in() -> *mut VrInput { core::ptr::addr_of_mut!(INPUT) }
#[no_mangle]
pub extern "C" fn jg_vr_out() -> *const VrOut { core::ptr::addr_of!(OUTPUT) }

pub fn input() -> VrInput { unsafe { core::ptr::read(core::ptr::addr_of!(INPUT)) } }
pub fn enabled() -> bool { input().flags & IN_ENABLED != 0 }

pub fn set_out_flag(flag: u32, on: bool) {
    unsafe {
        let o = &mut *core::ptr::addr_of_mut!(OUTPUT);
        if on { o.flags |= flag } else { o.flags &= !flag }
    }
}
pub fn set_out_camera(id: u32) { unsafe { (*core::ptr::addr_of_mut!(OUTPUT)).camera = id } }

/// Start of a tick: take this frame's turn.
pub fn begin_tick() {
    TURN.with(|t| t.set(if enabled() { input().turn_deg } else { 0.0 }));
    // The host recentred: positions are measured from a new neutral point.
    if input().flags & IN_RECENTERED != 0 { CONSUMED.with(|c| c.set(Vec3::ZERO)); }
}
/// The body turn not yet applied (degrees), once.
pub fn take_turn() -> f32 { TURN.with(|t| t.replace(0.0)) }

pub fn v3(a: [f32; 3]) -> Vec3 { Vec3::from_array(a) }
pub fn quat(a: [f32; 4]) -> Quat {
    let q = Quat::from_array(a);
    if q.length_squared() > 0.25 { q.normalize() } else { Quat::IDENTITY }
}

pub fn yaw_of(q: Quat) -> Quat {
    let f = q * Vec3::Z;
    if f.x * f.x + f.z * f.z < 1e-8 { return Quat::IDENTITY; }
    Quat::from_rotation_y(f.x.atan2(f.z))
}

pub fn consumed() -> Vec3 { CONSUMED.with(|c| c.get()) }
pub fn add_consumed(d: Vec3) { CONSUMED.with(|c| c.set(c.get() + d)) }
/// How far the head may lean away from the body before the body is moved after it.
pub const LEAN: f32 = 0.2;
/// The most the view leaves the body (a wall stops the body; the view stops here).
pub const LEAN_MAX: f32 = 0.45;

/// Head position relative to the body (rig space).
pub fn head_offset() -> Vec3 {
    let h = v3(input().head_pos);
    let mut off = h - consumed();
    let flat = Vec3::new(off.x, 0.0, off.z);
    let l = flat.length();
    if l > LEAN_MAX {
        let k = LEAN_MAX / l;
        off.x *= k;
        off.z *= k;
    }
    off.y = off.y.clamp(-1.0, 0.4);
    off
}
pub fn head_rot() -> Quat { quat(input().head_rot) }

/// The local pose (position, rotation) to give the player camera: the game's own pose (`cur`, which scripts may
/// have rewritten since last time) with the head composed on top.
pub fn compose_camera(id: usize, cur_pos: Vec3, cur_rot: Quat) -> (Vec3, Quat) {
    CAM_STATE.with(|c| {
        let mut c = c.borrow_mut();
        if c.id != id {
            c.id = id;
            c.base_pos = cur_pos;
            c.base_rot = cur_rot;
        } else {
            if cur_pos.distance_squared(c.set_pos) > 1e-10 { c.base_pos = cur_pos; }
            if cur_rot.dot(c.set_rot).abs() < 0.999_999 { c.base_rot = cur_rot; }
        }
        let yaw = yaw_of(c.base_rot);
        c.set_pos = c.base_pos + yaw * head_offset();
        c.set_rot = yaw * head_rot();
        (c.set_pos, c.set_rot)
    })
}
/// The game's own local pose of the player camera (under the head).
pub fn camera_base() -> (Vec3, Quat) { CAM_STATE.with(|c| { let c = c.borrow(); (c.base_pos, c.base_rot) }) }

/// View matrix of a camera that is not the player's: `pos`/`rot` with the head on top.
pub fn compose_view(pos: Vec3, rot: Quat) -> (Vec3, Mat4) {
    let h = v3(input().head_pos) - consumed();
    let p = pos + yaw_of(rot) * h;
    let r = rot * head_rot();
    (p, Mat4::from_rotation_translation(r, p).inverse())
}

/// The culling / sorting projection: symmetric, covering both eyes (the engine's +Z forward convention).
pub fn cull_projection(near: f32, far: f32) -> Mat4 {
    let i = input();
    let (tx, ty) = (i.cull_x.max(0.3), i.cull_y.max(0.3));
    Mat4::from_cols(
        glam::Vec4::new(1.0 / tx, 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 1.0 / ty, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, (far + near) / (far - near), 1.0),
        glam::Vec4::new(0.0, 0.0, -2.0 * far * near / (far - near), 0.0),
    )
}
