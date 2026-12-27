//! The use-outline of HighlightingSystem (Highlighter.On / FlashingOn): the object's meshes are drawn once
//! more, pushed out along their normals with front faces culled, in a flat colour, so only a rim shows.
//! (The original blurs the object's silhouette in a post pass; this is a hard rim.)

use std::cell::RefCell;

use glam::{Mat4, Vec3, Vec4};

use super::gc::Gc;
use super::host::{self, Cmds};
use super::scene::{GameObject, Transform};
use super::shader_table::NORMAL_EXTRUSION;

struct Entry {
    go: Gc<GameObject>,
    /// Highlighter.On lasts one frame.
    on: Option<(u64, Vec4)>,
    /// FlashingOn lasts until FlashingOff: the two colours.
    flash: Option<(Vec4, Vec4)>,
}

thread_local! {
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

fn with_entry(go: &Gc<GameObject>, f: impl FnOnce(&mut Entry)) {
    ENTRIES.with(|e| {
        let mut e = e.borrow_mut();
        let k = match e.iter().position(|x| x.go.addr() == go.addr()) {
            Some(k) => k,
            None => {
                e.push(Entry { go: go.clone(), on: None, flash: None });
                e.len() - 1
            }
        };
        f(&mut e[k]);
    });
}

pub fn on(go: &Gc<GameObject>, color: Vec4) {
    let frame = super::time::frame_count();
    with_entry(go, |e| e.on = Some((frame, color)));
}
pub fn flashing_on(go: &Gc<GameObject>, a: Vec4, b: Vec4) {
    with_entry(go, |e| e.flash = Some((a, b)));
}
pub fn flashing_off(go: &Gc<GameObject>) {
    with_entry(go, |e| e.flash = None);
}

/// The objects to outline this frame and their colours.
pub fn current() -> Vec<(usize, Vec4)> {
    let frame = super::time::frame_count();
    ENTRIES.with(|e| {
        let mut e = e.borrow_mut();
        e.retain(|x| x.flash.is_some() || x.on.map_or(false, |(f, _)| f + 1 >= frame));
        e.iter()
            .filter(|x| x.go.active_in_hierarchy())
            .map(|x| {
                let color = match x.flash {
                    // Highlighter's flashing: Lerp(min, max, 0.5 sin(2 pi f t) + 0.5), 2 Hz by default.
                    Some((a, b)) => a.lerp(b, 0.5 * (super::time::unscaled_time() * core::f32::consts::TAU * 2.0).sin() + 0.5),
                    None => x.on.map_or(Vec4::ONE, |(_, c)| c),
                };
                (x.go.addr(), color)
            })
            .collect()
    })
}

/// The colour for a renderer on `go`: its own entry or an ancestor's.
pub fn color_for(list: &[(usize, Vec4)], go: &Gc<GameObject>) -> Option<Vec4> {
    let mut t: Option<Gc<Transform>> = Some(go.transform.clone());
    while let Some(tr) = t {
        let a = tr.game_object().addr();
        if let Some(&(_, c)) = list.iter().find(|x| x.0 == a) {
            return Some(c);
        }
        t = tr.parent();
    }
    None
}

/// One rim draw of `mesh` (object matrix `m`), about the same width on screen at any distance.
pub fn draw(cmds: &mut Cmds, mesh: u32, m: &Mat4, center: Vec3, eye: Vec3, color: Vec4, rows: &[f32; 12]) {
    let scale = m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
    let width = (m.transform_point3(center) - eye).length() * 0.004 / scale.max(1e-4);
    let params = [[1.0, 1.0, 0.0, 0.0], [width, 0.0, 0.0, 0.0], [color.x, color.y, color.z, 1.0]];
    cmds.draw(mesh, NORMAL_EXTRUSION, host::STATE_CULL_FRONT, rows, &params, &[0]);
}