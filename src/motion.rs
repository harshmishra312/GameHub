//! Small movements of buttons, switches and lists. Each one plays once and stops, or runs only while something is going on.
use crate::fx::{CYAN, PINK, VIOLET, clock, dice, ease, smooth};
use crate::sound::Sound;
use crate::ui::{ACCENT, BG, GOOD, CARD, DIM, HOVER, TEXT, WARM};
use eframe::egui::*;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};

/// What can be switched off on its own in Settings.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part { Lights, Party, Live, Play, Metal, Mouse, Pages, Level, Banner }
static ON: AtomicU16 = AtomicU16::new(u16::MAX);
/// How far the metal reaches, from 0 to 1 as the bits of an f32, whether switches go without their streak, and buttons without the metal.
static REACH: AtomicU32 = AtomicU32::new(0.35f32.to_bits());
static PLAIN: AtomicBool = AtomicBool::new(false);
static BARE: AtomicBool = AtomicBool::new(false);
pub fn set(s: &crate::config::Settings) {
    let e = &s.effects;
    let bits = [e.lights, e.party, e.live, e.play, e.metal, e.mouse, e.pages, e.level, e.banner].iter().enumerate().map(|(i, b)| (*b as u16) << i).sum::<u16>() | 1 << 15;
    ON.store(if s.motion { bits } else { 0 }, Ordering::Relaxed);
    REACH.store((e.reach / 100.0).clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    PLAIN.store(s.monkey.plain, Ordering::Relaxed);
    BARE.store(s.monkey.bare, Ordering::Relaxed);
}
/// "All animations" in Settings.
pub fn on() -> bool { ON.load(Ordering::Relaxed) != 0 }
pub fn is(p: Part) -> bool { ON.load(Ordering::Relaxed) >> p as u16 & 1 == 1 }

/// The one place where these movements ask for their next picture.
fn again(ctx: &Context) { ctx.request_repaint() }
/// For things that move as long as some work lasts: half the pictures, and few while another window is in front.
pub fn working(ctx: &Context) { ctx.request_repaint_after(std::time::Duration::from_millis(if near(ctx) { 33 } else { 250 })) }
fn near(ctx: &Context) -> bool { ctx.input(|i| i.focused) || std::env::var_os("GAMEHUB_MOVE").is_some() }
fn time(ctx: &Context) -> f64 { ctx.input(|i| i.time) }

/// Follows `to` like something on a spring; gives the place and the speed. Asks for pictures only until it rests.
fn chase(ctx: &Context, id: Id, to: f32, stiff: f32, damp: f32) -> (f32, f32) {
    let now = time(ctx);
    let (mut x, mut v, last) = ctx.data(|d| d.get_temp::<(f32, f32, f64)>(id)).unwrap_or((to, 0.0, now));
    if !on() { (x, v) = (to, 0.0) }
    let dt = (now - last).clamp(0.0, 0.034) as f32 / 6.0;
    for _ in 0..6 {
        v += ((to - x) * stiff - v * damp) * dt;
        x += v * dt;
    }
    if (to - x).abs() < 0.004 && v.abs() < 0.05 { (x, v) = (to, 0.0) } else { again(ctx) }
    ctx.data_mut(|d| d.insert_temp(id, (x, v, now)));
    (x, v)
}
/// Seconds since something that is drawn every time came into view.
pub fn opened(ctx: &Context, id: Id) -> f32 {
    let (now, pass) = (time(ctx), ctx.cumulative_pass_nr());
    let at = ctx.data(|d| d.get_temp::<(f64, u64)>(id)).filter(|x| pass - x.1 <= 1).map_or(now, |x| x.0);
    ctx.data_mut(|d| d.insert_temp(id, (at, pass)));
    (now - at) as f32
}
/// Seconds since this was shown for the very first time.
pub fn first(ctx: &Context, id: Id) -> f32 {
    let now = time(ctx);
    (now - ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now))) as f32
}

/// Around a rounded box, clockwise from the top left: the point, the way out, and how far along it is.
fn outline(r: Rect, q: f32, edge: usize, corner: usize) -> Vec<(Pos2, Vec2, f32)> {
    let (w, h, arc) = (r.width() - 2.0 * q, r.height() - 2.0 * q, q * std::f32::consts::FRAC_PI_2);
    let mut v = Vec::with_capacity(4 * (edge + corner));
    let mut s = 0.0;
    for (i, (c, len)) in [(pos2(r.right() - q, r.top() + q), w), (pos2(r.right() - q, r.bottom() - q), h), (pos2(r.left() + q, r.bottom() - q), w), (pos2(r.left() + q, r.top() + q), h)].into_iter().enumerate() {
        let a = (i as f32 - 1.0) * std::f32::consts::FRAC_PI_2;
        let (out, go) = (Vec2::angled(a), Vec2::angled(a + std::f32::consts::FRAC_PI_2));
        if len > 0.5 {
            for k in 0..edge {
                let f = k as f32 / edge as f32;
                v.push((c + out * q - go * len * (1.0 - f), out, s + len * f));
            }
            s += len;
        }
        for k in 0..corner {
            let f = k as f32 / corner as f32;
            let n = Vec2::angled(a + f * std::f32::consts::FRAC_PI_2);
            v.push((c + n * q, n, s + arc * f));
        }
        s += arc;
    }
    v
}
/// A closed band along such an outline. `at` gives each point's offsets and colours from the inside out.
/// In a `r`, whatever lies deeper than the corners are round meets in the corner instead of folding over.
fn band<const K: usize>(p: &Painter, v: &[(Pos2, Vec2, f32)], r: Option<Rect>, at: impl Fn(usize) -> [(f32, Color32); K]) {
    let mut m = Mesh::default();
    for (i, (q, n, _)) in v.iter().enumerate() { for (o, c) in at(i) {
        let z = *q + *n * o;
        m.colored_vertex(match r { Some(r) if o < 0.0 => { let s = r.shrink((-o).min(r.size().min_elem() * 0.5)); z.clamp(s.min, s.max) } _ => z }, c);
    } }
    let (n, k) = (v.len() as u32, K as u32);
    for i in 0..n {
        let j = (i + 1) % n;
        for a in 0..k - 1 {
            m.add_triangle(i * k + a, i * k + a + 1, j * k + a);
            m.add_triangle(i * k + a + 1, j * k + a, j * k + a + 1);
        }
    }
    p.add(m);
}

