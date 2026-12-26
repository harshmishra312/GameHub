//! Finds a game's save files, checks that they look like saves, and backs them up.
use crate::db::Game;
use crate::savedb::{self, Entry};
use crate::util::*;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Grade {
    SettingsOnly,
    Likely,
    Confirmed,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub paths: Vec<PathBuf>,
    /// Registry key, for the few games that save there: "HKCU\Software\..."
    pub reg: Option<String>,
    pub grade: Grade,
    pub why: String,
    pub files: u64,
    pub bytes: u64,
    pub newest: i64,
}

impl Hit {
    pub fn label(&self) -> String {
        match (&self.reg, self.paths.as_slice()) {
            (Some(r), _) => r.clone(),
            (_, [one]) => one.display().to_string(),
            (_, many) => format!("{}  ({} items)", many[0].parent().unwrap_or(&many[0]).display(), many.len()),
        }
    }
}

/// What the game's own files say about it: Unity writes its company and product
/// name to app.info, Unreal games have a project folder with Content\Paks.
pub struct Engine {
    pub unity: Option<(String, String)>,
    pub unreal: Option<String>,
}

pub fn engine(g: &Game) -> Engine {
    let mut e = Engine { unity: None, unreal: None };
    let exe = Path::new(&g.exe);
    if let (Some(d), Some(s)) = (exe.parent(), exe.file_stem()) {
        if let Ok(t) = std::fs::read_to_string(d.join(format!("{}_Data", s.to_string_lossy())).join("app.info")) {
            let mut l = t.lines().map(|x| x.trim().to_string());
            if let (Some(c), Some(p)) = (l.next(), l.next()) {
                if plain(&c) && plain(&p) {
                    e.unity = Some((c, p));
                }
            }
        }
    }
    for base in bases(g) {
        for x in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let n = x.file_name().to_string_lossy().into_owned();
            if !n.eq_ignore_ascii_case("Engine") && x.path().join("Content\\Paks").is_dir() {
                e.unreal = Some(n);
            }
        }
    }
    e
}

/// A single ordinary folder name, safe to join to a path.
fn plain(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\\', '/', ':', '*', '?']) && !s.chars().all(|c| c == '.')
}

fn bases(g: &Game) -> Vec<PathBuf> {
    let root = PathBuf::from(&g.install_dir);
    let mut v = vec![root.clone()];
    if !g.exe.is_empty() {
        for a in Path::new(&g.exe).ancestors().skip(1) {
            if !is_inside(&np(a), &np(&root)) || np(a) == np(&root) {
                break;
            }
            v.push(a.to_path_buf());
        }
    }
    v
}

pub fn entries_for(g: &Game) -> Vec<Entry> {
    let n = norm(&g.name);
    let f = norm(&clean_name(&Path::new(&g.install_dir).file_name().unwrap_or_default().to_string_lossy()));
    let mut v = savedb::select(|t, id, _, _| t == n || t == f || (!g.app_id.is_empty() && id == g.app_id));
    // Prefer the exact Steam entry, then the exact name.
    v.sort_by_key(|e| if !g.app_id.is_empty() && e.steam == g.app_id { 0 } else if norm(&e.title) == n { 1 } else { 2 });
    v.truncate(1);
    if v.is_empty() {
        v.extend(savedb::by_exe(Path::new(&g.exe)));
    }
    v
}

