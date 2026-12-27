//! The decorative side: neon colours, moving light, the level badge and the neon road.
//! Everything is a handful of lines and small meshes, no video and no shaders.
use crate::ui::{BG, DIM, LINE, PANEL, TEXT, WARM, bold, glow};
use eframe::egui::*;

pub const CYAN: Color32 = Color32::from_rgb(64, 224, 255);
pub const PINK: Color32 = Color32::from_rgb(255, 92, 205);
pub const VIOLET: Color32 = Color32::from_rgb(158, 116, 255);

/// Seconds for slow movement; stands still when movement is off or the window is not in use.
pub fn clock(ctx: &Context, on: bool) -> f32 {
    let id = Id::unique("fx-clock");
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
    for y in &ys {
        for x in &xs {
            // Distance to the rounded edge, inwards.
            let q = vec2((x - c.x).abs() - half.x + round, (y - c.y).abs() - half.y + round);
            let d = round - vec2(q.x.max(0.0), q.y.max(0.0)).length() - q.x.max(q.y).min(0.0);
            let mut out = Color32::TRANSPARENT;
            if d > -0.5 && d < reach {
                let (u, v) = (x * 0.013, y * 0.013);
                // Bending the space the noise lives in is what makes it curl.
                let (a, b) = (noise(u, v, t * 0.17), noise(u + 7.3, v + 2.1, t * 0.17));
                let n = 0.65 * noise(u * 1.5 + 2.6 * a, v * 1.5 + 2.6 * b - t * 0.07, t * 0.22) + 0.35 * noise(u * 3.7 + 3.0 * b, v * 3.7 + 3.0 * a, t * 0.31);
                let k = d.max(0.0) / reach;
                let s = ((n * 1.55 - 0.32 - k) / 0.55).clamp(0.0, 1.0);
                let s = s * s * (3.0 - 2.0 * s) * (1.0 - k);
                let hue = if a < 0.5 { col.lerp_to_gamma(deep, 1.0 - 2.0 * a) } else { col.lerp_to_gamma(light, 2.0 * a - 1.0) };
                out = hue.gamma_multiply(0.88 * s);
            }
            m.colored_vertex(pos2(*x, *y), out);
        }
    }
    let w = xs.len() as u32;
    for j in 0..ys.len() as u32 - 1 {
        for i in 0..w - 1 {
            let a = j * w + i;
            if [a, a + 1, a + w, a + w + 1].iter().all(|k| m.vertices[*k as usize].color == Color32::TRANSPARENT) { continue }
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
        15..=20 => "Boss Hunter",
        21..=30 => "Raid Leader",
        _ => "Final Boss",
    }
}

/// The player card: level, progress to the next one and a day streak.
pub fn player_card(ui: &mut Ui, secs: i64, streak: i64, t: f32) {
    let (lv, frac, left) = level(secs);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 128.0), Sense::hover());
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    p.rect_filled(r, 18.0, PANEL.gamma_multiply(0.92));
    glow(&p, pos2(r.left() + 78.0, r.center().y), 98.0, VIOLET.gamma_multiply(0.42));
    glow(&p, pos2(r.right() - 130.0, r.center().y - 10.0), 130.0, PINK.gamma_multiply(0.16));
    p.rect_stroke(r, 18.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let c = pos2(r.left() + 76.0, r.center().y);
    let hex = |k: f32| (0..6).map(|i| { let a = (i as f32 * 60.0 - 90.0).to_radians(); c + vec2(a.cos(), a.sin()) * k }).collect::<Vec<_>>();
    p.add(Shape::convex_polygon(hex(45.0), BG, Stroke::new(2.0, VIOLET)));
    let ring = hex(51.0);
    for i in 0..6 {
        // One bright side travels round the badge.
        let k = 0.5 + 0.5 * (t * 0.9 - i as f32 * 1.047).cos();
        p.line_segment([ring[i], ring[(i + 1) % 6]], Stroke::new(1.5, CYAN.gamma_multiply(0.15 + 0.75 * k * k)));
    }
    p.text(c - vec2(0.0, 23.0), Align2::CENTER_CENTER, "LEVEL", FontId::new(11.0, FontFamily::Name("bold".into())), DIM);
    p.text(c + vec2(0.0, 6.0), Align2::CENTER_CENTER, lv.to_string(), FontId::new(33.0, FontFamily::Name("head".into())), TEXT);
    let x = r.left() + 158.0;
    p.text(pos2(x, r.top() + 22.0), Align2::LEFT_TOP, rank(lv), FontId::new(25.0, FontFamily::Name("head".into())), TEXT);
    let sub = format!("{} played in total{}", crate::util::fmt_dur(secs), if streak > 1 { format!("  ·  {streak} days in a row") } else { String::new() });
    p.text(pos2(x, r.top() + 56.0), Align2::LEFT_TOP, sub, FontId::proportional(14.0), WARM);
    let bar = Rect::from_min_max(pos2(x, r.bottom() - 36.0), pos2(r.right() - 190.0, r.bottom() - 26.0));
    p.rect_filled(bar, 5.0, BG);
    let mut f = bar;
    f.set_width((bar.width() * frac).max(6.0));
    blend(&p, f, CYAN, PINK, false);
    glow(&p, f.right_center(), 26.0, PINK.gamma_multiply(0.7));
    p.text(pos2(bar.right() + 16.0, bar.center().y), Align2::LEFT_CENTER, format!("{} to level {}", crate::util::fmt_dur(left), lv + 1), FontId::proportional(13.0), DIM);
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
                off = o.state.offset().y;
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
    fn levels() {
        assert_eq!(level(0), (1, 0.0, 3600));
        assert_eq!(level(3600).0, 2);
        let (l, f, left) = level(100 * 3600 + 1800);
        assert_eq!((l, left), (11, 20 * 3600 + 1800));
        assert!(f > 0.0 && f < 0.1);
    }
}
