//! What is ticked in the uninstall lists, down to single files, and how each entry is
//! shown in plain words. Nothing in here deletes anything.
use crate::uninstall::{Item, Target};
use crate::util::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Kid {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
    pub bytes: u64,
}

/// One level of a folder, folders first. Read only when someone opens it.
pub fn kids(p: &Path) -> Vec<Kid> {
    let mut v: Vec<Kid> = std::fs::read_dir(p).into_iter().flatten().flatten().filter_map(|e| {
        let m = e.metadata().ok()?;
        let dir = m.is_dir() && !is_link(&m);
        Some(Kid { name: e.file_name().to_string_lossy().into_owned(), bytes: if dir { dir_size(&e.path()).0 } else { m.len() }, dir, path: e.path() })
    }).collect();
    v.sort_by_key(|k| (!k.dir, k.name.to_lowercase()));
    v
}

#[derive(Default)]
pub struct Picks {
    /// Whether each listed entry is ticked as a whole.
    pub sel: Vec<bool>,
    /// Folders and files further down that differ from the folder around them.
    marks: BTreeMap<String, bool>,
    /// Opened folders. `None` while being read.
    pub kids: HashMap<String, Option<Vec<Kid>>>,
    pub open: HashSet<String>,
}

fn path_of(t: &Target) -> Option<&Path> {
    if let Target::Path(p) = t { Some(Path::new(p)) } else { None }
}