/// A rim of liquid metal around a button. Near the mouse it swells and is drawn towards it; then it springs back.
pub fn metal(ui: &Ui, id: Id, r: Rect, round: f32) {
    if !BARE.load(Ordering::Relaxed) { metal_by(ui, id, r, round, f32::from_bits(REACH.load(Ordering::Relaxed))) }
}
fn metal_by(ui: &Ui, id: Id, r: Rect, round: f32, far: f32) {
    let ctx = ui.ctx();
    let id = id.with("metal");
    let mouse = ctx.input(|i| i.pointer.latest_pos()).filter(|_| is(Part::Metal));
    let near = mouse.map_or(0.0, |m| smooth(1.5 - r.distance_to_pos(m) / 35.0));
    let (pull, _) = chase(ctx, id, near, 260.0, 15.0);
    // It lets go from where it was last held.
    let tip = match mouse.filter(|_| near > 0.0) {
        Some(m) => { ctx.data_mut(|d| d.insert_temp(id.with("tip"), m)); m }
        None => ctx.data(|d| d.get_temp(id.with("tip"))).unwrap_or(r.center()),
    };
    let t = clock(ctx, Part::Metal);
    let lean = (tip - r.center()).x * 0.012 * pull;
    let mut v = outline(r, round, 14, 12);
    let held: Vec<f32> = v.iter_mut().map(|(q, n, _)| {
        let d = tip - *q;
        let g = (-d.length_sq() / 900.0).exp() * pull;
        // With the mouse on the button the rim swells outwards; it is never pressed in.
        let out = smooth(d.dot(*n) / 6.0);
        *q += d.normalized() * d.length().min(9.0) * g * out * far + *n * (4.5 - 2.0 * out) * g * far;
        g
    }).collect();
    band(ui.painter(), &v, None, |i| {
        let a = v[i].1.angle();
        let f = 2.0 * a + 0.35 * t + lean * 4.0;
        let bright = (0.5 + 0.34 * f.sin() + 0.2 * (2.5 * f + 1.0).sin() + 0.35 * held[i].max(0.0)).clamp(0.0, 1.0).powf(0.85);
        let steel = Color32::from_rgb(74, 80, 112).lerp_to_gamma(Color32::from_rgb(248, 249, 255), bright);
        // A trace of colour where light turns to dark, as on real chrome.
        let hue = (1.5 * f + 0.8).sin();
        let c = steel.lerp_to_gamma(if hue > 0.0 { WARM } else { CYAN }, 0.30 * hue.abs().powi(6));
        let w = 1.15 * (1.0 + 1.3 * held[i].max(0.0) * (0.3 + 0.7 * far));
        [(-w - 0.8, Color32::TRANSPARENT), (-w, c), (w, c), (w + 0.8, Color32::TRANSPARENT)]
    });
}
/// A light that runs around a box while work goes on inside.
pub fn beam(p: &Painter, r: Rect, round: f32) {
    if !on() { return }
    working(p.ctx());
    let t = (time(p.ctx()) % 3600.0) as f32;
    let v = outline(r, round, 40, 8);
    let all = 2.0 * (r.width() + r.height()) - (8.0 - std::f32::consts::TAU) * round;
    let head = (t * 0.24).fract() * all;
    band(p, &v, Some(r), |i| {
        let back = (head - v[i].2).rem_euclid(all) / all;
        let a = (1.0 - back / 0.34).max(0.0).powi(2);
        let c = CYAN.lerp_to_gamma(VIOLET, (back / 0.14).min(1.0)).lerp_to_gamma(PINK, ((back - 0.14) / 0.16).clamp(0.0, 1.0));
        [(-22.0, Color32::TRANSPARENT), (-3.0, c.gamma_multiply(0.2 * a)), (-1.4, c.gamma_multiply(a)), (0.2, c.gamma_multiply(a)), (1.0, Color32::TRANSPARENT)]
    });
}
/// Light that comes in from all edges of a box, stronger here and weaker there.
pub fn edge_glow(p: &Painter, r: Rect, round: f32, reach: f32, cols: [Color32; 2], a: f32, t: f32) {
    let v = outline(r, round, 12, 5);
    band(p, &v, Some(r), |i| {
        let s = v[i].2 / 46.0;
        let k = a * (0.62 + 0.38 * (s + 2.1 * t).sin() * (0.6 * s - 1.3 * t).cos());
        let c = cols[0].lerp_to_gamma(cols[1], 0.5 + 0.5 * (0.7 * s - t).sin()).gamma_multiply(k);
        [(-reach, Color32::TRANSPARENT), (-reach * 0.4, c.gamma_multiply(0.22)), (-0.6, c), (0.4, Color32::TRANSPARENT)]
    });
}

