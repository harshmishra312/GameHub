//! Finds what a game leaves behind, and removes only what the user ticked.
use crate::db::Game;
use crate::library::{UninstallEntry, hive, uninstall_entries};
use crate::saves::{Engine, engine, too_broad};
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use winreg::RegKey;
use winreg::enums::*;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug, Hash)]
pub enum Target {
    Key { hive: String, path: String },
    Value { hive: String, path: String, name: String },
    Path(String),
}

impl Target {
    /// Folder-like parts for the tree view.
    pub fn parts(&self) -> Vec<String> {
        match self {
            Target::Key { hive, path } => std::iter::once(hive.clone()).chain(path.split('\\').map(String::from)).collect(),
            Target::Value { hive, path, name } => std::iter::once(hive.clone()).chain(path.split('\\').map(String::from))
                .chain(std::iter::once(if name.is_empty() { "(Default)".into() } else { name.clone() })).collect(),
            Target::Path(p) => p.split('\\').filter(|x| !x.is_empty()).map(String::from).collect(),
        }
    }
    pub fn needs_admin_when_denied(&self) -> bool {
        match self {
            Target::Key { hive, .. } | Target::Value { hive, .. } => hive == "HKLM",
            Target::Path(_) => true,
        }
    }
    pub fn exists(&self) -> bool {
        match self {
            Target::Key { hive: h, path } => hive(h).open_subkey(path).is_ok(),
            Target::Value { hive: h, path, name } => hive(h).open_subkey(path).is_ok_and(|k| k.get_raw_value(name).is_ok()),
            Target::Path(p) => std::fs::symlink_metadata(p).is_ok(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub target: Target,
    pub why: String,
    /// False for name look-alikes the user should double-check.
    pub sure: bool,
    pub bytes: u64,
    pub detail: String,
}

/// Everything needed to decide what belongs to this game and what must be left alone.
pub struct Ctx {
    pub game: Game,
    pub others: Vec<Game>,
    pub level: u8,
    pub protected: Vec<String>,
    pub setup_dirs: Vec<String>,
    dir: String,
    names: Vec<String>,
    engine: Engine,
    entries: Vec<UninstallEntry>,
}

const GENERIC: [&str; 17] = ["player", "game", "games", "launcher", "start", "play", "client", "setup", "steam", "epic", "windows", "microsoft", "data", "unity", "win64", "shipping", "common"];
/// Keys owned by Windows, drivers and launchers. Only looked into, never offered whole.
const SHARED_KEYS: [&str; 34] = [
    "microsoft", "classes", "clients", "policies", "registeredapplications", "windows", "wow6432node", "khronos", "intel", "nvidia corporation", "amd", "ati technologies",
    "realtek", "valve", "epic games", "electronic arts", "ea games", "origin games", "origin", "ubisoft", "gog.com", "riot games", "rockstar games", "blizzard entertainment",
    "unity", "unity technologies", "google", "bravesoftware", "mozilla", "adobe", "odbc", "openssh", "dts", "setup",
];

impl Ctx {
    pub fn new(game: &Game, all: &[Game], level: u8, protected: Vec<String>, setup_dirs: Vec<String>) -> Ctx {
        let folder = Path::new(&game.install_dir).file_name().unwrap_or_default().to_string_lossy().into_owned();
        let engine = engine(game);
        let mut names = vec![norm(&game.name), norm(&clean_name(&folder)), norm(&folder)];
        if let Some((_, p)) = &engine.unity {
            names.push(norm(p));
        }
        if let Some(p) = &engine.unreal {
            names.push(norm(p));
        }
        names.retain(|n| n.chars().count() >= 3 && !GENERIC.contains(&n.as_str()));
        names.sort();
        names.dedup();
        Ctx {
            dir: norm_path(&game.install_dir), game: game.clone(), level, protected, setup_dirs, names, engine, entries: uninstall_entries(),
            others: all.iter().filter(|g| g.id != game.id && g.installed).cloned().collect(),
        }
    }

    /// Other installed copies of the same game share its saves and settings.
    pub fn twins(&self) -> Vec<&Game> {
        let n = norm(&self.game.name);
        self.others.iter().filter(|g| norm(&g.name) == n).collect()
    }

    fn named(&self, s: &str) -> bool {
        self.names.contains(&norm(s))
    }
    fn similar(&self, s: &str) -> bool {
        let n = norm(s);
        self.level >= 2 && self.names.iter().any(|x| x.len() >= 6 && n.contains(x.as_str())) && !self.others.iter().any(|g| norm(&g.name) == n)
    }
    fn points_here(&self, s: &str) -> bool {
        // Most registry text is not a path; skip it before doing any work.
        if s.len() < self.dir.len() || !s.contains(['\\', '/']) {
            return false;
        }
        let (p, _) = split_cmd(s);
        is_inside(&norm_path(s), &self.dir) || is_inside(&norm_path(&p), &self.dir)
    }

    /// The last line of defence: refuses anything shared, whatever the scan said.
    pub fn allowed(&self, t: &Target) -> Result<(), String> {
        match t {
            Target::Path(p) => {
                path_allowed(p)?;
                let n = norm_path(p);
                if let Some(o) = self.others.iter().find(|g| is_inside(&g.key, &n) || is_inside(&n, &g.key)) {
                    return Err(format!("it belongs to another installed game ({})", o.name));
                }
                // Protected: game folders, setup folders, the save backups, and GameHub itself.
                for q in self.protected.iter().map(|q| norm_path(q)).filter(|q| !q.is_empty()) {
                    if is_inside(&q, &n) {
                        return Err("it contains a folder GameHub protects".into());
                    }
                }
                Ok(())
            }
            t => reg_allowed(t),
        }
    }
}

pub fn path_allowed(p: &str) -> Result<(), String> {
    let path = Path::new(p);
    let b = p.as_bytes();
    if b.len() < 4 || b[1] != b':' || b[2] != b'\\' || p.split('\\').any(|x| x == ".." || x == ".") || p.contains(['/', '*', '?', '\0']) {
        return Err("it is not a full, plain path".into());
    }
    if too_broad(path) && !in_prefetch(p) {
        return Err("it is a shared Windows, user or Steam folder".into());
    }
    Ok(())
}

fn in_prefetch(p: &str) -> bool {
    let n = norm_path(p);
    let d = np(&known().windows.join("Prefetch"));
    n.ends_with(".pf") && Path::new(&n).parent().is_some_and(|x| np(x) == d)
}

pub fn reg_allowed(t: &Target) -> Result<(), String> {
    let (h, p, key) = match t {
        Target::Key { hive, path } => (hive, path, true),
        Target::Value { hive, path, .. } => (hive, path, false),
        _ => return Err("it is not a registry entry".into()),
    };
    if h != "HKCU" && h != "HKLM" {
        return Err("only HKCU and HKLM are supported".into());
    }
    let l = p.to_lowercase();
    let parts: Vec<&str> = l.split('\\').collect();
    if parts.iter().any(|x| x.is_empty()) {
        return Err("it is not a full registry path".into());
    }
    if !key {
        return if parts.len() >= 2 { Ok(()) } else { Err("it is a top-level key".into()) };
    }
    let mut rest: &[&str] = match parts.as_slice() {
        ["software", r @ ..] => r,
        ["system", "gameconfigstore", "children", _] if h == "HKCU" => return Ok(()),
        _ => return Err("it is outside the Software area".into()),
    };
    if let ["classes", "virtualstore", "machine", "software", r @ ..] = rest {
        rest = r;
    }
    if let ["wow6432node", r @ ..] = rest {
        rest = r;
    }
    match rest {
        [] => Err("it is a top-level key".into()),
        // Inside Microsoft's area only these exact, per-program places.
        ["microsoft", "windows", "currentversion", "uninstall" | "app paths", _] => Ok(()),
        ["microsoft", "tracing", _] => Ok(()),
        ["microsoft", "radar", "heapleakdetection", "diagnosedapplications", _] => Ok(()),
        ["microsoft" | "windows" | "policies" | "classes" | "clients" | "wow6432node" | "registeredapplications", ..] => Err("it belongs to Windows".into()),
        [one] if SHARED_KEYS.contains(one) => Err("it is shared by many programs".into()),
        _ => Ok(()),
    }
}

fn values(k: &RegKey) -> Vec<(String, String)> {
    k.enum_values().flatten().filter(|(_, v)| matches!(v.vtype, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ)).map(|(n, v)| {
        let u: Vec<u16> = v.bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        (n, String::from_utf16_lossy(&u).trim_end_matches('\0').to_string())
    }).collect()
}

struct Out {
    v: Vec<Item>,
}
impl Out {
    fn key(&mut self, c: &Ctx, h: &str, p: &str, why: &str, sure: bool) {
        let t = Target::Key { hive: h.into(), path: p.into() };
        if c.allowed(&t).is_ok() && !self.v.iter().any(|i| i.target == t) && self.v.len() < 3000 {
            let d = hive(h).open_subkey(p).map(|k| (k.enum_keys().count(), k.enum_values().count())).unwrap_or((0, 0));
            self.v.push(Item { target: t, why: why.into(), sure, bytes: 0, detail: format!("{} subkeys, {} values", d.0, d.1) });
        }
    }
    fn value(&mut self, c: &Ctx, h: &str, p: &str, n: &str, data: &str, why: &str) {
        let t = Target::Value { hive: h.into(), path: p.into(), name: n.into() };
        if c.allowed(&t).is_ok() && !self.v.iter().any(|i| i.target == t) && self.v.len() < 3000 {
            self.v.push(Item { target: t, why: why.into(), sure: true, bytes: 0, detail: data.chars().take(120).collect() });
        }
    }
}

const DIR_VALUES: [&str; 14] = ["installdir", "install_dir", "install dir", "install directory", "instdir", "applicationpath", "install folder", "installlocation", "installpath", "targetdir", "path", "exe", "exepath", "executable"];

pub fn scan_registry(c: &Ctx) -> Vec<Item> {
    let mut o = Out { v: vec![] };
    for e in &c.entries {
        let id = e.path.rsplit('\\').next().unwrap_or("");
        let steam = c.game.source == "Steam" && id == format!("Steam App {}", c.game.app_id);
        // Same name but a different folder that still exists: that is another copy, not this one.
        let gone = e.dir.is_empty() || !Path::new(&e.dir).exists();
        if steam || e.dir == c.dir || (c.named(&e.name) && gone && c.twins().is_empty()) {
            o.key(c, e.hive, &e.path, "Its entry in Windows' list of installed apps", true);
        }
    }
    if let Some((co, p)) = &c.engine.unity {
        let k = format!("Software\\{co}\\{p}");
        if hive("HKCU").open_subkey(&k).is_ok() {
            o.key(c, "HKCU", &k, "Unity's settings for this game", true);
        }
    }
    for (h, r) in [("HKCU", "Software"), ("HKCU", "Software\\WOW6432Node"), ("HKLM", "SOFTWARE"), ("HKLM", "SOFTWARE\\WOW6432Node"),
        ("HKCU", "Software\\Classes\\VirtualStore\\MACHINE\\SOFTWARE"), ("HKCU", "Software\\Classes\\VirtualStore\\MACHINE\\SOFTWARE\\WOW6432Node")] {
        if let Ok(k) = hive(h).open_subkey(r) {
            software(c, &mut o, h, &k, r, 1);
        }
    }
    if c.level >= 1 {
        moderate(c, &mut o);
    }
    if c.level >= 2 {
        advanced(c, &mut o);
    }
    prune(o.v)
}

fn software(c: &Ctx, o: &mut Out, h: &str, k: &RegKey, path: &str, depth: u32) {
    // Safe: 2 levels, by name. Moderate: also values that point at the game. Advanced: 6 levels.
    let max = if c.level >= 2 { 6 } else { 2 };
    for n in k.enum_keys().flatten() {
        let low = n.to_lowercase();
        if depth == 1 && ["microsoft", "classes", "clients", "policies", "registeredapplications", "windows", "wow6432node"].contains(&low.as_str()) {
            continue;
        }
        let p = format!("{path}\\{n}");
        let shared = depth == 1 && SHARED_KEYS.contains(&low.as_str());
        if !shared && c.named(&n) {
            // Another copy of the same game uses this key too.
            o.key(c, h, &p, "Named after this game", c.twins().is_empty());
            continue;
        }
        let Ok(s) = k.open_subkey(&n) else { continue };
        if !shared && c.similar(&n) {
            o.key(c, h, &p, "Name looks similar, please check", false);
        }
        // The Unity editor's own settings: over a thousand, slow to read, and never a game's.
        let editor = p.to_lowercase().starts_with("software\\unity technologies");
        if (c.level >= 1 || depth == 2) && !editor {
            for (vn, d) in values(&s) {
                if c.points_here(&d) {
                    if depth >= 2 && DIR_VALUES.contains(&vn.to_lowercase().as_str()) {
                        o.key(c, h, &p, "Records where this game is installed", true);
                        break;
                    }
                    o.value(c, h, &p, &vn, &d, "Points to this game's folder");
                }
            }
        }
        if depth < max {
            software(c, o, h, &s, &p, depth + 1);
        }
    }
}

fn moderate(c: &Ctx, o: &mut Out) {
    let scan_names = |o: &mut Out, h: &str, p: &str, why: &str| {
        if let Ok(k) = hive(h).open_subkey(p) {
            for (n, _) in k.enum_values().flatten() {
                if c.points_here(n.trim_end_matches(".FriendlyAppName").trim_end_matches(".ApplicationCompany")) {
                    o.value(c, h, p, &n, "", why);
                }
            }
        }
    };
    for h in ["HKCU", "HKLM"] {
        for s in ["Layers", "Compatibility Assistant\\Store"] {
            scan_names(o, h, &format!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\{s}"), "Compatibility setting");
        }
        for w in ["SOFTWARE", "SOFTWARE\\WOW6432Node"] {
            let p = format!("{w}\\Microsoft\\Windows\\CurrentVersion\\App Paths");
            if let Ok(k) = hive(h).open_subkey(&p) {
                for n in k.enum_keys().flatten() {
                    if k.open_subkey(&n).is_ok_and(|s| values(&s).iter().any(|(_, d)| c.points_here(d))) {
                        o.key(c, h, &format!("{p}\\{n}"), "Program shortcut name", true);
                    }
                }
            }
            for r in ["Run", "RunOnce"] {
                let p = format!("{w}\\Microsoft\\Windows\\CurrentVersion\\{r}");
                if let Ok(k) = hive(h).open_subkey(&p) {
                    for (n, d) in values(&k) {
                        if c.points_here(&d) {
                            o.value(c, h, &p, &n, &d, "Starts with Windows");
                        }
                    }
                }
            }
        }
    }
    scan_names(o, "HKCU", "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache", "Remembered program name");
    scan_names(o, "HKCU", "Software\\Microsoft\\DirectX\\UserGpuPreferences", "Graphics card choice");
    let fw = "SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules";
    if let Ok(k) = hive("HKLM").open_subkey(fw) {
        for (n, d) in values(&k) {
            if d.split('|').filter_map(|x| x.strip_prefix("App=")).any(|a| c.points_here(a)) {
                o.value(c, "HKLM", fw, &n, &d, "Firewall rule");
            }
        }
    }
    let gc = "System\\GameConfigStore\\Children";
    if let Ok(k) = hive("HKCU").open_subkey(gc) {
        for n in k.enum_keys().flatten() {
            if k.open_subkey(&n).is_ok_and(|s| values(&s).iter().any(|(_, d)| c.points_here(d))) {
                o.key(c, "HKCU", &format!("{gc}\\{n}"), "Windows game bar record", true);
            }
        }
    }
}

fn advanced(c: &Ctx, o: &mut Out) {
    let stem = Path::new(&c.game.exe).file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    if stem.len() >= 4 && !GENERIC.contains(&stem.as_str()) && !c.others.iter().any(|g| Path::new(&g.exe).file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase() == stem)) {
        for w in ["SOFTWARE", "SOFTWARE\\WOW6432Node"] {
            let p = format!("{w}\\Microsoft\\Tracing");
            for n in hive("HKLM").open_subkey(&p).map(|k| k.enum_keys().flatten().collect::<Vec<_>>()).unwrap_or_default() {
                let l = n.to_lowercase();
                if l == format!("{stem}_rasapi32") || l == format!("{stem}_rasmancs") {
                    o.key(c, "HKLM", &format!("{p}\\{n}"), "Network trace record", true);
                }
            }
        }
        let p = "SOFTWARE\\Microsoft\\RADAR\\HeapLeakDetection\\DiagnosedApplications";
        for n in hive("HKLM").open_subkey(p).map(|k| k.enum_keys().flatten().collect::<Vec<_>>()).unwrap_or_default() {
            if n.to_lowercase() == format!("{stem}.exe") {
                o.key(c, "HKLM", &format!("{p}\\{n}"), "Memory diagnostic record", true);
            }
        }
    }
    // Windows stores these names with letters shifted by 13.
    let ua = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist";
    if let Ok(k) = hive("HKCU").open_subkey(ua) {
        for n in k.enum_keys().flatten() {
            let p = format!("{ua}\\{n}\\Count");
            for (v, _) in hive("HKCU").open_subkey(&p).map(|k| k.enum_values().flatten().collect::<Vec<_>>()).unwrap_or_default() {
                let plain: String = v.chars().map(|c| match c {
                    'a'..='z' => (((c as u8 - b'a' + 13) % 26) + b'a') as char,
                    'A'..='Z' => (((c as u8 - b'A' + 13) % 26) + b'A') as char,
                    c => c,
                }).collect();
                if c.points_here(&plain) {
                    o.value(c, "HKCU", &p, &v, &plain, "Windows' record of how often it was opened");
                }
            }
        }
    }
}

/// Drops entries that sit inside another listed entry.
fn prune(v: Vec<Item>) -> Vec<Item> {
    let id = |t: &Target| match t {
        Target::Key { hive, path } => (format!("{hive}\\{path}").to_lowercase(), true),
        Target::Value { hive, path, name } => (format!("{hive}\\{path}\\={name}").to_lowercase(), false),
        Target::Path(p) => (norm_path(p), true),
    };
    let ids: Vec<(String, bool)> = v.iter().map(|i| id(&i.target)).collect();
    v.iter().enumerate().filter(|(i, _)| {
        !ids.iter().enumerate().any(|(j, (o, container))| j != *i && *container && is_inside(&ids[*i].0, o) && (ids[*i].0 != *o || j < *i))
    }).map(|(_, x)| x.clone()).collect()
}

/// `saves`: places holding saves. `remove_saves`: the user chose to delete them.
pub fn scan_files(c: &Ctx, saves: &[PathBuf], remove_saves: bool) -> Vec<Item> {
    let k = known();
    let mut v: Vec<Item> = vec![];
    let mut push = |p: PathBuf, why: &str, sure: bool| {
        let p = PathBuf::from(p.to_string_lossy().replace('/', "\\"));
        let t = Target::Path(p.to_string_lossy().into_owned());
        if std::fs::symlink_metadata(&p).is_err() || c.allowed(&t).is_err() || v.iter().any(|i| i.target == t) {
            return;
        }
        v.push(Item { target: t, why: why.into(), sure, bytes: 0, detail: String::new() });
    };
    push(PathBuf::from(&c.game.install_dir), "The game itself", true);
    if remove_saves {
        for s in saves {
            push(s.clone(), "Save files you chose to delete", true);
        }
    }
    if !c.game.setup_dir.is_empty() {
        push(PathBuf::from(&c.game.setup_dir), "The game's setup, chosen by you", true);
    } else {
        for d in &c.setup_dirs {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                let stem = if e.path().is_dir() { n.clone() } else { e.path().file_stem().unwrap_or_default().to_string_lossy().into_owned() };
                let plain = clean_name(&stem).to_lowercase();
                if c.named(&stem) || c.named(&plain) || plain.strip_suffix(" new").is_some_and(|p| c.named(p)) {
                    push(e.path(), "The game's setup", true);
                } else if c.similar(&stem) {
                    push(e.path(), "Setup with a similar name, please check", false);
                }
            }
        }
    }
    let lone = c.twins().is_empty();
    if let Some((co, p)) = &c.engine.unity {
        push(k.local_low.join(co).join(p), "Unity's data folder for this game", lone);
    }
    if let Some(p) = &c.engine.unreal {
        push(k.local.join(p), "Unreal's data folder for this game", lone);
    }
    let my_games = k.documents.join("My Games");
    let roots = [&k.roaming, &k.local, &k.local_low, &k.documents, &my_games, &k.saved_games, &k.program_data, &k.public_documents, &k.program_files, &k.program_files_x86, &k.start_menu, &k.common_start_menu];
    let dirs: Vec<std::fs::DirEntry> = roots.iter().flat_map(|r| std::fs::read_dir(r).into_iter().flatten().flatten()).collect();
    let found = par(&dirs, |e| {
        let mut o = vec![];
        let n = e.file_name().to_string_lossy().into_owned();
        if !e.metadata().is_ok_and(|m| m.is_dir()) || ["microsoft", "packages", "temp", "windows", "common files", "windowsapps"].contains(&n.to_lowercase().as_str()) {
            return o;
        }
        if c.named(&n) {
            o.push((e.path(), "Folder with this game's name", lone));
            return o;
        }
        if c.similar(&n) {
            o.push((e.path(), "Folder with a similar name, please check", false));
        }
        if c.level >= 1 {
            for f in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                let short = norm(&f.file_name().to_string_lossy()).len() < 5;
                if c.named(&f.file_name().to_string_lossy()) && !short && f.metadata().is_ok_and(|m| m.is_dir()) {
                    o.push((f.path(), "Folder with this game's name", lone));
                }
            }
        }
        o
    });
    for (p, why, sure) in found.into_iter().flatten() { push(p, why, sure) }
    for (root, depth) in [(&k.desktop, 0), (&k.public_desktop, 0), (&k.start_menu, 2), (&k.common_start_menu, 2), (&k.roaming.join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar"), 0)] {
        let l = shortcuts(root, depth);
        for (p, here) in l.iter().zip(par(&l, |p| shortcut_points_here(p, c))) {
            let p = p.clone();
            if here {
                push(p, "Shortcut", true);
            }
        }
    }
    if c.game.source == "Steam" && !c.game.app_id.is_empty() {
        for l in crate::steam::libraries() {
            push(l.join("steamapps\\shadercache").join(&c.game.app_id), "Steam's shader cache", true);
            push(l.join("steamapps\\workshop\\content").join(&c.game.app_id), "Workshop downloads", true);
        }
    }
    if c.level >= 2 && !c.game.exe.is_empty() {
        let exe = Path::new(&c.game.exe).file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let shared_exe = c.others.iter().any(|g| Path::new(&g.exe).file_name().is_some_and(|x| x.to_string_lossy().to_lowercase() == exe));
        for (d, why) in [(k.windows.join("Prefetch"), "Windows start-up cache"), (k.local.join("CrashDumps"), "Crash dump")] {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if n.starts_with(&format!("{exe}-")) || n.starts_with(&format!("{exe}.")) {
                    push(e.path(), why, !shared_exe);
                }
            }
        }
    }
    let mut v = prune(v);
    if !remove_saves {
        // Keep the user's saves: hide anything that contains them, except the game folder,
        // which the caller only allows once those saves are backed up.
        v.retain(|i| {
            let Target::Path(p) = &i.target else { return true };
            let n = norm_path(p);
            n == c.dir || !saves.iter().any(|s| is_inside(&np(s), &n) || is_inside(&n, &np(s)))
        });
    }
    for i in &mut v {
        if let Target::Path(p) = &i.target {
            let (b, n) = dir_size(Path::new(p));
            i.bytes = b;
            i.detail = if n == 1 { fmt_bytes(b) } else { format!("{} in {n} files", fmt_bytes(b)) };
        }
    }
    v
}

pub fn shortcuts(d: &Path, depth: u32) -> Vec<PathBuf> {
    let mut v = vec![];
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() && depth > 0 && !is_link(&m) {
            v.extend(shortcuts(&e.path(), depth - 1));
        } else if m.is_file() && m.len() < 64 << 10 && e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("url")) {
            v.push(e.path());
        }
    }
    v
}

