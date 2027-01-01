//! Finds installed games. Reads launcher records and lists the game folders once per
//! refresh; a folder is only searched for its .exe the first time or after it changes.
use crate::config::Settings;
use crate::db::Game;
use crate::savedb;
use crate::util::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use winreg::RegKey;
use winreg::enums::*;

#[derive(Clone, Default, Debug)]
pub struct UninstallEntry {
    pub hive: &'static str,
    pub path: String,
    pub name: String,
    pub dir: String,
    pub cmd: String,
    pub publisher: String,
    pub version: String,
}

pub const UNINSTALL_KEYS: [(&str, &str); 3] = [
    ("HKLM", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
    ("HKLM", "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
    ("HKCU", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
];

pub fn hive(h: &str) -> RegKey {
    RegKey::predef(if h == "HKLM" { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER })
}

pub fn uninstall_entries() -> Vec<UninstallEntry> {
    let mut v = vec![];
    for (h, p) in UNINSTALL_KEYS {
        let Ok(k) = hive(h).open_subkey(p) else { continue };
        for n in k.enum_keys().flatten() {
            let Ok(s) = k.open_subkey(&n) else { continue };
            let g = |x: &str| s.get_value::<String, _>(x).unwrap_or_default();
            let name = g("DisplayName");
            if !name.is_empty() {
                v.push(UninstallEntry { hive: h, path: format!("{p}\\{n}"), name, dir: norm_path(&g("InstallLocation")), cmd: g("UninstallString"), publisher: g("Publisher"), version: g("DisplayVersion") });
            }
        }
    }
    v
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Programs that ship with games but are never the game.
/// Launchers and tools: hidden from the start, and while hidden their time is not counted.
pub const NOT_GAMES: [&str; 15] = ["mod manager", "modding", "moding", "games launcher", "wallpaper engine", "fix repair", "soundtrack", "dedicated server", "ubisoft connect", "ubisoft game launcher", "battle.net", "ea desktop", "gog galaxy", "riot client", "social club"];
pub fn counts(g: &Game) -> bool {
    let l = g.name.to_lowercase();
    !(g.hidden && NOT_GAMES.iter().any(|x| l.contains(x)))
}

/// Names (lower case) that may not be shown: every installed copy is hidden or, with none installed, any old one is.
pub fn secret_names(games: &[Game]) -> std::collections::HashSet<String> {
    // Installed copies, open ones among them, and whether any copy is hidden.
    let mut m: HashMap<String, (u32, u32, bool)> = HashMap::new();
    for g in games {
        let x = m.entry(g.name.to_lowercase()).or_default();
        x.0 += g.installed as u32;
        x.1 += (g.installed && !g.hidden) as u32;
        x.2 |= g.hidden;
    }
    m.into_iter().filter(|(_, (all, open, any))| if *all > 0 { *open == 0 } else { *any }).map(|x| x.0).collect()
}
/// A search brings up a hidden game only by the start of its name, four letters or more, so it doesn't turn up by chance.
/// `q` has been through `norm`.
pub fn finds_hidden(q: &str, name: &str) -> bool {
    let n = norm(name);
    !q.is_empty() && (n == q || q.chars().count() >= 4 && n.starts_with(q))
}

pub fn is_helper_exe(stem: &str) -> bool {
    let s = stem.to_lowercase();
    ["unins", "setup", "install", "crash", "redist", "dxweb", "dotnet", "oalinst", "prereq", "cefprocess", "subprocess", "helper", "7z", "report", "touchup", "cleanup", "activation", "updater", "patcher", "vc_", "vcredist", "quicksfv", "python", "ffmpeg", "bepinex", "notification", "webhelper", "diagnostic", "benchmark"]
        .iter().any(|b| s.contains(b))
}

const SKIP_DIRS: [&str; 16] = ["_redist", "redist", "redistributables", "__installer", "_commonredist", "commonredist", "directx", "support", "engine", "bepinex", "monobleedingedge", "mods", "backup", "d3d12", "easyanticheat", "battleye"];

/// Picks the program that starts the game: at most 4 folders deep, 400 folders in total.
pub fn find_exe(dir: &Path, name: &str, hints: &[String]) -> Option<PathBuf> {
    let want = norm(name);
    let folder = norm(&clean_name(&dir.file_name().unwrap_or_default().to_string_lossy()));
    let initials: String = name.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).flat_map(|c| c.to_lowercase()).collect();
    let hints: Vec<String> = hints.iter().map(|h| norm_path(&h.replace("<base>", ""))).collect();
    let mut q = VecDeque::from([(dir.to_path_buf(), 0)]);
    let (mut best, mut seen): (Option<(i64, PathBuf)>, _) = (None, 0);
    while let Some((d, depth)) = q.pop_front() {
        seen += 1;
        if seen > 400 {
            break;
        }
        let mut exes = vec![];
        let mut names = HashSet::new();
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            let n = e.file_name().to_string_lossy().to_lowercase();
            if m.is_dir() {
                if depth < 4 && !is_link(&m) && !SKIP_DIRS.contains(&n.as_str()) {
                    q.push_back((e.path(), depth + 1));
                }
                names.insert(n);
            } else if let Some(s) = n.strip_suffix(".exe") {
                if !is_helper_exe(s) {
                    exes.push((s.to_string(), e.path(), m.len()));
                }
            }
        }
        for (stem, p, len) in exes {
            let bare = stem.trim_end_matches("-shipping").trim_end_matches("-win64").trim_end_matches("-wingdk");
            let n = norm(bare);
            let mut s: i64 = -8 * depth + (((len >> 20) + 1) as f64).log2() as i64;
            if n == want || n == folder {
                s += 60;
            } else if n.len() > 2 && (want.contains(&n) || n.contains(&want) || folder.contains(&n)) {
                s += 35;
            } else if initials.len() > 1 && n.starts_with(&initials) {
                s += 20;
            }
            if names.contains(&format!("{stem}_data")) {
                s += 50;
            }
            if stem.ends_with("-shipping") {
                s += 25;
            }
            if hints.iter().any(|h| !h.is_empty() && np(&p).ends_with(h.as_str())) {
                s += 45;
            }
            if ["launcher", "server", "editor", "config", "settings", "tool", "modmanager", "trainer"].iter().any(|b| stem.contains(b)) {
                s -= 40;
            }
            if best.as_ref().is_none_or(|b| s > b.0) {
                best = Some((s, p));
            }
        }
    }
    best.map(|b| b.1)
}

struct Found {
    g: Game,
    named: bool,
    /// Found outside the game folders: kept only if its program is one the database knows.
    strict: bool,
}

pub struct Scan {
    pub games: Vec<Game>,
    /// Not installed, but a store knows its hours.
    pub away: Vec<Game>,
    pub searched: usize,
    pub ms: u128,
}

/// `from`: which download became which game folder.
pub fn scan(s: &Settings, old: &[Game], from: &HashMap<String, String>) -> Scan {
    let t0 = std::time::Instant::now();
    let mut v: Vec<Found> = vec![];
    let entries = uninstall_entries();
    let before = old;
    // EA's cache is large, so it is read next to everything else.
    let mut ea_read = Some(std::thread::spawn(|| crate::hours::ea(&crate::util::known().local)));
    let mut ea: Option<Vec<crate::hours::Hours>> = None;
    let old: HashMap<&str, &Game> = old.iter().map(|g| (g.key.as_str(), g)).collect();

    fn push(v: &mut Vec<Found>, name: &str, source: &str, dir: &str, named: bool) -> Option<usize> {
        let mut dir = dir.trim().trim_matches('"').replace('/', "\\");
        if let Some(c) = dir.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        let dir = dir.trim_end_matches('\\').to_string();
        let key = norm_path(&dir);
        // A drive root or an empty record is never a game folder.
        if key.len() < 4 || !Path::new(&dir).is_dir() || v.iter().any(|f| f.g.key == key) {
            return None;
        }
        v.push(Found { g: Game { key, name: name.trim().to_string(), source: source.into(), install_dir: dir, installed: true, ..Default::default() }, named, strict: false });
        Some(v.len() - 1)
    }

    // Versions the stores wrote down, by game folder.
    let mut vers: HashMap<String, String> = HashMap::new();
    let mut builds: HashMap<String, String> = HashMap::new();
    let times = crate::steam::play_times();
    let epic = epic_times(&known().local);
    let epic_dirs = epic_installs(&known().local);
    let mut epic_names: Option<HashMap<String, String>> = None;
    let mut epic_here = std::collections::HashSet::new();
    let mut gog = None;
    for a in crate::steam::apps() {
        if let Some(i) = push(&mut v, &a.name, "Steam", &a.dir.to_string_lossy(), true) {
            let g = &mut v[i].g;
            g.size = a.size;
            g.launch = format!("steam://rungameid/{}", a.id);
            g.uninstall = format!("steam://uninstall/{}", a.id);
            let t = times.get(&a.id).copied().unwrap_or_default();
            g.steam_minutes = t.0;
            g.store_at = t.2;
            g.last_played = a.last_played.max(t.1);
            g.app_id = a.id;
            builds.insert(g.key.clone(), a.build);
        }
    }
    // Epic: one small JSON file per installed game.
    for e in std::fs::read_dir(known().program_data.join("Epic\\EpicGamesLauncher\\Data\\Manifests")).into_iter().flatten().flatten() {
        if e.path().extension().is_none_or(|x| x != "item") {
            continue;
        }
        let Ok(j) = serde_json::from_slice::<serde_json::Value>(&std::fs::read(e.path()).unwrap_or_default()) else { continue };
        let t = |k: &str| j[k].as_str().unwrap_or("").to_string();
        if let Some(i) = push(&mut v, &t("DisplayName"), "Epic", &t("InstallLocation"), true) {
            v[i].g.launch = format!("com.epicgames.launcher://apps/{}?action=launch&silent=true", t("AppName"));
            vers.insert(v[i].g.key.clone(), t("AppVersionString"));
            v[i].g.size = j["InstallSize"].as_u64().unwrap_or(0);
            let x = Path::new(&v[i].g.install_dir).join(t("LaunchExecutable"));
            if x.is_file() {
                v[i].g.exe = x.to_string_lossy().into_owned();
            }
        }
    }
    // Epic's newer launcher leaves only its uninstall entries.
    for x in entries.iter().filter(|x| x.path.contains("\\EpicGames-")) {
        let Ok(d) = std::fs::canonicalize(&x.dir) else { continue };
        push(&mut v, &x.name, "Epic", d.to_string_lossy().trim_start_matches("\\\\?\\"), true);
    }
    let lm = hive("HKLM");
    let mut gog_ids: HashMap<String, String> = HashMap::new();
    for root in ["SOFTWARE\\WOW6432Node\\GOG.com\\Games", "SOFTWARE\\GOG.com\\Games"] {
        let Ok(k) = lm.open_subkey(root) else { continue };
        for n in k.enum_keys().flatten() {
            let Ok(s) = k.open_subkey(&n) else { continue };
            let g = |x: &str| s.get_value::<String, _>(x).unwrap_or_default();
            if !g("dependsOn").is_empty() {
                continue; // DLC
            }
            if let Some(i) = push(&mut v, &g("gameName"), "GOG", &g("path"), true) {
                vers.insert(v[i].g.key.clone(), g("ver"));
                gog_ids.insert(v[i].g.key.clone(), n.clone());
                if Path::new(&g("exe")).is_file() {
                    v[i].g.exe = g("exe");
                }
            }
        }
    }
    for root in ["SOFTWARE\\WOW6432Node\\EA Games", "SOFTWARE\\EA Games", "SOFTWARE\\WOW6432Node\\Origin Games", "SOFTWARE\\Origin Games"] {
        let Ok(k) = lm.open_subkey(root) else { continue };
        for n in k.enum_keys().flatten() {
            let Ok(s) = k.open_subkey(&n) else { continue };
            let g = |x: &str| s.get_value::<String, _>(x).unwrap_or_default();
            let name = [g("DisplayName"), n.clone()].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
            push(&mut v, &name, "EA", &g("Install Dir"), true);
        }
    }
    if let Ok(k) = lm.open_subkey("SOFTWARE\\WOW6432Node\\Ubisoft\\Launcher\\Installs") {
        for n in k.enum_keys().flatten() {
            let dir = k.open_subkey(&n).and_then(|s| s.get_value::<String, _>("InstallDir")).unwrap_or_default();
            let name = Path::new(&dir).file_name().unwrap_or_default().to_string_lossy().into_owned();
            if let Some(i) = push(&mut v, &name, "Ubisoft", &dir, true) {
                v[i].g.launch = format!("uplay://launch/{n}/0");
            }
        }
    }
    for e in &entries {
        let id = e.path.rsplit('\\').next().unwrap_or("");
        if let Some(p) = id.strip_prefix("Riot Game ").filter(|p| !p.starts_with("Riot_Client")) {
            if let Some(i) = push(&mut v, &e.name, "Riot", &e.dir, true) {
                let (exe, _) = split_cmd(&e.cmd);
                if let Some((prod, line)) = p.split_once('.') {
                    v[i].g.launch = format!("\"{exe}\" --launch-product={prod} --launch-patchline={line}");
                }
            }
        }
    }
    for d in 'A'..='Z' {
        for e in std::fs::read_dir(format!("{d}:\\XboxGames")).into_iter().flatten().flatten() {
            let c = e.path().join("Content");
            if c.join("MicrosoftGame.config").is_file() {
                if let Some(i) = push(&mut v, &e.file_name().to_string_lossy(), "Xbox", &c.to_string_lossy(), true) {
                    let h = c.join("gamelaunchhelper.exe");
                    if h.is_file() {
                        v[i].g.launch = format!("\"{}\"", h.display());
                    }
                }
            }
        }
    }
    // The user's own game folders: one level, names only.
    let backup = norm_path(&s.backup_dir);
    let mut roots: VecDeque<(String, bool)> = s.game_dirs.iter().map(|d| (d.clone(), false)).collect();
    while let Some((root, sub)) = roots.pop_front() {
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            let k = np(&e.path());
            if !m.is_dir() || k == backup || k.ends_with(crate::extract::PART) || v.iter().any(|f| is_inside(&f.g.key, &k) || is_inside(&k, &f.g.key)) {
                continue;
            }
            let dir = e.path().to_string_lossy().into_owned();
            // "f" or "1" is a drawer holding games, not a game. Its contents start out hidden.
            if !sub && norm(&e.file_name().to_string_lossy()).chars().count() < 2 {
                roots.push_back((dir, true));
                continue;
            }
            let reg = entries.iter().find(|x| x.dir == k);
            let name = clean_name(&reg.map(|x| x.name.clone()).unwrap_or_else(|| e.file_name().to_string_lossy().into_owned()));
            let source = if e.path().join(".egstore").is_dir() || epic_dirs.contains_key(&k) { "Epic" } else { "Folder" };
            if let Some(i) = push(&mut v, &name, source, &dir, false) {
                v[i].g.hidden = sub;
            }
        }
    }
    // Installed programs outside those folders count when the save database knows them as a game.
    let outside: Vec<&UninstallEntry> = entries.iter().filter(|x| x.dir.len() > 3 && !v.iter().any(|f| is_inside(&f.g.key, &x.dir) || is_inside(&x.dir, &f.g.key))).collect();

    let names: HashSet<String> = v.iter().map(|f| norm(&f.g.name)).chain(outside.iter().map(|x| norm(&x.name))).collect();
    let ids: HashSet<&str> = v.iter().map(|f| f.g.app_id.as_str()).filter(|x| !x.is_empty()).collect();
    let folders: HashSet<String> = v.iter().filter(|f| !f.named).map(|f| Path::new(&f.g.install_dir).file_name().unwrap_or_default().to_string_lossy().to_lowercase()).collect();
    let info = savedb::select(|n, id, d, _| names.contains(n) || (!id.is_empty() && ids.contains(id)) || (!d.is_empty() && d.split('|').any(|x| folders.contains(&x.to_lowercase()))));
    let by_name: HashMap<String, &savedb::Entry> = info.iter().map(|e| (norm(&e.title), e)).collect();
    let by_id: HashMap<&str, &savedb::Entry> = info.iter().filter(|e| !e.steam.is_empty()).map(|e| (e.steam.as_str(), e)).collect();
    for x in outside {
        if by_name.contains_key(&norm(&x.name)) && !is_helper_exe(&x.name) {
            if let Some(i) = push(&mut v, &clean_name(&x.name), "Folder", &x.dir.clone(), false) {
                v[i].strict = true;
            }
        }
    }

    let setups: Vec<String> = s.setup_dirs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let mut searched = 0;
    let mut out = vec![];
    for mut f in v {
        let g = &mut f.g;
        let dir = PathBuf::from(&g.install_dir);
        let fold = dir.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let known_as = by_id.get(g.app_id.as_str()).copied().or_else(|| by_name.get(&norm(&g.name)).copied()).or_else(|| {
            let mut m = info.iter().filter(|e| e.dirs.iter().any(|d| d.to_lowercase() == fold));
            let a = m.next()?;
            m.next().is_none().then_some(a)
        });
        g.dir_mtime = mtime(&dir);
        let prev = old.get(g.key.as_str());
        if g.exe.is_empty() {
            match prev {
                Some(p) if p.dir_mtime == g.dir_mtime && !p.exe.is_empty() && Path::new(&p.exe).is_file() => g.exe = p.exe.clone(),
                _ => {
                    searched += 1;
                    let hints = known_as.map(|e| e.launch.clone()).unwrap_or_default();
                    if let Some(x) = find_exe(&dir, &g.name, &hints) {
                        g.exe = x.to_string_lossy().into_owned();
                    }
                }
            }
        }
        if g.exe.is_empty() && !f.named {
            continue; // no program inside: mods, notes, leftovers
        }
        if f.strict && !(has_game_files(&g.exe) && known_as.is_some_and(|e| e.launch.iter().any(|l| g.key.len() > 3 && np(Path::new(&g.exe)).ends_with(&norm_path(&l.replace("<base>", "")))))) {
            continue;
        }
        let found;
        let known_as = match known_as {
            None if !f.named && prev.is_none() => {
                found = savedb::by_exe(Path::new(&g.exe));
                found.as_ref()
            }
            None if !f.named => {
                g.name = prev.map(|p| p.name.clone()).unwrap_or_default();
                None
            }
            k => k,
        };
        let l = g.name.to_lowercase();
        g.hidden |= NOT_GAMES.iter().any(|x| l.contains(x));
        if let (false, Some(e)) = (f.named, known_as) {
            // Same letters, nicer spelling ("REPO" -> "R.E.P.O."), or a folder name that belongs to one game only.
            if !g.hidden && (norm(&e.title) == norm(&g.name) || !entries.iter().any(|x| x.dir == g.key)) {
                g.name = e.title.clone();
            }
        }
        if g.source == "Epic" && g.launch.is_empty() {
            if let Some(app) = epic_app_name(&dir) {
                g.launch = format!("com.epicgames.launcher://apps/{app}?action=launch&silent=true");
            }
        }
        if g.source == "Epic" {
            let known = entries.iter().find(|x| x.dir == g.key).and_then(|x| epic_id(&x.cmd));
            let id = epic_id(&g.launch).or(known).or_else(|| epic_dirs.get(&g.key).cloned())
                .or_else(|| epic_names.get_or_insert_with(|| epic_titles(&crate::util::known().local)).get(&norm(&g.name)).cloned());
            if let Some(s) = id.as_ref().and_then(|i| epic.get(i)) {
                g.steam_minutes = s.0 / 60;
                g.store_at = s.1;
            }
            epic_here.extend(id);
        }
        let time = match g.source.as_str() {
            "GOG" => gog.get_or_insert_with(crate::hours::gog_times).get(gog_ids.get(&g.key).map_or("", |x| x)).copied(),
            "EA" => crate::hours::ea_time(ea.get_or_insert_with(|| ea_read.take().and_then(|t| t.join().ok()).unwrap_or_default()), &g.name),
            _ => None,
        };
        if let Some(s) = time { (g.steam_minutes, g.store_at) = (s.0 / 60, s.1) }
        g.name = g.name.replace(['™', '®'], "").trim().to_string();
        if g.uninstall.is_empty() {
            if let Some(x) = entries.iter().find(|x| x.dir == g.key) {
                g.uninstall = x.cmd.clone();
            }
        }
        g.studio = match prev {
            Some(p) if p.dir_mtime == g.dir_mtime && !p.studio.is_empty() => p.studio.clone(),
            _ => studio(g, &entries),
        };
        // Looked up again only when the game's files changed or a store reports something new.
        let store = vers.get(&g.key).cloned().unwrap_or_default();
        let build = builds.get(&g.key).cloned().unwrap_or_default();
        g.ver_mark = crate::version::mark(g) + build.parse::<i64>().unwrap_or(0) + store.bytes().map(i64::from).sum::<i64>();
        g.version = match prev {
            Some(p) if p.ver_mark == g.ver_mark && !p.version.is_empty() => p.version.clone(),
            _ => {
                let src = from.iter().find(|(_, d)| { let d = norm_path(d); is_inside(&g.key, &d) || is_inside(&d, &g.key) }).map(|(s, _)| Path::new(s).file_name().unwrap_or_default().to_string_lossy().into_owned());
                let listed = entries.iter().find(|x| x.dir == g.key).map(|x| x.version.clone()).unwrap_or_default();
                crate::version::find(g, &store, src.as_deref(), &listed, &setups).unwrap_or(if build.is_empty() { "?".into() } else { format!("build {build}") })
            }
        };
        out.push(f.g);
    }
    // A second copy of the same game has the same makers.
    let known: HashMap<String, String> = out.iter().filter(|g| g.studio != "?").map(|g| (norm(&g.name), g.studio.clone())).collect();
    for g in out.iter_mut().filter(|g| g.studio == "?") {
        if let Some(s) = known.get(&norm(&g.name)) { g.studio = s.clone() }
    }
    let ea = ea.unwrap_or_else(|| ea_read.and_then(|t| t.join().ok()).unwrap_or_default());
    let away = crate::hours::away(&out, before, &times, &ea, &crate::hours::epic(&crate::util::known().local, &epic), &epic_here);
    // Hidden while it was away: still hidden when it comes back.
    for g in out.iter_mut().filter(|g| !old.contains_key(g.key.as_str())) {
        g.hidden |= before.iter().any(|o| o.hidden && crate::hours::is_away(&o.key) && crate::hours::plain(&o.name) == crate::hours::plain(&g.name));
    }
    Scan { games: out, away, searched, ms: t0.elapsed().as_millis() }
}

/// Who made it: Steam's record, then the name Unity games carry, then the program's own details.
fn studio(g: &Game, entries: &[UninstallEntry]) -> String {
    let ok = |s: &str| {
        let s = s.trim().trim_end_matches(" Private Limited").to_string();
        let l = s.to_lowercase();
        let bad = ["repack", "kaos", "fitgirl", "dodi", "gog.com", "epic games", "defaultcompany", "default company", "unity technologies", "microsoft corporation", "node.js", "company name", "godot", "electron", "github"];
        (s.chars().count() > 1 && s.chars().count() < 60 && !bad.iter().any(|b| l.contains(b))).then_some(s)
    };
    if g.source == "Steam" {
        let id = format!("\\Steam App {}", g.app_id);
        if let Some(s) = entries.iter().find(|e| e.path.ends_with(&id)).and_then(|e| ok(&e.publisher)) { return s }
    }
    crate::saves::engine(g).unity.and_then(|(c, _)| ok(&c))
        .or_else(|| entries.iter().find(|e| e.dir == g.key).and_then(|e| ok(&e.publisher)))
        .or_else(|| exe_text(&g.exe, "CompanyName").and_then(|s| ok(&s)))
        .unwrap_or("?".into())
}

/// One field, such as CompanyName, from the program's Details tab in Windows.
pub fn exe_text(exe: &str, field: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::*;
    if exe.is_empty() { return None }
    unsafe {
        let p = wide(exe);
        let n = GetFileVersionInfoSizeW(p.as_ptr(), std::ptr::null_mut());
        if n == 0 { return None }
        let mut b = vec![0u8; n as usize];
        if GetFileVersionInfoW(p.as_ptr(), 0, n, b.as_mut_ptr() as _) == 0 { return None }
        let q = |k: &str| {
            let (mut o, mut l) = (std::ptr::null_mut(), 0u32);
            (VerQueryValueW(b.as_ptr() as _, wide(k).as_ptr(), &mut o, &mut l) != 0 && !o.is_null() && l > 0).then_some((o as *const u16, l as usize))
        };
        let (t, l) = q("\\VarFileInfo\\Translation")?;
        if l < 4 { return None }
        let (s, l) = q(&format!("\\StringFileInfo\\{:04x}{:04x}\\{field}", *t, *t.add(1)))?;
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(s, l)).trim_end_matches('\0').trim().to_string())
    }
}

