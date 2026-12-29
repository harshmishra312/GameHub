//! Extract & Merge: opens a password-protected download, then the archive inside it,
//! and puts the inner files over the outer ones, like the original tool did.
use crate::util::*;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub enum Msg {
    Log(String),
    /// Current archive, percent done.
    Progress(String, u8),
    Done(Result<PathBuf, Fail>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    WrongPassword(String),
    Cancelled,
    Other(String),
}

pub struct Job {
    pub source: PathBuf,
    pub dest_root: PathBuf,
    pub password: String,
    pub name_from_folder: bool,
    /// Where this same download went the last time.
    pub previous: Option<PathBuf>,
}

pub fn seven_zip() -> Result<PathBuf, Fail> {
    let p = std::env::var("GAMEHUB_7Z").map(PathBuf::from).unwrap_or_else(|_| crate::config::app_dir().join("bin\\7z.exe"));
    if p.is_file() && p.with_file_name("7z.dll").is_file() { Ok(p) } else { Err(Fail::Other("7z.exe or 7z.dll is missing from GameHub's bin folder.".into())) }
}

/// Part 2 and later of a split archive; 7-Zip opens these by itself from part 1.
pub fn continuation(n: &str) -> bool {
    let n = n.to_lowercase();
    let ext = n.rsplit('.').next().unwrap_or("");
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if ext.len() == 3 && (ext.starts_with('z') || ext.starts_with('r')) && digits(&ext[1..]) {
        return true;
    }
    if ext.len() == 3 && digits(ext) && ext != "001" {
        return true;
    }
    n.strip_suffix(".rar").and_then(|s| s.rsplit_once(".part")).is_some_and(|(_, d)| digits(d) && d.trim_start_matches('0') != "1")
}

pub fn is_archive(n: &str) -> bool {
    let l = n.to_lowercase();
    if continuation(&l) {
        return false;
    }
    [".zip", ".7z", ".rar", ".001"].iter().any(|e| l.ends_with(e)) || (l.ends_with(".exe") && (l.contains("sfx") || l.contains("selfextract") || l.contains("self-extract")))
}

pub fn clean_archive_name(n: &str) -> String {
    let mut s = n.to_string();
    let l = s.to_lowercase();
    if let Some((a, d)) = l.strip_suffix(".rar").and_then(|x| x.rsplit_once(".part")) {
        if d.chars().all(|c| c.is_ascii_digit()) {
            s.truncate(a.len());
            return s;
        }
    }
    for e in [".001", ".zip", ".7z", ".rar", ".exe"] {
        if s.to_lowercase().ends_with(e) {
            s.truncate(s.len() - e.len());
        }
    }
    s
}

/// Shallowest first, then by name.
fn archives_in(root: &Path) -> Vec<(usize, PathBuf)> {
    let mut v = vec![];
    let mut st = vec![(0, root.to_path_buf())];
    while let Some((d, p)) = st.pop() {
        for e in std::fs::read_dir(&p).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() && !is_link(&m) {
                st.push((d + 1, e.path()));
            } else if m.is_file() && is_archive(&e.file_name().to_string_lossy()) {
                v.push((d, e.path()));
            }
        }
    }
    v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    v
}

fn explain(o: &str, code: i32) -> String {
    let l = o.to_lowercase();
    let has = |x: &[&str]| x.iter().any(|s| l.contains(s));
    if has(&["not enough space", "disk full"]) { return "The drive ran out of space.".into() }
    if has(&["unexpected end of"]) { return "The file ends early, so the download is incomplete. Downloading it again should fix it.".into() }
    if has(&["cannot open the file as archive", "is not archive", "missing volume"]) { return "It could not be opened. Usually the download is incomplete, or a part of a split set is missing.".into() }
    if has(&["unsupported method"]) { return "It uses a compression method this copy of 7-Zip cannot read.".into() }
    if has(&["crc failed", "data error"]) { return "The file is damaged. Downloading it again is usually the fix.".into() }
    if has(&["cannot delete", "cannot create", "access is denied", "being used by another process"]) { return "Windows would not let a file be replaced. Close the game and try again.".into() }
    o.lines().filter(|x| x.to_lowercase().contains("error")).take(2).map(|x| x.trim()).collect::<Vec<_>>().join(" / ").chars().take(300).collect::<String>() + &format!(" (7-Zip code {code})")
}

