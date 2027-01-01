//! Screenshots, clips and recordings, game by game, and a place to watch them.
//! The folders are read when the page opens or the window comes back, never in between.
use super::*;
use super::customize::{numbers, pages};
use crate::player::{self, Player};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What { Shot, Clip, Rec }
impl What {
    const ALL: [What; 3] = [What::Shot, What::Clip, What::Rec];
    fn name(self) -> &'static str { match self { What::Shot => "Screenshot", What::Clip => "Clip", What::Rec => "Recording" } }
    fn many(self) -> &'static str { match self { What::Shot => "Screenshots", What::Clip => "Clips", What::Rec => "Recordings" } }
    fn color(self) -> Color32 { match self { What::Shot => fx::CYAN, What::Clip => WARM, What::Rec => BAD } }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub path: PathBuf,
    /// The folder it is in, lower case: the game's name as far as a folder can have it.
    pub folder: String,
    /// "2027-01-01 21-05-17", and with its number if there were two in a second.
    pub stamp: String,
    pub what: What,
    pub bytes: u64,
    /// Seconds; none for pictures and for what is still being written.
    pub len: Option<f64>,
}

/// What kind of capture a file is; None for anything GameHub didn't make.
/// Before the kind was part of the name, only the diary knew a clip from a recording.
fn kind(file: &str, diary: &std::collections::HashSet<String>) -> Option<(String, What)> {
    let (stem, ext) = file.rsplit_once('.')?;
    let (day, rest) = (stem.get(..19)?, stem.get(19..)?);
    if !day.bytes().enumerate().all(|(i, b)| match i { 4 | 7 | 13 | 16 => b == b'-', 10 => b == b' ', _ => b.is_ascii_digit() }) { return None }
    let what = match ext.to_ascii_lowercase().as_str() {
        "png" => What::Shot,
        "mp4" if rest.ends_with(" clip") || diary.contains(&file.to_lowercase()) => What::Clip,
        "mp4" => What::Rec,
        _ => return None,
    };
    Some((stem.trim_end_matches(" clip").trim_end_matches(" recording").to_string(), what))
}

/// Everything in the folders of the games, or in this one of them, newest first.
pub fn list(base: &Path, only: Option<&str>) -> Vec<Item> {
    let diary: std::collections::HashSet<String> = std::fs::read_to_string(data_dir().join("activity.txt")).unwrap_or_default().lines()
        .filter_map(|l| l.get(21..)?.strip_prefix("clip: ")?.rsplit(['\\', '/']).next().map(|x| x.to_lowercase())).filter(|x| x.ends_with(".mp4")).collect();
    let dirs = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten();
    let mut v = vec![];
    for d in dirs(base).filter(|d| d.file_type().is_ok_and(|t| t.is_dir())) {
        let folder = d.file_name().to_string_lossy().to_lowercase();
        if only.is_some_and(|o| o != folder) { continue }
        for f in dirs(&d.path()) {
            let Some((stamp, what)) = kind(&f.file_name().to_string_lossy(), &diary) else { continue };
            let Ok(m) = f.metadata() else { continue };
            if !m.is_file() { continue }
            let len = if what == What::Shot { None } else { player::length(&f.path()) };
            v.push(Item { path: f.path(), folder: folder.clone(), stamp, what, bytes: m.len(), len });
        }
    }
    v.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    v
}

/// The captures of one game. Hidden games share one group without a name, whatever their folders are called.
#[derive(Clone, PartialEq, Debug)]
struct Group { key: String, name: String, game: Option<i64>, items: Vec<usize>, bytes: u64 }
const SECRET: &str = "?hidden";