/// "…apps/namespace:item:game?action=…" -> "game", in lower case.
fn epic_id(link: &str) -> Option<String> {
    let t = link.split("apps/").nth(1)?.split(['?', '"', ' ']).next()?.to_lowercase().replace("%3a", ":");
    t.rsplit(':').next().filter(|x| !x.is_empty()).map(String::from)
}

/// Seconds played per game, as the Epic launcher last saw them, and when it wrote that down. Reads one small file;
/// Epic's login is never touched.
fn epic_times(local: &Path) -> std::collections::HashMap<String, (i64, i64)> {
    let mut m = std::collections::HashMap::new();
    for a in std::fs::read_dir(local.join("com.epicgames.eglv2\\cache\\prod\\account")).into_iter().flatten().flatten() {
        let at = written(&a.path().join("playtime-cache.json"));
        let Ok(j) = serde_json::from_slice::<serde_json::Value>(&std::fs::read(a.path().join("playtime-cache.json")).unwrap_or_default()) else { continue };
        for i in j["items"].as_array().into_iter().flatten() {
            let s = &i["totalTime"];
            if let (Some(n), Some(s)) = (i["artifactId"].as_str(), s.as_i64().or_else(|| s.as_str()?.parse().ok())) {
                let x = m.entry(n.to_lowercase()).or_insert((0, 0));
                x.0 += s;
                if s > 0 { x.1 = x.1.max(at) }
            }
        }
    }
    m
}

