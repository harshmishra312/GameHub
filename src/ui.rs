//! The window. Everything slow runs on a background thread and reports back as an `Ev`.
use crate::motion::{self, Orb, Part};
use crate::config::{Place, Settings, data_dir};
use crate::db::{Db, Game, Mate, Session, Stats};
use crate::extract::{Fail, Job, Msg};
use crate::icons::Pic;
use crate::fx;
use crate::picks::Glyph;
use crate::saves::{Grade, Hit};
use crate::setups::{Kind, Setup, Status};
use crate::sound::{self, Sound};
use crate::util::*;
use crate::wizard::{Wizard, WizEv};
use eframe::egui::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

#[path = "calendar.rs"]
mod calendar;
use calendar::iso;
#[path = "gallery.rs"]
mod gallery;
#[path = "customize.rs"]
mod customize;

// Midnight blue lit by two lamps: a cool one top right and a warm one bottom left.
pub const BG: Color32 = Color32::from_rgb(12, 15, 30);
pub const PANEL: Color32 = Color32::from_rgb(22, 27, 50);
pub const CARD: Color32 = Color32::from_rgb(32, 39, 69);
pub const HOVER: Color32 = Color32::from_rgb(43, 52, 90);
pub const LINE: Color32 = Color32::from_rgb(41, 48, 82);
pub const TEXT: Color32 = Color32::from_rgb(242, 239, 248);
pub const DIM: Color32 = Color32::from_rgb(159, 166, 195);
pub const ACCENT: Color32 = Color32::from_rgb(104, 139, 255);
pub const WARM: Color32 = Color32::from_rgb(255, 186, 107);
pub const WARN: Color32 = Color32::from_rgb(250, 188, 88);
pub const BAD: Color32 = Color32::from_rgb(250, 124, 134);
pub const GOOD: Color32 = Color32::from_rgb(98, 212, 160);

pub enum Ev {
    Scan(Result<(), String>),
    Icon(i64, Option<(Arc<ColorImage>, Color32)>),
    Banner(i64, Option<Arc<ColorImage>>),
    /// A new picture is on disk; true for an icon.
    Cover(i64, bool),
    CoversDone,
    Setups(Vec<Setup>),
    SetupSize(PathBuf, u64),
    SetupGone(String, Result<(), String>),
    Art(&'static str, Option<Arc<ColorImage>>),
    Saves(i64, Vec<Hit>),
    Size(i64, u64),
    /// Whether a game was found to need Steam.
    NeedsSteam(i64, bool),
    /// News about a game that waits for Steam: its turn, the text, its colour, still waiting.
    Launch(u64, String, Color32, bool),
    LastBackup(i64, Option<String>),
    BackedUp(Result<String, String>),
    Extract(Msg),
    SaveDb(Result<usize, String>),
    Update(Result<Option<String>, String>),
    Picked(Pick, PathBuf),
    /// Every capture there is, a small preview of one, and a screenshot in full.
    Captures(Option<String>, Vec<gallery::Item>),
    Preview(PathBuf, Option<Arc<ColorImage>>),
    Photo(PathBuf, Option<Arc<ColorImage>>),
    Wiz(WizEv),
    Custom(u64, customize::News),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pick {
    Source,
    Dest,
    GameDir,
    SetupDir,
    BackupDir,
    ClipDir,
    GameSetup(i64),
    GameSaves(i64),
    Cover(i64),
    /// The calendar as a file: first day, number of days.
    Export(i64, i64),
}

#[derive(Clone)]
pub struct Bg {
    pub tx: Sender<Ev>,
    pub ctx: Context,
}
impl Bg {
    pub fn send(&self, e: Ev) {
        let _ = self.tx.send(e);
        self.ctx.request_repaint();
    }
    pub fn run(&self, f: impl FnOnce() -> Ev + Send + 'static) {
        let b = self.clone();
        std::thread::spawn(move || b.send(f()));
    }
    pub fn pick(&self, p: Pick, file: bool) {
        let b = self.clone();
        std::thread::spawn(move || {
            let d = rfd::FileDialog::new();
            let r = match (p, file) {
                (Pick::Cover(_), _) => d.add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp", "ico"]).pick_file(),
                (_, true) => d.add_filter("Archives", &["zip", "7z", "rar", "001", "exe"]).pick_file(),
                (Pick::Export(a, n), _) => d.add_filter("Markdown", &["md"]).set_file_name(format!("GameHub {} to {}.md", iso(a), iso(a + n - 1))).save_file(),
                _ => d.pick_folder(),
            };
            if let Some(x) = r {
                b.send(Ev::Picked(p, x));
            }
        });
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Library,
    Dashboard,
    Calendar,
    Extract,
    Setups,
    Gallery,
    Settings,
    Game(i64),
    Uninstall,
}
impl Page {
    fn name(self) -> &'static str {
        match self { Page::Library => "library", Page::Dashboard => "dashboard", Page::Calendar => "calendar", Page::Extract => "extract", Page::Setups => "setups", Page::Gallery => "gallery", Page::Settings => "settings", Page::Game(_) | Page::Uninstall => "game" }
    }
    fn backdrop(self) -> &'static [&'static str] {
        match self { Page::Library => &["library-bg", "library"], Page::Dashboard => &["dashboard"], Page::Calendar => &["calendar-bg", "dashboard"], Page::Extract => &["extract-bg"], Page::Setups => &["setups-bg"], Page::Gallery => &["gallery-bg", "library-bg", "library"], Page::Settings => &["settings-bg"], _ => &[] }
    }
}
#[derive(PartialEq, Clone, Copy)]
enum Sort {
    Name,
    Recent,
    Played,
}
impl Sort {
    fn name(self) -> &'static str {
        match self { Sort::Name => "name", Sort::Recent => "recent", Sort::Played => "played" }
    }
    fn from(s: &str) -> Sort {
        match s { "recent" => Sort::Recent, "played" => Sort::Played, _ => Sort::Name }
    }
}

struct View {
    days: Vec<(i64, i64)>,
    sessions: Vec<(Session, Vec<(String, Option<f64>)>)>,
    stats: Stats,
    saves: Option<Vec<(bool, Hit)>>,
    looking: bool,
    measuring: bool,
    /// The backup window is open.
    backing: bool,
    /// Show every session, not just the newest.
    all: bool,
    add_to: Option<i64>,
    mate: String,
    mins: String,
}

struct Dash {
    days: i64,
    year: Vec<(i64, i64)>,
    split: (i64, i64),
    totals: Vec<(String, i64, i64, Option<i64>, i64)>,
    per_day: Vec<(i64, i64)>,
    mates: Vec<Mate>,
    first: Option<i64>,
}

struct Extract {
    source: String,
    /// The person chose the source, so a new download does not replace it.
    chosen: bool,
    pw: String,
    /// The password is readable. Never kept: it is hidden again the next time.
    show_pw: bool,
    /// The password that is saved; empty when there is none.
    saved: String,
    running: Option<Arc<AtomicBool>>,
    log: Vec<String>,
    progress: Option<(String, u8)>,
    end: Option<Result<PathBuf, Fail>>,
}
impl Extract {
    /// Whether the password in the box is the saved one, whether the two differ, and how to say it.
    fn kept(&self) -> (bool, bool, &'static str) {
        if self.pw != self.saved { (false, true, "Password not saved") } else if self.saved.is_empty() { (false, false, "Remember it") } else { (true, false, "Password saved") }
    }
}

struct App {
    db: Db,
    set: Settings,
    games: Vec<Game>,
    stats: HashMap<i64, Stats>,
    page: Page,
    bg: Bg,
    rx: Receiver<Ev>,
    icon_tx: Sender<(i64, String)>,
    icons: HashMap<i64, Option<TextureHandle>>,
    tints: HashMap<i64, Color32>,
    blended: bool,
    banner: (i64, Option<TextureHandle>),
    search: String,
    /// "" all, "hidden", or a store name.
    show: String,
    /// Among the hidden ones, only this store's.
    show_hid: String,
    sort: Sort,
    setups: Option<Vec<Setup>>,
    extracted: HashMap<String, String>,
    sizes: HashMap<PathBuf, u64>,
    picked_setup: Option<PathBuf>,
    deleting: Option<PathBuf>,
    watch: Option<crate::setups::Watch>,
    gal: gallery::Gallery,
    custom: Option<customize::Custom>,
    sgdb_box: String,
    /// How large the strip on top of a game's page was last drawn.
    strip: Vec2,
    /// The picture of the question that comes before a choice without taste.
    /// The picture, and which switch is asked about.
    monkey: Option<(TextureHandle, &'static str)>,
    /// The days chosen in the calendar's export window.
    export: Option<(i64, i64)>,
    week: Vec<(i64, i64)>,
    art: HashMap<&'static str, Option<TextureHandle>>,
    scanning: bool,
    view: Option<View>,
    dash: Option<Dash>,
    ex: Extract,
    wiz: Option<Wizard>,
    toast: Option<(String, Color32, f64)>,
    /// Where Play was clicked: the box, the button's place in it, and when.
    swept: Option<(Id, Vec2, f64)>,
    /// Counts presses on Play, so a game still waiting for Steam gives way to a newer one.
    turn: Arc<AtomicU64>,
    /// The game waiting for Steam.
    waiting: Option<i64>,
    needs_steam: HashMap<i64, bool>,
    /// An installed update, used from the next start.
    updated: Option<String>,
    autostart: (bool, bool),
    key_box: String,
    db_busy: bool,
    focused: bool,
    live: Option<Live>,
    /// The person pressed Refresh, so they get an answer.
    refreshed: bool,
    /// A look for a new version is under way; `ask_update`: because the button was pressed.
    checking: bool,
    ask_update: bool,
    /// The version already put in place, waiting for a restart.
    got: Option<String>,
    /// The dashboard's period, its small calendar and the day marked in it.
    days: i64,
    dash_weeks: bool,
    strip_day: Option<i64>,
    /// The calendar page: the chosen day, the month beside it, and sessions already read.
    cal_week: bool,
    cal_day: i64,
    cal_month: (i64, i64),
    cal_jump: bool,
    cal: HashMap<(i64, i64), std::rc::Rc<Vec<crate::db::Slot>>>,
    /// When the recorder was last asked what is being played.
    asked: Option<std::time::Instant>,
    /// Pages before this one, for the back button.
    hist: Vec<Page>,
    shown: Page,
    want_back: bool,
    fresh: HashMap<String, i64>,
    /// When the open game's saves were last backed up; the inner None means never.
    last_backup: (i64, Option<Option<String>>),
    /// Where the window is, as last written down, and since when it has been different.
    place: Place,
    moved: Option<(Place, f64)>,
    /// The page being shown and when it opened; `since` is the time from then, for things that move into place.
    entered: (Option<Page>, f64),
    since: f32,
    level: Option<i64>,
    /// When a new level began, and the level before it.
    level_up: Option<(f64, i64)>,
    /// The library's order as last shown, and where each tile was when that order changed.
    order: Vec<i64>,
    glide: (f64, HashMap<i64, Vec2>),
    searches: Vec<String>,
    search_open: bool,
    /// How far the open page is scrolled, and where to scroll to when it first shows.
    at: f32,
    restore: Option<f32>,
    filling: bool,
    backdrop: (Option<Page>, Option<&'static str>),
    /// Names of hidden games, lower case.
    secret: std::collections::HashSet<String>,
}

/// What stands in the dashboard and calendar instead of a hidden game's name.
const HIDDEN: &str = "Hidden game";

/// "2h 10m (25m in background)"
fn spent(secs: i64, away: i64) -> String {
    format!("{}{}", fmt_dur(secs), if away >= 60 { format!(" ({} in background)", fmt_dur(away)) } else { String::new() })
}

/// The game being played right now, as the recorder last told it.
#[derive(Clone, Copy)]
struct Live {
    id: i64,
    secs: i64,
    at: std::time::Instant,
    /// Seconds of it that are already in the numbers read from the database.
    base: i64,
}
impl Live {
    fn now(&self) -> i64 {
        self.secs + self.at.elapsed().as_secs() as i64
    }
}

/// Work that starts before the window exists. Windows needs about a third of a second to open
/// one; by then the games, their icons and the first page's picture are ready.
struct Early {
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    ctx: Arc<OnceLock<Context>>,
    db: Db,
    set: Settings,
    place: Place,
    asked: Vec<i64>,
    art: Vec<&'static str>,
    /// The game in the strip on top of the library.
    top: i64,
}
impl Early {
    fn start() -> Result<Early, String> {
        let (tx, rx) = channel();
        let ctx: Arc<OnceLock<Context>> = Arc::default();
        let (set, place, db) = (Settings::load(), Place::load(), Db::open()?);
        let games = db.games().unwrap_or_default();
        let go = |f: Box<dyn FnOnce(&dyn Fn(Ev)) + Send>| {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            std::thread::spawn(move || f(&|e| {
                let _ = tx.send(e);
                if let Some(c) = ctx.get() { c.request_repaint() }
            }));
        };
        let (s, g, x) = (set.clone(), games.clone(), db.extracted());
        go(Box::new(move |send| send(Ev::Scan(scan(&s, &g, &x)))));
        let page = [Page::Dashboard, Page::Calendar, Page::Extract, Page::Setups, Page::Gallery, Page::Settings].into_iter().find(|p| p.name() == place.page && (*p != Page::Gallery || set.clips.shown())).unwrap_or(Page::Library);
        let mut art = vec![];
        if page == Page::Library { art.push("banner") }
        art.extend(crate::icons::first_art(page.backdrop()));
        for n in art.clone() { go(Box::new(move |send| send(Ev::Art(n, crate::icons::art(n).map(|p| ready(&p)))))) }
        let v: Vec<(i64, String)> = games.iter().filter(|g| g.installed && !g.hidden).map(|g| (g.id, g.exe.clone())).collect();
        let asked = v.iter().map(|x| x.0).collect();
        for part in v.chunks(v.len().div_ceil(2).max(1)).map(|c| c.to_vec()) {
            go(Box::new(move |send| for (id, exe) in part { send(Ev::Icon(id, crate::icons::icon(id, &exe).map(|p| (ready(&p), tint(&p))))) }));
        }
        let stats = db.all_stats().unwrap_or_default();
        let last = |g: &Game| stats.get(&g.id).map_or(0, |s| s.last).max(g.last_played);
        let top = games.iter().filter(|g| page == Page::Library && g.installed && !g.hidden && last(g) > 0).max_by_key(|g| last(g)).map_or(0, |g| {
            let (id, a) = (g.id, g.app_id.clone());
            go(Box::new(move |send| send(Ev::Banner(id, crate::icons::banner(id, &a).map(|p| ready(&p))))));
            id
        });
        Ok(Early { top, tx, rx, ctx, db, set, place, asked, art })
    }
}

/// Test hook: GAMEHUB_TIME names a file that gets the milliseconds since the start.
pub fn mark(what: &str) {
    static T: std::sync::LazyLock<Option<(std::time::Instant, String)>> = std::sync::LazyLock::new(|| std::env::var("GAMEHUB_TIME").ok().map(|f| (std::time::Instant::now(), f)));
    if let Some((t, f)) = &*T {
        use std::io::Write;
        if let Ok(mut o) = std::fs::OpenOptions::new().create(true).append(true).open(f) { let _ = writeln!(o, "{:8.1} {what}", t.elapsed().as_secs_f64() * 1000.0); }
    }
}

pub fn run(minimized: bool) {
    mark("start");
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let id = std::env::var("GAMEHUB_DATA").map(|d| norm(&d)).unwrap_or_default();
        CreateMutexW(std::ptr::null(), 0, wide(&format!("Local\\GameHubWindow{id}")).as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let w = FindWindowW(wide("Window Class").as_ptr(), wide("GameHub").as_ptr());
            if !w.is_null() && !minimized {
                ShowWindow(w, SW_RESTORE);
                SetForegroundWindow(w);
            }
            return;
        }
    }
    crate::track::ensure();
    crate::track::renew_autostart();
    mark("tray checked");
    let fail = |e: String| { rfd::MessageDialog::new().set_title("GameHub").set_description(format!("GameHub could not open its window.\n\n{e}")).show(); };
    let early = match Early::start() { Ok(e) => e, Err(e) => { fail(e); return } };
    // Pictures for testing are taken off the screen, without disturbing anyone.
    let shot = std::env::var_os("GAMEHUB_SHOT").is_some();
    let mut o = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title("GameHub").with_inner_size([1180.0, 760.0]).with_min_inner_size([860.0, 560.0])
            .with_icon(IconData { rgba: crate::track::app_icon_rgba(64), width: 64, height: 64 }).with_active(!minimized && !shot),
        centered: !shot,
        ..Default::default()
    };
    if shot { o.viewport = o.viewport.with_position([-6000.0, 0.0]) }
    if let Err(e) = eframe::run_native("GameHub", o, Box::new(|cc| {
        // Asked for before the first picture is drawn, so at most one frame is ever seen.
        if minimized { cc.egui_ctx.send_viewport_cmd(ViewportCommand::Minimized(true)) }
        App::new(cc, early).map(|a| Box::new(a) as _).map_err(|e| e.into())
    })) {
        fail(e.to_string());
    }
}

fn theme(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let win = known().windows.join("Fonts");
    for (n, file) in [("ui", "segoeui.ttf"), ("bold", "seguisb.ttf"), ("head", "bahnschrift.ttf")] {
        if let Ok(b) = std::fs::read(win.join(file)) {
            f.font_data.insert(n.into(), Arc::new(FontData::from_owned(b)));
            let base = f.families[&FontFamily::Proportional].clone();
            f.families.insert(if n == "ui" { FontFamily::Proportional } else { FontFamily::Name(n.into()) }, std::iter::once(n.to_string()).chain(base.into_iter().filter(|x| x != "ui")).collect());
        }
    }
    let p = f.families[&FontFamily::Proportional].clone();
    for n in ["bold", "head"] {
        f.families.entry(FontFamily::Name(n.into())).or_insert(p.clone());
    }
    ctx.set_fonts(f);
    ctx.set_theme(Theme::Dark);
    // One notch of the wheel moves about half a row of games.
    ctx.options_mut(|o| o.input_options.line_scroll_speed = 110.0);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = Color32::TRANSPARENT;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.extreme_bg_color = Color32::from_rgb(9, 11, 23);
        v.window_corner_radius = CornerRadius::same(16);
        v.faint_bg_color = CARD;
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = Color32::from_rgb(125, 175, 255);
        v.selection.bg_fill = Color32::from_rgb(66, 84, 168);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        for (w, bg, line) in [(&mut v.widgets.inactive, CARD, LINE), (&mut v.widgets.hovered, HOVER, ACCENT), (&mut v.widgets.active, HOVER, ACCENT), (&mut v.widgets.open, HOVER, LINE), (&mut v.widgets.noninteractive, PANEL, LINE)] {
            w.bg_fill = bg;
            w.weak_bg_fill = bg;
            w.bg_stroke = Stroke::new(1.0, line);
            w.fg_stroke = Stroke::new(1.5, TEXT);
            w.corner_radius = CornerRadius::same(9);
        }
        s.interaction.selectable_labels = false;
        s.spacing.scroll.bar_width = 9.0;
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 7.0);
        s.spacing.icon_width = 18.0;
        s.spacing.icon_width_inner = 10.0;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
    });
}

