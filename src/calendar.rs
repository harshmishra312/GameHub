//! What was played when: the week in the dashboard, and the full page with days and weeks.
//! A "day" here is a number: whole days since 1970 in local time.
use super::*;
use crate::db::Slot;
use std::rc::Rc;

const HOUR: f32 = 48.0;

/// The part of a session that falls on one day, with its place beside others at the same time.
pub struct Piece {
    pub slot: usize,
    pub day: i64,
    pub from: i64,
    pub to: i64,
    pub lane: usize,
    pub lanes: usize,
}
/// `least` is the smallest length (seconds) a piece is drawn with, so short ones don't overlap.
pub fn pieces(v: &[Slot], off: i64, first: i64, days: i64, least: i64) -> Vec<Piece> {
    let mut out: Vec<Piece> = v.iter().enumerate().flat_map(|(i, s)| split_days(s.start, s.secs, off).into_iter().map(move |(day, from, to)| Piece { slot: i, day, from, to, lane: 0, lanes: 1 }))
        .filter(|p| (first..first + days).contains(&p.day)).collect();
    out.sort_by_key(|p| (p.day, p.from));
    let mut i = 0;
    while i < out.len() {
        // A run of pieces that touch each other shares the width.
        let (day, mut ends, mut j) = (out[i].day, Vec::<i64>::new(), i);
        while j < out.len() && out[j].day == day && (j == i || out[j].from < *ends.iter().max().unwrap()) {
            let end = out[j].to.max(out[j].from + least);
            let lane = ends.iter().position(|e| *e <= out[j].from).unwrap_or(ends.len());
            if lane == ends.len() { ends.push(end) } else { ends[lane] = end }
            out[j].lane = lane;
            j += 1;
        }
        for p in &mut out[i..j] { p.lanes = ends.len() }
        i = j;
    }
    out
}

fn when(s: &Slot, off: i64) -> String {
    let t = |x: i64| fmt_ampm((x + off).rem_euclid(86400));
    format!("{} – {}", t(s.start), if s.playing { "now".into() } else { t(s.start + s.secs) })
}
fn details(s: &Slot) -> Vec<String> {
    let mut v = vec![];
    if let Some(m) = s.launch_ms { v.push(format!("started in {}", fmt_ms(m))) }
    if !s.mates.is_empty() {
        v.push(format!("with {}", s.mates.iter().map(|(n, m)| match m { Some(m) if *m >= 1.0 => format!("{n} ({})", fmt_dur((*m * 60.0) as i64)), _ => n.clone() }).collect::<Vec<_>>().join(", ")));
    }
    v
}
/// The parts of a piece in the background, as seconds of its day.
fn behind(s: &Slot, p: &Piece, off: i64) -> Vec<(i64, i64)> {
    let z = s.start + off - p.day * 86400;
    s.gaps().into_iter().map(|(a, b)| ((a + z).max(p.from), (b + z).min(p.to))).filter(|(a, b)| b > a).collect()
}
/// 2027-01-31
pub fn iso(day: i64) -> String { let (y, m, d) = civil(day); format!("{y}-{m:02}-{d:02}") }
/// Sessions as text a program can read. `v` has the shown name of each game.
fn export_text(v: &[(String, Slot)], first: i64, days: i64, off: i64) -> String {
    let at = |t: i64| { let t = t + off; format!("{} {:02}:{:02}", iso(t.div_euclid(86400)), t.rem_euclid(86400) / 3600, t.rem_euclid(3600) / 60) };
    let len = |s: i64| format!("{}:{:02}", s / 3600, s % 3600 / 60);
    let safe = |t: &str| t.replace('|', "\\|").replace(['\r', '\n'], " ");
    let mut sums: HashMap<&str, (i64, i64)> = HashMap::new();
    for (n, s) in v { let x = sums.entry(n).or_default(); x.0 += s.secs; x.1 += 1; }
    let mut sums: Vec<_> = sums.into_iter().collect();
    sums.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    let mut t = format!("# Games played from {} to {}\n\n- Made by GameHub. Times are local (UTC{}{:02}:{:02}), lengths are hours:minutes.\n- {} sessions, {} in total\n- A session that runs past the first or last midnight is listed whole.\n\n## Per game\n\n| Game | Played | Sessions |\n|---|---|---|\n",
        iso(first), iso(first + days - 1), if off < 0 { '-' } else { '+' }, off.abs() / 3600, off.abs() % 3600 / 60, v.len(), len(v.iter().map(|x| x.1.secs).sum()));
    for (n, (s, c)) in sums { t += &format!("| {} | {} | {c} |\n", safe(n), len(s)) }
    t += "\n## Every session\n\n| Game | From | To | Length | In the background | Played with |\n|---|---|---|---|---|---|\n";
    for (n, s) in v {
        let mates = s.mates.iter().map(|m| safe(&m.0)).collect::<Vec<_>>().join(", ");
        t += &format!("| {} | {} | {} | {} | {} | {mates} |\n", safe(n), at(s.start), if s.playing { "still playing".into() } else { at(s.start + s.secs) }, len(s.secs), len(s.behind()));
    }
    t
}
/// Day, month and year to choose from.
fn date_row(ui: &mut Ui, key: &str, day: &mut i64, from: i64, to: i64) {
    let (mut y, mut m, mut d) = civil(*day);
    let long = |y, m| if m == 12 { 31 } else { from_civil(y, m + 1, 1) - from_civil(y, m, 1) };
    ui.horizontal(|ui| {
        ui.add_sized([44.0, 30.0], Label::new(dim(key)));
        ComboBox::from_id_salt((key, "d")).width(64.0).selected_text(d.to_string()).show_ui(ui, |ui| for x in 1..=long(y, m) { ui.selectable_value(&mut d, x, x.to_string()); });
        ComboBox::from_id_salt((key, "m")).width(124.0).selected_text(MONTHS_LONG[m as usize - 1]).show_ui(ui, |ui| for x in 1..=12 { ui.selectable_value(&mut m, x, MONTHS_LONG[x as usize - 1]); });
        ComboBox::from_id_salt((key, "y")).width(84.0).selected_text(y.to_string()).show_ui(ui, |ui| for x in civil(from).0..=civil(to).0 { ui.selectable_value(&mut y, x, x.to_string()); });
    });
    *day = from_civil(y, m, d.min(long(y, m))).clamp(from, to);
}
const GRAY: Color32 = Color32::from_rgb(98, 102, 118);
pub fn round_arrow(ui: &mut Ui, right: bool, on: bool, tip: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), if on { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, on, tip));
    let hot = on && (resp.hovered() || resp.has_focus());
    let (c, k) = (r.center(), if right { 1.0 } else { -1.0 });
    ui.painter().circle(c, 14.0, if hot { HOVER } else { CARD.gamma_multiply(if on { 0.9 } else { 0.3 }) }, Stroke::new(1.0, if hot { fx::VIOLET } else { LINE }));
    ui.painter().add(Shape::line(vec![c + vec2(-2.0 * k, -5.0), c + vec2(3.0 * k, 0.0), c + vec2(-2.0 * k, 5.0)], Stroke::new(2.0, if on { TEXT } else { LINE })));
    on && resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