fn segment_match(p: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (p.to_lowercase().chars().collect(), s.to_lowercase().chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < s.len() {
        if i < p.len() && (p[i] == '?' || (p[i] == s[j] && p[i] != '*')) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(k) = star {
            i = k + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Finds existing paths for a pattern such as C:\x\*\save*.dat
pub fn glob(pattern: &str) -> Vec<PathBuf> {
    let p = pattern.replace('/', "\\");
    let mut parts = p.split('\\').filter(|x| !x.is_empty());
    let Some(root) = parts.next() else { return vec![] };
    if root.len() != 2 || !root.ends_with(':') {
        return vec![];
    }
    let mut cur = vec![PathBuf::from(format!("{root}\\"))];
    for s in parts {
        if s == ".." || s == "." {
            return vec![];
        }
        let mut next = vec![];
        for c in &cur {
            if s == "**" {
                let mut st = vec![(c.clone(), 0)];
                while let Some((d, n)) = st.pop() {
                    if next.len() > 500 { break }
                    if n < 4 {
                        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                            if e.metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) { st.push((e.path(), n + 1)) }
                        }
                    }
                    next.push(d);
                }
            } else if s.contains(['*', '?']) {
                for e in std::fs::read_dir(c).into_iter().flatten().flatten() {
                    if segment_match(s, &e.file_name().to_string_lossy()) { next.push(e.path()) }
                    if next.len() > 500 { break }
                }
            } else {
                let q = c.join(s);
                if q.exists() { next.push(q) }
            }
        }
        cur = next;
        if cur.is_empty() {
            break;
        }
    }
    cur
}

fn expand(pat: &str, g: &Game, e: &Entry) -> Vec<PathBuf> {
    let k = known();
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let steam = crate::steam::root().map(|p| s(&p)).unwrap_or_default();
    let base_list: Vec<String> = if pat.contains("<base>") { bases(g).iter().map(|p| s(p)).collect() } else { vec![String::new()] };
    let mut out: Vec<PathBuf> = vec![];
    for b in base_list {
        let p = pat
            .replace("<base>", &b)
            .replace("<game>", &Path::new(&g.install_dir).file_name().unwrap_or_default().to_string_lossy())
            .replace("<root>", &steam)
            .replace("<home>/AppData/LocalLow", &s(&k.local_low))
            .replace("<home>/Saved Games", &s(&k.saved_games))
            .replace("<home>", &s(&k.home))
            .replace("<winAppData>", &s(&k.roaming))
            .replace("<winLocalAppDataLow>", &s(&k.local_low))
            .replace("<winLocalAppData>", &s(&k.local))
            .replace("<winDocuments>", &s(&k.documents))
            .replace("<winPublic>", &s(&k.public))
            .replace("<winProgramData>", &s(&k.program_data))
            .replace("<winDir>", &s(&k.windows))
            .replace("<osUserName>", &std::env::var("USERNAME").unwrap_or_default())
            .replace("<storeGameId>", if g.app_id.is_empty() { &e.steam } else { &g.app_id })
            .replace("<storeUserId>", "*");
        if p.contains(['<', '>']) {
            continue;
        }
        for x in glob(&p) {
            if !out.contains(&x) { out.push(x) }
        }
    }
    out
}

/// Folders shared by many programs. Never treated as one game's data.
pub fn too_broad(p: &Path) -> bool {
    let k = known();
    let n = np(p);
    if n.split('\\').filter(|x| !x.is_empty()).count() < 2 {
        return true;
    }
    let steam = crate::steam::root();
    let mut shared: Vec<PathBuf> = vec![
        k.home.clone(), k.roaming.clone(), k.local.clone(), k.local_low.clone(), k.documents.clone(), k.saved_games.clone(),
        k.desktop.clone(), k.public.clone(), k.public_documents.clone(), k.public_desktop.clone(), k.program_data.clone(),
        k.program_files.clone(), k.program_files_x86.clone(), k.windows.clone(), k.start_menu.clone(), k.common_start_menu.clone(),
        k.documents.join("My Games"), k.home.join("AppData"), k.home.join("Downloads"), k.home.join("Pictures"), k.home.join("Videos"),
        k.home.join("Music"), k.local.join("Temp"), k.local.join("Programs"), k.local.join("Packages"),
    ];
    if let Some(s) = &steam {
        shared.extend([s.clone(), s.join("steamapps"), s.join("steamapps\\common"), s.join("userdata"), s.join("config")]);
    }
    // The folder itself, or anything that contains one of these.
    shared.iter().any(|s| is_inside(&np(s), &n)) || is_inside(&n, &np(&k.windows)) || is_inside(&n, &np(&k.roaming.join("Microsoft"))) || is_inside(&n, &np(&k.local.join("Microsoft")))
}

#[derive(PartialEq, Clone, Copy)]
enum Kind { Save, Config, Junk, Other }

const JUNK_DIRS: [&str; 16] = ["logs", "log", "crashes", "crashpad", "crashreports", "cache", "gpucache", "code cache", "shadercache", "webcache", "ebwebview", "dxcache", "analytics", "unity", "sentry", ".sentry-native"];

fn kind(p: &Path) -> Kind {
    let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    if ["log", "dmp", "mdmp", "tmp", "etl", "lock", "pma"].contains(&ext.as_str()) || n.starts_with("player-prev") {
        return Kind::Junk;
    }
    if ["sav", "save", "savegame", "sgm", "ess", "skse", "fos", "sl2", "es3", "lsv", "slot", "sgd", "svg2", "rpgsave", "rxdata", "rvdata2", "savx", "wcsav", "whs", "profile"].contains(&ext.as_str()) {
        return Kind::Save;
    }
    if ["setting", "config", "option", "graphics", "keybind", "input", "prefs", "resolution", "launcher"].iter().any(|x| n.contains(x)) || ["ini", "cfg"].contains(&ext.as_str()) {
        return Kind::Config;
    }
    if ["save", "slot", "progress", "checkpoint", "profile", "savegame", "world", "character", "player"].iter().any(|x| n.contains(x)) {
        return Kind::Save;
    }
    Kind::Other
}

/// Reads the first bytes only: Unreal saves start with GVAS, many others are SQLite files.
fn save_header(p: &Path) -> bool {
    let mut b = [0u8; 16];
    let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut b)).unwrap_or(0);
    // The last one is how .NET (and so many Unity games) writes objects.
    b[..n].starts_with(b"\x00\x01\x00\x00\x00\xff\xff\xff\xff\x01\x00\x00\x00") || b[..n].starts_with(b"GVAS") || b[..n].starts_with(b"SQLite format 3") || b[..n].starts_with(b"TESV_SAVE") || b[..n].starts_with(b"FO4_SAVEGAME") || b[..n].starts_with(b"BND4")
}

