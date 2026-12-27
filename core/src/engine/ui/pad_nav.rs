//! Menu navigation by GamePad (PORT: the PC game's menus are mouse-only). While the cursor is free
//! (Cursor.lockState != Locked) and a screen shows clickable uGUI widgets, one of them carries a highlight
//! frame: D-pad / left stick move it, A clicks it (the same pointer events a mouse click sends), B or +
//! press the screen's Back / Cancel button, left / right change a highlighted slider. A touch hides the
//! frame until the pad is used again.

use super::canvas::{CanvasGroup, RenderMode, Canvas};
use super::events::{execute, find_handler, raycast, EventSystem, Kind, PointerEventData};
use super::rect::RectTransformExt;
use super::selectable::{all_selectables, SelectableRef};
use crate::engine::gc::{Gc, WeakGc};
use crate::engine::input::{self, BTN_A, BTN_B, BTN_DOWN, BTN_LEFT, BTN_PLUS, BTN_RIGHT, BTN_UP};
use crate::engine::scene::GameObject;
use glam::Vec2;
use std::cell::RefCell;

const REPEAT_DELAY: f32 = 0.45;
const REPEAT_EVERY: f32 = 0.15;

#[derive(Default)]
struct Nav {
    current: Option<WeakGc<GameObject>>,
    /// Touched: no frame until the pad is used.
    hidden: bool,
    dir: (i32, i32),
    next_repeat: f32,
    active: bool,
}

thread_local! {
    static NAV: RefCell<Nav> = RefCell::new(Nav::default());
}

struct Item {
    go: Gc<GameObject>,
    sel: SelectableRef,
    min: Vec2,
    max: Vec2,
}
impl Item {
    fn center(&self) -> Vec2 { (self.min + self.max) * 0.5 }
}

/// A menu has the pad this frame (the EventSystem's own navigation stands down).
pub fn active() -> bool { NAV.with(|n| n.borrow().active) }

/// The widget that carries the highlight frame, if it shows.
pub fn highlighted() -> Option<Gc<GameObject>> {
    NAV.with(|n| { let n = n.borrow(); if n.active && !n.hidden { n.current.as_ref().and_then(|w| w.upgrade()) } else { None } })
}

fn visible_alpha(go: &Gc<GameObject>) -> f32 {
    let mut a = 1.0;
    let mut t = Some(go.transform.clone());
    while let Some(tr) = t {
        let mut stop = false;
        for g in tr.game_object().get_components::<CanvasGroup>() {
            if !g.base.enabled { continue; }
            a *= g.alpha;
            stop |= g.ignore_parent_groups;
        }
        if stop { break; }
        t = tr.parent();
    }
    a
}

fn screen_canvas(go: &Gc<GameObject>) -> bool {
    let mut t = Some(go.transform.clone());
    let mut mode = None;
    while let Some(tr) = t {
        if let Some(c) = tr.game_object().get_component::<Canvas>() { if c.base.enabled { mode = Some(c.render_mode); } }
        t = tr.parent();
    }
    matches!(mode, Some(m) if m != RenderMode::WorldSpace)
}

/// The widgets a mouse could click right now.
fn items() -> Vec<Item> {
    let mut v = Vec::new();
    for s in all_selectables() {
        if !matches!(s, SelectableRef::Button(_) | SelectableRef::Toggle(_) | SelectableRef::Slider(_)) { continue; }
        if !s.is_active() || !s.is_interactable() { continue; }
        let go = s.game_object();
        if !screen_canvas(&go) || visible_alpha(&go) < 0.05 || !go.transform.is_rect() { continue; }
        let c = go.transform.get_world_corners();
        let (mut min, mut max) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for p in c { min = min.min(p.truncate()); max = max.max(p.truncate()); }
        if max.x - min.x < 2.0 || max.y - min.y < 2.0 { continue; }
        // Something else on top (another panel) keeps the mouse, and the pad, off it.
        let kind = if matches!(s, SelectableRef::Slider(_)) { Kind::Drag } else { Kind::Click };
        let Some(hit) = raycast((min + max) * 0.5) else { continue };
        if !find_handler(&hit, kind).map(|h| Gc::ptr_eq(&h, &go)).unwrap_or(false) { continue; }
        v.push(Item { go, sel: s, min, max });
    }
    // Reading order: top to bottom, then left to right.
    v.sort_by(|a, b| b.center().y.round().total_cmp(&a.center().y.round()).then(a.center().x.total_cmp(&b.center().x)));
    v
}

fn pointer(p: Vec2) -> PointerEventData { PointerEventData { position: p, press_position: p, click_count: 1, ..Default::default() } }

