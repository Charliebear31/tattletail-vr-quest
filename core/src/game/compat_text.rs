//! Helpers of the `text` job: UnityEngine.Font as a dynamic font (TrueType rasterizer + glyph atlas),
//! CharacterInfo, the CanvasRenderer meshes SuperTextMesh makes, the Resources lookups of its data assets,
//! and the Wii U button names for on-screen text.
//!
//! ENGINE-GAP: dynamic Font (Font.RequestCharactersInTexture / GetCharacterInfo / textureRebuilt): done here.
//! ENGINE-GAP: CanvasRenderer.SetMesh / SetMaterial: the meshes are kept here; engine/ui/draw.rs has to ask
//! `canvas_prims` for a GameObject without a Graphic (see the job report), else UI-mode text is not drawn.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::engine::assets::{self, LoadCtx, ObjRef, Value};
use crate::engine::render::{Material, Mesh, Texture};
use crate::engine::ui::draw::{UiPrim, UiVert};
use crate::engine::{GameObject, Gc, Vec2};
use crate::game::unity_compat as uc;

// ================================================================ TrueType

struct Face {
    data: Vec<u8>,
    glyf: usize,
    loca: usize,
    hmtx: usize,
    cmap4: usize,
    long_loca: bool,
    upm: f32,
    num_glyphs: usize,
    num_hm: usize,
}

impl Face {
    fn u8(&self, o: usize) -> u8 { self.data.get(o).copied().unwrap_or(0) }
    fn u16(&self, o: usize) -> u16 { u16::from_be_bytes([self.u8(o), self.u8(o + 1)]) }
    fn i16(&self, o: usize) -> i16 { self.u16(o) as i16 }
    fn u32(&self, o: usize) -> u32 { ((self.u16(o) as u32) << 16) | self.u16(o + 2) as u32 }

    fn parse(data: Vec<u8>) -> Option<Face> {
        let mut f = Face { data, glyf: 0, loca: 0, hmtx: 0, cmap4: 0, long_loca: false, upm: 1000.0, num_glyphs: 0, num_hm: 0 };
        let n = f.u16(4) as usize;
        let (mut head, mut maxp, mut hhea, mut cmap) = (0, 0, 0, 0);
        for i in 0..n {
            let o = 12 + i * 16;
            let off = f.u32(o + 8) as usize;
            match f.data.get(o..o + 4)? {
                b"glyf" => f.glyf = off,
                b"loca" => f.loca = off,
                b"hmtx" => f.hmtx = off,
                b"head" => head = off,
                b"maxp" => maxp = off,
                b"hhea" => hhea = off,
                b"cmap" => cmap = off,
                _ => {}
            }
        }
        if f.glyf == 0 || f.loca == 0 || f.hmtx == 0 || head == 0 || cmap == 0 { return None; }
        f.upm = f.u16(head + 18) as f32;
        f.long_loca = f.u16(head + 50) != 0;
        f.num_glyphs = f.u16(maxp + 4) as usize;
        f.num_hm = f.u16(hhea + 34) as usize;
        // Format 4 subtable, Windows Unicode BMP (3,1) preferred.
        for i in 0..f.u16(cmap + 2) as usize {
            let o = cmap + 4 + i * 8;
            let sub = cmap + f.u32(o + 4) as usize;
            if f.u16(sub) == 4 && (f.cmap4 == 0 || (f.u16(o) == 3 && f.u16(o + 2) == 1)) { f.cmap4 = sub; }
        }
        if f.cmap4 == 0 { return None; }
        Some(f)
    }

    fn glyph_id(&self, c: char) -> usize {
        let c = c as u32;
        if c > 0xFFFF { return 0; }
        let c = c as u16;
        let t = self.cmap4;
        let segs = self.u16(t + 6) as usize / 2;
        let ends = t + 14;
        let starts = ends + segs * 2 + 2;
        let deltas = starts + segs * 2;
        let ranges = deltas + segs * 2;
        for i in 0..segs {
            if self.u16(ends + i * 2) < c { continue; }
            let start = self.u16(starts + i * 2);
            if start > c { return 0; }
            let delta = self.u16(deltas + i * 2);
            let ro = self.u16(ranges + i * 2) as usize;
            if ro == 0 { return c.wrapping_add(delta) as usize; }
            let g = self.u16(ranges + i * 2 + ro + (c - start) as usize * 2);
            return if g == 0 { 0 } else { g.wrapping_add(delta) as usize };
        }
        0
    }

