//! The decorative side: neon colours, moving light, the level badge and the neon road.
//! Everything is a handful of lines and small meshes, no video and no shaders.
use crate::ui::{BG, DIM, LINE, PANEL, TEXT, WARM, bold, glow};
use crate::motion::{self, Part};
use eframe::egui::*;

pub const CYAN: Color32 = Color32::from_rgb(64, 224, 255);
pub const PINK: Color32 = Color32::from_rgb(255, 92, 205);
pub const VIOLET: Color32 = Color32::from_rgb(158, 116, 255);

/// Seconds for slow movement; stands still when this movement is off or the window is not in use. Each has its own.
pub fn clock(ctx: &Context, part: Part) -> f32 {
    let (id, on) = (Id::unique(("fx-clock", part as u8)), motion::is(part));
    let (now, focus) = ctx.input(|i| (i.time, i.focused));
    let (mut t, last) = ctx.data(|d| d.get_temp::<(f64, f64)>(id)).unwrap_or((0.0, now));
    // GAMEHUB_MOVE: test hook, measures the cost without needing to be in front.
    if on && (focus || std::env::var_os("GAMEHUB_MOVE").is_some()) {
        t += (now - last).min(0.2);
        // About 15 pictures a second: smooth enough for something this slow.
        ctx.request_repaint_after(std::time::Duration::from_millis(66));
    }
    ctx.data_mut(|d| d.insert_temp(id, (t, now)));
    t as f32
}

/// How long a page's things take to settle after it opens.
pub const ENTER: f32 = 1.1;
/// Goes from 0 to 1, a little too far, and settles. Before its start it is 0.
pub fn spring(t: f32) -> f32 {
    if t <= 0.0 { return 0.0 }
    // Stiffness 200, damping 18, mass 1.
    let (d, w) = (9.0f32, (200.0f32 - 81.0).sqrt());
    1.0 - (-d * t).exp() * ((w * t).cos() + d / w * (w * t).sin())
}
/// Fast at first, slow at the end.
pub fn ease(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}
/// A number on its way up to `v`.
pub fn count(v: i64, since: f32) -> i64 {
    if since >= 0.8 { v } else { (v as f64 * ease(since / 0.8) as f64) as i64 }
}
/// The same number every time for the same input, from 0 to 1.
pub fn dice(a: i64, b: i64) -> f32 {
    let mut h = (a.wrapping_mul(374_761_393) ^ b.wrapping_mul(668_265_263)) as u32;
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65536.0
}

/// 27 December to 7 January: the year that is coming or has just begun.
pub fn new_year(day: i64) -> Option<i64> {
    match crate::util::civil(day) {
        (y, 12, 27..) => Some(y + 1),
        (y, 1, ..=7) => Some(y),
        _ => None,
    }
}
/// `local` is the clock on the wall in seconds.
pub fn new_year_line(local: i64, year: i64) -> String {
    let day = local.div_euclid(86400);
    let (y, _, d) = crate::util::civil(day);
    if y == year { return format!("Happy {year}") }
    let left = 86400 - local.rem_euclid(86400);
    match 31 - d {
        0 if left < 3600 => format!("{year} in {}m", (left + 59) / 60),
        0 => format!("{year} in {}h {:02}m", left / 3600, left % 3600 / 60),
        n => format!("{year} in {} days", n + 1),
    }
}
const GOLD: Color32 = Color32::from_rgb(255, 206, 112);
/// A soft dot.
fn dot(m: &mut Mesh, c: Pos2, r: f32, col: Color32) {
    let n = m.vertices.len() as u32;
    m.colored_vertex(c, col);
    for i in 0..6u32 {
        m.colored_vertex(c + Vec2::angled(i as f32 * 1.0472) * r, Color32::TRANSPARENT);
        m.add_triangle(n, n + 1 + i, n + 1 + (i + 1) % 6);
    }
}
/// A line that fades out towards its tail.
fn trail(m: &mut Mesh, tail: Pos2, head: Pos2, w: f32, col: Color32) {
    let n = m.vertices.len() as u32;
    let side = (head - tail).normalized().rot90() * w * 0.5;
    m.colored_vertex(tail, Color32::TRANSPARENT);
    m.colored_vertex(head + side, col);
    m.colored_vertex(head - side, col);
    m.add_triangle(n, n + 1, n + 2);
}
/// Fireworks far away and a string of lights along the top. All of it is one mesh, on a slow clock.
/// Switched off, the rockets are gone at once; switched on again, only new ones start.
pub fn party(p: &Painter, r: Rect, t: f32, first_day: bool) {
    let cols = [GOLD, PINK, CYAN, VIOLET];
    let mut m = Mesh::default();
    let (fire, id) = (motion::is(Part::Party), Id::unique("party-from"));
    if !fire { p.ctx().data_mut(|d| { d.insert_temp(id, t); }) }
    let from = p.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(f32::NEG_INFINITY);
    glow(p, pos2(r.center().x, r.top() - 40.0), 380.0, GOLD.gamma_multiply(0.10));
    for i in 0..if !fire { 0 } else if first_day { 6 } else { 4 } {
        // Each rocket has its own rhythm, and a new place every time.
        let (every, early) = (5.5 + 0.7 * i as f32, 0.27 * i as f32 + 0.45);
        let x = t / every + early;
        if (x.floor() - early) * every < from { continue }
        let (n, u) = (x.floor() as i64 * 16 + i, x.fract());
        let c = if i == 0 && r.height() > 640.0 {
            pos2(r.left() + 50.0 + 100.0 * dice(n, 1), r.top() + 440.0 + (r.height() - 650.0) * dice(n, 2))
        } else {
            pos2(r.left() + 230.0 + (r.width() - 270.0) * dice(n, 1), r.top() + 50.0 + r.height() * 0.42 * dice(n, 2))
        };
        let col = cols[(dice(n, 3) * 4.0) as usize % 4];
        if u < 0.2 {
            let k = ease(u / 0.2);
            let y = c.y + 190.0 * (1.0 - k);
            trail(&mut m, pos2(c.x, y + 34.0 * (1.0 - k) + 6.0), pos2(c.x, y), 2.4, GOLD.gamma_multiply(0.6));
            continue;
        }
        let v = (u - 0.2) / 0.8;
        let (far, fade) = (ease(v), (1.0 - v).powf(1.4));
        let size = if i == 0 { 62.0 } else { 78.0 + 50.0 * dice(n, 4) };
        glow(p, c, size * 1.1, col.gamma_multiply(0.20 * fade));
        for s in 0..26 {
            let a = (s as f32 + 0.5 * dice(n, 9)) / 26.0 * std::f32::consts::TAU;
            let k = size * (0.72 + 0.28 * dice(n, 20 + s));
            let at = |f: f32| c + vec2(a.cos(), a.sin()) * k * f + vec2(0.0, 26.0 * v * v);
            let ink = if s % 3 == 0 { GOLD } else { col };
            trail(&mut m, at((far - 0.26).max(0.0)), at(far), 2.0, ink.gamma_multiply(0.6 * fade));
            dot(&mut m, at(far), 3.2, ink.gamma_multiply(fade));
        }
    }
    let n = (r.width() / 150.0).round().max(2.0) as i64;
    let w = r.width() / n as f32;
    for i in 0..n {
        let at = |k: f32| pos2(r.left() + w * (i as f32 + k), r.top() - 1.0 + 9.0 * 4.0 * k * (1.0 - k));
        p.add(Shape::line((0..=6).map(|k| at(k as f32 / 6.0)).collect(), Stroke::new(1.0, Color32::from_rgb(70, 66, 100))));
        for k in 0..5 {
            let b = i * 5 + k;
            let c = at((k as f32 + 0.5) / 5.0) + vec2(0.0, 2.5);
            let on = 0.55 + 0.45 * (t * (0.9 + 0.5 * dice(b, 5)) + 6.3 * dice(b, 6)).sin();
            let col = cols[(b % 4) as usize];
            dot(&mut m, c, 9.0, col.gamma_multiply(0.35 * on));
            dot(&mut m, c, 4.2, col.lerp_to_gamma(Color32::WHITE, 0.35 * on).gamma_multiply(0.5 + 0.5 * on));
        }
    }
    p.add(m);
}