pub fn bold(t: impl Into<String>, size: f32) -> RichText {
    RichText::new(t).font(FontId::new(size, FontFamily::Name(if size >= 17.0 { "head" } else { "bold" }.into())))
}
pub fn dim(t: impl Into<String>) -> RichText {
    RichText::new(t).color(DIM).size(13.0)
}
/// Starts a game now; returns what to say about it.
fn start(g: &Game) -> (String, Color32) {
    crate::track::launching(g.id);
    match crate::library::launch(g) {
        Ok(_) => (format!("Starting {}…", g.name), GOOD),
        Err(e) => (e, BAD),
    }
}
/// A text box. Ctrl+V works by itself; a right-click offers Paste too.
fn field(ui: &mut Ui, t: TextEdit) -> Response {
    let r = ui.add(t);
    r.context_menu(|ui| {
        if ui.button("Paste").clicked() {
            r.request_focus();
            ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
            ui.close();
        }
    });
    r
}
pub fn primary(ui: &mut Ui, on: bool, t: &str) -> bool {
    ui.add_enabled(on, Button::new(RichText::new(t).color(Color32::WHITE)).fill(Color32::from_rgb(70, 98, 224)).stroke(Stroke::NONE)).clicked()
}
pub fn danger(ui: &mut Ui, on: bool, t: &str) -> bool {
    ui.add_enabled(on, Button::new(RichText::new(t).color(Color32::WHITE)).fill(Color32::from_rgb(176, 42, 55)).stroke(Stroke::NONE)).clicked() && { sound::want(Sound::Danger); true }
}
/// The look of a window that opens over the page.
pub fn popup() -> Frame {
    Frame::new().fill(PANEL).stroke(Stroke::new(1.0, HOVER)).corner_radius(18.0).inner_margin(24.0)
}
pub fn card<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().fill(PANEL.gamma_multiply(0.86)).stroke(Stroke::new(1.0, LINE)).corner_radius(16.0).inner_margin(18.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        f(ui)
    }).inner
}
/// A soft light: bright in the middle, gone at the edge. One small mesh, no image.
pub fn glow(p: &Painter, c: Pos2, r: f32, col: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(c, col);
    // Two rings follow a curve, so no edge is visible.
    for (k, a) in [(0.45, 0.42), (1.0, 0.0)] {
        for i in 0..40 {
            let t = i as f32 / 40.0 * std::f32::consts::TAU;
            m.colored_vertex(c + vec2(t.cos(), t.sin()) * r * k, col.gamma_multiply(a));
        }
    }
    for i in 0..40u32 {
        let j = (i + 1) % 40;
        m.add_triangle(0, 1 + i, 1 + j);
        m.add_triangle(1 + i, 41 + i, 41 + j);
        m.add_triangle(1 + i, 41 + j, 1 + j);
    }
    p.add(Shape::mesh(m));
}
/// The round arrow at the top left of every page.
pub fn back_button(ui: &mut Ui, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), if on { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, on, "Back"));
    let hot = on && (resp.hovered() || resp.has_focus());
    let c = r.center();
    ui.painter().circle(c, 15.0, if hot { HOVER } else { CARD.gamma_multiply(if on { 0.8 } else { 0.3 }) }, Stroke::new(1.0, if hot { ACCENT } else { LINE }));
    ui.painter().add(Shape::line(vec![c + vec2(2.5, -5.5), c + vec2(-3.0, 0.0), c + vec2(2.5, 5.5)], Stroke::new(2.0, if on { TEXT } else { LINE })));
    if on { motion::metal(ui, resp.id, r.shrink(1.0), 15.0) }
    on && resp.on_hover_text("Back").on_hover_cursor(CursorIcon::PointingHand).clicked() && { sound::want(Sound::Back); true }
}
/// The play corner of a tile: fills the tile's own rounded corner completely.
fn corner_play(ui: &mut Ui, tile: Rect, id: Id, near: f32) -> bool {
    let r = Rect::from_min_size(tile.min, vec2(46.0, 42.0));
    let resp = ui.interact(r, id, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Play"));
    let h = ui.ctx().animate_bool(id, resp.hovered() || resp.has_focus());
    let fill = HOVER.lerp_to_gamma(WARM, (0.25 * near + h).min(1.0));
    ui.painter().rect_filled(r, CornerRadius { nw: 16, ne: 0, sw: 0, se: 20 }, fill);
    let c = r.center() + vec2(-1.0, -1.0);
    ui.painter().add(Shape::convex_polygon(vec![c + vec2(-5.0, -7.0), c + vec2(7.5, 0.0), c + vec2(-5.0, 7.0)], WARM.lerp_to_gamma(Color32::from_rgb(48, 26, 8), h), Stroke::NONE));
    resp.on_hover_text("Play").on_hover_cursor(CursorIcon::PointingHand).clicked()
}
/// What was clicked on the artwork strip.
#[derive(Default)]
struct Hero {
    play: bool,
    folder: bool,
    eye: bool,
    open: bool,
}
/// The one warm button, so it is always clear where to click to play.
fn play_button(ui: &mut Ui) -> (bool, Pos2) {
    let (r, resp) = ui.allocate_exact_size(vec2(116.0, 40.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Play"));
    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    glow(ui.painter(), r.center(), 90.0, WARM.gamma_multiply(0.16 + 0.16 * h));
    ui.painter().rect_filled(r, 20.0, WARM.lerp_to_gamma(Color32::WHITE, 0.25 * h));
    let ink = Color32::from_rgb(48, 26, 8);
    let c = pos2(r.left() + 34.0, r.center().y);
    ui.painter().add(Shape::convex_polygon(vec![c + vec2(-5.0, -7.0), c + vec2(7.0, 0.0), c + vec2(-5.0, 7.0)], ink, Stroke::NONE));
    ui.painter().text(pos2(c.x + 16.0, c.y), Align2::LEFT_CENTER, "Play", FontId::new(17.0, FontFamily::Name("bold".into())), ink);
    motion::metal(ui, resp.id, r, 20.0);
    (resp.on_hover_cursor(CursorIcon::PointingHand).clicked(), r.center())
}
/// Takes the place of Play while the game runs.
fn playing_pill(ui: &mut Ui, col: Color32, secs: i64, t: f32) {
    let (r, resp) = ui.allocate_exact_size(vec2(164.0, 40.0), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, "Now playing"));
    let col = col.lerp_to_gamma(Color32::WHITE, 0.25);
    glow(ui.painter(), r.center(), 110.0, col.gamma_multiply(0.16 + 0.05 * (t * 1.6).sin()));
    ui.painter().rect(r, 20.0, BG.gamma_multiply(0.8), Stroke::new(1.5, col), StrokeKind::Inside);
    fx::bars(ui.painter(), pos2(r.left() + 30.0, r.center().y), col, t);
    ui.painter().text(pos2(r.left() + 52.0, r.center().y), Align2::LEFT_CENTER, "Now playing", FontId::new(16.0, FontFamily::Name("bold".into())), TEXT);
    let (c, _) = ui.allocate_exact_size(vec2(130.0, 40.0), Sense::hover());
    motion::rolling(ui.painter(), Id::unique("pill-clock"), c.left_center(), &fmt_clock(secs), 27.0, TEXT);
}
/// In the top right corner of a game's picture, because that is what it changes.
fn customize_button(ui: &mut Ui, strip: Rect) -> bool {
    let r = Rect::from_min_size(pos2(strip.right() - 142.0, strip.top() + 14.0), vec2(128.0, 34.0));
    let resp = ui.interact(r, Id::unique("customize-button"), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Customize"));
    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    let p = ui.painter();
    p.rect(r, 17.0, BG.gamma_multiply(0.72).lerp_to_gamma(HOVER, h), Stroke::new(1.0, HOVER.lerp_to_gamma(WARM, h)), StrokeKind::Inside);
    // A picture with crop marks.
    let (c, s) = (pos2(r.left() + 23.0, r.center().y), Stroke::new(1.7, WARM));
    p.add(Shape::line(vec![c + vec2(-4.0, -8.0), c + vec2(-4.0, 4.0), c + vec2(8.0, 4.0)], s));
    p.add(Shape::line(vec![c + vec2(-8.0, -4.0), c + vec2(4.0, -4.0), c + vec2(4.0, 8.0)], s));
    p.text(pos2(r.left() + 40.0, r.center().y), Align2::LEFT_CENTER, "Customize", FontId::new(14.5, FontFamily::Name("bold".into())), TEXT);
    resp.on_hover_text("Choose the icon and the background").on_hover_cursor(CursorIcon::PointingHand).clicked()
}
/// Pops up beside a password that isn't saved; `k` is how much of it is there.
fn save_button(ui: &mut Ui, k: f32, t: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, t));
    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    let p = ui.painter().with_clip_rect(ui.clip_rect());
    glow(&p, r.center(), 30.0 * k, WARM.gamma_multiply((0.2 + 0.25 * h) * k.min(1.0)));
    p.circle(r.center(), 16.0 * k, CARD.lerp_to_gamma(HOVER, h), Stroke::new(1.4, WARM));
    if k > 0.6 { crate::wizard::paint_glyph(&p, r.center(), Glyph::Disk, WARM.gamma_multiply(((k - 0.6) / 0.4).min(1.0))) }
    resp.on_hover_text(t).on_hover_cursor(CursorIcon::PointingHand).clicked()
}
/// The stores that hidden games run from, with how many; the first stands for all of them.
fn hidden_stores(games: &[Game]) -> Vec<(&str, usize)> {
    let mut v: Vec<&str> = games.iter().filter(|g| g.installed && g.hidden).map(crate::library::runs_from).collect();
    v.sort();
    let mut o = vec![("", v.len())];
    for s in v { match o.last_mut() { Some(x) if x.0 == s => x.1 += 1, _ => o.push((s, 1)) } }
    o
}
/// The same shape as Play, but quiet.
fn folder_button(ui: &mut Ui) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(164.0, 40.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Open folder"));
    let h = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    ui.painter().rect(r, 20.0, CARD.lerp_to_gamma(HOVER, h), Stroke::new(1.2, LINE.lerp_to_gamma(WARM, 0.35 + 0.65 * h)), StrokeKind::Inside);
    crate::wizard::paint_glyph(ui.painter(), pos2(r.left() + 30.0, r.center().y), Glyph::Folder, WARM);
    ui.painter().text(pos2(r.left() + 48.0, r.center().y), Align2::LEFT_CENTER, "Open folder", FontId::new(16.0, FontFamily::Name("bold".into())), TEXT);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
fn in_dirs(dirs: &[String], path: &str) -> bool {
    dirs.iter().any(|d| is_inside(path, &norm_path(d)))
}
/// An open eye: shown in the library. Crossed out: hidden from it.
fn eye_button(ui: &mut Ui, hidden: bool, t: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, t));
    let hot = resp.hovered() || resp.has_focus();
    let (p, c) = (ui.painter(), r.center());
    p.circle_filled(c, 18.0, if hot { HOVER } else { CARD.gamma_multiply(0.7) });
    // It blinks while it changes, and the line through it is drawn in one stroke.
    let k = if motion::on() { ui.ctx().animate_bool_with_time(resp.id.with("shut"), hidden, 0.26) } else { hidden as u8 as f32 };
    let wide = 1.0 - 0.9 * (k * std::f32::consts::PI).sin().max(0.0);
    let col = if hidden { DIM } else if hot { WARM } else { TEXT };
    let lid = |up: f32| -> Vec<Pos2> { (0..=12).map(|i| { let x = i as f32 / 6.0 - 1.0; c + vec2(x * 10.0, up * 6.5 * wide * (1.0 - x * x)) }).collect() };
    for up in [-1.0, 1.0] { p.add(Shape::line(lid(up), Stroke::new(1.8, col))); }
    p.add(Shape::ellipse_filled(c, vec2(3.2, 3.2 * wide), col));
    if k > 0.0 { let a = c + vec2(-8.0, 8.0); p.line_segment([a, a + vec2(16.0, -16.0) * k], Stroke::new(2.2, BAD)); }
    resp.on_hover_text(t).on_hover_cursor(CursorIcon::PointingHand).clicked()
}
/// A big button with a picture, a name and one line about it.
fn big_button(ui: &mut Ui, w: f32, h: f32, g: Glyph, name: &str, line: &str, col: Color32) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    ui.painter().rect_filled(r, 16.0, PANEL.lerp_to_gamma(CARD, hot));
    let p = ui.painter().with_clip_rect(r.shrink(1.0).intersect(ui.clip_rect()));
    let c = pos2(r.left() + 54.0, r.center().y);
    glow(&p, c, 100.0, col.gamma_multiply(0.18 + 0.2 * hot));
    p.rect_filled(Rect::from_center_size(c, Vec2::splat(52.0)), 14.0, col.gamma_multiply(0.18 + 0.1 * hot));
    crate::wizard::paint_glyph(&p, c, g, col);
    ui.painter().rect_stroke(r, 16.0, Stroke::new(1.0 + 0.5 * hot, LINE.lerp_to_gamma(col, 0.8 * hot)), StrokeKind::Inside);
    let mut y = r.center().y - 22.0;
    for (t, f, k) in [(name, FontId::new(18.0, FontFamily::Name("head".into())), TEXT), (line, FontId::proportional(13.0), DIM)] {
        let mut j = text::LayoutJob::simple_singleline(t.into(), f, k);
        j.wrap = text::TextWrapping::truncate_at_width(w - 112.0);
        let gl = p.layout_job(j);
        p.galley(pos2(r.left() + 96.0, y), gl.clone(), k);
        y += gl.size().y + 3.0;
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
/// Turned into what the graphics card wants, off the window's own thread.
fn ready(p: &Pic) -> Arc<ColorImage> {
    Arc::new(ColorImage::from_rgba_unmultiplied([p.w, p.h], &p.rgba))
}
/// Looks for games and writes the result down, all in the background.
fn scan(s: &Settings, g: &[Game], x: &HashMap<String, String>) -> Result<(), String> {
    let r = crate::library::scan(s, g, x);
    let mut d = Db::open()?;
    d.store_scan(&r.games)?;
    d.store_away(&r.away)
}
/// The icon's own colour, used as light behind it.
fn tint(p: &Pic) -> Color32 {
    let (mut s, mut n) = ([0f32; 3], 0.001f32);
    for q in p.rgba.chunks_exact(4).step_by(7) {
        let (hi, lo) = (q[..3].iter().max().unwrap(), q[..3].iter().min().unwrap());
        let w = (*hi - *lo) as f32 / 255.0 * q[3] as f32 / 255.0;
        for i in 0..3 { s[i] += q[i] as f32 * w }
        n += w;
    }
    if n < 25.0 { return ACCENT }
    let v = s.map(|x| x / n);
    let k = 230.0 / v.iter().cloned().fold(1.0, f32::max);
    Color32::from_rgb((v[0] * k) as u8, (v[1] * k) as u8, (v[2] * k) as u8)
}
/// Text in a fixed-width column, aligned left and cut short if needed.
fn cell(ui: &mut Ui, w: f32, t: impl Into<WidgetText>) -> Response {
    ui.allocate_ui_with_layout(vec2(w, 20.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(Label::new(t).truncate())
    }).inner
}
/// Paints Windows' own title bar in the app's colour, so there is no visible edge.
fn blend_title_bar() {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    unsafe {
        let w = FindWindowW(wide("Window Class").as_ptr(), wide("GameHub").as_ptr());
        let c = BG.r() as u32 | (BG.g() as u32) << 8 | (BG.b() as u32) << 16;
        // 20 dark buttons, 34 border, 35 bar, 36 title text (hidden: the name is in the sidebar).
        for (k, v) in [(20u32, 1u32), (34, c), (35, c), (36, c)] {
            DwmSetWindowAttribute(w, k as _, &v as *const u32 as _, 4);
        }
    }
}
fn nav_icon(p: &Painter, c: Pos2, i: usize, col: Color32) {
    let s = Stroke::new(1.8, col);
    match i {
        0 => for (x, y) in [(-4.5, -4.5), (4.5, -4.5), (-4.5, 4.5), (4.5, 4.5)] {
            p.rect_filled(Rect::from_center_size(c + vec2(x, y), vec2(7.0, 7.0)), 2.0, col);
        },
        1 => for (x, h) in [(-6.0, 7.0), (0.0, 15.0), (6.0, 11.0)] {
            p.rect_filled(Rect::from_min_max(c + vec2(x - 2.0, 8.0 - h), c + vec2(x + 2.0, 8.0)), 1.5, col);
        },
        2 => {
            for x in [-7.0, 7.0] { p.line_segment([c + vec2(x, -8.0), c + vec2(0.0, 0.0)], s); }
            p.line_segment([c, c + vec2(0.0, 8.0)], s);
            p.line_segment([c + vec2(-4.0, 4.0), c + vec2(0.0, 8.0)], s);
            p.line_segment([c + vec2(4.0, 4.0), c + vec2(0.0, 8.0)], s);
        }
        3 => {
            // A box with a lid.
            p.rect_stroke(Rect::from_center_size(c + vec2(0.0, 2.5), vec2(14.0, 11.0)), 2.0, s, StrokeKind::Middle);
            p.rect_filled(Rect::from_center_size(c + vec2(0.0, -5.5), vec2(17.0, 4.5)), 1.5, col);
            p.line_segment([c + vec2(-2.5, 1.0), c + vec2(2.5, 1.0)], s);
        }
        5 => {
            p.rect_stroke(Rect::from_center_size(c + vec2(0.0, 1.0), vec2(15.0, 14.0)), 2.5, s, StrokeKind::Middle);
            p.line_segment([c + vec2(-7.0, -2.0), c + vec2(7.0, -2.0)], s);
            for x in [-3.5, 3.5] { p.line_segment([c + vec2(x, -8.5), c + vec2(x, -5.0)], s); }
            p.rect_filled(Rect::from_center_size(c + vec2(2.8, 3.2), vec2(4.0, 4.0)), 1.0, col);
        }
        6 => {
            // Two pictures, one behind the other; the front one plays.
            p.add(Shape::line(vec![c + vec2(-4.0, -7.5), c + vec2(8.0, -7.5), c + vec2(8.0, 2.5)], s));
            p.rect_stroke(Rect::from_center_size(c + vec2(-2.0, 1.5), vec2(13.0, 11.5)), 2.5, s, StrokeKind::Middle);
            p.add(Shape::convex_polygon(vec![c + vec2(-4.2, -1.8), c + vec2(1.2, 1.5), c + vec2(-4.2, 4.8)], col, Stroke::NONE));
        }
        _ => for (y, x) in [(-5.0, 3.0), (5.0, -3.0)] {
            p.line_segment([c + vec2(-8.0, y), c + vec2(8.0, y)], s);
            p.circle(c + vec2(x, y), 3.2, BG, s);
        },
    }
}
pub fn note(ui: &mut Ui, c: Color32, t: &str) {
    Frame::new().fill(c.gamma_multiply(0.12)).stroke(Stroke::new(1.0, c.gamma_multiply(0.6))).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(t);
    });
}
pub fn busy(ui: &mut Ui, t: &str) {
    ui.horizontal(|ui| {
        motion::orb(ui, if t.starts_with("Look") { Orb::Look } else if t.starts_with("Delet") { Orb::Delete } else { Orb::Work });
        ui.label(dim(t));
    });
}
pub fn hit_row(ui: &mut Ui, tick: Option<&mut bool>, h: &Hit) {
    ui.horizontal(|ui| {
        if let Some(t) = tick {
            motion::tick(ui, t, false);
        }
        let (t, c) = match h.grade {
            Grade::Confirmed => ("Save", GOOD),
            Grade::Likely => ("Probably a save", WARN),
            Grade::SettingsOnly => ("Settings, not a save", DIM),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(Label::new(h.label()).truncate()).on_hover_text(h.label());
            let when = if h.newest > 0 { format!(", last changed {}", fmt_date(h.newest)) } else { String::new() };
            let size = if h.reg.is_some() { "in the registry".into() } else { format!("{} file{}, {}", h.files, if h.files == 1 { "" } else { "s" }, fmt_bytes(h.bytes)) };
            ui.horizontal(|ui| {
                ui.label(RichText::new(t).color(c).size(13.0));
                ui.label(dim(format!("{size}{when}. {}.", h.why)));
            });
        });
    });
}

/// The clock on the wall in seconds. GAMEHUB_DATE: test hook, such a number to use instead.
fn wall_clock() -> i64 {
    static T: std::sync::LazyLock<Option<i64>> = std::sync::LazyLock::new(|| std::env::var("GAMEHUB_DATE").ok()?.parse().ok());
    T.unwrap_or_else(|| now() + utc_offset())
}

fn source_color(s: &str) -> Color32 {
    match s {
        "Steam" => Color32::from_rgb(120, 180, 240),
        "EXE" => Color32::from_rgb(170, 182, 206),
        _ => Color32::from_rgb(178, 164, 250),
    }
}