    fn advance(&self, gid: usize) -> f32 { self.u16(self.hmtx + gid.min(self.num_hm.saturating_sub(1)) * 4) as f32 }

    fn glyph_range(&self, gid: usize) -> Option<usize> {
        if gid >= self.num_glyphs { return None; }
        let (a, b) = if self.long_loca {
            (self.u32(self.loca + gid * 4) as usize, self.u32(self.loca + gid * 4 + 4) as usize)
        } else {
            (self.u16(self.loca + gid * 2) as usize * 2, self.u16(self.loca + gid * 2 + 2) as usize * 2)
        };
        if b <= a { None } else { Some(self.glyf + a) }
    }

    /// Contours of glyph `gid` as (x, y, on-curve) points in font units, transformed by `m` = [a b c d dx dy].
    fn outline(&self, gid: usize, m: [f32; 6], out: &mut Vec<Vec<(f32, f32, bool)>>, depth: u32) {
        let Some(g) = self.glyph_range(gid) else { return };
        let nc = self.i16(g);
        let tr = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        if nc < 0 {
            if depth > 4 { return; }
            let mut o = g + 10;
            loop {
                let flags = self.u16(o);
                let child = self.u16(o + 2) as usize;
                o += 4;
                let (dx, dy);
                if flags & 1 != 0 {
                    dx = self.i16(o) as f32;
                    dy = self.i16(o + 2) as f32;
                    o += 4;
                } else {
                    dx = self.u8(o) as i8 as f32;
                    dy = self.u8(o + 1) as i8 as f32;
                    o += 2;
                }
                let (dx, dy) = if flags & 2 != 0 { (dx, dy) } else { (0.0, 0.0) };
                let f2 = |o: usize| self.i16(o) as f32 / 16384.0;
                let (a, b, c, d) = if flags & 8 != 0 {
                    let s = f2(o);
                    o += 2;
                    (s, 0.0, 0.0, s)
                } else if flags & 0x40 != 0 {
                    let r = (f2(o), 0.0, 0.0, f2(o + 2));
                    o += 4;
                    r
                } else if flags & 0x80 != 0 {
                    let r = (f2(o), f2(o + 2), f2(o + 4), f2(o + 6));
                    o += 8;
                    r
                } else {
                    (1.0, 0.0, 0.0, 1.0)
                };
                let c2 = [
                    m[0] * a + m[2] * b,
                    m[1] * a + m[3] * b,
                    m[0] * c + m[2] * d,
                    m[1] * c + m[3] * d,
                    m[0] * dx + m[2] * dy + m[4],
                    m[1] * dx + m[3] * dy + m[5],
                ];
                self.outline(child, c2, out, depth + 1);
                if flags & 0x20 == 0 { break; }
            }
            return;
        }
        let nc = nc as usize;
        if nc == 0 { return; }
        let ends: Vec<usize> = (0..nc).map(|i| self.u16(g + 10 + i * 2) as usize).collect();
        let npts = ends[nc - 1] + 1;
        let mut o = g + 10 + nc * 2;
        o += 2 + self.u16(o) as usize;
        let mut flags = Vec::with_capacity(npts);
        while flags.len() < npts && o < self.data.len() {
            let f = self.u8(o);
            o += 1;
            flags.push(f);
            if f & 8 != 0 {
                let r = self.u8(o);
                o += 1;
                for _ in 0..r { flags.push(f); }
            }
        }
        flags.resize(npts, 0);
        let mut coord = |short: u8, same: u8, o: &mut usize| -> Vec<f32> {
            let mut v = 0i32;
            flags
                .iter()
                .map(|f| {
                    if f & short != 0 {
                        let d = self.u8(*o) as i32;
                        *o += 1;
                        v += if f & same != 0 { d } else { -d };
                    } else if f & same == 0 {
                        v += self.i16(*o) as i32;
                        *o += 2;
                    }
                    v as f32
                })
                .collect()
        };
        let xs = coord(2, 16, &mut o);
        let ys = coord(4, 32, &mut o);
        let mut start = 0;
        for &e in &ends {
            let c: Vec<(f32, f32, bool)> = (start..=e.min(npts - 1)).map(|i| { let p = tr(xs[i], ys[i]); (p.0, p.1, flags[i] & 1 != 0) }).collect();
            out.push(c);
            start = e + 1;
        }
    }
}