impl Picks {
    pub fn new(n: usize) -> Picks {
        Picks { sel: vec![false; n], ..Default::default() }
    }
    /// Ticked or not, following the nearest folder above that has its own mark.
    pub fn on(&self, path: &str, root: &str, whole: bool) -> bool {
        let mut p = path;
        while p.len() > root.len() {
            if let Some(v) = self.marks.get(p) { return *v }
            let Some((up, _)) = p.rsplit_once('\\') else { break };
            p = up;
        }
        whole
    }
    /// True when something further down differs.
    pub fn mixed(&self, path: &str) -> bool {
        let from = format!("{path}\\");
        self.marks.range(from.clone()..).next().is_some_and(|(k, _)| k.starts_with(&from))
    }
    fn clear(&mut self, path: &str) {
        let from = format!("{path}\\");
        self.marks.retain(|k, _| !k.starts_with(&from));
    }
    pub fn set_item(&mut self, i: usize, t: &Target, v: bool) {
        self.sel[i] = v;
        if let Some(p) = path_of(t) { self.clear(&np(p)) }
    }
    pub fn set_path(&mut self, path: &str, root: &str, whole: bool, v: bool) {
        self.clear(path);
        self.marks.remove(path);
        if self.on(path, root, whole) != v { self.marks.insert(path.into(), v); }
    }
    /// (ticked, partly ticked)
    pub fn state(&self, i: usize, t: &Target) -> (bool, bool) {
        (self.sel[i], path_of(t).is_some_and(|p| self.mixed(&np(p))))
    }
    pub fn any(&self, i: usize, t: &Target) -> bool {
        let (a, b) = self.state(i, t);
        a || b
    }
    pub fn bytes(&self, i: usize, it: &Item) -> u64 {
        path_of(&it.target).map_or(0, |p| { let r = np(p); self.sum(&r, &r, self.sel[i], it.bytes) })
    }
    fn sum(&self, p: &str, root: &str, whole: bool, size: u64) -> u64 {
        if !self.mixed(p) { return if self.on(p, root, whole) { size } else { 0 } }
        self.kids.get(p).and_then(|k| k.as_ref()).into_iter().flatten().map(|k| self.sum(&np(&k.path), root, whole, k.bytes)).sum()
    }
    /// The exact things to delete for one entry. A folder that keeps anything is never in here itself.
    pub fn targets(&self, i: usize, it: &Item) -> Vec<(Target, u64)> {
        let mut v = vec![];
        match path_of(&it.target) {
            Some(p) => { let r = np(p); self.walk(p, &r, self.sel[i], it.bytes, &mut v) }
            None if self.sel[i] => v.push((it.target.clone(), 0)),
            None => {}
        }
        v
    }
    fn walk(&self, p: &Path, root: &str, whole: bool, size: u64, v: &mut Vec<(Target, u64)>) {
        let n = np(p);
        if !self.mixed(&n) {
            if self.on(&n, root, whole) { v.push((Target::Path(p.to_string_lossy().into_owned()), size)) }
            return;
        }
        // Only what was on screen can go; a file that appeared since then stays.
        for k in self.kids.get(&n).and_then(|k| k.as_ref()).into_iter().flatten() {
            self.walk(&k.path, root, whole, k.bytes, v);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Group {
    Game,
    Saves,
    Folders,
    Extras,
    Own,
    Windows,
    Check,
    /// The download the game was installed from. Kept apart, and never part of "Select everything".
    Setup,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Glyph {
    Pad,
    Bin,
    Disk,
    Folder,
    File,
    Link,
    Box,
    Gear,
    Windows,
    Clock,
    Warn,
    Check,
}

#[derive(Clone, Debug)]
pub struct Face {
    pub group: Group,
    pub glyph: Glyph,
    pub title: String,
    pub sub: String,
    /// The full address, with Windows' scrambled names made readable.
    pub address: String,
}

fn rot13(s: &str) -> String {
    s.chars().map(|c| match c {
        'a'..='z' => (((c as u8 - b'a' + 13) % 26) + b'a') as char,
        'A'..='Z' => (((c as u8 - b'A' + 13) % 26) + b'A') as char,
        c => c,
    }).collect()
}
fn last(p: &str) -> String {
    p.rsplit('\\').next().unwrap_or(p).to_string()
}

pub fn face(it: &Item, game: &str) -> Face {
    let w = it.why.as_str();
    let is = |x: &str| w.starts_with(x);
    let address = it.target.parts().join("\\");
    if let Target::Path(p) = &it.target {
        let (mut group, glyph, title) = if is("The game itself") { (Group::Game, Glyph::Pad, game.to_string()) }
            else if is("The game's setup") || is("Setup with") { (Group::Setup, Glyph::Box, last(p)) }
            else if is("Save files") { (Group::Saves, Glyph::Disk, "Save files".into()) }
            else if is("Shortcut") { (Group::Extras, Glyph::Link, "Shortcut".into()) }
            else if is("Steam's shader") { (Group::Extras, Glyph::Gear, "Graphics cache".into()) }
            else if is("Workshop") { (Group::Extras, Glyph::Folder, "Workshop downloads".into()) }
            else if is("Windows start-up") { (Group::Extras, Glyph::Clock, "Start-up cache".into()) }
            else if is("Crash dump") { (Group::Extras, Glyph::File, "Crash report".into()) }
            else if is("Unity's") || is("Unreal's") { (Group::Folders, Glyph::Folder, "Settings and logs".into()) }
            else { (Group::Folders, Glyph::Folder, last(p)) };
        if !it.sure && group != Group::Setup { group = Group::Check }
        let mut sub = Path::new(p).parent().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        if w.contains("also holds saves") { sub = format!("Also holds saves you didn't tick  ·  {sub}") }
        return Face { group, glyph, title, sub, address };
    }
    let values = it.detail.split(", ").find(|x| x.ends_with(" values")).map(|x| x.trim_end_matches(" values").to_string());
    let count = values.map(|n| if n == "1" { "1 value".into() } else { format!("{n} values") }).unwrap_or_default();
    let (key, name) = match &it.target { Target::Key { path, .. } => (path.as_str(), ""), Target::Value { path, name, .. } => (path.as_str(), name.as_str()), _ => ("", "") };
    let opened = is("Windows' record");
    let plain = if opened { rot13(name) } else { name.to_string() };
    let program = last(plain.trim_end_matches(".FriendlyAppName").trim_end_matches(".ApplicationCompany"));
    let own = |t: &str| (Group::Own, Glyph::Gear, t.to_string(), if count.is_empty() { last(key) } else { count.clone() });
    let win = |g: Glyph, t: &str, s: String| (Group::Windows, g, t.to_string(), s);
    let (mut group, glyph, title, sub) = if is("Unity's") || is("Named after") { own("Game settings") }
        else if is("Its entry in") { own("Entry in the list of installed apps") }
        else if is("Records where") { own("Where the game is installed") }
        else if is("Points to") { own("Link to the game's folder") }
        else if is("Compatibility") { win(Glyph::Windows, "Compatibility check", program) }
        else if is("Remembered") { win(Glyph::Windows, "Remembered name", program) }
        else if opened { win(Glyph::Clock, "How often you opened it", program) }
        else if is("Memory") { win(Glyph::Gear, "Memory check", last(key)) }
        else if is("Windows game bar") { win(Glyph::Pad, "Xbox Game Bar record", String::new()) }
        else if is("Name looks") { (Group::Check, Glyph::Warn, last(key), "Similar name".into()) }
        else { win(Glyph::Windows, w, if program.is_empty() { last(key) } else { program }) };
    if !it.sure { group = Group::Check }
    let address = if opened { address.replace(name, &plain) } else { address };
    Face { group, glyph, title, sub, address }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(t: Target, why: &str, sure: bool) -> Item {
        Item { target: t, why: why.into(), sure, bytes: 100, detail: "0 subkeys, 50 values".into() }
    }
    /// Everything ticked, then one file taken out: that file and the folders around it must stay.
    #[test]
    fn single_files_can_stay() {
        let d = std::env::temp_dir().join(format!("gh-picks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in ["a\\one.txt", "a\\two.txt", "a2\\x.txt", "game.exe"] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "12345").unwrap();
        }
        let it = Item { bytes: 20, ..item(Target::Path(d.to_string_lossy().into_owned()), "The game itself", true) };
        let mut k = Picks::new(1);
        let names = |k: &Picks| { let mut v: Vec<String> = k.targets(0, &it).iter().map(|(t, _)| t.parts().join("\\").split("gh-picks-").nth(1).unwrap().split_once('\\').map_or("ALL".into(), |x| x.1.to_string())).collect(); v.sort(); v };
        assert!(names(&k).is_empty() && k.bytes(0, &it) == 0);
        k.set_item(0, &it.target, true);
        assert_eq!((names(&k), k.bytes(0, &it)), (vec!["ALL".to_string()], 20));
        let (root, a, one, two) = (np(&d), np(&d.join("a")), np(&d.join("a\\one.txt")), np(&d.join("a\\two.txt")));
        k.kids.insert(root.clone(), Some(kids(&d)));
        k.kids.insert(a.clone(), Some(kids(&d.join("a"))));
        k.set_path(&one, &root, true, false);
        assert!(k.mixed(&root) && k.mixed(&a) && !k.mixed(&np(&d.join("a2"))) && !k.on(&one, &root, true) && k.on(&two, &root, true));
        assert_eq!((names(&k), k.bytes(0, &it)), (vec!["a2".to_string(), "a\\two.txt".into(), "game.exe".into()], 15));
        // A file that turned up after the list was shown stays too.
        std::fs::write(d.join("a\\new.txt"), "x").unwrap();
        assert!(!names(&k).iter().any(|n| n.contains("new") || n == "a" || n == "ALL"));
        // Ticking it again makes the folder whole.
        k.set_path(&one, &root, true, true);
        assert_eq!(names(&k), ["ALL"]);
        // Nothing ticked but one file.
        k.set_item(0, &it.target, false);
        k.set_path(&two, &root, false, true);
        assert_eq!((names(&k), k.any(0, &it.target), k.bytes(0, &it)), (vec!["a\\two.txt".to_string()], true, 5));
        // Unticking the folder around it takes the file out as well.
        k.set_path(&a, &root, false, false);
        assert!(names(&k).is_empty() && !k.any(0, &it.target));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn plain_words() {
        let v = Target::Value { hive: "HKCU".into(), path: "Software\\X\\Count".into(), name: "U:\\Tnzrf\\CRNX\\CRNX.rkr".into() };
        let f = face(&item(v, "Windows' record of how often it was opened", true), "Peak");
        assert_eq!((f.group, f.sub.as_str(), f.address.as_str()), (Group::Windows, "PEAK.exe", "HKCU\\Software\\X\\Count\\H:\\Games\\PEAK\\PEAK.exe"));
        let f = face(&item(Target::Key { hive: "HKCU".into(), path: "Software\\LandCrab\\PEAK".into() }, "Unity's settings for this game", true), "Peak");
        assert_eq!((f.group, f.title.as_str(), f.sub.as_str()), (Group::Own, "Game settings", "50 values"));
        let p = |why: &str, sure| face(&item(Target::Path("H:\\Game Setups\\PEAK".into()), why, sure), "Peak").group;
        // A setup is always shown as one, however sure the match is.
        for (w, s) in [("The game's setup", true), ("The game's setup, chosen by you", true), ("Setup with a similar name, please check", false), ("The game's setup, also holds saves you didn't tick", false)] { assert_eq!(p(w, s), Group::Setup, "{w}") }
        assert_eq!(p("Folder with a similar name, please check", false), Group::Check);
        assert_eq!(p("The game itself", true), Group::Game);
    }
}