impl App {
    fn new(cc: &eframe::CreationContext, early: Early) -> Result<App, String> {
        mark("window and graphics ready");
        theme(&cc.egui_ctx);
        mark("fonts read");
        cc.egui_ctx.send_viewport_cmd(ViewportCommand::SetTheme(SystemTheme::Dark));
        let Early { top, tx, rx, ctx, db, set, place, asked, art } = early;
        let _ = ctx.set(cc.egui_ctx.clone());
        let bg = Bg { tx, ctx: cc.egui_ctx.clone() };
        let (icon_tx, irx) = channel::<(i64, String)>();
        let b = bg.clone();
        std::thread::spawn(move || {
            for (id, exe) in irx {
                b.send(Ev::Icon(id, crate::icons::icon(id, &exe).map(|p| (ready(&p), tint(&p)))));
            }
        });
        let pw = unprotect(&set.extract_pw).unwrap_or_default();
        let mut a = App {
            db, games: vec![], secret: Default::default(), stats: HashMap::new(), page: Page::Library, rx, icon_tx, icons: asked.into_iter().map(|i| (i, None)).collect(), tints: HashMap::new(), blended: false, banner: (top, None),
            search: String::new(), show: place.show.clone(), show_hid: String::new(), sort: Sort::from(&place.sort), setups: None, extracted: HashMap::new(), sizes: HashMap::new(), picked_setup: None, deleting: None, watch: None, gal: Default::default(), custom: None, sgdb_box: String::new(), strip: vec2(926.0, 206.0), monkey: None, export: None, week: vec![], art: art.into_iter().map(|n| (n, None)).collect(), scanning: true, view: None, dash: None,
            ex: Extract { source: String::new(), chosen: false, saved: pw.clone(), pw, show_pw: false, running: None, log: vec![], progress: None, end: None },
            wiz: None, toast: None, swept: None, turn: Arc::default(), waiting: None, needs_steam: HashMap::new(), updated: None, autostart: crate::track::autostart(), key_box: String::new(), db_busy: false, focused: true, live: None, refreshed: false, checking: true, ask_update: false, got: None, asked: None, days: place.dash_days.unwrap_or(30), dash_weeks: place.dash_weeks, strip_day: None, cal_week: place.cal_week, cal_day: App::today(), cal_month: { let c = civil(App::today()); (c.0, c.1) }, cal_jump: place.page != "calendar" || place.scroll <= 0.0, cal: HashMap::new(), hist: vec![], shown: Page::Library, want_back: false, fresh: HashMap::new(), last_backup: (0, None), searches: place.searches.clone(), search_open: false, at: 0.0, restore: Some(place.scroll).filter(|s| *s > 0.0), filling: false, backdrop: (None, None), moved: None, entered: (None, 0.0), since: 9.0, level: place.level, level_up: None, order: vec![], glide: (-9.0, HashMap::new()), place, bg, set,
        };
        a.reload();
        mark("games loaded");
        // One look when the window opens, already under way. After that only the Refresh button looks again.
        match a.place.page.as_str() {
            "dashboard" => a.page = Page::Dashboard,
            "calendar" => a.page = Page::Calendar,
            "extract" => a.page = Page::Extract,
            "setups" => a.page = Page::Setups,
            "gallery" if a.set.clips.shown() => a.page = Page::Gallery,
            "settings" => a.page = Page::Settings,
            "game" => match a.game(a.place.game).filter(|g| g.installed && !g.hidden).map(|g| g.id) { Some(id) => a.open(id), None => a.restore = None },
            _ => {}
        }
        if a.page != Page::Library { a.hist.push(Page::Library) }
        a.shown = a.page;
        a.bg.run(|| Ev::Update(crate::update::run()));
        // Test hook: open straight on a page for screenshots.
        match std::env::var("GAMEHUB_PAGE").unwrap_or_default().as_str() {
            "dash" => a.page = Page::Dashboard,
            "cal" => a.page = Page::Calendar,
            "export" => { a.page = Page::Calendar; a.export = Some((App::today() - 29, App::today())) }
            "extract" => a.page = Page::Extract,
            "setups" => a.page = Page::Setups,
            "gallery" => a.page = Page::Gallery,
            "gallery:shot" => { a.page = Page::Gallery; a.gal.first = Some(gallery::What::Shot) }
            "gallery:clip" => { a.page = Page::Gallery; a.gal.first = Some(gallery::What::Clip) }
            "search" => a.search_open = true,
            "hidden" => a.show = "hidden".into(),
            "settings" => a.page = Page::Settings,
            "monkey" => { a.page = Page::Settings; a.ask_monkey("plain") }
            n if n.starts_with("game:") || n.starts_with("icon:") || n.starts_with("wide:") || n.starts_with("un:") || n.starts_with("backup:") || n.starts_with("play:") => {
                let (k, n) = n.split_once(':').unwrap();
                if let Some(id) = a.games.iter().find(|g| g.name == n).map(|g| g.id) {
                    a.open(id);
                    if k == "play" { if let Some(g) = a.game(id).cloned() { a.play(&g) } }
                    if k == "icon" || k == "wide" { a.customize(id, if k == "icon" { customize::Side::Icon } else { customize::Side::Wide }) }
                    if k == "backup" {
                        if let Some(v) = &mut a.view { v.backing = true }
                        a.find_saves(id);
                    }
                    if k == "un" {
                        a.start_wizard(id);
                        if let (Some(w), Ok(s)) = (&mut a.wiz, std::env::var("GAMEHUB_STEP")) {
                            w.preview(&s, &a.bg, &a.set, &a.games);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(a)
    }

    /// Asks the recorder which game is running. True when that changed.
    fn ask(&mut self, save: bool) -> bool {
        self.asked = Some(std::time::Instant::now());
        let Some(n) = crate::track::playing(save) else { return false };
        // Test hook: GAMEHUB_PLAYING="name:seconds" pretends a game is running.
        let n = std::env::var("GAMEHUB_PLAYING").ok().and_then(|v| {
            let (g, s) = v.rsplit_once(':')?;
            Some((self.games.iter().find(|x| x.name == g)?.id, s.parse().ok()?))
        }).filter(|_| self.live.is_none()).or(n);
        if std::env::var_os("GAMEHUB_PLAYING").is_some() && self.live.is_some() { return false }
        let old = self.live.map(|l| l.id);
        self.live = n.map(|(id, secs)| Live { id, secs, at: std::time::Instant::now(), base: if save || old != Some(id) { secs } else { self.live.unwrap().base } });
        self.live.map(|l| l.id) != old
    }
    /// The running game, unless it is one the person hides.
    fn live_game(&self) -> Option<Game> {
        self.live.and_then(|l| self.game(l.id)).filter(|g| !g.hidden).cloned()
    }

    fn reload(&mut self) {
        self.ask(true);
        self.games = self.db.games().unwrap_or_default();
        // Not written down per game: open the folder's eye again and each game is as it was.
        for g in &mut self.games { g.hidden |= in_dirs(&self.set.hidden_dirs, &g.key) }
        self.secret = crate::library::secret_names(&self.games);
        let mut s = std::mem::take(&mut self.searches);
        s.retain(|t| !self.gives_away(t));
        self.searches = s;
        self.stats = self.db.all_stats().unwrap_or_default();
        self.week = self.db.per_day(7).unwrap_or_default();
        self.extracted = self.db.extracted();
        self.fresh = self.db.extracted_at();
        self.dash = None;
        self.cal.clear();
    }
    fn say(&mut self, t: impl Into<String>, c: Color32) {
        let t = t.into();
        if c == BAD { sound::want(Sound::Error) }
        diary(&format!("{}: {t}", if c == BAD { "PROBLEM" } else { "message" }));
        self.toast = Some((t, c, self.bg.ctx.input(|i| i.time) + 6.0));
    }
    /// Good news at the end of a job.
    fn did(&mut self, t: String) { sound::want(Sound::Done); self.say(t, GOOD) }
    fn save_set(&mut self) {
        if let Err(e) = self.set.save() {
            self.say(e, BAD);
        }
    }
    fn scan(&mut self) {
        if !self.scanning {
            self.scanning = true;
            let (s, g, x) = (self.set.clone(), self.games.clone(), self.extracted.clone());
            self.bg.run(move || Ev::Scan(scan(&s, &g, &x)));
        }
    }
    fn find_setups(&self) {
        let d = self.set.setup_dirs.clone();
        self.bg.run(move || Ev::Setups(crate::setups::list(&d)));
    }
    /// The setup list is read when one of its two pages opens; while it is open Windows
    /// reports changes. On every other page nothing looks at those folders.
    fn watch_setups(&mut self) {
        let need = matches!(self.page, Page::Extract | Page::Setups);
        if need && self.watch.is_none() {
            self.find_setups();
            let (b, d) = (self.bg.clone(), self.set.setup_dirs.clone());
            self.watch = crate::setups::watch(&self.set.setup_dirs, move || b.send(Ev::Setups(crate::setups::list(&d))));
        } else if !need {
            self.watch = None;
        }
    }
    /// Optional pictures from the "art" folder next to the program.
    fn art(&mut self, n: &'static str) -> Option<TextureHandle> {
        if let Some(t) = self.art.get(n) {
            return t.clone();
        }
        self.art.insert(n, None);
        self.bg.run(move || Ev::Art(n, crate::icons::art(n).map(|p| ready(&p))));
        None
    }
    /// The sleepy robot for empty lists.
    fn robot(&mut self, ui: &mut Ui, h: f32) {
        if let Some(t) = self.art("empty") {
            let s = t.resolution_vec2();
            ui.vertical_centered(|ui| ui.image((t.id(), vec2(h * s.x / s.y, h))));
        }
    }
    /// Writes down where the window is once it has stayed there for a second.
    /// Things move into place for a second after a page opens. After that nothing here asks for another picture.
    fn settle(&mut self, ctx: &Context) {
        self.since = if motion::is(Part::Pages) { (ctx.input(|i| i.time) - self.entered.1) as f32 } else { 9.0 };
        if self.since < fx::ENTER { ctx.request_repaint() }
    }
    /// A level the badge has not shown yet is celebrated once, when somebody is looking.
    fn level_check(&mut self, ctx: &Context, secs: i64) -> Option<(f32, i64)> {
        let (lv, t) = (fx::level(secs).0, ctx.input(|i| i.time));
        match self.level {
            Some(old) if old < lv => if self.focused || std::env::var_os("GAMEHUB_MOVE").is_some() {
                self.level = Some(lv);
                if motion::is(Part::Level) { self.level_up = Some((t, old)); sound::want(Sound::Level) }
            },
            None => self.level = Some(lv),
            _ => {}
        }
        let up = self.level_up.map(|(at, old)| ((t - at) as f32, old)).filter(|u| u.0 < fx::LEVEL_UP);
        if up.is_some() { ctx.request_repaint() } else { self.level_up = None }
        up
    }
    fn remember(&mut self, ctx: &Context, close: bool) {
        let now = Place {
            page: self.page.name().into(),
            game: match (self.page, &self.wiz) { (Page::Game(i), _) => i, (_, Some(w)) => w.game.id, _ => 0 },
            scroll: if self.page == Page::Uninstall { 0.0 } else { self.restore.unwrap_or(self.at).round() },
            sort: self.sort.name().into(),
            // Hidden games stay hidden the next time.
            show: if self.show == "hidden" { String::new() } else { self.show.clone() },
            searches: self.searches.clone(),
            dash_days: Some(self.days), dash_weeks: self.dash_weeks, cal_week: self.cal_week, level: self.level,
        };
        if now == self.place { self.moved = None; return }
        let t = ctx.input(|i| i.time);
        let since = match &self.moved { Some((p, s)) if *p == now => *s, _ => { self.moved = Some((now.clone(), t)); t } };
        if close || t - since >= 1.0 {
            now.save();
            self.place = now;
            self.moved = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(1.02 - (t - since)));
        }
    }
    /// A page's scrolling part. The first time it shows, it starts where it was left.
    fn area(&mut self, key: &'static str) -> ScrollArea {
        let a = ScrollArea::vertical().id_salt(key).auto_shrink(false);
        let Some(y) = self.restore else { return a };
        // The setup list arrives a moment later, and until then the page is too short.
        if !matches!(self.page, Page::Extract | Page::Setups) || self.setups.is_some() { self.restore = None }
        a.vertical_scroll_offset(y)
    }
    /// The name to show in the dashboard; None leaves the game out.
    fn alias<'a>(&self, name: &'a str) -> Option<&'a str> {
        if !self.secret.contains(&name.to_lowercase()) { Some(name) } else if self.set.show_hidden { Some(HIDDEN) } else { None }
    }
    /// Only hidden games have this in their name, so it isn't kept among the last searches.
    fn gives_away(&self, t: &str) -> bool {
        let q = norm(t);
        let has = |hid: bool| self.games.iter().any(|g| g.installed && g.hidden == hid && norm(&g.name).contains(&q));
        !q.is_empty() && has(true) && !has(false)
    }
    fn note_search(&mut self) {
        if self.gives_away(&self.search) { return }
        let mut p = Place { searches: std::mem::take(&mut self.searches), ..Default::default() };
        p.searched(&self.search);
        self.searches = p.searches;
    }
    fn fill_covers(&mut self) {
        let test = std::env::var_os("GAMEHUB_DATA").is_some() && std::env::var_os("GAMEHUB_FETCH").is_none();
        if self.filling || test || !(self.set.fetch_art || self.set.draw_art) { return }
        self.filling = true;
        let (b, g, s, d) = (self.bg.clone(), self.games.clone(), self.set.fetch_art, self.set.draw_art);
        std::thread::spawn(move || {
            crate::covers::fill(&g, s, d, |id, icon| b.send(Ev::Cover(id, icon)));
            b.send(Ev::CoversDone);
        });
    }
    fn game(&self, id: i64) -> Option<&Game> {
        self.games.iter().find(|g| g.id == id)
    }
    /// Steam's own total includes time from before GameHub, so the larger number counts.
    fn played(&self, g: &Game) -> i64 {
        let more = self.live.filter(|l| l.id == g.id).map_or(0, |l| l.now() - l.base);
        g.total(self.stats.get(&g.id).unwrap_or(&Stats::default()), more)
    }
    /// How long a game was played, with its time in the background in brackets.
    fn played_text(&self, g: &Game) -> String {
        match self.stats.get(&g.id).map_or(0, |s| s.away) {
            a if a >= 60 => format!("{} played ({} in background)", fmt_dur(self.played(g)), fmt_dur(a)),
            _ => format!("{} played", fmt_dur(self.played(g))),
        }
    }
    /// Everything ever played: game, seconds, sessions, average start time, seconds in the background. The same game in two
    /// folders (moved, or installed again) is one entry, and the store's hours count once.
    fn all_time(&self) -> Vec<(Game, i64, i64, Option<i64>, i64)> {
        let mut m: HashMap<String, (Game, i64, i64, i64, i64, i64, i64)> = HashMap::new();
        for g in &self.games {
            let (n, s) = (self.played(g), self.stats.get(&g.id).cloned().unwrap_or_default());
            if n == 0 { continue }
            let x = m.entry(g.name.to_lowercase()).or_insert((g.clone(), 0, 0, 0, 0, 0, 0));
            if g.installed && !x.0.installed { x.0 = g.clone() }
            if g.by_store() { x.1 = x.1.max(n) } else { x.2 += n }
            x.3 += s.sessions;
            x.6 += s.away;
            if let Some(a) = s.avg_launch { x.4 += a * s.sessions; x.5 += s.sessions }
        }
        let mut v: Vec<_> = m.into_values().map(|x| (x.0, x.1 + x.2, x.3, (x.5 > 0).then(|| x.4 / x.5), x.6)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
        v
    }
    fn last(&self, g: &Game) -> i64 {
        self.stats.get(&g.id).map_or(0, |s| s.last).max(g.last_played)
    }

    fn open(&mut self, id: i64) {
        self.page = Page::Game(id);
        self.load_view(id);
        self.want_banner(id);
    }
    /// Page title with the way back in front of it.
    fn title(&mut self, ui: &mut Ui, t: &str) {
        ui.horizontal(|ui| {
            self.back_here(ui);
            ui.label(bold(t, 24.0));
        });
    }
    fn back_here(&mut self, ui: &mut Ui) {
        let on = self.hist.iter().any(|p| self.still_there(*p));
        if back_button(ui, on) { self.want_back = true; ui.ctx().request_repaint(); }
    }
    fn still_there(&self, p: Page) -> bool {
        match p {
            Page::Game(id) => self.game(id).is_some_and(|g| g.installed),
            Page::Uninstall => false,
            Page::Gallery => self.set.clips.shown() && p != self.page,
            _ => p != self.page,
        }
    }
    fn go_back(&mut self) {
        if self.monkey.take().is_some() { return }
        if let Some(c) = &self.custom { if !c.busy() { self.custom = None } return }
        let mut to = None;
        if self.page == Page::Gallery { match self.gal.close() { Ok(true) => return, Ok(false) => {} Err(y) => to = Some(y) } }
        if let Some(v) = self.view.as_mut().filter(|v| v.backing && matches!(self.page, Page::Game(_))) {
            // The backup window closes first, unless it is copying.
            if !(v.looking && v.saves.is_some()) { v.backing = false; v.looking = false; v.saves = None; }
            return;
        }
        if let (Page::Uninstall, Some(w)) = (self.page, &mut self.wiz) {
            if w.back(&self.bg) { return }
            self.wiz = None;
        }
        while let Some(p) = self.hist.pop() {
            if self.still_there(p) {
                if let Page::Game(id) = p { self.open(id) } else { self.page = p }
                self.shown = self.page;
                // From a capture back to the place on its game's page.
                if to.is_some() { self.restore = to }
                return;
            }
        }
        if matches!(self.page, Page::Uninstall | Page::Game(_)) { self.page = Page::Library }
        self.shown = self.page;
    }
    fn want_banner(&mut self, id: i64) {
        if self.banner.0 != id {
            self.banner = (id, None);
            if let Some(a) = self.game(id).map(|g| g.app_id.clone()) {
                self.bg.run(move || Ev::Banner(id, crate::icons::banner(id, &a).map(|p| ready(&p))));
            }
        }
    }
    fn load_view(&mut self, id: i64) {
        let s = self.db.sessions(id, 50).unwrap_or_default();
        if let Some(g) = self.game(id).cloned() {
            if self.last_backup.0 != id { self.last_backup = (id, None) }
            let root = self.set.backup_dir.clone();
            if crate::steam_first::offered(&g) && !self.needs_steam.contains_key(&id) {
                let g = g.clone();
                self.bg.run(move || Ev::NeedsSteam(id, crate::steam_first::wants_steam(&g)));
            }
            self.bg.run(move || Ev::LastBackup(id, crate::saves::last_backup(&g, &root)));
        }
        self.view = Some(View {
            days: self.db.days(30, id).unwrap_or_default(),
            sessions: s.into_iter().map(|x| { let m = self.db.session_mates(x.id).unwrap_or_default(); (x, m) }).collect(),
            stats: self.db.stats(id).unwrap_or_default(), saves: None, looking: false, measuring: false, backing: false, all: false, add_to: None, mate: String::new(), mins: String::new(),
        });
    }
    fn start_wizard(&mut self, id: i64) {
        if let Some(g) = self.game(id).cloned() {
            let mut w = Wizard::new(g, &self.set);
            if self.last_backup.0 == id { w.last_backup = self.last_backup.1.clone().flatten() }
            self.wiz = Some(w);
            self.page = Page::Uninstall;
        }
    }

    fn texture(&self, n: String, p: Arc<ColorImage>) -> TextureHandle {
        self.bg.ctx.load_texture(n, p, TextureOptions::LINEAR)
    }

    fn events(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Ev::Captures(s, v) => self.gal.came(s, v),
                Ev::Custom(t, n) => self.custom_news(t, n),
                Ev::Preview(p, i) => self.gal.preview(&self.bg.ctx, p, i),
                Ev::Photo(p, i) => self.gal.photo(&self.bg.ctx, p, i),
                Ev::Scan(s) => {
                    mark("scan arrived");
                    self.scanning = false;
                    if let Err(e) = s {
                        self.say(e, BAD);
                    }
                    self.reload();
                    crate::track::reload();
                    self.fill_covers();
                    if std::mem::take(&mut self.refreshed) && self.games.iter().any(|g| g.installed && !g.hidden && g.source == "Epic" && g.steam_minutes == 0) && !crate::library::epic_has_times() {
                        self.say("No Epic hours on this PC yet. Open the Epic Games launcher once, then press Refresh again.", WARN);
                    }
                }
                Ev::Cover(id, true) => { self.icons.remove(&id); }
                Ev::Cover(id, false) => if self.banner.0 == id { self.banner.0 = 0; self.want_banner(id) },
                Ev::CoversDone => self.filling = false,
                Ev::Icon(id, p) => {
                    mark("icon");
                    self.tints.insert(id, p.as_ref().map_or(ACCENT, |p| p.1));
                    let t = p.map(|p| self.texture(format!("i{id}"), p.0));
                    self.icons.insert(id, t);
                }
                Ev::Banner(id, p) if self.banner.0 == id => self.banner.1 = p.map(|p| self.texture("banner".into(), p)),
                Ev::Banner(..) => {}
                Ev::Art(n, p) => {
                    mark(&format!("picture {n}"));
                    let t = p.map(|p| self.texture(n.into(), p));
                    self.art.insert(n, t);
                }
                Ev::Setups(v) => {
                    if !self.ex.chosen && self.ex.running.is_none() {
                        // The newest download that has not been extracted yet.
                        self.ex.source = v.iter().find(|s| s.extractable() && !in_dirs(&self.set.hidden_dirs, &np(&s.path)) && !matches!(crate::setups::status(s, &self.games, &self.extracted), Status::Installed(_))).map(|s| s.path.to_string_lossy().into_owned()).unwrap_or_default();
                    }
                    if self.picked_setup.as_ref().is_some_and(|p| !v.iter().any(|s| s.path == *p)) {
                        self.picked_setup = None;
                    }
                    self.setups = Some(v);
                }
                Ev::SetupSize(p, n) => { self.sizes.insert(p, n); }
                Ev::SetupGone(n, r) => {
                    self.deleting = None;
                    match r {
                        Ok(_) => self.did(format!("{n} is {}.", if self.set.to_recycle { "in the Recycle Bin" } else { "deleted" })),
                        Err(e) => self.say(format!("{n}: {e}"), BAD),
                    }
                    self.find_setups();
                }
                Ev::Saves(id, h) => {
                    if let (Page::Game(x), Some(v)) = (self.page, &mut self.view) {
                        if x == id {
                            v.looking = false;
                            v.saves = Some(h.into_iter().map(|h| (h.grade > Grade::SettingsOnly, h)).collect());
                        }
                    }
                }
                Ev::Size(id, n) => {
                    let _ = self.db.set_size(id, n);
                    self.reload();
                    if let Some(v) = &mut self.view { v.measuring = false }
                }
                Ev::NeedsSteam(id, v) => { self.needs_steam.insert(id, v); }
                Ev::Launch(turn, t, c, more) => if turn == self.turn.load(Ordering::SeqCst) {
                    if !more { self.waiting = None }
                    self.say(t, c);
                    // Stays up until the game starts.
                    if let (true, Some(x)) = (more, &mut self.toast) { x.2 += 600.0 }
                },
                Ev::LastBackup(id, t) => if self.last_backup.0 == id { self.last_backup.1 = Some(t) },
                Ev::BackedUp(r) => {
                    if let Some(v) = &mut self.view {
                        v.looking = false;
                        v.saves = None;
                        v.backing = false;
                    }
                    if let Page::Game(id) = self.page {
                        if let Some(g) = self.game(id).cloned() {
                            let root = self.set.backup_dir.clone();
                            self.bg.run(move || Ev::LastBackup(id, crate::saves::last_backup(&g, &root)));
                        }
                    }
                    match r {
                        Ok(t) => self.did(t),
                        Err(t) => self.say(t, BAD),
                    }
                }
                Ev::Extract(m) => match m {
                    Msg::Log(l) => { diary(&format!("extract: {l}")); self.ex.log.push(l) }
                    Msg::Progress(n, p) => self.ex.progress = Some((n, p)),
                    Msg::Done(r) => {
                        self.ex.running = None;
                        self.ex.progress = None;
                        diary(&match &r { Ok(p) => format!("extract: finished in {}", p.display()), Err(Fail::WrongPassword(n)) => format!("extract: wrong or missing password for {n}"), Err(Fail::Cancelled) => "extract: cancelled".into(), Err(Fail::Other(e)) => format!("PROBLEM: extract: {e}") });
                        if let Ok(p) = &r {
                            let _ = self.db.add_extracted(self.ex.source.trim(), &p.to_string_lossy());
                            self.extracted = self.db.extracted();
                            self.fresh = self.db.extracted_at();
                            self.ex.chosen = true;
                            if self.set.extract_open_done {
                                let _ = shell_open(&p.to_string_lossy(), "", "");
                            }
                            self.scan();
                        }
                        match &r { Ok(_) => sound::want(Sound::Unpacked), Err(Fail::Cancelled) => {} Err(_) => sound::want(Sound::Error) }
                        self.ex.end = Some(r);
                    }
                },
                Ev::SaveDb(r) => {
                    self.db_busy = false;
                    match r {
                        Ok(n) => self.did(format!("Save locations updated: {n} games.")),
                        Err(e) => self.say(e, BAD),
                    }
                }
                Ev::Update(r) => {
                    self.checking = false;
                    let asked = std::mem::take(&mut self.ask_update);
                    match r {
                        Ok(None) => if asked { self.say("You have the newest version.", GOOD) },
                        Ok(Some(v)) => { diary(&format!("updated to {v}, used from the next start")); self.got = Some(v.clone()); self.updated = Some(v); }
                        // Being offline is normal, so without a press of the button this is only written down.
                        Err(e) => { diary(&format!("update check: {e}")); if asked { self.say(e, BAD) } }
                    }
                }
                Ev::Picked(p, x) => self.picked(p, x),
                Ev::Wiz(e) => {
                    if let Some(w) = &mut self.wiz {
                        w.event(e, &self.db);
                    }
                }
            }
        }
    }

    fn picked(&mut self, p: Pick, x: PathBuf) {
        let t = x.to_string_lossy().into_owned();
        let add = |v: &mut Vec<String>| if !v.iter().any(|y| norm_path(y) == norm_path(&t)) { v.push(t.clone()) };
        match p {
            Pick::Cover(id) => { if self.custom.as_ref().is_some_and(|c| c.id == id) { self.custom_file(x) } return }
            Pick::Source => { self.choose_source(&x); return }
            Pick::Export(a, n) => { self.export(a, n, &x); return }
            Pick::Dest => self.set.extract_dest = t,
            Pick::GameDir => { add(&mut self.set.game_dirs); self.scan(); }
            Pick::SetupDir => { add(&mut self.set.setup_dirs); self.watch = None; }
            Pick::BackupDir => self.set.backup_dir = t,
            Pick::ClipDir => { self.set.clips.dir = t; self.save_set(); crate::track::reload(); return }
            Pick::GameSetup(id) | Pick::GameSaves(id) => {
                let col = if matches!(p, Pick::GameSetup(_)) { "setup_dir" } else { "save_dir" };
                if let Err(e) = self.db.set_text(id, col, &t) {
                    self.say(e, BAD);
                }
                self.reload();
                if let (Some(w), Some(g)) = (&mut self.wiz, self.games.iter().find(|g| g.id == id)) {
                    w.game = g.clone();
                    if col == "save_dir" {
                        w.find_saves(&self.bg);
                    }
                }
                if col == "save_dir" && self.page == Page::Game(id) {
                    self.find_saves(id);
                }
                return;
            }
        }
        self.save_set();
    }

    fn choose_source(&mut self, p: &Path) {
        self.ex.source = crate::setups::first_part(p).to_string_lossy().into_owned();
        self.ex.chosen = true;
        self.ex.end = None;
        self.ex.log.clear();
    }

    fn find_saves(&mut self, id: i64) {
        let Some(g) = self.game(id).cloned() else { return };
        if let Some(v) = &mut self.view {
            v.looking = true;
            v.saves = None;
        }
        self.bg.run(move || Ev::Saves(id, crate::saves::find(&g)));
    }

    fn icon(&mut self, id: i64, exe: &str) -> Option<TextureHandle> {
        if let Some(t) = self.icons.get(&id) {
            return t.clone();
        }
        self.icons.insert(id, None);
        let _ = self.icon_tx.send((id, exe.to_string()));
        None
    }

    fn paint_icon(&mut self, ui: &Ui, r: Rect, g: &Game) {
        match self.icon(g.id, &g.exe) {
            Some(t) => { ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE); }
            None => {
                ui.painter().rect_filled(r, 12.0, HOVER);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, g.name.chars().next().unwrap_or('?').to_uppercase(), FontId::proportional(r.height() * 0.5), DIM);
            }
        }
    }

    /// Play was clicked in this box: light runs out from the button.
    fn sweep_from(&mut self, g: &Game, id: Id, r: Rect, from: Pos2) {
        if motion::is(Part::Play) && self.waiting != Some(g.id) { self.swept = Some((id, from - r.min, self.bg.ctx.input(|i| i.time))); self.bg.ctx.request_repaint() }
    }
    /// The button's place and the seconds since, while that light is on its way.
    fn sweeping(&self, ui: &Ui, id: Id, r: Rect) -> Option<(Pos2, f32)> {
        let (_, at, t) = self.swept.filter(|s| s.0 == id)?;
        Some((r.min + at, (ui.input(|i| i.time) - t) as f32)).filter(|s| s.1 < motion::SWEEP)
    }
    /// The game's icon, bent where the light passes.
    fn swept_icon(&mut self, ui: &Ui, q: Rect, r: Rect, g: &Game, s: Option<(Pos2, f32)>) {
        match (s, self.icon(g.id, &g.exe)) {
            (Some((from, u)), Some(t)) => motion::bent(ui.painter(), t.id(), q, r, from, u),
            _ => self.paint_icon(ui, q, g),
        }
    }

    fn play(&mut self, g: &Game) {
        use crate::steam_first as steam;
        if self.waiting == Some(g.id) { return }
        sound::want(Sound::Play);
        let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        self.waiting = None;
        if !steam::offered(g) || g.steam_first == steam::NEVER || steam::state() == steam::State::Ready {
            let (t, c) = start(g);
            return self.say(t, c);
        }
        // Looking through the game's files and waiting for Steam both take a moment. The game is
        // started from there too, so it also works while this window is minimized.
        self.waiting = Some(g.id);
        let (b, g, now) = (self.bg.clone(), g.clone(), self.turn.clone());
        std::thread::spawn(move || {
            let mine = || now.load(Ordering::SeqCst) == turn;
            if g.steam_first == steam::ALWAYS || steam::wants_steam(&g) {
                if !mine() { return }
                b.send(Ev::Launch(turn, format!("Starting Steam first. {} opens when it's ready.", g.name), WARM, true));
                match steam::get_ready(mine) {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(e) => return b.send(Ev::Launch(turn, e, BAD, false)),
                }
            }
            if !mine() { return }
            let (t, c) = start(&g);
            b.send(Ev::Launch(turn, t, c, false));
        });
    }

    /// Artwork strip with the game's name; `full` adds the eye and the folder button. Without artwork it is lit in the icon's colour.
    fn hero(&mut self, ui: &mut Ui, g: &Game, h: f32, small: &str, line: &str, full: bool) -> Hero {
        self.want_banner(g.id);
        let live = self.live.filter(|l| l.id == g.id);
        let t = if live.is_some() { fx::clock(ui.ctx(), Part::Live) } else { 0.0 };
        // Its light is taken from the icon, which the artwork would otherwise never load.
        if live.is_some() { self.icon(g.id, &g.exe); }
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        if full {
            self.strip = r.size();
            resp.context_menu(|ui| {
                if ui.button("Customize…").clicked() { self.customize(g.id, customize::Side::Wide); ui.close(); }
                if crate::covers::wide_file(g.id).is_file() && ui.button("Remove this picture").clicked() {
                    crate::covers::remove(g.id);
                    self.banner = (0, None);
                    ui.close();
                }
            });
        }
        let col = self.tints.get(&g.id).copied().unwrap_or(ACCENT);
        let box_id = Id::unique(("hero", g.id));
        let sweep = self.sweeping(ui, box_id, r);
        ui.painter().rect_filled(r, 20.0, PANEL);
        let own = self.banner.1.clone().filter(|_| self.banner.0 == g.id);
        let art = own.clone().or_else(|| self.art("banner"));
        let p = ui.painter().with_clip_rect(r.shrink(1.0).intersect(ui.clip_rect()));
        if let Some(t) = &art {
            // Fill the strip and crop, never stretch.
            let s = t.resolution_vec2();
            let (ra, rb) = (s.x / s.y, r.width() / r.height());
            let (u, v) = if ra > rb { (rb / ra, 1.0) } else { (1.0, ra / rb) };
            // On the game's own page its picture comes together from dots.
            let age = if full && own.is_some() && motion::is(Part::Pages) { motion::opened(ui.ctx(), box_id.with(t.id())) } else { 9.0 };
            motion::picture(ui, box_id, r.shrink(0.75), t.id(), Rect::from_center_size(pos2(0.5, 0.5), vec2(u, v)), age, motion::is(Part::Banner));
            let ink = Color32::from_rgba_unmultiplied(10, 12, 26, 235);
            // Darkens left to right so text stays readable on artwork.
            // It reaches a hair further than the picture, whose soft edge would shine through otherwise.
            let q = r.shrink(0.4);
            fx::stripes(ui.painter(), q, 19.6, 0.0, &[(q.left(), ink), (q.left() + 19.0, ink), (r.left() + r.width() * 0.75, Color32::TRANSPARENT)]);
        }
        if own.is_none() {
            // The room picture steps back, so the game's icon is what you see.
            ui.painter().rect_filled(r.shrink(0.5), 19.5, Color32::from_rgba_unmultiplied(8, 10, 24, 178));
            glow(&p, pos2(r.right() - 190.0, r.center().y), 200.0, col.gamma_multiply(0.42));
            self.swept_icon(ui, Rect::from_center_size(pos2(r.right() - 190.0, r.center().y), Vec2::splat(h * 0.64)), r, g, sweep);
        }
        if live.is_some() { fx::ink(ui.painter(), r.shrink(0.4), 19.6, h * 0.48, col, t) }
        ui.painter().rect_stroke(r, 20.0, Stroke::new(1.0, if live.is_some() { col.gamma_multiply(0.7) } else { LINE }), StrokeKind::Inside);
        if let Some((from, u)) = sweep { motion::sweep(&p, r.shrink(1.0), 19.0, from, u, col) }
        if self.waiting == Some(g.id) { motion::beam(ui.painter(), r, 20.0) }
        let mut hit = Hero::default();
        let mut from = r.center();
        {
            // A child that floats on the strip, so what follows still starts below it.
            let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(28.0, 20.0))));
            let ui = &mut c;
            ui.set_max_width(r.width() * 0.6);
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(RichText::new(small).color(WARM).size(13.5));
            ui.allocate_ui_with_layout(vec2(ui.available_width(), if full { 38.0 } else { 34.0 }), Layout::left_to_right(Align::Center), |ui| {
                if full { hit.eye = eye_button(ui, g.hidden, if g.hidden { "Show in library" } else { "Hide from library" }); }
                ui.add(Label::new(bold(&g.name, 30.0)).truncate());
            });
            ui.label(dim(line));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                match live {
                    Some(l) => playing_pill(ui, col, l.now(), t),
                    None => (hit.play, from) = play_button(ui),
                }
                if full { hit.folder = folder_button(ui); }
            });
        }
        if full && customize_button(ui, r) { self.customize(g.id, customize::Side::Icon) }
        if hit.play { self.sweep_from(g, box_id, r, from) }
        hit.open = resp.clicked() && !hit.play;
        hit
    }

    fn library(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.back_here(ui);
            ui.label(bold("Library", 24.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if motion::morph(ui, !self.scanning, "refresh", if self.scanning { "Refreshing…" } else { "Refresh" }).on_hover_text("Looks for new and removed games once").clicked() {
                    self.refreshed = true;
                    self.scan();
                }
                if self.scanning { motion::orb(ui, Orb::Look) }
                let n = |f: &dyn Fn(&&Game) -> bool| self.games.iter().filter(|g| g.installed).filter(f).count();
                let all = n(&|g| !g.hidden);
                let hid = n(&|g| g.hidden);
                let mut stores: Vec<&str> = self.games.iter().filter(|g| g.installed && !g.hidden).map(crate::library::runs_from).collect();
                stores.sort();
                stores.dedup();
                let label = |s: &str, c: usize| match s { "" => format!("All games ({c})"), "hidden" => format!("Hidden ({c})"), "EXE" => format!("Runs from EXE ({c})"), s => format!("{s} ({c})") };
                let mut opts: Vec<(String, usize)> = vec![(String::new(), all)];
                opts.extend(stores.iter().map(|s| (s.to_string(), n(&|g| !g.hidden && crate::library::runs_from(g) == *s))));
                if hid > 0 { opts.push(("hidden".into(), hid)) }
                if !opts.iter().any(|o| o.0 == self.show) { self.show.clear() }
                let now = opts.iter().find(|o| o.0 == self.show).map(|o| label(&o.0, o.1)).unwrap_or_default();
                ComboBox::from_id_salt("sort").width(130.0).selected_text(match self.sort { Sort::Name => "Name", Sort::Recent => "Last played", Sort::Played => "Most played" }).show_ui(ui, |ui| {
                    let age = motion::unfold(ui, "sort-menu");
                    for (i, (s, t)) in [(Sort::Name, "Name"), (Sort::Recent, "Last played"), (Sort::Played, "Most played")].into_iter().enumerate() {
                        motion::cascade(ui, age, i, |ui| ui.selectable_value(&mut self.sort, s, t));
                    }
                });
                ui.label(dim("Sort by"));
                if self.show == "hidden" {
                    // Only the stores that have hidden games, and only while those are shown.
                    let v = hidden_stores(&self.games);
                    if !v.iter().any(|x| x.0 == self.show_hid) { self.show_hid.clear() }
                    let label = |s: &str, c: usize| match s { "" => format!("Every platform ({c})"), s => label(s, c) };
                    ComboBox::from_id_salt("show-hidden").width(150.0).selected_text(v.iter().find(|x| x.0 == self.show_hid).map(|x| label(x.0, x.1)).unwrap_or_default()).show_ui(ui, |ui| {
                        let age = motion::unfold(ui, "show-hidden-menu");
                        for (i, (s, c)) in v.iter().enumerate() { motion::cascade(ui, age, i, |ui| ui.selectable_value(&mut self.show_hid, s.to_string(), label(s, *c))); }
                    });
                } else { self.show_hid.clear() }
                ComboBox::from_id_salt("show").width(150.0).selected_text(now).show_ui(ui, |ui| {
                    let age = motion::unfold(ui, "show-menu");
                    for (i, (s, c)) in opts.iter().enumerate() {
                        if s == "hidden" { ui.separator(); }
                        motion::cascade(ui, age, i, |ui| ui.selectable_value(&mut self.show, s.clone(), label(s, *c)));
                    }
                });
                ui.label(dim("Show"));
                let id = Id::unique("search-box");
                let w = motion::widen(ui.ctx(), "search-width", !self.search.is_empty() || ui.memory(|m| m.has_focus(id)), 120.0, 190.0).min(ui.available_width().max(120.0) - 20.0);
                let r = field(ui, TextEdit::singleline(&mut self.search).id(id).hint_text("Search").desired_width(w).margin(vec2(10.0, 7.0)));
                self.recent_searches(ui, &r);
            });
        });
        let q = norm(&self.search);
        let mut v: Vec<Game> = self.games.iter().filter(|g| g.installed && (self.show.is_empty() || self.show == "hidden" && (self.show_hid.is_empty() || crate::library::runs_from(g) == self.show_hid) || crate::library::runs_from(g) == self.show) && if g.hidden && self.show != "hidden" { crate::library::finds_hidden(&q, &g.name) } else { g.hidden == (self.show == "hidden") && (norm(&g.name).contains(&q) || norm(&g.studio).contains(&q)) }).cloned().collect();
        match self.sort {
            Sort::Name => {}
            Sort::Recent => v.sort_by_key(|g| -self.last(g)),
            Sort::Played => v.sort_by_key(|g| -self.played(g)),
        }
        ui.add_space(8.0);
        if v.is_empty() {
            ui.add_space(24.0);
            self.robot(ui, 260.0);
            ui.vertical_centered(|ui| {
                ui.label(if self.scanning { "Looking for your games…" } else if self.search.is_empty() { "No games found here. Add your game folders in Settings." } else { "No game matches that search." });
            });
            return;
        }
        // The game being played, or else pick up where you left off.
        if let Some(g) = self.live_game().filter(|_| q.is_empty()) {
            let line = format!("{} in total", self.played_text(&g));
            ui.allocate_ui(vec2(ui.available_width() - 14.0, 168.0), |ui| {
                if self.hero(ui, &g, 168.0, "You're in the game", &line, false).open { self.open(g.id) }
            });
            ui.add_space(6.0);
        } else if q.is_empty() && self.show.is_empty() {
            if let Some(g) = v.iter().filter(|g| self.last(g) > 0).max_by_key(|g| self.last(g)).cloned() {
                let line = format!("{}  ·  last on {}", self.played_text(&g), fmt_date(self.last(&g)));
                ui.allocate_ui(vec2(ui.available_width() - 14.0, 168.0), |ui| {
                    let h = self.hero(ui, &g, 168.0, "Jump back in", &line, false);
                    if h.play { self.play(&g) }
                    if h.open { self.open(g.id) }
                });
                ui.add_space(6.0);
            }
        }
        let gap = 18.0;
        let w = ui.available_width() - 14.0;
        let cols = ((w + gap) / (164.0 + gap)).floor().max(1.0) as usize;
        let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
        let mut go = None;
        let pitch = 196.0 + gap;
        // A new order: every tile starts from where it was and glides to its new place.
        let clock = ui.input(|i| i.time);
        let cell = |i: usize| vec2((i % cols) as f32 * (cw + gap), (i / cols) as f32 * pitch);
        let glide = |from: Vec2, to: Vec2, gone: f32| to + (from - to) * (1.0 - fx::ease(gone / 0.45));
        if self.order.len() != v.len() || self.order.iter().zip(&v).any(|(a, b)| *a != b.id) {
            let old = std::mem::replace(&mut self.order, v.iter().map(|g| g.id).collect());
            let gone = (clock - self.glide.0) as f32;
            let was = old.iter().enumerate().map(|(i, id)| (*id, self.glide.1.get(id).map_or(cell(i), |f| glide(*f, cell(i), gone)))).collect();
            self.glide = if motion::is(Part::Pages) && self.since >= fx::ENTER && !old.is_empty() { (clock, was) } else { (-9.0, HashMap::new()) };
        }
        let gone = (clock - self.glide.0) as f32;
        if gone < 0.9 { ui.ctx().request_repaint() } else if !self.glide.1.is_empty() { self.glide.1.clear() }
        let out = self.area("library").show(ui, |ui| {
            let scrolling = fx::auto_scroll(ui);
            if q.is_empty() && self.show.is_empty() { self.fresh_row(ui, w, scrolling) }
            // Only the visible rows are drawn, and only their icons are loaded.
            let n = v.len().div_ceil(cols);
            let (all, _) = ui.allocate_exact_size(vec2(w, n as f32 * pitch - gap), Sense::hover());
            let clip = ui.clip_rect();
            let first = (((clip.top() - all.top()) / pitch).floor().max(0.0) as usize).min(n);
            let last = (((clip.bottom() - all.top()) / pitch).ceil().max(0.0) as usize).min(n);
            let mut ui = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(all.left(), all.top() + first as f32 * pitch), all.max)));
            ui.skip_ahead_auto_ids(first);
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            // The icons pop in one after the other; the words are there from the start.
            let since = self.since;
            let pop = |r: usize, c: usize| if since >= fx::ENTER { 1.0 } else { 0.35 + 0.65 * fx::spring(since - 0.018 * (((r - first) * cols + c) as f32).min(22.0)) };
            for r in first..last {
                ui.horizontal(|ui| {
                    for (c, g) in v.iter().skip(r * cols).take(cols).enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(vec2(cw, 196.0), Sense::click());
                        let resp = resp.on_hover_text(&g.name).on_hover_cursor(CursorIcon::PointingHand);
                        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &g.name));
                        // The icon grows and its light warms up; the tile itself stays put, so nothing is cut off.
                        let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                        let col = self.tints.get(&g.id).copied().unwrap_or(ACCENT);
                        let (mut rect, mut grow) = (rect, pop(r, c));
                        if gone < 0.9 {
                            let to = cell(r * cols + c);
                            match self.glide.1.get(&g.id) {
                                // One that comes from far away does not have to cross the whole list.
                                Some(f) => rect = rect.translate(glide(vec2(f.x, f.y.clamp(to.y - 460.0, to.y + 460.0)), to, gone) - to),
                                None => grow = 0.35 + 0.65 * fx::spring(gone - 0.08),
                            }
                        }
                        ui.painter().rect_filled(rect, 16.0, PANEL.lerp_to_gamma(CARD, hot));
                        let p = ui.painter().with_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
                        // The icon leans towards the mouse, and its light goes with it.
                        let lean = if hot > 0.0 && motion::is(Part::Mouse) { ui.input(|i| i.pointer.latest_pos()).map_or(Vec2::ZERO, |m| ((m - rect.center()) / (rect.size() * 0.5)).clamp(Vec2::splat(-1.0), Vec2::splat(1.0)) * hot) } else { Vec2::ZERO };
                        glow(&p, pos2(rect.center().x, rect.top() + 56.0) + lean * vec2(30.0, 22.0), 88.0, col.gamma_multiply(0.26 + 0.26 * hot));
                        if motion::is(Part::Mouse) {
                            let s = ui.ctx().animate_bool_with_time(resp.id.with("shine"), resp.hovered(), 0.55);
                            if resp.hovered() { fx::shine(&p, rect.shrink(1.0), 15.0, s, 0.3) }
                        }
                        ui.painter().rect_stroke(rect, 16.0, Stroke::new(1.0 + 0.5 * hot, LINE.lerp_to_gamma(col, 0.75 * hot)), StrokeKind::Inside);
                        let sweep = self.sweeping(ui, resp.id, rect);
                        self.swept_icon(ui, Rect::from_center_size(pos2(rect.center().x, rect.top() + 56.0) + lean * 4.0, Vec2::splat((72.0 + 8.0 * hot) * grow)), rect, g, sweep);
                        if let Some((from, u)) = sweep { motion::sweep(&p, rect.shrink(1.0), 15.0, from, u, col) }
                        if self.waiting == Some(g.id) { motion::beam(ui.painter(), rect, 16.0) }
                        let fade = if g.hidden { DIM } else { TEXT };
                        let line = |y: f32, t: String, f: FontId, c: Color32| {
                            let mut j = text::LayoutJob::simple_singleline(t, f, c);
                            j.wrap = text::TextWrapping::truncate_at_width(cw - 20.0);
                            let gl = ui.painter().layout_job(j);
                            ui.painter().galley(pos2(rect.center().x - gl.size().x / 2.0, rect.top() + y), gl, c);
                        };
                        line(102.0, g.name.clone(), FontId::new(14.5, FontFamily::Name("bold".into())), fade);
                        let s = crate::library::runs_from(g);
                        if g.studio.len() > 1 { line(123.0, g.studio.clone(), FontId::proportional(12.5), Color32::from_rgb(196, 190, 222)); }
                        let ver = crate::version::label(&g.version);
                        line(143.0, format!("{s}{}", if ver.is_empty() { String::new() } else { format!("  ·  {ver}") }), FontId::proportional(12.5), source_color(s));
                        let p = self.played(g);
                        let st = self.stats.get(&g.id).and_then(|s| s.avg_launch).map(|m| format!("  ·  starts in {}", fmt_ms(m))).unwrap_or_default();
                        line(163.0, if p > 0 { format!("{}{st}", fmt_dur(p)) } else { "Not played yet".into() }, FontId::proportional(12.5), if p > 0 { WARM } else { DIM });
                        if corner_play(ui, rect, resp.id.with("play"), hot) {
                            if !scrolling { self.note_search(); self.sweep_from(g, resp.id, rect, rect.min + vec2(22.0, 20.0)); self.play(g) }
                        } else if resp.clicked() && !scrolling {
                            go = Some(g.id);
                        }
                    }
                });
            }
        });
        self.at = out.state.clamped_offset().y;
        if let Some(id) = go {
            self.note_search();
            self.open(id);
        }
    }

    /// The last five searches, under the search box while it is in use.
    fn recent_searches(&mut self, ui: &Ui, r: &Response) {
        if r.clicked() || r.gained_focus() { self.search_open = true }
        if r.changed() { self.search_open = false }
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) { self.note_search(); self.search_open = false }
        if !self.search_open || self.searches.is_empty() { return }
        let a = Area::new(Id::unique("searches")).fixed_pos(r.rect.left_bottom() + vec2(0.0, 6.0)).order(Order::Foreground).show(ui.ctx(), |ui| {
            Frame::new().fill(PANEL).stroke(Stroke::new(1.0, HOVER)).corner_radius(12.0).inner_margin(6.0).show(ui, |ui| {
                let w = r.rect.width() - 12.0;
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut pick = None;
                let age = motion::unfold(ui, "recent-searches");
                for (i, t) in self.searches.iter().enumerate() { motion::cascade(ui, age, i, |ui| {
                    let (q, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
                    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, t));
                    if resp.hovered() || resp.has_focus() { ui.painter().rect_filled(q, 8.0, HOVER); }
                    // A small clock, then the words.
                    let c = pos2(q.left() + 16.0, q.center().y);
                    ui.painter().circle_stroke(c, 6.0, Stroke::new(1.3, DIM));
                    ui.painter().line_segment([c, c - vec2(0.0, 3.5)], Stroke::new(1.3, DIM));
                    ui.painter().line_segment([c, c + vec2(2.8, 0.0)], Stroke::new(1.3, DIM));
                    let mut j = text::LayoutJob::simple_singleline(t.clone(), FontId::proportional(14.0), TEXT);
                    j.wrap = text::TextWrapping::truncate_at_width(w - 40.0);
                    let g = ui.painter().layout_job(j);
                    ui.painter().galley(pos2(q.left() + 32.0, q.center().y - g.size().y / 2.0), g, TEXT);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { pick = Some(t.clone()) }
                }) }
                if ui.add(Button::new(dim("Clear")).frame(false)).clicked() { self.searches.clear(); self.search_open = false }
                pick
            }).inner
        });
        if let Some(t) = a.inner {
            self.search = t;
            self.note_search();
            self.search_open = false;
        }
        let away = ui.input(|i| i.key_pressed(Key::Escape) || (i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !r.rect.contains(p) && !a.response.rect.contains(p))));
        if away { self.search_open = false }
    }

    /// Games that came out of Extract & Merge in the last day.
    fn fresh_row(&mut self, ui: &mut Ui, w: f32, scrolling: bool) {
        let t = now();
        let mut v: Vec<(i64, Game)> = self.fresh.iter().filter(|(_, at)| t - **at < 86400).filter_map(|(d, at)| {
            self.games.iter().find(|g| g.installed && !g.hidden && (is_inside(&g.key, d) || is_inside(d, &g.key))).map(|g| (*at, g.clone()))
        }).collect();
        v.sort_by_key(|x| -x.0);
        v.dedup_by_key(|x| x.1.id);
        if v.is_empty() { return }
        fx::heading(ui, fx::CYAN, "Freshly installed");
        let n = ((w + 14.0) / 274.0).floor().max(1.0) as usize;
        let cw = ((w - 14.0 * (n as f32 - 1.0)) / n as f32).min(420.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            for (at, g) in v.into_iter().take(n) {
                let (r, resp) = ui.allocate_exact_size(vec2(cw, 84.0), Sense::click());
                let resp = resp.on_hover_text(&g.name).on_hover_cursor(CursorIcon::PointingHand);
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &g.name));
                let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                let col = self.tints.get(&g.id).copied().unwrap_or(ACCENT);
                ui.painter().rect_filled(r, 16.0, PANEL.lerp_to_gamma(CARD, hot));
                let p = ui.painter().with_clip_rect(r.shrink(1.0).intersect(ui.clip_rect()));
                glow(&p, pos2(r.left() + 84.0, r.center().y), 90.0, col.gamma_multiply(0.3 + 0.2 * hot));
                ui.painter().rect_stroke(r, 16.0, Stroke::new(1.2, fx::CYAN.gamma_multiply(0.45 + 0.4 * hot)), StrokeKind::Inside);
                let sweep = self.sweeping(ui, resp.id, r);
                self.swept_icon(ui, Rect::from_center_size(pos2(r.left() + 84.0, r.center().y), Vec2::splat(56.0)), r, &g, sweep);
                if let Some((from, u)) = sweep { motion::sweep(&p, r.shrink(1.0), 15.0, from, u, col) }
                if self.waiting == Some(g.id) { motion::beam(ui.painter(), r, 16.0) }
                let line = |y: f32, t: String, f: FontId, c: Color32| {
                    let mut j = text::LayoutJob::simple_singleline(t, f, c);
                    j.wrap = text::TextWrapping::truncate_at_width(cw - 142.0);
                    let gl = ui.painter().layout_job(j);
                    ui.painter().galley(pos2(r.left() + 126.0, r.top() + y), gl, c);
                };
                line(21.0, g.name.clone(), FontId::new(16.0, FontFamily::Name("bold".into())), TEXT);
                let ago = match (t - at) / 60 { m if m < 1 => "just now".into(), m if m < 60 => format!("{m} min ago"), m => format!("{} h ago", m / 60) };
                line(45.0, format!("Installed {ago}"), FontId::proportional(13.0), fx::CYAN);
                let play = corner_play(ui, r, resp.id.with("play"), hot);
                if scrolling { continue }
                if play { self.sweep_from(&g, resp.id, r, r.min + vec2(22.0, 20.0)); self.play(&g) } else if resp.clicked() { self.open(g.id) }
            }
        });
        ui.add_space(6.0);
        fx::heading(ui, ACCENT, match self.sort { Sort::Name => "All games by name", Sort::Recent => "Last played", Sort::Played => "Most played" });
        ui.add_space(4.0);
    }

    fn game_page(&mut self, ui: &mut Ui, id: i64) {
        let Some(g) = self.game(id).cloned() else { self.page = Page::Library; return };
        if !g.installed { self.page = Page::Library; return }
        ui.horizontal(|ui| self.back_here(ui));
        let page = ui.available_height();
        let out = self.area("game").show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            let top = ui.cursor().top();
            let src = crate::library::runs_from(&g);
            let l = self.last(&g);
            let line = if l > 0 { format!("{}  ·  last on {}", self.played_text(&g), fmt_date(l)) } else { "Not played yet".into() };
            let mut small = vec![];
            if g.studio.len() > 1 { small.push(g.studio.clone()) }
            small.push(if src == "EXE" { "runs from its EXE".into() } else { format!("runs from {src}") });
            let ver = crate::version::label(&g.version);
            if !ver.is_empty() { small.push(ver) }
            if g.hidden { small.push("hidden".into()) }
            let hit = self.hero(ui, &g, 206.0, &small.join("  ·  "), &line, true);
            if hit.play { self.play(&g) }
            if hit.folder { let _ = shell_open(&g.install_dir, "", ""); }
            if hit.eye {
                if in_dirs(&self.set.hidden_dirs, &g.key) { self.say("Hidden together with its folder. The eye beside that folder in Settings shows it again.", WARN) }
                else { let _ = self.db.set_hidden(id, !g.hidden); self.reload(); crate::track::reload(); }
            }
            let Some(mut v) = self.view.take() else { return };
            // What is left of the window is shared out, so the page always reaches the bottom.
            let gap = ui.spacing().item_spacing.y;
            // With captures below, the cards end a little earlier, so the first row looks in from the bottom.
            let caps = self.captures_of(&g);
            let left = page - (ui.cursor().top() - top) - 4.0 - caps;
            let (w, big) = (ui.available_width(), 104.0);
            let mut go = 0;
            if w > 760.0 {
                let side = (w * 0.32).clamp(330.0, 480.0);
                ui.horizontal_top(|ui| {
                    let gx = ui.spacing().item_spacing.x;
                    ui.allocate_ui_with_layout(vec2(w - side - gx, 0.0), Layout::top_down(Align::Min), |ui| {
                        self.sessions_card(ui, id, &mut v, left - big - gap);
                        go = self.actions(ui, big);
                    });
                    ui.allocate_ui_with_layout(vec2(side, 0.0), Layout::top_down(Align::Min), |ui| self.facts(ui, &g, &mut v, left));
                });
            } else {
                go = self.actions(ui, big);
                self.facts(ui, &g, &mut v, 0.0);
                self.sessions_card(ui, id, &mut v, 0.0);
            }
            if caps > 0.0 { self.captures_card(ui) }
            if go == 1 { v.backing = true }
            self.save_box(ui, &g, &mut v);
            self.view = Some(v);
            match go {
                1 => self.find_saves(id),
                2 => self.start_wizard(id),
                _ => {}
            }
        });
        self.at = out.state.clamped_offset().y;
    }

    /// The two things you do with a whole game. 1: back up saves, 2: uninstall.
    fn actions(&self, ui: &mut Ui, h: f32) -> u8 {
        let last = if self.set.backup_dir.is_empty() { "Choose a backup folder in Settings first".into() } else {
            match &self.last_backup.1 { None => String::new(), Some(None) => "Not backed up yet".into(), Some(Some(t)) => format!("Last: {t}") }
        };
        let mut go = 0;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            if big_button(ui, w, h, Glyph::Disk, "Back up saves", &last, fx::CYAN) { go = 1 }
            if big_button(ui, w, h, Glyph::Bin, "Uninstall", "You choose what gets deleted", BAD) { go = 2 }
        });
        go
    }

    fn sessions_card(&mut self, ui: &mut Ui, id: i64, v: &mut View, tall: f32) {
        card(ui, |ui| {
            // 38: the card's own margins and edge.
            let tall = (tall - 38.0).max(0.0);
            ui.set_min_height(tall);
            if v.sessions.is_empty() {
                ui.label(bold("No sessions yet", 17.0));
                let h = (tall - 60.0).clamp(150.0, 300.0);
                ui.add_space(((tall - h - 40.0) / 2.0).max(0.0));
                self.robot(ui, h);
                return;
            }
            ui.label(bold("Last 30 days", 17.0));
            if let Some(ts) = day_chart(ui, &v.days, 170.0, self.since) { self.open_day((ts + utc_offset()) / 86400, false) }
            ui.add_space(4.0);
            ui.label(bold("Sessions", 17.0));
            let mut again = false;
            let fit = (((tall - 270.0) / 30.0) as usize).max(4);
            let more = v.sessions.len() > fit;
            for (s, m) in v.sessions.iter().take(if v.all { usize::MAX } else { fit }) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let w = (ui.available_width() - 90.0) / 100.0;
                    cell(ui, w * 33.0, fmt_datetime(s.start));
                    cell(ui, w * 15.0, RichText::new(fmt_dur(s.secs)).color(WARM)).on_hover_text("From starting the game to closing it");
                    let away = s.front.map(|f| (s.secs - f).max(0));
                    cell(ui, w * 27.0, dim(match away { Some(a) if a >= 60 => format!("({} in background)", fmt_dur(a)), Some(_) => "in front all along".into(), None => String::new() })).on_hover_text("Time spent in another window while the game was still running");
                    cell(ui, w * 21.0, dim(s.launch_ms.map(|x| format!("started in {}", fmt_ms(x))).unwrap_or_default()));
                    if ui.small_button("+ friend").clicked() {
                        v.add_to = if v.add_to == Some(s.id) { None } else { Some(s.id) };
                        v.mins = (s.secs / 60).to_string();
                    }
                });
                let with: Vec<String> = m.iter().map(|(n, t)| match t { Some(t) if *t >= 1.0 => format!("{n} ({})", fmt_dur((*t * 60.0) as i64)), _ => n.clone() }).collect();
                if !with.is_empty() {
                    ui.label(RichText::new(format!("with {}", with.join(", "))).color(fx::PINK));
                }
                if v.add_to == Some(s.id) {
                    ui.horizontal(|ui| {
                        ui.label("Friend");
                        field(ui, TextEdit::singleline(&mut v.mate).desired_width(160.0));
                        ui.label("Minutes together");
                        field(ui, TextEdit::singleline(&mut v.mins).desired_width(60.0));
                        let ok = !v.mate.trim().is_empty() && v.mins.trim().parse::<f64>().is_ok_and(|m| (0.0..100_000.0).contains(&m));
                        if primary(ui, ok, "Add") {
                            let _ = self.db.set_mate(s.id, v.mate.trim(), v.mins.trim().parse().unwrap_or(0.0));
                            again = true;
                        }
                    });
                    for n in self.db.known_mates().unwrap_or_default().chunks(8).take(1) {
                        ui.horizontal_wrapped(|ui| for n in n { if ui.small_button(n).clicked() { v.mate = n.clone(); } });
                    }
                }
            }
            if more && ui.button(if v.all { "Show fewer".into() } else { format!("Show all {}", v.sessions.len()) }).clicked() { v.all = !v.all }
            if again {
                let all = v.all;
                self.load_view(id);
                if let Some(n) = self.view.take() { *v = n }
                v.all = all;
            }
        });
    }

    /// Facts about the game, spread over the height they are given.
    fn facts(&mut self, ui: &mut Ui, g: &Game, v: &mut View, tall: f32) {
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let store = g.by_store();
            let l = self.last(g);
            let ver = crate::version::label(&g.version);
            let backup = match &self.last_backup.1 { None => String::new(), Some(None) => "Never".into(), Some(Some(t)) => t.clone() };
            let mut rows: Vec<(String, String, Color32)> = vec![
                (if store { format!("Played, by {}'s count", g.source) } else { "Played".into() }, fmt_dur(self.played(g)), WARM),
                ("Sessions".into(), v.stats.sessions.to_string(), TEXT),
                ("Average start".into(), v.stats.avg_launch.map(fmt_ms).unwrap_or("–".into()), TEXT),
                ("Last played".into(), if l > 0 { fmt_date(l) } else { "–".into() }, TEXT),
                ("Version".into(), if ver.is_empty() { "Unknown".into() } else { ver }, TEXT),
                ("Last save backup".into(), backup, TEXT),
                ("Size".into(), if g.size > 0 { fmt_bytes(g.size) } else { String::new() }, TEXT),
                ("Folder".into(), g.install_dir.clone(), TEXT),
            ];
            // Before the folder, which keeps the last line.
            if crate::steam_first::offered(g) { rows.insert(7, ("Start Steam first".into(), String::new(), TEXT)) }
            let end = rows.len() - 1;
            let h = ((tall - 38.0) / rows.len() as f32).clamp(40.0, 72.0);
            for (i, (k, t, c)) in rows.into_iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                if i > 0 { ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, LINE.gamma_multiply(0.55))); }
                // The folder is long, so it gets a line to itself.
                let path = i == end;
                let key = ui.painter().text(r.left_center() - vec2(0.0, if path { 10.0 } else { 0.0 }), Align2::LEFT_CENTER, k, FontId::proportional(14.0), DIM);
                if i == 6 && t.is_empty() {
                    let b = Rect::from_min_max(pos2(r.right() - 110.0, r.center().y - 15.0), pos2(r.right(), r.center().y + 15.0));
                    // A child, so the rows below stay where they are.
                    let mut c = ui.new_child(UiBuilder::new().max_rect(b));
                    if v.measuring { motion::orb_at(&c, b.center(), Orb::Look) }
                    else if c.add_sized(b.size(), Button::new("Measure")).clicked() {
                        v.measuring = true;
                        let (id, d) = (g.id, g.install_dir.clone());
                        self.bg.run(move || Ev::Size(id, dir_size(Path::new(&d)).0));
                    }
                    continue;
                }
                if i == 7 && !path {
                    let auto = match self.needs_steam.get(&g.id) { Some(true) => "Automatic (yes)", Some(false) => "Automatic (no)", None => "Automatic" };
                    let name = |m| match m { crate::steam_first::ALWAYS => "Always", crate::steam_first::NEVER => "Never", _ => auto };
                    let b = Rect::from_min_max(pos2(r.right() - 160.0, r.center().y - 16.0), pos2(r.right(), r.center().y + 16.0));
                    let mut c = ui.new_child(UiBuilder::new().max_rect(b).layout(Layout::right_to_left(Align::Center)));
                    let mut m = g.steam_first;
                    ComboBox::from_id_salt("steam first").width(150.0).selected_text(name(m)).show_ui(&mut c, |ui| {
                        for x in [crate::steam_first::AUTO, crate::steam_first::ALWAYS, crate::steam_first::NEVER] { ui.selectable_value(&mut m, x, name(x)); }
                    });
                    if m != g.steam_first {
                        if let Err(e) = self.db.set_steam_first(g.id, m) { self.say(e, BAD) }
                        self.reload();
                    }
                    continue;
                }
                let mut j = text::LayoutJob::simple_singleline(t.clone(), FontId::new(if path { 13.5 } else { 15.0 }, FontFamily::Name("bold".into())), c);
                j.wrap = text::TextWrapping::truncate_at_width(if path { r.width() } else { r.right() - key.right() - 20.0 });
                let gl = ui.painter().layout_job(j);
                let short = gl.elided;
                let at = if path { pos2(r.left(), r.center().y + 2.0) } else { pos2(r.right() - gl.size().x, r.center().y - gl.size().y / 2.0) };
                ui.painter().galley(at, gl, c);
                if short { ui.interact(r, ui.scope_id().with(i), Sense::hover()).on_hover_text(t); }
            }
        });
    }

    /// The backup window.
    fn save_box(&mut self, ui: &mut Ui, g: &Game, v: &mut View) {
        if !v.backing { return }
        let (mut close, mut start) = (false, false);
        let copying = v.looking && v.saves.is_some();
        let m = Modal::new(Id::unique("backup")).frame(popup()).show(ui.ctx(), |ui| {
            ui.set_width(580.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.label(bold(format!("Back up {}", g.name), 20.0));
            ui.label(dim(match &self.last_backup.1 { Some(Some(t)) => format!("Last backup: {t}"), _ => "Not backed up yet".into() }));
            let Some(h) = &mut v.saves else {
                busy(ui, "Looking for the saves…");
                close = ui.button("Cancel").clicked();
                return;
            };
            if !h.iter().any(|x| x.1.grade > Grade::SettingsOnly) {
                note(ui, WARN, "GameHub couldn't find save files for this game. It may not have saved yet, or it keeps them online or in an unusual folder.");
            }
            ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| for (t, x) in h.iter_mut() { hit_row(ui, Some(t), x) });
            if ui.add_enabled(!copying, Button::new("Pick another folder…")).clicked() { self.bg.pick(Pick::GameSaves(g.id), false) }
            ui.label(dim(if self.set.backup_dir.is_empty() { "Choose a save backup folder in Settings first.".into() } else { format!("Goes to {}\\{}, in a new folder with today's date.", self.set.backup_dir, safe_name(&g.name)) }));
            if copying { busy(ui, "Copying and checking…"); return }
            ui.horizontal(|ui| {
                start = primary(ui, h.iter().any(|x| x.0) && !self.set.backup_dir.is_empty(), "Back up");
                close = ui.button("Cancel").clicked();
            });
        });
        if start {
            let (g, root) = (g.clone(), self.set.backup_dir.clone());
            let hs: Vec<Hit> = v.saves.iter().flatten().filter(|x| x.0).map(|x| x.1.clone()).collect();
            v.looking = true;
            self.bg.run(move || Ev::BackedUp(crate::saves::backup(&g, &hs, &root).map(|b| format!("Backed up {} files ({}) to {}", b.files, fmt_bytes(b.bytes), b.dir.display()))));
        }
        if (close || m.should_close()) && !copying && !start {
            v.backing = false;
            v.looking = false;
            v.saves = None;
        }
    }

    fn dashboard(&mut self, ui: &mut Ui) {
        let mut days = self.days;
        ui.horizontal(|ui| {
            self.back_here(ui);
            ui.label(bold("Dashboard", 24.0));
            ui.add_space(12.0);
            for (d, n) in [(1, "Today"), (7, "7 days"), (30, "30 days"), (365, "Year"), (0, "All time")] {
                ui.selectable_value(&mut days, d, n);
            }
        });
        if self.days != days {
            self.days = days;
            self.entered.1 = ui.input(|i| i.time);
            self.settle(ui.ctx());
        }
        if self.dash.as_ref().is_none_or(|d| d.days != days) {
            // Today starts at midnight, not 24 hours ago.
            let since = match days { 0 => 0, 1 => (now() + utc_offset()).div_euclid(86400) * 86400 - utc_offset(), d => now() - d * 86400 };
            self.dash = Some(Dash {
                days, totals: self.db.totals(since).unwrap_or_default(), per_day: self.db.per_day(if matches!(days, 1 | 7) { 7 } else { 30 }).unwrap_or_default(),
                year: self.db.per_day(126).unwrap_or_default(), split: self.db.front_split(since),
                mates: self.db.mates(since).unwrap_or_default(), first: self.db.first_session(),
            });
        }
        let d = self.dash.take().unwrap();
        let t = fx::clock(ui.ctx(), Part::Lights);
        let out = self.area("dashboard").show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            let every = self.all_time();
            let ever: i64 = every.iter().map(|x| x.1).sum();
            // Days in a row up to today; today may still be empty.
            let mut back = d.year.iter().rev().peekable();
            if back.peek().is_some_and(|x| x.1 == 0) { back.next(); }
            let streak = back.take_while(|x| x.1 > 0).count() as i64;
            let up = self.level_check(ui.ctx(), ever);
            let since = self.since;
            let mut again = (false, Pos2::ZERO);
            match self.live_game() {
                Some(g) if ui.available_width() > 800.0 => {
                    let w = ui.available_width() - 12.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.allocate_ui(vec2(w * 0.54, 128.0), |ui| again = fx::player_card(ui, ever, streak, t, since, up));
                        ui.allocate_ui(vec2(w * 0.46, 128.0), |ui| self.now_card(ui, &g));
                    });
                }
                g => {
                    again = fx::player_card(ui, ever, streak, t, since, up);
                    if let Some(g) = g { self.now_card(ui, &g) }
                }
            }
            let (lv, _, left) = fx::level(ever);
            if again.0 && up.is_none() && motion::is(Part::Level) {
                self.level_up = Some((ui.input(|i| i.time), (lv - 1).max(1)));
                sound::want(Sound::Level);
                ui.ctx().request_repaint();
            }
            if let Some((u, old)) = up {
                // Skipping goes straight to the flight back.
                if fx::level_up(ui.ctx(), again.1, u, t, old, lv, left) { self.level_up = Some((ui.input(|i| i.time) - fx::BACK as f64, old)) }
            }
            let starts: Vec<(i64, i64)> = d.totals.iter().filter_map(|t| t.3.map(|m| (m, t.2))).collect();
            let n: i64 = starts.iter().map(|x| x.1).sum();
            ui.columns(4, |c| {
                fx::neon_tile(&mut c[0], fx::CYAN, &fmt_dur(fx::count(if days == 0 { ever } else { d.totals.iter().map(|t| t.1).sum() }, since)), "played");
                fx::neon_tile(&mut c[1], fx::PINK, &fx::count(d.totals.iter().map(|t| t.2).sum::<i64>(), since).to_string(), "sessions");
                fx::neon_tile(&mut c[2], WARM, &fx::count(if days == 0 { every.len() } else { d.totals.len() } as i64, since).to_string(), "different games");
                fx::neon_tile(&mut c[3], fx::VIOLET, &if n > 0 { fmt_ms(starts.iter().map(|x| x.0 * x.1).sum::<i64>() / n) } else { "–".into() }, "average start time");
            });
            let mut line = match d.first {
                Some(f) => format!("Since {}.", fmt_date(f)),
                None => String::new(),
            };
            if d.split.0 > 0 {
                line += &format!(" Game in front: {}. In the background: {}.", fmt_dur(d.split.0), fmt_dur(d.split.1));
            }
            ui.label(dim(line));
            ui.columns(2, |c| {
                card(&mut c[0], |ui| {
                    fx::heading(ui, fx::CYAN, if d.per_day.len() == 7 { "Hours per day, last 7 days" } else { "Hours per day, last 30 days" });
                    if let Some(ts) = day_chart(ui, &d.per_day, 217.0, since) { self.show_day(ts) }
                });
                self.side_card(&mut c[1], &d.year);
            });
            card(ui, |ui| {
                fx::heading(ui, WARM, "Most played");
                // All time has the hours from before GameHub too; the stores only know totals, not days.
                let all: Vec<(String, i64, i64, Option<i64>, i64)> = if days == 0 { every.iter().filter(|x| crate::library::counts(&x.0)).map(|x| (x.0.name.clone(), x.1, x.2, x.3, x.4)).collect() } else { d.totals.clone() };
                let list: Vec<_> = all.iter().filter(|t| self.alias(&t.0).is_some()).collect();
                if list.is_empty() {
                    ui.label(dim(if all.is_empty() { "No sessions in this period yet." } else { "Nothing to show for this period." }));
                }
                let max = list.first().map_or(1, |t| t.1.max(1));
                for t in list.iter().take(25) {
                    let name = self.alias(&t.0).unwrap_or(HIDDEN);
                    let g = self.games.iter().find(|g| name != HIDDEN && g.name.eq_ignore_ascii_case(&t.0)).cloned();
                    self.bar_row(ui, g.as_ref(), name, t.1, max, &format!("{}{}{}", spent(t.1, t.4), if t.2 == 0 { String::new() } else { format!("  ·  {} session{}", t.2, if t.2 == 1 { "" } else { "s" }) }, t.3.map(|m| format!("  ·  starts in {}", fmt_ms(m))).unwrap_or_default()));
                }
            });
            card(ui, |ui| {
                fx::heading(ui, fx::PINK, "Played with");
                let mates: Vec<_> = d.mates.iter().filter_map(|m| Some((m, self.alias(&m.game)?))).collect();
                if mates.is_empty() {
                    ui.label(dim(if d.mates.is_empty() { "Nobody logged yet." } else { "Nothing to show for this period." }));
                }
                Grid::new("m").num_columns(4).striped(true).spacing([24.0, 8.0]).show(ui, |ui| {
                    for (m, game) in mates.into_iter().take(60) {
                        ui.label(&m.name);
                        ui.label(game);
                        ui.label(if m.minutes >= 1.0 { format!("{} together", fmt_dur((m.minutes * 60.0) as i64)) } else { "length unknown".into() });
                        ui.label(dim(format!("{} session{}, last {}", m.sessions, if m.sessions == 1 { "" } else { "s" }, fmt_date(m.last))));
                        ui.end_row();
                    }
                });
            });
            let st: Vec<_> = every.iter().filter(|x| crate::library::counts(&x.0) && self.alias(&x.0.name).is_some()).collect();
            if days != 0 && d.totals.is_empty() && !st.is_empty() {
                card(ui, |ui| {
                    fx::heading(ui, ACCENT, "All-time play time");
                    for (g, n, ..) in st.iter().take(25) {
                        let name = self.alias(&g.name).unwrap_or(HIDDEN);
                        self.bar_row(ui, Some(g).filter(|_| name != HIDDEN), name, *n, st[0].1, &fmt_dur(*n));
                    }
                });
            }
        });
        self.at = out.state.clamped_offset().y;
        if self.dash.is_none() { self.dash = Some(d) }
    }

    /// What is being played, beside the level.
    fn now_card(&mut self, ui: &mut Ui, g: &Game) {
        let t = fx::clock(ui.ctx(), Part::Live);
        let Some(l) = self.live else { return };
        self.icon(g.id, &g.exe);
        let col = self.tints.get(&g.id).copied().unwrap_or(ACCENT);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 128.0), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Now playing {}", g.name)));
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.rect_filled(r, 18.0, PANEL.gamma_multiply(0.92));
        glow(&p, pos2(r.left() + 76.0, r.center().y), 110.0, col.gamma_multiply(0.34));
        fx::ink(&p, r.shrink(1.0), 17.0, 58.0, col, t);
        p.rect_stroke(r, 18.0, Stroke::new(1.0 + 0.5 * resp.hovered() as u8 as f32, col.gamma_multiply(0.75)), StrokeKind::Inside);
        self.paint_icon(ui, Rect::from_center_size(pos2(r.left() + 76.0, r.center().y), Vec2::splat(72.0)), g);
        let (x, hi) = (r.left() + 134.0, col.lerp_to_gamma(Color32::WHITE, 0.3));
        fx::bars(&p, pos2(x + 9.0, r.top() + 27.0), hi, t);
        p.text(pos2(x + 28.0, r.top() + 27.0), Align2::LEFT_CENTER, "NOW PLAYING", FontId::new(12.5, FontFamily::Name("bold".into())), hi);
        let mut j = text::LayoutJob::simple_singleline(g.name.clone(), FontId::new(20.0, FontFamily::Name("bold".into())), TEXT);
        j.wrap = text::TextWrapping::truncate_at_width(r.right() - x - 24.0);
        let gl = p.layout_job(j);
        p.galley(pos2(x, r.top() + 40.0), gl, TEXT);
        motion::rolling(&p, Id::unique("card-clock"), pos2(x, r.top() + 90.0), &fmt_clock(l.now()), 34.0, TEXT);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { self.open(g.id) }
    }

    fn bar_row(&mut self, ui: &mut Ui, g: Option<&Game>, name: &str, v: i64, max: i64, text: &str) {
        ui.horizontal(|ui| {
            let (i, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            match g { Some(g) => self.paint_icon(ui, i, g), None => { ui.painter().rect_filled(i, 6.0, HOVER); } }
            cell(ui, 200.0, name).on_hover_text(name);
            let w = (ui.available_width() - 440.0).max(60.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
            let col = g.map_or(DIM, |g| self.tints.get(&g.id).copied().unwrap_or(ACCENT));
            let b = Rect::from_min_size(r.left_top() + vec2(0.0, 7.0), vec2((w * v as f32 / max as f32 * fx::ease(self.since / 0.8)).max(4.0), 10.0));
            ui.painter().rect_filled(Rect::from_min_size(b.min, vec2(w, 10.0)), 3.0, BG.gamma_multiply(0.7));
            fx::blend(ui.painter(), b, col.gamma_multiply(0.55), col, false);
            glow(ui.painter(), b.right_center(), 16.0, col.gamma_multiply(0.5));
            ui.label(dim(text));
        });
    }

    /// One line in the list of downloads. Used by Extract & Merge and by Game Setups.
    fn setup_row(&self, ui: &mut Ui, s: &Setup, on: bool, enabled: bool) -> bool {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), if enabled { Sense::click() } else { Sense::hover() });
        resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, &s.name));
        if !ui.is_rect_visible(r) { return false }
        let hot = enabled && (resp.hovered() || resp.has_focus());
        let p = ui.painter();
        p.rect_filled(r, 10.0, if on { Color32::from_rgb(48, 60, 122) } else if hot { HOVER } else { CARD.gamma_multiply(0.45) });
        if on { p.rect_stroke(r, 10.0, Stroke::new(1.3, ACCENT), StrokeKind::Inside); }
        let line = |x: f32, y: f32, w: f32, t: String, f: FontId, c: Color32| {
            let mut j = text::LayoutJob::simple_singleline(t, f, c);
            j.wrap = text::TextWrapping::truncate_at_width(w);
            let g = p.layout_job(j);
            p.galley(pos2(x, r.top() + y), g, c);
        };
        let (st, c) = self.setup_status(s);
        let bold = FontId::new(14.5, FontFamily::Name("bold".into()));
        line(r.left() + 14.0, 7.0, r.width() - 240.0, s.name.clone(), bold, if enabled { TEXT } else { DIM });
        line(r.left() + 14.0, 28.0, r.width() - 240.0, st, FontId::proportional(12.5), c);
        let size = s.bytes.or_else(|| self.sizes.get(&s.path).copied()).map(fmt_bytes);
        p.text(pos2(r.right() - 14.0, r.top() + 8.0), Align2::RIGHT_TOP, size.unwrap_or("Folder".into()), FontId::proportional(13.5), TEXT);
        p.text(pos2(r.right() - 14.0, r.top() + 28.0), Align2::RIGHT_TOP, if s.when > 0 { fmt_date(s.when) } else { String::new() }, FontId::proportional(12.5), DIM);
        resp.on_hover_text(s.path.to_string_lossy()).clicked()
    }

    fn setup_status(&self, s: &Setup) -> (String, Color32) {
        if s.kind == Kind::Unfinished {
            return ("Not finished downloading".into(), WARN);
        }
        match crate::setups::status(s, &self.games, &self.extracted) {
            Status::Installed(n) => (format!("Installed as {n}"), GOOD),
            Status::Similar(n) => (format!("Similar game installed: {n}"), WARN),
            Status::Before(n) => (format!("{n} was installed before, not now"), DIM),
            Status::Never if s.kind == Kind::Other => ("No setup or archive found inside".into(), DIM),
            Status::Never => ("Not installed".into(), fx::CYAN),
        }
    }

    fn extract_page(&mut self, ui: &mut Ui) {
        self.title(ui, "Extract & Merge");
        let run = self.ex.running.is_some();
        let out = self.area("extract").show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold("Your downloads, newest first", 17.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!run, Button::new("Browse…")).on_hover_text("For a download somewhere else. Pick any of its archives; split parts are found by themselves. You can also drop a file or a folder on this window.").clicked() { self.bg.pick(Pick::Source, true) }
                    });
                });
                let v: Vec<Setup> = self.setups.iter().flatten().filter(|s| (s.extractable() || s.kind == Kind::Unfinished) && !in_dirs(&self.set.hidden_dirs, &np(&s.path))).cloned().collect();
                if self.set.setup_dirs.is_empty() {
                    ui.label(dim("Add your download folder under Settings, Setup folders."));
                } else if self.setups.is_none() {
                    busy(ui, "Looking…");
                } else if v.is_empty() {
                    self.robot(ui, 170.0);
                    ui.vertical_centered(|ui| ui.label(dim("No downloads here yet.")));
                }
                let mut pick = None;
                ScrollArea::vertical().id_salt("dl").max_height(280.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    for s in &v {
                        let on = norm_path(&self.ex.source) == np(&s.path);
                        if self.setup_row(ui, s, on, !run && s.extractable()) { pick = Some(s.path.clone()) }
                    }
                });
                if let Some(p) = pick { self.choose_source(&p) }
                if !self.ex.source.is_empty() && !v.iter().any(|s| np(&s.path) == norm_path(&self.ex.source)) {
                    ui.label(format!("Chosen: {}", self.ex.source));
                }
            });
            let pic = self.art("extract");
            let mut keep = None;
            let top = ui.cursor().min;
            card(ui, |ui| {
                if let Some(t) = pic.filter(|_| ui.available_width() > 760.0) {
                    let s = t.resolution_vec2();
                    let c = pos2(ui.max_rect().right() - 100.0, ui.cursor().top() + 84.0);
                    ui.painter().image(t.id(), Rect::from_center_size(c, vec2(168.0 * s.x / s.y, 168.0)), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                }
                ui.add_enabled_ui(!run, |ui| {
                    Grid::new("exo").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                        ui.label("Password");
                        ui.horizontal(|ui| {
                            field(ui, TextEdit::singleline(&mut self.ex.pw).password(!self.ex.show_pw).desired_width(280.0).margin(vec2(10.0, 7.0)));
                            if eye_button(ui, !self.ex.show_pw, if self.ex.show_pw { "Hide the password" } else { "Show the password" }) { self.ex.show_pw = !self.ex.show_pw }
                            let (mut on, differs, say) = self.ex.kept();
                            if motion::toggle_says(ui, &mut on, "pw-kept", say).on_hover_text("Stored encrypted; only your Windows account on this PC can read it").changed() { keep = Some(on) }
                            let k = motion::pop(ui.ctx(), Id::unique("pw-save"), differs);
                            if k > 0.02 && save_button(ui, k, if self.ex.pw.is_empty() { "Forget the saved password" } else { "Save this password" }) && differs { sound::want(Sound::On); keep = Some(true) }
                        });
                        ui.end_row();
                        ui.label("Put the game in");
                        ui.horizontal(|ui| {
                            field(ui, TextEdit::singleline(&mut self.set.extract_dest).desired_width(280.0).margin(vec2(10.0, 7.0)));
                            if ui.button("Change…").clicked() { self.bg.pick(Pick::Dest, false) }
                        });
                        ui.end_row();
                    });
                    motion::toggle(ui, &mut self.set.extract_open_done, "Open the game folder when done");
                });
                ui.add_space(4.0);
                if let Some(c) = &self.ex.running {
                    if ui.button("Cancel").clicked() {
                        c.store(true, Ordering::Relaxed);
                    }
                } else if primary(ui, !self.ex.source.trim().is_empty() && !self.set.extract_dest.trim().is_empty(), "Extract and merge") {
                    self.start_extract();
                }
            });
            if let Some(on) = keep { self.keep_password(on) }
            if run { motion::beam(ui.painter(), Rect::from_min_max(top, pos2(ui.max_rect().right(), ui.min_rect().bottom())), 16.0) }
            if let Some((n, p)) = &self.ex.progress {
                ui.label(n);
                ui.add(ProgressBar::new(*p as f32 / 100.0).show_percentage().fill(ACCENT));
            } else if run {
                busy(ui, "Working…");
            }
            match &self.ex.end {
                Some(Ok(p)) => {
                    let since = motion::first(ui.ctx(), Id::unique("extract-done"));
                    Frame::new().fill(GOOD.gamma_multiply(0.12)).stroke(Stroke::new(1.0, GOOD.gamma_multiply(0.6))).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| ui.horizontal(|ui| {
                        let (q, _) = ui.allocate_exact_size(vec2(30.0, 28.0), Sense::hover());
                        motion::done(ui.painter(), q.center() - vec2(2.0, 0.0), 11.0, since, GOOD);
                        ui.vertical(|ui| { ui.add_space(4.0); ui.label(format!("Done. The game is in {}", p.display())) });
                    }));
                    if ui.button("Open folder").clicked() { let _ = shell_open(&p.to_string_lossy(), "", ""); }
                }
                Some(Err(Fail::WrongPassword(n))) => note(ui, WARN, &format!("Wrong password for {n}. Click the eye beside the password to see what was typed.")),
                Some(Err(Fail::Cancelled)) => note(ui, WARN, "Cancelled."),
                Some(Err(Fail::Other(e))) => note(ui, BAD, e),
                None => {}
            }
            for l in &self.ex.log {
                ui.label(dim(l));
            }
        });
        self.at = out.state.clamped_offset().y;
    }

    fn setups_page(&mut self, ui: &mut Ui) {
        let v: Vec<Setup> = self.setups.iter().flatten().filter(|s| !in_dirs(&self.set.hidden_dirs, &np(&s.path))).cloned().collect();
        self.title(ui, "Game Setups");
        if self.set.setup_dirs.is_empty() {
            ui.label("Add your download folder in Settings, under Setup folders.");
        } else if self.setups.is_none() {
            busy(ui, "Looking…");
        }
        // One quiet line each, sorted by the question that matters: is it still needed?
        let mut g: [Vec<&Setup>; 4] = Default::default();
        for s in &v {
            let i = match (s.kind, crate::setups::status(s, &self.games, &self.extracted)) {
                (Kind::Unfinished, _) => 2,
                (_, Status::Installed(_)) => 1,
                (Kind::Other, Status::Never) => 3,
                _ => 0,
            };
            g[i].push(s);
        }
        let out = self.area("setups").show(ui, |ui| {
            let scrolling = fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            for (v, (name, col)) in g.iter().zip([("Not installed", fx::CYAN), ("Installed", GOOD), ("Still downloading", WARN), ("Other folders and files", DIM)]) {
                if v.is_empty() { continue }
                card(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        fx::heading(ui, col, name);
                        ui.label(dim(v.len().to_string()));
                    });
                    ui.add_space(4.0);
                    for s in v {
                        let on = self.picked_setup.as_ref() == Some(&s.path);
                        if self.setup_line(ui, s, on) && !scrolling && self.deleting.is_none() {
                            self.picked_setup = if on { None } else { Some(s.path.clone()) };
                            if !on && s.bytes.is_none() && !self.sizes.contains_key(&s.path) {
                                let p = s.path.clone();
                                self.bg.run(move || { let n = dir_size(&p).0; Ev::SetupSize(p, n) });
                            }
                        }
                        if on { self.setup_box(ui, s) }
                    }
                });
            }
        });
        self.at = out.state.clamped_offset().y;
    }

    fn setup_line(&self, ui: &mut Ui, s: &Setup, on: bool) -> bool {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &s.name));
        if !ui.is_rect_visible(r) { return false }
        let p = ui.painter();
        if on || resp.hovered() || resp.has_focus() { p.rect_filled(r, 8.0, if on { Color32::from_rgb(48, 60, 122) } else { CARD }); }
        let say = match crate::setups::status(s, &self.games, &self.extracted) {
            _ if s.kind == Kind::Unfinished => String::new(),
            Status::Similar(n) => format!("maybe {n}"),
            Status::Before(_) => "had it before".into(),
            _ => String::new(),
        };
        let y = r.center().y;
        let mut j = text::LayoutJob::simple_singleline(s.name.clone(), FontId::proportional(14.5), TEXT);
        j.wrap = text::TextWrapping::truncate_at_width(r.width() - if say.is_empty() { 250.0 } else { 440.0 });
        let g = p.layout_job(j);
        p.galley(pos2(r.left() + 12.0, y - g.size().y / 2.0), g, TEXT);
        let small = FontId::proportional(13.0);
        p.text(pos2(r.right() - 12.0, y), Align2::RIGHT_CENTER, if s.when > 0 { fmt_date(s.when) } else { String::new() }, small.clone(), DIM);
        let size = s.bytes.or_else(|| self.sizes.get(&s.path).copied()).map(fmt_bytes);
        p.text(pos2(r.right() - 120.0, y), Align2::RIGHT_CENTER, size.unwrap_or_default(), small.clone(), TEXT);
        if !say.is_empty() {
            let mut j = text::LayoutJob::simple_singleline(say, small, DIM);
            j.wrap = text::TextWrapping::truncate_at_width(180.0);
            let g = p.layout_job(j);
            p.galley(pos2(r.right() - 210.0 - g.size().x, y - g.size().y / 2.0), g, DIM);
        }
        resp.on_hover_text(s.path.to_string_lossy()).clicked()
    }

    fn setup_box(&mut self, ui: &mut Ui, s: &Setup) {
        card(ui, |ui| {
            let size = s.bytes.or_else(|| self.sizes.get(&s.path).copied());
            let (c, t) = match (s.kind, crate::setups::status(s, &self.games, &self.extracted)) {
                (Kind::Unfinished, _) => (WARN, "This download isn't finished. If it is still running, stop it in your download program first.".to_string()),
                (Kind::Other, Status::Never) => (WARN, "GameHub found no setup or archive in here, so it may not be a game setup. Open it and check before deleting.".into()),
                (_, Status::Installed(n)) => (GOOD, format!("{n} is installed. Deleting this setup doesn't touch the installed game; you would only need to download it again to reinstall.")),
                (_, Status::Similar(n)) => (WARN, format!("{n} is installed and has a similar name, but GameHub can't tell if it came from this setup. Please check.")),
                (_, Status::Before(n)) => (WARN, format!("{n} was installed before, but isn't now. Without this setup you would have to download it again.")),
                (_, Status::Never) => (WARN, "No installed game matches this, so it looks like you never installed it. Deleting it means downloading it again if you want to play.".into()),
            };
            note(ui, c, &t);
            if self.deleting.as_ref() == Some(&s.path) {
                busy(ui, "Deleting…");
                return;
            }
            let in_use = self.ex.running.is_some() && norm_path(&self.ex.source) == np(&s.path);
            ui.horizontal(|ui| {
                let n = format!("{}{}", if self.set.to_recycle { "Delete" } else { "Delete for good" }, size.map(|b| format!(" ({})", fmt_bytes(b))).unwrap_or_default());
                if danger(ui, !in_use, &n) {
                    self.deleting = Some(s.path.clone());
                    let mut keep: Vec<String> = self.games.iter().filter(|g| g.installed).map(|g| g.install_dir.clone()).collect();
                    keep.extend(self.set.game_dirs.iter().cloned());
                    keep.extend([self.set.backup_dir.clone(), self.set.extract_dest.clone(), crate::config::app_dir().to_string_lossy().into_owned(), data_dir().to_string_lossy().into_owned()]);
                    let (s, d, r) = (s.clone(), self.set.setup_dirs.clone(), self.set.to_recycle);
                    self.bg.run(move || { let x = crate::setups::delete(&s, &d, &keep, r); Ev::SetupGone(s.name, x) });
                }
                if motion::toggle(ui, &mut self.set.to_recycle, "To the Recycle Bin").on_hover_text("Off: deleted at once and can't be undone. On: the space is free after you empty the bin.").changed() { self.save_set() }
                if ui.button("Open").clicked() {
                    let d = if s.path.is_dir() { s.path.as_path() } else { s.path.parent().unwrap_or(&s.path) };
                    let _ = shell_open(&d.to_string_lossy(), "", "");
                }
                if s.extractable() && ui.button("Extract & Merge").clicked() && self.ex.running.is_none() {
                    self.choose_source(&s.path);
                    self.page = Page::Extract;
                }
                if size.is_none() { motion::orb(ui, Orb::Look) }
            });
            if in_use { ui.label(dim("Being extracted right now.")); }
        });
    }

    fn web(&mut self, url: &str) {
        diary(&format!("link: {url}"));
        match shell_open(url, "", "") {
            Ok(_) => self.say("Opened in your browser.", GOOD),
            Err(e) => self.say(e, BAD),
        }
    }

    /// Saves the password in the box, or forgets the saved one. It is on disk right away, not only after an extraction.
    fn keep_password(&mut self, on: bool) {
        let new = if on { self.ex.pw.clone() } else { String::new() };
        let Some(p) = (if new.is_empty() { Some(String::new()) } else { protect(&new) }) else { return self.say("Windows could not encrypt the password, so it wasn't saved.", BAD) };
        let old = std::mem::replace(&mut self.set.extract_pw, p);
        match self.set.save() {
            Ok(()) => self.ex.saved = new,
            // Still "not saved" on the screen, which is then the truth.
            Err(e) => { self.set.extract_pw = old; self.say(e, BAD) }
        }
    }
    fn ask_monkey(&mut self, what: &'static str) {
        self.monkey = crate::icons::decode(include_bytes!("../assets/monkey.jpg").to_vec(), 640).map(|p| (self.texture("monkey".into(), ready(&p)), what));
        sound::want(Sound::Monkey);
    }
    /// For choices without taste. Each asks its question once.
    fn monkey_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(bold("I am a monkey", 17.0));
            for (what, text, tip) in [("plain", "Toggles without the green streak", ""), ("bare", "Hide metal outlines", "Around the Play button and the back button")] {
                let mut on = *self.set.monkey.switch(what);
                let r = motion::toggle(ui, &mut on, text);
                if (if tip.is_empty() { r } else { r.on_hover_text(tip) }).changed() {
                    if on && !self.set.monkey.swore(what) { self.ask_monkey(what) } else { *self.set.monkey.switch(what) = on; self.save_set() }
                }
            }
        });
        let Some((t, what)) = self.monkey.clone() else { return };
        let (mut yes, mut no) = (false, false);
        let m = Modal::new(Id::unique("monkey")).frame(popup()).show(ui.ctx(), |ui| {
            let s = t.resolution_vec2();
            let w = 320.0;
            let (r, _) = ui.allocate_exact_size(vec2(w, w * s.y / s.x), Sense::hover());
            ui.painter().add(epaint::RectShape::filled(r, 14.0, Color32::WHITE).with_texture(t.id(), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.))));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let b = (w - ui.spacing().item_spacing.x) / 2.0;
                yes = ui.add_sized([b, 36.0], Button::new("Yes, I am a monkey")).clicked();
                no = ui.add_sized([b, 36.0], Button::new(RichText::new("No, I have taste").color(Color32::WHITE)).fill(Color32::from_rgb(70, 98, 224)).stroke(Stroke::NONE)).clicked();
            });
        });
        if yes { self.set.monkey.swear(what); self.save_set() }
        if yes || no || m.should_close() { self.monkey = None }
    }

    fn start_extract(&mut self) {
        let c = Arc::new(AtomicBool::new(false));
        self.save_set();
        self.ex.running = Some(c.clone());
        sound::want(Sound::Unpack);
        diary(&format!("extract: started {}", self.ex.source));
        self.ex.log.clear();
        self.ex.end = None;
        self.bg.ctx.data_mut(|d| d.remove::<f64>(Id::unique("extract-done")));
        let j = Job { source: self.ex.source.trim().trim_matches('"').into(), dest_root: self.set.extract_dest.trim().trim_matches('"').into(), password: self.ex.pw.clone(), name_from_folder: self.set.extract_name_from_folder, previous: self.extracted.get(&norm_path(&self.ex.source)).map(PathBuf::from) };
        let b = self.bg.clone();
        std::thread::spawn(move || {
            let b2 = b.clone();
            let r = crate::extract::run(&j, &c, &move |m| b2.send(Ev::Extract(m)));
            b.send(Ev::Extract(Msg::Done(r)));
        });
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        self.title(ui, "Settings");
        let out = self.area("settings").show(ui, |ui| {
            fx::auto_scroll(ui);
            ui.set_width(ui.available_width() - 14.0);
            card(ui, |ui| {
                ui.label(bold("When Windows starts", 17.0));
                let (mut icon, mut window) = self.autostart;
                let mut ch = motion::toggle(ui, &mut window, "Open GameHub").changed();
                if ch && window { icon = true }
                ui.indent("min", |ui| {
                    if ui.add_enabled_ui(window, |ui| motion::toggle(ui, &mut self.set.start_min, "Start minimized")).inner.on_hover_text("Waits in the taskbar until you click it").changed() { self.save_set() }
                });
                ch |= ui.add_enabled_ui(!window, |ui| motion::toggle(ui, &mut icon, "Record play time")).inner.on_hover_text("Starts only the small icon next to the clock. It records play time while this window is closed.").changed();
                if ch {
                    match crate::track::set_autostart(icon, window) {
                        Ok(_) => self.autostart = (icon, window),
                        Err(e) => self.say(e, BAD),
                    }
                }
            });
            card(ui, |ui| {
                ui.label(bold("Animations and UI", 17.0));
                let mut ch = motion::toggle(ui, &mut self.set.motion, "All animations").changed();
                let (on, bare) = (self.set.motion, self.set.monkey.bare);
                let e = &mut self.set.effects;
                ch |= ui.add_enabled_ui(on, |ui| motion::toggle(ui, &mut e.lights, "Moving background lights")).inner.changed();
                let (tall, mouse, metal) = (9.0 * 26.0 + 8.0 * ui.spacing().item_spacing.y + 16.0, e.mouse, e.metal);
                let reach = &mut e.reach;
                fold_box(ui, "more-motion", "Advanced", tall, |ui, k| {
                    for (i, (v, t, d)) in [
                        (&mut e.party, "New Year fireworks", "27 December to 7 January"),
                        (&mut e.live, "Flames around the game you're playing", ""),
                        (&mut e.play, "Wave of light after Play", ""),
                        (&mut e.metal, "Liquid metal buttons", ""),
                        (&mut e.mouse, "Pictures that follow the mouse", "The large game pictures, the games in the library and the net behind your level"),
                        (&mut e.banner, "Large game pictures move with the mouse", "The one under \"Jump back in\" and the one on top of a game's page. Off: they stand still, and everything else keeps following the mouse."),
                        (&mut e.pages, "Pages coming alive when they open", ""),
                        (&mut e.level, "Level-up show", ""),
                    ].into_iter().enumerate() {
                        ui.scope(|ui| {
                            // Each one appears as the box reaches it.
                            ui.multiply_opacity(fx::smooth(k * 10.5 - (i + (i > 3) as usize) as f32 - 0.3));
                            if !on || i == 5 && !mouse || i == 3 && bare { ui.disable() }
                            let r = motion::toggle(ui, v, t);
                            ch |= if d.is_empty() { r } else { r.on_hover_text(d) }.changed();
                        });
                        if i == 3 { ui.horizontal(|ui| {
                            ui.multiply_opacity(fx::smooth(k * 10.5 - 4.3));
                            if !on || !metal || bare { ui.disable() }
                            ui.set_height(26.0);
                            ui.add_space(50.0);
                            ui.label("Reach");
                            ui.spacing_mut().slider_width = 130.0;
                            let r = ui.add(Slider::new(&mut *reach, 0.0..=100.0).integer().show_value(false)).on_hover_text("How far the metal comes towards the mouse");
                            ui.label(dim(format!("{reach:.0} %")));
                            ch |= r.drag_stopped() || r.changed() && !r.dragged();
                        }); }
                    }
                });
                if ch { self.save_set() }
            });
            card(ui, |ui| {
                ui.label(bold("Sound", 17.0));
                // As tall as the box with the number, so everything in the row stands in its middle.
                let low = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 34.0);
                let mut ch = ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = low;
                    ui.label("Volume");
                    let r = (ui.add(Slider::new(&mut self.set.volume, 0.0..=100.0).integer().show_value(false)) | ui.add(DragValue::new(&mut self.set.volume).range(0.0..=100.0).fixed_decimals(0).suffix(" %"))).on_hover_text("For everything you hear from GameHub. Games keep their own volume.");
                    // What is playing right now follows along.
                    if r.changed() { sound::set(self.set.sounds, self.set.volume) }
                    let ch = r.drag_stopped() || r.changed() && !r.dragged();
                    if ch { sound::want(Sound::Click) }
                    ch
                }).inner;
                ui.spacing_mut().interact_size.y = low;
                ch |= motion::toggle(ui, &mut self.set.sounds, "Sounds for buttons, pages and finished jobs").changed();
                if ch { sound::set(self.set.sounds, self.set.volume); self.save_set() }
            });
            card(ui, |ui| {
                ui.label(bold("Hidden games", 17.0));
                if motion::toggle(ui, &mut self.set.show_hidden, "Show them as \"Hidden game\" in the dashboard and calendar").on_hover_text("Off: left out completely. Their time still counts.").changed() { self.save_set() }
            });
            card(ui, |ui| {
                ui.label(bold("Game pictures", 17.0));
                let a = motion::toggle(ui, &mut self.set.fetch_art, "Get missing game pictures from Steam and Microsoft").on_hover_text("Looks a game up by its name, once. Hidden games are left out.").changed();
                let b = motion::toggle(ui, &mut self.set.draw_art, "Let a free AI service draw what the stores don't have").on_hover_text("Sends only the game's name to pollinations.ai. Hidden games are left out.").changed();
                if a || b { self.save_set(); self.fill_covers() }
                ui.label(dim("Your SteamGridDB key, for the search under Customize on a game's page"));
                self.sgdb_row(ui, 300.0);
            });
            card(ui, |ui| {
                ui.label(bold("Screenshots and clips", 17.0));
                if clip_settings(ui, &mut self.set.clips) { self.save_set(); crate::track::reload() }
                if self.set.clips.on { ui.horizontal(|ui| {
                    if ui.button("Choose folder…").clicked() { self.bg.pick(Pick::ClipDir, false) }
                    let d = crate::clip::base(&self.set.clips);
                    if ui.button("Open").clicked() {
                        let _ = std::fs::create_dir_all(&d);
                        let _ = shell_open(&d.to_string_lossy(), "", "");
                    }
                    ui.label(dim(d.to_string_lossy()));
                }); }
            });
            let mut changed = false;
            let mut rescan = false;
            let mut eye = None;
            for (t, d, p) in [("Game folders", "For games that aren't from a store. Each folder inside counts as one game.", Pick::GameDir), ("Setup folders", "Where your game downloads land.", Pick::SetupDir)] {
                card(ui, |ui| {
                    ui.label(bold(t, 17.0));
                    ui.label(dim(d));
                    let v = if p == Pick::GameDir { &mut self.set.game_dirs } else { &mut self.set.setup_dirs };
                    let n = v.len();
                    v.retain(|x| ui.horizontal(|ui| {
                        let shut = self.set.hidden_dirs.iter().any(|d| norm_path(d) == norm_path(x));
                        if eye_button(ui, shut, if shut { "Show everything inside" } else { "Hide everything inside" }) { eye = Some((x.clone(), shut)) }
                        let r = ui.small_button("Remove").on_hover_text("Only takes it off this list").clicked();
                        ui.label(x);
                        !r
                    }).inner);
                    if v.len() != n {
                        changed = true;
                        self.watch = None;
                        rescan |= p == Pick::GameDir;
                    }
                    if ui.button("Add folder…").clicked() { self.bg.pick(p, false) }
                });
            }
            if let Some((x, shut)) = eye {
                if shut { self.set.hidden_dirs.retain(|d| norm_path(d) != norm_path(&x)) } else { self.set.hidden_dirs.push(x) }
                changed = true;
                self.reload();
            }
            if changed {
                self.save_set();
                crate::track::reload();
            }
            if rescan {
                self.scan();
            }
            card(ui, |ui| {
                ui.label(bold("Save backups", 17.0));
                ui.horizontal(|ui| {
                    if ui.button("Choose…").clicked() { self.bg.pick(Pick::BackupDir, false) }
                    ui.label(if self.set.backup_dir.is_empty() { "No folder chosen" } else { &self.set.backup_dir });
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.db_busy, Button::new("Update the save location list")).on_hover_text("Downloads the newest list of where games keep their saves (about 18 MB).").clicked() {
                        self.db_busy = true;
                        self.bg.run(|| Ev::SaveDb(crate::savedb::update()));
                    }
                    if self.db_busy { motion::orb(ui, Orb::Work) }
                    if ui.link("What is this?").clicked() { self.web("https://github.com/mtkennerly/ludusavi-manifest") }
                });
            });
            card(ui, |ui| {
                ui.label(bold("Time played with friends (Steam only)", 17.0));
                ui.label(dim("Add your own free Steam key to see how long you played together."));
                ui.horizontal(|ui| {
                    if self.set.steam_key.is_empty() {
                        field(ui, TextEdit::singleline(&mut self.key_box).password(true).hint_text("Steam Web API key").desired_width(300.0).margin(vec2(10.0, 7.0)));
                        let k = self.key_box.trim().to_string();
                        if primary(ui, k.len() == 32 && k.chars().all(|c| c.is_ascii_hexdigit()), "Save") {
                            self.set.steam_key = protect(&k).unwrap_or_default();
                            self.key_box.clear();
                            self.save_set();
                        }
                        if ui.button("Get a key from Steam").on_hover_text("Opens steamcommunity.com/dev/apikey in your browser").clicked() { self.web("https://steamcommunity.com/dev/apikey") }
                    } else {
                        ui.label(RichText::new("Key saved, encrypted for your Windows account.").color(GOOD));
                        if ui.button("Remove").clicked() {
                            self.set.steam_key.clear();
                            self.save_set();
                        }
                    }
                });
            });
            self.monkey_card(ui);
            card(ui, |ui| {
                ui.label(bold(concat!("GameHub ", env!("CARGO_PKG_VERSION")), 17.0));
                ui.horizontal(|ui| {
                    if motion::morph(ui, !self.checking, "check", if self.checking { "Checking…" } else { "Check for updates" }).clicked() {
                        match self.got.clone() {
                            Some(v) => self.updated = Some(v),
                            None => {
                                self.checking = true;
                                self.ask_update = true;
                                self.bg.run(|| Ev::Update(crate::update::run()));
                            }
                        }
                    }
                    if self.checking { motion::orb(ui, Orb::Look) }
                    if ui.button("Open data folder").clicked() { let _ = shell_open(&data_dir().to_string_lossy(), "", ""); }
                    if ui.button("Quit completely").on_hover_text("Also removes the icon by the clock, so play time is no longer recorded").clicked() {
                        crate::track::quit();
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            });
        });
        self.at = out.state.clamped_offset().y;
    }
}