/// Shortcut files contain the target path as plain or 16-bit text.
fn shortcut_points_here(p: &Path, c: &Ctx) -> bool {
    let b = std::fs::read(p).unwrap_or_default();
    let ansi = String::from_utf8_lossy(&b).to_lowercase();
    if !c.game.app_id.is_empty() && ansi.lines().any(|l| l.trim_end().ends_with(&format!("rungameid/{}", c.game.app_id))) {
        return true;
    }
    let want = format!("{}\\", c.dir);
    let u16s = |o: usize| String::from_utf16_lossy(&b.get(o..).unwrap_or(&[]).chunks_exact(2).map(|x| u16::from_le_bytes([x[0], x[1]])).collect::<Vec<_>>()).to_lowercase();
    ansi.contains(&want) || u16s(0).contains(&want) || u16s(1).contains(&want)
}

const HIVES: [(&str, &str); 2] = [("HKCU", "HKEY_CURRENT_USER"), ("HKLM", "HKEY_LOCAL_MACHINE")];

/// Writes a normal .reg file: double-clicking it puts everything back.
pub fn export_reg(ts: &[Target], file: &Path) -> Result<(), String> {
    fn val(o: &mut String, n: &str, v: &winreg::RegValue) {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let name = if n.is_empty() { "@".to_string() } else { format!("\"{}\"", esc(n)) };
        let hex: Vec<String> = v.bytes.iter().map(|b| format!("{b:02x}")).collect();
        o.push_str(&format!("{name}=hex({:x}):{}\r\n", v.vtype.clone() as u32, hex.join(",")));
    }
    fn tree(o: &mut String, k: &RegKey, full: &str) -> Result<(), String> {
        o.push_str(&format!("\r\n[{full}]\r\n"));
        for x in k.enum_values() {
            let (n, v) = x.map_err(|e| format!("Could not read {full}: {e}"))?;
            val(o, &n, &v);
        }
        for x in k.enum_keys() {
            let n = x.map_err(|e| format!("Could not read {full}: {e}"))?;
            let s = k.open_subkey(&n).map_err(|e| format!("Could not read {full}\\{n}: {e}"))?;
            tree(o, &s, &format!("{full}\\{n}"))?;
        }
        Ok(())
    }
    let mut o = String::from("Windows Registry Editor Version 5.00\r\n");
    for t in ts {
        let long = |h: &str| HIVES.iter().find(|x| x.0 == h).map(|x| x.1).unwrap_or("HKEY_CURRENT_USER");
        match t {
            Target::Key { hive: h, path } => {
                let k = hive(h).open_subkey(path).map_err(|e| format!("Could not read {h}\\{path}: {e}"))?;
                tree(&mut o, &k, &format!("{}\\{path}", long(h)))?;
            }
            Target::Value { hive: h, path, name } => {
                let v = hive(h).open_subkey(path).and_then(|k| k.get_raw_value(name)).map_err(|e| format!("Could not read {h}\\{path}: {e}"))?;
                o.push_str(&format!("\r\n[{}\\{path}]\r\n", long(h)));
                val(&mut o, name, &v);
            }
            _ => {}
        }
    }
    let mut b = vec![0xff, 0xfe];
    b.extend(o.encode_utf16().flat_map(|u| u.to_le_bytes()));
    if let Some(p) = file.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(file, b).map_err(|e| format!("Could not write the registry backup: {e}"))
}