impl App {
    pub(super) fn today() -> i64 {
        (now() + utc_offset()) / 86400
    }
    fn slots(&mut self, first: i64, days: i64) -> Rc<Vec<Slot>> {
        let off = utc_offset();
        let v = match self.cal.get(&(first, days)) {
            Some(v) => v.clone(),
            None => {
                if self.cal.len() > 20 { self.cal.clear() }
                let v = Rc::new(self.db.slots(first * 86400 - off, (first + days) * 86400 - off).unwrap_or_default());
                self.cal.insert((first, days), v.clone());
                v
            }
        };
        // The running session grows without asking the database.
        let Some(l) = self.live.filter(|_| first + days > Self::today()) else { return v };
        let Some(i) = v.iter().enumerate().filter(|(_, s)| s.game == l.id).max_by_key(|(_, s)| s.id).map(|x| x.0) else { return v };
        let mut w = (*v).clone();
        w[i].secs += l.now() - l.base;
        // Not known yet where this bit was spent, so it is not called background.
        if let Some(f) = &mut w[i].front { *f += l.now() - l.base }
        w[i].playing = true;
        Rc::new(w)
    }
    fn unseen(&self, s: &Slot) -> bool {
        self.secret.contains(&s.name.to_lowercase()) || self.game(s.game).is_some_and(|g| g.hidden)
    }
    /// What may be drawn: all of it, or without the hidden games if the person wants them left out.
    fn drawn(&self, v: &Rc<Vec<Slot>>) -> Rc<Vec<Slot>> {
        if self.set.show_hidden || !v.iter().any(|s| self.unseen(s)) { return v.clone() }
        Rc::new(v.iter().filter(|s| !self.unseen(s)).cloned().collect())
    }
    /// Colour and shown name. Games the person hides are there, but unnamed.
    fn face(&mut self, s: &Slot) -> (Option<Game>, String, Color32) {
        if self.unseen(s) { return (None, HIDDEN.into(), DIM) }
        match self.game(s.game).cloned() {
            Some(g) => {
                self.icon(g.id, &g.exe);
                let c = self.tints.get(&g.id).copied().unwrap_or(ACCENT);
                (Some(g), s.name.clone(), c)
            }
            None => (None, s.name.clone(), ACCENT),
        }
    }
    pub(super) fn open_day(&mut self, day: i64, week: bool) {
        self.page = Page::Calendar;
        self.go_day(day);
        self.cal_week = week;
    }
    /// What goes into the file: as in the calendar, so hidden games are unnamed or left out.
    fn exported(&mut self, first: i64, days: i64) -> Vec<(String, Slot)> {
        let v = self.slots(first, days);
        let mut v: Vec<(String, Slot)> = self.drawn(&v).iter().map(|s| if self.unseen(s) { (HIDDEN.into(), Slot { mates: vec![], ..s.clone() }) } else { (s.name.clone(), s.clone()) }).collect();
        v.sort_by_key(|x| x.1.start);
        v
    }
    pub(super) fn export(&mut self, first: i64, days: i64, to: &Path) {
        let t = export_text(&self.exported(first, days), first, days, utc_offset());
        match std::fs::write(to, t) {
            Ok(()) => { self.export = None; self.did(format!("Saved as {}", to.file_name().unwrap_or_default().to_string_lossy())) }
            Err(e) => self.say(format!("Could not save the file: {e}"), BAD),
        }
    }
    /// Chooses the days for the file.
    fn export_box(&mut self, ui: &mut Ui) {
        let Some((mut a, mut b)) = self.export else { return };
        let today = Self::today();
        let begin = self.db.first_session().map_or(today, |f| (f + utc_offset()).div_euclid(86400)).min(today);
        (a, b) = (a.max(begin), b.clamp(begin, today));
        let (mut save, mut close) = (false, false);
        let m = Modal::new(Id::unique("export")).frame(popup()).show(ui.ctx(), |ui| {
            ui.set_width(430.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.label(bold("Export the calendar", 20.0));
            ui.horizontal(|ui| for (n, from) in [("7 days", today - 6), ("30 days", today - 29), ("This year", from_civil(civil(today).0, 1, 1)), ("Everything", begin)] {
                // Longer than there is anything: that is "Everything".
                if from <= begin && n != "Everything" { continue }
                if ui.selectable_label(a == from && b == today, n).clicked() { (a, b) = (from, today) }
            });
            date_row(ui, "From", &mut a, begin, today);
            date_row(ui, "To", &mut b, begin, today);
            let v = if a <= b { self.exported(a, b - a + 1) } else { vec![] };
            ui.label(dim(if a > b { "The first day is after the last one.".into() } else if v.is_empty() { "Nothing was played in these days.".into() } else { format!("{} session{}, {}", v.len(), if v.len() == 1 { "" } else { "s" }, fmt_dur(v.iter().map(|x| x.1.secs).sum())) }));
            ui.horizontal(|ui| {
                save = primary(ui, !v.is_empty(), "Save as…");
                close = ui.button("Cancel").clicked();
            });
        });
        self.export = Some((a, b)).filter(|_| !close && !m.should_close());
        if save { self.bg.pick(Pick::Export(a, b - a + 1), false) }
    }
    fn go_day(&mut self, day: i64) {
        self.cal_day = day.min(Self::today());
        let (y, m, _) = civil(self.cal_day);
        self.cal_month = (y, m);
        self.cal_jump = true;
    }

    /// The dashboard's right-hand capsule: the week by the hour, or the last 18 weeks.
    pub(super) fn side_card(&mut self, ui: &mut Ui, year: &[(i64, i64)]) {
        const H: f32 = 206.0;
        card(ui, |ui| {
            let x = ui.ctx().animate_bool_with_time(Id::unique("dash-slide"), self.dash_weeks, 0.28);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), H), Sense::hover());
            let far = r.width() + 40.0;
            for (k, dx) in [(0, -x * far), (1, (1.0 - x) * far)] {
                if dx.abs() >= far - 0.5 { continue }
                let mut c = ui.new_child(UiBuilder::new().id_salt(("slide", k)).max_rect(r.translate(vec2(dx, 0.0))));
                c.set_clip_rect(r.expand2(vec2(4.0, 2.0)).intersect(ui.clip_rect()));
                if k == 0 { self.strip(&mut c) } else {
                    fx::heading(&mut c, fx::VIOLET, "Last 18 weeks");
                    if let Some(ts) = fx::heat(&mut c, year) { self.show_day(ts) }
                }
            }
            ui.horizontal(|ui| {
                let other = if self.dash_weeks { "Calendar" } else { "Last 18 weeks" };
                let mut flip = round_arrow(ui, false, true, other);
                let c = ui.cursor().left() + (ui.available_width() - 30.0) / 2.0;
                let y = ui.max_rect().top() + 15.0;
                for (i, on) in [(0, 1.0 - x), (1, x)] {
                    ui.painter().circle_filled(pos2(c - 6.0 + 12.0 * i as f32, y), 3.0 + on, LINE.lerp_to_gamma(fx::VIOLET, on));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| flip |= round_arrow(ui, true, true, other));
                if flip { self.dash_weeks = !self.dash_weeks }
            });
        });
    }
    /// A bar or square was clicked: bring that day up in the small calendar.
    pub(super) fn show_day(&mut self, ts: i64) {
        self.strip_day = Some((ts + utc_offset()) / 86400);
        self.dash_weeks = false;
    }

    /// Seven days as rows, midnight to midnight from left to right.
    fn strip(&mut self, ui: &mut Ui) {
        let (today, off) = (Self::today(), utc_offset());
        let pick = self.strip_day.unwrap_or(today).min(today);
        let first = today - 7 * ((today - pick) / 7) - 6;
        let v = self.slots(first, 7);
        let v = self.drawn(&v);
        ui.horizontal(|ui| {
            fx::heading(ui, fx::VIOLET, "Calendar");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(dim(fmt_span(first, first + 6))));
        });
        let r = ui.available_rect_before_wrap();
        let f = FontId::proportional(12.0);
        let plot = Rect::from_min_max(r.min + vec2(82.0, 0.0), r.max - vec2(8.0, 18.0));
        let h = plot.height() / 7.0;
        let at = |s: i64| plot.left() + plot.width() * s as f32 / 86400.0;
        let mut go = None;
        for i in 0..7 {
            let day = first + i;
            let row = Rect::from_min_size(pos2(r.left(), plot.top() + h * i as f32), vec2(r.width(), h));
            let resp = ui.interact(row, ui.scope_id().with(("day", i)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, fmt_day(day)));
            let on = self.strip_day == Some(day);
            if on || resp.hovered() { ui.painter().rect_filled(row.expand2(vec2(2.0, 0.0)), 6.0, if on { fx::VIOLET.gamma_multiply(0.22) } else { HOVER.gamma_multiply(0.5) }); }
            ui.painter().text(row.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, fmt_day(day), f.clone(), if on { TEXT } else if day == today { WARM } else { DIM });
            ui.painter().rect_filled(Rect::from_min_max(pos2(plot.left(), row.top() + 3.0), pos2(plot.right(), row.bottom() - 3.0)), 4.0, BG.gamma_multiply(0.55));
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { go = Some(day) }
        }
        for k in 0..=4 {
            let x = at(k * 21600);
            ui.painter().vline(x, plot.y_range(), Stroke::new(1.0, LINE.gamma_multiply(0.8)));
            ui.painter().text(pos2(x, plot.bottom() + 4.0), if k == 4 { Align2::RIGHT_TOP } else { Align2::CENTER_TOP }, ["12 AM", "6 AM", "12 PM", "6 PM", "12 AM"][k as usize], f.clone(), DIM);
        }
        let mouse = ui.input(|i| i.pointer.hover_pos()).filter(|p| ui.clip_rect().contains(*p));
        let mut tip = None;
        for p in pieces(&v, off, first, 7, 0) {
            let s = &v[p.slot];
            let (g, name, col) = self.face(s);
            let (top, lh) = (plot.top() + h * (p.day - first) as f32 + 3.0, (h - 6.0) / p.lanes as f32);
            let mut b = Rect::from_min_max(pos2(at(p.from), top + lh * p.lane as f32), pos2(at(p.to), top + lh * (p.lane + 1) as f32));
            b.max.x = b.max.x.max(b.min.x + 4.0);
            // Each day fills in from left to right.
            let grow = fx::ease((self.since - 0.05 * (p.day - first) as f32) / 0.6);
            b.max.x = b.min.x + b.width() * grow;
            let hot = mouse.is_some_and(|m| b.expand(1.0).contains(m));
            ui.painter().rect_filled(b, 4.0, col.gamma_multiply(if hot { 1.0 } else { 0.75 }));
            for (x, y) in behind(s, &p, off) {
                ui.painter().with_clip_rect(b.intersect(ui.clip_rect())).rect_filled(Rect::from_x_y_ranges(at(x)..=at(y).max(at(x) + 1.0), b.y_range()), 0.0, GRAY.gamma_multiply(grow));
            }
            if let Some(g) = g.filter(|_| b.width() > 24.0 && p.lanes == 1) { self.paint_icon(ui, Rect::from_center_size(pos2(b.left() + 11.0, b.center().y), Vec2::splat(15.0)), &g) }
            if hot { tip = Some(format!("{name}\n{}\n{}", when(s, off), spent(s.secs, s.behind()))) }
        }
        if let Some(t) = tip { ui.interact(plot, ui.scope_id().with("tip"), Sense::hover()).on_hover_text_at_pointer(t); }
        if let Some(d) = go { self.open_day(d, false) }
    }

    pub(super) fn calendar(&mut self, ui: &mut Ui) {
        let (today, off) = (Self::today(), utc_offset());
        if self.shown != Page::Calendar && !self.cal_jump { self.cal_jump = true }
        let monday = |d: i64| d - (d + 3).rem_euclid(7);
        let range = |a: &App| if a.cal_week { (monday(a.cal_day), 7) } else { (a.cal_day, 1) };
        let (first, days) = range(self);
        ui.horizontal(|ui| {
            self.back_here(ui);
            ui.label(bold("Calendar", 24.0));
            ui.add_space(12.0);
            for (w, n) in [(false, "Day"), (true, "Week")] {
                if ui.selectable_label(self.cal_week == w, n).clicked() && self.cal_week != w { self.cal_week = w; self.cal_jump = true }
            }
            ui.add_space(10.0);
            if round_arrow(ui, false, true, "Earlier") { self.go_day(self.cal_day - days) }
            if round_arrow(ui, true, first + days <= today, "Later") { self.go_day(self.cal_day + days) }
            ui.add_space(4.0);
            ui.label(bold(if self.cal_week { fmt_span(first, first + 6) } else { fmt_day_long(first) }, 17.0));
            if !(first..first + days).contains(&today) {
                ui.add_space(6.0);
                if ui.button("Today").clicked() { self.go_day(today) }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                if ui.button("Export…").clicked() { self.export = Some((first, (first + days - 1).min(today))) }
            });
        });
        self.export_box(ui);
        ui.add_space(6.0);
        // A click above may just have changed it.
        let (first, days) = range(self);
        let v = self.slots(first, days);
        let all = ui.available_rect_before_wrap();
        let side = if all.width() > 720.0 { 276.0 } else { 0.0 };
        let left = Rect::from_min_max(all.min, pos2(all.right() - side - if side > 0.0 { 28.0 } else { 14.0 }, all.bottom()));
        // The totals count everything, also what isn't drawn.
        let mut sums = vec![0i64; days as usize];
        for p in pieces(&v, off, first, days, 0) { sums[(p.day - first) as usize] += p.to - p.from }
        let none = v.is_empty();
        let v = self.drawn(&v);
        let ps = pieces(&v, off, first, days, (22.0 / HOUR * 3600.0) as i64);
        let mut c = ui.new_child(UiBuilder::new().id_salt("grid").max_rect(left));
        if none && !self.cal_week { self.quiet(&mut c) } else { self.grid(&mut c, &v, &ps, &sums, first, days) }
        if side > 0.0 {
            let mut c = ui.new_child(UiBuilder::new().id_salt("side").max_rect(Rect::from_min_max(pos2(all.right() - side - 14.0, all.top()), all.max)));
            ScrollArea::vertical().id_salt("cal-side").auto_shrink(false).show(&mut c, |ui| {
                ui.set_width(side);
                ui.spacing_mut().item_spacing.y = 10.0;
                self.month(ui, first, days);
                self.day_games(ui, &v, &ps, sums.iter().sum(), days);
            });
        }
        ui.advance_cursor_after_rect(all);
    }
    fn quiet(&mut self, ui: &mut Ui) {
        self.at = 0.0;
        let h = (ui.available_height() * 0.45).min(280.0);
        ui.add_space((ui.available_height() - h - 60.0).max(0.0) / 2.5);
        if let Some(t) = self.art("calendar-empty").or_else(|| self.art("empty")) {
            let s = t.resolution_vec2();
            ui.vertical_centered(|ui| ui.image((t.id(), vec2(h * s.x / s.y, h))));
        }
        ui.vertical_centered(|ui| ui.label(bold("Nothing played this day", 18.0)));
    }

    /// Hours run down the page, one column per day.
    fn grid(&mut self, ui: &mut Ui, v: &[Slot], ps: &[Piece], sums: &[i64], first: i64, days: i64) {
        const GUTTER: f32 = 56.0;
        let (today, off) = (Self::today(), utc_offset());
        let w = ui.available_width() - 12.0;
        let cw = (w - GUTTER) / days as f32;
        let (head, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
        let mut go = None;
        for i in 0..days {
            let day = first + i;
            let sum = sums[i as usize];
            let r = Rect::from_min_size(pos2(head.left() + GUTTER + cw * i as f32, head.top()), vec2(cw, 58.0)).shrink2(vec2(3.0, 0.0));
            let resp = ui.interact(r, ui.scope_id().with(("head", i)), if days > 1 && day <= today { Sense::click() } else { Sense::hover() });
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, fmt_day_long(day)));
            let hot = days > 1 && day <= today && resp.hovered();
            let p = ui.painter();
            p.rect(r, 12.0, PANEL.gamma_multiply(0.86).lerp_to_gamma(HOVER, if hot { 0.6 } else { 0.0 }), Stroke::new(1.0, if day == today { WARM.gamma_multiply(0.8) } else { LINE }), StrokeKind::Inside);
            let (_, _, d) = civil(day);
            let ink = if day > today { DIM.gamma_multiply(0.6) } else { TEXT };
            let name = if day == today { WARM } else { DIM };
            let (bf, hf) = (FontId::new(13.5, FontFamily::Name("bold".into())), FontFamily::Name("head".into()));
            if days == 1 {
                p.text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, d.to_string(), FontId::new(27.0, hf), ink);
                p.text(r.left_center() + vec2(48.0, -9.0), Align2::LEFT_CENTER, WEEKDAYS_LONG[weekday(day)], bf, name);
                p.text(r.left_center() + vec2(48.0, 9.0), Align2::LEFT_CENTER, if sum > 0 { fmt_dur(sum) } else { "–".into() }, FontId::proportional(13.0), fx::CYAN);
            } else {
                p.text(pos2(r.center().x - 1.0, r.top() + 20.0), Align2::RIGHT_CENTER, WEEKDAYS[weekday(day)], bf, name);
                p.text(pos2(r.center().x + 6.0, r.top() + 20.0), Align2::LEFT_CENTER, d.to_string(), FontId::new(20.0, hf), ink);
                p.text(pos2(r.center().x, r.top() + 42.0), Align2::CENTER_CENTER, if sum > 0 { fmt_dur(sum) } else { "–".into() }, FontId::proportional(13.0), if sum > 0 { fx::CYAN } else { LINE });
            }
            if hot && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { go = Some(day) }
        }
        let mut area = self.area("calendar");
        if std::mem::take(&mut self.cal_jump) {
            // Start at the first thing played, or around now.
            let t = ps.iter().map(|p| p.from).min().unwrap_or((now() + off).rem_euclid(86400) - 7200);
            area = area.vertical_scroll_offset((t as f32 / 3600.0 * HOUR - 26.0).max(0.0));
        }
        let mut open = None;
        let out = area.show(ui, |ui| {
            let rolling = fx::auto_scroll(ui);
            let (r, _) = ui.allocate_exact_size(vec2(w, HOUR * 24.0 + 24.0), Sense::hover());
            let top = r.top() + 10.0;
            let y = |s: i64| top + s as f32 / 3600.0 * HOUR;
            let body = Rect::from_min_max(pos2(r.left() + GUTTER, top), pos2(r.right(), y(86400)));
            // Reaches behind the hours too, so they stay readable on the picture.
            ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() - 4.0, r.top()), pos2(body.right(), r.bottom() - 4.0)), 12.0, PANEL.gamma_multiply(0.8));
            if (first..first + days).contains(&today) && days > 1 {
                ui.painter().rect_filled(Rect::from_min_size(pos2(body.left() + cw * (today - first) as f32, top), vec2(cw, body.height())), 0.0, WARM.gamma_multiply(0.04));
            }
            for h in 0..=24 {
                ui.painter().hline(body.x_range(), y(h * 3600), Stroke::new(1.0, LINE.gamma_multiply(if h % 6 == 0 { 1.0 } else { 0.5 })));
                ui.painter().text(pos2(body.left() - 8.0, y(h * 3600)), Align2::RIGHT_CENTER, format!("{} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h % 24 < 12 { "AM" } else { "PM" }), FontId::proportional(12.0), if h % 6 == 0 { TEXT } else { DIM });
            }
            for i in 1..days { ui.painter().vline(body.left() + cw * i as f32, body.y_range(), Stroke::new(1.0, LINE.gamma_multiply(0.7))); }
            for (k, p) in ps.iter().enumerate() {
                let s = &v[p.slot];
                let (g, name, col) = self.face(s);
                let lw = (cw - 8.0) / p.lanes as f32;
                let x = body.left() + cw * (p.day - first) as f32 + 4.0 + lw * p.lane as f32;
                let mut b = Rect::from_min_max(pos2(x, y(p.from) + 1.0), pos2(x + lw - 2.0, y(p.to).max(y(p.from) + 22.0) - 1.0));
                if !ui.is_rect_visible(b) { continue }
                if self.since < fx::ENTER { b.max.y = b.min.y + (b.height() * fx::spring(self.since - 0.04 * (p.day - first) as f32)).max(4.0) }
                let can = g.as_ref().is_some_and(|g| g.installed);
                let resp = ui.interact(b, ui.scope_id().with(("slot", k)), if can { Sense::click() } else { Sense::hover() });
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}, {}", when(s, off))));
                let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                ui.painter().rect_filled(b, 8.0, PANEL.lerp_to_gamma(col, 0.26 + 0.14 * hot));
                let q = ui.painter().with_clip_rect(b.shrink(1.0).intersect(ui.clip_rect()));
                glow(&q, b.left_top() + vec2(26.0, 20.0), 120.0, col.gamma_multiply(0.3));
                for (f, t) in behind(s, p, off) {
                    let g = Rect::from_x_y_ranges(b.x_range(), y(f)..=y(t).max(y(f) + 2.0));
                    q.rect_filled(g, 0.0, GRAY.gamma_multiply(0.62 + 0.14 * hot));
                    for e in [g.top(), g.bottom()] { q.hline(b.x_range(), e, Stroke::new(1.0, GRAY)); }
                }
                ui.painter().rect_filled(Rect::from_min_size(b.min, vec2(4.0, b.height())), CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, col);
                ui.painter().rect_stroke(b, 8.0, Stroke::new(1.0 + 0.5 * hot, col.gamma_multiply(0.45 + 0.5 * hot)), StrokeKind::Inside);
                let wide = days == 1 && b.height() > 44.0;
                let mut tx = b.left() + 12.0;
                if let Some(g) = &g {
                    let n = if wide { 34.0 } else { 16.0 };
                    if b.width() > 60.0 || !wide && b.width() > 26.0 {
                        let mut u = ui.new_child(UiBuilder::new().max_rect(b));
                        u.set_clip_rect(q.clip_rect());
                        self.paint_icon(&u, Rect::from_min_size(pos2(tx, b.top() + if wide { 7.0 } else { 3.0 }), Vec2::splat(n)), g);
                        tx += n + if wide { 12.0 } else { 6.0 };
                    }
                }
                let line = |x: f32, y: f32, t: String, f: FontId, c: Color32| {
                    let mut j = text::LayoutJob::simple_singleline(t, f, c);
                    j.wrap = text::TextWrapping::truncate_at_width((b.right() - x - 6.0).max(1.0));
                    let gl = q.layout_job(j);
                    q.galley(pos2(x, y), gl, c);
                };
                let bf = |n: f32| FontId::new(n, FontFamily::Name("bold".into()));
                let more = details(s);
                if days == 1 {
                    let short = b.height() <= 44.0;
                    let t = format!("{}  ·  {}", when(s, off), spent(s.secs, s.behind()));
                    if short {
                        line(tx, b.top() + 2.0, format!("{name}   {t}"), bf(13.0), TEXT);
                    } else {
                        line(tx, b.top() + 5.0, name.clone(), bf(15.5), TEXT);
                        line(tx, b.top() + 25.0, t, FontId::proportional(13.0), WARM);
                        if b.height() > 62.0 && !more.is_empty() { line(tx, b.top() + 43.0, more.join("  ·  "), FontId::proportional(12.5), Color32::from_rgb(196, 190, 222)); }
                    }
                } else if b.width() > 50.0 {
                    let from = if b.width() > 130.0 { when(s, off) } else { fmt_ampm((s.start + off).rem_euclid(86400)) };
                    line(tx, b.top() + 3.0, name.clone(), bf(12.5), TEXT);
                    for (i, t) in [if b.width() > 130.0 { spent(s.secs, s.behind()) } else { fmt_dur(s.secs) }, from].into_iter().enumerate() {
                        let y = 21.0 + 16.0 * i as f32;
                        if b.height() > y + 16.0 { line(b.left() + 12.0, b.top() + y, t, FontId::proportional(12.0), if i == 0 { WARM } else { DIM }); }
                    }
                }
                let tip = [name, when(s, off), spent(s.secs, s.behind())].into_iter().chain(more).collect::<Vec<_>>().join("\n");
                let resp = resp.on_hover_text(tip);
                if can && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !rolling { open = Some(s.game) }
            }
            if (first..first + days).contains(&today) {
                let (x, t) = (body.left() + cw * (today - first) as f32, y((now() + off).rem_euclid(86400)));
                ui.painter().hline(x..=x + cw, t, Stroke::new(1.5, WARM));
                ui.painter().circle_filled(pos2(x, t), 4.0, WARM);
            }
        });
        self.at = out.state.clamped_offset().y;
        if let Some(d) = go { self.go_day(d); self.cal_week = false }
        if let Some(id) = open { self.open(id) }
    }

    /// The month, brighter for longer days. Click a day to go there.
    fn month(&mut self, ui: &mut Ui, first: i64, days: i64) {
        let (y, m) = self.cal_month;
        let start = from_civil(y, m, 1);
        let next = if m == 12 { from_civil(y + 1, 1, 1) } else { from_civil(y, m + 1, 1) };
        let today = Self::today();
        let v = self.slots(start, next - start);
        let mut sums = vec![0i64; (next - start) as usize];
        for p in pieces(&v, utc_offset(), start, next - start, 0) { sums[(p.day - start) as usize] += p.to - p.from }
        let mut go = None;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold(format!("{} {y}", MONTHS_LONG[m as usize - 1]), 16.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if round_arrow(ui, true, next <= today, "Next month") { self.cal_month = if m == 12 { (y + 1, 1) } else { (y, m + 1) } }
                    if round_arrow(ui, false, true, "Month before") { self.cal_month = if m == 1 { (y - 1, 12) } else { (y, m - 1) } }
                });
            });
            let lead = weekday(start) as i64;
            let rows = (lead + next - start + 6) / 7;
            let s = ui.available_width() / 7.0;
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0 + rows as f32 * s), Sense::hover());
            for (i, n) in ["M", "T", "W", "T", "F", "S", "S"].into_iter().enumerate() {
                ui.painter().text(pos2(r.left() + s * (i as f32 + 0.5), r.top() + 6.0), Align2::CENTER_CENTER, n, FontId::proportional(11.5), DIM);
            }
            let most = sums.iter().copied().max().unwrap_or(0).max(3600) as f32;
            for day in start..next {
                let k = lead + day - start;
                let q = Rect::from_min_size(pos2(r.left() + s * (k % 7) as f32, r.top() + 20.0 + s * (k / 7) as f32), Vec2::splat(s));
                let secs = sums[(day - start) as usize];
                let resp = ui.interact(q, ui.scope_id().with(("m", day)), if day <= today { Sense::click() } else { Sense::hover() });
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, day <= today, fmt_day_long(day)));
                let c = q.shrink(2.5);
                if (first..first + days).contains(&day) { ui.painter().rect_filled(c.expand2(vec2(if days > 1 { 2.5 } else { 0.0 }, 0.0)), 8.0, ACCENT.gamma_multiply(0.22)); }
                if secs > 0 { ui.painter().rect_filled(c.shrink(1.5), 8.0, Color32::from_rgb(74, 54, 142).lerp_to_gamma(Color32::from_rgb(176, 120, 255), (secs as f32 / most).sqrt())); }
                if day == today { ui.painter().circle_filled(pos2(c.center().x, c.bottom() - 4.0), 2.0, WARM); }
                if day == self.cal_day && days == 1 { ui.painter().rect_stroke(c, 8.0, Stroke::new(1.8, fx::CYAN), StrokeKind::Inside); }
                else if resp.hovered() && day <= today { ui.painter().rect_stroke(c, 8.0, Stroke::new(1.0, TEXT), StrokeKind::Inside); }
                ui.painter().text(q.center(), Align2::CENTER_CENTER, (day - start + 1).to_string(), FontId::new(13.0, FontFamily::Name("bold".into())), if secs > 0 { TEXT } else if day == today { WARM } else if day > today { LINE } else { DIM });
                if day <= today && resp.on_hover_text(format!("{}: {}", fmt_day(day), if secs > 0 { fmt_dur(secs) } else { "nothing".into() })).on_hover_cursor(CursorIcon::PointingHand).clicked() { go = Some(day) }
            }
        });
        if let Some(d) = go { self.go_day(d) }
    }

    /// Every game of the day or week, and how long on which day.
    fn day_games(&mut self, ui: &mut Ui, v: &[Slot], ps: &[Piece], total: i64, days: i64) {
        struct Sum { slot: usize, secs: i64, away: i64, sessions: Vec<usize>, days: Vec<(i64, i64)> }
        let mut l: Vec<Sum> = vec![];
        for p in ps {
            let n = p.to - p.from;
            let i = l.iter().position(|x| v[x.slot].game == v[p.slot].game).unwrap_or_else(|| { l.push(Sum { slot: p.slot, secs: 0, away: 0, sessions: vec![], days: vec![] }); l.len() - 1 });
            let s = &mut l[i];
            s.secs += n;
            s.away += behind(&v[p.slot], p, utc_offset()).iter().map(|(a, b)| b - a).sum::<i64>();
            if !s.sessions.contains(&p.slot) { s.sessions.push(p.slot) }
            match s.days.last_mut() { Some(d) if d.0 == p.day => d.1 += n, _ => s.days.push((p.day, n)) }
        }
        l.sort_by_key(|x| -x.secs);
        let mut open = None;
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                fx::heading(ui, WARM, if days == 1 { "This day" } else { "This week" });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(bold(if total > 0 { fmt_dur(total) } else { "–".into() }, 16.0).color(WARM)));
            });
            if total == 0 { ui.label(dim("Nothing played.")); }
            for x in &l {
                let (g, name, col) = self.face(&v[x.slot]);
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                let can = g.as_ref().is_some_and(|g| g.installed);
                if can && resp.hovered() { ui.painter().rect_filled(r.expand2(vec2(6.0, 0.0)), 8.0, HOVER.gamma_multiply(0.6)); }
                let i = Rect::from_center_size(r.left_center() + vec2(15.0, 0.0), Vec2::splat(28.0));
                match &g { Some(g) => self.paint_icon(ui, i, g), None => { ui.painter().rect_filled(i, 7.0, HOVER); } }
                let t = ui.painter().text(r.right_top() + vec2(0.0, 4.0), Align2::RIGHT_TOP, fmt_dur(x.secs), FontId::new(13.5, FontFamily::Name("bold".into())), WARM);
                let mut j = text::LayoutJob::simple_singleline(name, FontId::new(14.0, FontFamily::Name("bold".into())), TEXT);
                j.wrap = text::TextWrapping::truncate_at_width((t.left() - r.left() - 48.0).max(20.0));
                let gl = ui.painter().layout_job(j);
                ui.painter().galley(r.left_top() + vec2(38.0, 3.0), gl, TEXT);
                let bar = Rect::from_min_max(pos2(r.left() + 38.0, r.bottom() - 11.0), pos2(r.right(), r.bottom() - 6.0));
                ui.painter().rect_filled(bar, 2.5, BG.gamma_multiply(0.7));
                fx::blend(ui.painter(), Rect::from_min_size(bar.min, vec2((bar.width() * x.secs as f32 / l[0].secs.max(1) as f32).max(4.0), 5.0)), col.gamma_multiply(0.55), col, false);
                if can && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { open = Some(v[x.slot].game) }
                let n = x.sessions.len();
                let mut what = if days == 1 { let mut d = vec![format!("{n} session{}", if n == 1 { "" } else { "s" })]; if n == 1 { d.extend(details(&v[x.slot])) } d.iter().map(|x| x.replace(' ', "\u{a0}")).collect::<Vec<_>>().join("  ·  ") }
                    else { x.days.iter().map(|(d, s)| format!("{} {}", WEEKDAYS[weekday(*d)], fmt_dur(*s)).replace(' ', "\u{a0}")).collect::<Vec<_>>().join("  ·  ") };
                if x.away >= 60 { what += &format!("  ·  ({} in background)", fmt_dur(x.away)).replace(' ', "\u{a0}").replace("\u{a0}\u{a0}·\u{a0}\u{a0}", "  ·  "); }
                ui.horizontal(|ui| { ui.add_space(30.0); ui.add(Label::new(dim(what)).wrap()); });
                ui.add_space(5.0);
            }
        });
        if let Some(id) = open { self.open(id) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(start: i64, secs: i64) -> Slot {
        Slot { start, secs, ..Default::default() }
    }
    #[test]
    fn the_file_has_every_session() {
        let d = 20_000 * 86400;
        let a = Slot { front: Some(3600), mates: vec![("A|B".into(), None)], ..s(d + 82800, 7200) };
        let t = export_text(&[("One | Two".into(), a), ("Other".into(), s(d + 90000, 300)), ("Other".into(), Slot { playing: true, ..s(d + 95000, 60) })], 20_000, 2, 0);
        assert!(t.starts_with("# Games played from 2024-10-04 to 2024-10-05\n"), "{t}");
        assert!(t.contains("| One \\| Two | 2024-10-04 23:00 | 2024-10-05 01:00 | 2:00 | 1:00 | A\\|B |\n"), "{t}");
        assert!(t.contains("UTC+00:00") && t.contains("3 sessions, 2:06 in total") && t.contains("| Other | 0:06 | 2 |\n") && t.contains("| still playing | 0:01 |"), "{t}");
        // Two hours and a half behind: the same moment has another date.
        assert!(export_text(&[("X".into(), s(d, 60))], 20_000, 1, -9000).contains("UTC-02:30") && export_text(&[("X".into(), s(d, 60))], 20_000, 1, -9000).contains("| 2024-10-03 21:30 |"));
    }
    #[test]
    fn pieces_split_at_midnight_and_sit_side_by_side() {
        let d = 20_000 * 86400;
        // 11 PM to 1 AM, two at once the next noon, and one alone after them.
        let v = [s(d + 82800, 7200), s(d + 86400 + 43200, 3600), s(d + 86400 + 45000, 3600), s(d + 86400 + 60000, 60)];
        let p = pieces(&v, 0, 20_000, 2, 0);
        let q: Vec<_> = p.iter().map(|p| (p.slot, p.day - 20_000, p.from, p.to, p.lane, p.lanes)).collect();
        assert_eq!(q, [(0, 0, 82800, 86400, 0, 1), (0, 1, 0, 3600, 0, 1), (1, 1, 43200, 46800, 0, 2), (2, 1, 45000, 48600, 1, 2), (3, 1, 60000, 60060, 0, 1)]);
        assert_eq!(pieces(&v, 0, 20_001, 1, 0).len(), 4, "only the asked day");
        // Background from 11:30 PM to 12:30 AM shows on both days.
        let a = Slot { away: vec![(1800, 5400)], ..s(d + 82800, 7200) };
        let q = pieces(std::slice::from_ref(&a), 0, 20_000, 2, 0);
        assert_eq!((behind(&a, &q[0], 0), behind(&a, &q[1], 0)), (vec![(84600, 86400)], vec![(0, 1800)]));
        // A short one right before another is drawn longer, so it needs room.
        assert_eq!(pieces(&[s(d, 60), s(d + 120, 600)], 0, 20_000, 1, 1800)[1].lanes, 2);
    }
}