/// Signed-area accumulation of one edge (the font-rs rasterizer).
fn edge(a: &mut [f32], w: usize, p0: (f32, f32), p1: (f32, f32)) {
    if (p0.1 - p1.1).abs() <= 1e-6 { return; }
    let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
    let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
    let mut x = p0.0;
    for y in p0.1.max(0.0) as usize..p1.1.ceil().max(0.0) as usize {
        let line = y * w;
        let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
        let x0floor = x0.floor();
        let x0i = x0floor.max(0.0) as usize;
        let x1ceil = x1.ceil();
        let x1i = x1ceil.max(0.0) as usize;
        if line + x1i.max(x0i + 1) >= a.len() { break; }
        if x1i <= x0i + 1 {
            let xmf = 0.5 * (x + xnext) - x0floor;
            a[line + x0i] += d - d * xmf;
            a[line + x0i + 1] += d * xmf;
        } else {
            let s = (x1 - x0).recip();
            let x0f = x0 - x0floor;
            let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
            let x1f = x1 - x1ceil + 1.0;
            let am = 0.5 * s * x1f * x1f;
            a[line + x0i] += d * a0;
            if x1i == x0i + 2 {
                a[line + x0i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - x0f);
                a[line + x0i + 1] += d * (a1 - a0);
                for xi in x0i + 2..x1i - 1 { a[line + xi] += d * s; }
                let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                a[line + x1i - 1] += d * (1.0 - a2 - am);
            }
            a[line + x1i] += d * am;
        }
        x = xnext;
    }
}

/// A glyph bitmap (8-bit coverage, bottom row first) and its pixel box relative to the pen on the baseline.
struct Bitmap {
    min_x: i32,
    min_y: i32,
    w: usize,
    h: usize,
    px: Vec<u8>,
}

fn rasterize(face: &Face, gid: usize, size: f32, style: uc::FontStyle) -> Bitmap {
    let s = size / face.upm;
    let italic = matches!(style, uc::FontStyle::Italic | uc::FontStyle::BoldAndItalic);
    let bold = matches!(style, uc::FontStyle::Bold | uc::FontStyle::BoldAndItalic);
    let mut contours = Vec::new();
    face.outline(gid, [s, 0.0, if italic { 0.21 * s } else { 0.0 }, s, 0.0, 0.0], &mut contours, 0);
    let empty = Bitmap { min_x: 0, min_y: 0, w: 0, h: 0, px: Vec::new() };
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in contours.iter().flatten() {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    if x1 <= x0 || y1 <= y0 { return empty; }
    let embolden = if bold { (size / 24.0).ceil() as usize } else { 0 };
    let (min_x, min_y) = (x0.floor() as i32, y0.floor() as i32);
    let w = (x1.ceil() as i32 - min_x) as usize;
    let h = (y1.ceil() as i32 - min_y) as usize;
    if w == 0 || h == 0 || w > 1024 || h > 1024 { return empty; }
    let stride = w + 4;
    let mut acc = vec![0.0f32; stride * (h + 1) + 4];
    let at = |p: (f32, f32, bool)| (p.0 - min_x as f32, p.1 - min_y as f32);
    for c in &contours {
        let n = c.len();
        if n < 2 { continue; }
        let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        // Start on an on-curve point (or the implied midpoint of two off-curve ones).
        let first_on = c.iter().position(|p| p.2);
        let (start, begin) = match first_on {
            Some(i) => (at(c[i]), i + 1),
            None => (mid(at(c[n - 1]), at(c[0])), 0),
        };
        let mut cur = start;
        let mut ctrl: Option<(f32, f32)> = None;
        let quad = |acc: &mut [f32], a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
            let dev = ((a.0 - 2.0 * b.0 + c.0).powi(2) + (a.1 - 2.0 * b.1 + c.1).powi(2)).sqrt();
            let steps = 1 + (dev * 2.0).sqrt().min(24.0) as usize;
            let mut p = a;
            for i in 1..=steps {
                let t = i as f32 / steps as f32;
                let u = 1.0 - t;
                let q = (u * u * a.0 + 2.0 * u * t * b.0 + t * t * c.0, u * u * a.1 + 2.0 * u * t * b.1 + t * t * c.1);
                edge(acc, stride, p, q);
                p = q;
            }
        };
        for k in 0..n {
            let raw = c[(begin + k) % n];
            let p = at(raw);
            if raw.2 {
                match ctrl.take() {
                    Some(q) => quad(&mut acc, cur, q, p),
                    None => edge(&mut acc, stride, cur, p),
                }
                cur = p;
            } else {
                if let Some(q) = ctrl {
                    let m = mid(q, p);
                    quad(&mut acc, cur, q, m);
                    cur = m;
                }
                ctrl = Some(p);
            }
        }
        match ctrl {
            Some(q) => quad(&mut acc, cur, q, start),
            None => edge(&mut acc, stride, cur, start),
        }
    }
    let ow = w + embolden;
    let mut px = vec![0u8; ow * h];
    for y in 0..h {
        let mut sum = 0.0;
        for x in 0..w {
            sum += acc[y * stride + x];
            let v = (sum.abs().min(1.0) * 255.0 + 0.5) as u8;
            for dx in 0..=embolden { let o = &mut px[y * ow + x + dx]; *o = (*o).max(v); }
        }
    }
    Bitmap { min_x, min_y, w: ow, h, px }
}