struct Run<'a> {
    exe: PathBuf,
    pw: &'a str,
    cancel: &'a AtomicBool,
    tx: &'a dyn Fn(Msg),
}

impl Run<'_> {
    fn cmd(&self, args: &[&std::ffi::OsStr]) -> Command {
        let mut c = Command::new(&self.exe);
        // No window, and below-normal priority so a running game keeps the processor.
        c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(0x0800_0000 | 0x4000);
        c
    }

    fn start(&self, args: &[&std::ffi::OsStr], mut on: impl FnMut(&str)) -> Result<(i32, String), Fail> {
        let mut c = self.cmd(args).spawn().map_err(|e| Fail::Other(format!("Could not start 7-Zip: {e}")))?;
        // The password goes through 7-Zip's input, so it never appears in the process list.
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(format!("{}\n", self.pw).as_bytes());
        }
        let mut er = c.stderr.take().unwrap();
        let t = std::thread::spawn(move || {
            let mut b = vec![];
            let _ = er.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        });
        let mut out = c.stdout.take().unwrap();
        let mut all = vec![];
        let mut buf = [0u8; 8192];
        loop {
            let n = out.read(&mut buf).unwrap_or(0);
            if n == 0 { break }
            on(&String::from_utf8_lossy(&buf[..n]));
            all.extend_from_slice(&buf[..n]);
            if self.cancel.load(Ordering::Relaxed) {
                let _ = c.kill();
                let _ = c.wait();
                return Err(Fail::Cancelled);
            }
        }
        let code = c.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        Ok((code, format!("{}\n{}", String::from_utf8_lossy(&all), t.join().unwrap_or_default())))
    }

    fn check(&self, a: &Path, code: i32, o: &str) -> Result<(), Fail> {
        if code == 0 {
            return Ok(());
        }
        let n = a.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let l = o.to_lowercase();
        if l.contains("wrong password") || l.contains("cannot open encrypted archive") {
            return Err(Fail::WrongPassword(n));
        }
        Err(Fail::Other(format!("Could not extract {n}. {}", explain(o, code))))
    }

    /// (file paths inside, anything encrypted)
    fn list(&self, a: &Path) -> Result<(Vec<String>, bool, u64), Fail> {
        let (code, o) = self.start(&["l".as_ref(), "-slt".as_ref(), "-ba".as_ref(), "-sccUTF-8".as_ref(), a.as_os_str()], |_| {})?;
        self.check(a, code, &o)?;
        let (mut v, mut enc, mut size, mut cur, mut dir) = (vec![], false, 0u64, None::<String>, false);
        for l in o.lines().chain(std::iter::once("Path = ")) {
            // With hidden file names, 7-Zip's password question shares the first line.
            let l = l.find("Path = ").filter(|i| *i > 0 && l.contains("password")).map(|i| &l[i..]).unwrap_or(l);
            if let Some(p) = l.strip_prefix("Path = ") {
                if let Some(c) = cur.take().filter(|c| !dir && !c.is_empty()) { v.push(c) }
                cur = Some(p.trim().to_string());
                dir = false;
            } else if l.starts_with("Folder = +") || l.strip_prefix("Attributes = ").is_some_and(|a| a.starts_with('D')) {
                dir = true;
            } else if l.starts_with("Encrypted = +") {
                enc = true;
            } else if let Some(s) = l.strip_prefix("Size = ") {
                size += s.trim().parse::<u64>().unwrap_or(0);
            }
        }
        Ok((v, enc, size))
    }

    fn extract(&self, a: &Path, to: &Path) -> Result<(), Fail> {
        let name = a.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let o_arg = std::ffi::OsString::from(format!("-o{}", to.display()));
        let mut last = 255;
        let (code, o) = self.start(&["x".as_ref(), a.as_os_str(), &o_arg, "-aoa".as_ref(), "-y".as_ref(), "-bsp1".as_ref(), "-bb0".as_ref(), "-sccUTF-8".as_ref()], |s| {
            if let Some(p) = s.rfind('%').and_then(|i| s[..i].rsplit(|c: char| !c.is_ascii_digit()).next()?.parse::<u8>().ok()) {
                if p != last && p <= 100 {
                    last = p;
                    (self.tx)(Msg::Progress(name.clone(), p));
                }
            }
        })?;
        self.check(a, code, &o)
    }
}

