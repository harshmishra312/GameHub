//! The downloads and setups in the setup folders. Only names at the top are listed, plus
//! a short look inside each folder; sizes of folders are worked out only when asked.
use crate::db::Game;
use crate::extract::{clean_archive_name, continuation, is_archive};
use crate::uninstall::{Outcome, Target};
use crate::util::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Threading::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Archive,
    /// A folder with archives in it.
    Bundle,
    /// A folder or program that installs by itself.
    Installer,
    Unfinished,
    Other,
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub path: PathBuf,
    /// Further parts of a split archive.
    pub parts: Vec<PathBuf>,
    pub name: String,
    pub kind: Kind,
    pub when: i64,
    /// Known at once for files; folders are measured on request.
    pub bytes: Option<u64>,
}
impl Setup {
    pub fn extractable(&self) -> bool {
        matches!(self.kind, Kind::Archive | Kind::Bundle)
    }
}

fn unfinished(n: &str) -> bool {
    [".fdmdownload", ".crdownload", ".part", ".parts", ".partial", ".!ut", ".!qb", ".aria2", ".download", ".opdownload"].iter().any(|e| n.ends_with(e))
}

fn when(m: &std::fs::Metadata) -> i64 {
    // Downloads often carry the server's date, so the time the file appeared here counts too.
    [m.created(), m.modified()].into_iter().flatten().filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).max().unwrap_or(0)
}

fn folder_kind(p: &Path) -> Kind {
    let (mut st, mut seen, mut installer, mut archive, mut part) = (vec![(p.to_path_buf(), 0)], 0, false, false, false);
    while let Some((d, depth)) = st.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            seen += 1;
            if seen > 600 { break }
            let n = e.file_name().to_string_lossy().to_lowercase();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if depth < 2 && !is_link(&m) { st.push((e.path(), depth + 1)) }
            } else {
                part |= unfinished(&n);
                archive |= is_archive(&n);
                installer |= n.ends_with(".iso") || n.ends_with(".msi") || (n.ends_with(".exe") && (n.contains("setup") || n.contains("install")));
            }
        }
    }
    // A repack's own data files may be archives; its installer is what matters then.
    if part { Kind::Unfinished } else if installer { Kind::Installer } else if archive { Kind::Bundle } else { Kind::Other }
}

pub fn list(dirs: &[String]) -> Vec<Setup> {
    let mut v: Vec<Setup> = vec![];
    for d in dirs {
        let mut parts = vec![];
        let start = v.len();
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let low = name.to_lowercase();
            if is_link(&m) || low == "desktop.ini" || low == "thumbs.db" { continue }
            if m.is_file() && continuation(&low) {
                parts.push((e.path(), low, m.len()));
                continue;
            }
            let kind = if m.is_dir() { folder_kind(&e.path()) } else if unfinished(&low) { Kind::Unfinished } else if is_archive(&low) { Kind::Archive }
                else if [".exe", ".iso", ".msi"].iter().any(|x| low.ends_with(x)) { Kind::Installer } else { Kind::Other };
            v.push(Setup { path: e.path(), parts: vec![], name, kind, when: when(&m), bytes: m.is_file().then_some(m.len()) });
        }
        for (p, low, len) in parts {
            let own = v[start..].iter_mut().find(|s| s.kind == Kind::Archive && low.starts_with(&format!("{}.", clean_archive_name(&s.name).to_lowercase())));
            match own {
                Some(s) => { s.parts.push(p); s.bytes = s.bytes.map(|b| b + len) }
                None => v.push(Setup { name: p.file_name().unwrap_or_default().to_string_lossy().into_owned(), path: p, parts: vec![], kind: Kind::Other, when: 0, bytes: Some(len) }),
            }
        }
    }
    v.sort_by_key(|s| -s.when);
    v
}

/// Someone may pick part 2 of a split download; 7-Zip needs part 1.
pub fn first_part(p: &Path) -> PathBuf {
    let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if p.is_file() && continuation(&n) {
        for e in p.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let m = e.file_name().to_string_lossy().into_owned();
            if is_archive(&m) && n.starts_with(&format!("{}.", clean_archive_name(&m).to_lowercase())) {
                return e.path();
            }
        }
    }
    p.to_path_buf()
}

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    Installed(String),
    /// A game with a similar name is installed.
    Similar(String),
    /// Installed or extracted once, but not there now.
    Before(String),
    Never,
}

