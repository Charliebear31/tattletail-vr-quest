//! TrueType -> SDF font atlas in the engine's `.jgf` format (core/src/engine/ui/font.rs), for the legacy
//! UnityEngine.UI.Text components (Unity rasterises the .ttf at run time; the port cannot).

const POINT: f32 = 64.0; // atlas pixels per em
const PAD: i32 = 6;
const GRADIENT: f32 = PAD as f32 + 1.0; // TMP GradientScale
const ATLAS_W: usize = 1024;

struct Ttf<'a>(&'a [u8]);

impl<'a> Ttf<'a> {
    fn u8(&self, o: usize) -> u32 { self.0.get(o).copied().unwrap_or(0) as u32 }
    fn u16(&self, o: usize) -> u32 { (self.u8(o) << 8) | self.u8(o + 1) }
    fn i16(&self, o: usize) -> i32 { self.u16(o) as u16 as i16 as i32 }
    fn u32(&self, o: usize) -> u32 { (self.u16(o) << 16) | self.u16(o + 2) }
    fn table(&self, tag: &[u8; 4]) -> Option<usize> {
        (0..self.u16(4) as usize).map(|i| 12 + i * 16).find(|&r| self.0.get(r..r + 4) == Some(&tag[..])).map(|r| self.u32(r + 8) as usize)
    }

    /// Glyph index of a code point (cmap format 4, the BMP table every one of these fonts has).
    fn glyph_index(&self, c: u32) -> Option<u32> {
        let cmap = self.table(b"cmap")?;
        for i in 0..self.u16(cmap + 2) as usize {
            let t = cmap + self.u32(cmap + 4 + i * 8 + 4) as usize;
            if self.u16(t) != 4 { continue; }
            let n = self.u16(t + 6) as usize / 2;
            for s in 0..n {
                let end = self.u16(t + 14 + s * 2);
                let start = self.u16(t + 16 + n * 2 + s * 2);
                if c < start || c > end { continue; }
                let delta = self.u16(t + 16 + n * 4 + s * 2);
                let ro_at = t + 16 + n * 6 + s * 2;
                let ro = self.u16(ro_at) as usize;
                let g = if ro == 0 {
                    (c + delta) & 0xffff
                } else {
                    let g = self.u16(ro_at + ro + (c - start) as usize * 2);
                    if g == 0 { 0 } else { (g + delta) & 0xffff }
                };
                return if g == 0 { None } else { Some(g) };
            }
        }
        None
    }

    /// The glyph's outline as line segments in font units (quadratic curves flattened).
    fn outline(&self, g: u32, dx: f32, dy: f32, depth: u32, out: &mut Vec<[f32; 4]>) -> Option<()> {
        let (head, loca, glyf) = (self.table(b"head")?, self.table(b"loca")?, self.table(b"glyf")?);
        let long = self.u16(head + 50) == 1;
        let at = |i: u32| if long { self.u32(loca + i as usize * 4) } else { self.u16(loca + i as usize * 2) * 2 };
        let (a, b) = (at(g), at(g + 1));
        if b <= a { return Some(()); }
        let o = glyf + a as usize;
        let nc = self.i16(o);
        if nc < 0 {
            if depth > 4 { return Some(()); }
            let mut p = o + 10;
            loop {
                let flags = self.u16(p);
                let sub = self.u16(p + 2);
                p += 4;
                let (x, y) = if flags & 1 != 0 {
                    let v = (self.i16(p), self.i16(p + 2));
                    p += 4;
                    v
                } else {
                    let v = (self.u8(p) as u8 as i8 as i32, self.u8(p + 1) as u8 as i8 as i32);
                    p += 2;
                    v
                };
                if flags & 8 != 0 { p += 2 } else if flags & 64 != 0 { p += 4 } else if flags & 128 != 0 { p += 8 }
                let (x, y) = if flags & 2 != 0 { (x as f32, y as f32) } else { (0.0, 0.0) };
                self.outline(sub, dx + x, dy + y, depth + 1, out);
                if flags & 32 == 0 { break; }
            }
            return Some(());
        }
        let nc = nc as usize;
        let ends: Vec<usize> = (0..nc).map(|i| self.u16(o + 10 + i * 2) as usize).collect();
        let n = ends.last().map(|e| e + 1).unwrap_or(0);
        let mut p = o + 10 + nc * 2;
        p += 2 + self.u16(p) as usize; // instructions
        let mut flags = Vec::with_capacity(n);
        while flags.len() < n {
            let f = self.u8(p);
            p += 1;
            flags.push(f);
            if f & 8 != 0 {
                for _ in 0..self.u8(p) { flags.push(f); }
                p += 1;
            }
        }
        let mut coords = |short: u32, same: u32| -> Vec<i32> {
            let mut v = 0;
            flags.iter().take(n).map(|f| {
                if f & short != 0 {
                    let d = self.u8(p) as i32;
                    p += 1;
                    v += if f & same != 0 { d } else { -d };
                } else if f & same == 0 {
                    v += self.i16(p);
                    p += 2;
                }
                v
            }).collect()
        };
        let xs = coords(2, 16);
        let ys = coords(4, 32);
        let mut first = 0;
        for end in ends {
            let pts: Vec<(f32, f32, bool)> = (first..=end.min(n.saturating_sub(1))).map(|i| (xs[i] as f32 + dx, ys[i] as f32 + dy, flags[i] & 1 != 0)).collect();
            first = end + 1;
            contour(&pts, out);
        }
        Some(())
    }
}