fn groups(items: &[Item], games: &[Game], show_hidden: bool) -> Vec<Group> {
    let mut v: Vec<Group> = vec![];
    for (i, x) in items.iter().enumerate() {
        let mut same: Vec<&Game> = games.iter().filter(|g| safe_name(&g.name).to_lowercase() == x.folder).collect();
        same.sort_by_key(|g| !g.installed);
        // One hidden copy of a game is enough to keep its name to itself.
        let hidden = x.folder == "other" && same.is_empty() || same.iter().any(|g| g.hidden);
        if hidden && !show_hidden { continue }
        let key = if hidden { SECRET } else { &x.folder };
        let at = v.iter().position(|g| g.key == key).unwrap_or_else(|| {
            let name = if hidden { "Hidden games".into() } else { same.first().map(|g| g.name.clone()).or_else(|| x.path.parent()?.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default() };
            v.push(Group { key: key.into(), name, game: same.first().filter(|_| !hidden).map(|g| g.id), items: vec![], bytes: 0 });
            v.len() - 1
        });
        v[at].items.push(i);
        v[at].bytes += x.bytes;
    }
    v
}

/// A small preview, from Windows, which keeps those it made before.
fn preview(p: &Path) -> Option<Arc<ColorImage>> { unsafe {
    use windows::Win32::{Graphics::Gdi::*, System::Com::*, UI::Shell::*};
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(&windows::core::HSTRING::from(p), None).ok()?;
    let b = f.GetImage(windows::Win32::Foundation::SIZE { cx: 480, cy: 270 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK).ok()?;
    let mut m = BITMAP::default();
    GetObjectW(b.into(), size_of::<BITMAP>() as i32, Some(&mut m as *mut _ as _));
    let (w, h) = (m.bmWidth.max(0) as usize, m.bmHeight.unsigned_abs() as usize);
    let mut px = vec![0u8; w * h * 4];
    let mut i = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
    let dc = GetDC(None);
    let n = GetDIBits(dc, b, 0, h as u32, Some(px.as_mut_ptr() as _), &mut i, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    let _ = DeleteObject(b.into());
    if n == 0 || w * h == 0 { return None }
    for c in px.chunks_exact_mut(4) { c.swap(0, 2); c[3] = 255 }
    Some(Arc::new(ColorImage::from_rgba_unmultiplied([w, h], &px)))
} }

/// The capture being looked at.
struct Open { item: Item, player: Option<Player>, pic: Option<TextureHandle>, gone: bool, drag: Option<f64> }

pub struct Gallery {
    items: Option<Rc<Vec<Item>>>,
    /// Whose captures `items` holds: one game's folder, or everything. And what was asked for last.
    scope: Option<String>,
    asked: Option<Option<String>>,
    /// The page of captures on a game's own page.
    page: usize,
    /// Opened from a game's page: what was chosen here before, and how far that page was scrolled.
    from: Option<(Option<String>, Option<What>, f32)>,
    /// The chosen game's group; none for all of them.
    pick: Option<String>,
    only: Option<What>,
    open: Option<Open>,
    /// Previews, and the pass they were last seen in.
    small: HashMap<PathBuf, (Option<TextureHandle>, u64)>,
    ask: Option<Sender<PathBuf>>,
    /// Clips without sound, until it is switched on again or GameHub closes.
    quiet: bool,
    /// Test hook: open the newest one of this kind when the list is there.
    pub first: Option<What>,
}
impl Default for Gallery {
    fn default() -> Self { Gallery { items: None, scope: None, asked: None, page: 0, from: None, pick: None, only: None, open: None, small: HashMap::new(), ask: None, quiet: false, first: None } }
}
impl Gallery {
    /// The page is left: the clip stops and the previews' memory is free again.
    pub fn leave(&mut self) {
        if self.items.is_none() && self.asked.is_none() { return }
        let (pick, only) = match self.from.take() { Some((p, o, _)) => (p, o), None => (self.pick.take(), self.only) };
        *self = Gallery { pick, only, quiet: self.quiet, ..Default::default() }
    }
    /// Nothing plays on a game's own page, and only the previews in sight are kept.
    pub fn rest(&mut self, pass: u64) {
        self.open = None;
        if let Some((p, o, _)) = self.from.take() { (self.pick, self.only) = (p, o) }
        if self.small.len() > 24 { self.small.retain(|_, x| x.1 + 2 >= pass) }
    }
    /// Closes what is open. False when that leads back to another page: then to this place on it.
    pub fn close(&mut self) -> Result<bool, f32> { let was = self.open.take().is_some(); match &self.from { Some(f) if was => Err(f.2), _ => Ok(was) } }
    pub fn came(&mut self, scope: Option<String>, v: Vec<Item>) {
        if self.asked.as_ref() != Some(&scope) { return }
        if self.scope != scope { self.page = 0 }
        self.items = Some(Rc::new(v));
        self.scope = scope;
        self.asked = None;
        self.small.retain(|_, x| x.0.is_some()); }
    pub fn preview(&mut self, ctx: &Context, p: PathBuf, i: Option<Arc<ColorImage>>) {
        if let (Some(x), Some(i)) = (self.small.get_mut(&p), i) { x.0 = Some(ctx.load_texture("preview", i, TextureOptions::LINEAR)) }
    }
    pub fn photo(&mut self, ctx: &Context, p: PathBuf, i: Option<Arc<ColorImage>>) {
        if let Some(o) = self.open.as_mut().filter(|o| o.item.path == p) {
            o.gone = i.is_none();
            o.pic = i.map(|i| ctx.load_texture("photo", i, TextureOptions::LINEAR));
        }
    }
}

/// The sign of each kind, in a box of 16 by 16.
fn sign(p: &Painter, c: Pos2, w: What, col: Color32) {
    let s = Stroke::new(1.6, col);
    match w {
        What::Shot => {
            p.rect_stroke(Rect::from_center_size(c, vec2(15.0, 12.0)), 2.5, s, StrokeKind::Middle);
            p.circle_filled(c + vec2(-3.2, -2.2), 1.6, col);
            p.add(Shape::line(vec![c + vec2(-6.0, 4.0), c + vec2(-1.5, 0.2), c + vec2(1.0, 2.6), c + vec2(3.2, -0.6), c + vec2(6.5, 3.6)], Stroke::new(1.5, col)));
        }
        What::Clip => {
            p.rect_stroke(Rect::from_center_size(c, vec2(15.0, 12.0)), 2.5, s, StrokeKind::Middle);
            p.add(Shape::convex_polygon(vec![c + vec2(-2.2, -3.4), c + vec2(3.6, 0.0), c + vec2(-2.2, 3.4)], col, Stroke::NONE));
        }
        What::Rec => {
            p.circle_stroke(c, 7.0, s);
            p.circle_filled(c, 3.6, col);
        }
    }
}
/// One line, cut off where the room ends.
fn line(p: &Painter, at: Pos2, t: &str, f: FontId, c: Color32, room: f32) {
    let mut j = text::LayoutJob::simple_singleline(t.into(), f, c);
    j.wrap = text::TextWrapping::truncate_at_width(room.max(10.0));
    let g = p.layout_job(j);
    p.galley(at - vec2(0.0, g.size().y / 2.0), g, c);
}
fn strong(s: f32) -> FontId { FontId::new(s, FontFamily::Name("bold".into())) }
/// A file name's time as "1 Jan 2027, 21:05".
fn day(s: &str) -> String { fmt_stamp(s).unwrap_or_else(|| s.into()) }
fn cover(t: &TextureHandle, r: Rect) -> Rect {
    let s = t.resolution_vec2();
    let (a, b) = (s.x / s.y, r.width() / r.height());
    Rect::from_center_size(pos2(0.5, 0.5), if a > b { vec2(b / a, 1.0) } else { vec2(1.0, a / b) })
}
/// A round button with a drawn sign.
fn round(ui: &mut Ui, size: f32, t: &str, draw: impl FnOnce(&Painter, Pos2, Color32)) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, t));
    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    ui.painter().circle(r.center(), size / 2.0 - 1.0, CARD.lerp_to_gamma(HOVER, h), Stroke::new(1.0, LINE.lerp_to_gamma(ACCENT, h)));
    draw(ui.painter(), r.center(), TEXT);
    resp.on_hover_text(t).on_hover_cursor(CursorIcon::PointingHand).clicked()
}
/// A bar to drag: gives the place from 0 to 1 while the mouse is down, and whether it was let go.
fn bar(ui: &mut Ui, w: f32, k: f32, t: &str) -> Option<(f32, bool)> {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::slider(true, k as f64, t));
    let (y, a, b) = (r.center().y, r.left() + 7.0, r.right() - 7.0);
    let at = |x: f32| ((x - a) / (b - a)).clamp(0.0, 1.0);
    let hit = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.drag_stopped() || resp.clicked()).map(|m| at(m.x));
    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.dragged());
    let (x, p) = (a + (b - a) * hit.unwrap_or(k).clamp(0.0, 1.0), ui.painter());
    p.line_segment([pos2(a, y), pos2(b, y)], Stroke::new(4.0 + h, HOVER));
    p.line_segment([pos2(a, y), pos2(x, y)], Stroke::new(4.0 + h, WARM));
    p.circle_filled(pos2(x, y), 5.0 + 1.5 * h, Color32::WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand);
    hit.map(|k| (k, !ui.input(|i| i.pointer.any_down())))
}

