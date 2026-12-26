//! Works out which version of a game is installed: from its folder's name, from what the
//! store or the game's engine wrote down, or from the program's own details.
use crate::db::Game;
use crate::util::{clean_name, norm};
use std::io::Read;
use std::path::{Path, PathBuf};

/// A version number starting at `i`: "2.1.0", "1_4", "25-03-13", "6a".
fn number(c: &[char], mut i: usize) -> Option<String> {
    let mut o = String::new();
    loop {
        let s = i;
        while i < c.len() && c[i].is_ascii_digit() { i += 1 }
        if s == i { return None }
        o.extend(&c[s..i]);
        // One letter may follow ("1.6a"); a word may not.
        if c.get(i).is_some_and(|x| x.is_ascii_alphabetic()) && !c.get(i + 1).is_some_and(|x| x.is_ascii_alphanumeric()) {
            o.push(c[i]);
            i += 1;
        }
        match (c.get(i), c.get(i + 1)) {
            (Some(a @ ('.' | '_' | '-')), Some(d)) if d.is_ascii_digit() => { o.push(if *a == '-' { '-' } else { '.' }); i += 1 }
            _ => return Some(o),
        }
    }
}

/// "Buckshot.Roulette.v2.1.0-OFME" -> "2.1.0", "Scam.Line.Build.23042026" -> "build 23042026".
pub fn from_name(name: &str) -> Option<String> {
    let c: Vec<char> = name.chars().map(|x| x.to_ascii_lowercase()).collect();
    let start = |i: usize| i > 0 && !c[i - 1].is_alphanumeric();
    for word in ["version", "ver", "v", "build"] {
        let w: Vec<char> = word.chars().collect();
        for i in (0..c.len()).filter(|i| start(*i) && c[*i..].starts_with(&w)) {
            let mut j = i + w.len();
            if c.get(j).is_some_and(|x| matches!(x, '.' | ' ' | '_')) { j += 1 }
            if let Some(n) = number(&c, j) {
                return Some(if word == "build" { format!("build {n}") } else { n });
            }
        }
    }
    // A bare "0.3.2" counts when it stands on its own.
    (1..c.len()).filter(|i| matches!(c[i - 1], ' ' | '-' | '_')).filter_map(|i| number(&c, i)).find(|n| n.contains('.'))
}

/// Left as the tool filled it in, so it says nothing. A plain "1.0" is far more often that than true.
fn empty(v: &str) -> bool {
    let p: Vec<&str> = v.split('.').collect();
    p.iter().all(|x| x.chars().all(|c| c == '0')) || matches!(p.as_slice(), ["1"] | ["1", "0"] | ["1", "0", "0"] | ["0", "1"] | ["0", "1", "0"] | ["1", "0", "0", _] | ["0", "0", ..])
}

/// The number at the start: "1.6.15, 24356" -> "1.6.15", "1848 - PROD" -> "1848".
fn clean(v: &str) -> Option<String> {
    // "1, 2, 0, 5" is one number; in "1.6.15, 24356" the comma ends it.
    let v = if v.contains('.') { v.to_string() } else { v.replace(", ", ".") };
    let c: Vec<char> = v.trim().trim_start_matches(['v', 'V']).trim().chars().collect();
    number(&c, 0).filter(|v| v.len() < 28 && !empty(v))
}

fn data_dir(g: &Game) -> Option<PathBuf> {
    let x = Path::new(&g.exe);
    Some(x.parent()?.join(format!("{}_Data", x.file_stem()?.to_string_lossy())))
}

/// Unity keeps the version a studio typed in a small settings file, a little after the game's name.
fn unity(g: &Game, name: &str) -> Option<String> {
    let mut b = vec![];
    std::fs::File::open(data_dir(g)?.join("globalgamemanagers")).ok()?.take(4 << 20).read_to_end(&mut b).ok()?;
    unity_text(&b, name)
}
fn unity_text(b: &[u8], name: &str) -> Option<String> {
    let mut key = (name.len() as u32).to_le_bytes().to_vec();
    key.extend(name.as_bytes());
    let at = b.windows(key.len()).position(|w| w == key)?;
    let from = at + (key.len() + 3) / 4 * 4;
    (from..(from + 6000).min(b.len().saturating_sub(4))).step_by(4).find_map(|i| {
        let n = u32::from_le_bytes(b[i..i + 4].try_into().ok()?) as usize;
        let s = std::str::from_utf8(b.get(i + 4..i + 4 + n).filter(|_| (3..=24).contains(&n))?).ok()?;
        let t = s.trim_start_matches(['v', 'V']);
        let ok = t.starts_with(|c: char| c.is_ascii_digit()) && t.contains('.') && t.chars().all(|c| c.is_ascii_alphanumeric() || " .-_+()".contains(c));
        // "2022.3.10f1" is Unity's own number.
        let engine = t.split('.').nth(2).is_some_and(|x| x.split_once(['f', 'b', 'a', 'p']).is_some_and(|(a, b)| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()) && b.starts_with(|c: char| c.is_ascii_digit())));
        (ok && !engine).then(|| clean(s)).flatten()
    })
}

