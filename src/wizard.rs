//! The uninstall steps. Nothing starts ticked, and nothing goes without the red button.
use crate::config::{Settings, app_dir, data_dir};
use crate::db::{Db, Game};
use crate::saves::{Grade, Hit};
use crate::ui::*;
use crate::uninstall::{self, Ctx, Item, Outcome, Target};
use crate::util::*;
use eframe::egui::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub enum WizEv {
    Saves(Vec<Hit>),
    Ready(Arc<Ctx>, Vec<String>),
    Backup(Result<String, String>),
    Items(Vec<Item>),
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
    step: Step,
    ctx: Option<Arc<Ctx>>,
    twins: Vec<String>,
    saves: Option<Vec<(bool, Hit)>>,
    choice: Choice,
    backup: Option<Result<String, String>>,
    waiting: bool,
    items: Option<Vec<Item>>,
    sel: Vec<bool>,
    confirm: bool,
    own_ran: bool,
    error: String,
    log: Vec<String>,
    gone: usize,
    failed: usize,
    freed: u64,
    log_file: Option<PathBuf>,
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

#[derive(Default)]
struct Node {
    kids: BTreeMap<String, Node>,
    item: Option<usize>,
}
impl Node {
    fn leaves(&self, v: &mut Vec<usize>) {
        v.extend(self.item);
        self.kids.values().for_each(|k| k.leaves(v));
    }
}

fn tree(ui: &mut Ui, name: String, n: &Node, items: &[Item], sel: &mut [bool], id: Id) {
    let (mut name, mut n) = (name, n);
    while n.item.is_none() && n.kids.len() == 1 {
        let (k, v) = n.kids.iter().next().unwrap();
        name = if name.is_empty() { k.clone() } else { format!("{name}\\{k}") };
        n = v;
    }
    let id = id.with(&name);
    if let Some(i) = n.item {
        let it = &items[i];
        ui.horizontal(|ui| {
            ui.checkbox(&mut sel[i], "");
            ui.label(&name).on_hover_text(describe(&it.target));
            if !it.sure {
                ui.label(RichText::new("Check this one").color(WARN).size(13.0));
            }
            ui.label(dim(if it.detail.is_empty() { it.why.clone() } else { format!("{}  ·  {}", it.why, it.detail) }));
        });
        return;
    }
    let mut l = vec![];
    n.leaves(&mut l);
    let on = l.iter().filter(|i| sel[**i]).count();
    collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true).show_header(ui, |ui| {
        let mut all = on == l.len();
        if ui.add(Checkbox::new(&mut all, "").indeterminate(on > 0 && on < l.len())).clicked() {
            l.iter().for_each(|i| sel[*i] = on != l.len());
        }
        ui.label(bold(&name, 14.5));
        ui.label(dim(format!("{on} of {} ticked", l.len())));
    }).body(|ui| for (k, v) in &n.kids { tree(ui, k.clone(), v, items, sel, id) });
}

