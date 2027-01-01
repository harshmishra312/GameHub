//! A game's icon and background: found on SteamGridDB, browsed for or dropped here, then moved and cropped
//! while it shows how it will really look.
use super::*;
use crate::covers::{self, Art};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side { Icon, Wide }
impl Side {
    fn icon(self) -> bool { self == Side::Icon }
    fn other(self) -> Side { if self.icon() { Side::Wide } else { Side::Icon } }
}

/// News for the window, with the number of the opening it belongs to.
pub enum News {
    /// A picture to work on, its crop if it had one, and whether the person just chose it.
    Pic(Side, Result<(Pic, Option<Rect>), String>, bool),
    Games(Result<Vec<(u64, String)>, String>),
    Art(Side, u64, Result<Vec<Art>, String>),
    Small(String, Option<Arc<ColorImage>>),
    Saved(Result<(), String>),
}

struct Edit {
    pic: Arc<Pic>,
    tex: TextureHandle,
    /// In the picture's own pixels.
    crop: Rect,
    /// The part being dragged, where that began, and the crop at that moment.
    grab: Option<(Grip, Pos2, Rect)>,
    touched: bool,
}
impl Edit { fn size(&self) -> Vec2 { vec2(self.pic.w as f32, self.pic.h as f32) } }

pub struct Custom {
    pub id: i64,
    turn: u64,
    name: String,
    side: Side,
    edit: [Option<Edit>; 2],
    /// A picture of the person's own is in use, so there is a way back.
    own: [bool; 2],
    lock: bool,
    words: String,
    games: Option<Vec<(u64, String)>>,
    game: u64,
    art: [Option<Vec<Art>>; 2],
    asking: bool,
    /// The picture that is on its way in full.
    getting: Option<String>,
    page: usize,
    small: HashMap<String, Option<TextureHandle>>,
    ask: Option<Sender<String>>,
    /// The thread that gets previews stops when this is gone.
    alive: Arc<()>,
    bad: Option<String>,
    saving: bool,
}
impl Custom { pub fn busy(&self) -> bool { self.saving } }

/// Which sides move: -1, 0 or 1 each way. Neither: the whole frame.
type Grip = (i8, i8);
/// A frame never gets smaller than this, in the picture's pixels.
const LEAST: f32 = 24.0;