// ================================================================ Font + atlas

/// UnityEngine.CharacterInfo (the members SuperTextMesh reads).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CharacterInfo {
    pub uv_bottom_left: Vec2,
    pub uv_bottom_right: Vec2,
    pub uv_top_right: Vec2,
    pub uv_top_left: Vec2,
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub advance: i32,
    pub size: i32,
    pub style: uc::FontStyle,
}

#[derive(Clone, Copy)]
struct Slot {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    min_x: i32,
    min_y: i32,
    advance: i32,
}

const ATLAS_W: u32 = 1024;
const ATLAS_START_H: u32 = 512;
const ATLAS_MAX_H: u32 = 4096;

struct FontState {
    faces: Vec<Rc<Face>>,
    tex: Gc<Texture>,
    x: u32,
    y: u32,
    row_h: u32,
    glyphs: HashMap<(char, i32, u8), Option<Slot>>,
    dirty: bool,
    generation: u32,
}

impl FontState {
    fn slot(&mut self, c: char, size: i32, style: uc::FontStyle) -> Option<Slot> {
        let key = (c, size, style as u8);
        if let Some(s) = self.glyphs.get(&key) { return *s; }
        let made = self.make(c, size, style);
        self.glyphs.insert(key, made);
        made
    }

    fn make(&mut self, c: char, size: i32, style: uc::FontStyle) -> Option<Slot> {
        if c.is_control() || size <= 0 { return None; }
        // Unity falls back to other fonts for characters a font lacks.
        let (face, gid) = self.faces.iter().map(|f| (f.clone(), f.glyph_id(c))).find(|(_, g)| *g != 0)?;
        let b = rasterize(&face, gid, size as f32, style);
        let mut advance = (face.advance(gid) * size as f32 / face.upm).round() as i32;
        if matches!(style, uc::FontStyle::Bold | uc::FontStyle::BoldAndItalic) { advance += (size as f32 / 24.0).ceil() as i32; }
        if b.w == 0 { return Some(Slot { x: 0, y: 0, w: 0, h: 0, min_x: 0, min_y: 0, advance }); }
        let (w, h) = (b.w as u32, b.h as u32);
        if self.x + w + 2 > ATLAS_W {
            self.x = 1;
            self.y += self.row_h + 2;
            self.row_h = 0;
        }
        let t = self.tex.m();
        while self.y + h + 2 > t.height {
            if t.height >= ATLAS_MAX_H {
                crate::warn!("font atlas full ({c:?} size {size})");
                return None;
            }
            // Growing keeps every glyph's pixel position (rows are bottom first); only the v coordinates
            // change, so the texts rebuild (Font.textureRebuilt).
            let nh = t.height * 2;
            if let Some(p) = t.pixels.as_mut() { p.resize((ATLAS_W * nh * 4) as usize, 0); }
            t.height = nh;
            self.generation += 1;
        }
        let (x, y) = (self.x, self.y);
        if let Some(px) = t.pixels.as_mut() {
            for row in 0..h {
                for col in 0..w {
                    let o = (((y + row) * ATLAS_W + x + col) * 4) as usize;
                    px[o..o + 4].copy_from_slice(&[255, 255, 255, b.px[(row * w + col) as usize]]);
                }
            }
        }
        self.x += w + 2;
        self.row_h = self.row_h.max(h);
        self.dirty = true;
        Some(Slot { x, y, w, h, min_x: b.min_x, min_y: b.min_y, advance })
    }
}