/// The lamps behind every page.
pub fn lamps(p: &Painter, r: Rect, t: f32, neon: bool) {
    let a = |s: f32, o: f32| (t * s + o).sin();
    let cool = Color32::from_rgb(104, 139, 255);
    glow(p, pos2(r.right() - 120.0 + 190.0 * a(0.21, 0.0), r.top() + 330.0 + 150.0 * a(0.27, 1.0)), 360.0, cool.gamma_multiply(0.15));
    glow(p, pos2(r.left() + 60.0 + 130.0 * a(0.19, 2.0), r.bottom() + 40.0), 460.0, WARM.gamma_multiply(0.12 + 0.02 * a(0.4, 0.0)));
    glow(p, pos2(r.center().x + 330.0 * a(0.13, 4.0), r.top() - 60.0), 380.0, VIOLET.gamma_multiply(if neon { 0.18 } else { 0.12 }));
    if neon {
        glow(p, pos2(r.right() - 200.0, r.bottom() + 20.0 * a(0.2, 3.0)), 420.0, PINK.gamma_multiply(0.13));
    }
}

/// A road of light running to the horizon along the bottom of the dashboard.
pub fn road(p: &Painter, r: Rect, t: f32) {
    let top = r.bottom() - r.height() * 0.30;
    let h = r.bottom() - top;
    let cx = r.center().x + 90.0;
    let fade = |k: f32, c: Color32| c.gamma_multiply(0.05 + 0.20 * k);
    for i in 0..12 {
        // Rows come closer faster, as they would on a real road.
        let k = ((i as f32 + (t * 0.18).fract()) / 12.0).powi(2);
        p.hline(r.x_range(), top + h * k, Stroke::new(1.0, fade(k, PINK)));
    }
    for i in -14..=14 {
        let x = i as f32;
        let mut m = Mesh::default();
        let (a, b) = (pos2(cx + x * 26.0, top), pos2(cx + x * 150.0, r.bottom()));
        for (q, c) in [(a, fade(0.0, VIOLET)), (b, fade(1.0, VIOLET))] {
            m.colored_vertex(q, c);
            m.colored_vertex(q + vec2(1.2, 0.0), c);
        }
        m.add_triangle(0, 1, 2);
        m.add_triangle(1, 2, 3);
        p.add(Shape::mesh(m));
    }
    glow(p, pos2(cx, top), 260.0, PINK.gamma_multiply(0.10));
}

/// Smooth random values between 0 and 1.
fn noise(x: f32, y: f32, z: f32) -> f32 {
    let h = |x: i32, y: i32, z: i32| {
        let mut n = (x.wrapping_mul(374_761_393)).wrapping_add(y.wrapping_mul(668_265_263)).wrapping_add(z.wrapping_mul(1_274_126_177)) as u32;
        n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
        ((n ^ (n >> 16)) & 0xffff) as f32 / 65535.0
    };
    let (a, b, c) = (x.floor(), y.floor(), z.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v, w) = (s(x - a), s(y - b), s(z - c));
    let (a, b, c) = (a as i32, b as i32, c as i32);
    let m = |p: f32, q: f32, t: f32| p + (q - p) * t;
    let f = |c: i32| m(m(h(a, b, c), h(a + 1, b, c), u), m(h(a, b + 1, c), h(a + 1, b + 1, c), u), v);
    m(f(c), f(c + 1), w)
}

/// Colour that curls in from the edges like ink dropped in water, and thins out again.
/// `reach` is how far it can come in, `round` the corner radius.
pub fn ink(p: &Painter, r: Rect, round: f32, reach: f32, col: Color32, t: f32) {
    // Fine lines near the edges, wide ones where little happens.
    let lines = |a: f32, b: f32| {
        let near = [0.0, 1.0, 2.5, 5.0, 8.0, 12.0, 17.0, 23.0];
        let mut v: Vec<f32> = near.iter().map(|d| a + d).collect();
        let n = ((b - a - 46.0) / 6.0).floor().max(1.0);
        v.extend((1..n as i32).map(|i| a + 23.0 + (b - a - 46.0) * i as f32 / n));
        v.extend(near.iter().rev().map(|d| b - d));
        v
    };
    let (xs, ys) = (lines(r.left(), r.right()), lines(r.top(), r.bottom()));
    let light = col.lerp_to_gamma(Color32::WHITE, 0.45);
    let deep = Color32::from_rgb((col.r() as f32 * 0.75) as u8, (col.g() as f32 * 0.6) as u8, col.b().max(120));
    let (c, half) = (r.center(), r.size() / 2.0);
    let mut m = Mesh::default();
    let mut past = Vec::with_capacity(xs.len() * ys.len());
    for y in &ys {
        for x in &xs {
            // Distance to the rounded edge, inwards.
            let q = vec2((x - c.x).abs() - half.x + round, (y - c.y).abs() - half.y + round);
            let d = round - vec2(q.x.max(0.0), q.y.max(0.0)).length() - q.x.max(q.y).min(0.0);
            // What lies past a round corner moves back onto it, so the colour ends on the curve and not in steps.
            past.push(d < 0.0);
            let (x, y, d) = if d < 0.0 { let e = q * (round / q.length()); (c.x + (half.x - round + e.x) * (x - c.x).signum(), c.y + (half.y - round + e.y) * (y - c.y).signum(), 0.0) } else { (*x, *y, d) };
            let mut out = Color32::TRANSPARENT;
            if d < reach {
                let (u, v) = (x * 0.013, y * 0.013);
                // Bending the space the noise lives in is what makes it curl.
                let (a, b) = (noise(u, v, t * 0.17), noise(u + 7.3, v + 2.1, t * 0.17));
                let n = 0.65 * noise(u * 1.5 + 2.6 * a, v * 1.5 + 2.6 * b - t * 0.07, t * 0.22) + 0.35 * noise(u * 3.7 + 3.0 * b, v * 3.7 + 3.0 * a, t * 0.31);
                let k = d / reach;
                let s = ((n * 1.55 - 0.32 - k) / 0.55).clamp(0.0, 1.0);
                let s = s * s * (3.0 - 2.0 * s) * (1.0 - k);
                let hue = if a < 0.5 { col.lerp_to_gamma(deep, 1.0 - 2.0 * a) } else { col.lerp_to_gamma(light, 2.0 * a - 1.0) };
                out = hue.gamma_multiply(0.88 * s);
            }
            m.colored_vertex(pos2(x, y), out);
        }
    }
    let w = xs.len() as u32;
    for j in 0..ys.len() as u32 - 1 {
        for i in 0..w - 1 {
            let a = j * w + i;
            let all = [a, a + 1, a + w, a + w + 1];
            if all.iter().all(|k| m.vertices[*k as usize].color == Color32::TRANSPARENT) || all.iter().all(|k| past[*k as usize]) { continue }
            m.add_triangle(a, a + 1, a + w + 1);
            m.add_triangle(a, a + w + 1, a + w);
        }
    }
    p.add(m);
}

