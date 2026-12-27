//! Unity APIs the player scripts need that the engine does not have.
//!
//! ENGINE-GAP: `UnityEngine.CharacterController` (built-in class id 143). The engine has no character
//! controller, so it is implemented here on the engine's physics queries, after PhysX's capsule
//! controller (up pass with step offset, side pass with sliding, down pass with slope limit).
//! `register()` must run at boot (after `registry::register_all()`), so that the scene's component
//! (Player.unity) loads as this type.

use crate::engine::Gc;
use crate::engine::Vec3;
use crate::engine::Quat;
use crate::engine::assets::{LoadCtx, LoadFields, Value};
use crate::engine::physics::{self, Collider, QueryTriggerInteraction, Rigidbody};
use crate::engine::scene::{self, Base, Component, GameObject, Transform};

pub fn register() {
    crate::engine::assets::register_builtin::<CharacterController>(143);
}

/// `CollisionFlags` bits (C# [Flags]).
pub const COLLISION_NONE: i32 = 0;
pub const COLLISION_SIDES: i32 = 1;
pub const COLLISION_ABOVE: i32 = 2;
pub const COLLISION_BELOW: i32 = 4;

/// `UnityEngine.ControllerColliderHit`.
#[derive(Clone)]
pub struct ControllerColliderHit {
    pub collider: Gc<Collider>,
    pub point: Vec3,
    pub normal: Vec3,
    pub move_direction: Vec3,
}

/// Gap kept between the (skin-inflated) capsule and geometry, so the next sweep does not start overlapping.
const GAP: f32 = 0.001;

pub struct CharacterController {
    pub base: Base,
    pub height: f32,
    pub radius: f32,
    pub center: Vec3,
    pub slope_limit: f32,
    pub step_offset: f32,
    pub skin_width: f32,
    pub min_move_distance: f32,
    pub collision_flags: i32,
    pub velocity: Vec3,
    collider: Option<Gc<Collider>>,
    /// Unregistered capsule of radius + skin width, for `compute_penetration` only.
    probe: Option<Gc<Collider>>,
}

impl Default for CharacterController {
    fn default() -> Self {
        Self {
            base: Default::default(),
            height: 2.0,
            radius: 0.5,
            center: Vec3::ZERO,
            slope_limit: 45.0,
            step_offset: 0.3,
            skin_width: 0.08,
            min_move_distance: 0.001,
            collision_flags: 0,
            velocity: Vec3::ZERO,
            collider: None,
            probe: None,
        }
    }
}

struct Sweep {
    distance: f32,
    point: Vec3,
    normal: Vec3,
    collider: Gc<Collider>,
}

/// World-space capsule of the controller at transform position `pos`.
struct Capsule {
    offset: Vec3,
    half: f32,
    radius: f32,
    mask: i32,
}

impl Capsule {
    fn p0(&self, pos: Vec3) -> Vec3 { pos + self.offset - Vec3::Y * self.half }
    fn p1(&self, pos: Vec3) -> Vec3 { pos + self.offset + Vec3::Y * self.half }
}

impl CharacterController {
    pub fn is_grounded(self: &Gc<Self>) -> bool { self.collision_flags & COLLISION_BELOW != 0 }

    fn skip(&self, own: &Gc<Transform>, other: &Gc<Collider>) -> bool {
        if other.is_trigger { return true; }
        let mut t = Some(other.base.transform());
        while let Some(c) = t {
            if Gc::ptr_eq(&c, own) { return true; }
            t = c.parent();
        }
        match &self.collider {
            Some(c) => physics::get_ignore_collision(c, other),
            None => false,
        }
    }

    /// Moves `pos` out of anything the capsule overlaps.
    fn depenetrate(&self, own: &Gc<Transform>, cap: &Capsule, pos: &mut Vec3) {
        let Some(probe) = self.probe.clone() else { return };
        for _ in 0..4 {
            let mut moved = false;
            for other in physics::overlap_capsule(cap.p0(*pos), cap.p1(*pos), cap.radius, cap.mask, QueryTriggerInteraction::Ignore) {
                if self.skip(own, &other) { continue; }
                let t = other.base.transform();
                if let Some((dir, dist)) = physics::compute_penetration(&probe, *pos, Quat::IDENTITY, &other, t.position(), t.rotation()) {
                    *pos += dir * (dist + GAP);
                    moved = true;
                }
            }
            if !moved { break; }
        }
    }