/// Whether the Epic launcher has left its play times on this PC. It does that when it is opened.
pub fn epic_has_times() -> bool {
    !epic_times(&known().local).is_empty()
}

/// Game folder -> Epic's number for the game, from the launcher's own list of installs.
/// Each line is a change; a later one replaces an earlier one.
fn epic_installs(local: &Path) -> HashMap<String, String> {
    let mut m: HashMap<String, (String, String)> = HashMap::new();
    for l in std::fs::read_to_string(local.join("com.epicgames.eglv2\\installations.jsonl")).unwrap_or_default().lines() {
        let Ok(j) = serde_json::from_str::<serde_json::Value>(l) else { continue };
        let Some(i) = j["installationId"].as_str() else { continue };
        if j["deleted"].as_bool() == Some(true) { m.remove(i); }
        else if let (Some(d), Some(a)) = (j["dir"].as_str(), j["artifactId"].as_str()) { m.insert(i.into(), (norm_path(d), a.to_lowercase())); }
    }
    m.into_values().collect()
}

/// Game name -> Epic's number for it, from the launcher's list of the games someone owns.
/// A name that stands for two games is left out.
fn epic_titles(local: &Path) -> HashMap<String, String> {
    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(local.join("com.epicgames.eglv2\\cache\\prod\\catalog-cache.json")).unwrap_or_default()).unwrap_or_default();
    let mut m: HashMap<String, Option<String>> = HashMap::new();
    for x in j["items"].as_object().into_iter().flat_map(|o| o.values()) {
        let (Some(t), Some(a)) = (x["item"]["title"].as_str(), x["item"]["releaseInfo"][0]["appId"].as_str()) else { continue };
        let a = a.to_lowercase();
        m.entry(norm(t)).and_modify(|o| if o.as_deref() != Some(&a) { *o = None }).or_insert(Some(a.clone()));
    }
    m.into_iter().filter_map(|(t, a)| a.map(|a| (t, a))).collect()
}