#[derive(Debug, PartialEq, Clone, Serialize, Deserialize)]
pub enum Outcome {
    Done,
    NeedsAdmin,
    Failed(String),
}

/// Removes one item. Shared places are refused here as well, not only in the scan.
pub fn remove(t: &Target, recycle: bool) -> Outcome {
    let guard = match t {
        Target::Path(p) => path_allowed(p),
        t => reg_allowed(t),
    };
    if let Err(e) = guard {
        return Outcome::Failed(format!("Left alone: {e}."));
    }
    if !t.exists() {
        return Outcome::Done;
    }
    let r = match t {
        Target::Key { hive: h, path } => {
            let (p, n) = path.rsplit_once('\\').unwrap_or(("", path));
            hive(h).open_subkey_with_flags(p, KEY_READ | KEY_WRITE).and_then(|k| k.delete_subkey_all(n))
        }
        Target::Value { hive: h, path, name } => hive(h).open_subkey_with_flags(path, KEY_SET_VALUE).and_then(|k| k.delete_value(name)),
        Target::Path(p) if recycle => return to_recycle_bin(p),
        Target::Path(p) => delete_forever(Path::new(p)),
    };
    match r {
        Ok(()) => Outcome::Done,
        Err(_) if !t.exists() => Outcome::Done,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && t.needs_admin_when_denied() => Outcome::NeedsAdmin,
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

fn delete_forever(p: &Path) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(p)?;
    if m.is_dir() && !is_link(&m) {
        // Read-only files stop a plain delete, so clear that mark first. Links are not followed.
        let mut st = vec![p.to_path_buf()];
        while let Some(d) = st.pop() {
            for e in std::fs::read_dir(&d)?.flatten() {
                let Ok(m) = e.metadata() else { continue };
                if is_link(&m) { continue }
                if m.is_dir() { st.push(e.path()) } else { writable(&e.path(), &m) }
            }
        }
        std::fs::remove_dir_all(p)
    } else if m.is_dir() {
        std::fs::remove_dir(p) // a link to a folder: remove the link, not what it points to
    } else {
        writable(p, &m);
        std::fs::remove_file(p)
    }
}

#[allow(clippy::permissions_set_readonly_false)]
fn writable(p: &Path, m: &std::fs::Metadata) {
    let mut q = m.permissions();
    if q.readonly() {
        q.set_readonly(false);
        let _ = std::fs::set_permissions(p, q);
    }
}

fn to_recycle_bin(p: &str) -> Outcome {
    use windows_sys::Win32::UI::Shell::*;
    let mut w = wide(p);
    w.push(0);
    unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = w.as_ptr();
        // Windows still asks if something is too big for the Recycle Bin.
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING) as _;
        let r = SHFileOperationW(&mut op);
        if std::fs::symlink_metadata(p).is_err() {
            return Outcome::Done;
        }
        match r {
            _ if op.fAnyOperationsAborted != 0 => Outcome::Failed("Stopped, so it was left in place.".into()),
            5 | 0x78 => Outcome::NeedsAdmin,
            0x20 => Outcome::Failed("A program is still using it.".into()),
            c => Outcome::Failed(format!("Windows could not move it to the Recycle Bin (code {c:#x}). A program may still be using it.")),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Job {
    items: Vec<Target>,
    recycle: bool,
}

pub fn sha256(b: &[u8]) -> String {
    use windows_sys::Win32::Security::Cryptography::*;
    let mut h = [0u8; 32];
    let r = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, b.as_ptr(), b.len() as u32, h.as_mut_ptr(), 32) };
    assert!(r >= 0, "Windows hashing failed");
    h.iter().map(|x| format!("{x:02x}")).collect()
}