impl App {
    pub(super) fn look_for_captures(&mut self, scope: Option<String>) {
        if self.gal.asked.as_ref() == Some(&scope) { return }
        self.gal.asked = Some(scope.clone());
        let b = crate::clip::base(&self.set.clips);
        self.bg.run(move || { let v = list(&b, scope.as_deref()); Ev::Captures(scope, v) });
    }
    /// Looks again at whatever is shown now.
    pub(super) fn captures_again(&mut self) { if self.gal.items.is_some() { let f = self.gal.scope.clone(); self.look_for_captures(f) } }
    /// The captures of the game whose page is open: one row at a time, so only those few are ever loaded.
    /// Gives how much of the window it would like to have for itself; the cards above leave that free.
    pub(super) fn captures_of(&mut self, g: &Game) -> f32 {
        if !self.set.clips.shown() { return 0.0 }
        let f = Some(safe_name(&g.name).to_lowercase());
        if self.gal.scope != f || self.gal.items.is_none() { self.look_for_captures(f); return 0.0 }
        if groups(self.gal.items.as_ref().unwrap(), &self.games, self.set.show_hidden).is_empty() { 0.0 } else { 96.0 }
    }
    pub(super) fn captures_card(&mut self, ui: &mut Ui) {
        let all = self.gal.items.clone().unwrap_or_default();
        let Some(g) = groups(&all, &self.games, self.set.show_hidden).into_iter().next() else { return };
        let (mut open, mut want) = (false, None);
        card(ui, |ui| {
            let w = ui.available_width();
            let cols = ((w + 12.0) / 212.0).floor().max(1.0) as usize;
            let cw = (w - 12.0 * (cols as f32 - 1.0)) / cols as f32;
            let n = g.items.len().div_ceil(cols);
            ui.horizontal(|ui| {
                ui.label(bold("Screenshots and clips", 17.0));
                ui.label(dim(format!("{}  ·  {}", g.items.len(), fmt_bytes(g.bytes))));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    open = ui.button("Open in Gallery").clicked();
                    // Right to left: the numbers keep their order in a row of their own.
                    ui.allocate_ui_with_layout(vec2(30.0 * (numbers(self.gal.page, n).len() + 2) as f32, 26.0), Layout::left_to_right(Align::Center), |ui| pages(ui, &mut self.gal.page, n));
                });
            });
            let size = vec2(cw, (cw * 9.0 / 16.0).round() + 52.0);
            let (area, _) = ui.allocate_exact_size(vec2(w, size.y), Sense::hover());
            if !ui.is_rect_visible(area) { return }
            let pass = ui.ctx().cumulative_pass_nr();
            for (k, i) in g.items.iter().skip(self.gal.page * cols).take(cols).enumerate() {
                let r = Rect::from_min_size(area.min + vec2(k as f32 * (cw + 12.0), 0.0), size);
                if self.capture_card(ui, r, &all[*i], None, pass) { want = Some(all[*i].clone()) }
            }
        });
        if !open && want.is_none() { return }
        let was = (self.gal.pick.take(), self.gal.only.take(), self.at);
        self.gal.pick = Some(g.key.clone());
        // The button goes to the gallery for good; a capture comes back here when it is closed.
        if let Some(x) = want { self.gal.from = Some(was); self.show_capture(&x) }
        self.page = Page::Gallery;
    }
    fn small(&mut self, p: &Path, pass: u64) -> Option<TextureHandle> {
        if let Some(x) = self.gal.small.get_mut(p) { x.1 = pass; return x.0.clone() }
        self.gal.small.insert(p.into(), (None, pass));
        let b = self.bg.clone();
        let tx = self.gal.ask.get_or_insert_with(|| {
            let (tx, rx) = channel::<PathBuf>();
            std::thread::spawn(move || for p in rx { let i = preview(&p); b.send(Ev::Preview(p, i)) });
            tx
        });
        let _ = tx.send(p.into());
        None
    }
    /// How loud clips play, from 0 to 1: the volume in Settings, whether the window's own sounds are on or not.
    fn loud(&self) -> f64 { crate::sound::gain(!self.gal.quiet, self.set.volume) as f64 }
    fn show_capture(&mut self, x: &Item) {
        let ctx = self.bg.ctx.clone();
        let player = (x.what != What::Shot).then(|| Player::open(&x.path, self.loud(), (1280, 720), move || ctx.request_repaint()));
        if x.what == What::Shot {
            let p = x.path.clone();
            self.bg.run(move || { let i = std::fs::read(&p).ok().and_then(|b| crate::icons::decode(b, 2560)).map(|i| ready(&i)); Ev::Photo(p, i) });
        }
        self.gal.open = Some(Open { item: x.clone(), player, pic: None, gone: false, drag: None });
    }

    pub(super) fn gallery_page(&mut self, ui: &mut Ui) {
        // From a game's page only its own captures are known yet.
        if self.gal.items.is_none() || self.gal.scope.is_some() { self.look_for_captures(None) }
        let all = self.gal.items.clone().unwrap_or_default();
        let gs = groups(&all, &self.games, self.set.show_hidden);
        if let Some(w) = self.gal.first.filter(|_| !all.is_empty()) {
            self.gal.first = None;
            // A test makes no noise.
            self.gal.quiet = true;
            if let Some(x) = all.iter().find(|x| x.what == w) { self.show_capture(x) }
        }
        if self.gal.pick.as_ref().is_some_and(|k| !gs.iter().any(|g| g.key == *k)) && self.gal.items.is_some() { self.gal.pick = None }
        // In order of time, whichever groups they come from.
        let mut shown: Vec<(usize, usize)> = gs.iter().enumerate().filter(|(_, g)| self.gal.pick.as_ref().is_none_or(|k| *k == g.key)).flat_map(|(n, g)| g.items.iter().map(move |i| (*i, n))).collect();
        shown.sort();
        let count = |w: What| shown.iter().filter(|x| all[x.0].what == w).count();
        let counts = What::ALL.map(count);
        if let Some(w) = self.gal.only { if self.gal.open.is_none() && counts[w as usize] == 0 { self.gal.only = None } else { shown.retain(|x| all[x.0].what == w) } }
        // Hidden in the meantime, or deleted in Explorer: not shown any longer.
        if let Some(o) = &self.gal.open {
            if self.gal.items.is_some() && !gs.iter().any(|g| g.items.iter().any(|i| all[*i].path == o.item.path)) { self.gal.open = None }
        }
        if self.gal.open.is_some() { self.watch_page(ui, &all, &gs, &shown); return }
        self.title(ui, "Gallery");
        if self.gal.items.is_none() { busy(ui, "Looking…"); return }
        if gs.is_empty() {
            ui.add_space(40.0);
            self.robot(ui, 150.0);
            let k = &self.set.clips;
            let t = format!("Nothing here yet. While you play, {} takes a screenshot and {} starts and stops a recording.", k.shot.replace('+', " + "), k.rec.replace('+', " + "));
            ui.vertical_centered(|ui| ui.label(dim(t)));
            return;
        }
        self.game_row(ui, &gs, all.len());
        ui.horizontal(|ui| {
            for (w, n) in What::ALL.into_iter().zip(counts) {
                if n == 0 { continue }
                let on = self.gal.only == Some(w);
                let g = ui.painter().layout_no_wrap(format!("{}  {n}", w.many()), FontId::proportional(13.5), TEXT);
                let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 46.0, 30.0), Sense::click());
                resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, w.many()));
                let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                ui.painter().rect(r, 15.0, if on { HOVER } else { CARD.gamma_multiply(0.5 + 0.4 * h) }, Stroke::new(1.0, if on { w.color() } else { LINE }), StrokeKind::Inside);
                sign(ui.painter(), pos2(r.left() + 20.0, r.center().y), w, w.color());
                ui.painter().galley(pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, TEXT);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { self.gal.only = if on { None } else { Some(w) } }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                if ui.button("Open folder").clicked() {
                    let d = self.gal.pick.as_ref().and_then(|k| gs.iter().find(|g| g.key == *k && g.key != SECRET)).and_then(|g| all[g.items[0]].path.parent().map(|p| p.to_path_buf())).unwrap_or_else(|| crate::clip::base(&self.set.clips));
                    let _ = shell_open(&d.to_string_lossy(), "", "");
                }
                ui.label(dim(fmt_bytes(shown.iter().map(|x| all[x.0].bytes).sum())));
            });
        });
        ui.add_space(4.0);
        let pass = ui.ctx().cumulative_pass_nr();
        let mut want = None;
        let out = self.area("gallery").show(ui, |ui| {
            let scrolling = fx::auto_scroll(ui);
            let w = ui.available_width() - 14.0;
            let cols = ((w + 14.0) / 250.0).floor().max(1.0);
            let cw = (w - 14.0 * (cols - 1.0)) / cols;
            let size = vec2(cw, (cw * 9.0 / 16.0).round() + 52.0);
            let rows = shown.len().div_ceil(cols as usize);
            let (area, _) = ui.allocate_exact_size(vec2(w, rows as f32 * (size.y + 14.0)), Sense::hover());
            // Only what can be seen is drawn, so a thousand captures cost no more than twelve.
            let seen = ui.clip_rect().expand(size.y);
            for (n, (i, g)) in shown.iter().enumerate() {
                let at = area.min + vec2((n % cols as usize) as f32 * (cw + 14.0), (n / cols as usize) as f32 * (size.y + 14.0));
                let r = Rect::from_min_size(at, size);
                if !seen.intersects(r) { continue }
                let x = &all[*i];
                let name = if self.gal.pick.is_none() { Some(gs[*g].name.as_str()) } else { None };
                if self.capture_card(ui, r, x, name, pass) && !scrolling { want = Some(x.clone()) }
            }
        });
        self.at = out.state.clamped_offset().y;
        // Previews far away give their memory back.
        if self.gal.small.len() > 160 { self.gal.small.retain(|_, x| x.0.is_none() || x.1 + 2 >= pass) }
        if let Some(x) = want { self.show_capture(&x) }
    }

    /// One tile for each game, and one for all of them.
    fn game_row(&mut self, ui: &mut Ui, gs: &[Group], total: usize) {
        let total = total.min(gs.iter().map(|g| g.items.len()).sum());
        let mut pick = self.gal.pick.clone();
        ui.scope(|ui| {
        // The wheel moves the row sideways while the mouse is over it.
        ui.style_mut().always_scroll_the_only_direction = true;
        ScrollArea::horizontal().id_salt("gallery-games").auto_shrink([false, true]).show(ui, |ui| ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            for g in std::iter::once(None).chain(gs.iter().map(Some)) {
                let on = g.map(|g| &g.key) == pick.as_ref();
                let (name, n) = g.map_or(("All games", total), |g| (g.name.as_str(), g.items.len()));
                let (r, resp) = ui.allocate_exact_size(vec2(104.0, 112.0), Sense::click());
                resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
                let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                ui.painter().rect(r, 14.0, if on { HOVER } else { CARD.gamma_multiply(0.45 + 0.4 * h) }, Stroke::new(1.2, if on { WARM } else { LINE }), StrokeKind::Inside);
                let c = Rect::from_center_size(pos2(r.center().x, r.top() + 38.0), vec2(48.0, 48.0));
                match g {
                    None => nav_icon(ui.painter(), c.center(), 6, WARM),
                    Some(g) => match g.game.and_then(|i| self.game(i).cloned()) {
                        Some(x) => self.paint_icon(ui, c, &x),
                        None => {
                            ui.painter().rect_filled(c, 12.0, HOVER);
                            let t = if g.key == SECRET { '?' } else { g.name.chars().next().unwrap_or('?') };
                            ui.painter().text(c.center(), Align2::CENTER_CENTER, t.to_uppercase(), FontId::proportional(24.0), DIM);
                        }
                    },
                }
                let mut j = text::LayoutJob::simple_singleline(name.into(), strong(13.0), TEXT);
                j.wrap = text::TextWrapping::truncate_at_width(r.width() - 14.0);
                let t = ui.painter().layout_job(j);
                ui.painter().galley(pos2(r.center().x - t.size().x / 2.0, r.top() + 69.0), t, TEXT);
                ui.painter().text(pos2(r.center().x, r.top() + 96.0), Align2::CENTER_CENTER, n.to_string(), FontId::proportional(12.0), DIM);
                let t = g.map_or(name.to_string(), |g| format!("{name}, {}", fmt_bytes(g.bytes)));
                if resp.on_hover_text(t).on_hover_cursor(CursorIcon::PointingHand).clicked() { pick = g.map(|g| g.key.clone()) }
            }
        }));
        });
        if pick != self.gal.pick { self.gal.pick = pick; self.gal.only = None }
    }

    fn capture_card(&mut self, ui: &mut Ui, r: Rect, x: &Item, game: Option<&str>, pass: u64) -> bool {
        let resp = ui.interact(r, Id::unique(("capture", &x.path)), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{}, {}", x.what.name(), day(&x.stamp))));
        let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
        let t = self.small(&x.path, pass);
        let p = ui.painter();
        p.rect(r, 14.0, PANEL.lerp_to_gamma(CARD, h), Stroke::new(1.0, LINE.lerp_to_gamma(ACCENT, h)), StrokeKind::Inside);
        let pic = Rect::from_min_max(r.min + vec2(1.0, 1.0), pos2(r.right() - 1.0, r.bottom() - 52.0));
        let round = CornerRadius { nw: 13, ne: 13, sw: 0, se: 0 };
        match t {
            Some(t) => { p.add(epaint::RectShape::filled(pic, round, Color32::WHITE).with_texture(t.id(), cover(&t, pic))); }
            None => { p.rect_filled(pic, round, BG); sign(p, pic.center(), x.what, DIM); }
        }
        let b = Rect::from_min_size(pic.min + vec2(8.0, 8.0), vec2(30.0, 26.0));
        p.rect_filled(b, 8.0, Color32::from_black_alpha(185));
        sign(p, b.center(), x.what, x.what.color());
        if x.what != What::Shot {
            let g = p.layout_no_wrap(x.len.map_or("Unfinished".into(), |l| fmt_clock(l.round() as i64)), strong(12.5), Color32::WHITE);
            let b = Rect::from_min_max(pic.max - g.size() - vec2(20.0, 14.0), pic.max - vec2(8.0, 8.0));
            p.rect_filled(b, 7.0, Color32::from_black_alpha(185));
            p.galley(b.center() - g.size() / 2.0, g, Color32::WHITE);
        }
        let (a, e, y) = (r.left() + 12.0, r.right() - 12.0, r.bottom() - 52.0);
        let s = p.text(pos2(e, y + 17.0), Align2::RIGHT_CENTER, fmt_bytes(x.bytes), FontId::proportional(12.5), DIM);
        line(p, pos2(a, y + 17.0), game.unwrap_or(x.what.name()), strong(13.5), TEXT, s.left() - a - 8.0);
        line(p, pos2(a, y + 36.0), &day(&x.stamp), FontId::proportional(12.5), DIM, e - a);
        resp.on_hover_text(x.what.name()).on_hover_cursor(CursorIcon::PointingHand).clicked()
    }

    fn watch_page(&mut self, ui: &mut Ui, all: &[Item], gs: &[Group], shown: &[(usize, usize)]) {
        let x = self.gal.open.as_ref().unwrap().item.clone();
        let here = shown.iter().position(|s| all[s.0].path == x.path);
        let name = all.iter().position(|i| i.path == x.path).and_then(|i| gs.iter().find(|g| g.items.contains(&i))).map_or("", |g| &g.name);
        self.title(ui, name);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
            sign(ui.painter(), r.center(), x.what, x.what.color());
            let len = x.len.map(|l| format!("  ·  {}", fmt_clock(l.round() as i64))).unwrap_or_default();
            ui.label(dim(format!("{}  ·  {}  ·  {}{len}", x.what.name(), day(&x.stamp), fmt_bytes(x.bytes))));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Show in folder").clicked() { let _ = shell_open("explorer.exe", &format!("/select,\"{}\"", x.path.display()), ""); }
            });
        });
        let (mut go, mut louder, mut keep) = (0i32, false, false);
        let st = self.gal.open.as_ref().unwrap().player.as_ref().map(|p| p.state());
        // The picture takes what the bar below it leaves.
        let r = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), (ui.available_height() - 52.0).max(80.0)));
        let resp = ui.allocate_rect(r, Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Image, true, x.what.name()));
        let k = ui.ctx().pixels_per_point();
        let ctx = ui.ctx().clone();
        let typing = ctx.egui_wants_keyboard_input();
        let pressed = |k| !typing && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let o = self.gal.open.as_mut().unwrap();
        if let Some(pl) = &o.player {
            pl.fit((r.width() * k).round() as u32, (r.height() * k).round() as u32);
            if let Some(f) = pl.frame() {
                let i = ColorImage::from_rgba_premultiplied([f.w, f.h], &f.rgba);
                match &mut o.pic { Some(t) => t.set(i, TextureOptions::LINEAR), None => o.pic = Some(ctx.load_texture("clip", i, TextureOptions::LINEAR)) }
            }
        }
        let p = ui.painter();
        p.rect_filled(r, 14.0, Color32::from_rgb(5, 6, 13));
        if let Some(t) = &o.pic {
            let s = t.resolution_vec2();
            let z = (r.width() / s.x).min(r.height() / s.y);
            let q = Rect::from_center_size(r.center(), s * z);
            p.add(epaint::RectShape::filled(q, if q.width() > r.width() - 28.0 && q.height() > r.height() - 28.0 { 14.0 } else { 4.0 }, Color32::WHITE).with_texture(t.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
        } else if o.gone || st.is_some_and(|s| s.failed) {
            p.text(r.center(), Align2::CENTER_CENTER, if x.what != What::Shot && x.len.is_none() { "This recording has no end yet. It can be watched once the game or the recording has ended." } else { "This file can't be opened here. \"Show in folder\" finds it for another program." }, FontId::proportional(15.0), DIM);
        } else {
            motion::orb_at(ui, r.center(), Orb::Look);
        }
        if let (Some(pl), Some(s)) = (&o.player, st.filter(|s| !s.failed)) {
            let mut flip = resp.on_hover_cursor(CursorIcon::PointingHand).clicked() || pressed(Key::Space);
            if !s.playing && o.pic.is_some() {
                p.circle_filled(r.center(), 34.0, Color32::from_black_alpha(150));
                let c = r.center() + vec2(2.0, 0.0);
                p.add(Shape::convex_polygon(vec![c + vec2(-10.0, -14.0), c + vec2(14.0, 0.0), c + vec2(-10.0, 14.0)], Color32::WHITE, Stroke::NONE));
            }
            let len = if s.len > 0.0 { s.len } else { x.len.unwrap_or(0.0) };
            for (k, d) in [(Key::ArrowLeft, -5.0), (Key::ArrowRight, 5.0)] { if pressed(k) { pl.seek((s.at + d).clamp(0.0, len)) } }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if round(ui, 36.0, if s.playing { "Pause" } else { "Play" }, |p, c, col| if s.playing {
                    for x in [-4.0, 4.0] { p.rect_filled(Rect::from_center_size(c + vec2(x, 0.0), vec2(4.0, 13.0)), 1.0, col); }
                } else { p.add(Shape::convex_polygon(vec![c + vec2(-4.0, -7.0), c + vec2(7.5, 0.0), c + vec2(-4.0, 7.0)], col, Stroke::NONE)); }) { flip = true }
                let at = o.drag.unwrap_or(s.at);
                ui.add_sized([112.0, 26.0], Label::new(RichText::new(format!("{} / {}", fmt_clock(if s.ended && o.drag.is_none() { len.round() } else { at } as i64), fmt_clock(len.round() as i64))).size(13.5)));
                let w = ui.available_width() - 232.0;
                match bar(ui, w.max(60.0), if len > 0.0 { (at / len) as f32 } else { 0.0 }, "Place in the clip") {
                    Some((k, end)) => {
                        let to = k as f64 * len;
                        // While the bar is dragged, the picture follows it.
                        if o.drag.is_none_or(|d| (d - to).abs() > 0.03) || end { pl.seek(to) }
                        o.drag = (!end).then_some(to);
                    }
                    None => o.drag = None,
                }
                let (was, mut v) = (self.set.volume / 100.0, if self.gal.quiet { 0.0 } else { self.set.volume / 100.0 });
                if round(ui, 30.0, if v > 0.0 { "Sound off" } else { "Sound on" }, |p, c, col| {
                    p.add(Shape::convex_polygon(vec![c + vec2(-7.0, -2.5), c + vec2(-4.0, -2.5), c + vec2(0.0, -6.0), c + vec2(0.0, 6.0), c + vec2(-4.0, 2.5), c + vec2(-7.0, 2.5)], col, Stroke::NONE));
                    let s = Stroke::new(1.6, col);
                    if v > 0.0 { for r in [4.0f32, 7.5] { p.add(Shape::line((-3..=3).map(|i| c + vec2(0.5, 0.0) + Vec2::angled(i as f32 * 0.27) * r).collect(), s)); } } else { p.line_segment([c + vec2(3.0, -3.0), c + vec2(8.0, 3.0)], s); p.line_segment([c + vec2(8.0, -3.0), c + vec2(3.0, 3.0)], s); }
                }) {
                    self.gal.quiet = v > 0.0;
                    // Sound on, but the volume stood at nothing: then it gets one.
                    if v <= 0.0 && was <= 0.0 { self.set.volume = 50.0; keep = true }
                    louder = true;
                    v = if self.gal.quiet { 0.0 } else { self.set.volume / 100.0 };
                }
                if let Some((k, end)) = bar(ui, 90.0, v, "Volume") {
                    self.gal.quiet = false;
                    self.set.volume = (k * 100.0).round();
                    (louder, keep) = (true, end);
                }
                go = steps(ui, here, shown.len());
            });
            if flip { pl.play(!s.playing) }
            if louder { if let Some(p) = self.gal.open.as_ref().and_then(|o| o.player.as_ref()) { p.volume(self.loud()) } }
            if keep { self.save_set() }
            if s.playing { ctx.request_repaint_after(std::time::Duration::from_millis(200)) }
        } else {
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| go = steps(ui, here, shown.len()));
            if x.what == What::Shot { for (k, d) in [(Key::ArrowLeft, -1), (Key::ArrowRight, 1)] { if pressed(k) { go = d } } }
        }
        if pressed(Key::Escape) { if self.gal.from.is_some() { self.want_back = true; ctx.request_repaint() } else { self.gal.open = None } return }
        if let Some(n) = here.filter(|_| go != 0).and_then(|h| shown.get(h.checked_add_signed(go as isize)?)) { self.show_capture(&all[n.0]) }
    }
}