/// The switches, keys and quality of screenshots and clips. True when something changed.
fn clip_settings(ui: &mut Ui, c: &mut crate::config::Clips) -> bool {
    let was = c.clone();
    motion::toggle(ui, &mut c.on, "Turn on screenshots and clips").on_hover_text("Off: no keys are taken, nothing is kept while you play, and Gallery leaves the menu. Your files stay.");
    if !c.on { ui.data_mut(|d| d.remove::<usize>(Id::unique("clip-key"))); return *c != was }
    motion::toggle(ui, &mut c.gallery, "Show Gallery in the menu");
    ui.add_space(4.0);
    let id = Id::unique("clip-key");
    let wait = ui.data(|d| d.get_temp::<usize>(id));
    ui.scope(|ui| {
        Grid::new("clip-keys").num_columns(2).spacing(vec2(18.0, 8.0)).show(ui, |ui| {
            for (i, t) in ["Screenshot", "Start and stop recording", "Save the last seconds"].into_iter().enumerate() {
                ui.label(t);
                let k = [&c.shot, &c.rec, &c.save][i];
                if ui.add(Button::new(if wait == Some(i) { "Press the keys…" } else { k }).min_size(vec2(150.0, 0.0))).clicked() {
                    ui.data_mut(|d| if wait == Some(i) { d.remove::<usize>(id); } else { d.insert_temp(id, i); });
                }
                ui.end_row();
            }
        });
        if let Some(i) = wait {
            let hit = ui.input(|q| q.events.iter().find_map(|e| match e { Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)), _ => None }));
            if let Some((k, m)) = hit {
                let t = format!("{}{}{}{}", if m.ctrl { "Ctrl+" } else { "" }, if m.alt { "Alt+" } else { "" }, if m.shift { "Shift+" } else { "" }, k.name());
                let free = [&c.shot, &c.rec, &c.save].iter().enumerate().all(|(j, x)| j == i || **x != t);
                if k == Key::Escape || crate::clip::key(&t).is_some() && free {
                    if k != Key::Escape { *[&mut c.shot, &mut c.rec, &mut c.save][i] = t }
                    ui.data_mut(|d| d.remove::<usize>(id));
                }
            }
        }
        // As tall as the lists, so the words stand in their middle.
        ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.max(34.0);
        ui.horizontal(|ui| {
            motion::toggle(ui, &mut c.always, "Always keep the last").on_hover_text("Runs while you play, in memory only. Needs about 200 MB and can slow games down on a PC without a graphics card.");
            pick_one(ui, "clip-secs", &mut c.secs, &[15, 20, 30, 60, 120], |v| format!("{v} seconds"));
        });
        ui.horizontal(|ui| {
            ui.label("Quality");
            pick_one(ui, "clip-size", &mut c.height, &[720, 1080, 1440, 0], |v| if v == 0 { "Like the game".into() } else { format!("{v}p") });
            pick_one(ui, "clip-fps", &mut c.fps, &[30, 60], |v| format!("{v} FPS"));
            pick_one(ui, "clip-rate", &mut c.mbit, &[4, 8, 12, 20, 35, 50], |v| format!("{v} Mbit/s"));
        });
    });
    *c != was
}
fn pick_one(ui: &mut Ui, id: &str, v: &mut u32, all: &[u32], name: impl Fn(u32) -> String) {
    ComboBox::from_id_salt(id).width(120.0).selected_text(name(*v)).show_ui(ui, |ui| {
        let age = motion::unfold(ui, id);
        for (i, x) in all.iter().enumerate() { motion::cascade(ui, age, i, |ui| ui.selectable_value(v, *x, name(*x))); }
    });
}

