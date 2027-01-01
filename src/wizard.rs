//! The uninstall steps. Nothing starts ticked, and nothing goes without the red button.
use crate::config::{Settings, app_dir, data_dir};
use crate::db::{Db, Game};
use crate::fx;
use crate::motion;
use crate::picks::{self, Face, Glyph, Group, Kid, Picks};
use crate::saves::{Grade, Hit};
use crate::ui::*;
use crate::uninstall::{self, Ctx, Item, Outcome, Target};
use crate::util::*;
use eframe::egui::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub enum WizEv {
    Saves(Vec<Hit>),
    Ready(Arc<Ctx>, Vec<String>),
    Backup(Result<String, String>),
    Items(Vec<Item>),
    Kids(String, Vec<Kid>),
    Removed(Result<Vec<(Target, Outcome)>, String>),
}

#[derive(PartialEq, Clone, Copy)]
enum Step {
    Options,
    Saves,
    Own,
    Registry,
    Files,
    Done,
}
#[derive(PartialEq, Clone, Copy)]
enum Choice {
    None,
    BackupDelete,
    Delete,
    Keep,
}

pub struct Wizard {
    pub game: Game,
    /// True while things are being deleted: the window must stay.
    pub removing: bool,
    /// When its saves were last backed up.
    pub last_backup: Option<String>,
    step: Step,
    ctx: Option<Arc<Ctx>>,
    twins: Vec<String>,
    saves: Option<Vec<(bool, Hit)>>,
    choice: Choice,
    backup: Option<Result<String, String>>,
    waiting: bool,
    items: Option<Vec<Item>>,
    faces: Vec<Face>,
    picks: Picks,
    /// What the red button is about to delete, with sizes.
    plan: Vec<(Target, u64)>,
    done: Vec<Row>,
    /// Setups that were found and left alone.
    kept: Vec<(String, String, u64)>,
    reg_file: Option<PathBuf>,
    /// Test hook: show the summary as if everything had been deleted.
    demo: bool,
    confirm: bool,
    own_ran: bool,
    error: String,
    log: Vec<String>,
    gone: usize,
    failed: usize,
    freed: u64,
    log_file: Option<PathBuf>,
}

/// One line of the summary.
struct Row {
    face: Face,
    bytes: u64,
    /// Single files and folders, when only part of it was deleted.
    part: Option<usize>,
    err: Option<String>,
    reg: bool,
}

fn describe(t: &Target) -> String {
    t.parts().join("\\")
}

/// Runs on a background thread. A failed registry backup stops everything before the first deletion.
pub fn remove_items(c: &Ctx, items: &[Target], reg_file: Option<PathBuf>, recycle: bool) -> Result<Vec<(Target, Outcome)>, String> {
    let r = uninstall::running_in(&c.game.install_dir);
    if !r.is_empty() {
        return Err(format!("{} is still running ({}). Close it first; nothing was deleted.", c.game.name, r.join(", ")));
    }
    if let Some(f) = reg_file {
        uninstall::export_reg(items, &f).map_err(|e| format!("The registry backup failed, so nothing was deleted. {e}"))?;
    }
    let mut out: Vec<(Target, Outcome)> = items.iter().map(|t| {
        let o = match c.allowed(t) {
            Ok(_) => uninstall::remove(t, recycle),
            Err(e) => Outcome::Failed(format!("Left alone: {e}.")),
        };
        (t.clone(), o)
    }).collect();
    let admin: Vec<Target> = out.iter().filter(|x| x.1 == Outcome::NeedsAdmin).map(|x| x.0.clone()).collect();
    if !admin.is_empty() {
        let r = uninstall::remove_as_admin(&admin, recycle);
        diary(&format!("admin prompt for {} item(s): {}", admin.len(), match &r { Ok(_) => "accepted".into(), Err(e) => e.clone() }));
        for (i, x) in out.iter_mut().filter(|x| x.1 == Outcome::NeedsAdmin).enumerate() {
            x.1 = match &r {
                Ok(v) => match v.get(i) { Some(Outcome::Done) => Outcome::Done, Some(Outcome::Failed(e)) => Outcome::Failed(e.clone()), _ => Outcome::Failed("Windows refused, even for an administrator.".into()) },
                Err(e) => Outcome::Failed(e.clone()),
            };
        }
    }
    Ok(out)
}