#[derive(Default)]
struct Look { files: u64, bytes: u64, newest: i64, save: u64, config: u64, other: u64, data: u64 }

fn look(paths: &[PathBuf]) -> Look {
    let mut l = Look::default();
    let mut peeks = 0;
    let mut st: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = st.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if is_link(&m) || l.files > 20_000 {
            continue;
        }
        if m.is_dir() {
            let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            if !JUNK_DIRS.contains(&n.as_str()) {
                st.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
            }
            continue;
        }
        let mut k = kind(&p);
        if k == Kind::Junk || m.len() == 0 {
            continue;
        }
        if k == Kind::Other && peeks < 40 {
            peeks += 1;
            if save_header(&p) { k = Kind::Save }
        }
        if k == Kind::Other && ["dat", "data", "bin", "json", "xml", "db", "bytes", "txt"].contains(&p.extension().unwrap_or(p.file_name().unwrap_or_default()).to_string_lossy().trim_start_matches('.').to_lowercase().as_str()) { l.data += 1 }
        l.files += 1;
        l.bytes += m.len();
        l.newest = l.newest.max(m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0));
        match k { Kind::Save => l.save += 1, Kind::Config => l.config += 1, _ => l.other += 1 }
    }
    l
}

fn add(v: &mut Vec<Hit>, paths: Vec<PathBuf>, known_save: Option<bool>, why: &str, g: &Game) {
    let root = norm_path(&g.install_dir);
    let paths: Vec<PathBuf> = paths.into_iter().filter(|p| !too_broad(p) && !is_inside(&root, &np(p))).collect();
    if paths.is_empty() {
        return;
    }
    let l = look(&paths);
    if l.files == 0 {
        return;
    }
    let in_save_dir = paths.iter().any(|p| p.components().rev().take(2).any(|c| c.as_os_str().to_string_lossy().to_lowercase().contains("save")));
    let grade = match known_save {
        Some(true) => Grade::Confirmed,
        Some(false) if l.save > 0 => Grade::Likely,
        Some(false) => Grade::SettingsOnly,
        None if l.save > 0 || (in_save_dir && l.other > 0) => Grade::Likely,
        // Unity gives every game one folder of its own; data files in it are nearly always progress.
        None if l.data > 0 && why.starts_with("Unity") => Grade::Likely,
        None => Grade::SettingsOnly,
    };
    v.push(Hit { paths, reg: None, grade, why: why.into(), files: l.files, bytes: l.bytes, newest: l.newest });
}