/// Runs the ticked items that need administrator rights in one go, after Windows' own prompt.
pub fn remove_as_admin(items: &[Target], recycle: bool) -> Result<Vec<Outcome>, String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Shell::*;
    let f = crate::config::data_dir().join(format!("admin-job-{}.json", std::process::id()));
    let out = f.with_extension("done");
    let b = serde_json::to_vec(&Job { items: items.to_vec(), recycle }).map_err(|e| e.to_string())?;
    std::fs::write(&f, &b).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&out);
    let exe = wide(&std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy());
    // The fingerprint stops another program from swapping the list before it runs.
    let args = wide(&format!("--elevated \"{}\" {}", f.display(), sha256(&b)));
    let verb = wide("runas");
    let ok = unsafe {
        let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
        i.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = SEE_MASK_NOCLOSEPROCESS;
        i.lpVerb = verb.as_ptr();
        i.lpFile = exe.as_ptr();
        i.lpParameters = args.as_ptr();
        let ok = ShellExecuteExW(&mut i) != 0 && !i.hProcess.is_null();
        if ok {
            WaitForSingleObject(i.hProcess, INFINITE);
            CloseHandle(i.hProcess);
        }
        ok
    };
    let r = std::fs::read(&out).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let _ = std::fs::remove_file(&f);
    let _ = std::fs::remove_file(&out);
    if !ok {
        return Err("Administrator permission was not given, so those items were left in place.".into());
    }
    r.ok_or("The administrator step did not finish.".into())
}