pub fn paint_glyph(p: &Painter, c: Pos2, g: Glyph, col: Color32) {
    let s = Stroke::new(1.7, col);
    let v = |x: f32, y: f32| c + vec2(x, y);
    match g {
        Glyph::Pad => {
            p.rect_stroke(Rect::from_center_size(c, vec2(19.0, 12.0)), 5.5, s, StrokeKind::Middle);
            p.line_segment([v(-7.0, 0.0), v(-2.0, 0.0)], s);
            p.line_segment([v(-4.5, -2.5), v(-4.5, 2.5)], s);
            p.circle_filled(v(3.2, 1.5), 1.3, col);
            p.circle_filled(v(6.0, -1.3), 1.3, col);
        }
        Glyph::Bin => {
            p.line_segment([v(-7.5, -5.0), v(7.5, -5.0)], s);
            p.line_segment([v(-2.5, -8.0), v(2.5, -8.0)], s);
            p.add(Shape::line(vec![v(-5.5, -5.0), v(-4.5, 8.0), v(4.5, 8.0), v(5.5, -5.0)], s));
            for x in [-1.8, 1.8] { p.line_segment([v(x, -1.5), v(x, 4.5)], Stroke::new(1.3, col)); }
        }
        Glyph::Disk => {
            p.rect_stroke(Rect::from_center_size(c, vec2(15.0, 15.0)), 2.5, s, StrokeKind::Middle);
            p.rect_filled(Rect::from_center_size(v(0.0, -4.5), vec2(7.0, 4.0)), 0.5, col);
            p.rect_stroke(Rect::from_center_size(v(0.0, 4.0), vec2(8.0, 6.0)), 1.0, Stroke::new(1.2, col), StrokeKind::Middle);
        }
        Glyph::Folder => {
            p.add(Shape::closed_line(vec![v(-8.0, 6.5), v(-8.0, -6.5), v(-2.5, -6.5), v(-0.5, -4.0), v(8.0, -4.0), v(8.0, 6.5)], s));
        }
        Glyph::File => {
            p.add(Shape::closed_line(vec![v(-5.5, 7.5), v(-5.5, -7.5), v(1.5, -7.5), v(5.5, -3.5), v(5.5, 7.5)], s));
            for y in [0.5, 3.8] { p.line_segment([v(-2.5, y), v(2.5, y)], Stroke::new(1.2, col)); }
        }
        Glyph::Link => {
            p.line_segment([v(-6.0, 6.0), v(6.0, -6.0)], s);
            p.line_segment([v(-0.5, -6.0), v(6.0, -6.0)], s);
            p.line_segment([v(6.0, 0.5), v(6.0, -6.0)], s);
        }
        Glyph::Box => {
            p.rect_stroke(Rect::from_center_size(v(0.0, 2.5), vec2(14.0, 11.0)), 1.5, s, StrokeKind::Middle);
            p.rect_filled(Rect::from_center_size(v(0.0, -5.5), vec2(17.0, 4.5)), 1.5, col);
            p.line_segment([v(-2.5, 1.0), v(2.5, 1.0)], s);
        }
        Glyph::Gear => for (y, x) in [(-5.0, 3.0), (0.5, -3.5), (6.0, 2.0)] {
            p.line_segment([v(-8.0, y), v(8.0, y)], s);
            p.circle_filled(v(x, y), 2.8, col);
        },
        Glyph::Windows => for (x, y) in [(-4.2, -4.2), (4.2, -4.2), (-4.2, 4.2), (4.2, 4.2)] {
            p.rect_filled(Rect::from_center_size(v(x, y), vec2(7.0, 7.0)), 0.5, col);
        },
        Glyph::Clock => {
            p.circle_stroke(c, 8.0, s);
            p.line_segment([c, v(0.0, -5.0)], s);
            p.line_segment([c, v(3.5, 1.5)], s);
        }
        Glyph::Warn => {
            p.add(Shape::closed_line(vec![v(0.0, -8.0), v(8.5, 7.0), v(-8.5, 7.0)], s));
            p.line_segment([v(0.0, -3.0), v(0.0, 2.0)], s);
            p.circle_filled(v(0.0, 4.6), 1.1, col);
        }
        Glyph::Check => {
            p.line_segment([v(-6.0, 0.5), v(-2.0, 5.0)], Stroke::new(2.6, col));
            p.line_segment([v(-2.0, 5.0), v(6.5, -5.0)], Stroke::new(2.6, col));
        }
    }
}
/// The picture in its softly lit square.
fn badge(ui: &mut Ui, g: Glyph, col: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
    ui.painter().rect_filled(r, 9.0, col.gamma_multiply(0.16));
    paint_glyph(ui.painter(), r.center(), g, col);
}
#[derive(Clone, Copy)]
enum Mark {
    /// One of several; that many of its three bars are lit.
    Meter(usize),
    /// On or off by itself.
    Switch,
}
/// Big coloured choices side by side. Returns the one that was clicked.
fn tiles(ui: &mut Ui, v: &[(Glyph, Color32, &str, &str)], state: impl Fn(usize) -> (bool, Mark)) -> Option<usize> {
    const GAP: f32 = 12.0;
    let w = ((ui.available_width() - GAP * (v.len() as f32 - 1.0)) / v.len() as f32).floor();
    let lines: Vec<_> = v.iter().map(|x| ui.painter().layout(x.3.into(), FontId::proportional(13.0), DIM, w - 36.0)).collect();
    let h = 84.0 + lines.iter().map(|g| g.size().y).fold(0.0, f32::max);
    let mut hit = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for (i, ((g, col, name, _), line)) in v.iter().zip(lines).enumerate() {
            let (on, mark) = state(i);
            let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
            resp.widget_info(|| WidgetInfo::selected(if matches!(mark, Mark::Switch) { Role::CheckBox } else { Role::RadioButton }, true, on, *name));
            let a = ui.ctx().animate_bool(resp.id.with("on"), on);
            let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
            // A switch that is off keeps its colour: that is the state worth seeing.
            let lit = if matches!(mark, Mark::Switch) { 1.0 } else { a };
            let tone = DIM.lerp_to_gamma(*col, lit.max(0.6 * hot));
            ui.painter().rect_filled(r, 14.0, BG.lerp_to_gamma(CARD, 0.35 + 0.35 * a + 0.2 * hot));
            let p = ui.painter().with_clip_rect(r.shrink(1.0).intersect(ui.clip_rect()));
            glow(&p, r.left_top() + vec2(74.0, 52.0), 84.0, col.gamma_multiply(0.08 + 0.2 * lit + 0.08 * hot));
            p.rect_filled(Rect::from_min_size(r.left_top() + vec2(18.0, 0.0), vec2(44.0, 3.0)), 1.5, tone.gamma_multiply(0.3 + 0.7 * lit));
            p.rect_filled(Rect::from_center_size(r.left_top() + vec2(35.0, 36.0), Vec2::splat(34.0)), 9.0, tone.gamma_multiply(0.18));
            paint_glyph(&p, r.left_top() + vec2(35.0, 36.0), *g, tone);
            p.text(r.left_top() + vec2(62.0, 36.0), Align2::LEFT_CENTER, *name, FontId::new(17.0, FontFamily::Name("head".into())), TEXT);
            p.galley(r.left_top() + vec2(18.0, 66.0), line, DIM);
            match mark {
                Mark::Meter(n) => for k in 0..3 {
                    let b = pos2(r.right() - 38.0 + 8.0 * k as f32, r.top() + 44.0);
                    p.rect_filled(Rect::from_min_max(b - vec2(0.0, 7.0 + 5.0 * k as f32), b + vec2(5.0, 0.0)), 1.5, if k < n { tone } else { LINE });
                },
                Mark::Switch => {
                    let q = Rect::from_center_size(pos2(r.right() - 38.0, r.top() + 36.0), vec2(40.0, 22.0));
                    p.rect(q, 11.0, LINE.lerp_to_gamma(*col, a), Stroke::new(1.2, tone), StrokeKind::Inside);
                    motion::knob(ui.ctx(), &p, resp.id, q, on, 7.0, TEXT);
                }
            }
            ui.painter().rect_stroke(r, 14.0, Stroke::new(1.0 + 0.8 * a, LINE.lerp_to_gamma(*col, a.max(0.6 * hot))), StrokeKind::Inside);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { hit = Some(i) }
        }
    });
    hit
}
/// A small arrow that points down when open.
fn arrow(ui: &mut Ui, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, "Show what is inside"));
    let c = r.center();
    let t = ui.ctx().animate_bool(resp.id, on);
    let a = Vec2::angled(t * std::f32::consts::FRAC_PI_2);
    let q = |x: f32, y: f32| c + vec2(x * a.x - y * a.y, x * a.y + y * a.x);
    if resp.hovered() { ui.painter().rect_filled(r, 6.0, HOVER); }
    ui.painter().add(Shape::line(vec![q(-2.5, -5.0), q(3.0, 0.0), q(-2.5, 5.0)], Stroke::new(2.0, if resp.hovered() { TEXT } else { DIM })));
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
fn tri(ui: &mut Ui, on: bool, mixed: bool) -> bool {
    let mut v = on;
    motion::tick(ui, &mut v, mixed).clicked()
}
fn look(g: Group) -> (&'static str, Color32) {
    match g {
        Group::Game => ("The game", WARM),
        Group::Saves => ("Save files", fx::PINK),
        Group::Folders => ("Leftover folders", ACCENT),
        Group::Extras => ("Shortcuts and caches", fx::VIOLET),
        Group::Own => ("Saved by the game", WARM),
        Group::Windows => ("Remembered by Windows", ACCENT),
        Group::Check => ("Check these first", WARN),
        Group::Setup => ("Game setup", BAD),
    }
}
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A folder's contents, each with its own tick. Opens level by level.
#[allow(clippy::too_many_arguments)]
fn inside(ui: &mut Ui, picks: &mut Picks, at: &str, root: &str, whole: bool, depth: usize, col: Color32, want: &mut Vec<PathBuf>) {
    let Some(Some(v)) = picks.kids.get(at) else { ui.horizontal(|ui| { ui.add_space(30.0 * depth as f32); motion::orb(ui, motion::Orb::Look); }); return };
    let v = v.clone();
    const MOST: usize = 400;
    for k in v.iter().take(MOST) {
        let key = np(&k.path);
        let (on, mixed) = (picks.on(&key, root, whole), picks.mixed(&key));
        let open = picks.open.contains(&key);
        ui.horizontal(|ui| {
            ui.add_space(30.0 * depth as f32);
            if k.dir { if arrow(ui, open) { toggle(picks, &k.path, &key, want) } } else { ui.add_space(30.0) }
            if tri(ui, on, mixed) { picks.set_path(&key, root, whole, mixed || !on) }
            let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
            paint_glyph(ui.painter(), r.center(), if k.dir { Glyph::Folder } else { Glyph::File }, if on || mixed { col } else { DIM });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(dim(fmt_bytes(k.bytes)));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(RichText::new(&k.name).color(if on || mixed { TEXT } else { DIM })).truncate()));
            });
        });
        if k.dir && open { inside(ui, picks, &key, root, whole, depth + 1, col, want) }
    }
    if v.is_empty() { ui.horizontal(|ui| { ui.add_space(30.0 * depth as f32 + 30.0); ui.label(dim("Empty")); }); }
    if v.len() > MOST { ui.horizontal(|ui| { ui.add_space(30.0 * depth as f32 + 30.0); ui.label(dim(format!("and {} more, ticked together with their folder", v.len() - MOST))); }); }
}
fn toggle(picks: &mut Picks, p: &Path, key: &str, want: &mut Vec<PathBuf>) {
    if !picks.open.remove(key) {
        picks.open.insert(key.into());
        if !picks.kids.contains_key(key) {
            picks.kids.insert(key.into(), None);
            want.push(p.to_path_buf());
        }
    }
}

