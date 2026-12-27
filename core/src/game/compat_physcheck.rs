//! DEV self-test (boot line `physcheck`): the physics the game depends on, run the same way on PC and Wii U.
//! A dynamic ball falls through a trigger onto a floor, a second one slides sideways, and a kinematic box is
//! moved into another trigger. The results are logged once.

use std::cell::{Cell, RefCell};

use crate::engine::gc::Gc;
use crate::engine::physics::{Collider, Rigidbody};
use crate::engine::scene::{Base, Component, GameObject, MSG_TRIGGER};
use crate::engine::{self, Vec3};

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static FRAME: Cell<u32> = const { Cell::new(0) };
    static HITS: Cell<[u32; 2]> = const { Cell::new([0, 0]) };
    static OBJECTS: RefCell<Vec<Gc<GameObject>>> = const { RefCell::new(Vec::new()) };
}

pub fn enable() { ON.with(|o| o.set(true)) }

struct Counter {
    base: Base,
    which: usize,
}

impl Component for Counter {
    crate::component_base!(Counter, MSG_TRIGGER);
    fn on_trigger_enter(self: Gc<Self>, _other: &Gc<Collider>) {
        HITS.with(|h| {
            let mut v = h.get();
            v[self.which] += 1;
            h.set(v);
        });
    }
}

fn object(name: &str, at: Vec3, mut collider: Collider, trigger: bool) -> Gc<GameObject> {
    let go = GameObject::new(name);
    go.transform.m().set_position(at);
    collider.is_trigger = trigger;
    engine::add_component(&go, collider);
    go
}

pub fn tick() {
    if !ON.with(|o| o.get()) { return; }
    let frame = FRAME.with(|f| { let v = f.get() + 1; f.set(v); v });
    let base = Vec3::new(0.0, 500.0, 0.0);
    if frame == 30 {
        object("pc floor", base, Collider::new_box(Vec3::ZERO, Vec3::new(40.0, 1.0, 40.0)), false);
        let t0 = object("pc trigger 0", base + Vec3::new(0.0, 2.0, 0.0), Collider::new_box(Vec3::ZERO, Vec3::new(2.0, 0.5, 2.0)), true);
        engine::add_component(&t0, Counter { base: Base::default(), which: 0 });
        let t1 = object("pc trigger 1", base + Vec3::new(8.0, 2.0, 0.0), Collider::new_box(Vec3::ZERO, Vec3::ONE), true);
        engine::add_component(&t1, Counter { base: Base::default(), which: 1 });
        let ball = object("pc ball", base + Vec3::new(0.0, 4.0, 0.0), Collider::new_sphere(Vec3::ZERO, 0.5), false);
        engine::add_component(&ball, Rigidbody::new());
        let slider = object("pc slider", base + Vec3::new(-6.0, 1.0, 5.0), Collider::new_sphere(Vec3::ZERO, 0.5), false);
        let rb = engine::add_component(&slider, Rigidbody::new());
        rb.m().velocity = Vec3::new(3.0, 0.0, 0.0);
        let mover = object("pc mover", base + Vec3::new(4.0, 2.0, 0.0), Collider::new_box(Vec3::ZERO, Vec3::ONE), false);
        let kb = engine::add_component(&mover, Rigidbody::new());
        kb.m().is_kinematic = true;
        OBJECTS.with(|o| *o.borrow_mut() = vec![ball, slider, mover]);
    }
    if frame > 30 && frame <= 150 {
        OBJECTS.with(|o| {
            if let Some(m) = o.borrow().get(2) {
                let p = m.transform.position();
                m.transform.m().set_position(Vec3::new((p.x + 0.05).min(base.x + 8.0), p.y, p.z));
            }
        });
    }
    if frame == 240 {
        let at: Vec<Vec3> = OBJECTS.with(|o| o.borrow().iter().map(|g| g.transform.position() - base).collect());
        let hits = HITS.with(|h| h.get());
        if at.len() == 3 {
            crate::info!("physcheck: ball ({:.2} {:.2} {:.2}) want (0 1 0); slider moved {:.2} (want > 1) at height {:.2}; mover x {:.2} want 8; trigger hits falling {} kinematic {} (want 1 1)",
                at[0].x, at[0].y, at[0].z, at[1].x + 6.0, at[1].y, at[2].x, hits[0], hits[1]);
        }
    }
}