/// How long the sweep after Play lasts.
pub const SWEEP: f32 = 1.5;
fn front(r: Rect, from: Pos2, u: f32) -> f32 {
    let far = [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()].iter().map(|q| q.distance(from)).fold(0.0, f32::max);
    (far + 70.0) * (1.0 - (1.0 - (u / 0.85).min(1.0)).powi(2))
}
/// Play was clicked `u` seconds ago: a wave of warm light runs out from the button, and the edges glow on for a moment.
pub fn sweep(p: &Painter, r: Rect, round: f32, from: Pos2, u: f32, tint: Color32) {
    if !(0.0..SWEEP).contains(&u) { return }
    again(p.ctx());
    let big = (r.width() / 320.0).clamp(1.0, 2.4);
    let (at, a) = (front(r, from, u), 1.0 - smooth((u - 0.5) / 0.4));
    if a > 0.0 {
        let hot = WARM.lerp_to_gamma(Color32::WHITE, 0.65);
        let rings = [(-120.0 * big, Color32::TRANSPARENT), (-46.0 * big, tint.gamma_multiply(0.30 * a)), (-16.0 * big, PINK.lerp_to_gamma(WARM, 0.55).gamma_multiply(0.55 * a)), (-3.0 * big, hot.gamma_multiply(0.85 * a)), (4.0 * big, WARM.gamma_multiply(0.45 * a)), (20.0 * big, Color32::TRANSPARENT)];
        let shade = |x: f32| {
            let j = rings.iter().position(|q| q.0 >= x).unwrap_or(rings.len() - 1).max(1);
            let (p, q) = (rings[j - 1], rings[j]);
            p.1.lerp_to_gamma(q.1, ((x - p.0) / (q.0 - p.0)).clamp(0.0, 1.0))
        };
        // Every ray ends on the rounded edge, so nothing spills over the corners.
        let v = outline(r, round, (r.width().max(r.height()) / 18.0).clamp(10.0, 60.0) as usize, 8);
        let (n, k) = (v.len() as u32, rings.len() as u32 + 1);
        let mut m = Mesh::default();
        for (q, ..) in &v {
            let d = *q - from;
            let (len, way) = (d.length(), d.normalized());
            // Not a perfect circle, so it looks poured and not drawn.
            let mid = at * (1.0 + 0.045 * (3.0 * way.angle() + 5.0 * u).sin());
            for (o, _) in rings {
                let s = (mid + o).clamp(0.0, len - 0.6);
                m.colored_vertex(from + way * s, shade(s - mid));
            }
            m.colored_vertex(from + way * ((mid + 20.0 * big).clamp(0.0, len - 0.6) + 1.0), Color32::TRANSPARENT);
        }
        for i in 0..n { for j in 0..k - 1 {
            let (x, y) = (i * k + j, (i + 1) % n * k + j);
            m.add_triangle(x, x + 1, y);
            m.add_triangle(x + 1, y, y + 1);
        } }
        p.add(m);
    }
    let glow = smooth((u - 0.25) / 0.35) * (1.0 - smooth((u - 0.8) / 0.7));
    if glow > 0.0 { edge_glow(p, r, round, 30.0 * big.sqrt(), [WARM, tint], 0.9 * glow, 1.5 * u) }
}
/// A picture that bends where that wave is passing.
pub fn bent(p: &Painter, tex: TextureId, pic: Rect, r: Rect, from: Pos2, u: f32) {
    let big = (r.width() / 320.0).clamp(1.0, 2.0);
    let (at, a) = (front(r, from, u), 1.0 - smooth((u - 0.5) / 0.4));
    const N: u32 = 12;
    let mut m = Mesh::with_texture(tex);
    for y in 0..=N { for x in 0..=N {
        let uv = pos2(x as f32 / N as f32, y as f32 / N as f32);
        let q = pic.lerp_inside(uv.to_vec2());
        let d = q - from;
        let g = (-((d.length() - at) / (22.0 * big)).powi(2)).exp() * a;
        m.vertices.push(epaint::Vertex { pos: q + d.normalized() * 9.0 * big * g, uv, color: Color32::WHITE });
    } }
    for y in 0..N { for x in 0..N {
        let i = y * (N + 1) + x;
        m.add_triangle(i, i + 1, i + N + 1);
        m.add_triangle(i + 1, i + N + 1, i + N + 2);
    } }
    p.add(m);
}

/// The corners of the large picture, which lies just inside its frame of 20.
const ROUND: f32 = 19.25;
/// How much of its size a dot may have so that it stays inside the rounded outline; 0 when it has no room.
fn room(r: Rect, c: Pos2, s: Vec2, k: f32) -> f32 {
    let inner = r.shrink(ROUND);
    let out = vec2(if c.x < r.center().x { -0.5 } else { 0.5 }, if c.y < r.center().y { -0.5 } else { 0.5 }) * s;
    let fits = |k: f32| inner.distance_to_pos(c + out * k) <= ROUND + 0.01;
    (0..12).map(|i| k * (1.0 - i as f32 / 12.0)).find(|k| fits(*k)).unwrap_or(0.0)
}
/// How far each point of the picture is off and how fast it moves, where the mouse was, and when.
type Liquid = (Vec<(Vec2, Vec2)>, Option<Pos2>, f64);
/// A large picture. `age` is how long it is there: first it is a field of dots that grow together.
/// After that, if it `moves`, the mouse drags it along like something liquid, and it wobbles back into place.
pub fn picture(ui: &Ui, id: Id, r: Rect, tex: TextureId, uv: Rect, age: f32, moves: bool) {
    let moves = moves && is(Part::Mouse);
    let p = ui.painter();
    let whole = |a: f32| epaint::RectShape::filled(r, ROUND, Color32::WHITE.gamma_multiply(a)).with_texture(tex, uv);
    let quad = |m: &mut Mesh, q: Rect, c: Color32| {
        let at = |v: Pos2| uv.lerp_inside((v - r.min) / r.size());
        m.add_rect_with_uv(q, Rect::from_min_max(at(q.min), at(q.max)), c);
    };
    // The dots run 1.7 times as fast as the times written below.
    let age = age * 1.7;
    let id = id.with("liquid");
    if age < DOTS {
        again(ui.ctx());
        // The same picture was on the page before; what the mouse did to it there must not come along.
        ui.ctx().data_mut(|d| d.remove_temp::<Liquid>(id));
        let n = (r.size() / 15.0).round().max(Vec2::splat(1.0));
        let s = r.size() / n;
        let mut m = Mesh::with_texture(tex);
        for y in 0..n.y as i64 { for x in 0..n.x as i64 {
            let c = r.min + s * vec2(x as f32 + 0.5, y as f32 + 0.5);
            let d = 0.16 + 0.3 * x as f32 / n.x + 0.16 * dice(x, y);
            let k = room(r, c, s, 0.24 + 0.76 * smooth((age - d) / 0.26));
            if k <= 0.0 { continue }
            quad(&mut m, Rect::from_center_size(c, s * k), Color32::WHITE.gamma_multiply(ease((age - 0.5 * d + 0.06) / 0.14)));
        } }
        p.add(whole(smooth((age - 0.62) / (DOTS - 0.64))));
        p.add(m);
        return
    }
    p.add(whole(1.0));
    const X: usize = 36;
    const Y: usize = 10;
    // The rounded ends stand still; the sheet between them is held at its edges.
    let q = r.shrink2(vec2(20.0, 0.0));
    let (ctx, now) = (ui.ctx(), time(ui.ctx()));
    let (mut v, was, last) = ctx.data_mut(|d| d.remove_temp::<Liquid>(id)).unwrap_or((vec![], None, now));
    let mouse = ctx.input(|i| i.pointer.latest_pos()).filter(|_| moves && ui.rect_contains_pointer(r));
    let push = match (mouse, was) { (Some(a), Some(b)) => { let d = a - b; d.normalized() * d.length().min(60.0) }, _ => Vec2::ZERO };
    if v.is_empty() && push != Vec2::ZERO { v = vec![(Vec2::ZERO, Vec2::ZERO); (X + 1) * (Y + 1)] }
    if !moves { v.clear() }
    if !v.is_empty() {
        let dt = (now - last).clamp(0.0, 0.034) as f32 / 4.0;
        let mut rest = push == Vec2::ZERO;
        let mut m = Mesh::with_texture(tex);
        for (i, (o, w)) in v.iter_mut().enumerate() {
            let at = vec2((i % (X + 1)) as f32 / X as f32, (i / (X + 1)) as f32 / Y as f32);
            let c = q.lerp_inside(at);
            if let Some(m) = mouse { *o += push * 0.6 * (-(c - m).length_sq() / 5200.0).exp() }
            *o = o.normalized() * o.length().min(36.0);
            for _ in 0..4 {
                *w += (*o * -170.0 - *w * 9.0) * dt;
                *o += *w * dt;
            }
            rest &= o.length() < 0.3 && w.length() < 5.0;
            let edge = (c.x - q.left()).min(q.right() - c.x).min(c.y - q.top()).min(q.bottom() - c.y);
            m.vertices.push(epaint::Vertex { pos: c + *o * smooth(edge / 70.0), uv: uv.lerp_inside((c - r.min) / r.size()), color: Color32::WHITE });
        }
        for y in 0..Y { for x in 0..X {
            let i = (y * (X + 1) + x) as u32;
            m.add_triangle(i, i + 1, i + X as u32 + 1);
            m.add_triangle(i + 1, i + X as u32 + 1, i + X as u32 + 2);
        } }
        if rest { v.clear() } else { p.add(m); again(ctx) }
    }
    ctx.data_mut(|d| d.insert_temp(id, (v, mouse, now)));
}
/// How long the dots take.
pub const DOTS: f32 = 0.95;
/// A faint net of lines that is drawn towards the mouse.
pub fn grid(ui: &Ui, p: &Painter, r: Rect, id: Id) {
    let ctx = ui.ctx();
    let mouse = ctx.input(|i| i.pointer.latest_pos()).filter(|_| is(Part::Mouse) && ui.rect_contains_pointer(r));
    let (k, _) = chase(ctx, id, mouse.is_some() as u8 as f32, 130.0, 11.0);
    let tip = match mouse {
        Some(m) => { ctx.data_mut(|d| d.insert_temp(id.with("tip"), m)); m }
        None => ctx.data(|d| d.get_temp(id.with("tip"))).unwrap_or(r.center()),
    };
    let st = Stroke::new(1.0, HOVER.gamma_multiply(0.55));
    let bend = |q: Pos2| { let d = tip - q; q + d * 0.5 * k * (-d.length_sq() / 6400.0).exp() };
    let gap = 24.0;
    let line = |a: Pos2, b: Pos2, near: bool| if near && k != 0.0 {
        let n = ((b - a).length() / 12.0).ceil() as usize;
        p.add(Shape::line((0..=n).map(|i| bend(a.lerp(b, i as f32 / n as f32))).collect(), st));
    } else { p.line_segment([a, b], st); };
    for i in 1..((r.width() - 2.0) / gap) as i32 { let x = r.left() + gap * i as f32; line(pos2(x, r.top() + 1.0), pos2(x, r.bottom() - 1.0), (x - tip.x).abs() < 230.0) }
    for i in 1..=((r.height() - 2.0) / gap) as i32 { let y = r.top() + gap * i as f32; line(pos2(r.left() + 1.0, y), pos2(r.right() - 1.0, y), true) }
}