/// Where the inner files belong: the folder in which most of them replace something.
/// With no overlap they go to the top, as in the original tool.
fn merge_base(dest: &Path, files: &[String]) -> PathBuf {
    let mut c = vec![dest.to_path_buf()];
    for d in 0..2 {
        for p in c.clone().iter().filter(|p| p.components().count() == dest.components().count() + d) {
            c.extend(std::fs::read_dir(p).into_iter().flatten().flatten().filter(|e| e.metadata().is_ok_and(|m| m.is_dir() && !is_link(&m))).map(|e| e.path()));
        }
    }
    let score = |b: &Path| files.iter().take(3000).filter(|f| b.join(f.replace('/', "\\")).is_file()).count();
    let mut best = (score(dest), dest.to_path_buf());
    for p in c.into_iter().skip(1).take(500) {
        let s = score(&p);
        if s > best.0 { best = (s, p) }
    }
    best.1
}

/// Copied passwords often bring a space, a line break or invisible characters along.
fn tidy(pw: &str) -> String {
    pw.replace(|c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'), "").trim().to_string()
}

/// Tries the password exactly as given, and only if that is refused without what copying added.
pub fn run(job: &Job, cancel: &Arc<AtomicBool>, tx: &dyn Fn(Msg)) -> Result<PathBuf, Fail> {
    let clean = tidy(&job.password);
    match attempt(job, &job.password, cancel, tx) {
        Err(Fail::WrongPassword(_)) if clean != job.password => {
            tx(Msg::Log("Trying the password without the spaces around it…".into()));
            attempt(job, &clean, cancel, tx)
        }
        r => r,
    }
}

fn attempt(job: &Job, pw: &str, cancel: &Arc<AtomicBool>, tx: &dyn Fn(Msg)) -> Result<PathBuf, Fail> {
    let log = |s: String| tx(Msg::Log(s));
    let r = Run { exe: seven_zip()?, pw, cancel, tx };
    // A line break would end the password early in 7-Zip's input.
    if pw.contains(['\n', '\r']) {
        return Err(Fail::WrongPassword(job.source.file_name().unwrap_or_default().to_string_lossy().into_owned()));
    }
    let list: Vec<(usize, PathBuf)> = if job.source.is_file() { vec![(0, job.source.clone())] } else if job.source.is_dir() { archives_in(&job.source) } else { return Err(Fail::Other("That download no longer exists.".into())) };
    if list.is_empty() {
        return Err(Fail::Other("No zip, rar or 7z archives were found there.".into()));
    }
    if job.dest_root.as_os_str().is_empty() {
        return Err(Fail::Other("Choose where extracted games should go first.".into()));
    }
    let first = list[0].1.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let name = if job.name_from_folder && job.source.is_dir() { job.source.file_name().unwrap_or_default().to_string_lossy().into_owned() } else { clean_archive_name(&first) };
    log(format!("Found {} archive{}. Reading contents…", list.len(), if list.len() == 1 { "" } else { "s" }));
    let mut need = 0;
    for (_, a) in &list {
        need += r.list(a)?.2;
    }
    std::fs::create_dir_all(&job.dest_root).map_err(|e| Fail::Other(format!("Could not open the destination folder: {e}")))?;
    if let Some(f) = crate::saves::free_space(&job.dest_root) {
        if need > f {
            return Err(Fail::Other(format!("Not enough space: this needs about {} and {} is free.", fmt_bytes(need), fmt_bytes(f))));
        }
    }
    // Everything lands in a folder of its own first, so a failed run can never damage a game that is already there.
    let mut part = job.dest_root.join(format!("{}{PART}", safe_name(&name)));
    for i in 2.. {
        if !part.exists() { break }
        part = job.dest_root.join(format!("{} {i}{PART}", safe_name(&name)));
    }
    std::fs::create_dir(&part).map_err(|e| Fail::Other(e.to_string()))?;
    if let Err(e) = work(&r, &list, &part, &log) {
        // Only ever the folder this run created a moment ago.
        let _ = std::fs::remove_dir_all(&part);
        log("Removed the half-extracted folder.".into());
        return Err(e);
    }
    let d = settle(&part, &job.dest_root, &safe_name(&name), job.previous.as_deref(), &log)
        .map_err(|e| Fail::Other(format!("Everything was extracted, but Windows would not let the files be moved into place ({e}). Close the game if it is running. The files are in {}", part.display())))?;
    log(format!("The game is in {}", d.display()));
    Ok(d)
}

/// The end of the name a folder has while it is being filled. The library skips these.
pub const PART: &str = ".gamehub-part";

/// The one folder inside `d`, when next to it there are at most a few notes.
fn only_folder(d: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let (mut dir, mut notes) = (None, vec![]);
    for e in std::fs::read_dir(d).ok()?.flatten() {
        let m = e.metadata().ok()?;
        if m.is_dir() && !is_link(&m) {
            if dir.replace(e.path()).is_some() { return None }
        } else if m.is_file() && ["txt", "url", "nfo", "html", "htm", "md", "jpg", "png"].iter().any(|x| e.path().extension().is_some_and(|y| y.eq_ignore_ascii_case(x))) {
            notes.push(e.path());
        } else {
            return None;
        }
    }
    dir.map(|d| (d, notes))
}

/// Virus scanners hold on to new files for a moment, so a refused move is tried again.
fn move_to(a: &Path, b: &Path) -> std::io::Result<()> {
    let mut n = 0;
    loop {
        match std::fs::rename(a, b) {
            Err(e) if n < 20 && e.kind() == std::io::ErrorKind::PermissionDenied => { n += 1; std::thread::sleep(std::time::Duration::from_millis(250)) }
            r => return r,
        }
    }
}

/// Moves everything in `a` over what is in `b`, replacing files with the same name.
fn move_over(a: &Path, b: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(a)?.flatten() {
        let (from, to) = (e.path(), b.join(e.file_name()));
        if e.metadata()?.is_dir() && to.is_dir() {
            move_over(&from, &to)?;
        } else {
            if let Ok(m) = std::fs::metadata(&to) {
                let mut p = m.permissions();
                if p.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    p.set_readonly(false);
                    let _ = std::fs::set_permissions(&to, p);
                }
            }
            move_to(&from, &to)?;
        }
    }
    std::fs::remove_dir(a)
}