thread_local! {
    static FONTS: RefCell<HashMap<usize, (Gc<uc::Font>, Gc<FontState>)>> = RefCell::new(HashMap::new());
    static BY_ENTRY: RefCell<HashMap<u32, Gc<uc::Font>>> = RefCell::new(HashMap::new());
    static FACES: RefCell<HashMap<u32, Option<Rc<Face>>>> = RefCell::new(HashMap::new());
}

/// Fonts that supply characters the text's own font lacks. PORT: Unity would use the OS fonts.
const FALLBACKS: [&str; 2] = ["Assets/Font/Itim-Regular.ttf", "Assets/Font/Alice-Regular.ttf"];

fn face_of(entry: u32) -> Option<Rc<Face>> {
    if let Some(f) = FACES.with(|m| m.borrow().get(&entry).cloned()) { return f; }
    let f = assets::raw_bytes(entry).and_then(Face::parse).map(Rc::new);
    FACES.with(|m| m.borrow_mut().insert(entry, f.clone()));
    f
}

fn font_of_entry(entry: u32) -> Option<Gc<uc::Font>> {
    if let Some(f) = BY_ENTRY.with(|m| m.borrow().get(&entry).cloned()) { return Some(f); }
    let mut faces = vec![face_of(entry)?];
    for p in FALLBACKS {
        if let Some(e) = assets::pack().and_then(|k| k.find_path(p)) {
            if e != entry { if let Some(f) = face_of(e) { faces.push(f); } }
        }
    }
    let mut t = Texture::blank("Font Texture", ATLAS_W, ATLAS_START_H);
    t.pixels = Some([255u8, 255, 255, 0].repeat((ATLAS_W * ATLAS_START_H) as usize));
    t.clamp = true;
    let tex = Gc::new(t);
    tex.m().apply();
    let font = Gc::new(uc::Font::default());
    let st = Gc::new(FontState { faces, tex, x: 1, y: 1, row_h: 0, glyphs: HashMap::new(), dirty: false, generation: 0 });
    FONTS.with(|m| m.borrow_mut().insert(font.addr(), (font.clone(), st)));
    BY_ENTRY.with(|m| m.borrow_mut().insert(entry, font.clone()));
    Some(font)
}

/// `Resources.GetBuiltinResource<Font>("Arial.ttf")`.
/// PORT: Arial is part of the Unity player, not of the game's assets; the game's Itim stands in.
pub fn builtin_font() -> Option<Gc<uc::Font>> {
    assets::pack().and_then(|p| p.find_path(FALLBACKS[0])).and_then(font_of_entry)
}

/// A serialized Font field (a .ttf of the pack). A reference the pack lacks is the built-in Arial.
pub fn ld_font(v: &Value) -> Option<Gc<uc::Font>> {
    match v.obj_ref() {
        Some(r) => font_of_entry(r.entry).or_else(builtin_font),
        None => builtin_font(),
    }
}

fn state_of(font: &Option<Gc<uc::Font>>) -> Option<Gc<FontState>> {
    let f = font.as_ref()?;
    FONTS.with(|m| m.borrow().get(&f.addr()).map(|x| x.1.clone()))
}

/// `Font.RequestCharactersInTexture(characters, size, style)`.
pub fn request_characters(font: &Option<Gc<uc::Font>>, chars: &[char], size: i32, style: uc::FontStyle) {
    let Some(st) = state_of(font) else { return };
    for &c in chars { st.m().slot(c, size, style); }
}