/// The knob of a switch: long while it travels, flat for a moment when it hits the end.
pub fn knob(ctx: &Context, p: &Painter, id: Id, q: Rect, on: bool, r: f32, col: Color32) -> f32 {
    let (x, v) = chase(ctx, id.with("knob"), on as u8 as f32, 420.0, 23.0);
    let past = (x - 1.0).max(-x).max(0.0);
    let run = (v.abs() * 0.055).min(0.42) * (1.0 - (past * 12.0).min(1.0));
    let size = vec2(r * (1.0 + run - 2.6 * past), r * (1.0 - 0.45 * run + 1.3 * past));
    let (a, b) = (q.left() + q.height() / 2.0, q.right() - q.height() / 2.0);
    let side = if x > 0.5 { 1.0 } else { -1.0 };
    p.add(Shape::ellipse_filled(pos2(egui_lerp(a, b, x.clamp(0.0, 1.0)) + side * (r - size.x).max(0.0), q.center().y), size, col));
    x.clamp(0.0, 1.0)
}
fn egui_lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
/// A switch: a ring with a small knob that has air around it. Switched on, the knob draws a streak of light behind it.
pub fn switch(ctx: &Context, p: &Painter, id: Id, q: Rect, on: bool, col: Color32, hot: bool) { switch_as(ctx, p, id, q, on, col, hot, PLAIN.load(Ordering::Relaxed)) }
#[allow(clippy::too_many_arguments)]
fn switch_as(ctx: &Context, p: &Painter, id: Id, q: Rect, on: bool, col: Color32, hot: bool, plain: bool) {
    let k = ctx.animate_bool(id.with("fill"), on);
    let ring = DIM.gamma_multiply(if hot { 0.75 } else { 0.45 }).lerp_to_gamma(if hot { col.lerp_to_gamma(Color32::WHITE, 0.3) } else { col }, k);
    p.rect(q, q.height() / 2.0, BG.lerp_to_gamma(col, if plain { 0.0 } else { 0.14 * k }), Stroke::new(1.5, ring), StrokeKind::Inside);
    let streak = p.add(Shape::Noop);
    let x = knob(ctx, p, id, q, on, q.height() / 2.0 - 5.5, TEXT);
    let (a, b) = (q.left() + 7.0, egui_lerp(q.left(), q.right() - q.height(), x) + q.height() / 2.0);
    if x > 0.02 && !plain {
        // Thin and faint where it began, full at the knob.
        let (c, y) = (col.gamma_multiply((x * 3.0).min(1.0)), q.center().y);
        let mut m = Mesh::default();
        for (x, h, c) in [(a, 0.8, c.lerp_to_gamma(CYAN, 0.9).gamma_multiply(0.35)), (a + (b - a) * 0.45, 1.5, c.lerp_to_gamma(CYAN.gamma_multiply((x * 3.0).min(1.0)), 0.6)), (b, 1.9, c)] {
            for (dy, c) in [(-h - 0.8, Color32::TRANSPARENT), (-h, c), (h, c), (h + 0.8, Color32::TRANSPARENT)] { m.colored_vertex(pos2(x, y + dy), c) }
        }
        for s in [0u32, 4] { for i in s..s + 3 { m.add_triangle(i, i + 1, i + 4); m.add_triangle(i + 1, i + 4, i + 5) } }
        p.set(streak, m);
    }
}
fn flip(v: &mut bool) { *v = !*v; crate::sound::want(if *v { Sound::On } else { Sound::Off }); }
/// An on/off setting.
pub fn toggle(ui: &mut Ui, v: &mut bool, t: &str) -> Response {
    let g = ui.painter().layout_no_wrap(t.into(), FontId::proportional(14.5), TEXT);
    let (r, mut resp) = ui.allocate_exact_size(vec2(51.0 + g.size().x, 26.0), Sense::click());
    if resp.clicked() { flip(v); resp.mark_changed(); }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *v, t));
    if ui.is_rect_visible(r) {
        let hot = resp.hovered() || resp.has_focus();
        let q = Rect::from_min_size(pos2(r.left(), r.center().y - 10.5), vec2(40.0, 21.0));
        switch(ui.ctx(), ui.painter(), resp.id, q, *v, GOOD, hot);
        ui.painter().galley(pos2(q.right() + 10.0, r.center().y - g.size().y / 2.0), g, TEXT);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}