/// Puts the finished files in place without a folder inside a folder: "X.v1.0\X\X.exe" becomes "X\X.exe".
/// `previous`: where this same download went before.
fn settle(part: &Path, root: &Path, outer: &str, previous: Option<&Path>, log: &dyn Fn(String)) -> std::io::Result<PathBuf> {
    let mut game = part.to_path_buf();
    let mut name = outer.to_string();
    let plain = norm(&clean_name(outer));
    for _ in 0..4 {
        let Some((d, notes)) = only_folder(&game) else { break };
        for n in notes {
            let to = d.join(n.file_name().unwrap_or_default());
            if !to.exists() { move_to(&n, &to)? } else { std::fs::remove_file(&n)? }
        }
        let own = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let o = norm(&own);
        // The game's own folder name is nicer than the download's, but "Windows" or "build" says nothing.
        if name == outer && o.len() >= 3 && plain.len() >= 3 && (o.starts_with(&plain) || plain.starts_with(&o)) { name = own }
        game = d;
    }
    let before = previous.filter(|p| p.is_dir() && p.parent().is_some_and(|x| np(x) == np(root)));
    let to = match before {
        Some(p) => p.to_path_buf(),
        // A folder with that short name that did not come from this download is left alone.
        None if root.join(&name).exists() => root.join(outer),
        None => root.join(&name),
    };
    if to.exists() {
        let to_in = only_folder(&to).map(|x| x.0).unwrap_or(to.clone());
        log(format!("The game was already there, so the new files replace the old ones in {}", to_in.display()));
        move_over(&game, &to_in)?;
    } else {
        move_to(&game, &to)?;
    }
    // What is left are the empty folders around it; this refuses to remove anything that isn't empty.
    let mut d = game.parent();
    while let Some(x) = d.filter(|x| x.starts_with(part)) {
        let _ = std::fs::remove_dir(x);
        d = x.parent();
    }
    Ok(to)
}