impl Wizard {
    pub fn new(game: Game, _: &Settings) -> Wizard {
        Wizard {
            game, removing: false, last_backup: None, step: Step::Options, ctx: None, twins: vec![], saves: None, choice: Choice::None, backup: None, waiting: false,
            items: None, faces: vec![], picks: Picks::default(), plan: vec![], done: vec![], kept: vec![], reg_file: None, demo: false, confirm: false, own_ran: false, error: String::new(), log: vec![], gone: 0, failed: 0, freed: 0, log_file: None,
        }
    }

    /// Test hook: jump to a step to look at it. Only searches.
    pub fn preview(&mut self, step: &str, bg: &Bg, set: &Settings, all: &[Game]) {
        let c = Ctx::new(&self.game, all, 2, set.game_dirs.iter().chain(&set.setup_dirs).cloned().chain([set.backup_dir.clone()]).collect(), set.setup_dirs.clone());
        self.twins = c.twins().iter().map(|g| g.install_dir.clone()).collect();
        self.ctx = Some(Arc::new(c));
        self.saves = Some(crate::saves::find(&self.game).into_iter().map(|h| (h.grade > Grade::SettingsOnly, h)).collect());
        self.choice = Choice::BackupDelete;
        match step {
            "options" => self.step = Step::Options,
            "saves" => self.step = Step::Saves,
            "reg" => self.scan(bg, Step::Registry),
            "done" | "open" => { self.demo = true; self.scan(bg, Step::Files) }
            _ => self.scan(bg, Step::Files),
        }
    }

    pub fn event(&mut self, e: WizEv, db: &Db) {
        let had = self.log.len();
        self.take(e, db);
        for l in &self.log[had..] { diary(&format!("uninstall {}: {l}", self.game.name)); }
    }
    fn take(&mut self, e: WizEv, db: &Db) {
        match &e {
            WizEv::Saves(h) => diary(&format!("uninstall {}: {} possible save place(s) found", self.game.name, h.len())),
            WizEv::Backup(Err(x)) => diary(&format!("PROBLEM: save backup of {}: {x}", self.game.name)),
            WizEv::Items(v) => diary(&format!("uninstall {}: {} item(s) listed", self.game.name, v.len())),
            _ => {}
        }
        match e {
            WizEv::Saves(h) => { self.saves = Some(h.into_iter().map(|h| (h.grade > Grade::SettingsOnly, h)).collect()); }
            WizEv::Ready(c, t) => { self.ctx = Some(c); self.twins = t; self.waiting = false; }
            WizEv::Backup(r) => {
                self.waiting = false;
                if let Ok(t) = &r {
                    self.log.push(format!("Saves: {t}"));
                    self.step = Step::Own;
                }
                self.backup = Some(r);
            }
            WizEv::Items(v) => {
                self.waiting = false;
                self.fill(v);
                if self.demo && self.step == Step::Files && std::env::var("GAMEHUB_STEP").is_ok_and(|x| x == "open") {
                    let t = self.items.as_ref().and_then(|v| v.first()).map(|i| i.target.clone());
                    if let Some(Target::Path(p)) = t {
                        let (k, v) = (np(Path::new(&p)), picks::kids(Path::new(&p)));
                        self.picks.sel.fill(true);
                        if let Some(x) = v.last() { self.picks.set_path(&np(&x.path), &k, true, false) }
                        self.picks.kids.insert(k.clone(), Some(v));
                        self.picks.open.insert(k);
                    }
                } else if self.demo {
                    let items = self.items.take().unwrap_or_default();
                    for (i, f) in items.iter().zip(self.faces.clone()) {
                        if f.group == Group::Setup { self.kept.push((f.title, f.address, i.bytes)); continue }
                        self.freed += i.bytes;
                        self.gone += 1;
                        self.done.push(Row { face: f, bytes: i.bytes, part: None, err: None, reg: false });
                    }
                    self.step = Step::Done;
                }
            }
            WizEv::Kids(p, v) => { self.picks.kids.insert(p, Some(v)); }
            WizEv::Removed(r) => {
                self.waiting = false;
                self.removing = false;
                match r {
                    Err(e) => { self.log.push(e.clone()); self.error = e; }
                    Ok(v) => {
                        let sizes = std::mem::take(&mut self.plan);
                        let faces = std::mem::take(&mut self.faces);
                        let mut left = vec![];
                        for (mut i, face) in self.items.take().unwrap_or_default().into_iter().zip(faces) {
                            let inside = |t: &Target| *t == i.target || matches!((t, &i.target), (Target::Path(a), Target::Path(b)) if is_inside(&norm_path(a), &norm_path(b)));
                            let (mut n, mut b, mut err, mut whole) = (0, 0, None, false);
                            for (t, o) in v.iter().filter(|x| inside(&x.0)) {
                                match o {
                                    Outcome::Done => {
                                        n += 1;
                                        b += sizes.iter().find(|x| x.0 == *t).map_or(0, |x| x.1);
                                        whole |= *t == i.target;
                                        self.log.push(format!("Removed: {}", describe(t)));
                                    }
                                    Outcome::Failed(e) => {
                                        self.failed += 1;
                                        self.log.push(format!("NOT removed: {}: {e}", describe(t)));
                                        self.error = format!("{}: {e}", face.title);
                                        err = Some(e.clone());
                                    }
                                    _ => {}
                                }
                            }
                            self.gone += n;
                            self.freed += b;
                            let reg = !matches!(i.target, Target::Path(_));
                            if n > 0 { self.done.push(Row { face: face.clone(), bytes: b, part: (!whole).then_some(n), err: None, reg }) }
                            if err.is_some() { self.done.push(Row { face: face.clone(), bytes: 0, part: None, err, reg }) }
                            if !whole {
                                i.bytes = i.bytes.saturating_sub(b);
                                left.push(i);
                            }
                        }
                        self.fill(left);
                        if !Path::new(&self.game.install_dir).exists() {
                            // Its history stays on the dashboard.
                            let _ = db.set_installed(self.game.id, false);
                        }
                    }
                }
            }
        }
    }