/// Painting helper for a cropped image with rounded corners.
/// A box that grows to show what is inside. A click on it, anywhere but on the things inside, opens and closes it.
fn fold_box(ui: &mut Ui, key: &str, t: &str, inside: f32, f: impl FnOnce(&mut Ui, f32)) {
    const TOP: f32 = 36.0;
    let id = Id::unique(key);
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let k = motion::unroll(ui.ctx(), id.with("k"), open);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(460.0), TOP + inside * k), Sense::click());
    // The column of switches never closes it, not even where a switch is grey.
    let free = resp.interact_pointer_pos().is_none_or(|m| m.y < r.top() + TOP || m.x > r.left() + 314.0);
    if resp.clicked() && free { open = !open; if open { sound::want(Sound::Unfold) } ui.data_mut(|d| d.insert_temp(id, open)); ui.ctx().request_repaint() }
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, open, t));
    let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    let p = ui.painter();
    p.rect(r, 12.0, BG.lerp_to_gamma(HOVER, 0.3 + 0.25 * hot * (1.0 - 0.6 * k.min(1.0))), Stroke::new(1.0, LINE.lerp_to_gamma(ACCENT, 0.45 * hot)), StrokeKind::Inside);
    let y = r.top() + TOP / 2.0;
    p.text(pos2(r.left() + 14.0, y), Align2::LEFT_CENTER, t, FontId::proportional(14.5), TEXT);
    // The arrow turns over while the box grows.
    let (c, a) = (pos2(r.right() - 20.0, y), Vec2::angled(std::f32::consts::PI * k));
    let q = |x: f32, y: f32| c + vec2(x * a.x - y * a.y, x * a.y + y * a.x);
    p.add(Shape::line(vec![q(-5.0, -2.5), q(0.0, 2.5), q(5.0, -2.5)], Stroke::new(2.0, DIM.lerp_to_gamma(TEXT, hot))));
    resp.on_hover_cursor(CursorIcon::PointingHand);
    if k > 0.01 {
        let mut c = ui.new_child(UiBuilder::new().id_salt(key).max_rect(Rect::from_min_size(pos2(r.left() + 14.0, r.top() + TOP + 4.0), vec2(r.width() - 28.0, inside))).layout(Layout::top_down(Align::Min)));
        c.set_clip_rect(r.shrink(1.0).intersect(ui.clip_rect()));
        f(&mut c, k);
    }
}