fn epic_app_name(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir.join(".egstore")).ok()?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "mancpn")).find_map(|e| {
        let j: serde_json::Value = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
        j["AppName"].as_str().filter(|x| x.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')).map(String::from)
    })
}

/// Files only games ship with. "Brave" and "Handy" are games too, so a name proves little.
fn has_game_files(exe: &str) -> bool {
    std::fs::read_dir(Path::new(exe).parent().unwrap_or(Path::new(""))).into_iter().flatten().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        ["steam_api", "unityplayer.dll", "galaxy", "eossdk", "uplay_r", "data.win", "bink2w", "fmod"].iter().any(|x| n.starts_with(x)) || n.ends_with(".pak") || n.ends_with(".pck")
    })
}

pub fn launch(g: &Game) -> Result<(), String> {
    if !g.launch.is_empty() {
        if g.launch.starts_with('"') {
            let (a, b) = split_cmd(&g.launch);
            return shell_open(&a, &b, "");
        }
        return shell_open(&g.launch, "", "");
    }
    if g.exe.is_empty() {
        return Err("No program was found in this game's folder.".into());
    }
    let d = Path::new(&g.exe).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    shell_open(&g.exe, "", &d)
}

/// How this game starts, in the words shown on its card.
pub fn runs_from(g: &Game) -> &str {
    match g.source.as_str() {
        "Folder" => "EXE",
        s => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_names_stay_secret() {
        let g = |name: &str, installed, hidden| Game { name: name.into(), installed, hidden, ..Default::default() };
        let s = secret_names(&[
            g("Open One", true, false), g("Shy One", true, true), g("Gone One", false, true),
            // Hidden now, with an old copy that never was; and the other way round.
            g("Twice", false, false), g("TWICE", true, true), g("Back", false, true), g("Back", true, false),
        ]);
        let mut s: Vec<_> = s.iter().map(String::as_str).collect();
        s.sort();
        assert_eq!(s, ["gone one", "shy one", "twice"]);
        assert!(finds_hidden("shyo", "Shy One") && finds_hidden("shyone", "Shy One") && finds_hidden("ab", "A.B"));
        assert!(!finds_hidden("", "Shy One") && !finds_hidden("shy", "Shy One") && !finds_hidden("yone", "Shy One"));
    }
    #[test]
    fn epic_hours() {
        assert_eq!(epic_id("com.epicgames.launcher://apps/AbC?action=launch&silent=true").unwrap(), "abc");
        assert_eq!(epic_id("\"C:\\x.exe\" \"com.epicgames.launcher://apps/n:i:GAME1?action=uninstall\"").unwrap(), "game1");
        assert_eq!(epic_id("steam://run/1"), None);
        let d = std::env::temp_dir().join(format!("gh-epic-{}", std::process::id()));
        let a = d.join("com.epicgames.eglv2\\cache\\prod\\account\\me");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("playtime-cache.json"), r#"{"items":[{"artifactId":"Game1","totalTime":"7200"},{"artifactId":"x"}]}"#).unwrap();
        assert_eq!(epic_times(&d).into_iter().collect::<Vec<_>>(), [("game1".to_string(), (7200, written(&a.join("playtime-cache.json"))))]);
        let e = d.join("com.epicgames.eglv2");
        std::fs::write(e.join("installations.jsonl"), concat!(r#"{"version":1}"#, "\n", r#"{"installationId":"1","dir":"H:\\Games\\GTAV","artifactId":"OLD","complete":false}"#, "\n",
            r#"{"installationId":"2","dir":"H:\\Games\\Gone","artifactId":"g"}"#, "\n", r#"{"installationId":"1","dir":"H:\\Games\\GTAV","artifactId":"Game1","complete":true}"#, "\nhalf a li\n", r#"{"installationId":"2","deleted":true}"#)).unwrap();
        assert_eq!(epic_installs(&d).into_iter().collect::<Vec<_>>(), [(norm_path("h:/games/gtav"), "game1".to_string())]);
        std::fs::write(e.join("cache\\prod\\catalog-cache.json"), r#"{"items":{"a":{"item":{"title":"Big Game: V","releaseInfo":[{"appId":"Game1"}]}},"b":{"item":{"title":"Twin","releaseInfo":[{"appId":"x"}]}},"c":{"item":{"title":"Twin","releaseInfo":[{"appId":"y"}]}},"d":{"item":null}}}"#).unwrap();
        assert_eq!(epic_titles(&d).into_iter().collect::<Vec<_>>(), [(norm("Big Game V"), "game1".to_string())]);
        std::fs::write(a.join("playtime-cache.json"), "broken").unwrap();
        assert!(epic_times(&d).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn picks_the_game_not_the_helpers() {
        let d = std::env::temp_dir().join(format!("gh-exe-{}", std::process::id())).join("Cool.Game.v1.2");
        let mk = |p: &str, n: usize| {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, vec![0; n]).unwrap();
        };
        mk("unins000.exe", 9000);
        mk("UnityCrashHandler64.exe", 9000);
        mk("Inner\\Cool Game.exe", 10);
        mk("Inner\\Cool Game_Data\\app.info", 1);
        mk("Inner\\ServerLauncher.exe", 5000);
        assert!(find_exe(&d, "Cool Game", &[]).unwrap().ends_with("Cool Game.exe"));
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
}