/// The largest frame of this shape, in the middle.
fn start(size: Vec2, ratio: Option<f32>) -> Rect {
    let w = ratio.map_or(size.x, |r| size.x.min(size.y * r));
    Rect::from_center_size((size * 0.5).to_pos2(), vec2(w, ratio.map_or(size.y, |r| w / r)))
}
fn inside(r: Rect, size: Vec2) -> Rect {
    let s = r.size().min(size);
    Rect::from_min_size(r.min.clamp(Pos2::ZERO, (size - s).to_pos2()), s)
}
/// The frame after the mouse pulled `d` at it. With a ratio it keeps its shape, and the far side stays where it is.
fn pull(s: Rect, (x, y): Grip, d: Vec2, size: Vec2, ratio: Option<f32>) -> Rect {
    if (x, y) == (0, 0) { return inside(s.translate(d), size) }
    let least = LEAST.min(size.min_elem());
    let Some(ratio) = ratio else {
        let side = |g: i8, a: f32, b: f32, d: f32, end: f32| match g { -1 => ((a + d).clamp(0.0, (b - least).max(0.0)), b), 1 => (a, (b + d).clamp((a + least).min(end), end)), _ => (a, b) };
        let ((l, r), (t, b)) = (side(x, s.left(), s.right(), d.x, size.x), side(y, s.top(), s.bottom(), d.y, size.y));
        return Rect::from_min_max(pos2(l, t), pos2(r, b));
    };
    // Where it is held, and how much room there is from there.
    let hold = |g: i8, a: f32, b: f32, end: f32| match g { -1 => (b, b), 1 => (a, end - a), _ => ((a + b) / 2.0, (a + b).min(2.0 * end - a - b)) };
    let ((hx, rx), (hy, ry)) = (hold(x, s.left(), s.right(), size.x), hold(y, s.top(), s.bottom(), size.y));
    let (by_x, by_y) = (s.width() + x as f32 * d.x, (s.height() + y as f32 * d.y) * ratio);
    let most = rx.min(ry * ratio);
    let w = match (x, y) { (_, 0) => by_x, (0, _) => by_y, _ => by_x.max(by_y) }.max(least * ratio.max(1.0)).min(most);
    let (w, h) = (w, w / ratio);
    let from = |g: i8, at: f32, len: f32| match g { -1 => at - len, 1 => at, _ => at - len / 2.0 };
    inside(Rect::from_min_size(pos2(from(x, hx, w), from(y, hy, h)), vec2(w, h)), size)
}
/// About the same area in the locked shape.
fn lock(s: Rect, size: Vec2, ratio: f32) -> Rect {
    let w = (s.area() * ratio).sqrt().min(size.x).min(size.y * ratio);
    inside(Rect::from_center_size(s.center(), vec2(w, w / ratio)), size)
}
fn zoom(s: Rect, k: f32, size: Vec2) -> Rect {
    let least = LEAST.min(size.min_elem());
    let k = k.max(least / s.size().min_elem()).min((size / s.size()).min_elem());
    inside(Rect::from_center_size(s.center(), s.size() * k), size)
}
/// What is under the mouse: a corner first, then an edge, then the inside.
fn grip(q: Rect, m: Pos2) -> Option<Grip> {
    let near = |a: f32, b: f32, v: f32, far: f32| if (v - a).abs() <= far && (v - a).abs() <= (v - b).abs() { -1 } else if (v - b).abs() <= far { 1 } else { 0 };
    let (x, y) = (near(q.left(), q.right(), m.x, 18.0), near(q.top(), q.bottom(), m.y, 18.0));
    if x != 0 && y != 0 { return Some((x, y)) }
    if !q.expand(10.0).contains(m) { return None }
    let (x, y) = (near(q.left(), q.right(), m.x, 10.0), near(q.top(), q.bottom(), m.y, 10.0));
    Some(if x != 0 { (x, 0) } else { (0, y) })
}
/// The part of the texture that fills a box of this shape when the crop is laid into it.
fn fill(crop: Rect, size: Vec2, ratio: f32) -> Rect {
    let c = Rect::from_center_size(crop.center(), vec2(crop.width().min(crop.height() * ratio), crop.height().min(crop.width() / ratio)));
    Rect::from_min_max((c.min.to_vec2() / size).to_pos2(), (c.max.to_vec2() / size).to_pos2())
}
/// The page numbers to show; None stands for the ones left out.
pub fn numbers(now: usize, n: usize) -> Vec<Option<usize>> {
    if n <= 7 { return (0..n).map(Some).collect() }
    let mid = now.clamp(2, n - 3);
    let mut v = vec![Some(0)];
    if mid > 2 { v.push(None) }
    v.extend((mid - 1..=mid + 1).map(Some));
    if mid < n - 3 { v.push(None) }
    v.push(Some(n - 1));
    v
}
/// "‹ 1 2 3 ›". Changes the page when one is clicked.
pub fn pages(ui: &mut Ui, now: &mut usize, n: usize) {
    *now = (*now).min(n.saturating_sub(1));
    if n < 2 { return }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.horizontal(|ui| {
            let at = *now;
            let mut one = |ui: &mut Ui, t: &str, name: &str, here: bool, to: Option<usize>| {
                let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), if to.is_some() { Sense::click() } else { Sense::hover() });
                resp.widget_info(|| WidgetInfo::selected(Role::Button, to.is_some(), here, name));
                let h = ui.ctx().animate_bool(resp.id, to.is_some() && (resp.hovered() || resp.has_focus()));
                ui.painter().rect_filled(r, 8.0, if here { Color32::from_rgb(66, 84, 168) } else { HOVER.gamma_multiply(h) });
                ui.painter().text(r.center(), Align2::CENTER_CENTER, t, FontId::proportional(13.5), if here || to.is_some() { TEXT } else { DIM.gamma_multiply(0.6) });
                if let Some(p) = to { if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { *now = p } }
            };
            one(ui, "‹", "Previous page", false, at.checked_sub(1));
            for x in numbers(at, n) { match x { Some(p) => one(ui, &(p + 1).to_string(), &format!("Page {}", p + 1), p == at, Some(p)), None => one(ui, "…", "", false, None) } }
            one(ui, "›", "Next page", false, Some(at + 1).filter(|p| *p < n));
        });
    });
}