fn contour(pts: &[(f32, f32, bool)], out: &mut Vec<[f32; 4]>) {
    if pts.len() < 2 { return; }
    // Insert the implied on-curve points between consecutive control points, then start on a curve point.
    let mut full = Vec::new();
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        full.push(a);
        if !a.2 && !b.2 { full.push(((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5, true)); }
    }
    let Some(s) = full.iter().position(|p| p.2) else { return };
    full.rotate_left(s);
    full.push(full[0]);
    let mut i = 0;
    while i + 1 < full.len() {
        let (a, b) = (full[i], full[i + 1]);
        if b.2 {
            out.push([a.0, a.1, b.0, b.1]);
            i += 1;
        } else {
            let c = full[i + 2];
            let mut prev = (a.0, a.1);
            for k in 1..=8 {
                let t = k as f32 / 8.0;
                let u = 1.0 - t;
                let q = (u * u * a.0 + 2.0 * u * t * b.0 + t * t * c.0, u * u * a.1 + 2.0 * u * t * b.1 + t * t * c.1);
                out.push([prev.0, prev.1, q.0, q.1]);
                prev = q;
            }
            i += 2;
        }
    }
}

/// Signed distance (positive inside, non-zero winding) from (x, y) to the outline.
fn distance(segs: &[[f32; 4]], x: f32, y: f32) -> f32 {
    let (mut best, mut wind) = (f32::MAX, 0);
    for s in segs {
        let (ax, ay, bx, by) = (s[0], s[1], s[2], s[3]);
        let (ex, ey) = (bx - ax, by - ay);
        let len = ex * ex + ey * ey;
        let t = if len > 0.0 { (((x - ax) * ex + (y - ay) * ey) / len).clamp(0.0, 1.0) } else { 0.0 };
        let (px, py) = (ax + ex * t - x, ay + ey * t - y);
        best = best.min(px * px + py * py);
        let side = ex * (y - ay) - ey * (x - ax);
        if ay <= y && by > y && side > 0.0 { wind += 1; }
        if ay > y && by <= y && side < 0.0 { wind -= 1; }
    }
    if wind != 0 { best.sqrt() } else { -best.sqrt() }
}

struct G {
    c: u32,
    w: i32,
    h: i32,
    x0: i32,
    y1: i32,
    advance: f32,
    segs: Vec<[f32; 4]>,
}