/// Four little bars that dance while a game runs.
pub fn bars(p: &Painter, c: Pos2, col: Color32, t: f32) {
    for i in 0..4 {
        let f = i as f32;
        let h = 5.0 + 11.0 * (0.5 + 0.5 * (t * (3.1 + 0.7 * f) + f * 1.9).sin());
        p.rect_filled(Rect::from_min_max(pos2(c.x - 9.0 + f * 5.0, c.y + 8.0 - h), pos2(c.x - 6.0 + f * 5.0, c.y + 8.0)), 1.5, col);
    }
}

/// Left-to-right (or bottom-to-top) blend of two colours.
pub fn blend(p: &Painter, r: Rect, a: Color32, b: Color32, up: bool) {
    let mut m = Mesh::default();
    let c = if up { [b, b, a, a] } else { [a, b, b, a] };
    for (q, c) in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].into_iter().zip(c) {
        m.colored_vertex(q, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// Darkens the picture behind the menu's names, fading out to the right and below.
pub fn menu_shade(p: &Painter, at: Pos2, c: Color32) {
    let mut m = Mesh::default();
    for (y, on) in [(0.0, true), (290.0, true), (400.0, false)] {
        for (x, side) in [(0.0, true), (150.0, true), (270.0, false)] {
            m.colored_vertex(at + vec2(x, y), if on && side { c } else { Color32::TRANSPARENT });
        }
    }
    for i in [0u32, 1, 3, 4] {
        m.add_triangle(i, i + 1, i + 4);
        m.add_triangle(i, i + 4, i + 3);
    }
    p.add(m);
}

/// A number card with its own neon edge.
pub fn neon_tile(ui: &mut Ui, col: Color32, big: &str, small: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    p.rect_filled(r, 14.0, PANEL.gamma_multiply(0.9));
    glow(&p, r.left_center() + vec2(80.0, 10.0), 82.0, col.gamma_multiply(0.26));
    p.rect_stroke(r, 14.0, Stroke::new(1.2, col.gamma_multiply(0.55)), StrokeKind::Inside);
    p.rect_filled(Rect::from_min_size(r.left_top() + vec2(18.0, 0.0), vec2(44.0, 3.0)), 1.5, col);
    let line = |y: f32, t: &str, f: FontId, c: Color32| {
        let mut j = text::LayoutJob::simple_singleline(t.into(), f, c);
        j.wrap = text::TextWrapping::truncate_at_width(r.width() - 34.0);
        let g = p.layout_job(j);
        p.galley(r.left_top() + vec2(18.0, y), g, c);
    };
    line(15.0, big, FontId::new(27.0, FontFamily::Name("head".into())), TEXT);
    line(52.0, small, FontId::proportional(13.0), DIM);
}

pub fn level(secs: i64) -> (i64, f32, i64) {
    // Level n starts at (n-1)² hours: quick at first, slower later.
    let h = secs as f64 / 3600.0;
    let n = h.sqrt().floor() as i64;
    let (a, b) = ((n * n) as f64, ((n + 1) * (n + 1)) as f64);
    (n + 1, ((h - a) / (b - a)) as f32, ((b - h) * 3600.0).ceil() as i64)
}
pub fn rank(level: i64) -> &'static str {
    match level {
        ..=2 => "Fresh Spawn",
        3..=5 => "Side Quester",
        6..=9 => "Night Runner",
        10..=14 => "Neon Drifter",
        15..=19 => "Boss Hunter",
        20..=29 => "Emerald Raider",
        30..=39 => "Diamond Warlord",
        40..=49 => "Epic Champion",
        50..=59 => "Mythic Conqueror",
        60..=69 => "Legendary Overlord",
        70..=79 => "Ascendant Titan",
        80..=89 => "Immortal Reaper",
        90..=99 => "Celestial Monarch",
        _ => "Final Boss",
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Form { Hexagon, Diamond, Shield, Octagon, Burst, Round }
/// How a rank's badge looks. Plain up to level 19; from 20 on every ten levels have their own, and its colour drifts.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Crest {
    edge: Color32,
    spark: Color32,
    /// Feathers on each side, points of the crown, rays behind it, moons on a ring around it.
    feathers: usize,
    crown: usize,
    rays: usize,
    moons: usize,
    form: Form,
    /// Cut like a stone.
    gem: bool,
}
fn crest(level: i64, t: f32) -> Crest {
    let plain = |edge, spark, feathers| Crest { edge, spark, feathers, crown: 0, rays: 0, moons: 0, form: Form::Hexagon, gem: false };
    // The colour wanders `sway` of the circle to each side and is back after about 40 seconds.
    let high = |hue: f32, sway: f32, pale: f32, form, [feathers, crown, rays, moons]: [usize; 4]| {
        let h = hue + sway * (t * 0.16).sin();
        let c = |h: f32, s: f32| Color32::from(ecolor::Hsva::new(h.rem_euclid(1.0), s, 1.0, 1.0));
        Crest { edge: c(h, pale), spark: c(h + 0.09, pale * 0.55), feathers, crown, rays, moons, form, gem: true }
    };
    match level {
        ..=2 => plain(Color32::from_rgb(122, 136, 200), CYAN, 0),
        3..=5 => plain(Color32::from_rgb(72, 206, 190), CYAN, 1),
        6..=9 => plain(Color32::from_rgb(98, 150, 255), CYAN, 1),
        10..=14 => plain(VIOLET, CYAN, 2),
        15..=19 => plain(PINK, VIOLET, 2),
        20..=29 => high(0.41, 0.06, 0.72, Form::Hexagon, [3, 0, 0, 0]),
        30..=39 => high(0.53, 0.05, 0.50, Form::Diamond, [0, 0, 8, 0]),
        40..=49 => high(0.77, 0.06, 0.62, Form::Shield, [3, 3, 0, 0]),
        50..=59 => high(0.95, 0.07, 0.70, Form::Octagon, [0, 0, 16, 2]),
        60..=69 => high(0.10, 0.04, 0.74, Form::Shield, [4, 5, 12, 0]),
        70..=79 => high(0.62, 0.10, 0.66, Form::Burst, [3, 0, 0, 3]),
        80..=89 => high(0.00, 0.06, 0.80, Form::Burst, [4, 5, 14, 0]),
        90..=99 => high(0.58, 0.22, 0.42, Form::Round, [0, 3, 24, 4]),
        // All colours, one after the other.
        _ => Crest { ..high(t * 0.025, 0.0, 0.66, Form::Round, [4, 5, 20, 3]) },
    }
}
/// The corners round the middle, clockwise from the top. 1 is the badge's own size.
fn corners(f: Form) -> Vec<Vec2> {
    let round = |n: usize, r: &dyn Fn(usize) -> f32| (0..n).map(|i| Vec2::angled((i as f32 / n as f32 - 0.25) * std::f32::consts::TAU) * r(i)).collect();
    match f {
        Form::Hexagon => round(6, &|_| 1.0),
        Form::Diamond => round(8, &|i| if i % 2 == 0 { 1.16 } else { 0.93 }),
        Form::Shield => [(0.0, -1.0), (0.45, -0.84), (0.9, -0.8), (0.88, 0.1), (0.58, 0.68), (0.0, 1.12), (-0.58, 0.68), (-0.88, 0.1), (-0.9, -0.8), (-0.45, -0.84)].into_iter().map(|(x, y)| vec2(x, y)).collect(),
        Form::Octagon => (0..8).map(|i| Vec2::angled((i as f32 / 8.0 - 0.1875) * std::f32::consts::TAU) * 1.02).collect(),
        Form::Burst => round(16, &|i| if i % 2 == 0 { 1.1 } else { 0.92 }),
        Form::Round => round(28, &|_| 1.0),
    }
}
fn shape(f: Form, c: Pos2, r: f32) -> Vec<Pos2> { corners(f).into_iter().map(|v| c + v * r).collect() }
/// Text around a point at any size, without preparing its letters again for every size.
fn word(p: &Painter, c: Pos2, t: &str, f: FontId, col: Color32, scale: f32) {
    let g = p.layout_no_wrap(t.into(), f, col);
    let mut s = Shape::from(epaint::TextShape::new((g.size() * -0.5).to_pos2(), g, col));
    s.transform(emath::TSTransform::new(c.to_vec2(), scale));
    p.add(s);
}
/// The badge without its number. `size` 1 is how it sits on the card, `spin` turns the light round its edge.
fn badge(p: &Painter, c: Pos2, size: f32, k: &Crest, spin: f32) {
    let (edge, spark, tau) = (k.edge, k.spark, std::f32::consts::TAU);
    let mut m = Mesh::default();
    for i in 0..k.rays {
        // Long and short ones, turning slowly behind everything.
        let (a, long) = (i as f32 / k.rays as f32 * tau + spin * 0.12, if i % 2 == 0 { 62.0 } else { 56.0 });
        let (w, n) = (0.36 * tau / k.rays as f32, m.vertices.len() as u32);
        m.colored_vertex(c + Vec2::angled(a) * long * size, spark.gamma_multiply(0.85));
        for s in [-w, w] { m.colored_vertex(c + Vec2::angled(a + s) * 42.0 * size, edge.gamma_multiply(0.55)); }
        m.add_triangle(n, n + 1, n + 2);
    }
    p.add(std::mem::take(&mut m));
    for side in [-1.0, 1.0] {
        for i in 0..k.feathers {
            let f = i as f32;
            let at = |x: f32, y: f32| c + vec2(side * x, y) * size;
            let (y, long) = (20.0 - 15.0 * f, 13.0 + 4.0 * f);
            let ink = edge.lerp_to_gamma(spark, 0.25 * f).gamma_multiply(0.9);
            p.add(Shape::convex_polygon(vec![at(50.0, y - 5.0), at(51.0 + long, y - 14.0 - 2.0 * f), at(50.0, y + 6.0)], ink, Stroke::NONE));
        }
    }
    // Dark in the middle, lit towards the rim. A stone has sides that catch the light in turn.
    let rim = shape(k.form, c, 45.0 * size);
    let n = rim.len() as u32;
    for i in 0..n {
        let (a, b) = (rim[i as usize], rim[((i + 1) % n) as usize]);
        let lit = |q: Pos2| if q.y < c.y - 1.0 { 0.42 } else { 0.2 };
        let cut = if k.gem { 0.16 * (spin * 0.5 - i as f32 / n as f32 * tau).cos() + if i % 2 == 0 { 0.10 } else { -0.04 } } else { 0.0 };
        let j = m.vertices.len() as u32;
        m.colored_vertex(c, BG);
        for q in [a, b] { m.colored_vertex(q, BG.lerp_to_gamma(edge, lit(q) + cut)); }
        m.add_triangle(j, j + 1, j + 2);
    }
    p.add(m);
    if k.gem {
        for q in &rim { p.line_segment([c + (*q - c) * 0.74, *q], Stroke::new(size.sqrt(), spark.gamma_multiply(0.35))); }
    }
    p.add(Shape::closed_line(rim, Stroke::new(if k.gem { 2.6 } else { 2.0 } * size.sqrt(), edge)));
    p.add(Shape::closed_line(shape(k.form, c, if k.gem { 33.5 } else { 39.0 } * size), Stroke::new(1.0, edge.gamma_multiply(0.28))));
    // One bright side travels round the badge.
    let ring = shape(k.form, c, 51.0 * size);
    for i in 0..ring.len() {
        let l = 0.5 + 0.5 * (spin - i as f32 / ring.len() as f32 * tau).cos();
        p.line_segment([ring[i], ring[(i + 1) % ring.len()]], Stroke::new(1.5 * size.sqrt(), spark.gamma_multiply(0.15 + 0.75 * l * l)));
    }
    if k.crown > 0 {
        let (w, n) = (if k.crown > 3 { 21.0 } else { 15.0 }, k.crown);
        let at = |x: f32, y: f32| c + vec2(x, y) * size;
        for i in 0..n {
            // The middle point is the tallest.
            let x = -w + 2.0 * w * (i as f32 + 0.5) / n as f32;
            let (half, up) = (w / n as f32 + 1.5, 61.0 - 7.0 * (x / w).abs());
            p.add(Shape::convex_polygon(vec![at(x - half, -43.0), at(x * 1.14, -up), at(x + half, -43.0)], GOLD.lerp_to_gamma(spark, 0.35), Stroke::new(1.0, BG)));
            p.circle_filled(at(x * 1.14, -up), 1.7 * size.sqrt(), Color32::WHITE);
        }
        p.add(Shape::convex_polygon(vec![at(-w - 1.0, -45.0), at(w + 1.0, -45.0), at(w - 1.0, -40.0), at(1.0 - w, -40.0)], GOLD, Stroke::new(1.0, BG)));
    }
    for i in 0..k.moons {
        let a = spin * 0.45 + i as f32 / k.moons as f32 * tau;
        let q = c + Vec2::angled(a) * 57.5 * size;
        p.circle(q, 3.4 * size.sqrt(), spark, Stroke::new(1.5, BG));
    }
}

// A level-up, in seconds: the badge flies to the middle and charges up, breaks open, shows the new level,
// flies back, lands, and the bar on the card fills again.
const RISE: f32 = 0.5;
const BREAK: f32 = 1.25;
pub const BACK: f32 = 4.2;
const LAND: f32 = 4.7;
pub const LEVEL_UP: f32 = 5.8;
pub fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The celebration over the whole window. `home` is where the badge sits on its card, `u` the seconds since it began.
/// True when a click or Escape wants to skip it.
pub fn level_up(ctx: &Context, home: Pos2, u: f32, t: f32, old: i64, lv: i64, left: i64) -> bool {
    if u >= LAND { return false }
    let full = ctx.content_rect();
    // Nothing under it can be clicked meanwhile.
    let skip = Area::new(Id::unique("level-up")).order(Order::Foreground).fixed_pos(full.min).constrain(false).show(ctx, |ui| {
        let (_, resp) = ui.allocate_exact_size(full.size(), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Level {lv}")));
        resp.clicked()
    }).inner || ctx.input(|i| i.key_pressed(Key::Escape));
    celebrate(&ctx.layer_painter(LayerId::new(Order::Foreground, Id::unique("level-up-art"))), full, home, u, t, old, lv, left);
    skip && u < BACK
}
fn celebrate(p: &Painter, full: Rect, home: Pos2, u: f32, t: f32, old: i64, lv: i64, left: i64) {
    let tau = std::f32::consts::TAU;
    let mid = pos2(full.center().x, full.center().y - 62.0);
    let away = smooth((u - BACK) / (LAND - BACK));
    let k = smooth(u / RISE) * (1.0 - away);
    let o = u - BREAK;
    // `t` is the card's clock, so the badge lands in the colour it has there.
    let (was, new) = (crest(old, t), crest(lv, t));
    let (edge, spark) = (new.edge, new.spark);
    let stay = 1.0 - away;
    let spread = (full.width().min(full.height() * 1.5) / 1100.0).clamp(0.7, 1.5);
    p.rect_filled(full, 0.0, Color32::from_rgb(5, 6, 16).gamma_multiply(0.94 * k));
    let mut c = home.lerp(mid, k) - vec2(0.0, 46.0 * (k * std::f32::consts::PI).sin());
    let mut size = 1.0 + 1.45 * k;
    let mut m = Mesh::default();
    if o < 0.0 {
        // Light is drawn in from all sides, faster and faster.
        let x = ((u - 0.25) / (BREAK - 0.25)).clamp(0.0, 1.0);
        glow(p, c, 130.0 + 190.0 * x, was.edge.gamma_multiply(0.15 + 0.55 * x));
        for i in 0..54 {
            let f = (dice(i, 70) + u * (0.9 + 0.7 * dice(i, 71)) * (0.6 + x)).fract();
            let v = Vec2::angled((i as f32 + dice(i, 72)) / 54.0 * tau + 0.5 * f);
            let far = 95.0 + 430.0 * spread * (1.0 - f).powf(1.4);
            trail(&mut m, c + v * (far + 20.0 + 70.0 * f), c + v * far, 2.6, [CYAN, spark, edge][i as usize % 3].gamma_multiply(0.85 * x.sqrt() * f));
        }
        p.add(m);
        c += vec2((u * 83.0).sin(), (u * 71.0).cos()) * 5.5 * x * x;
        size *= 1.0 + 0.10 * x * x;
        badge(p, c, size, &was, u * 2.0 + 9.0 * x * x);
        word(p, c - vec2(0.0, 23.0) * size, "LEVEL", FontId::new(26.0, FontFamily::Name("bold".into())), DIM, size * 11.0 / 26.0);
        word(p, c + vec2(0.0, 6.0) * size, &old.to_string(), FontId::new(80.0, FontFamily::Name("head".into())), TEXT, size * 33.0 / 80.0);
        // Cracks open, and light falls out of them.
        let w = ease((u - 0.72) / (BREAK - 0.72));
        if w > 0.0 {
            let mut m = Mesh::default();
            for i in 0..9 {
                let a = (i as f32 + 0.6 * dice(i, 50)) / 9.0 * tau;
                let at = |f: f32, s: f32| c + Vec2::angled(a + s) * 47.0 * size * w * f;
                let n = m.vertices.len() as u32;
                m.colored_vertex(c + Vec2::angled(a) * 40.0 * size, Color32::WHITE.gamma_multiply(0.34 * w));
                for s in [-0.05, 0.05] { m.colored_vertex(c + Vec2::angled(a + s) * (60.0 + 230.0 * w) * size.sqrt(), Color32::TRANSPARENT); }
                m.add_triangle(n, n + 1, n + 2);
                p.add(Shape::line(vec![at(0.2, 0.0), at(0.5, 0.24), at(0.75, -0.1), at(1.0, 0.05)], Stroke::new(2.6, Color32::WHITE.gamma_multiply(0.9 * w))));
            }
            p.add(m);
        }
        return;
    }
    // Rays in two layers that turn against each other.
    let long = ease(o / 0.7) * stay;
    for (n, turn, wide, ink) in [(14, 0.22, 0.10, GOLD), (9, -0.15, 0.15, edge)] {
        for i in 0..n {
            let a = i as f32 / n as f32 * tau + o * turn;
            let far = 560.0 * spread * long * (0.7 + 0.3 * dice(i, 40 + n));
            let j = m.vertices.len() as u32;
            m.colored_vertex(c, ink.gamma_multiply(0.34 * stay * (0.55 + 0.45 * (1.0 - o / 2.0).max(0.0))));
            for s in [-wide, wide] { m.colored_vertex(c + Vec2::angled(a + s) * far, Color32::TRANSPARENT); }
            m.add_triangle(j, j + 1, j + 2);
        }
    }
    p.add(std::mem::take(&mut m));
    glow(p, c, 110.0 + 190.0 * stay, edge.gamma_multiply(0.55 * stay + 0.2));
    glow(p, c, 420.0 * spread, Color32::WHITE.gamma_multiply(0.8 * (1.0 - o / 0.5).max(0.0).powi(2)));
    for (d, ink, thick) in [(0.0, Color32::WHITE, 6.0), (0.10, spark, 4.0), (0.26, edge, 3.0)] {
        let w = ease((o - d) / 1.1);
        if o > d && w < 1.0 { p.circle_stroke(mid, 100.0 + 620.0 * spread * w, Stroke::new(thick * (1.0 - w) + 0.5, ink.gamma_multiply(0.85 * (1.0 - w)))); }
    }
    // Paper in the rank's colours: up with the bang, then it flutters down.
    let cols = [GOLD, PINK, CYAN, VIOLET, edge];
    for i in 0..84 {
        let (a, v) = (-0.25 * tau + (dice(i, 80) - 0.5) * 3.6, 170.0 + 430.0 * dice(i, 81));
        let f = ease(o / 1.3);
        let q = mid + vec2(a.cos() * v * 1.35 * f + 16.0 * (o * 2.2 + i as f32).sin(), a.sin() * v * f + (95.0 + 60.0 * dice(i, 82)) * o.powf(1.5)) * spread;
        let turn = Vec2::angled(o * (1.0 + 2.5 * dice(i, 83)) + i as f32) * (4.0 + 3.5 * dice(i, 84));
        let flat = turn.rot90() * 0.6 * (o * (4.0 + 5.0 * dice(i, 85)) + i as f32).cos();
        let ink = cols[i as usize % 5].gamma_multiply((o / 0.08).min(1.0) * stay * 0.95);
        let j = m.vertices.len() as u32;
        for s in [turn + flat, turn - flat, -turn - flat, -turn + flat] { m.colored_vertex(q + s, ink); }
        m.add_triangle(j, j + 1, j + 2);
        m.add_triangle(j, j + 2, j + 3);
    }
    // Sparks that rise slowly in the background.
    for i in 0..34 {
        let f = (dice(i, 90) + o * (0.10 + 0.12 * dice(i, 91))).fract();
        let q = pos2(mid.x + (dice(i, 92) - 0.5) * 980.0 * spread + 14.0 * (o * 1.3 + i as f32).sin(), full.bottom() - full.height() * 0.9 * f);
        dot(&mut m, q, 3.0 + 4.0 * dice(i, 93), [GOLD, spark, edge][i as usize % 3].gamma_multiply(0.75 * (f * std::f32::consts::PI).sin() * stay * (o / 0.4).min(1.0)));
    }
    p.add(std::mem::take(&mut m));
    // The new badge.
    let pop = 0.35 + 0.65 * spring(o);
    badge(p, c, size * pop, &new, u * 1.2);
    let s = size * pop;
    word(p, c - vec2(0.0, 23.0) * s, "LEVEL", FontId::new(26.0, FontFamily::Name("bold".into())), DIM, s * 11.0 / 26.0);
    // The number rolls over like a counter.
    let roll = smooth((o - 0.12) / 0.45);
    let inner = p.with_clip_rect(Rect::from_center_size(c + vec2(0.0, 6.0) * s, vec2(80.0, 34.0) * s));
    for (n, y) in [(old, -roll), (lv, 1.0 - roll)] {
        if y.abs() < 1.0 { word(&inner, c + vec2(0.0, 6.0 + 36.0 * y) * s, &n.to_string(), FontId::new(80.0, FontFamily::Name("head".into())), TEXT, s * 33.0 / 80.0); }
    }
    // Two sparks circle it.
    for i in 0..2 {
        let a = o * 2.6 + i as f32 * std::f32::consts::PI;
        for n in 0..9 {
            let b = a - n as f32 * 0.09;
            dot(&mut m, c + vec2(b.cos() * 78.0, b.sin() * 26.0 - b.cos() * 14.0) * s, (6.0 - 0.5 * n as f32) * s.sqrt(), spark.gamma_multiply((0.9 - 0.1 * n as f32) * stay * (o / 0.5).min(1.0)));
        }
    }
    for i in 0..46 {
        // Pieces of the old badge.
        let life = 1.0 - o / 1.5;
        if life <= 0.0 { break }
        let v = Vec2::angled((i as f32 + dice(i, 60)) / 46.0 * tau);
        let q = mid + v * (90.0 + (170.0 + 430.0 * dice(i, 61)) * spread * ease(o / 1.2)) + vec2(0.0, 190.0 * o * o);
        let (turn, big) = (o * (5.0 + 8.0 * dice(i, 62)) + i as f32, 5.0 + 11.0 * dice(i, 63));
        let j = m.vertices.len() as u32;
        let ink = [was.edge, was.spark, Color32::WHITE][i as usize % 3].gamma_multiply(life.powf(0.7));
        for (k, w) in [(0.0, 1.0), (2.0, 0.7), (4.1, 0.85)] { m.colored_vertex(q + Vec2::angled(turn + k) * big * w, ink); }
        m.add_triangle(j, j + 1, j + 2);
    }
    p.add(m);
    // The words come up letter by letter.
    let gone = 1.0 - smooth((u - BACK + 0.15) / 0.3);
    let y = mid.y + 176.0;
    let f = FontId::new(50.0, FontFamily::Name("head".into()));
    let wide: Vec<f32> = "LEVEL UP".chars().map(|c| p.layout_no_wrap(c.into(), f.clone(), GOLD).size().x + 7.0).collect();
    let mut x = mid.x - wide.iter().sum::<f32>() / 2.0;
    for (i, (l, w)) in "LEVEL UP".chars().zip(&wide).enumerate() {
        let k = spring(o - 0.18 - 0.045 * i as f32);
        let light = (1.0 - ((o - 1.3) * 9.0 - i as f32).abs() / 2.0).max(0.0);
        if k > 0.0 { word(p, pos2(x + w / 2.0, y + 42.0 * (1.0 - k)), &l.to_string(), f.clone(), GOLD.lerp_to_gamma(Color32::WHITE, light).gamma_multiply(k.min(1.0) * gone), 1.0); }
        x += w;
    }
    let up = |d: f32| ease((o - d) / 0.5);
    let promoted = rank(old) != rank(lv);
    let a = up(0.65);
    let title = if promoted { format!("New rank: {}", rank(lv)) } else { rank(lv).into() };
    word(p, pos2(mid.x, y + 52.0 + 16.0 * (1.0 - a)), &title, FontId::new(25.0, FontFamily::Name("head".into())), if promoted { edge.lerp_to_gamma(Color32::WHITE, 0.25) } else { TEXT }.gamma_multiply(a * gone), 1.0);
    let a = up(0.85);
    word(p, pos2(mid.x, y + 84.0 + 16.0 * (1.0 - a)), &format!("{} to level {}", crate::util::fmt_dur(left), lv + 1), FontId::proportional(15.0), DIM.gamma_multiply(a * gone), 1.0);
}

/// The player card: level, progress to the next one and a day streak. `since` is how long the page is open;
/// `up` is how long ago a new level began and the level before it. Says whether the badge was clicked, and where it is.
pub fn player_card(ui: &mut Ui, secs: i64, streak: i64, t: f32, since: f32, up: Option<(f32, i64)>) -> (bool, Pos2) {
    let (lv, frac, left) = level(secs);
    let k = crest(lv, t);
    let (edge, spark) = (k.edge, k.spark);
    // Seconds since the badge landed back on the card; below 0 it is still away.
    let down = up.map(|u| u.0 - LAND);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 128.0), Sense::hover());
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let c = pos2(r.left() + 80.0, r.center().y);
    let resp = ui.interact(Rect::from_center_size(c, Vec2::splat(104.0)), ui.scope_id().with("badge"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Level {lv}")));
    let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    p.rect_filled(r, 18.0, PANEL.gamma_multiply(0.92));
    motion::grid(ui, &p, r, resp.id.with("grid"));
    glow(&p, c, 98.0 + 14.0 * hot, edge.gamma_multiply(0.42 + 0.2 * hot));
    glow(&p, pos2(r.right() - 130.0, r.center().y - 10.0), 130.0, if k.gem { edge } else { PINK }.gamma_multiply(0.16));
    p.rect_stroke(r, 18.0, Stroke::new(1.0, if k.gem { LINE.lerp_to_gamma(edge, 0.45) } else { LINE }), StrokeKind::Inside);
    let mut ink = TEXT;
    match down {
        // Its empty place.
        Some(d) if d < 0.0 => { p.add(Shape::closed_line(shape(k.form, c, 45.0), Stroke::new(1.5, edge.gamma_multiply(0.3)))); }
        _ => {
            let mut size = 1.0 + 0.05 * hot;
            if let Some(d) = down {
                size *= 1.0 + 0.16 * (1.0 - spring(d));
                let w = ease(d / 0.9);
                glow(&p, c, 170.0, spark.gamma_multiply(0.7 * (1.0 - w)));
                p.circle_stroke(c, 50.0 + 420.0 * w, Stroke::new(3.0 * (1.0 - w) + 0.5, spark.gamma_multiply(0.8 * (1.0 - w))));
                ink = GOLD.lerp_to_gamma(TEXT, smooth(d / 1.0));
            }
            badge(&p, c, size, &k, t * 0.9);
            // Small sparks go round with the light.
            let mut m = Mesh::default();
            for i in 0..3 { dot(&mut m, c + Vec2::angled(t * 0.55 + i as f32 * 2.094) * vec2(66.0, 56.0), 2.6 + 1.2 * (t * 1.7 + i as f32 * 2.0).sin(), spark.gamma_multiply(0.8)); }
            p.add(m);
            p.text(c - vec2(0.0, 23.0), Align2::CENTER_CENTER, "LEVEL", FontId::new(11.0, FontFamily::Name("bold".into())), DIM);
            p.text(c + vec2(0.0, 6.0), Align2::CENTER_CENTER, lv.to_string(), FontId::new(33.0, FontFamily::Name("head".into())), TEXT);
        }
    }
    let x = r.left() + 168.0;
    p.text(pos2(x, r.top() + 22.0), Align2::LEFT_TOP, rank(lv), FontId::new(25.0, FontFamily::Name("head".into())), ink);
    let sub = format!("{} played in total{}", crate::util::fmt_dur(count(secs, since)), if streak > 1 { format!("  ·  {streak} days in a row") } else { String::new() });
    p.text(pos2(x, r.top() + 56.0), Align2::LEFT_TOP, sub, FontId::proportional(14.0), WARM);
    let bar = Rect::from_min_max(pos2(x, r.bottom() - 36.0), pos2(r.right() - 190.0, r.bottom() - 26.0));
    p.rect_filled(bar, 5.0, BG);
    let mut f = bar;
    // After a level-up the bar fills again from the start.
    f.set_width((bar.width() * frac * ease(down.unwrap_or(since) / 0.9)).max(6.0));
    let (from, to) = if k.gem { (edge, spark) } else { (CYAN, PINK) };
    blend(&p, f, from, to, false);
    glow(&p, f.right_center(), 26.0, to.gamma_multiply(0.7));
    p.text(pos2(bar.right() + 16.0, bar.center().y), Align2::LEFT_CENTER, format!("{} to level {}", crate::util::fmt_dur(left), lv + 1), FontId::proportional(13.0), DIM);
    (resp.clicked(), c)
}

/// A band of light that crosses once while `k` goes from 0 to 1.
pub fn shine(p: &Painter, r: Rect, round: f32, k: f32, a: f32) {
    if k <= 0.0 || k >= 1.0 { return }
    let (w, lean) = (0.16 * r.width() + 22.0, r.height() * 0.35);
    let x = r.left() - w - lean + (r.width() + 2.0 * (w + lean)) * smooth(k);
    let c = |f: f32| Color32::WHITE.gamma_multiply(a * f);
    stripes(p, r, round, lean, &[(x - w, c(0.0)), (x - 0.4 * w, c(0.4)), (x, c(1.0)), (x + 0.4 * w, c(0.4)), (x + w, c(0.0))]);
}
/// Colours from left to right that end exactly on the rounded outline of a box. `lean` slants them.
/// Left of the first stop and right of the last one nothing is drawn.
pub fn stripes(p: &Painter, r: Rect, round: f32, lean: f32, stops: &[(f32, Color32)]) {
    const ARC: usize = 8;
    const MID: usize = 10;
    let q = round.min(r.width() * 0.5).min(r.height() * 0.5);
    let arc = |i: usize| q * (1.0 - (i as f32 / ARC as f32 * std::f32::consts::FRAC_PI_2).cos());
    let (top, low) = (r.top() + q, r.bottom() - q);
    let rows = (0..ARC).map(|i| r.top() + arc(i)).chain((0..=MID).map(|i| top + (low - top) * i as f32 / MID as f32)).chain((0..ARC).rev().map(|i| r.bottom() - arc(i)));
    let at = |x: f32| {
        let j = stops.iter().position(|s| s.0 >= x).unwrap_or(stops.len() - 1).max(1);
        let (a, b) = (stops[j - 1], stops[j]);
        a.1.lerp_to_gamma(b.1, ((x - a.0) / (b.0 - a.0)).clamp(0.0, 1.0))
    };
    let mut m = Mesh::default();
    let (n, mut count) = (stops.len() as u32, 0);
    for y in rows {
        // How far the corner cuts into this row.
        let d = (top - y).max(y - low).clamp(0.0, q);
        let cut = q - (q * q - d * d).max(0.0).sqrt();
        let slant = lean * (1.0 - 2.0 * (y - r.top()) / r.height());
        for s in stops {
            let x = (s.0 + slant).clamp(r.left() + cut, r.right() - cut);
            m.colored_vertex(pos2(x, y), at(x - slant));
        }
        count += 1;
    }
    for y in 0..count - 1 { for x in 0..n - 1 {
        let i = y * n + x;
        m.add_triangle(i, i + 1, i + n);
        m.add_triangle(i + 1, i + n, i + n + 1);
    } }
    p.add(m);
}

/// One square per day, brighter for longer play. Weeks run left to right. Returns the clicked day.
pub fn heat(ui: &mut Ui, d: &[(i64, i64)]) -> Option<i64> {
    let first = d.first().map_or(0, |x| crate::util::local_time(x.0 + 43200).wDayOfWeek as usize);
    // Monday at the top.
    let lead = (first + 6) % 7;
    let weeks = (d.len() + lead).div_ceil(7);
    let s = ((ui.available_width() - 40.0) / weeks as f32).clamp(10.0, 24.0);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), (s * 7.0 + 4.0).max(170.0)), Sense::click());
    let o = r.left_top() + vec2(38.0, 2.0);
    for (i, n) in [(0, "Mon"), (2, "Wed"), (4, "Fri"), (6, "Sun")] {
        ui.painter().text(pos2(r.left(), o.y + s * (i as f32 + 0.5)), Align2::LEFT_CENTER, n, FontId::proportional(11.5), DIM);
    }
    let max = d.iter().map(|x| x.1).max().unwrap_or(0).max(3600) as f32;
    let mut tip = None;
    for (i, (day, secs)) in d.iter().enumerate() {
        let k = i + lead;
        let q = Rect::from_min_size(o + vec2((k / 7) as f32 * s, (k % 7) as f32 * s), Vec2::splat(s - 4.0));
        let v = (*secs as f32 / max).sqrt();
        ui.painter().rect_filled(q, 4.0, if *secs == 0 { Color32::from_rgb(28, 33, 60) } else { Color32::from_rgb(58, 44, 110).lerp_to_gamma(Color32::from_rgb(214, 170, 255), v) });
        if resp.interact_pointer_pos().or(resp.hover_pos()).is_some_and(|h| q.contains(h)) {
            ui.painter().rect_stroke(q, 4.0, Stroke::new(1.0, TEXT), StrokeKind::Outside);
            tip = Some((*day, format!("{}: {}", crate::util::fmt_date(*day + 43200), if *secs > 0 { crate::util::fmt_dur(*secs) } else { "nothing".into() })));
        }
    }
    let (day, t) = tip?;
    resp.on_hover_text_at_pointer(t).on_hover_cursor(CursorIcon::PointingHand).clicked().then_some(day)
}