    fn fill(&mut self, v: Vec<Item>) {
        self.picks = Picks::new(v.len());
        let mut v: Vec<(Face, Item)> = v.into_iter().map(|i| (picks::face(&i, &self.game.name), i)).collect();
        v.sort_by_key(|x| x.0.group);
        let (f, i) = v.into_iter().unzip();
        self.faces = f;
        self.items = Some(i);
    }

    /// One step back. False when there is nothing before this step, so the page itself closes.
    pub fn back(&mut self, bg: &Bg) -> bool {
        if self.confirm { self.confirm = false; return true }
        if self.removing || self.waiting { return true }
        self.error.clear();
        match self.step {
            Step::Options if self.gone > 0 => self.finish(),
            Step::Options | Step::Done => return false,
            Step::Saves => self.step = Step::Options,
            Step::Own => self.step = Step::Saves,
            Step::Registry => self.step = Step::Own,
            Step::Files => self.scan(bg, Step::Registry),
        }
        true
    }

    pub fn find_saves(&mut self, bg: &Bg) {
        self.saves = None;
        let g = self.game.clone();
        bg.run(move || Ev::Wiz(WizEv::Saves(crate::saves::find(&g))));
    }

    fn real(&self) -> Vec<Hit> {
        self.saves.iter().flatten().filter(|x| x.0).map(|x| x.1.clone()).collect()
    }
    /// Save places the scan needs to know about, including any the user left unticked.
    fn save_paths(&self) -> Vec<PathBuf> {
        let del = matches!(self.choice, Choice::BackupDelete | Choice::Delete);
        self.saves.iter().flatten().filter(|x| if del { x.0 } else { x.0 || x.1.grade > Grade::SettingsOnly }).flat_map(|x| x.1.paths.clone()).collect()
    }
    fn saves_inside(&self) -> bool {
        let d = norm_path(&self.game.install_dir);
        self.saves.iter().flatten().filter(|x| x.1.grade > Grade::SettingsOnly).any(|x| x.1.paths.iter().any(|p| is_inside(&np(p), &d)))
    }

    fn scan(&mut self, bg: &Bg, step: Step) {
        let Some(c) = self.ctx.clone() else { return };
        self.step = step;
        self.items = None;
        self.waiting = true;
        self.error.clear();
        let (p, del) = (self.save_paths(), matches!(self.choice, Choice::BackupDelete | Choice::Delete));
        // Saves the user saw but left unticked: whatever holds them gets a warning mark.
        let left: Vec<String> = self.saves.iter().flatten().filter(|x| del && !x.0 && x.1.grade > Grade::SettingsOnly).flat_map(|x| x.1.paths.iter().map(|p| np(p))).collect();
        bg.run(move || {
            let mut v = if step == Step::Registry { uninstall::scan_registry(&c) } else { uninstall::scan_files(&c, &p, del) };
            for i in &mut v {
                if let Target::Path(t) = &i.target {
                    if left.iter().any(|s| is_inside(s, &norm_path(t))) {
                        i.sure = false;
                        i.why.push_str(", also holds saves you didn't tick");
                    }
                }
            }
            Ev::Wiz(WizEv::Items(v))
        });
    }

    /// Returns false when the user is finished or cancels.
    pub fn show(&mut self, ui: &mut Ui, bg: &Bg, set: &mut Settings, all: &[Game]) -> bool {
        let mut stay = true;
        ui.horizontal(|ui| {
            // From the summary there is no way back, only on to the library.
            if back_button(ui, !self.removing && !self.waiting) && !self.back(bg) { stay = false }
            ui.label(bold(format!("Uninstall {}", self.game.name), 24.0));
        });
        ui.horizontal(|ui| {
            for (i, (s, n)) in [(Step::Options, "Options"), (Step::Saves, "Saves"), (Step::Own, "Game's uninstaller"), (Step::Registry, "Registry"), (Step::Files, "Files"), (Step::Done, "Summary")].into_iter().enumerate() {
                if i > 0 { ui.label(dim("›")); }
                ui.label(if s == self.step { bold(n, 14.0).color(ACCENT.gamma_multiply(1.3)) } else { dim(n) });
            }
        });
        ui.separator();
        match self.step {
            Step::Options => self.options(ui, bg, set, all),
            Step::Saves => self.saves_step(ui, bg, set),
            Step::Own => self.own(ui, bg),
            Step::Registry | Step::Files => self.list(ui, bg, set),
            Step::Done => stay &= !self.summary(ui, set),
        }
        stay
    }

    fn finish(&mut self) {
        diary(&format!("uninstall {}: finished, {} removed, {} failed, Recycle Bin {}", self.game.name, self.gone, self.failed, if crate::config::Settings::load().to_recycle { "on" } else { "off" }));
        for (f, i) in self.faces.iter().zip(self.items.iter().flatten()) {
            if f.group == Group::Setup { self.kept.push((f.title.clone(), f.address.clone(), i.bytes)) }
        }
        self.items = None;
        self.step = Step::Done;
        let f = data_dir().join("logs").join(format!("{} {}.txt", stamp(), safe_name(&self.game.name)));
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        if std::fs::write(&f, self.log.join("\r\n")).is_ok() {
            self.log_file = Some(f);
        }
    }