/// The part of a tick that is drawn when `k` goes from 0 to 1.
fn tick_line(p: &Painter, c: Pos2, s: f32, k: f32, st: Stroke) {
    if k <= 0.0 { return }
    let v = [c + vec2(-0.42, 0.02) * s, c + vec2(-0.1, 0.34) * s, c + vec2(0.46, -0.3) * s];
    let (a, b) = ((k / 0.36).min(1.0), ((k - 0.36) / 0.64).clamp(0.0, 1.0));
    let mut l = vec![v[0], v[0].lerp(v[1], a)];
    if b > 0.0 { l.push(v[1].lerp(v[2], b)) }
    p.add(Shape::line(l, st));
}
/// A box to tick in a list. Its tick is drawn in one stroke; a dash means some of what is inside.
pub fn tick(ui: &mut Ui, v: &mut bool, some: bool) -> Response {
    let (r, mut resp) = ui.allocate_exact_size(vec2(22.0, 20.0), Sense::click());
    if resp.clicked() { flip(v); resp.mark_changed(); }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *v, ""));
    if ui.is_rect_visible(r) {
        let q = Rect::from_center_size(pos2(r.left() + 9.0, r.center().y), Vec2::splat(18.0));
        let k = if on() { ui.ctx().animate_bool_with_time(resp.id, *v && !some, 0.22) } else { (*v && !some) as u8 as f32 };
        let fill = CARD.lerp_to_gamma(ACCENT, if some { 0.45 } else { (k * 2.5).min(1.0) });
        ui.painter().rect(q, 5.0, fill, Stroke::new(1.0, if resp.hovered() || resp.has_focus() { ACCENT } else { HOVER.lerp_to_gamma(ACCENT, k) }), StrokeKind::Inside);
        if some { ui.painter().line_segment([q.center() - vec2(4.0, 0.0), q.center() + vec2(4.0, 0.0)], Stroke::new(2.0, TEXT)); }
        tick_line(ui.painter(), q.center(), 11.5, k, Stroke::new(2.0, Color32::WHITE));
    }
    resp
}
/// Work that has just ended, `u` seconds ago: the ring closes, fills up and gets its tick.
pub fn done(p: &Painter, c: Pos2, r: f32, u: f32, col: Color32) {
    let u = if on() { u } else { 9.0 };
    if u < 1.1 { again(p.ctx()) }
    let (close, fill, draw) = (smooth(u / 0.4), smooth((u - 0.4) / 0.22), smooth((u - 0.62) / 0.3));
    p.circle_stroke(c, r, Stroke::new(r * 0.09, col.gamma_multiply(0.25)));
    let n = 44;
    let turn = -1.57 + 2.5 * close;
    p.add(Shape::line((0..=n).map(|i| c + Vec2::angled(turn + (0.2 + 0.8 * close) * std::f32::consts::TAU * i as f32 / n as f32) * r).collect(), Stroke::new(r * 0.11, col)));
    if fill >= 1.0 { p.circle_filled(c, r, col); } else if fill > 0.0 { band(p, &outline(Rect::from_center_size(c, Vec2::splat(2.0 * r)), r, 1, 12), None, |_| [(-r * fill, col), (0.0, col)]); }
    let w = (u - 0.62) / 0.45;
    if (0.0..1.0).contains(&w) { p.circle_stroke(c, r * (1.0 + 0.45 * ease(w)), Stroke::new(1.2, col.gamma_multiply(0.6 * (1.0 - w)))); }
    tick_line(p, c, r * 1.05, draw, Stroke::new(r * 0.17, BG));
}

/// What the dots of a waiting sign are busy with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Orb { Look, Work, Delete }
/// A little cloud of dots: a turning globe while looking, a whirl while working, drifting apart while deleting.
pub fn orb(ui: &mut Ui, kind: Orb) { let (r, _) = ui.allocate_exact_size(vec2(22.0, 20.0), Sense::hover()); orb_at(ui, r.center(), kind) }
pub fn orb_at(ui: &Ui, c: Pos2, kind: Orb) {
    if !ui.is_rect_visible(Rect::from_center_size(c, Vec2::splat(20.0))) { return }
    working(ui.ctx());
    let t = (time(ui.ctx()) % 3600.0) as f32;
    let mut m = Mesh::default();
    const N: usize = 34;
    for i in 0..N {
        let (f, g) = ((i as f32 + 0.5) / N as f32, i as f32 * 2.39996);
        let (q, a, s) = match kind {
            Orb::Look => {
                let (y, a) = (1.0 - 2.0 * f, g + 1.5 * t);
                let w = (1.0 - y * y).sqrt();
                let z = w * a.sin();
                (vec2(w * a.cos(), y + 0.22 * z) * 8.5, 0.25 + 0.75 * (0.5 + 0.5 * z), 0.75 + 0.35 * z)
            }
            Orb::Work => {
                let k = (f + 0.45 * t).fract();
                (Vec2::angled(g + 2.6 * t + 2.0 * k) * 9.5 * (1.0 - k).sqrt(), (k * std::f32::consts::PI).sin(), 1.05 - 0.4 * k)
            }
            Orb::Delete => {
                let k = (f + 0.6 * t).fract();
                (Vec2::angled(g) * (2.0 + 8.5 * k) + vec2(0.0, 3.0 * k * k), 1.0 - k, 1.15 - 0.6 * k)
            }
        };
        let col = match kind { Orb::Look => CYAN, Orb::Work => WARM, Orb::Delete => PINK }.lerp_to_gamma(TEXT, 0.35).gamma_multiply(a);
        let n = m.vertices.len() as u32;
        m.colored_vertex(c + q, col);
        for k in 0..6u32 {
            m.colored_vertex(c + q + Vec2::angled(k as f32 * 1.0472) * 1.5 * s, col.gamma_multiply(0.25));
            m.add_triangle(n, n + 1 + k, n + 1 + (k + 1) % 6);
        }
    }
    ui.painter().add(m);
}