/// The picture with the frame on it: drag the inside to move it, an edge or a corner to change its size, turn the wheel to zoom.
fn cropper(ui: &mut Ui, r: Rect, e: &mut Edit, ratio: Option<f32>) {
    let size = e.size();
    let room = r.shrink(12.0);
    let z = (room.size() / size).min_elem();
    let pic = Rect::from_center_size(room.center(), size * z);
    let out = |c: Rect| Rect::from_min_max(pic.min + c.min.to_vec2() * z, pic.min + c.max.to_vec2() * z);
    let resp = ui.interact(r, ui.scope_id().with("crop"), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Move and crop the picture"));
    if resp.drag_started_by(PointerButton::Primary) {
        if let Some(m) = ui.input(|i| i.pointer.press_origin()) { e.grab = grip(out(e.crop), m).map(|g| (g, m, e.crop)) }
    }
    if let (Some((g, from, was)), Some(m)) = (e.grab, resp.interact_pointer_pos()) {
        if resp.dragged() {
            let c = pull(was, g, (m - from) / z, size, ratio);
            e.touched |= c != e.crop;
            e.crop = c;
        }
    }
    if resp.drag_stopped() { e.grab = None }
    if resp.hovered() {
        let w = ui.input(|i| i.smooth_scroll_delta().y);
        if w != 0.0 { e.crop = zoom(e.crop, (-w / 500.0).exp(), size); e.touched = true }
    }
    let q = out(e.crop);
    if let Some(g) = e.grab.map(|g| g.0).or_else(|| resp.hover_pos().and_then(|m| grip(q, m))) {
        ui.ctx().set_cursor_icon(match g { (0, 0) => CursorIcon::Move, (_, 0) => CursorIcon::ResizeHorizontal, (0, _) => CursorIcon::ResizeVertical, (a, b) if a == b => CursorIcon::ResizeNwSe, _ => CursorIcon::ResizeNeSw });
    }
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    p.rect_filled(r, 12.0, Color32::from_rgb(7, 9, 18));
    p.image(e.tex.id(), pic, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    let dark = Color32::from_black_alpha(165);
    for d in [Rect::from_min_max(pic.min, pos2(pic.right(), q.top())), Rect::from_min_max(pos2(pic.left(), q.bottom()), pic.max), Rect::from_min_max(pos2(pic.left(), q.top()), pos2(q.left(), q.bottom())), Rect::from_min_max(pos2(q.right(), q.top()), pos2(pic.right(), q.bottom()))] {
        if d.is_positive() { p.rect_filled(d, 0.0, dark); }
    }
    for k in [1.0 / 3.0, 2.0 / 3.0] {
        for (w, c) in [(2.5, Color32::from_black_alpha(70)), (1.0, Color32::from_white_alpha(120))] {
            p.vline(q.left() + q.width() * k, q.y_range(), Stroke::new(w, c));
            p.hline(q.x_range(), q.top() + q.height() * k, Stroke::new(w, c));
        }
    }
    p.rect_stroke(q, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Middle);
    let hot = |g: Grip| if e.grab.map(|x| x.0) == Some(g) || e.grab.is_none() && resp.hover_pos().and_then(|m| grip(q, m)) == Some(g) { WARM } else { Color32::WHITE };
    let l = (q.size().min_elem() * 0.3).min(22.0);
    for (x, y) in [(-1i8, -1i8), (1, -1), (1, 1), (-1, 1)] {
        let (fx, fy) = (x as f32, y as f32);
        let c = pos2(if x < 0 { q.left() } else { q.right() }, if y < 0 { q.top() } else { q.bottom() }) + vec2(fx, fy) * 1.5;
        p.add(Shape::line(vec![c - vec2(fx * l, 0.0), c, c - vec2(0.0, fy * l)], Stroke::new(5.0, hot((x, y)))));
    }
    for g in [(-1i8, 0i8), (1, 0), (0, -1), (0, 1)] {
        let c = q.center() + vec2(g.0 as f32, g.1 as f32) * q.size() * 0.5;
        let d = if g.0 == 0 { vec2(l * 0.6, 0.0) } else { vec2(0.0, l * 0.6) };
        p.line_segment([c - d, c + d], Stroke::new(4.0, hot(g)));
    }
}

impl App {
    pub(super) fn customize(&mut self, id: i64, side: Side) {
        let Some(g) = self.game(id).cloned() else { return };
        static TURN: AtomicU64 = AtomicU64::new(1);
        let turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.custom = Some(Custom { id, turn, words: g.name.clone(), name: g.name.clone(), side, edit: [None, None], own: [true, false].map(|i| covers::is_own(id, i)), lock: true, games: None, game: 0, art: [None, None], asking: false, getting: None, page: 0, small: HashMap::new(), ask: None, alive: Arc::default(), bad: None, saving: false });
        for s in [Side::Icon, Side::Wide] { self.current_picture(&g, turn, s) }
    }
    fn current_picture(&self, g: &Game, turn: u64, s: Side) {
        let (id, exe, app) = (g.id, g.exe.clone(), g.app_id.clone());
        self.bg.run(move || Ev::Custom(turn, News::Pic(s, covers::current(id, &exe, &app, s.icon()).map(|(p, c)| (p, c.map(|[x, y, w, h]| Rect::from_min_size(pos2(x, y), vec2(w, h))))).ok_or_else(String::new), false)));
    }
    /// A file to use as the picture, browsed for or dropped on the window.
    pub(super) fn custom_file(&mut self, p: PathBuf) {
        let Some(c) = &mut self.custom else { return };
        let (turn, s) = (c.turn, c.side);
        c.bad = None;
        self.bg.run(move || Ev::Custom(turn, News::Pic(s, std::fs::read(&p).map_err(|e| format!("Could not read the picture: {e}")).and_then(covers::open).map(|p| (p, None)), true)));
    }
    /// The shape a picture has in GameHub: square, or the strip on top of this game's page.
    fn shape(&self, s: Side) -> f32 { if s.icon() { 1.0 } else { self.strip.x / self.strip.y } }

    pub(super) fn custom_news(&mut self, turn: u64, n: News) {
        if self.custom.as_ref().is_none_or(|c| c.turn != turn) { return }
        let shape = [Side::Icon, Side::Wide].map(|s| self.shape(s));
        let bg = self.bg.clone();
        let c = self.custom.as_mut().unwrap();
        match n {
            News::Pic(s, r, chosen) => {
                if chosen { c.getting = None }
                match r {
                    Ok((p, crop)) => {
                        // What was there before never pushes away what was chosen in the meantime.
                        if !chosen && c.edit[s as usize].as_ref().is_some_and(|e| e.touched) { return }
                        let size = vec2(p.w as f32, p.h as f32);
                        let ratio = shape[s as usize];
                        let crop = crop.map_or_else(|| start(size, Some(ratio)), |k| inside(Rect::from_min_size((k.min.to_vec2() * size).to_pos2(), k.size() * size), size));
                        let tex = bg.ctx.load_texture("crop", ready(&p), TextureOptions::LINEAR);
                        c.edit[s as usize] = Some(Edit { pic: Arc::new(p), tex, crop, grab: None, touched: chosen });
                    }
                    Err(e) => if !e.is_empty() { c.bad = Some(e) },
                }
            }
            News::Games(r) => {
                c.asking = false;
                match r {
                    Ok(v) => {
                        let best = v.iter().find(|g| norm(&g.1) == norm(&c.words)).or(v.first()).map(|g| g.0);
                        if v.is_empty() { c.bad = Some("SteamGridDB knows no game with that name.".into()) }
                        c.games = Some(v);
                        if let Some(i) = best { c.game = i; self.ask_art() }
                    }
                    Err(e) => c.bad = Some(e),
                }
            }
            News::Art(s, game, r) => if game == c.game {
                c.asking = false;
                match r { Ok(v) => c.art[s as usize] = Some(v), Err(e) => c.bad = Some(e) }
                // The other kind may have been chosen while this one was on its way.
                if c.art[c.side as usize].is_none() && c.bad.is_none() { self.ask_art() }
            },
            News::Small(u, i) => { c.small.insert(u, i.map(|i| bg.ctx.load_texture("art", i, TextureOptions::LINEAR))); }
            News::Saved(r) => {
                c.saving = false;
                match r {
                    Ok(()) => { let id = c.id; self.custom = None; self.new_pictures(id); self.did("Saved.".into()) }
                    Err(e) => c.bad = Some(e),
                }
            }
        }
    }
    fn new_pictures(&mut self, id: i64) {
        self.icons.remove(&id);
        if self.banner.0 == id { self.banner = (0, None); self.want_banner(id) }
    }
    fn sgdb_key(&self) -> String { unprotect(&self.set.sgdb_key).unwrap_or_default() }
    fn ask_games(&mut self) {
        let k = self.sgdb_key();
        let Some(c) = self.custom.as_mut().filter(|c| !c.asking && !c.words.trim().is_empty()) else { return };
        (c.asking, c.bad, c.games, c.art, c.page, c.game) = (true, None, None, [None, None], 0, 0);
        c.small.clear();
        let (t, w) = (c.turn, c.words.trim().to_string());
        self.bg.run(move || Ev::Custom(t, News::Games(covers::find_games(&k, &w))));
    }
    fn ask_art(&mut self) {
        let k = self.sgdb_key();
        let Some(c) = self.custom.as_mut().filter(|c| !c.asking && c.game > 0) else { return };
        (c.asking, c.bad, c.page) = (true, None, 0);
        let (t, s, g) = (c.turn, c.side, c.game);
        self.bg.run(move || Ev::Custom(t, News::Art(s, g, covers::find_art(&k, g, s.icon()))));
    }

    /// The row for the key that the search needs; the same in Settings and in the window.
    pub(super) fn sgdb_row(&mut self, ui: &mut Ui, w: f32) {
        ui.horizontal_wrapped(|ui| {
            if !self.set.sgdb_key.is_empty() {
                ui.label(RichText::new("Key saved, encrypted for your Windows account.").color(GOOD));
                if ui.button("Remove").clicked() { self.set.sgdb_key.clear(); self.save_set() }
                return;
            }
            field(ui, TextEdit::singleline(&mut self.sgdb_box).password(true).hint_text("SteamGridDB key").desired_width(w).margin(vec2(10.0, 7.0)));
            let k = self.sgdb_box.trim().to_string();
            if primary(ui, covers::good_key(&k), "Save") {
                match protect(&k) { Some(p) => { self.set.sgdb_key = p; self.sgdb_box.clear(); self.save_set() } None => self.say("Windows could not encrypt the key, so it wasn't saved.", BAD) }
            }
            if ui.button("Get a free key").on_hover_text("Opens steamgriddb.com in your browser. Sign in there, then copy the key.").clicked() { self.web("https://www.steamgriddb.com/profile/preferences/api") }
        });
    }

    pub(super) fn custom_box(&mut self, ui: &mut Ui) {
        let Some(mut c) = self.custom.take() else { return };
        let all = ui.ctx().content_rect().size();
        let size = vec2((all.x - 110.0).min(940.0), (all.y - 90.0).min(640.0));
        let (mut close, mut save, mut back) = (false, false, false);
        let m = Modal::new(Id::unique("customize")).frame(popup()).show(ui.ctx(), |ui| {
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            let (top, foot) = (r.top() + 50.0, r.bottom() - 48.0);
            let side = 296.0;
            let part = |ui: &mut Ui, n: &str, r: Rect, l: Layout| ui.new_child(UiBuilder::new().id_salt(n).max_rect(r).layout(l));
            {
                let mut u = part(ui, "head", Rect::from_min_max(r.min, pos2(r.right(), top)), Layout::left_to_right(Align::Min));
                for (s, t) in [(Side::Icon, "Icon"), (Side::Wide, "Background")] {
                    let on = c.side == s;
                    let b = Button::new(RichText::new(t).color(if on { Color32::WHITE } else { TEXT })).fill(if on { Color32::from_rgb(66, 84, 168) } else { CARD }).min_size(vec2(0.0, 34.0));
                    if u.add(b).clicked() && !on { (c.side, c.page, c.bad) = (s, 0, None) }
                }
                u.add_space(8.0);
                u.add(Label::new(bold(&c.name, 20.0)).truncate());
            }
            let right = Rect::from_min_max(pos2(r.left() + side + 22.0, top), pos2(r.right(), foot));
            self.sources(&mut part(ui, "left", Rect::from_min_max(pos2(r.left(), top), pos2(r.left() + side, r.bottom())), Layout::top_down(Align::Min)), &mut c);
            // The editor gets what the preview and the switch leave.
            let ratio = self.shape(c.side);
            let look = if c.side.icon() { 176.0 } else { (right.width() / ratio).min(170.0) };
            let work = Rect::from_min_max(right.min, pos2(right.right(), right.bottom() - look - 52.0));
            let at = c.side as usize;
            let mut u = part(ui, "right", right, Layout::top_down(Align::Min));
            match &mut c.edit[at] {
                Some(e) => cropper(&mut u, work, e, c.lock.then_some(ratio)),
                None => { u.painter().rect_filled(work, 12.0, Color32::from_rgb(7, 9, 18)); u.painter().text(work.center(), Align2::CENTER_CENTER, "No picture yet", FontId::proportional(15.0), DIM); }
            }
            let mut u = part(ui, "lock", Rect::from_min_max(pos2(right.left(), work.bottom() + 12.0), pos2(right.right(), work.bottom() + 40.0)), Layout::left_to_right(Align::Center));
            if motion::toggle(&mut u, &mut c.lock, "Ratio locked to the original GameHub size").changed() && c.lock {
                for s in [c.side, c.side.other()] { let k = self.shape(s); if let Some(e) = &mut c.edit[s as usize] { let n = lock(e.crop, e.size(), k); e.touched |= (n.size() - e.crop.size()).length() > 1.0; e.crop = n } }
            }
            let see = Rect::from_min_max(pos2(right.left(), right.bottom() - look), right.max);
            if let Some(e) = &c.edit[at] { if c.side.icon() { self.icon_look(ui, see, e, &c.name) } else { self.strip_look(ui, see, e, &c.name) } }
            let mut u = part(ui, "foot", Rect::from_min_max(pos2(right.left(), r.bottom() - 34.0), r.max), Layout::right_to_left(Align::Center));
            save = primary(&mut u, !c.saving && c.edit.iter().flatten().any(|e| e.touched), "Apply");
            close = u.add_enabled(!c.saving, Button::new("Cancel")).clicked();
            if c.saving { motion::orb(&mut u, Orb::Work) }
            if c.own[at] {
                u.with_layout(Layout::left_to_right(Align::Center), |ui| back = ui.add_enabled(!c.saving, Button::new(if c.side.icon() { "Back to the original icon" } else { "Back to the original background" })).clicked());
            }
        });
        if save {
            c.saving = true;
            let (t, id) = (c.turn, c.id);
            let v: Vec<(bool, Arc<Pic>, [f32; 4])> = [Side::Icon, Side::Wide].into_iter().filter_map(|s| c.edit[s as usize].as_ref().filter(|e| e.touched).map(|e| (s.icon(), e.pic.clone(), [e.crop.left(), e.crop.top(), e.crop.width(), e.crop.height()]))).collect();
            self.bg.run(move || Ev::Custom(t, News::Saved(v.iter().try_for_each(|(i, p, k)| covers::keep(id, *i, p, *k)))));
        }
        if back {
            let (id, s, t) = (c.id, c.side, c.turn);
            covers::back(id, s.icon());
            c.own[s as usize] = false;
            c.edit[s as usize] = None;
            self.new_pictures(id);
            if let Some(g) = self.game(id).cloned() { self.current_picture(&g, t, s) }
            self.fill_covers();
        }
        // A click beside the window doesn't throw work away.
        let work = c.edit.iter().flatten().any(|e| e.touched);
        if !(close || m.should_close() && !(work && m.backdrop_response.clicked())) || c.saving { self.custom = Some(c) }
    }

    /// The left side: the search, what it found, and the place for a file.
    fn sources(&mut self, ui: &mut Ui, c: &mut Custom) {
        let all = ui.max_rect();
        let w = all.width();
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.label(bold("SteamGridDB", 16.0));
        let drop = Rect::from_min_max(pos2(all.left(), all.bottom() - 92.0), all.max);
        // Asked for after `c` is back in its place.
        let (mut find, mut art) = (false, false);
        if self.set.sgdb_key.is_empty() {
            ui.label(dim("Search there with your own free key."));
            self.sgdb_row(ui, w - 22.0);
        } else {
            ui.horizontal(|ui| {
                let r = field(ui, TextEdit::singleline(&mut c.words).hint_text("Game").desired_width(w - 108.0).margin(vec2(10.0, 7.0)));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                find = ui.add_enabled(!c.asking, Button::new("Search")).clicked() || enter && !c.asking;
            });
            if let Some(v) = c.games.as_ref().filter(|v| v.len() > 1) {
                let now = v.iter().find(|g| g.0 == c.game).map_or("", |g| &g.1);
                let mut g = c.game;
                ComboBox::from_id_salt("sgdb-game").width(w - 14.0).truncate().selected_text(now).show_ui(ui, |ui| for x in v { ui.selectable_value(&mut g, x.0, &x.1); });
                if g != c.game { (c.game, c.art, art) = (g, [None, None], true); c.small.clear() }
            }
            if c.game > 0 && c.art[c.side as usize].is_none() && !c.asking && c.bad.is_none() { art = true }
            if c.asking { busy(ui, "Looking…") }
            let list = c.art[c.side as usize].clone().unwrap_or_default();
            if c.art[c.side as usize].as_ref().is_some_and(|v| v.is_empty()) { ui.label(dim("Nothing there for this game.")); }
            let (cols, tall) = if c.side.icon() { (4.0, 1.0) } else { (2.0, 0.42) };
            let cw = (w - 8.0 * (cols - 1.0)) / cols;
            let ch = (cw * tall).round();
            // As many rows as fit above the page numbers and the place for a file.
            let rows = ((drop.top() - 44.0 - ui.cursor().top() + 8.0) / (ch + 8.0)).floor().max(1.0);
            let per = (cols * rows) as usize;
            let n = list.len().div_ceil(per);
            c.page = c.page.min(n.saturating_sub(1));
            let here = &list[(c.page * per).min(list.len())..((c.page + 1) * per).min(list.len())];
            if !here.is_empty() {
                let (area, _) = ui.allocate_exact_size(vec2(w, here.len().div_ceil(cols as usize) as f32 * (ch + 8.0) - 8.0), Sense::hover());
                for (i, a) in here.iter().enumerate() {
                    let q = Rect::from_min_size(area.min + vec2((i % cols as usize) as f32 * (cw + 8.0), (i / cols as usize) as f32 * (ch + 8.0)), vec2(cw, ch));
                    let resp = ui.interact(q, ui.scope_id().with(&a.url), Sense::click());
                    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Picture {}", i + 1)));
                    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                    let t = self.art_small(c, &a.thumb);
                    ui.painter().rect_filled(q, 9.0, BG);
                    if let Some(t) = &t {
                        let s = t.resolution_vec2();
                        // Icons are shown whole, backgrounds fill their box.
                        let (b, uv) = if c.side.icon() { (Rect::from_center_size(q.center(), s * ((q.size() - Vec2::splat(6.0)) / s).min_elem()), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))) } else { (q.shrink(1.0), fill(Rect::from_min_size(Pos2::ZERO, s), s, cw / ch)) };
                        ui.painter().add(epaint::RectShape::filled(b, 8.0, Color32::WHITE).with_texture(t.id(), uv));
                    }
                    let busy = c.getting.as_ref() == Some(&a.url);
                    ui.painter().rect_stroke(q, 9.0, Stroke::new(1.0 + 0.8 * h, if busy { WARM } else { LINE.lerp_to_gamma(ACCENT, h) }), StrokeKind::Inside);
                    if busy || t.is_none() && c.small.get(&a.thumb).is_some_and(|x| x.is_none()) { motion::orb_at(ui, q.center(), Orb::Look) }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !busy {
                        (c.getting, c.bad) = (Some(a.url.clone()), None);
                        let (t, s, u) = (c.turn, c.side, a.url.clone());
                        self.bg.run(move || Ev::Custom(t, News::Pic(s, covers::get_art(&u).map(|p| (p, None)), true)));
                    }
                }
            }
            pages(ui, &mut c.page, n);
        }
        if let Some(t) = &c.bad { ui.label(RichText::new(t).color(WARN).size(13.0)); }
        let over = ui.input(|i| !i.raw.hovered_files.is_empty());
        ui.painter().rect_filled(drop, 12.0, if over { HOVER } else { BG.gamma_multiply(0.6) });
        let q = drop.shrink(0.5);
        ui.painter().extend(Shape::dashed_line(&[q.left_top(), q.right_top(), q.right_bottom(), q.left_bottom(), q.left_top()], Stroke::new(1.3, if over { WARM } else { HOVER }), 7.0, 5.0));
        ui.painter().text(drop.center() - vec2(0.0, 19.0), Align2::CENTER_CENTER, "Drop a picture here", FontId::proportional(14.0), if over { TEXT } else { DIM });
        let b = Rect::from_center_size(drop.center() + vec2(0.0, 14.0), vec2(96.0, 32.0));
        if ui.put(b, Button::new("Browse…")).clicked() { self.bg.pick(Pick::Cover(c.id), true) }
        if find || art {
            let old = self.custom.take();
            std::mem::swap(c, self.custom.insert(Custom { id: c.id, turn: c.turn, name: String::new(), side: c.side, edit: [None, None], own: c.own, lock: true, words: String::new(), games: None, game: 0, art: [None, None], asking: false, getting: None, page: 0, small: HashMap::new(), ask: None, alive: c.alive.clone(), bad: None, saving: false }));
            if find { self.ask_games() } else { self.ask_art() }
            if let Some(x) = &mut self.custom { std::mem::swap(c, x) }
            self.custom = old;
        }
    }
    fn art_small(&self, c: &mut Custom, u: &str) -> Option<TextureHandle> {
        if let Some(t) = c.small.get(u) { return t.clone() }
        c.small.insert(u.into(), None);
        let (b, t, live) = (self.bg.clone(), c.turn, Arc::downgrade(&c.alive));
        let tx = c.ask.get_or_insert_with(|| {
            let (tx, rx) = channel::<String>();
            std::thread::spawn(move || for u in rx {
                if live.upgrade().is_none() { return }
                let i = covers::get_art(&u).ok().map(|p| ready(&p));
                b.send(Ev::Custom(t, News::Small(u, i)));
            });
            tx
        });
        let _ = tx.send(u.into());
        None
    }

    /// The game's tile in the library, as large as it is there.
    fn icon_look(&self, ui: &Ui, r: Rect, e: &Edit, name: &str) {
        let tile = Rect::from_min_size(r.min, vec2(174.0, 150.0)).translate(vec2(0.0, 13.0));
        let p = ui.painter();
        p.rect(tile, 16.0, CARD, Stroke::new(1.0, LINE), StrokeKind::Inside);
        glow(&p.with_clip_rect(tile.shrink(1.0)), pos2(tile.center().x, tile.top() + 56.0), 88.0, self.tints.get(&self.custom_id(name)).copied().unwrap_or(ACCENT).gamma_multiply(0.4));
        let put = |c: Pos2, s: f32| {
            // Never stretched: what isn't square stands in the middle of its square.
            let b = Rect::from_center_size(c, e.crop.size() * (s / e.crop.size().max_elem()));
            let round = if covers::rounds(&e.pic, [e.crop.left(), e.crop.top(), e.crop.width(), e.crop.height()]) { s * covers::CORNER } else { 0.0 };
            p.add(epaint::RectShape::filled(b, round, Color32::WHITE).with_texture(e.tex.id(), fill(e.crop, e.size(), e.crop.aspect_ratio())));
        };
        put(pos2(tile.center().x, tile.top() + 56.0), 72.0);
        let mut j = text::LayoutJob::simple_singleline(name.into(), FontId::new(14.5, FontFamily::Name("bold".into())), TEXT);
        j.wrap = text::TextWrapping::truncate_at_width(tile.width() - 20.0);
        let g = p.layout_job(j);
        p.galley(pos2(tile.center().x - g.size().x / 2.0, tile.top() + 108.0), g, TEXT);
        put(pos2(tile.right() + 92.0, tile.center().y), 132.0);
        put(pos2(tile.right() + 200.0, tile.center().y), 48.0);
    }
    fn custom_id(&self, name: &str) -> i64 { self.games.iter().find(|g| g.installed && g.name == name).map_or(0, |g| g.id) }
    /// The strip on top of the game's page, smaller but with everything that lies on it.
    fn strip_look(&self, ui: &Ui, r: Rect, e: &Edit, name: &str) {
        let ratio = self.shape(Side::Wide);
        let w = r.width().min(r.height() * ratio);
        let q = Rect::from_min_size(r.min, vec2(w, w / ratio));
        let k = w / self.strip.x;
        let p = ui.painter();
        p.add(epaint::RectShape::filled(q, 20.0 * k, Color32::WHITE).with_texture(e.tex.id(), fill(e.crop, e.size(), ratio)));
        let ink = Color32::from_rgba_unmultiplied(10, 12, 26, 235);
        fx::stripes(p, q, 20.0 * k, 0.0, &[(q.left(), ink), (q.left() + 19.0 * k, ink), (q.left() + q.width() * 0.75, Color32::TRANSPARENT)]);
        p.rect_stroke(q, 20.0 * k, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let mut j = text::LayoutJob::simple_singleline(name.into(), FontId::new(30.0 * k, FontFamily::Name("head".into())), TEXT);
        j.wrap = text::TextWrapping::truncate_at_width(q.width() * 0.55);
        p.galley(q.min + vec2(28.0, 46.0) * k, p.layout_job(j), TEXT);
        p.rect_filled(Rect::from_min_size(q.min + vec2(28.0, 124.0) * k, vec2(116.0, 40.0) * k), 20.0 * k, WARM);
        p.text(q.min + vec2(28.0 + 58.0, 124.0 + 20.0) * k, Align2::CENTER_CENTER, "Play", FontId::new(17.0 * k, FontFamily::Name("bold".into())), Color32::from_rgb(48, 26, 8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect { Rect::from_min_size(pos2(x, y), vec2(w, h)) }
    fn same(a: Rect, b: Rect) { assert!(a.min.distance(b.min) < 0.01 && a.max.distance(b.max) < 0.01, "{a:?} {b:?}") }
    #[test]
    fn the_frame_moves_and_stays_inside() {
        let s = vec2(400.0, 200.0);
        same(start(s, Some(1.0)), r(100.0, 0.0, 200.0, 200.0));
        same(start(s, Some(4.0)), r(0.0, 50.0, 400.0, 100.0));
        same(start(s, None), r(0.0, 0.0, 400.0, 200.0));
        same(pull(r(100.0, 50.0, 100.0, 100.0), (0, 0), vec2(-500.0, 20.0), s, Some(1.0)), r(0.0, 70.0, 100.0, 100.0));
        same(pull(r(100.0, 50.0, 100.0, 100.0), (0, 0), vec2(900.0, 900.0), s, None), r(300.0, 100.0, 100.0, 100.0));
    }
    #[test]
    fn a_locked_frame_keeps_its_shape_whatever_is_pulled() {
        let s = vec2(400.0, 200.0);
        same(pull(r(100.0, 50.0, 100.0, 50.0), (1, 1), vec2(40.0, 0.0), s, Some(2.0)), r(100.0, 50.0, 140.0, 70.0));
        // The far corner stays where it is.
        same(pull(r(100.0, 50.0, 100.0, 50.0), (-1, -1), vec2(-20.0, 0.0), s, Some(2.0)), r(80.0, 40.0, 120.0, 60.0));
        for k in [0.5, 1.0, 2.0, 4.5, 8.0] {
            let a = lock(r(30.0, 20.0, 300.0, 100.0), s, k);
            assert!((a.aspect_ratio() - k).abs() < 0.01 && Rect::from_min_size(Pos2::ZERO, s).expand(0.01).contains_rect(a), "{k} {a:?}");
            for g in [(-1, -1), (1, -1), (1, 1), (-1, 1), (-1, 0), (1, 0), (0, -1), (0, 1), (0, 0)] {
                for d in [-700.0f32, -33.0, 0.0, 12.0, 700.0] { for f in [-1.0, 1.0] {
                    let b = pull(a, g, vec2(d, d * f), s, Some(k));
                    assert!((b.aspect_ratio() - k).abs() < 0.02 * k && b.width() > 5.0 && Rect::from_min_size(Pos2::ZERO, s).expand(0.01).contains_rect(b), "{k} {g:?} {d} {b:?}");
                } }
            }
        }
    }
    #[test]
    fn a_free_frame_takes_any_shape() {
        let s = vec2(400.0, 200.0);
        same(pull(r(100.0, 50.0, 100.0, 50.0), (1, 0), vec2(500.0, 9.0), s, None), r(100.0, 50.0, 300.0, 50.0));
        same(pull(r(100.0, 50.0, 100.0, 50.0), (-1, 1), vec2(900.0, 30.0), s, None), r(176.0, 50.0, 24.0, 80.0));
        let z = zoom(r(100.0, 50.0, 100.0, 50.0), 99.0, s);
        same(z, r(0.0, 0.0, 400.0, 200.0));
        assert!(zoom(z, 0.0001, s).height() >= LEAST - 0.01);
        // A picture smaller than the smallest frame still works.
        let t = vec2(10.0, 12.0);
        for k in [None, Some(1.0)] { assert!(Rect::from_min_size(Pos2::ZERO, t).expand(0.01).contains_rect(pull(start(t, k), (1, 1), vec2(-50.0, 50.0), t, k))) }
    }
    #[test]
    fn corners_come_before_edges() {
        let q = r(100.0, 100.0, 200.0, 100.0);
        assert_eq!([pos2(104.0, 96.0), pos2(290.0, 190.0), pos2(104.0, 150.0), pos2(200.0, 205.0), pos2(200.0, 150.0)].map(|m| grip(q, m)), [Some((-1, -1)), Some((1, 1)), Some((-1, 0)), Some((0, 1)), Some((0, 0))]);
        assert_eq!(grip(q, pos2(50.0, 50.0)), None);
    }
    #[test]
    fn the_strip_shows_the_middle_of_another_shape() {
        same(fill(r(0.0, 0.0, 100.0, 100.0), vec2(100.0, 200.0), 2.0), r(0.0, 0.125, 1.0, 0.25));
        same(fill(r(50.0, 0.0, 50.0, 50.0), vec2(100.0, 100.0), 1.0), r(0.5, 0.0, 0.5, 0.5));
    }
    #[test]
    fn page_numbers() {
        let t = |a, n| numbers(a, n).iter().map(|x| x.map_or("…".into(), |p| (p + 1).to_string())).collect::<Vec<_>>().join(" ");
        assert_eq!([t(0, 3), t(0, 12), t(5, 12), t(11, 12), t(3, 8), t(0, 0)], ["1 2 3", "1 2 3 4 … 12", "1 … 5 6 7 … 12", "1 … 9 10 11 12", "1 … 3 4 5 … 8", ""]);
    }
    /// Drags the lower right corner of the frame with the mouse, as a person would.
    #[test]
    fn the_mouse_crops() {
        let ctx = Context::default();
        let tex = ctx.load_texture("t", ColorImage::filled([400, 200], Color32::WHITE), TextureOptions::LINEAR);
        let mut e = Edit { pic: Arc::new(Pic { w: 400, h: 200, rgba: vec![255; 400 * 200 * 4] }), tex, crop: r(0.0, 0.0, 200.0, 200.0), grab: None, touched: false };
        let mut t = 0.0;
        // Shown at its own size, 12 points in.
        let at = pos2(12.0, 12.0);
        let mut f = |e: &mut Edit, ev: Vec<Event>| {
            t += 0.05;
            let i = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), time: Some(t), events: ev, ..Default::default() };
            ctx.run_ui(i, |ui| cropper(ui, r(0.0, 0.0, 424.0, 224.0), e, Some(1.0))).textures_delta.clear();
        };
        let b = |p: Pos2, pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let p = at + vec2(200.0, 200.0);
        f(&mut e, vec![Event::PointerMoved(p)]);
        f(&mut e, vec![b(p, true)]);
        f(&mut e, vec![Event::PointerMoved(p - vec2(50.0, 50.0))]);
        f(&mut e, vec![Event::PointerMoved(p - vec2(100.0, 100.0))]);
        f(&mut e, vec![b(p - vec2(100.0, 100.0), false)]);
        same(e.crop, r(0.0, 0.0, 100.0, 100.0));
        let p = at + vec2(50.0, 50.0);
        f(&mut e, vec![Event::PointerMoved(p)]);
        f(&mut e, vec![b(p, true)]);
        f(&mut e, vec![Event::PointerMoved(p + vec2(60.0, 30.0))]);
        f(&mut e, vec![Event::PointerMoved(p + vec2(120.0, 30.0))]);
        f(&mut e, vec![b(p + vec2(120.0, 30.0), false)]);
        same(e.crop, r(120.0, 30.0, 100.0, 100.0));
        assert!(e.touched && e.grab.is_none());
    }
}