    fn options(&mut self, ui: &mut Ui, bg: &Bg, set: &mut Settings, all: &[Game]) {
        let mut ch = false;
        ui.spacing_mut().item_spacing.y = 12.0;
        ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 60.0).show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            card(ui, |ui| {
                fx::heading(ui, fx::CYAN, "How hard to look for leftovers");
                let v = [
                    (Glyph::Check, fx::CYAN, "Quick", "The game, its own registry keys, and folders with exactly its name."),
                    (Glyph::Folder, ACCENT, "Normal", "Also looks one level deeper, inside studio folders."),
                    (Glyph::Windows, fx::VIOLET, "Deep", "Also similar names and Windows' own traces. Look-alikes are marked."),
                ];
                if let Some(i) = tiles(ui, &v, |i| (set.scan_level == i as u8, Mark::Meter(i + 1))) { set.scan_level = i as u8; ch = true }
            });
            card(ui, |ui| {
                fx::heading(ui, GOOD, "Safety net");
                let (bin, bin_col, bin_line) = if set.to_recycle { ("Recycle Bin", GOOD, "Files can be brought back until you empty the bin.") } else { ("Recycle Bin", BAD, "Off: files are gone for good, and the space is free at once.") };
                let v = [
                    (Glyph::Windows, if set.reg_backup { GOOD } else { WARN }, "Registry backup", if set.reg_backup { "Entries are saved first. Double-click the file to put them back." } else { "Off: deleted entries can't be put back." }),
                    (Glyph::Bin, bin_col, bin, bin_line),
                ];
                let on = [set.reg_backup, set.to_recycle];
                match tiles(ui, &v, |i| (on[i], Mark::Switch)) {
                    Some(0) => { set.reg_backup = !set.reg_backup; ch = true }
                    Some(_) => { set.to_recycle = !set.to_recycle; ch = true }
                    None => {}
                }
            });
            card(ui, |ui| {
                fx::heading(ui, WARM, "Game setup");
                ui.horizontal(|ui| {
                    badge(ui, Glyph::Box, WARM);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Choose…").clicked() { bg.pick(Pick::GameSetup(self.game.id), false) }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let d = Path::new(&self.game.setup_dir);
                            let (a, b) = if !self.game.setup_dir.is_empty() {
                                (d.file_name().map_or(self.game.setup_dir.clone(), |n| n.to_string_lossy().into_owned()), self.game.setup_dir.clone())
                            } else if set.setup_dirs.is_empty() { ("No setup folder set".into(), "Add one in Settings, or choose it here.".into()) }
                            else { ("Found by its name".into(), format!("In {}", set.setup_dirs.join(", "))) };
                            ui.add(Label::new(bold(a, 15.0)).truncate());
                            ui.add(Label::new(dim(b)).truncate());
                        });
                    });
                });
            });
        });
        if ch { let _ = set.save(); }
        if primary(ui, true, "Next: saves") {
            self.step = Step::Saves;
            self.waiting = true;
            self.find_saves(bg);
            let (g, all, s) = (self.game.clone(), all.to_vec(), set.clone());
            bg.run(move || {
                let guard = s.game_dirs.iter().chain(&s.setup_dirs).cloned().chain([s.backup_dir.clone(), app_dir().to_string_lossy().into_owned()]).collect();
                let c = Ctx::new(&g, &all, s.scan_level, guard, s.setup_dirs.clone());
                let t = c.twins().iter().map(|g| g.install_dir.clone()).collect();
                Ev::Wiz(WizEv::Ready(Arc::new(c), t))
            });
        }
    }

    fn saves_step(&mut self, ui: &mut Ui, bg: &Bg, set: &Settings) {
        if self.saves.is_none() || self.ctx.is_none() {
            busy(ui, "Looking for save files…");
            return;
        }
        let found = self.saves.iter().flatten().any(|x| x.1.grade > Grade::SettingsOnly);
        ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 330.0).show(ui, |ui| {
            if !found {
                note(ui, WARN, "GameHub couldn't find save files for this game. If you care about them, check before you go on: they could be in an unusual folder, or inside the game's own folder.");
            } else {
                ui.label("Here are the save files. Do you care about them?");
            }
            ui.label(dim(match &self.last_backup { Some(t) => format!("Last backed up on {t}"), None => "Not backed up yet".into() }));
            for (t, h) in self.saves.iter_mut().flatten() { hit_row(ui, Some(t), h) }
            if ui.button("Choose the save folder myself…").clicked() { bg.pick(Pick::GameSaves(self.game.id), false) }
        });
        if !self.twins.is_empty() {
            note(ui, WARN, &format!("Another copy of this game is installed and uses the same saves and settings: {}", self.twins.join(", ")));
        }
        let any = self.saves.iter().flatten().any(|x| x.0);
        let inside = self.saves_inside();
        card(ui, |ui| {
            ui.add_enabled_ui(any && !self.waiting, |ui| {
                ui.radio_value(&mut self.choice, Choice::BackupDelete, "Back up the ticked items, then offer the originals for deletion");
                ui.radio_value(&mut self.choice, Choice::Delete, "Don't back up, just offer them for deletion");
            });
            ui.add_enabled_ui(!inside && !self.waiting, |ui| ui.radio_value(&mut self.choice, Choice::Keep, if found { "Keep them where they are" } else { "Go on without touching any saves" }));
            if inside {
                ui.label(dim("These saves are inside the game's folder and would go with it, so keeping them means backing them up."));
            }
            if set.backup_dir.is_empty() { ui.label(dim("No backup folder is set. Choose one in Settings to back up.")); }
            else { ui.label(dim(format!("Backups go to {}", set.backup_dir))); }
        });
        if let Some(Err(e)) = &self.backup { note(ui, BAD, &format!("The backup failed, so nothing was deleted. {e}")); }
        if self.waiting { busy(ui, "Copying and checking the saves…"); return; }
        let ok = match self.choice { Choice::None => false, Choice::BackupDelete => any && !set.backup_dir.is_empty(), Choice::Delete => any, Choice::Keep => !inside };
        if primary(ui, ok, if self.choice == Choice::BackupDelete { "Back up and continue" } else { "Next" }) {
            if self.choice == Choice::BackupDelete {
                self.waiting = true;
                let (g, h, r) = (self.game.clone(), self.real(), set.backup_dir.clone());
                bg.run(move || Ev::Wiz(WizEv::Backup(crate::saves::backup(&g, &h, &r).map(|b| format!("backed up {} files ({}) to {}", b.files, fmt_bytes(b.bytes), b.dir.display())))));
            } else {
                self.step = Step::Own;
            }
        }
    }

    fn own(&mut self, ui: &mut Ui, bg: &Bg) {
        if let Some(Ok(t)) = &self.backup { note(ui, GOOD, &format!("Saves {t}")); }
        let steam = self.game.source == "Steam" && !self.game.app_id.is_empty();
        let has = steam || !self.game.uninstall.is_empty();
        card(ui, |ui| {
            if has {
                ui.label(bold("Run the game's own uninstaller first", 17.0));
                ui.label(if steam { "Steam will ask you to confirm. Doing it there keeps Steam's library correct." } else { "It usually removes the most. Some also delete saves, so back those up first if you want them." });
                if ui.button(if steam { "Uninstall in Steam" } else { "Run its uninstaller" }).clicked() {
                    let r = if steam { shell_open(&format!("steam://uninstall/{}", self.game.app_id), "", "") } else {
                        let (a, b) = split_cmd(&self.game.uninstall);
                        shell_open(&a, &b, "")
                    };
                    match r {
                        Ok(_) => { self.own_ran = true; self.error.clear(); self.log.push("Started the game's own uninstaller.".into()) }
                        Err(e) => self.error = e,
                    }
                }
            } else {
                ui.label(bold("This game has no uninstaller of its own", 17.0));
                ui.label("GameHub removes its folder in the Files step instead.");
            }
        });
        if !self.error.is_empty() { note(ui, BAD, &self.error); }
        if self.own_ran { ui.label("Wait until it has finished, then continue."); }
        if primary(ui, true, if self.own_ran { "It has finished, look for leftovers" } else if has { "Skip, look for leftovers" } else { "Next: registry" }) {
            self.scan(bg, Step::Registry);
        }
    }

    fn list(&mut self, ui: &mut Ui, bg: &Bg, set: &Settings) {
        let reg = self.step == Step::Registry;
        if self.removing { busy(ui, "Deleting…"); return; }
        if self.waiting { busy(ui, if reg { "Looking through the registry…" } else { "Looking for files and measuring them…" }); return; }
        let Some(items) = &self.items else { return };
        let picks = &mut self.picks;
        if !self.error.is_empty() { note(ui, BAD, &self.error); }
        if !self.twins.is_empty() && !items.is_empty() { note(ui, WARN, "Another copy of this game is installed. What they share is under \"Check these first\"."); }
        // Some games keep settings or progress in the registry.
        let keys: Vec<String> = self.saves.iter().flatten().filter_map(|x| x.1.reg.as_ref().map(|r| r.to_lowercase())).collect();
        if reg && items.iter().any(|i| keys.iter().any(|k| is_inside(k, &describe(&i.target).to_lowercase()))) {
            note(ui, WARN, "This game keeps settings, and possibly progress, in the registry. Leave the backup option on if you may play it again.");
        }
        let faces = &self.faces;
        let mut want = vec![];
        ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 60.0).show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            if items.is_empty() {
                ui.add_space(50.0);
                ui.vertical_centered(|ui| {
                    badge(ui, Glyph::Check, GOOD);
                    ui.label(bold(if reg { "Nothing left in the registry" } else { "No files left" }, 18.0));
                });
                return;
            }
            // Everything except the setup: that one always needs a click of its own.
            let most: Vec<usize> = (0..items.len()).filter(|i| faces[*i].group != Group::Setup).collect();
            if most.len() > 1 {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    let all = most.iter().all(|i| picks.state(*i, &items[*i].target) == (true, false));
                    let some = most.iter().any(|i| picks.any(*i, &items[*i].target));
                    if tri(ui, all, some && !all) { most.iter().for_each(|i| picks.set_item(*i, &items[*i].target, !all)) }
                    ui.label(bold("Select everything", 15.0));
                    if most.len() < items.len() { ui.label(dim("except the setup")); }
                });
            }
            let mut groups: Vec<Group> = faces.iter().map(|f| f.group).collect();
            groups.dedup();
            for g in groups {
                let (name, col) = look(g);
                let v: Vec<usize> = (0..items.len()).filter(|i| faces[*i].group == g).collect();
                let setup = g == Group::Setup;
                Frame::new().fill(PANEL.gamma_multiply(0.86)).stroke(Stroke::new(1.0, LINE)).corner_radius(16.0).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 7.0;
                    ui.horizontal(|ui| {
                        if !setup {
                            let all = v.iter().all(|i| picks.state(*i, &items[*i].target) == (true, false));
                            let some = v.iter().any(|i| picks.any(*i, &items[*i].target));
                            if tri(ui, all, some && !all) { v.iter().for_each(|i| picks.set_item(*i, &items[*i].target, !all)) }
                        }
                        ui.label(bold(name, 17.0).color(if setup { TEXT } else { col }));
                        if setup { ui.label(dim("Without it you'd have to download the game again.")); }
                        else {
                            let n = v.iter().filter(|i| picks.any(**i, &items[**i].target)).count();
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(dim(format!("{n} of {}", v.len()))));
                        }
                    });
                    for i in v {
                        let (it, f) = (&items[i], &faces[i]);
                        let path = if let Target::Path(p) = &it.target { Some(PathBuf::from(p)) } else { None };
                        let key = path.as_ref().map(|p| np(p)).unwrap_or_else(|| f.address.to_lowercase());
                        let folder = path.as_ref().is_some_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !is_link(&m)));
                        let open = picks.open.contains(&key);
                        ui.horizontal(|ui| {
                            ui.set_min_height(38.0);
                            if arrow(ui, open) {
                                match &path {
                                    Some(p) if folder => toggle(picks, p, &key, &mut want),
                                    _ => if !picks.open.remove(&key) { picks.open.insert(key.clone()); }
                                }
                            }
                            let (on, mixed) = picks.state(i, &it.target);
                            if tri(ui, on && !mixed, mixed) { picks.set_item(i, &it.target, mixed || !on) }
                            badge(ui, f.glyph, col);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if path.is_some() {
                                    ui.label(bold(fmt_bytes(it.bytes), 14.5));
                                    if mixed { ui.label(RichText::new(format!("{} of", fmt_bytes(picks.bytes(i, it)))).color(col).size(13.0)); }
                                }
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.add(Label::new(bold(&f.title, 14.5)).truncate());
                                    if !f.sub.is_empty() { ui.add(Label::new(dim(&f.sub)).truncate()).on_hover_text(&f.address); }
                                });
                            });
                        });
                        if open {
                            if folder { let whole = picks.sel[i]; inside(ui, picks, &key, &key, whole, 1, col, &mut want) }
                            else { ui.horizontal_wrapped(|ui| { ui.add_space(30.0); ui.label(dim(&f.address)); }); }
                        }
                    }
                });
            }
        });
        for p in want {
            bg.run(move || Ev::Wiz(WizEv::Kids(np(&p), picks::kids(&p))));
        }
        let ticked: Vec<usize> = (0..items.len()).filter(|i| picks.any(*i, &items[*i].target)).collect();
        let n = ticked.len();
        let bytes: u64 = ticked.iter().map(|i| picks.bytes(*i, &items[*i])).sum();
        let odd = ticked.iter().filter(|i| faces[**i].group == Group::Check).count();
        let setups: Vec<(String, u64)> = ticked.iter().filter(|i| faces[**i].group == Group::Setup).map(|i| (faces[*i].title.clone(), picks.bytes(*i, &items[*i]))).collect();
        ui.horizontal(|ui| {
            let t = if bytes > 0 { format!("Delete {n} ticked ({})", fmt_bytes(bytes)) } else { format!("Delete {n} ticked") };
            if danger(ui, n > 0, &t) { self.confirm = true }
            if primary(ui, true, if reg { "Next: files" } else { "Finish" }) {
                if reg { self.scan(bg, Step::Files) } else { self.finish() }
                self.confirm = false;
            }
        });
        if !self.confirm { return }
        let (mut go, mut no) = (false, false);
        let m = Modal::new(Id::unique("confirm")).frame(popup()).show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            ui.label(bold(format!("Delete {}?", count(n, "item", "items")), 18.0));
            ui.label(if reg { if set.reg_backup { "A backup is saved first." } else { "The registry backup is off, so this can't be undone." } } else if set.to_recycle { "They go to the Recycle Bin. Items too big for it are left alone." } else { "They are deleted for good. This can't be undone." });
            for (t, b) in &setups { note(ui, BAD, &format!("This includes the game's setup: {t} ({}). You'd have to download it again.", fmt_bytes(*b))); }
            if odd > 0 { ui.label(RichText::new(format!("{odd} of them may belong to something else. Look at \"Check these first\" again.")).color(WARN)); }
            ui.horizontal(|ui| {
                go = danger(ui, true, if setups.is_empty() { "Delete" } else { "Delete, setup too" });
                no = ui.button("Cancel").clicked();
            });
        });
        if m.should_close() || no { self.confirm = false }
        if go {
            self.confirm = false;
            self.removing = true;
            self.error.clear();
            self.plan = self.items.iter().flatten().enumerate().flat_map(|(i, it)| self.picks.targets(i, it)).collect();
            let t: Vec<Target> = self.plan.iter().map(|x| x.0.clone()).collect();
            let f = (reg && set.reg_backup).then(|| data_dir().join("registry backups").join(format!("{} {}.reg", stamp(), safe_name(&self.game.name))));
            if let Some(f) = &f { self.log.push(format!("Registry backup: {}", f.display())); self.reg_file = Some(f.clone()); }
            let (c, r) = (self.ctx.clone().unwrap(), set.to_recycle);
            bg.run(move || Ev::Wiz(WizEv::Removed(remove_items(&c, &t, f, r))));
        }
    }

    /// Returns true when the user is done with it.
    fn summary(&mut self, ui: &mut Ui, set: &Settings) -> bool {
        let mut leave = false;
        let here = Path::new(&self.game.install_dir).exists() && !self.demo;
        ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 56.0).show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 108.0), Sense::hover());
            let col = if self.failed > 0 { WARN } else { GOOD };
            let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
            p.rect_filled(r, 18.0, PANEL);
            let c = pos2(r.left() + 66.0, r.center().y);
            glow(&p, c, 64.0, col.gamma_multiply(0.7));
            p.circle_filled(c, 28.0, BG);
            if self.failed > 0 {
                p.circle_stroke(c, 28.0, Stroke::new(2.0, col));
                paint_glyph(&p, c, Glyph::Warn, col);
            } else {
                motion::done(&p, c, 28.0, motion::opened(ui.ctx(), Id::unique("cleaned-up")), col);
            }
            p.rect_stroke(r, 18.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
            let head = if self.gone == 0 { "Nothing was deleted".to_string() } else if here { format!("{} is cleaned up", self.game.name) } else { format!("{} is gone", self.game.name) };
            p.text(pos2(r.left() + 118.0, r.top() + 27.0), Align2::LEFT_TOP, head, FontId::new(24.0, FontFamily::Name("head".into())), TEXT);
            let sub = if self.failed > 0 { format!("{} could not be deleted", count(self.failed, "item", "items")) } else if self.freed > 0 && set.to_recycle { "In the Recycle Bin. Empty it to free the space.".into() } else if self.freed > 0 && !here { "Deleted for good".into() } else if here && self.gone > 0 { "Its folder is still there".into() } else { String::new() };
            p.text(pos2(r.left() + 118.0, r.top() + 60.0), Align2::LEFT_TOP, sub, FontId::proportional(14.0), if self.failed > 0 { WARN } else { DIM });
            let regs = self.done.iter().filter(|d| d.reg && d.err.is_none()).count();
            ui.columns(3, |c| {
                fx::neon_tile(&mut c[0], fx::CYAN, &fmt_bytes(self.freed), "deleted");
                fx::neon_tile(&mut c[1], WARM, &(self.gone - regs.min(self.gone)).to_string(), "files and folders");
                fx::neon_tile(&mut c[2], fx::VIOLET, &regs.to_string(), "registry entries");
            });
            let line = |ui: &mut Ui, g: Glyph, col: Color32, title: &str, sub: &str, full: &str, right: &str, open: Option<&str>| {
                ui.horizontal(|ui| {
                    badge(ui, g, col);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(o) = open { if ui.button("Show").clicked() { let _ = shell_open(o, "", ""); } }
                        if !right.is_empty() { ui.label(bold(right, 14.5)); }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(Label::new(bold(title, 14.5)).truncate()).on_hover_text(full);
                            if !sub.is_empty() { ui.add(Label::new(dim(sub)).truncate()).on_hover_text(full); }
                        });
                    });
                });
            };
            if self.done.iter().any(|d| d.err.is_some()) {
                card(ui, |ui| {
                    ui.label(bold("Not deleted", 17.0).color(WARN));
                    for d in self.done.iter().filter(|d| d.err.is_some()) { line(ui, Glyph::Warn, WARN, &d.face.title, d.err.as_deref().unwrap_or(""), &d.face.address, "", None) }
                });
            }
            let saved = self.backup.as_ref().and_then(|b| b.as_ref().ok()).and_then(|t| t.split_once(" to "));
            let regf = self.reg_file.as_ref().filter(|f| f.is_file()).map(|f| f.to_string_lossy().into_owned());
            if saved.is_some() || regf.is_some() || !self.kept.is_empty() {
                card(ui, |ui| {
                    ui.label(bold("Kept for you", 17.0).color(GOOD));
                    if let Some((what, dir)) = saved { line(ui, Glyph::Disk, GOOD, "Save files", what, dir, "", Some(dir)) }
                    if let Some(f) = &regf { line(ui, Glyph::Gear, GOOD, "Registry backup", "Double-click it to put the entries back", f, "", Path::new(f).parent().and_then(|p| p.to_str())) }
                    for (t, p, b) in &self.kept { line(ui, Glyph::Box, GOOD, &format!("Setup: {t}"), "Still in your setups folder", p, &fmt_bytes(*b), Path::new(p).parent().and_then(|p| p.to_str())) }
                });
            }
            let mut gone: Vec<&Row> = self.done.iter().filter(|d| d.err.is_none()).collect();
            gone.sort_by_key(|d| (d.reg, d.face.group));
            if !gone.is_empty() {
                card(ui, |ui| {
                    ui.label(bold("Deleted", 17.0));
                    for d in gone {
                        let part = d.part.map(|n| format!("Only {}", count(n, "part of it", "parts of it")));
                        let col = if d.face.group == Group::Setup { WARM } else { look(d.face.group).1 };
                        line(ui, d.face.glyph, col, &d.face.title, part.as_deref().unwrap_or(&d.face.sub), &d.face.address, &if d.reg { String::new() } else { fmt_bytes(d.bytes) }, None);
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            leave = primary(ui, true, "Back to library");
            if let Some(f) = &self.log_file { if ui.button("Open the log").on_hover_text("Every full address").clicked() { let _ = shell_open(&f.to_string_lossy(), "", ""); } }
        });
        leave
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;
    /// Finding, backing up and the protection rules, on an invented game in an invented
    /// profile. Deletes nothing. Runs only when GAMEHUB_FAKE_HOME is set.
    #[test]
    fn invented_game_scan_and_backup() {
        let Ok(home) = std::env::var("GAMEHUB_FAKE_HOME") else { return };
        let k = known();
        assert!(k.local_low.starts_with(&home) && k.documents.starts_with(&home), "fake profile in use");
        let base = Path::new(&home).join(format!("work-{}", std::process::id()));
        let put = |p: PathBuf, s: &str| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, s).unwrap(); p };
        let dir = base.join("Games\\Fake Castle GH");
        put(dir.join("Fake Castle GH.exe"), "x");
        put(dir.join("UnityPlayer.dll"), "x");
        put(dir.join("Fake Castle GH_Data\\app.info"), "FakeStudioGH\nFake Castle GH");
        let other = put(base.join("Games\\Other Game\\other.exe"), "x");
        let low = k.local_low.join("FakeStudioGH");
        let save = put(low.join("Fake Castle GH\\Saves\\slot1.sav"), "progress");
        put(low.join("Fake Castle GH\\Player.log"), "log");
        put(low.join("Other Game\\slot1.sav"), "keep me");
        let setup = put(base.join("Setups\\Fake Castle GH\\setup.exe"), "x");
        put(base.join("Setups\\Unrelated\\setup.exe"), "x");
        let backups = base.join("Save Games");
        std::fs::create_dir_all(&backups).unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let g = Game { id: 1, key: norm_path(&s(&dir)), name: "Fake Castle GH".into(), source: "Folder".into(), install_dir: s(&dir), exe: s(&dir.join("Fake Castle GH.exe")), installed: true, ..Default::default() };
        let o = Game { id: 2, key: norm_path(&s(other.parent().unwrap())), name: "Other Game".into(), install_dir: s(other.parent().unwrap()), installed: true, ..Default::default() };
        let hits = crate::saves::find(&g);
        let real: Vec<Hit> = hits.iter().filter(|h| h.grade > Grade::SettingsOnly).cloned().collect();
        assert!(!real.is_empty(), "{hits:?}");
        for _ in 0..2 { crate::saves::backup(&g, &real, &s(&backups)).unwrap(); }
        assert_eq!(std::fs::read_dir(backups.join("Fake Castle GH")).unwrap().count(), 2, "each backup has its own dated folder");

        let c = Ctx::new(&g, &[g.clone(), o], 2, vec![s(&base.join("Games")), s(&base.join("Setups")), s(&backups)], vec![s(&base.join("Setups"))]);
        let paths: Vec<PathBuf> = real.iter().flat_map(|h| h.paths.clone()).collect();
        let keep: Vec<String> = uninstall::scan_files(&c, &paths, false).iter().map(|i| describe(&i.target)).collect();
        assert!(!keep.iter().any(|p| is_inside(&np(&save), &norm_path(p))), "keeping saves hides their folder: {keep:?}");
        let list: Vec<String> = uninstall::scan_files(&c, &paths, true).iter().map(|i| describe(&i.target)).collect();
        for want in [&dir, setup.parent().unwrap(), &low.join("Fake Castle GH")] { assert!(list.iter().any(|x| norm_path(x) == np(want)), "{} in {list:?}", want.display()) }
        assert!(!list.iter().any(|x| x.contains("Other Game") || x.contains("Unrelated") || x.contains("Save Games")), "{list:?}");
        assert!(save.exists() && dir.exists(), "looking deletes nothing");
        // Only asks the rules; nothing here can delete.
        for p in [s(&base.join("Games")), s(&backups), s(other.parent().unwrap()), s(&k.documents), "C:\\Windows".into()] {
            assert!(c.allowed(&Target::Path(p.clone())).is_err(), "{p}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The whole uninstall on an invented game in an invented user profile.
    /// Runs only when GAMEHUB_FAKE_HOME is set, so it can never see a real profile.
    #[test]
    fn invented_game_end_to_end() {
        let Ok(home) = std::env::var("GAMEHUB_FAKE_HOME") else { return };
        let k = known();
        assert!(k.local_low.starts_with(&home) && k.documents.starts_with(&home), "fake profile in use");
        let base = Path::new(&home).join("work");
        let put = |p: PathBuf, s: &str| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, s).unwrap(); p };
        let dir = base.join("Games\\Fake Castle GH");
        put(dir.join("Fake Castle GH.exe"), "x");
        put(dir.join("UnityPlayer.dll"), "x");
        put(dir.join("Fake Castle GH_Data\\app.info"), "FakeStudioGH\nFake Castle GH");
        let other = put(base.join("Games\\Other Game\\other.exe"), "x");
        let low = k.local_low.join("FakeStudioGH");
        let save = put(low.join("Fake Castle GH\\Saves\\slot1.sav"), "progress");
        put(low.join("Fake Castle GH\\Player.log"), "log");
        let neighbour = put(low.join("Other Game\\slot1.sav"), "keep me");
        let setup = put(base.join("Setups\\Fake Castle GH\\setup.exe"), "x");
        let foreign = put(base.join("Setups\\Unrelated\\setup.exe"), "x");
        let backups = base.join("Save Games");
        std::fs::create_dir_all(&backups).unwrap();
        let hk = crate::library::hive("HKCU");
        let (key, _) = hk.create_subkey("Software\\FakeStudioGH\\Fake Castle GH").unwrap();
        key.set_value("Volume", &7u32).unwrap();
        hk.create_subkey("Software\\FakeStudioGH\\Other Game").unwrap();

        let s = |p: &Path| p.to_string_lossy().into_owned();
        let g = Game { id: 1, key: norm_path(&s(&dir)), name: "Fake Castle GH".into(), source: "Folder".into(), install_dir: s(&dir), exe: s(&dir.join("Fake Castle GH.exe")), installed: true, ..Default::default() };
        let o = Game { id: 2, key: norm_path(&s(other.parent().unwrap())), name: "Other Game".into(), install_dir: s(other.parent().unwrap()), installed: true, ..Default::default() };
        let hits = crate::saves::find(&g);
        let real: Vec<Hit> = hits.iter().filter(|h| h.grade > Grade::SettingsOnly).cloned().collect();
        assert!(!real.is_empty(), "{hits:?}");
        for _ in 0..2 { crate::saves::backup(&g, &real, &s(&backups)).unwrap(); }
        let dated: Vec<_> = std::fs::read_dir(backups.join("Fake Castle GH")).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(dated.len(), 2, "each backup has its own dated folder");
        for d in &dated {
            let mut st = vec![d.clone()];
            let mut ok = false;
            while let Some(p) = st.pop() {
                for e in std::fs::read_dir(p).unwrap().flatten() {
                    if e.path().is_dir() { st.push(e.path()) } else if e.file_name() == "slot1.sav" { ok = std::fs::read_to_string(e.path()).unwrap() == "progress" }
                }
            }
            assert!(ok, "the save is in {}", d.display());
        }

        let c = Ctx::new(&g, &[g.clone(), o], 2, vec![s(&base.join("Games")), s(&base.join("Setups")), s(&backups)], vec![s(&base.join("Setups"))]);
        let reg = uninstall::scan_registry(&c);
        let names: Vec<String> = reg.iter().map(|i| describe(&i.target)).collect();
        assert_eq!(names, ["HKCU\\Software\\FakeStudioGH\\Fake Castle GH"]);
        let paths: Vec<PathBuf> = real.iter().flat_map(|h| h.paths.clone()).collect();
        let keep: Vec<String> = uninstall::scan_files(&c, &paths, false).iter().map(|i| describe(&i.target)).collect();
        assert!(!keep.iter().any(|p| is_inside(&np(&save), &norm_path(p))), "keeping saves hides their folder: {keep:?}");
        let files = uninstall::scan_files(&c, &paths, true);
        let list: Vec<String> = files.iter().map(|i| describe(&i.target)).collect();
        for want in [&dir, setup.parent().unwrap(), &low.join("Fake Castle GH")] { assert!(list.iter().any(|x| norm_path(x) == np(want)), "{} in {list:?}", want.display()) }
        assert!(save.exists() && dir.exists(), "looking deletes nothing");

        let t = |v: &[Item]| v.iter().map(|i| i.target.clone()).collect::<Vec<_>>();
        // A backup that cannot be written stops the deletion.
        let bad = PathBuf::from("Q:\\nowhere\\x.reg");
        assert!(remove_items(&c, &t(&reg), Some(bad), false).is_err());
        assert!(hk.open_subkey("Software\\FakeStudioGH\\Fake Castle GH").is_ok());
        let f = base.join("backup.reg");
        assert!(remove_items(&c, &t(&reg), Some(f.clone()), false).unwrap().iter().all(|x| x.1 == Outcome::Done));
        assert!(hk.open_subkey("Software\\FakeStudioGH\\Fake Castle GH").is_err());
        assert!(hk.open_subkey("Software\\FakeStudioGH\\Other Game").is_ok(), "the neighbour's key stays");
        // Double-clicking the backup must really work.
        assert!(std::process::Command::new("reg").args(["import", &s(&f)]).output().unwrap().status.success());
        assert_eq!(hk.open_subkey("Software\\FakeStudioGH\\Fake Castle GH").unwrap().get_value::<u32, _>("Volume").unwrap(), 7);

        let r = remove_items(&c, &t(&files), None, false).unwrap();
        assert!(r.iter().all(|x| x.1 == Outcome::Done), "{r:?}");
        assert!(!dir.exists() && !save.exists() && !setup.exists());
        assert!(neighbour.exists() && foreign.exists() && other.exists(), "everything else stays");
        assert_eq!(std::fs::read_dir(backups.join("Fake Castle GH")).unwrap().count(), 2);
        // Even a wrong request is refused.
        for p in [s(&base.join("Games")), s(&backups), s(other.parent().unwrap()), s(&k.documents), "C:\\Windows".into()] {
            assert!(matches!(remove_items(&c, &[Target::Path(p.clone())], None, false).unwrap()[0].1, Outcome::Failed(_)), "{p}");
        }
        hk.delete_subkey_all("Software\\FakeStudioGH").unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