fn work(r: &Run, list: &[(usize, PathBuf)], dest: &Path, log: &dyn Fn(String)) -> Result<(), Fail> {
    let show = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    for (i, (_, a)) in list.iter().enumerate() {
        let to = if i == 0 { dest.to_path_buf() } else { merge_base(dest, &r.list(a)?.0) };
        log(format!("Extracting {}", show(a)));
        r.extract(a, &to)?;
    }
    // Archives that came out of the download itself. Games also contain ordinary zips
    // (mods, textures), so deeper ones are only opened when they are password protected too.
    let mut done: Vec<PathBuf> = vec![];
    for _ in 0..3 {
        let inner: Vec<_> = archives_in(dest).into_iter().filter(|(d, p)| *d <= 2 && !done.contains(p)).collect();
        if inner.is_empty() {
            break;
        }
        for (depth, a) in inner {
            done.push(a.clone());
            let (files, enc, _) = match r.list(&a) {
                Ok(x) => x,
                Err(Fail::Other(_)) => continue, // not a real archive: leave the game's file alone
                Err(e) => return Err(e),
            };
            if !enc && depth > 0 {
                continue;
            }
            // Set the archive aside first, so it cannot count as part of the game.
            let to = merge_base(dest, &files);
            log(format!("Merging {} into {}", show(&a), to.strip_prefix(dest).ok().filter(|p| !p.as_os_str().is_empty()).map(|p| p.display().to_string()).unwrap_or("the game folder".into())));
            r.extract(&a, &to)?;
            // The extracted copy of the inner archive is not needed any more; the download still has it.
            if !files.iter().any(|f| to.join(f.replace('/', "\\")) == a) {
                let _ = std::fs::remove_file(&a);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_parts() {
        for n in ["a.z01", "a.r00", "a.part2.rar", "a.part10.rar", "a.7z.002"] { assert!(!is_archive(n), "{n}") }
        for n in ["a.zip", "a.part1.rar", "a.part01.rar", "a.7z.001", "a.RAR"] { assert!(is_archive(n), "{n}") }
        assert_eq!(clean_archive_name("Base v1.0.part1.rar"), "Base v1.0");
        assert_eq!(clean_archive_name("Base.7z.001"), "Base");
    }

    fn sh(dir: &Path, args: &[&str]) {
        let z = std::env::var("GAMEHUB_7Z").unwrap();
        assert!(Command::new(z).args(args).current_dir(dir).output().unwrap().status.success());
    }
    fn put(p: PathBuf, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }
    fn go(src: &Path, out: &Path, pw: &str) -> Result<PathBuf, Fail> {
        run(&Job { source: src.into(), dest_root: out.into(), password: pw.into(), name_from_folder: false, previous: None }, &Arc::new(AtomicBool::new(false)), &|_| {})
    }

    #[test]
    fn no_folder_in_a_folder() {
        let t = std::env::temp_dir().join(format!("gh-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let read = |p: &str| std::fs::read_to_string(t.join(p)).unwrap();
        let s = |outer: &str, prev: Option<&Path>| settle(&t.join("p"), &t, outer, prev, &|_| {}).unwrap();
        put(t.join("p/Liars Bar/Liar's Bar.exe"), "1");
        put(t.join("p/readme.txt"), "note");
        assert_eq!(s("Liars.Bar.v0.956-OFME", None), t.join("Liars Bar"));
        assert_eq!((read("Liars Bar/Liar's Bar.exe"), read("Liars Bar/readme.txt")), ("1".into(), "note".into()));
        assert!(!t.join("p").exists());
        // The same download again replaces its own files and keeps the rest.
        put(t.join("Liars Bar/save.dat"), "mine");
        put(t.join("p/Liars Bar/Liar's Bar.exe"), "2");
        assert_eq!(s("Liars.Bar.v0.956-OFME", Some(&t.join("Liars Bar"))), t.join("Liars Bar"));
        assert_eq!((read("Liars Bar/Liar's Bar.exe"), read("Liars Bar/save.dat")), ("2".into(), "mine".into()));
        // A different download never touches that folder.
        put(t.join("p/Liars Bar/Liar's Bar.exe"), "3");
        assert_eq!(s("Liars.Bar.v2", None), t.join("Liars.Bar.v2"));
        assert_eq!((read("Liars Bar/Liar's Bar.exe"), read("Liars.Bar.v2/Liar's Bar.exe")), ("2".into(), "3".into()));
        // Already flat: only the name of the download is there to use.
        put(t.join("p/a.exe"), "4");
        put(t.join("p/data/x"), "5");
        assert_eq!(s("Flat", None), t.join("Flat"));
        assert_eq!((read("Flat/a.exe"), read("Flat/data/x")), ("4".into(), "5".into()));
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// A downloaded folder: the locked game, and a locked fix in a folder of its own beside it.
    #[test]
    fn folder_download() {
        if std::env::var("GAMEHUB_7Z").is_err() { return }
        let t = std::env::temp_dir().join(format!("gh-fold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        put(t.join("w/Safe TV/game.exe"), "old");
        put(t.join("w/Safe TV/keep.txt"), "keep");
        put(t.join("i/game.exe"), "NEW");
        put(t.join("i/fix.dll"), "fix");
        let src = t.join("Safe-TV");
        std::fs::create_dir_all(src.join("Fix Repair")).unwrap();
        sh(&t.join("w"), &["a", "../Safe-TV/Safe-TV.v1.7z", "Safe TV", "-ppa ss w1", "-mhe=on"]);
        sh(&t.join("i"), &["a", "../Safe-TV/Fix Repair/Fix.7z", "game.exe", "fix.dll", "-ppa ss w1", "-mhe=on"]);
        let out = t.join("out");
        assert_eq!(go(&src, &out, "nope"), Err(Fail::WrongPassword("Safe-TV.v1.7z".into())));
        assert_eq!(go(&src, &out, "pa  ss w1"), Err(Fail::WrongPassword("Safe-TV.v1.7z".into())), "spaces inside count");
        // Copied along with a space, a line break and an invisible character.
        let d = go(&src, &out, " \u{feff}pa ss w1\u{200b} \r\n").unwrap();
        let read = |p: &str| std::fs::read_to_string(d.join(p)).unwrap();
        assert_eq!((read("game.exe"), read("fix.dll"), read("keep.txt")), ("NEW".into(), "fix".into(), "keep".into()));
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
        assert!(src.join("Fix Repair/Fix.7z").is_file(), "the download is never touched");
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// The exact layout described: a locked zip holding a folder and a second locked zip.
    #[test]
    fn nested_download() {
        if std::env::var("GAMEHUB_7Z").is_err() { return }
        for hidden_names in [false, true] {
            let t = std::env::temp_dir().join(format!("gh-ex-{}-{hidden_names}", std::process::id()));
            let _ = std::fs::remove_dir_all(&t);
            put(t.join("w/Game/game.exe"), "old");
            put(t.join("w/Game/data/keep.txt"), "keep");
            put(t.join("w/Game/mods/plain.txt"), "x");
            sh(&t.join("w/Game/mods"), &["a", "ordinary.zip", "plain.txt"]);
            put(t.join("i/game.exe"), "NEW");
            put(t.join("i/extra.dll"), "extra");
            // The zip format itself only allows plain characters in passwords.
            let (ext, h, pw) = if hidden_names { ("7z", "-mhe=on", "pä ss w1") } else { ("zip", "-mem=AES256", "pa ss w1") };
            let p_arg = format!("-p{pw}");
            sh(&t.join("i"), &["a", &format!("../w/Fix.{ext}"), "game.exe", "extra.dll", &p_arg, h]);
            sh(&t.join("w"), &["a", &format!("../My Game v1.{ext}"), "Game", &format!("Fix.{ext}"), &p_arg, h]);
            let src = t.join(format!("My Game v1.{ext}"));
            let out = t.join("out");
            assert!(matches!(go(&src, &out, "nope"), Err(Fail::WrongPassword(_))));
            assert!(!out.join("My Game v1").exists(), "failed run cleans up");
            let d = go(&src, &out, pw).unwrap();
            let read = |p: &str| std::fs::read_to_string(d.join(p)).unwrap();
            assert_eq!(d, out.join("My Game v1"), "'Game' says nothing, so the download's name stays");
            assert_eq!(read("game.exe"), "NEW");
            assert_eq!(read("extra.dll"), "extra");
            assert_eq!(read("data/keep.txt"), "keep");
            assert!(d.join("mods/ordinary.zip").is_file(), "the game's own zips stay closed");
            assert!(!d.join(format!("Fix.{ext}")).exists());
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1, "nothing temporary is left");
            assert!(src.is_file(), "the download is never touched");
            std::fs::remove_dir_all(&t).unwrap();
        }
    }
}