/// Entry point of the elevated helper.
pub fn elevated_main(job: &str, hash: &str) {
    let b = std::fs::read(job).unwrap_or_default();
    if sha256(&b) != hash {
        return;
    }
    let Ok(j) = serde_json::from_slice::<Job>(&b) else { return };
    let r: Vec<Outcome> = j.items.iter().map(|t| if t.needs_admin_when_denied() { remove(t, j.recycle) } else { Outcome::Failed("Not an administrator item.".into()) }).collect();
    let _ = std::fs::write(Path::new(job).with_extension("done"), serde_json::to_vec(&r).unwrap_or_default());
}

/// Is anything from this folder running? Checked once, when asked.
pub fn running_in(dir: &str) -> Vec<String> {
    let d = norm_path(dir);
    crate::track::processes().into_iter().filter(|(_, p)| is_inside(&norm_path(p), &d)).map(|(_, p)| Path::new(&p).file_name().unwrap_or_default().to_string_lossy().into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(p: &str) -> Target {
        Target::Key { hive: "HKLM".into(), path: p.into() }
    }
    #[test]
    fn shared_registry_is_refused() {
        for p in ["SOFTWARE", "SOFTWARE\\Microsoft", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall", "SOFTWARE\\WOW6432Node", "SOFTWARE\\WOW6432Node\\Valve",
            "SOFTWARE\\Classes\\foo", "SYSTEM\\CurrentControlSet", "SYSTEM", "SOFTWARE\\Valve", "SOFTWARE\\\\x", "", "SOFTWARE\\Classes\\VirtualStore\\MACHINE\\SOFTWARE", "SOFTWARE\\WOW6432Node\\Microsoft\\Windows"] {
            assert!(reg_allowed(&key(p)).is_err(), "{p}");
            assert!(matches!(remove(&key(p), true), Outcome::Failed(_)), "{p}");
        }
        for p in ["SOFTWARE\\Studio\\Game", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Game_is1", "SOFTWARE\\WOW6432Node\\GOG.com\\Games\\123"] {
            assert!(reg_allowed(&key(p)).is_ok(), "{p}");
        }
    }
    #[test]
    fn shared_folders_are_refused() {
        let k = known();
        for p in ["C:\\", "C:", "H:\\", "\\\\server\\x", "C:\\Windows\\System32", "C:\\Windows", "C:\\Users", "C:\\a\\..\\b", "relative", ""] {
            assert!(path_allowed(p).is_err(), "{p}");
        }
        for p in [&k.home, &k.roaming, &k.local_low, &k.documents, &k.program_files, &k.documents.join("My Games")] {
            assert!(path_allowed(&p.to_string_lossy()).is_err(), "{}", p.display());
        }
        assert!(path_allowed("H:\\Games\\Some Game").is_ok());
    }
    #[test]
    fn prune_drops_nested() {
        let i = |t: Target| Item { target: t, why: String::new(), sure: true, bytes: 0, detail: String::new() };
        let v = prune(vec![i(Target::Path("H:\\a\\b".into())), i(Target::Path("H:\\a\\b\\c".into())), i(Target::Path("H:\\a\\bc".into())),
            i(key("SOFTWARE\\S\\G")), i(Target::Value { hive: "HKLM".into(), path: "SOFTWARE\\S\\G\\x".into(), name: "n".into() }), i(Target::Value { hive: "HKLM".into(), path: "SOFTWARE\\S".into(), name: "n".into() })]);
        assert_eq!(v.len(), 4);
    }
}