/// When one of these changes, the version is looked up again.
pub fn mark(g: &Game) -> i64 {
    let t = |p: &Path| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    g.dir_mtime + t(Path::new(&g.exe)) + data_dir(g).map_or(0, |d| t(&d.join("globalgamemanagers")))
}

/// `store`: what GOG or Epic recorded. `from`: the download it came out of. `listed`: Windows' list of programs.
pub fn find(g: &Game, store: &str, from: Option<&str>, listed: &str, setups: &[String]) -> Option<String> {
    let folder = Path::new(&g.install_dir).file_name().unwrap_or_default().to_string_lossy().into_owned();
    if let Some(v) = clean(store).or_else(|| from_name(&folder)).or_else(|| from.and_then(from_name)) { return Some(v) }
    // EA's installer notes.
    if let Ok(t) = std::fs::read_to_string(Path::new(&g.install_dir).join("__Installer\\installerdata.xml")) {
        if let Some(v) = t.split("<gameVersion version=\"").nth(1).and_then(|x| x.split('"').next()).and_then(clean) { return Some(v) }
    }
    let e = crate::saves::engine(g);
    let dir = Path::new(&g.exe).parent().unwrap_or(Path::new(""));
    if e.unity.is_some() || dir.join("UnityPlayer.dll").is_file() {
        // The program itself only carries Unity's own version here.
        if let Some(v) = e.unity.and_then(|(_, n)| unity(g, &n)) { return Some(v) }
    } else if e.unreal.is_none() && !Path::new(&g.install_dir).join("Engine\\Binaries").is_dir() && !g.exe.contains("\\Binaries\\") {
        // GTA's start program has a version of its own.
        let exe = ["GTA5_Enhanced.exe", "GTA5.exe"].iter().map(|x| dir.join(x)).find(|x| x.is_file()).map_or(g.exe.clone(), |x| x.to_string_lossy().into_owned());
        let made = crate::library::exe_text(&exe, "CompanyName").unwrap_or_default().to_lowercase();
        if !["godot", "node", "electron", "github", "unity", "epic games"].iter().any(|x| made.contains(x)) {
            if let Some(v) = ["ProductVersion", "FileVersion"].iter().find_map(|k| crate::library::exe_text(&exe, k).and_then(|v| clean(&v))) { return Some(v) }
        }
    }
    // Last, a setup you kept, if only one has this game's name.
    let mut kept = setups.iter().filter(|s| norm(&clean_name(s)) == norm(&g.name)).filter_map(|s| from_name(s));
    clean(listed).or_else(|| kept.next().filter(|_| kept.next().is_none()))
}

/// "v2.1.0", or "build 123" as it is.
pub fn label(v: &str) -> String {
    match v {
        "" | "?" => String::new(),
        v if v.starts_with(|c: char| c.is_ascii_digit()) => format!("v{v}"),
        v => v.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn from_folder_names() {
        for (n, v) in [("Buckshot.Roulette.v2.1.0-OFME", "2.1.0"), ("Scam.Line.Build.23042026-OFME", "build 23042026"), ("ASTRONEER.v1.31.79.0.ALL.DLC", "1.31.79.0"),
            ("WH.40k.Boltgun.2.v1.2.0.0.775.zip", "1.2.0.0.775"), ("Subnautica.Below.Zero.v53872.REPACK-KaOs", "53872"), ("LovelyCraftPistonTrap v.0.2.6", "0.2.6"),
            ("reconquista_0.3.2", "0.3.2"), ("Tales of the Moon 0.6", "0.6"), ("Winter ver.25-03-13", "25-03-13"), ("Paratopic.v2021.06.25.zip", "2021.06.25")] {
            assert_eq!(from_name(n).as_deref(), Some(v), "{n}");
        }
        for n in ["Subnautica 2", "Cyberpunk 2077 [FitGirl Repack]", "Battlefield V", "Heave Ho 2", "Sam & Max", "DREDGE", "Portal.2.1"] { assert_eq!(from_name(n), None, "{n}") }
    }
    #[test]
    fn unity_settings() {
        let mut b = vec![0u8; 8];
        for s in ["Studio", "My Game", "2022.3.10f1", "1.4.2"] {
            b.extend((s.len() as u32).to_le_bytes());
            b.extend(s.as_bytes());
            while b.len() % 4 != 0 { b.push(0) }
        }
        b.extend([0; 16]);
        assert_eq!(unity_text(&b, "My Game").as_deref(), Some("1.4.2"));
        assert_eq!(unity_text(&b, "Other"), None);
        assert_eq!((clean("1.0.0.0"), clean("0.1"), clean("1.6.15, 24356")), (None, None, Some("1.6.15".into())));
    }
}