pub fn bake(name: &str, data: &[u8]) -> Option<Vec<u8>> {
    let f = Ttf(data);
    let (head, hhea, hmtx) = (f.table(b"head")?, f.table(b"hhea")?, f.table(b"hmtx")?);
    let s = POINT / f.u16(head + 18).max(1) as f32;
    let metrics = f.u16(hhea + 34).max(1);
    let (asc, desc, gap) = (f.i16(hhea + 4) as f32 * s, f.i16(hhea + 6) as f32 * s, f.i16(hhea + 8) as f32 * s);
    let mut glyphs = Vec::new();
    for c in (32..127).chain(160..256).chain([0x2018, 0x2019, 0x201C, 0x201D, 0x2026]) {
        let Some(gi) = f.glyph_index(c) else { continue };
        let advance = f.u16(hmtx + gi.min(metrics - 1) as usize * 4) as f32 * s;
        let mut segs = Vec::new();
        f.outline(gi, 0.0, 0.0, 0, &mut segs);
        for q in segs.iter_mut() { for v in q.iter_mut() { *v *= s; } }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for q in &segs {
            for p in [(q[0], q[1]), (q[2], q[3])] { x0 = x0.min(p.0); y0 = y0.min(p.1); x1 = x1.max(p.0); y1 = y1.max(p.1); }
        }
        let (x0, y0, x1, y1) = if segs.is_empty() { (0, 0, 0, 0) } else { (x0.floor() as i32, y0.floor() as i32, x1.ceil() as i32, y1.ceil() as i32) };
        glyphs.push(G { c, w: x1 - x0, h: y1 - y0, x0, y1, advance, segs });
    }
    // Shelf packing, top-down.
    let (mut x, mut y, mut row) = (1usize, 1usize, 0usize);
    let mut at = Vec::new();
    for g in &glyphs {
        let (w, h) = ((g.w + 2 * PAD) as usize, (g.h + 2 * PAD) as usize);
        if x + w + 1 > ATLAS_W { x = 1; y += row + 1; row = 0; }
        at.push((x, y));
        x += w + 1;
        row = row.max(h);
    }
    let height = (y + row + 1).next_power_of_two();
    let mut img = vec![0u8; ATLAS_W * height];
    for (g, &(ox, oy)) in glyphs.iter().zip(&at) {
        if g.segs.is_empty() { continue; }
        for py in 0..(g.h + 2 * PAD) {
            for px in 0..(g.w + 2 * PAD) {
                let fx = (g.x0 - PAD + px) as f32 + 0.5;
                let fy = (g.y1 + PAD - py) as f32 - 0.5;
                let v = (0.5 + distance(&g.segs, fx, fy) / GRADIENT).clamp(0.0, 1.0);
                img[(oy + py as usize) * ATLAS_W + ox + px as usize] = (v * 255.0).round() as u8;
            }
        }
    }
    let mut o = Vec::new();
    let fl = |o: &mut Vec<u8>, v: f32| o.extend_from_slice(&v.to_le_bytes());
    let u = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_le_bytes());
    o.extend_from_slice(b"JGF1");
    u(&mut o, name.len() as u32);
    o.extend_from_slice(name.as_bytes());
    let space = glyphs.iter().find(|g| g.c == 32).map(|g| g.advance).unwrap_or(POINT * 0.5);
    // FaceInfo (17): size, scale, line height, ascent, cap, mean, baseline, descent, super/sub script,
    // underline, strikethrough, tab width.
    for v in [POINT, 1.0, asc - desc + gap, asc, POINT * 0.7, POINT * 0.5, 0.0, desc, asc, 0.5, desc, 0.5, desc * 0.5, 3.0, POINT * 0.3, 3.0, space] { fl(&mut o, v); }
    // normal style, normal spacing, bold style, bold spacing, italic style, tab size.
    for v in [0.0, 0.0, 0.75, 7.0, 35.0, 10.0] { fl(&mut o, v); }
    u(&mut o, 1); // SDF
    // gradient scale, weight normal/bold, scale ratio, sharpness, dilate, outline width/softness, colour, padding.
    for v in [GRADIENT, 0.0, 0.75, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0] { fl(&mut o, v); }
    u(&mut o, glyphs.len() as u32);
    for (g, &(ox, oy)) in glyphs.iter().zip(&at) {
        u(&mut o, g.c);
        let ry = height as f32 - (oy as f32 + (g.h + 2 * PAD) as f32) + PAD as f32;
        // width, height, bearing x/y, advance, rect x/y/w/h (y from the bottom), scale.
        for v in [g.w as f32, g.h as f32, g.x0 as f32, g.y1 as f32, g.advance, ox as f32 + PAD as f32, ry, g.w as f32, g.h as f32, 1.0] { fl(&mut o, v); }
    }
    u(&mut o, 0); // kerning pairs
    u(&mut o, ATLAS_W as u32);
    u(&mut o, height as u32);
    u(&mut o, 0); // alpha8
    fl(&mut o, PAD as f32);
    for r in (0..height).rev() { o.extend_from_slice(&img[r * ATLAS_W..(r + 1) * ATLAS_W]); }
    Some(o)
}