pub fn heading(ui: &mut Ui, col: Color32, t: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(4.0, 18.0), Sense::hover());
        ui.painter().rect_filled(r, 2.0, col);
        ui.label(bold(t, 17.0));
    });
}

/// Press the middle mouse button and move up or down, as in a browser. Works in every
/// list that calls this. Returns true while it is active, so clicks are ignored.
pub fn auto_scroll(ui: &Ui) -> bool {
    #[derive(Clone, Copy)]
    struct S { from: Pos2, layer: Id, held: bool }
    let (id, ctx, me) = (Id::unique("autoscroll"), ui.ctx().clone(), ui.scope_id());
    let s = ctx.data(|d| d.get_temp::<Option<S>>(id)).flatten();
    let (pos, mid, mid_up, any, dt) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.button_pressed(PointerButton::Middle), i.pointer.button_released(PointerButton::Middle),
        i.pointer.button_pressed(PointerButton::Primary) || i.pointer.button_pressed(PointerButton::Secondary) || i.key_pressed(Key::Escape), i.stable_dt.min(0.05)));
    let set = |v: Option<S>| ctx.data_mut(|d| d.insert_temp(id, v));
    match (s, pos) {
        (None, Some(p)) if mid && ui.clip_rect().contains(p) => {
            set(Some(S { from: p, layer: me, held: true }));
            ctx.request_repaint();
            true
        }
        (Some(s), Some(p)) if s.layer == me => {
            let dy = p.y - s.from.y;
            // Held and dragged: letting go stops. Just tapped: it keeps going until a click.
            let stop = any || (mid && !s.held) || (mid_up && s.held && dy.abs() > 12.0);
            set(if stop { None } else { Some(S { held: s.held && !mid_up, ..s }) });
            if stop { return true }
            let v = (dy.abs() - 12.0).max(0.0);
            if v > 0.0 {
                let speed = (v * 6.0 + v * v * 0.05).min(6000.0) * dy.signum();
                ui.scroll_with_delta_animation(vec2(0.0, -speed * dt), style::ScrollAnimation::none());
            }
            let q = ctx.layer_painter(LayerId::new(Order::Foreground, id));
            q.circle(s.from, 15.0, PANEL.gamma_multiply(0.9), Stroke::new(1.5, CYAN));
            for k in [-1.0, 1.0] {
                q.add(Shape::convex_polygon(vec![s.from + vec2(-4.0, 5.0 * k), s.from + vec2(4.0, 5.0 * k), s.from + vec2(0.0, 10.0 * k)], TEXT, Stroke::NONE));
            }
            ctx.set_cursor_icon(CursorIcon::AllScroll);
            ctx.request_repaint();
            true
        }
        // The page it belonged to is gone.
        (Some(s), _) if s.layer != me && (any || mid) => { set(None); false }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_ten_levels_look_different() {
        let all: Vec<Crest> = (20..=100).step_by(10).map(|l| crest(l, 0.0)).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.gem);
            for b in &all[..i] { assert!(a.form != b.form || [a.feathers, a.crown, a.rays, a.moons] != [b.feathers, b.crown, b.rays, b.moons]) }
        }
        // One look and one name from 20 to 29, and a colour that moves. Below that it stands still.
        assert_eq!((crest(20, 5.0), rank(20)), (crest(29, 5.0), rank(29)));
        assert_ne!(crest(30, 0.0).edge, crest(30, 8.0).edge);
        for l in 1..20 { assert!(crest(l, 0.0) == crest(l, 8.0) && !crest(l, 0.0).gem && rank(l) != rank(20)) }
        let names: std::collections::HashSet<&str> = (1..=150).map(rank).collect();
        assert_eq!(names.len(), 14);
        for f in [Form::Hexagon, Form::Diamond, Form::Shield, Form::Octagon, Form::Burst, Form::Round] { assert!(corners(f).iter().all(|v| v.length() * 51.0 < 63.0), "{f:?} fits on the card") }
    }
    /// It has to stay cheap: it is drawn many times a second.
    #[test]
    fn ink_stays_inside_and_moves() {
        let ctx = Context::default();
        let r = Rect::from_min_size(pos2(10.0, 10.0), vec2(1000.0, 168.0));
        let draw = |t: f32| {
            let mut out = ctx.run_ui(RawInput::default(), |ui| ink(&ui.painter().with_clip_rect(Rect::EVERYTHING), r, 20.0, 80.0, CYAN, t));
            out.textures_delta.clear();
            out.shapes.into_iter().find_map(|s| if let Shape::Mesh(m) = s.shape { Some(m) } else { None }).unwrap()
        };
        let (a, b) = (draw(1.0), draw(3.0));
        assert!(a.vertices.len() < 9000 && a.vertices.iter().all(|v| r.contains(v.pos)));
        assert_ne!(a.vertices, b.vertices);
        assert!(a.vertices.iter().filter(|v| v.pos.distance(r.center()) < 3.0).all(|v| v.color == Color32::TRANSPARENT), "the middle stays clear");
    }
    /// Drives a real list with a pretend mouse.
    #[test]
    fn middle_mouse_scrolls_and_stops() {
        let ctx = Context::default();
        let mut t = 0.0;
        let (mut off, mut active) = (0.0, false);
        let mut frame = |ev: Vec<Event>| {
            t += 0.016;
            let i = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))), time: Some(t), events: ev, ..Default::default() };
            let mut out = ctx.run_ui(i, |ui| {
                let o = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    active = auto_scroll(ui);
                    ui.allocate_space(vec2(300.0, 9000.0));
                });
                off = o.state.clamped_offset().y;
            });
            out.textures_delta.clear();
            (off, active)
        };
        let at = pos2(200.0, 100.0);
        let btn = |b, pos, pressed| Event::PointerButton { pos, button: b, pressed, modifiers: Modifiers::NONE };
        for _ in 0..3 { frame(vec![Event::PointerMoved(at)]); }
        assert!(!frame(vec![]).1);
        // Tap, move down: it keeps rolling until a click.
        frame(vec![btn(PointerButton::Middle, at, true)]);
        frame(vec![btn(PointerButton::Middle, at, false)]);
        let low = pos2(200.0, 220.0);
        frame(vec![Event::PointerMoved(low)]);
        for _ in 0..30 { frame(vec![]); }
        let (a, on) = frame(vec![]);
        assert!(a > 100.0 && on, "{a}");
        frame(vec![Event::PointerMoved(pos2(200.0, 20.0))]);
        for _ in 0..10 { frame(vec![]); }
        assert!(frame(vec![]).0 < a, "moving up goes back up");
        assert!(frame(vec![btn(PointerButton::Primary, low, true)]).1, "the click that stops it opens nothing");
        frame(vec![btn(PointerButton::Primary, low, false)]);
        for _ in 0..5 { frame(vec![]); }
        let (b, on) = frame(vec![]);
        assert!(!on && frame(vec![]).0 == b);
    }
    #[test]
    fn springs_settle() {
        assert_eq!(spring(-1.0), 0.0);
        let top = (0..200).map(|i| spring(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!(top > 1.02 && top < 1.12, "{top}");
        assert!((spring(ENTER - 0.3) - 1.0).abs() < 0.01);
        assert_eq!((count(1000, 0.0), count(1000, 0.8), count(1000, 9.0)), (0, 1000, 1000));
    }
    #[test]
    fn new_year_comes_and_goes_every_year() {
        let first = crate::util::civil(20_818);
        assert_eq!(first, (2026, 12, 31));
        for (from, year) in [(20_818, 2027), (20_818 + 365, 2028), (20_818 + 365 + 366, 2029)] {
            // 20_818 + n is 31 December: four days before it begins, seven after it ends.
            for (d, on) in [(-5, false), (-4, true), (0, true), (1, true), (7, true), (8, false), (180, false)] {
                assert_eq!(new_year(from + d), on.then_some(year), "{year} {d}");
            }
        }
        let at = |d: i64, h: i64, m: i64| new_year_line((20_818 + d) * 86400 + h * 3600 + m * 60, 2027);
        assert_eq!((at(-4, 9, 0), at(-1, 23, 0)), ("2027 in 5 days".into(), "2027 in 2 days".into()));
        assert_eq!((at(0, 17, 50), at(0, 23, 59)), ("2027 in 6h 10m".into(), "2027 in 1m".into()));
        assert_eq!(at(1, 0, 0), "Happy 2027");
    }
    /// Every moment of it can be drawn, for every rank, and the badge ends where it began.
    #[test]
    fn a_level_up_draws_from_start_to_end() {
        let ctx = Context::default();
        let mut f = FontDefinitions::default();
        let base = f.families[&FontFamily::Proportional].clone();
        for n in ["bold", "head"] { f.families.insert(FontFamily::Name(n.into()), base.clone()); }
        ctx.set_fonts(f);
        let full = Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 760.0));
        for lv in [2, 6, 10, 15, 21, 31, 120] {
            for i in 0..=48 {
                let u = i as f32 * 0.1;
                let mut out = ctx.run_ui(RawInput { screen_rect: Some(full), ..Default::default() }, |ui| { level_up(ui.ctx(), pos2(300.0, 120.0), u, 0.0, lv - 1, lv, 5000); });
                out.textures_delta.clear();
                let drawn: usize = out.shapes.iter().map(|s| if let Shape::Mesh(m) = &s.shape { m.vertices.iter().for_each(|v| assert!(v.pos.x.is_finite() && v.pos.y.is_finite())); m.vertices.len() } else { 1 }).sum();
                assert!(if u < LAND { drawn > 50 && drawn < 5000 } else { drawn < 5 }, "{lv} {u} {drawn}");
            }
        }
        assert!(RISE < BREAK && BREAK < BACK && BACK < LAND && LAND < LEVEL_UP);
    }
    #[test]
    fn levels() {
        assert_eq!(level(0), (1, 0.0, 3600));
        assert_eq!(level(3600).0, 2);
        let (l, f, left) = level(100 * 3600 + 1800);
        assert_eq!((l, left), (11, 20 * 3600 + 1800));
        assert!(f > 0.0 && f < 0.1);
    }
}