pub fn find(g: &Game) -> Vec<Hit> {
    let k = known();
    let mut v: Vec<Hit> = vec![];
    if !g.save_dir.is_empty() {
        add(&mut v, vec![PathBuf::from(&g.save_dir)], Some(true), "The folder you chose", g);
    }
    let entries = entries_for(g);
    for e in &entries {
        for (save, pat) in &e.files {
            add(&mut v, expand(pat, g, e), Some(*save), if *save { "Listed as this game's save location" } else { "Listed as this game's settings" }, g);
        }
        for (save, r) in &e.reg {
            let r = r.replace('/', "\\");
            let Some(p) = r.strip_prefix("HKEY_CURRENT_USER\\") else { continue };
            if p.split('\\').count() >= 3 && crate::library::hive("HKCU").open_subkey(p).is_ok() {
                v.push(Hit { paths: vec![], reg: Some(format!("HKCU\\{p}")), grade: if *save { Grade::Confirmed } else { Grade::SettingsOnly },
                    why: "Stored in the registry".into(), files: 1, bytes: 0, newest: 0 });
            }
        }
    }
    let en = engine(g);
    if let Some((c, p)) = &en.unity {
        add(&mut v, vec![k.local_low.join(c).join(p)], None, "Unity's data folder for this game", g);
    }
    if let Some(p) = &en.unreal {
        add(&mut v, vec![k.local.join(p).join("Saved\\SaveGames")], None, "Unreal's save folder for this game", g);
        for b in bases(g) {
            add(&mut v, vec![b.join(p).join("Saved\\SaveGames")], None, "Unreal's save folder inside the game", g);
        }
    }
    // Some copies keep saves in shared folders sorted by Steam number.
    let id = if g.app_id.is_empty() { entries.first().map(|e| e.steam.clone()).unwrap_or_default() } else { g.app_id.clone() };
    if !id.is_empty() {
        let (r, pd) = (&k.roaming, &k.public_documents);
        for p in [r.join("Goldberg SteamEmu Saves"), r.join("GSE Saves"), pd.join("OnlineFix"), pd.join("Steam\\CODEX"), pd.join("Steam\\RUNE"), r.join("Steam\\CODEX"), k.documents.join("CPY_SAVES\\CPY")] {
            add(&mut v, vec![p.join(&id)], None, "Shared save folder, matched by this game's Steam number", g);
        }
        if let Some(s) = crate::steam::root() {
            add(&mut v, glob(&format!("{}\\userdata\\*\\{id}\\remote", s.display())), None, "Steam's cloud copy", g);
        }
    }
    // The game's name (or its program's name) as a folder in the usual places, also one level under a studio name.
    let mut names = vec![norm(&g.name), norm(&clean_name(&Path::new(&g.install_dir).file_name().unwrap_or_default().to_string_lossy()))];
    names.push(norm(&Path::new(&g.exe).file_stem().unwrap_or_default().to_string_lossy()));
    names.retain(|n| n.chars().count() >= 4 && !["game", "launcher", "start", "play", "client", "win64", "shipping", "player", "main", "engine", "application"].contains(&n.as_str()));
    let my_games = k.documents.join("My Games");
    let roots = [&k.documents, &my_games, &k.saved_games, &k.roaming, &k.local, &k.local_low, &k.public_documents, &k.program_data];
    let dirs: Vec<std::fs::DirEntry> = roots.iter().flat_map(|r| std::fs::read_dir(r).into_iter().flatten().flatten()).collect();
    let found = par(&dirs, |e| {
        let mut o = vec![];
        if !e.metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) {
            return o;
        }
        let n = norm(&e.file_name().to_string_lossy());
        if names.contains(&n) {
            o.push(e.path());
        } else if !["microsoft", "packages", "temp", "programs"].contains(&n.as_str()) {
            for f in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                let fnm = norm(&f.file_name().to_string_lossy());
                // Short names one level down are too often something else ("Composer\\repo").
                if fnm.len() >= 5 && names.contains(&fnm) && f.metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) {
                    o.push(f.path());
                }
            }
        }
        o
    });
    for p in found.into_iter().flatten() {
        add(&mut v, vec![p], None, "Folder with this game's name", g);
    }
    // Save folders inside the game's own folder.
    for b in bases(g) {
        for e in std::fs::read_dir(&b).into_iter().flatten().flatten() {
            let n = norm(&e.file_name().to_string_lossy());
            if ["save", "saves", "savegame", "savegames", "savedgames", "saveddata", "savedata", "profiles", "userdata"].contains(&n.as_str()) {
                add(&mut v, vec![e.path()], None, "Save folder inside the game", g);
            }
        }
    }
    tidy(v)
}

/// Removes repeats: the same place found twice, or a place inside one already listed.
fn tidy(mut v: Vec<Hit>) -> Vec<Hit> {
    v.sort_by(|a, b| b.grade.cmp(&a.grade).then(a.paths.first().map(|p| p.as_os_str().len()).cmp(&b.paths.first().map(|p| p.as_os_str().len()))));
    let mut out: Vec<Hit> = vec![];
    for h in v {
        let dup = if h.reg.is_some() {
            out.iter().any(|o| o.reg == h.reg)
        } else {
            h.paths.iter().all(|p| out.iter().flat_map(|o| &o.paths).any(|q| is_inside(&np(p), &np(q))))
                // A wide guess around a place already confirmed adds nothing but clutter.
                || (h.grade < Grade::Confirmed && out.iter().any(|o| o.grade == Grade::Confirmed && o.paths.iter().any(|q| h.paths.iter().any(|p| is_inside(&np(q), &np(p))))))
        };
        if !dup {
            out.push(h);
        }
    }
    out
}