    /// The first thing the capsule at `pos` meets moving `dist` along `dir` (normal faces against `dir`).
    fn cast(&self, own: &Gc<Transform>, cap: &Capsule, pos: Vec3, dir: Vec3, dist: f32) -> Option<Sweep> {
        let hits = physics::capsule_cast_all(cap.p0(pos), cap.p1(pos), cap.radius, dir, dist + GAP, cap.mask, QueryTriggerInteraction::Ignore);
        for h in hits {
            if self.skip(own, &h.collider) { continue; }
            let (mut point, mut normal) = (h.point, h.normal);
            if h.distance <= 0.0 {
                // Already overlapping at the start: block only a move that goes further in.
                let Some(probe) = self.probe.clone() else { continue };
                let t = h.collider.base.transform();
                let Some((out, _)) = physics::compute_penetration(&probe, pos, Quat::IDENTITY, &h.collider, t.position(), t.rotation()) else { continue };
                if out.dot(dir) >= -1e-4 { continue; }
                normal = out;
                point = pos + cap.offset - out * cap.radius;
            }
            if normal.dot(dir) > 0.0 { normal = -normal; }
            return Some(Sweep { distance: h.distance, point, normal: normal.normalize_or_zero(), collider: h.collider });
        }
        None
    }

    /// Is the surface under a down-pass contact within the slope limit? PhysX judges the triangle's own
    /// normal; the capsule's contact normal on a step edge is tilted, so the face is probed as well.
    fn walkable(&self, s: &Sweep, min_y: f32) -> bool {
        if s.normal.y >= min_y { return true; }
        let inward = Vec3::new(-s.normal.x, 0.0, -s.normal.z).normalize_or_zero();
        let from = s.point + inward * 0.01 + Vec3::Y * 0.05;
        match s.collider.raycast(from, -Vec3::Y, 0.1) {
            Some(h) => h.normal.y >= min_y,
            None => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn passes(&self, own: &Gc<Transform>, cap: &Capsule, start: Vec3, motion: Vec3, step: f32, hits: &mut Vec<ControllerColliderHit>) -> (Vec3, i32, bool) {
        let mut pos = start;
        let mut flags = COLLISION_NONE;
        let min_y = (self.slope_limit.to_radians()).cos();
        let horizontal = Vec3::new(motion.x, 0.0, motion.z);
        let step = if horizontal.length_squared() > 1e-12 && motion.y <= 0.0 { step } else { 0.0 };

        // Up pass.
        let up = motion.y.max(0.0) + step;
        let mut climbed = 0.0;
        if up > 0.0 {
            match self.cast(own, cap, pos, Vec3::Y, up) {
                Some(s) => {
                    let d = (s.distance - GAP).clamp(0.0, up);
                    pos.y += d;
                    climbed = d.min(step);
                    if motion.y > 0.0 {
                        flags |= COLLISION_ABOVE;
                        hits.push(ControllerColliderHit { collider: s.collider, point: s.point, normal: s.normal, move_direction: Vec3::Y });
                    }
                }
                None => {
                    pos.y += up;
                    climbed = step;
                }
            }
        }

        // Side pass: slide along what is in the way.
        let mut rem = horizontal;
        let wanted = horizontal.normalize_or_zero();
        for _ in 0..5 {
            let len = rem.length();
            if len <= 1e-5 { break; }
            let dir = rem / len;
            match self.cast(own, cap, pos, dir, len) {
                None => {
                    pos += rem;
                    break;
                }
                Some(s) => {
                    let d = (s.distance - GAP).clamp(0.0, len);
                    pos += dir * d;
                    flags |= COLLISION_SIDES;
                    hits.push(ControllerColliderHit { collider: s.collider, point: s.point, normal: s.normal, move_direction: dir });
                    let n = Vec3::new(s.normal.x, 0.0, s.normal.z).normalize_or_zero();
                    if n == Vec3::ZERO { break; }
                    rem = dir * (len - d);
                    rem -= n * rem.dot(n).min(0.0);
                    if rem.dot(wanted) <= 0.0 { break; }
                }
            }
        }

        // Down pass: undo the step, then apply the downward motion.
        let mut steep = false;
        let mut rem = Vec3::new(0.0, motion.y.min(0.0) - climbed, 0.0);
        for _ in 0..4 {
            let len = rem.length();
            if len <= 1e-5 { break; }
            let dir = rem / len;
            match self.cast(own, cap, pos, dir, len) {
                None => {
                    pos += rem;
                    break;
                }
                Some(s) => {
                    let d = (s.distance - GAP).clamp(0.0, len);
                    pos += dir * d;
                    flags |= COLLISION_BELOW;
                    let walkable = self.walkable(&s, min_y);
                    let normal = s.normal;
                    hits.push(ControllerColliderHit { collider: s.collider, point: s.point, normal, move_direction: dir });
                    if walkable { steep = false; break; }
                    steep = true;
                    let left = dir * (len - d);
                    rem = left - normal * left.dot(normal);
                    if rem.y >= 0.0 { break; }
                }
            }
        }
        (pos, flags, steep)
    }

    /// `controller.Move(motion)`: returns the CollisionFlags and appends the hits that
    /// `OnControllerColliderHit` receives.
    pub fn move_(self: &Gc<Self>, motion: Vec3, hits: &mut Vec<ControllerColliderHit>) -> i32 {
        let go = self.base.game_object();
        if !self.base.enabled || !go.active_in_hierarchy() {
            crate::warn!("CharacterController.Move called on inactive controller");
            return COLLISION_NONE;
        }
        let dt = crate::engine::time::delta_time();
        let own = self.base.transform();
        let start = own.position();
        if motion.length() < self.min_move_distance {
            self.m().velocity = Vec3::ZERO;
            return self.collision_flags;
        }
        let s = own.lossy_scale().abs();
        let radius = self.radius * s.x.max(s.z);
        let cap = Capsule {
            offset: self.center * own.lossy_scale(),
            half: (self.height * s.y * 0.5 - radius).max(0.0),
            radius: radius + self.skin_width,
            mask: physics::layer_collision_mask(go.layer) as i32,
        };
        let mut from = start;
        self.depenetrate(&own, &cap, &mut from);

        let n = hits.len();
        let (mut pos, mut flags, steep) = self.passes(&own, &cap, from, motion, self.step_offset, hits);
        // Stepping must not climb onto ground steeper than the slope limit.
        if steep && pos.y > from.y + GAP && motion.y <= 0.0 {
            hits.truncate(n);
            (pos, flags, _) = self.passes(&own, &cap, from, motion, 0.0, hits);
        }

        let mut t = own.clone();
        t.set_position(pos);
        let s = self.m();
        s.collision_flags = flags;
        s.velocity = if dt > 0.0 { (pos - start) / dt } else { Vec3::ZERO };
        flags
    }

    /// The capsule that raycasts and triggers see, on a kinematic body (so static triggers fire for it).
    fn create_colliders(self: &Gc<Self>, go: &Gc<GameObject>) {
        let mut c = Collider::new_capsule(self.center, self.radius, self.height, 1);
        c.base.enabled = self.base.enabled;
        let collider = scene::add_component(go, c);
        if go.get_component::<Rigidbody>().is_none() {
            // PORT: Unity's controller is its own PhysX actor. A kinematic body also shoves dynamic bodies it
            // walks into, which Unity's controller does not do by itself.
            let mut rb = Rigidbody::new();
            rb.is_kinematic = true;
            rb.use_gravity = false;
            scene::add_component(go, rb);
        }
        let mut p = Collider::new_capsule(self.center, self.radius + self.skin_width, self.height + 2.0 * self.skin_width, 1);
        p.base.game_object = go.downgrade();
        let s = self.m();
        s.collider = Some(collider);
        s.probe = Some(Gc::new(p));
    }
}

impl Component for CharacterController {
    crate::component_base!(CharacterController, 0);

    fn awake(self: Gc<Self>) {
        let go = self.base.game_object();
        self.create_colliders(&go);
    }
    fn on_enable(self: Gc<Self>) {
        if let Some(c) = &self.collider { c.set_enabled(true); }
    }
    fn on_disable(self: Gc<Self>) {
        // Only Behaviour.enabled: a deactivated GameObject takes the collider with it.
        if !self.base.enabled {
            if let Some(c) = &self.collider { c.set_enabled(false); }
        }
    }
    fn clone_box(&self) -> Option<Box<dyn Component>> {
        let mut c = Self::default();
        c.base.enabled = self.base.enabled;
        c.height = self.height;
        c.radius = self.radius;
        c.center = self.center;
        c.slope_limit = self.slope_limit;
        c.step_offset = self.step_offset;
        c.skin_width = self.skin_width;
        c.min_move_distance = self.min_move_distance;
        Some(Box::new(c))
    }
}

impl LoadFields for CharacterController {
    fn load_fields(self: &Gc<Self>, f: &Value, _cx: &LoadCtx) {
        let s = self.m();
        if f.has("m_Height") { s.height = f.get("m_Height").f32(); }
        if f.has("m_Radius") { s.radius = f.get("m_Radius").f32(); }
        if f.has("m_Center") { s.center = f.get("m_Center").vec3(); }
        if f.has("m_SlopeLimit") { s.slope_limit = f.get("m_SlopeLimit").f32(); }
        if f.has("m_StepOffset") { s.step_offset = f.get("m_StepOffset").f32(); }
        if f.has("m_SkinWidth") { s.skin_width = f.get("m_SkinWidth").f32(); }
        if f.has("m_MinMoveDistance") { s.min_move_distance = f.get("m_MinMoveDistance").f32(); }
    }
}

/// `Vector3.SmoothDamp(current, target, ref currentVelocity, smoothTime)` with Time.deltaTime.
pub fn smooth_damp_v3(current: Vec3, target: Vec3, velocity: &mut Vec3, smooth_time: f32, dt: f32) -> Vec3 {
    let smooth_time = smooth_time.max(0.0001);
    let omega = 2.0 / smooth_time;
    let x = omega * dt;
    let exp = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let change = current - target;
    let original_to = target;
    let target = current - change;
    let temp = (*velocity + change * omega) * dt;
    *velocity = (*velocity - temp * omega) * exp;
    let mut output = target + (change + temp) * exp;
    if (original_to - current).dot(output - original_to) > 0.0 {
        output = original_to;
        *velocity = (output - original_to) / dt;
    }
    output
}