impl Wizard {
    pub fn new(game: Game, _: &Settings) -> Wizard {
        Wizard {
            game, removing: false, step: Step::Options, ctx: None, twins: vec![], saves: None, choice: Choice::None, backup: None, waiting: false,
            items: None, sel: vec![], confirm: false, own_ran: false, error: String::new(), log: vec![], gone: 0, failed: 0, freed: 0, log_file: None,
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
            "saves" => self.step = Step::Saves,
            "reg" => self.scan(bg, Step::Registry),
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
            WizEv::Items(v) => { self.waiting = false; self.sel = vec![false; v.len()]; self.items = Some(v); }
            WizEv::Removed(r) => {
                self.waiting = false;
                self.removing = false;
                match r {
                    Err(e) => { self.log.push(e.clone()); self.error = e; }
                    Ok(v) => {
                        let items = self.items.take().unwrap_or_default();
                        let mut left = vec![];
                        for i in items {
                            match v.iter().find(|x| x.0 == i.target).map(|x| &x.1) {
                                Some(Outcome::Done) => { self.gone += 1; self.freed += i.bytes; self.log.push(format!("Removed: {}", describe(&i.target))); }
                                Some(Outcome::Failed(e)) => { self.failed += 1; self.log.push(format!("NOT removed: {}: {e}", describe(&i.target))); self.error = format!("{}: {e}", describe(&i.target)); left.push(i); }
                                _ => left.push(i),
                            }
                        }
                        self.sel = vec![false; left.len()];
                        self.items = Some(left);
                        if !Path::new(&self.game.install_dir).exists() {
                            // Its history stays on the dashboard.
                            let _ = db.set_installed(self.game.id, false);
                        }
                    }
                }
            }
        }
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
            ui.label(bold(format!("Uninstall {}", self.game.name), 24.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.step != Step::Done && ui.add_enabled(!self.removing, Button::new("Stop here")).on_hover_text("Leaves everything that hasn't been deleted yet").clicked() {
                    if self.gone > 0 { self.finish() } else { stay = false }
                }
            });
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
            Step::Done => {
                note(ui, if self.failed > 0 { WARN } else { GOOD }, &format!("Removed {} item{}{}.{}", self.gone, if self.gone == 1 { "" } else { "s" },
                    if self.freed > 0 { format!(", {}", fmt_bytes(self.freed)) } else { String::new() }, if self.failed > 0 { format!(" {} could not be removed.", self.failed) } else { String::new() }));
                if set.to_recycle && self.freed > 0 {
                    ui.label(dim("The files are in the Recycle Bin. The space is free once you empty it."));
                }
                ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 60.0).show(ui, |ui| self.log.iter().for_each(|l| { ui.label(dim(l)); }));
                ui.horizontal(|ui| {
                    if primary(ui, true, "Back to library") { stay = false }
                    if let Some(f) = &self.log_file { if ui.button("Open the log").clicked() { let _ = shell_open(&f.to_string_lossy(), "", ""); } }
                });
            }
        }
        stay
    }

    fn finish(&mut self) {
        diary(&format!("uninstall {}: finished, {} removed, {} failed, Recycle Bin {}", self.game.name, self.gone, self.failed, if crate::config::Settings::load().to_recycle { "on" } else { "off" }));
        self.step = Step::Done;
        let f = data_dir().join("logs").join(format!("{} {}.txt", stamp(), safe_name(&self.game.name)));
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        if std::fs::write(&f, self.log.join("\r\n")).is_ok() {
            self.log_file = Some(f);
        }
    }

    fn options(&mut self, ui: &mut Ui, bg: &Bg, set: &mut Settings, all: &[Game]) {
        let mut ch = false;
        card(ui, |ui| {
            ui.label(bold("How hard to look for leftovers", 17.0));
            for (l, n, d) in [(0u8, "Quick", "The game, its own registry keys, and folders with exactly its name."), (1, "Normal", "Also looks one level deeper, inside studio folders."), (2, "Deep", "Also similar names and Windows' own traces. Look-alikes are marked, so read the list.")] {
                ch |= ui.radio_value(&mut set.scan_level, l, n).changed();
                ui.label(dim(d));
            }
        });
        card(ui, |ui| {
            ch |= ui.checkbox(&mut set.reg_backup, "Back up registry entries before deleting them").changed();
            ui.label(dim("Remembered for next time. Double-clicking the backup file puts them back."));
            ch |= ui.checkbox(&mut set.to_recycle, "Send files to the Recycle Bin").changed();
            ui.label(dim("Safer, but the space is only free once you empty the bin. Off means gone for good."));
        });
        card(ui, |ui| {
            ui.label(bold("The game's setup", 17.0));
            ui.label(dim(if self.game.setup_dir.is_empty() { format!("Will look for it by name in: {}", if set.setup_dirs.is_empty() { "no folders set".into() } else { set.setup_dirs.join(", ") }) } else { self.game.setup_dir.clone() }));
            if ui.button("Choose it myself…").clicked() { bg.pick(Pick::GameSetup(self.game.id), false) }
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
        let n = self.sel.iter().filter(|x| **x).count();
        let odd = items.iter().zip(&self.sel).filter(|(i, s)| **s && !i.sure).count();
        let bytes: u64 = items.iter().zip(&self.sel).filter(|x| *x.1).map(|x| x.0.bytes).sum();
        ui.label(if items.is_empty() { if reg { "No registry entries left for this game." } else { "No files left for this game." } } else { "Tick what should go. Ticking the top one selects everything under it." });
        if !self.error.is_empty() { note(ui, BAD, &self.error); }
        if !self.twins.is_empty() && !items.is_empty() { note(ui, WARN, "Another copy of this game is installed. Shared settings and saves are marked \"Check this one\"."); }
        // Some games keep settings or progress in the registry.
        let keys: Vec<String> = self.saves.iter().flatten().filter_map(|x| x.1.reg.as_ref().map(|r| r.to_lowercase())).collect();
        if reg && items.iter().any(|i| keys.iter().any(|k| is_inside(k, &describe(&i.target).to_lowercase()))) {
            note(ui, WARN, "This game keeps settings, and possibly progress, in the registry. Leave the backup option on if you may play it again.");
        }
        let mut root = Node::default();
        for (i, it) in items.iter().enumerate() {
            let mut n = &mut root;
            for p in it.target.parts() { n = n.kids.entry(p).or_default(); }
            n.item = Some(i);
        }
        let sel = &mut self.sel;
        ScrollArea::both().auto_shrink(false).max_height(ui.available_height() - 60.0).show(ui, |ui| {
            if items.len() > 1 {
                let on = sel.iter().filter(|x| **x).count();
                let mut all = on == items.len();
                if ui.add(Checkbox::new(&mut all, bold("Select everything", 14.5)).indeterminate(on > 0 && on < items.len())).clicked() {
                    let v = on != items.len();
                    sel.iter_mut().for_each(|x| *x = v);
                }
            }
            for (k, v) in &root.kids { tree(ui, k.clone(), v, items, sel, Id::unique(("t", reg))) }
        });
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
        let m = Modal::new(Id::unique("confirm")).show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            ui.label(bold(format!("Delete {n} item{}?", if n == 1 { "" } else { "s" }), 18.0));
            ui.label(if reg { if set.reg_backup { "A backup is saved first." } else { "The registry backup is off, so this can't be undone." } } else if set.to_recycle { "They go to the Recycle Bin. Items too big for it are left alone." } else { "They are deleted for good. This can't be undone." });
            if odd > 0 { ui.label(RichText::new(format!("{odd} of them may belong to something else. Check the marked ones.")).color(WARN)); }
            ui.horizontal(|ui| {
                go = danger(ui, true, "Delete");
                no = ui.button("Cancel").clicked();
            });
        });
        if m.should_close() || no { self.confirm = false }
        if go {
            self.confirm = false;
            self.removing = true;
            self.error.clear();
            let t: Vec<Target> = self.items.iter().flatten().zip(&self.sel).filter(|x| *x.1).map(|x| x.0.target.clone()).collect();
            let f = (reg && set.reg_backup).then(|| data_dir().join("registry backups").join(format!("{} {}.reg", stamp(), safe_name(&self.game.name))));
            if let Some(f) = &f { self.log.push(format!("Registry backup: {}", f.display())); }
            let (c, r) = (self.ctx.clone().unwrap(), set.to_recycle);
            bg.run(move || Ev::Wiz(WizEv::Removed(remove_items(&c, &t, f, r))));
        }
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