/// Readable place names inside a backup, so it makes sense years later.
fn place(p: &Path, g: &Game) -> PathBuf {
    let k = known();
    let mut m: Vec<(PathBuf, &str)> = vec![(PathBuf::from(&g.install_dir), "Game folder")];
    if let Some(s) = crate::steam::root() {
        m.push((s.join("userdata"), "Steam cloud"));
    }
    m.extend([
        (k.local_low.clone(), "AppData LocalLow"), (k.local.clone(), "AppData Local"), (k.roaming.clone(), "AppData Roaming"),
        (k.saved_games.clone(), "Saved Games"), (k.documents.clone(), "Documents"), (k.public_documents.clone(), "Public Documents"),
        (k.program_data.clone(), "ProgramData"), (k.home.clone(), "User folder"),
    ]);
    for (r, n) in m {
        if is_inside(&np(p), &np(&r)) {
            let rest: PathBuf = p.components().skip(r.components().count()).collect();
            return Path::new(n).join(rest);
        }
    }
    Path::new("Other").join(p.to_string_lossy().replace(':', ""))
}

pub struct Backup {
    pub dir: PathBuf,
    pub files: u64,
    pub bytes: u64,
}

/// The game's folder among the backups, reusing one whose name is written a little differently.
fn backup_home(g: &Game, root: &Path) -> PathBuf {
    let want = norm(&g.name);
    let name = std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| norm(n) == want).unwrap_or_else(|| safe_name(&g.name));
    root.join(name)
}

/// When this game's saves were last backed up, in words.
pub fn last_backup(g: &Game, root: &str) -> Option<String> {
    if root.is_empty() { return None }
    let v = std::fs::read_dir(backup_home(g, Path::new(root))).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    fmt_stamp(&v.filter(|n| !n.contains("INCOMPLETE") && fmt_stamp(n).is_some()).max()?)
}

/// Copies the saves to <backup folder>\<game>\<date and time>\ and reads every copy back to check it.
pub fn backup(g: &Game, hits: &[Hit], root: &str) -> Result<Backup, String> {
    if root.is_empty() {
        return Err("Choose a save backup folder in Settings first.".into());
    }
    let root = Path::new(root);
    if !root.is_dir() {
        return Err(format!("The save backup folder is not available: {}", root.display()));
    }
    let base = backup_home(g, root).join(stamp());
    let mut dir = base.clone();
    let mut i = 2;
    while dir.exists() {
        dir = PathBuf::from(format!("{} ({i})", base.display()));
        i += 1;
    }
    let part = PathBuf::from(format!("{} INCOMPLETE", dir.display()));
    let need: u64 = hits.iter().map(|h| h.bytes).sum();
    if let Some(f) = free_space(root) {
        if need + (50 << 20) > f {
            return Err(format!("Not enough space: the saves need {} and {} is free.", fmt_bytes(need), fmt_bytes(f)));
        }
    }
    std::fs::create_dir_all(&part).map_err(|e| format!("Could not create the backup folder: {e}"))?;
    let (mut files, mut bytes) = (0, 0);
    let mut info = vec![];
    for h in hits {
        if let Some(r) = &h.reg {
            let (hv, p) = r.split_once('\\').unwrap_or(("HKCU", r));
            let f = part.join("Registry").join(format!("{}.reg", safe_name(p.rsplit('\\').next().unwrap_or("saves"))));
            crate::uninstall::export_reg(&[crate::uninstall::Target::Key { hive: hv.into(), path: p.into() }], &f)?;
            files += 1;
            info.push(serde_json::json!({"original": r, "copy": "Registry"}));
        }
        for p in &h.paths {
            if is_inside(&np(root), &np(p)) {
                return Err(format!("The backup folder is inside {}, which is being backed up. Choose another backup folder.", p.display()));
            }
            let to = place(p, g);
            copy_checked(p, &part.join(&to), &mut files, &mut bytes)?;
            info.push(serde_json::json!({"original": p.to_string_lossy(), "copy": to.to_string_lossy()}));
        }
    }
    if files == 0 {
        let _ = std::fs::remove_dir_all(&part);
        return Err("There was nothing to copy.".into());
    }
    let j = serde_json::json!({"game": g.name, "saved_on": fmt_datetime(now()), "places": info});
    std::fs::write(part.join("where these came from.json"), serde_json::to_string_pretty(&j).unwrap_or_default()).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &dir).map_err(|e| format!("The copy finished but could not be renamed: {e}"))?;
    Ok(Backup { dir, files, bytes })
}