/// A button whose words turn into the next ones: letters both have in front stay, the rest gives way, and the button fits itself.
pub fn morph(ui: &mut Ui, enabled: bool, key: &str, t: &str) -> Response {
    let w = Words::new(ui, ui.scope_id().with(key), t);
    ui.add_enabled_ui(enabled, |ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(w.wide + 28.0, 32.0), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, t));
        let v = ui.style().interact(&resp);
        ui.painter().rect(r, 9.0, v.weak_bg_fill, v.bg_stroke, StrokeKind::Inside);
        let p = ui.painter().with_clip_rect(r.shrink2(vec2(6.0, 1.0)).intersect(ui.clip_rect()));
        w.paint(&p, pos2(r.left() + 14.0, r.center().y));
        resp
    }).inner
}
/// Words that turn into the next ones.
struct Words { old: String, new: String, u: f32, wide: f32 }
impl Words {
    fn font() -> FontId { FontId::proportional(14.5) }
    fn size(p: &Painter, s: &str) -> f32 { p.layout_no_wrap(s.into(), Self::font(), TEXT).size().x }
    fn new(ui: &Ui, id: Id, t: &str) -> Words {
        let now = time(ui.ctx());
        let (old, new, at) = ui.data(|d| d.get_temp::<(String, String, f64)>(id)).unwrap_or((t.into(), t.into(), -9.0));
        let (old, at) = if new != t { (new, now) } else { (old, at) };
        ui.data_mut(|d| d.insert_temp(id, (old.clone(), t.to_string(), at)));
        let (wide, _) = chase(ui.ctx(), id.with("w"), Self::size(ui.painter(), t), 300.0, 28.0);
        Words { old, new: t.into(), u: if on() { (now - at) as f32 } else { 9.0 }, wide }
    }
    /// `at` is the middle of their left edge.
    fn paint(&self, p: &Painter, at: Pos2) {
        let (old, t) = (&self.old, &self.new);
        let put = |s: &str, x: f32, y: f32, a: f32| { p.text(pos2(x, at.y + y), Align2::LEFT_CENTER, s, Self::font(), TEXT.gamma_multiply(a)); };
        let k = ease(self.u / 0.32);
        if k >= 1.0 { return put(t, at.x, 0.0, 1.0) }
        again(p.ctx());
        let same: String = old.chars().zip(t.chars()).take_while(|(a, b)| a == b).map(|x| x.0).collect();
        let x2 = at.x + Self::size(p, &same);
        put(&same, at.x, 0.0, 1.0);
        put(&old[same.len()..], x2 - 5.0 * k, -7.0 * k, (1.0 - 1.8 * k).max(0.0));
        put(&t[same.len()..], x2 + 9.0 * (1.0 - k), 0.0, k);
    }
}
/// An on/off setting whose words change with what is going on.
pub fn toggle_says(ui: &mut Ui, v: &mut bool, key: &str, t: &str) -> Response {
    let w = Words::new(ui, ui.scope_id().with(key), t);
    let (r, mut resp) = ui.allocate_exact_size(vec2(51.0 + w.wide, 26.0), Sense::click());
    if resp.clicked() { flip(v); resp.mark_changed(); }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *v, t));
    let q = Rect::from_min_size(pos2(r.left(), r.center().y - 10.5), vec2(40.0, 21.0));
    switch(ui.ctx(), ui.painter(), resp.id, q, *v, GOOD, resp.hovered() || resp.has_focus());
    w.paint(ui.painter(), pos2(q.right() + 10.0, r.center().y));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}
/// How large something is that pops up while it is needed: 0 gone, 1 there, and for a moment a little more.
pub fn pop(ctx: &Context, id: Id, there: bool) -> f32 { chase(ctx, id, there as u8 as f32, 380.0, 19.0).0.max(0.0) }
/// A clock whose digits roll to the next one. Gives its width.
pub fn rolling(p: &Painter, id: Id, at: Pos2, t: &str, size: f32, col: Color32) -> f32 {
    let now = time(p.ctx());
    let (old, new, since) = p.ctx().data(|d| d.get_temp::<(String, String, f64)>(id)).unwrap_or((t.into(), t.into(), -9.0));
    let (old, since) = if new != t { (new, now) } else { (old, since) };
    p.ctx().data_mut(|d| d.insert_temp(id, (old.clone(), t.to_string(), since)));
    // In the background there is one picture a second, which shows the right time at once.
    let k = if on() && near(p.ctx()) && old.len() == t.len() { ease((now - since) as f32 / 0.38) } else { 1.0 };
    let font = FontId::new(size, FontFamily::Name("head".into()));
    let mut wide = [0.0f32; 2];
    for (w, c) in wide.iter_mut().zip(["0", ":"]) { *w = p.layout_no_wrap(c.into(), font.clone(), col).size().x; }
    let mut x = at.x;
    let clip = p.with_clip_rect(Rect::from_min_max(pos2(at.x - 2.0, at.y - size * 0.56), pos2(at.x + 4000.0, at.y + size * 0.56)).intersect(p.clip_rect()));
    for (a, b) in old.chars().chain(std::iter::repeat(' ')).zip(t.chars()) {
        let w = if b.is_ascii_digit() { wide[0] } else { wide[1] };
        let put = |c: char, y: f32, a: f32| { clip.text(pos2(x + w / 2.0, at.y + y), Align2::CENTER_CENTER, c, font.clone(), col.gamma_multiply(a)); };
        if a == b || k >= 1.0 { put(b, 0.0, 1.0) } else {
            put(a, -size * 0.9 * k, 1.0 - k);
            put(b, size * 0.9 * (1.0 - k), k);
        }
        x += w;
    }
    x - at.x
}