/// `Font.GetCharacterInfo(ch, out info, size, style)`: None where Unity returns false.
pub fn get_character_info(font: &Option<Gc<uc::Font>>, c: char, size: i32, style: uc::FontStyle) -> Option<CharacterInfo> {
    let st = state_of(font)?;
    let st = st.m();
    let s = st.slot(c, size, style)?;
    let (tw, th) = (st.tex.width as f32, st.tex.height as f32);
    let (u0, v0) = (s.x as f32 / tw, s.y as f32 / th);
    let (u1, v1) = ((s.x + s.w) as f32 / tw, (s.y + s.h) as f32 / th);
    Some(CharacterInfo {
        uv_bottom_left: Vec2::new(u0, v0),
        uv_bottom_right: Vec2::new(u1, v0),
        uv_top_right: Vec2::new(u1, v1),
        uv_top_left: Vec2::new(u0, v1),
        min_x: s.min_x,
        max_x: s.min_x + s.w as i32,
        min_y: s.min_y,
        max_y: s.min_y + s.h as i32,
        advance: s.advance,
        size,
        style,
    })
}

/// `font.material.mainTexture`.
pub fn font_texture(font: &Option<Gc<uc::Font>>) -> Option<Gc<Texture>> { state_of(font).map(|s| s.tex.clone()) }

/// Changes when the atlas of this font was rebuilt (Unity's Font.textureRebuilt).
pub fn font_generation(font: &Option<Gc<uc::Font>>) -> u32 { state_of(font).map(|s| s.generation).unwrap_or(0) }

/// Uploads the atlases that got new glyphs.
pub fn flush_atlases() {
    let all: Vec<Gc<FontState>> = FONTS.with(|m| m.borrow().values().map(|x| x.1.clone()).collect());
    for s in all {
        if s.dirty {
            s.m().dirty = false;
            s.tex.m().apply();
        }
    }
}

/// Unity's Color -> Color32 (clamped, truncated).
pub fn color32(c: crate::engine::Vec4) -> uc::Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
    uc::Color32::new(q(c.x), q(c.y), q(c.z), q(c.w))
}

// ================================================================ CanvasRenderer meshes

#[derive(Default)]
struct CanvasMesh {
    mesh: Option<Gc<Mesh>>,
    material: Option<Gc<Material>>,
}

thread_local! {
    static CANVAS: RefCell<HashMap<usize, CanvasMesh>> = RefCell::new(HashMap::new());
}

/// `canvasRenderer.SetMesh(mesh)`.
pub fn canvas_set_mesh(go: &Gc<GameObject>, mesh: Option<Gc<Mesh>>) {
    CANVAS.with(|m| m.borrow_mut().entry(go.addr()).or_default().mesh = mesh);
}
/// `canvasRenderer.materialCount = 1; SetMaterial(m, 0)` (None: materialCount = 0).
pub fn canvas_set_material(go: &Gc<GameObject>, mat: Option<Gc<Material>>) {
    CANVAS.with(|m| m.borrow_mut().entry(go.addr()).or_default().material = mat);
}
pub fn canvas_remove(go: &Gc<GameObject>) { CANVAS.with(|m| m.borrow_mut().remove(&go.addr())); }

/// The geometry the GameObject's CanvasRenderer shows, in its local space. One material = submesh 0 only,
/// like Unity.
pub fn canvas_prims(go: &Gc<GameObject>) -> Option<Vec<UiPrim>> {
    CANVAS.with(|m| {
        let m = m.borrow();
        let e = m.get(&go.addr())?;
        let mesh = e.mesh.as_ref()?;
        let mat = e.material.as_ref()?;
        if mesh.destroyed { return None; }
        let idx = mesh.submeshes.first()?;
        let tex = mat.main_texture().map(|t| t.m().gpu_id()).unwrap_or(0);
        let mut p = UiPrim::new(tex, crate::engine::render::shader::UI);
        p.verts = (0..mesh.vertices.len())
            .map(|i| UiVert {
                pos: mesh.vertices[i],
                uv: mesh.uv.get(i).copied().unwrap_or([0.0, 0.0]),
                color: mesh.colors.get(i).copied().unwrap_or(crate::engine::Vec4::ONE),
                extra: [0.0; 3],
            })
            .collect();
        p.idx = idx.clone();
        Some(vec![p])
    })
}

// ================================================================ Resources

thread_local! {
    static ASSETS: RefCell<HashMap<(TypeId, u32), Rc<dyn Any>>> = RefCell::new(HashMap::new());
    static FOLDERS: RefCell<HashMap<String, Rc<Vec<u32>>>> = RefCell::new(HashMap::new());
}