fn copy_checked(from: &Path, to: &Path, files: &mut u64, bytes: &mut u64) -> Result<(), String> {
    let er = |e: std::io::Error| format!("Could not copy {}: {e}. Close the game and try again.", from.display());
    let m = std::fs::symlink_metadata(from).map_err(er)?;
    if is_link(&m) {
        return Ok(());
    }
    if m.is_dir() {
        std::fs::create_dir_all(to).map_err(er)?;
        for e in std::fs::read_dir(from).map_err(er)? {
            let e = e.map_err(er)?;
            copy_checked(&e.path(), &to.join(e.file_name()), files, bytes)?;
        }
        return Ok(());
    }
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p).map_err(er)?;
    }
    let mut a = std::fs::File::open(from).map_err(er)?;
    let mut b = std::fs::File::create(to).map_err(er)?;
    let mut buf = vec![0u8; 1 << 16];
    let (mut h, mut n) = (FNV, 0u64);
    loop {
        let k = a.read(&mut buf).map_err(er)?;
        if k == 0 { break }
        b.write_all(&buf[..k]).map_err(er)?;
        h = fnv(h, &buf[..k]);
        n += k as u64;
    }
    b.flush().map_err(er)?;
    drop(b);
    let mut c = std::fs::File::open(to).map_err(er)?;
    let (mut h2, mut n2) = (FNV, 0u64);
    loop {
        let k = c.read(&mut buf).map_err(er)?;
        if k == 0 { break }
        h2 = fnv(h2, &buf[..k]);
        n2 += k as u64;
    }
    if h != h2 || n != n2 {
        return Err(format!("The copy of {} does not match the original, so the backup was stopped.", from.display()));
    }
    if let Ok(t) = m.modified() {
        let _ = std::fs::File::options().write(true).open(to).and_then(|f| f.set_modified(t));
    }
    *files += 1;
    *bytes += n;
    Ok(())
}

const FNV: u64 = 0xcbf29ce484222325;
fn fnv(mut h: u64, b: &[u8]) -> u64 {
    for x in b {
        h = (h ^ *x as u64).wrapping_mul(0x100000001b3);
    }
    h
}

pub fn free_space(p: &Path) -> Option<u64> {
    let w = wide(&p.to_string_lossy());
    let mut n = 0u64;
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut n, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nameless_unity_save() {
        let d = std::env::temp_dir().join(format!("gh-unity-{}", std::process::id()));
        std::fs::create_dir_all(d.join(".sentry-native")).unwrap();
        std::fs::write(d.join("Player.log"), "x").unwrap();
        std::fs::write(d.join(".sentry-native\\settings.dat"), "x").unwrap();
        let grade = || { let mut v = vec![]; add(&mut v, vec![d.clone()], None, "Folder with this game's name", &Game::default()); v.first().map(|h: &Hit| h.grade) };
        assert_eq!(grade(), None);
        std::fs::write(d.join(".data"), b"\x00\x01\x00\x00\x00\xff\xff\xff\xff\x01\x00\x00\x00\x00\x00\x00\x00\x0c").unwrap();
        assert_eq!(grade(), Some(Grade::Likely));
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(fmt_stamp("2026-12-26 21-07-25 (2)").as_deref(), Some("26 Dec 2026, 21:07"));
        assert_eq!(fmt_stamp("Old saves from 2019"), None);
    }
    #[test]
    fn wildcards() {
        assert!(segment_match("*.sav", "slot1.SAV"));
        assert!(segment_match("save*01*", "save_x01.dat"));
        assert!(!segment_match("*.sav", "slot1.sav.bak"));
        assert!(glob("C:/Windows/../Users").is_empty());
        assert!(glob("relative/path").is_empty());
    }
    #[test]
    fn shared_folders_are_never_saves() {
        let k = known();
        for p in [&k.home, &k.documents, &k.roaming, &k.local_low, &k.windows] {
            assert!(too_broad(p), "{}", p.display());
        }
        assert!(too_broad(Path::new("C:\\")));
        assert!(too_broad(Path::new("C:\\Users")));
        assert!(!too_broad(&k.local_low.join("Studio\\Game")));
    }
}