/// Returns the day whose bar was clicked.
fn day_chart(ui: &mut Ui, d: &[(i64, i64)], h: f32, since: f32) -> Option<i64> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let plot = Rect::from_min_max(r.min + vec2(34.0, 8.0), r.max - vec2(0.0, 22.0));
    let top = d.iter().map(|x| x.1).max().unwrap_or(0) as f32 / 3600.0;
    let step = [1.0, 2.0, 4.0, 6.0].into_iter().find(|s| top <= s * 4.0).unwrap_or(6.0);
    let max = ((top / step).ceil() * step).max(step);
    let p = ui.painter();
    let f = FontId::proportional(12.0);
    let mut h = 0.0;
    while h <= max {
        let y = plot.bottom() - plot.height() * h / max;
        p.hline(plot.x_range(), y, Stroke::new(1.0, if h == 0.0 { DIM.gamma_multiply(0.6) } else { LINE.gamma_multiply(0.6) }));
        p.text(pos2(plot.left() - 8.0, y), Align2::RIGHT_CENTER, format!("{h:.0}h"), f.clone(), DIM);
        h += step;
    }
    let w = plot.width() / d.len().max(1) as f32;
    let bw = (w - 4.0).min(24.0);
    let hot = resp.interact_pointer_pos().or(resp.hover_pos()).map(|p| ((p.x - plot.left()) / w) as usize);
    for (i, (day, s)) in d.iter().enumerate() {
        let x = plot.left() + w * (i as f32 + 0.5);
        if *s > 0 {
            let up = if since >= fx::ENTER { 1.0 } else { fx::spring(since - 0.3 * i as f32 / d.len() as f32) };
            let hh = (plot.height() * (*s as f32 / 3600.0) / max * up).max(2.0);
            p.rect_filled(Rect::from_min_max(pos2(x - bw / 2.0, plot.bottom() - hh), pos2(x + bw / 2.0, plot.bottom())), CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, if hot == Some(i) { Color32::WHITE } else { fx::CYAN });
            let bar = Rect::from_min_max(pos2(x - bw / 2.0, plot.bottom() - hh + 3.0_f32.min(hh / 2.0)), pos2(x + bw / 2.0, plot.bottom()));
            fx::blend(p, bar, fx::VIOLET, if hot == Some(i) { Color32::WHITE } else { fx::CYAN }, true);
        }
        if d.len() <= 7 || (d.len() - 1 - i) % 7 == 0 {
            let t = local_time(*day + 43200);
            p.text(pos2(x, plot.bottom() + 6.0), Align2::CENTER_TOP, format!("{}/{}", t.wDay, t.wMonth), f.clone(), DIM);
        }
    }
    let (day, s) = hot.and_then(|i| d.get(i))?;
    resp.on_hover_text_at_pointer(format!("{}: {}", fmt_date(*day + 43200), if *s > 0 { fmt_dur(*s) } else { "nothing".into() })).on_hover_cursor(CursorIcon::PointingHand).clicked().then_some(*day)
}

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }
    fn ui(&mut self, ui: &mut Ui, _f: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        motion::set(&self.set);
        sound::set(self.set.sounds, self.set.volume);
        if let Some(c) = _f.info().cpu_usage { mark(&format!("frame {:.2}", c * 1000.0)); }
        self.events();
        let clock = ctx.input(|i| i.time);
        if self.entered.0 != Some(self.page) { self.entered = (Some(self.page), clock) }
        self.settle(&ctx);
        // Test hook: save a picture of the window to this file, then close.
        if let Ok(f) = std::env::var("GAMEHUB_SHOT") {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ctx.request_repaint();
            if ctx.input(|i| i.time) > if let Some(t) = std::env::var("GAMEHUB_AT").ok().and_then(|t| t.parse().ok()) { t } else if std::env::var("GAMEHUB_STEP").is_ok() { 8.0 } else { 3.5 } {
                ONCE.call_once(|| {
                    let c = ctx.clone();
                    ctx.request_screenshot(move |i| {
                        let b: Vec<u8> = i.pixels().iter().flat_map(|p| p.to_array()).collect();
                        let _ = image::save_buffer(f, &b, i.resolution()[0] as u32, i.resolution()[1] as u32, image::ExtendedColorType::Rgba8);
                        c.send_viewport_cmd(ViewportCommand::Close);
                    });
                });
            }
        }
        // The mouse's back button, Backspace outside a text box, or the arrow on the page.
        let typing = ctx.egui_wants_keyboard_input();
        let key = ctx.input(|i| i.pointer.button_pressed(PointerButton::Extra1) || i.key_pressed(Key::BrowserBack) || (i.modifiers.alt && i.key_pressed(Key::ArrowLeft)) || (!typing && i.key_pressed(Key::Backspace)));
        if key && (self.page != Page::Library || !self.hist.is_empty()) { sound::want(Sound::Back) }
        if std::mem::take(&mut self.want_back) || key { self.go_back() }
        self.watch_setups();
        let (focus, close, drop) = ctx.input(|i| (i.focused, i.viewport().close_requested(), i.raw.dropped_files.first().map(|f| f.path().to_path_buf())));
        // Back from a game: show the session that just ended. Reads GameHub's own small file only.
        if focus && !self.focused && self.wiz.is_none() {
            self.reload();
            if self.watch.is_some() { self.find_setups() }
            if self.page == Page::Gallery { self.look_for_captures(None) }
            if let Page::Game(id) = self.page {
                self.captures_again();
                if self.view.as_ref().is_some_and(|v| v.saves.is_none() && !v.looking && !v.measuring && !v.all && v.add_to.is_none()) {
                    self.load_view(id);
                }
            }
        }
        self.focused = focus;
        // The recorder nudges this window when a game starts or ends; the clock counts here.
        let since = self.asked.map_or(9.0, |a| a.elapsed().as_secs_f32());
        if since > if self.live.is_some() { 5.0 } else { 0.5 } || (since > 0.5 && !ctx.input(|i| i.pointer.is_moving()) && !focus) {
            if self.ask(false) && self.wiz.is_none() { self.reload() }
        } else if since <= 0.5 {
            ctx.request_repaint_after(std::time::Duration::from_millis(550));
        }
        if self.live.is_some() {
            let shown = matches!(self.page, Page::Library | Page::Dashboard | Page::Game(_));
            let wait = if focus && shown && motion::is(Part::Live) { 33 } else {
                let k = ctx.pixels_per_point();
                let hid = !focus && ctx.input(|i| i.viewport().outer_rect).is_some_and(|r| crate::track::covered([r.left() * k, r.top() * k, r.right() * k, r.bottom() * k]));
                if hid { 10_000 } else { 1000 }
            };
            ctx.request_repaint_after(std::time::Duration::from_millis(wait));
        }
        if close && (self.ex.running.is_some() || self.wiz.as_ref().is_some_and(|w| w.removing)) {
            // Closing now would cut the job in half.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            self.say("Still working, so GameHub was minimised instead of closed.", WARN);
        }
        if self.custom.is_some() {
            if let Some(p) = drop { self.custom_file(p) }
        } else if let Some(p) = drop.filter(|_| self.ex.running.is_none()) {
            self.choose_source(&p);
            self.page = Page::Extract;
        }
        if !self.blended {
            self.blended = true;
            blend_title_bar();
        }
        // The two lamps. The sidebar has no colour of its own, so the window reads as one piece.
        let full = ctx.content_rect();
        let p = ctx.layer_painter(LayerId::background());
        let t = fx::clock(&ctx, Part::Lights);
        let dash = matches!(self.page, Page::Dashboard | Page::Calendar);
        if self.backdrop.0 != Some(self.page) { self.backdrop = (Some(self.page), crate::icons::first_art(self.page.backdrop())) }
        let pic = self.backdrop.1.and_then(|n| self.art(n));
        if let Some(i) = &pic {
            let s = i.resolution_vec2();
            let (ra, rb) = (s.x / s.y, full.width() / full.height());
            let uv = Rect::from_center_size(pos2(0.5, 0.5), if ra > rb { vec2(rb / ra, 1.0) } else { vec2(1.0, ra / rb) });
            p.image(i.id(), full, uv, Color32::from_gray(150));
            // The top fades into the title bar's colour, so no edge shows.
            fx::blend(&p, Rect::from_min_size(full.min, vec2(full.width(), 90.0)), Color32::TRANSPARENT, BG, true);
            fx::menu_shade(&p, full.min, BG.gamma_multiply(0.78));
        }
        fx::lamps(&p, full, t, dash);
        let wall = wall_clock();
        let party = fx::new_year(wall.div_euclid(86400));
        if party.is_some() { fx::party(&p, full, fx::clock(&ctx, Part::Party), civil(wall.div_euclid(86400)).2 == 1) }
        if dash && pic.is_none() { fx::road(&p, full, t) }
        Panel::left("nav").exact_size(206.0).resizable(false).show_separator_line(false).frame(Frame::new().inner_margin(Margin { left: 16, right: 6, top: 8, bottom: 16 })).show(ui, |ui| {
            let name = ui.label(bold("GAMEHUB", 22.0).extra_letter_spacing(2.0)).rect;
            if let Some(y) = party { ui.painter().text(name.left_bottom() + vec2(1.0, 1.0), Align2::LEFT_TOP, fx::new_year_line(wall, y), FontId::new(13.0, FontFamily::Name("bold".into())), WARM); }
            ui.add_space(20.0);
            let lock = self.wiz.as_ref().is_some_and(|w| w.removing);
            ui.spacing_mut().item_spacing.y = 6.0;
            let mut low = 0.0;
            let (light, mut lit) = (ui.painter().add(Shape::Noop), None);
            for (i, p, n) in [(0, Page::Library, "Library"), (1, Page::Dashboard, "Dashboard"), (5, Page::Calendar, "Calendar"), (2, Page::Extract, "Extract & Merge"), (3, Page::Setups, "Game Setups"), (6, Page::Gallery, "Gallery"), (4, Page::Settings, "Settings")] {
                if p == Page::Gallery && !self.set.clips.shown() { continue }
                let on = self.page == p || (p == Page::Library && matches!(self.page, Page::Game(_) | Page::Uninstall));
                // The calendar belongs to the dashboard, so it sits one step in.
                let sub = p == Page::Calendar;
                let (mut r, resp) = ui.allocate_exact_size(vec2(184.0, if sub { 36.0 } else { 42.0 }), if lock { Sense::hover() } else { Sense::click() });
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, !lock, n));
                low = r.bottom();
                if sub {
                    let x = r.left() + 24.0;
                    ui.painter().add(Shape::line(vec![pos2(x, r.top() - 4.0), pos2(x, r.center().y), pos2(x + 9.0, r.center().y)], Stroke::new(1.5, LINE)));
                    r.min.x += 34.0;
                }
                let a = ctx.animate_bool(resp.id.with("on"), on);
                let h = ctx.animate_bool(resp.id, resp.hovered() || resp.has_focus());
                if on { lit = Some(r) }
                ui.painter().rect_filled(r, 13.0, CARD.gamma_multiply(0.45 * h * (1.0 - a)));
                let c = DIM.lerp_to_gamma(TEXT, a.max(h));
                nav_icon(ui.painter(), pos2(r.left() + 24.0, r.center().y), i, DIM.lerp_to_gamma(WARM, a));
                ui.painter().text(pos2(r.left() + 46.0, r.center().y), Align2::LEFT_CENTER, n, FontId::new(15.0, FontFamily::Name("bold".into())), c);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.page = p;
                    self.wiz = None;
                }
            }
            if let Some(r) = lit { ui.painter().set(light, Shape::rect_filled(motion::follow(&ctx, r), 13.0, CARD)) }
            if self.ex.running.is_some() && self.page != Page::Extract {
                ui.add_space(10.0);
                busy(ui, "Extracting…");
            }
            // This week at a glance, in the space under the menu.
            let sum: i64 = self.week.iter().map(|x| x.1).sum();
            let r = Rect::from_min_size(pos2(full.left() + 16.0, full.bottom() - 132.0), vec2(184.0, 114.0));
            if low + 50.0 < r.top() {
                let resp = ui.interact(r, Id::unique("week"), if lock { Sense::hover() } else { Sense::click() });
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, !lock, "Last 7 days, opens the calendar"));
                let h = ctx.animate_bool(resp.id, !lock && (resp.hovered() || resp.has_focus()));
                let p = ui.painter();
                p.rect_filled(r, 14.0, PANEL.gamma_multiply(0.8).lerp_to_gamma(CARD, h));
                p.rect_stroke(r, 14.0, Stroke::new(1.0, LINE.lerp_to_gamma(ACCENT, h)), StrokeKind::Inside);
                p.text(r.left_top() + vec2(14.0, 12.0), Align2::LEFT_TOP, "Last 7 days", FontId::proportional(12.5), DIM);
                p.text(r.right_top() + vec2(-14.0, 11.0), Align2::RIGHT_TOP, if sum > 0 { fmt_dur(sum) } else { "–".into() }, FontId::new(14.0, FontFamily::Name("bold".into())), WARM);
                let max = self.week.iter().map(|x| x.1).max().unwrap_or(0).max(3600) as f32;
                for (i, (d, s)) in self.week.iter().enumerate() {
                    let x = r.left() + 14.0 + i as f32 * 23.0;
                    let h = (42.0 * *s as f32 / max).max(3.0);
                    let b = Rect::from_min_max(pos2(x, r.bottom() - 26.0 - h), pos2(x + 16.0, r.bottom() - 26.0));
                    p.rect_filled(b, 3.0, if *s > 0 { ACCENT } else { LINE });
                    p.text(pos2(x + 8.0, r.bottom() - 21.0), Align2::CENTER_TOP, ["S", "M", "T", "W", "T", "F", "S"][local_time(*d + 43200).wDayOfWeek as usize % 7], FontId::proportional(11.0), DIM);
                }
                // The week it shows, with today marked.
                if !lock && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { self.wiz = None; self.open_day(App::today(), true) }
            }
        });
        CentralPanel::default().frame(Frame::new().inner_margin(Margin { left: 16, right: 18, top: 8, bottom: 16 })).show(ui, |ui| match self.page {
            Page::Library => self.library(ui),
            Page::Dashboard => self.dashboard(ui),
            Page::Calendar => self.calendar(ui),
            Page::Extract => self.extract_page(ui),
            Page::Setups => self.setups_page(ui),
            Page::Gallery => self.gallery_page(ui),
            Page::Settings => self.settings_page(ui),
            Page::Game(id) => self.game_page(ui, id),
            Page::Uninstall => {
                let Some(mut w) = self.wiz.take() else { self.page = Page::Library; return };
                let id = w.game.id;
                if w.show(ui, &self.bg, &mut self.set, &self.games) {
                    self.wiz = Some(w);
                } else {
                    // Its folder may be gone; if not, this goes back to the game.
                    self.reload();
                    if self.hist.last() == Some(&Page::Game(id)) && self.still_there(Page::Game(id)) { self.go_back() } else { self.page = Page::Library }
                    self.scan();
                }
            }
        });
        self.custom_box(ui);
        if matches!(self.page, Page::Game(_)) { self.gal.rest(ctx.cumulative_pass_nr()) } else if self.page != Page::Gallery { self.gal.leave() }
        if !matches!(self.page, Page::Settings) { self.monkey = None }
        if self.page != self.shown {
            // Not at the start, when the last page is restored.
            if ctx.cumulative_pass_nr() > 2 { sound::want(if matches!(self.page, Page::Game(_)) { Sound::Open } else { Sound::Page }) }
            if self.shown != Page::Uninstall { self.hist.push(self.shown) }
            if self.hist.len() > 50 { self.hist.remove(0); }
            self.shown = self.page;
            self.restore = None;
            self.search_open = false;
        }
        self.remember(&ctx, close);
        mark("pass done");
        let clicked = ctx.output(|o| o.events.iter().any(|e| matches!(e, output::OutputEvent::Clicked(w) | output::OutputEvent::DoubleClicked(w) if w.enabled && w.current_text_value.is_none())));
        sound::frame(clicked, ctx.input(|i| i.viewport().minimized == Some(true)));
        if let Some(v) = self.updated.clone() {
            let busy = self.ex.running.is_some() || self.wiz.is_some();
            Area::new(Id::unique("update")).anchor(Align2::RIGHT_BOTTOM, [-24.0, -20.0]).order(Order::Foreground).show(&ctx, |ui| {
                Frame::new().fill(CARD).stroke(Stroke::new(1.0, fx::CYAN)).corner_radius(12.0).inner_margin(12.0).show(ui, |ui| ui.horizontal(|ui| {
                    ui.label(format!("GameHub {v} is ready."));
                    if primary(ui, !busy, "Restart") {
                        crate::update::restart();
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                    if ui.button("Later").clicked() { self.updated = None }
                }));
            });
        }
        if let Some((t, c, end)) = self.toast.clone() {
            let left = end - ctx.input(|i| i.time);
            if left <= 0.0 {
                self.toast = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
                Area::new(Id::unique("toast")).anchor(Align2::CENTER_BOTTOM, [80.0, -20.0]).order(Order::Foreground).show(&ctx, |ui| {
                    Frame::new().fill(CARD).stroke(Stroke::new(1.0, c)).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
                        ui.set_max_width(640.0);
                        ui.label(t);
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;
    /// The switch tells the truth about what is on disk, whatever is typed.
    #[test]
    fn a_changed_password_is_not_saved() {
        let mut e = Extract { source: String::new(), chosen: false, pw: String::new(), show_pw: false, saved: String::new(), running: None, log: vec![], progress: None, end: None };
        assert_eq!(e.kept(), (false, false, "Remember it"));
        e.pw = "a".into();
        assert_eq!(e.kept(), (false, true, "Password not saved"));
        e.saved = "a".into();
        assert_eq!(e.kept(), (true, false, "Password saved"));
        e.pw = "ab".into();
        assert_eq!(e.kept().0, false);
        e.pw.clear();
        assert_eq!(e.kept(), (false, true, "Password not saved"));
    }
    #[test]
    fn only_stores_with_hidden_games_are_listed() {
        let g = |s: &str, hidden, installed| Game { source: s.into(), hidden, installed, ..Default::default() };
        let v = [g("Epic", true, true), g("Steam", false, true), g("EA", true, false), g("Epic", true, true), g("Xbox", true, true)];
        let names = hidden_stores(&v);
        assert_eq!(names[0], ("", 3));
        assert!(names.iter().skip(1).all(|x| x.0 != "Steam" && x.0 != "EA") && names.iter().skip(1).map(|x| x.1).sum::<usize>() == 3, "{names:?}");
    }
    /// A click on a key, then the new keys. What can't be a key, or is taken, is not accepted; Escape keeps the old one.
    #[test]
    fn keys_for_clips_can_be_changed() {
        let ctx = Context::default();
        let (mut t, mut c) = (0.0, crate::config::Clips { on: true, ..Default::default() });
        let mut frame = |c: &mut crate::config::Clips, ev: Vec<Event>| {
            t += 0.05;
            let i = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 500.0))), time: Some(t), events: ev, ..Default::default() };
            let mut ch = false;
            ctx.run_ui(i, |ui| ch |= clip_settings(ui, c)).textures_delta.clear();
            ch
        };
        let key = |key, modifiers| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }];
        let wait = |ctx: &Context| ctx.data(|d| d.get_temp::<usize>(Id::unique("clip-key")));
        frame(&mut c, vec![]);
        assert!(!frame(&mut c, key(Key::F5, Modifiers::CTRL)), "nobody asked");
        ctx.data_mut(|d| d.insert_temp(Id::unique("clip-key"), 1usize));
        assert!(!frame(&mut c, key(Key::K, Modifiers::NONE)), "a bare letter");
        assert!(!frame(&mut c, key(Key::F8, Modifiers::CTRL | Modifiers::SHIFT)), "the screenshot's keys");
        assert_eq!(wait(&ctx), Some(1));
        assert!(frame(&mut c, key(Key::F5, Modifiers::CTRL | Modifiers::ALT)));
        assert_eq!((c.rec.as_str(), wait(&ctx)), ("Ctrl+Alt+F5", None));
        ctx.data_mut(|d| d.insert_temp(Id::unique("clip-key"), 2usize));
        assert!(!frame(&mut c, key(Key::Escape, Modifiers::NONE)));
        assert_eq!((c.save.as_str(), wait(&ctx)), ("Ctrl+Shift+F10", None));
        // Every name egui gives a key that is allowed is one the recorder understands.
        for k in [Key::F1, Key::F12, Key::A, Key::Num0, Key::Insert, Key::Home, Key::End, Key::PageUp, Key::PageDown] {
            assert!(crate::clip::key(&format!("Ctrl+{}", k.name())).is_some(), "{}", k.name());
        }
    }
    /// Right-click, Paste, then the text Windows hands over; and Ctrl+V in a focused box.
    #[test]
    fn boxes_accept_paste() {
        let ctx = Context::default();
        let (mut t, mut text) = (0.0, String::new());
        let mut frame = |text: &mut String, ev: Vec<Event>| {
            t += 0.05;
            let i = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0))), time: Some(t), events: ev, ..Default::default() };
            let mut at = Rect::NOTHING;
            let mut o = ctx.run_ui(i, |ui| { at = field(ui, TextEdit::singleline(text).password(true).desired_width(300.0)).rect; });
            o.textures_delta.clear();
            let asked = o.viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::RequestPaste));
            (at, asked)
        };
        let click = |pos, button| [true, false].map(|pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        frame(&mut text, vec![]);
        let at = frame(&mut text, vec![]).0.center();
        frame(&mut text, vec![Event::PointerMoved(at)]);
        for e in click(at, PointerButton::Secondary) { frame(&mut text, vec![e]); }
        for _ in 0..5 { frame(&mut text, vec![]); }
        let item = at + vec2(20.0, 15.0);
        frame(&mut text, vec![Event::PointerMoved(item)]);
        let mut asked = false;
        for e in click(item, PointerButton::Primary) { asked |= frame(&mut text, vec![e]).1; }
        asked |= frame(&mut text, vec![]).1;
        assert!(asked, "the menu's Paste asks Windows for the text");
        frame(&mut text, vec![Event::Paste("made-up".into())]);
        frame(&mut text, vec![]);
        assert_eq!(text, "made-up");
        text.clear();
        for e in click(at, PointerButton::Primary) { frame(&mut text, vec![e]); }
        frame(&mut text, vec![Event::Paste("again".into())]);
        assert_eq!(text, "again");
    }
}
