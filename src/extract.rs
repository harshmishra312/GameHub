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

pub fn run(job: &Job, cancel: &Arc<AtomicBool>, tx: &dyn Fn(Msg)) -> Result<PathBuf, Fail> {
    let log = |s: String| tx(Msg::Log(s));
    let r = Run { exe: seven_zip()?, pw: &job.password, cancel, tx };
    if job.password.contains(['\n', '\r']) {
        return Err(Fail::Other("The password contains a line break.".into()));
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
    let dest = job.dest_root.join(safe_name(&name));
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
    let ours = !dest.exists();
    if ours { log(format!("Creating {}", dest.display())) } else { log(format!("The folder already exists, so files will be merged into {}", dest.display())) }
    std::fs::create_dir_all(&dest).map_err(|e| Fail::Other(e.to_string()))?;
    let res = work(&r, &list, &dest, &log);
    if res.is_err() {
        if ours {
            // Only ever a folder this run created a moment ago.
            let _ = std::fs::remove_dir_all(&dest);
            log("Removed the half-extracted folder.".into());
        } else {
            log("That folder existed before, so it was left as it is. It may now hold a mix of old and new files.".into());
        }
    }
    res.map(|_| dest)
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
        run(&Job { source: src.into(), dest_root: out.into(), password: pw.into(), name_from_folder: false }, &Arc::new(AtomicBool::new(false)), &|_| {})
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
            assert_eq!(read("Game/game.exe"), "NEW");
            assert_eq!(read("Game/extra.dll"), "extra");
            assert_eq!(read("Game/data/keep.txt"), "keep");
            assert!(d.join("Game/mods/ordinary.zip").is_file(), "the game's own zips stay closed");
            assert!(!d.join(format!("Fix.{ext}")).exists());
            assert!(src.is_file(), "the download is never touched");
            std::fs::remove_dir_all(&t).unwrap();
        }
    }
}