/// Newer and older: -1, 1, or 0 for neither.
fn steps(ui: &mut Ui, here: Option<usize>, n: usize) -> i32 {
    let mut go = 0;
    let Some(h) = here else { return 0 };
    let back = ui.layout().main_dir() == Direction::RightToLeft;
    for d in if back { [1, -1] } else { [-1, 1] } {
        let on = if d < 0 { h > 0 } else { h + 1 < n };
        ui.add_enabled_ui(on, |ui| if round(ui, 36.0, if d < 0 { "Newer" } else { "Older" }, |p, c, col| {
            let x = d as f32;
            p.add(Shape::line(vec![c + vec2(-2.5 * x, -5.5), c + vec2(3.0 * x, 0.0), c + vec2(-2.5 * x, 5.5)], Stroke::new(2.0, if on { col } else { LINE })));
        }) { go = d });
    }
    go
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(folder: &str, stamp: &str, what: What) -> Item { Item { path: format!("C:\\c\\{folder}\\{stamp}.x").into(), folder: folder.to_lowercase(), stamp: stamp.into(), what, bytes: 10, len: None } }
    /// Going from a game's page to one of its captures and back leaves the gallery as it was.
    #[test]
    fn a_games_page_borrows_the_gallery() {
        let mut g = Gallery { pick: Some("other game".into()), ..Default::default() };
        let one = || Some("a".to_string());
        g.came(one(), vec![]);
        assert!(g.items.is_none(), "nobody asked");
        g.asked = Some(one());
        g.came(None, vec![]);
        assert!(g.items.is_none(), "an old answer");
        g.came(one(), vec![item("A", "1", What::Shot)]);
        assert_eq!((g.scope.clone(), g.asked.clone()), (one(), None));
        let was = (g.pick.take(), g.only.take(), 40.0);
        g.from = Some(was);
        g.pick = one();
        g.open = Some(Open { item: item("A", "1", What::Shot), player: None, pic: None, gone: false, drag: None });
        assert_eq!(g.close(), Err(40.0));
        g.rest(9);
        assert_eq!((g.pick.as_deref(), g.from.is_some(), g.items.is_some()), (Some("other game"), false, true));
        assert_eq!(g.close(), Ok(false));
        g.leave();
        assert_eq!((g.pick.as_deref(), g.items.is_some()), (Some("other game"), false));
    }
    #[test]
    fn kinds_of_files() {
        let d = ["2027-01-01 21-05-17.mp4".to_string()].into();
        let k = |f| kind(f, &d).map(|x| (x.0, x.1));
        let s = |t: &str, w| Some((t.to_string(), w));
        assert_eq!(k("2027-01-01 21-05-17.png"), s("2027-01-01 21-05-17", What::Shot));
        assert_eq!(k("2027-01-01 21-05-17.mp4"), s("2027-01-01 21-05-17", What::Clip), "the diary knows it");
        assert_eq!(k("2027-01-01 21-05-18.mp4"), s("2027-01-01 21-05-18", What::Rec));
        assert_eq!(k("2027-01-01 21-05-18 (2) clip.mp4"), s("2027-01-01 21-05-18 (2)", What::Clip));
        assert_eq!(k("2027-01-01 21-05-18 recording.MP4"), s("2027-01-01 21-05-18", What::Rec));
        for f in ["holiday.mp4", "2027-01-01.png", "2027-01-01 21-05-17.txt", "2027-01-01 21-05-1é.png", "2027-01-01 21-05-17"] { assert_eq!(k(f), None, "{f}") }
        assert_eq!(day("2027-01-01 21-05-18 (2)"), "1 Jan 2027, 21:05");
    }
    #[test]
    fn hidden_games_keep_their_name_to_themselves() {
        let g = |id, name: &str, hidden| Game { id, name: name.into(), hidden, installed: true, ..Default::default() };
        let games = [g(1, "Open: Game", false), g(2, "Secret", true), g(3, "Moved", false), g(4, "Moved", true)];
        let v = [item("Open_ Game", "3", What::Shot), item("Secret", "2", What::Rec), item("Other", "1", What::Clip), item("Gone", "0", What::Shot), item("Moved", "0", What::Shot)];
        let a = groups(&v, &games, true);
        assert_eq!(a.iter().map(|g| (g.name.as_str(), g.game, g.items.len())).collect::<Vec<_>>(), [("Open: Game", Some(1), 1), ("Hidden games", None, 3), ("Gone", None, 1)]);
        let b = groups(&v, &games, false);
        assert_eq!(b.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Open: Game", "Gone"], "left out when Settings says so");
        assert!(!format!("{:?}", a).contains("Secret") && !format!("{a:?}").contains("Moved"));
    }
    #[test]
    fn finds_captures_and_nothing_else() {
        let r = std::env::temp_dir().join(format!("gh-gal-{}", std::process::id()));
        for f in ["A/2027-01-01 10-00-00.png", "A/2027-01-02 10-00-00 clip.mp4", "A/notes.txt", "B/2027-01-01 12-00-00 recording.mp4", "B/deep/2027-01-01 12-00-00.png", "2027-01-01 12-00-00.png"] {
            std::fs::create_dir_all(r.join(f).parent().unwrap()).unwrap();
            std::fs::write(r.join(f), b"12345").unwrap();
        }
        assert_eq!(list(&r, Some("b")).iter().map(|x| x.what).collect::<Vec<_>>(), [What::Rec]);
        let v = list(&r, None);
        assert_eq!(v.iter().map(|x| (x.folder.as_str(), x.what, x.bytes, x.len)).collect::<Vec<_>>(), [("a", What::Clip, 5, None), ("b", What::Rec, 5, None), ("a", What::Shot, 5, None)]);
        assert!(list(&r.join("nowhere"), None).is_empty());
        std::fs::remove_dir_all(&r).unwrap();
    }
}