fn plain(s: &str) -> String {
    let n = norm(&clean_name(s));
    n.strip_suffix("new").filter(|x| x.len() > 4).map(String::from).unwrap_or(n)
}

/// `extracted`: normalised download path -> folder it was extracted to.
pub fn status(s: &Setup, games: &[Game], extracted: &HashMap<String, String>) -> Status {
    let key = np(&s.path);
    if let Some(d) = extracted.get(&key) {
        let d = norm_path(d);
        return match games.iter().find(|g| is_inside(&g.key, &d) || is_inside(&d, &g.key)) {
            Some(g) if g.installed => Status::Installed(g.name.clone()),
            Some(g) => Status::Before(g.name.clone()),
            None => Status::Before(d.rsplit('\\').next().unwrap_or("").into()),
        };
    }
    let own = |g: &&Game| !g.setup_dir.is_empty() && norm_path(&g.setup_dir) == key;
    if let Some(g) = games.iter().filter(|g| g.installed).find(own) {
        return Status::Installed(g.name.clone());
    }
    let base = if s.path.is_dir() { s.name.clone() } else { clean_archive_name(&s.name) };
    let me = plain(&base);
    if me.len() < 3 {
        return Status::Never;
    }
    let names = |g: &Game| [plain(&g.name), plain(&Path::new(&g.install_dir).file_name().unwrap_or_default().to_string_lossy())];
    if let Some(g) = games.iter().filter(|g| g.installed).find(|g| names(g).contains(&me)) {
        return Status::Installed(g.name.clone());
    }
    if let Some(g) = games.iter().find(|g| names(g).contains(&me)) {
        return Status::Before(g.name.clone());
    }
    let near = games.iter().filter(|g| g.installed && !g.hidden)
        .filter(|g| names(g).iter().any(|n| n.len() >= 6 && me.len() >= 6 && (n.contains(&me) || me.contains(n.as_str()))))
        .max_by_key(|g| g.name.len());
    near.map_or(Status::Never, |g| Status::Similar(g.name.clone()))
}

/// Deletes one setup after checking it really is one: directly inside a setup folder,
/// and not a folder that holds a game, another watched folder or GameHub itself.
pub fn delete(s: &Setup, setup_dirs: &[String], keep: &[String], recycle: bool) -> Result<(), String> {
    for p in std::iter::once(&s.path).chain(&s.parts) {
        let n = np(p);
        let direct = p.parent().is_some_and(|d| setup_dirs.iter().any(|x| norm_path(x) == np(d)));
        if !direct {
            return Err("It is not directly inside one of your setup folders, so it was left alone.".into());
        }
        if keep.iter().chain(setup_dirs).map(|k| norm_path(k)).any(|k| !k.is_empty() && is_inside(&k, &n)) {
            return Err("It contains an installed game or a folder GameHub protects, so it was left alone.".into());
        }
    }
    for p in s.parts.iter().chain(std::iter::once(&s.path)) {
        match crate::uninstall::remove(&Target::Path(p.to_string_lossy().into_owned()), recycle) {
            Outcome::Done => {}
            Outcome::NeedsAdmin => return Err("Windows wants administrator rights for this one. Delete it in File Explorer.".into()),
            Outcome::Failed(e) => return Err(e),
        }
    }
    Ok(())
}