/// The age of a menu that is open, for `cascade`; call it first inside the menu.
pub fn unfold(ui: &Ui, key: &str) -> f32 {
    let age = if on() { opened(ui.ctx(), Id::unique(key)) } else { 9.0 };
    if age < 0.5 { again(ui.ctx()) }
    age
}
/// One thing in a list whose parts appear one after the other.
pub fn cascade<R>(ui: &mut Ui, age: f32, i: usize, f: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        if age < 0.5 { ui.multiply_opacity(ease((age - 0.035 * i as f32) / 0.2)) }
        f(ui)
    }).inner
}
/// The light behind the chosen page in the menu. Its front edge leads, the other follows.
pub fn follow(ctx: &Context, to: Rect) -> Rect {
    let id = Id::unique("menu-light");
    let was = ctx.data(|d| d.get_temp::<f32>(id)).unwrap_or(to.center().y);
    let now = ctx.data(|d| d.get_temp::<(f32, f32, f64)>(id.with("top"))).map_or(to.top(), |x| x.0);
    // The way it is going is kept until it arrives.
    let down = if (to.center().y - was).abs() > 0.5 { let d = to.top() > now; ctx.data_mut(|m| m.insert_temp(id.with("down"), d)); d } else { ctx.data(|m| m.get_temp(id.with("down"))).unwrap_or(true) };
    ctx.data_mut(|d| d.insert_temp(id, to.center().y));
    let (fast, slow) = ((520.0, 40.0), (190.0, 25.0));
    let (a, b) = if down { (slow, fast) } else { (fast, slow) };
    let top = chase(ctx, id.with("top"), to.top(), a.0, a.1).0;
    let low = chase(ctx, id.with("low"), to.bottom(), b.0, b.1).0;
    let left = chase(ctx, id.with("left"), to.left(), 300.0, 32.0).0;
    Rect::from_min_max(pos2(left, top.min(low - 8.0)), pos2(to.right(), low))
}
/// How far a box has opened, from 0 to 1 and for a moment a little more.
pub fn unroll(ctx: &Context, id: Id, open: bool) -> f32 { chase(ctx, id, open as u8 as f32, 170.0, 21.0).0.clamp(0.0, 1.05) }
/// The width of a text box that opens up while it is used.
pub fn widen(ctx: &Context, key: &str, open: bool, small: f32, big: f32) -> f32 {
    small + (big - small) * chase(ctx, Id::unique(key), open as u8 as f32, 260.0, 30.0).0.clamp(0.0, 1.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fonts(ctx: &Context) {
        let mut f = FontDefinitions::default();
        let base = f.families[&FontFamily::Proportional].clone();
        for n in ["bold", "head"] { f.families.insert(FontFamily::Name(n.into()), base.clone()); }
        ctx.set_fonts(f);
    }
    /// One picture at `t` with the mouse at `m`; says how soon the next one is wanted.
    fn step(ctx: &Context, t: f64, m: Option<Pos2>, f: impl FnMut(&mut Ui)) -> (std::time::Duration, Vec<epaint::ClippedShape>) {
        let i = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))), time: Some(t), events: m.map(Event::PointerMoved).into_iter().collect(), focused: false, ..Default::default() };
        let mut o = ctx.run_ui(i, f);
        o.textures_delta.clear();
        (o.viewport_output.values().map(|v| v.repaint_delay).min().unwrap(), o.shapes)
    }
    #[test]
    fn outline_is_closed_and_even() {
        for (r, q) in [(Rect::from_min_size(pos2(10.0, 20.0), vec2(116.0, 40.0)), 20.0), (Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 300.0)), 16.0), (Rect::from_min_size(pos2(5.0, 5.0), vec2(30.0, 30.0)), 15.0)] {
            let v = outline(r, q, 14, 12);
            for i in 0..v.len() {
                let (a, b) = (v[i], v[(i + 1) % v.len()]);
                assert!(r.expand(0.01).contains(a.0) && (a.1.length() - 1.0).abs() < 0.001);
                assert!(a.0.distance(b.0) < 45.0 && a.0.distance(b.0) > 0.1, "{r:?} {i} {a:?} {b:?}");
                if i + 1 < v.len() { assert!((b.2 - a.2 - a.0.distance(b.0)).abs() < 0.2); }
            }
        }
    }
    /// The rim reaches for the mouse, comes back when it leaves, and then nothing asks for pictures any more.
    /// As much as the slider says: about as far as the icons lean by default, twice that and more at the end.
    #[test]
    fn metal_reaches_and_returns_and_rests() { for (far, a, b) in [(1.0, 247.0, 256.0), (0.35, 243.0, 246.5), (0.0, 241.0, 243.0)] { metal_moves(far, a, b) } }
    fn metal_moves(far: f32, a: f32, b: f32) {
        let ctx = Context::default();
        fonts(&ctx);
        let r = Rect::from_min_size(pos2(200.0, 200.0), vec2(116.0, 40.0));
        let (mut t, mut low) = (0.0, vec![]);
        let mut wait = std::time::Duration::ZERO;
        for i in 0..260 {
            t += 1.0 / 60.0;
            let m = if (20..90).contains(&i) { pos2(258.0, 262.0) } else { pos2(700.0, 500.0) };
            let (w, s) = step(&ctx, t, Some(m).filter(|_| matches!(i, 0 | 20 | 90)), |ui| metal_by(ui, Id::unique("b"), r, 20.0, far));
            wait = w;
            low.push(s.iter().filter_map(|s| if let Shape::Mesh(m) = &s.shape { Some(m.vertices.iter().map(|v| v.pos.y).fold(0.0, f32::max)) } else { None }).fold(0.0, f32::max));
        }
        assert!(low[10] < 243.0 && low[85] > a && low[85] < b && (low[259] - low[10]).abs() < 0.1, "{} {} {}", low[10], low[85], low[259]);
        assert!(wait > std::time::Duration::from_secs(1), "{wait:?}");
    }
    /// With the streak the light is a mesh; without it there is only the outline and the knob.
    #[test]
    fn a_plain_switch_has_no_streak() {
        for plain in [false, true] {
            let ctx = Context::default();
            fonts(&ctx);
            let (_, s) = step(&ctx, 1.0, None, |ui| switch_as(ui.ctx(), ui.painter(), Id::unique("s"), Rect::from_min_size(pos2(9.0, 9.0), vec2(40.0, 21.0)), true, GOOD, false, plain));
            assert_eq!(s.iter().any(|s| matches!(s.shape, Shape::Mesh(_))), !plain);
            assert!(s.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.stroke.color == GOOD)), "green outline");
        }
    }
    #[test]
    fn switches_and_buttons_come_to_rest() {
        let ctx = Context::default();
        fonts(&ctx);
        let (mut t, mut busy) = (0.0, 0);
        let mut wait = std::time::Duration::ZERO;
        for i in 0..200 {
            t += 1.0 / 60.0;
            let mut v = i > 20;
            wait = step(&ctx, t, None, |ui| {
                toggle(ui, &mut v, "A setting");
                tick(ui, &mut v, false);
                toggle_says(ui, &mut v, "s", if i > 20 { "Password saved" } else { "Password not saved" });
                pop(ui.ctx(), Id::unique("p"), i > 20);
                morph(ui, true, "m", if i > 20 { "Checking…" } else { "Check for updates" });
                rolling(ui.painter(), Id::unique("c"), pos2(50.0, 300.0), if i > 20 { "1:00:00" } else { "0:59:59" }, 30.0, TEXT);
                follow(ui.ctx(), Rect::from_min_size(pos2(10.0, if i > 20 { 300.0 } else { 100.0 }), vec2(180.0, 40.0)));
                done(ui.painter(), pos2(300.0, 300.0), 20.0, t as f32, WARM);
            }).0;
            busy += (i > 21 && wait < std::time::Duration::from_millis(50)) as i32;
        }
        assert!(wait > std::time::Duration::from_secs(1) && busy > 10 && busy < 110, "{wait:?} {busy}");
    }
    /// The picture follows the mouse, stays inside its frame, and then nothing asks for pictures any more.
    #[test]
    fn the_picture_and_the_grid_come_to_rest() {
        let ctx = Context::default();
        fonts(&ctx);
        let r = Rect::from_min_size(pos2(50.0, 100.0), vec2(800.0, 200.0));
        let (mut t, mut most, mut wait) = (0.0, 0, std::time::Duration::ZERO);
        for i in 0..330 {
            t += 1.0 / 60.0;
            let m = if i < 60 { Some(pos2(300.0 + 5.0 * i as f32, 200.0)) } else if i == 60 { Some(pos2(880.0, 590.0)) } else { None };
            let (w, s) = step(&ctx, t, m, |ui| {
                picture(ui, Id::unique("pic"), r, TextureId::default(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), 9.0, true);
                grid(ui, ui.painter(), r, Id::unique("net"));
            });
            wait = w;
            for s in &s { if let Shape::Mesh(m) = &s.shape {
                most = most.max(m.vertices.len());
                m.vertices.iter().for_each(|v| assert!(r.expand(0.1).contains(v.pos), "{i} {:?}", v.pos));
            } }
            if i == 329 { assert!(!s.iter().any(|s| matches!(s.shape, Shape::Mesh(_)))) }
        }
        assert!(most == 37 * 11 && wait > std::time::Duration::from_secs(1), "{most} {wait:?}");
    }
    /// Neither the dots nor the light nor the dark side reach past the rounded corners.
    #[test]
    fn nothing_leaks_at_the_corners() {
        let ctx = Context::default();
        fonts(&ctx);
        let inside = |r: Rect, q: f32, m: &Mesh| m.vertices.iter().for_each(|v| assert!(r.shrink(q).distance_to_pos(v.pos) <= q + 0.1, "{:?}", v.pos));
        for w in [500.0, 871.0, 1204.5] {
            let r = Rect::from_min_size(pos2(50.0, 100.0), vec2(w, 214.0));
            for i in 0..45 {
                let (_, s) = step(&ctx, 1.0 + i as f64, None, |ui| {
                    picture(ui, Id::unique("dots"), r, TextureId::default(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), i as f32 * 0.02, true);
                    crate::fx::stripes(ui.painter(), r, ROUND, 0.0, &[(r.left(), WARM), (r.left() + 19.0, WARM), (r.left() + w * 0.75, Color32::TRANSPARENT)]);
                    crate::fx::shine(ui.painter(), r, ROUND, i as f32 / 44.0, 0.3);
                    crate::fx::ink(ui.painter(), r, ROUND, 100.0, CYAN, i as f32);
                });
                let n = s.iter().filter_map(|s| if let Shape::Mesh(m) = &s.shape { inside(r, ROUND, m); Some(m) } else { None }).count();
                assert!(n >= 1);
            }
        }
    }
    /// What the mouse did to the picture on one page does not show up on the next, and no piece of it folds over.
    #[test]
    fn the_next_page_starts_with_a_still_picture() {
        let ctx = Context::default();
        fonts(&ctx);
        let r = Rect::from_min_size(pos2(50.0, 100.0), vec2(920.0, 205.0));
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        let mut t = 0.0;
        let mut show = |m: Pos2, age: f32, moves: bool| { t += 1.0 / 60.0; step(&ctx, t, Some(m), |ui| picture(ui, Id::unique("pic"), r, TextureId::default(), uv, age, moves)).1 };
        let mut moved = false;
        for i in 0..40 {
            for s in show(pos2(200.0 + 15.0 * i as f32, 110.0 + 180.0 * (i % 2) as f32), 9.0, true) { if let Shape::Mesh(m) = &s.shape {
                moved = true;
                for k in m.indices.chunks(3) {
                    let [a, b, c] = [0, 1, 2].map(|j| m.vertices[k[j] as usize]);
                    let turn = |a: Pos2, b: Pos2, c: Pos2| { let (u, v) = (b - a, c - a); u.x * v.y - u.y * v.x };
                    assert!(turn(a.pos, b.pos, c.pos) * turn(a.uv, b.uv, c.uv) > 0.0, "folded at {i}: {:?}", a.pos);
                }
            } }
        }
        assert!(moved);
        // Switched off in the middle of it: still at once, and the mouse no longer moves it.
        for i in 0..20 { assert!(!show(pos2(200.0 + 20.0 * i as f32, 200.0), 9.0, false).iter().any(|s| matches!(s.shape, Shape::Mesh(_)))) }
        let here = pos2(300.0, 200.0);
        show(here, 0.1, true);
        assert!(!show(here, 9.0, true).iter().any(|s| matches!(s.shape, Shape::Mesh(_))));
    }
    #[test]
    fn the_play_sweep_ends() {
        let ctx = Context::default();
        fonts(&ctx);
        let r = Rect::from_min_size(pos2(100.0, 100.0), vec2(164.0, 196.0));
        for i in 0..40 {
            let u = i as f32 * 0.05;
            let (_, s) = step(&ctx, 1.0 + u as f64, None, |ui| {
                sweep(ui.painter(), r, 16.0, pos2(120.0, 120.0), u, CYAN);
                bent(ui.painter(), TextureId::default(), Rect::from_center_size(r.center(), Vec2::splat(72.0)), r, pos2(120.0, 120.0), u);
            });
            let n: usize = s.iter().map(|s| if let Shape::Mesh(m) = &s.shape { m.vertices.iter().for_each(|v| assert!(v.pos.x.is_finite() && v.pos.y.is_finite())); m.vertices.len() } else { 0 }).sum();
            // A few small meshes: 169 points are the bent icon, which stays in this test.
            assert!(if u < 1.45 { n < 1100 } else if u > 1.52 { n == 169 } else { true }, "{u} {n}");
        }
    }
}