fn click(it: &Item) {
    let p = pointer(it.center());
    execute(&it.go, Kind::PointerDown, &p);
    execute(&it.go, Kind::PointerUp, &p);
    execute(&it.go, Kind::Click, &p);
}

/// The closest item from `from` in direction `d`; past the edge, the farthest one the other way (wrap).
fn step(items: &[Item], from: usize, d: Vec2) -> Option<usize> {
    let c = items[from].center();
    let score = |i: usize| { let v = items[i].center() - c; (v.dot(d), v.perp_dot(d).abs()) };
    let others = || (0..items.len()).filter(|i| *i != from);
    others().filter(|i| { let (a, p) = score(*i); a > 1.0 && a * 2.0 >= p * 0.5 })
        .min_by(|a, b| { let (x, y) = (score(*a), score(*b)); (x.0 + x.1 * 2.0).total_cmp(&(y.0 + y.1 * 2.0)) })
        .or_else(|| others().filter(|i| score(*i).0 < -1.0)
            .min_by(|a, b| { let (x, y) = (score(*a), score(*b)); (x.0 + x.1 * 2.0).total_cmp(&(y.0 + y.1 * 2.0)) }))
}

/// Once a frame, after the scripts and before the canvas rebuild.
pub fn update() {
    let free = !crate::engine::application::Cursor::locked();
    let list = if free { items() } else { Vec::new() };
    let now = crate::engine::time::unscaled_time();
    let old = NAV.with(|n| n.borrow().current.as_ref().and_then(|w| w.upgrade()));
    if list.is_empty() {
        NAV.with(|n| { let mut n = n.borrow_mut(); n.active = false; n.current = None; });
        return;
    }
    let touched = input::mouse().down[0];
    let mut idx = old.as_ref().and_then(|o| list.iter().position(|i| Gc::ptr_eq(&i.go, o)));
    // A new screen: the first widget, never a "Confirm" that has a "Cancel" beside it.
    let fresh = idx.is_none();
    if fresh {
        let cancel = list.iter().any(|i| i.go.name.contains("Cancel"));
        idx = list.iter().position(|i| !(cancel && i.go.name.contains("Confirm")));
    }
    let mut idx = idx.unwrap_or(0);

    // Direction: d-pad or left stick, repeating while held.
    let s = input::dead_zone(input::left_stick());
    let axis = |neg: u32, pos: u32, v: f32| if input::held(pos) || v > 0.5 { 1 } else if input::held(neg) || v < -0.5 { -1 } else { 0 };
    let mut dir = (axis(BTN_LEFT, BTN_RIGHT, s.x), axis(BTN_DOWN, BTN_UP, s.y));
    if dir.1 != 0 { dir.0 = 0; }
    let (moved, hidden) = NAV.with(|n| {
        let mut n = n.borrow_mut();
        let mut moved = None;
        if dir != (0, 0) {
            if dir != n.dir { moved = Some(dir); n.next_repeat = now + REPEAT_DELAY; }
            else if now >= n.next_repeat { moved = Some(dir); n.next_repeat = now + REPEAT_EVERY; }
        }
        n.dir = dir;
        let was_hidden = n.hidden;
        if touched { n.hidden = true; }
        else if moved.is_some() || input::pressed(BTN_A) || input::pressed(BTN_B) { n.hidden = false; }
        (moved, was_hidden)
    });
    // The first press after a touch only shows the frame again.
    let (moved, a) = if hidden { (None, false) } else { (moved, input::pressed(BTN_A)) };

    if let Some((x, y)) = moved {
        match &list[idx].sel {
            SelectableRef::Slider(sl) if x != 0 && sl.horizontal() => {
                let range = sl.max_value - sl.min_value;
                sl.set_value(sl.value + x as f32 * (range / 20.0));
            }
            _ => { if let Some(i) = step(&list, idx, Vec2::new(x as f32, y as f32)) { idx = i; } }
        }
    }

    let go = list[idx].go.clone();
    let changed = old.as_ref().map(|o| !Gc::ptr_eq(o, &go)).unwrap_or(true);
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        n.active = true;
        n.current = Some(go.downgrade());
    });
    if changed {
        // The hover a mouse would give: highlight colour, PointerEnter triggers.
        if let Some(o) = old.as_ref().filter(|o| !o.destroyed) { execute(o, Kind::Exit, &pointer(Vec2::ZERO)); }
        execute(&go, Kind::Enter, &pointer(list[idx].center()));
        EventSystem::set_selected(Some(&go));
    }

    if a {
        click(&list[idx]);
    } else if !hidden && (input::pressed(BTN_B) || input::pressed(BTN_PLUS)) {
        if let Some(back) = list.iter().find(|i| i.go.name.contains("Back") || i.go.name.contains("Cancel")) { click(back); }
    }
}