/// Sleeps until Windows reports a change at the top of a setup folder. Exists only while
/// a page that shows the list is open.
pub struct Watch(isize);
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe { SetEvent(self.0 as HANDLE) };
    }
}
pub fn watch(dirs: &[String], changed: impl Fn() + Send + 'static) -> Option<Watch> {
    unsafe {
        let stop = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        if stop.is_null() {
            return None;
        }
        let (s, dirs) = (stop as isize, dirs.to_vec());
        std::thread::spawn(move || {
            let mut h: Vec<HANDLE> = vec![s as HANDLE];
            for d in dirs.iter().take(30) {
                let c = FindFirstChangeNotificationW(wide(d).as_ptr(), 0, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME);
                if c != INVALID_HANDLE_VALUE && !c.is_null() { h.push(c) }
            }
            loop {
                let r = WaitForMultipleObjects(h.len() as u32, h.as_ptr(), 0, INFINITE);
                if r == WAIT_OBJECT_0 || r >= WAIT_OBJECT_0 + h.len() as u32 { break }
                // Several changes usually come together: wait a moment, then report once.
                if WaitForSingleObject(h[0], 400) == WAIT_OBJECT_0 { break }
                if FindNextChangeNotification(h[(r - WAIT_OBJECT_0) as usize]) == 0 { break }
                changed();
            }
            for c in &h[1..] { FindCloseChangeNotification(*c); }
            CloseHandle(h[0]);
        });
        Some(Watch(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn game(n: &str, dir: &str, on: bool) -> Game {
        Game { name: n.into(), install_dir: dir.into(), key: norm_path(dir), installed: on, ..Default::default() }
    }
    #[test]
    fn lists_matches_and_guards() {
        let root = std::env::temp_dir().join(format!("gh-setups-{}", std::process::id()));
        let put = |p: &str| { let p = root.join(p); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "12345").unwrap() };
        for p in ["Split.part1.rar", "Split.part2.rar", "Cool.Game.v1.2.zip", "Next.zip.fdmdownload", "Repack\\setup.exe", "Repack\\data.zip", "Bundle\\a.zip", "Notes\\x.txt"] { put(p) }
        let dirs = vec![root.to_string_lossy().into_owned()];
        let v = list(&dirs);
        let get = |n: &str| v.iter().find(|s| s.name == n).unwrap();
        assert_eq!(v.len(), 6);
        assert_eq!((get("Split.part1.rar").parts.len(), get("Split.part1.rar").bytes), (1, Some(10)));
        assert_eq!((get("Next.zip.fdmdownload").kind, get("Repack").kind, get("Bundle").kind, get("Notes").kind), (Kind::Unfinished, Kind::Installer, Kind::Bundle, Kind::Other));
        assert_eq!(first_part(&root.join("Split.part2.rar")), root.join("Split.part1.rar"));

        let none = HashMap::new();
        let on = [game("Cool Game", "Q:\\Games\\Cool Game", true)];
        assert_eq!(status(get("Cool.Game.v1.2.zip"), &on, &none), Status::Installed("Cool Game".into()));
        assert_eq!(status(get("Cool.Game.v1.2.zip"), &[game("Cool Game", "Q:\\Games\\Cool Game", false)], &none), Status::Before("Cool Game".into()));
        assert_eq!(status(get("Cool.Game.v1.2.zip"), &[game("Cool Game Deluxe", "Q:\\x\\Cool Game Deluxe", true)], &none), Status::Similar("Cool Game Deluxe".into()));
        assert_eq!(status(get("Bundle"), &on, &none), Status::Never);
        let ex = HashMap::from([(np(&root.join("Bundle")), "Q:\\Games\\Cool Game".to_string())]);
        assert_eq!(status(get("Bundle"), &on, &ex), Status::Installed("Cool Game".into()));

        // Refused before anything is touched.
        assert!(delete(get("Bundle"), &["Q:\\Other".into()], &[], false).is_err());
        assert!(delete(get("Bundle"), &dirs, &[root.join("Bundle\\Game").to_string_lossy().into_owned()], false).is_err());
        assert!(root.join("Bundle\\a.zip").exists());
        assert!(delete(get("Split.part1.rar"), &dirs, &[], false).is_ok());
        assert!(!root.join("Split.part1.rar").exists() && !root.join("Split.part2.rar").exists() && root.join("Cool.Game.v1.2.zip").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn watcher_reports_and_stops() {
        let root = std::env::temp_dir().join(format!("gh-watch-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let w = watch(&[root.to_string_lossy().into_owned()], move || { let _ = tx.send(()); }).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::write(root.join("new.zip"), "x").unwrap();
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok());
        drop(w);
        // The sender is dropped when the thread ends.
        let t = std::time::Instant::now();
        while rx.recv_timeout(std::time::Duration::from_secs(1)) != Err(std::sync::mpsc::RecvTimeoutError::Disconnected) { assert!(t.elapsed().as_secs() < 5) }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