fn asset<T: 'static>(entry: u32, field: &str, build: fn(&Value, &LoadCtx) -> T) -> Option<(String, Gc<T>)> {
    let (file, i) = assets::object(ObjRef { entry, obj: 0 })?;
    let v = &file.objs[i as usize].value;
    if !field.is_empty() && !v.has(field) { return None; }
    let name = v.get("m_Name").str();
    let key = (TypeId::of::<T>(), entry);
    if let Some(a) = ASSETS.with(|c| c.borrow().get(&key).cloned()) { return Gc::<T>::from_any(&a).map(|g| (name, g)); }
    let n = file.objs.len();
    let cx = LoadCtx { file: file.clone(), gos: vec![None; n], comps: vec![None; n], owner: vec![None; n] };
    let g = Gc::new(build(v, &cx));
    ASSETS.with(|c| c.borrow_mut().insert(key, g.clone().into_any()));
    Some((name, g))
}

/// `Resources.Load<T>(path)` of a ScriptableObject. `field` = a serialized field only a T has ("" = any).
pub fn resources_load<T: 'static>(path: &str, field: &str, build: fn(&Value, &LoadCtx) -> T) -> Option<Gc<T>> {
    assets::resources_find(path).into_iter().find_map(|e| asset(e, field, build)).map(|x| x.1)
}

/// `Resources.LoadAll<T>(folder)` with each asset's name.
pub fn resources_load_all<T: 'static>(folder: &str, field: &str, build: fn(&Value, &LoadCtx) -> T) -> Vec<(String, Gc<T>)> {
    let key = folder.to_ascii_lowercase();
    let list = FOLDERS.with(|f| f.borrow().get(&key).cloned()).unwrap_or_else(|| {
        let pre = format!("/resources/{key}/");
        let v: Vec<u32> = assets::pack()
            .map(|p| p.entries.iter().enumerate().filter(|(_, e)| e.path.to_ascii_lowercase().contains(&pre)).map(|(i, _)| i as u32).collect())
            .unwrap_or_default();
        let v = Rc::new(v);
        FOLDERS.with(|f| f.borrow_mut().insert(key.clone(), v.clone()));
        v
    });
    list.iter()
        .filter(|&&e| assets::entry_kind(e) == assets::KIND_OBJECTS)
        .filter_map(|&e| asset(e, field, build))
        .collect()
}

/// `Resources.Load<Material>(path)`.
pub fn resources_material(path: &str) -> Option<Gc<Material>> {
    assets::resources_find(path).into_iter().find_map(|e| assets::material(ObjRef { entry: e, obj: 0 }))
}

/// An int[] field. Unity writes it as one hex string (8 digits per element, little-endian); the converter
/// keeps that text (it looks like a number to it).
pub fn ld_int_array(v: &Value) -> Vec<i32> {
    if !v.seq().is_empty() { return v.seq().iter().map(|e| e.i32()).collect(); }
    let s = v.str();
    if s.len() % 8 != 0 { return Vec::new(); }
    (0..s.len() / 8)
        .filter_map(|i| s.get(i * 8..i * 8 + 8).and_then(|h| u32::from_str_radix(h, 16).ok()).map(|x| x.swap_bytes() as i32))
        .collect()
}

// ================================================================ on-screen button names

/// Replaces the keyboard / mouse names in the game's texts with the GamePad controls (PORTING.md table).
pub fn wiiu_text(text: &str) -> String {
    // Touch controllers (host/vr/vr_app.c).
    const MAP: [(&str, &str); 8] = [
        ("Shake Flashlight [Right Click]", "Shake the Right Controller"),
        ("Shake Flashlight [Mouse 2]", "Shake the Right Controller"),
        ("Hold Shift", "Hold Left Grip"),
        ("[Right Click]", "[Left Trigger]"),
        ("[Mouse 2]", "[Left Trigger]"),
        ("Press X to use", "Pull Left Trigger to use"),
        ("Invert Mouse", "Recentre View"),
        ("Mouse Sensitivity", "VR Options"),
    ];
    let mut s = text.to_string();
    for (a, b) in MAP { if s.contains(a) { s = s.replace(a, b); } }
    s
}
