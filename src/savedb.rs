//! Where ~50,000 games keep their saves. Data: Ludusavi Manifest (MIT), built from PCGamingWiki.
//! Kept as a flat file and read line by line when needed, so it never sits in memory.
use crate::util::norm;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

pub const URL_HOST: &str = "raw.githubusercontent.com";
pub const URL_PATH: &str = "/mtkennerly/ludusavi-manifest/data/data/manifest.yaml";

#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub title: String,
    pub steam: String,
    pub dirs: Vec<String>,
    pub launch: Vec<String>,
    /// (is it save data rather than only settings, path pattern)
    pub files: Vec<(bool, String)>,
    pub reg: Vec<(bool, String)>,
}

pub fn file() -> PathBuf {
    let own = crate::config::data_dir().join("savedb.tsv");
    if own.is_file() { own } else { crate::config::app_dir().join("bin").join("savedb.tsv") }
}

/// Returns entries for which `want(normalised title, steam id, install folders, programs)` is true.
pub fn select(want: impl Fn(&str, &str, &str, &str) -> bool) -> Vec<Entry> {
    let Ok(f) = std::fs::File::open(file()) else { return vec![] };
    let mut r = BufReader::with_capacity(1 << 16, f);
    let mut line = String::new();
    let mut out = vec![];
    while r.read_line(&mut line).unwrap_or(0) > 0 {
        let mut it = line.trim_end_matches('\n').splitn(7, '\t');
        let (n, t, s, d) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
        let l = it.next().unwrap_or("");
        if want(n, s, d, l) {
            let list = |x: &str| x.split('|').filter(|x| !x.is_empty()).map(String::from).collect::<Vec<_>>();
            let tagged = |x: &str| list(x).into_iter().map(|x| (x.starts_with('s'), x[1..].to_string())).collect();
            out.push(Entry {
                title: t.into(), steam: s.into(), dirs: list(d), launch: list(l),
                files: tagged(it.next().unwrap_or("")), reg: tagged(it.next().unwrap_or("")),
            });
        }
        line.clear();
    }
    out
}

/// The one game that is started by this program name, if only one is.
pub fn by_exe(exe: &Path) -> Option<Entry> {
    let n = exe.file_name()?.to_string_lossy().to_lowercase();
    // "game.exe" and the like say nothing.
    if n.len() < 13 || ["launcher.exe", "game.exe", "start.exe", "client.exe", "main.exe"].iter().any(|x| n.ends_with(x)) {
        return None;
    }
    let mut v = select(|_, _, _, l| !l.is_empty() && l.split('|').any(|x| x.rsplit(['/', '\\']).next().is_some_and(|y| y.eq_ignore_ascii_case(&n))));
    (v.len() == 1).then(|| v.remove(0))
}

/// A YAML key such as `"<base>/a: b":` or `steam:`; returns key and what follows the colon.
fn key(s: &str) -> Option<(String, &str)> {
    let s = s.trim();
    if let Some(r) = s.strip_prefix('"') {
        let mut o = String::new();
        let mut it = r.char_indices();
        while let Some((i, c)) = it.next() {
            match c {
                '"' => return r[i + 1..].strip_prefix(':').map(|v| (o, v.trim())),
                '\\' => match it.next()?.1 {
                    'u' => {
                        let h: String = (0..4).filter_map(|_| it.next().map(|x| x.1)).collect();
                        o.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                    }
                    'x' => {
                        let h: String = (0..2).filter_map(|_| it.next().map(|x| x.1)).collect();
                        o.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                    }
                    'n' => o.push('\n'),
                    't' => o.push('\t'),
                    c => o.push(c),
                },
                c => o.push(c),
            }
        }
        return None;
    }
    if let Some(r) = s.strip_prefix('\'') {
        let e = r.find("':")?;
        return Some((r[..e].replace("''", "'"), r[e + 2..].trim()));
    }
    if let Some(i) = s.find(": ") {
        return Some((s[..i].to_string(), s[i + 2..].trim()));
    }
    s.strip_suffix(':').map(|k| (k.to_string(), ""))
}

/// Converts the downloaded YAML to our compact file, keeping only what applies to Windows.
pub fn convert(yaml: impl BufRead, out: &Path) -> Result<usize, String> {
    let tmp = out.with_extension("part");
    let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp).map_err(|e| e.to_string())?);
    let mut n = 0;
    let mut cur: Option<Entry> = None;
    let mut section = String::new();
    // The path being read: name, is-save, has conditions, any condition fits Windows, current condition.
    struct P { path: String, save: bool, cond: bool, ok: bool, cur: Option<bool>, in_when: bool }
    let mut p: Option<P> = None;

    fn close(p: &mut Option<P>, cur: &mut Option<Entry>, section: &str) {
        if let (Some(mut x), Some(e)) = (p.take(), cur.as_mut()) {
            x.ok |= x.cur.unwrap_or(false);
            if x.cond && !x.ok || x.path.contains(['|', '\t', '\n']) {
                return;
            }
            match section {
                "files" if !x.path.contains("<xdg") => e.files.push((x.save, x.path)),
                "registry" => e.reg.push((x.save, x.path)),
                "launch" => e.launch.push(x.path),
                _ => {}
            }
        }
    }
    let mut flush = |e: Option<Entry>| -> std::io::Result<()> {
        let Some(e) = e else { return Ok(()) };
        if e.title.contains('\t') || (e.files.is_empty() && e.reg.is_empty() && e.launch.is_empty()) {
            return Ok(());
        }
        n += 1;
        let tag = |v: &[(bool, String)]| v.iter().map(|(s, p)| format!("{}{p}", if *s { 's' } else { 'c' })).collect::<Vec<_>>().join("|");
        writeln!(w, "{}\t{}\t{}\t{}\t{}\t{}\t{}", norm(&e.title), e.title, e.steam, e.dirs.join("|"), e.launch.join("|"), tag(&e.files), tag(&e.reg))
    };
    for line in yaml.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let ind = line.len() - line.trim_start().len();
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t == "---" {
            continue;
        }
        if ind <= 4 {
            close(&mut p, &mut cur, &section);
        }
        match ind {
            0 => {
                flush(cur.take()).map_err(|e| e.to_string())?;
                cur = key(t).map(|(k, _)| Entry { title: k, ..Default::default() });
                section.clear();
            }
            2 => section = key(t).map(|x| x.0).unwrap_or_default(),
            4 => {
                let Some((k, v)) = key(t) else { continue };
                let Some(e) = cur.as_mut() else { continue };
                match section.as_str() {
                    "files" | "registry" | "launch" => p = Some(P { path: k, save: false, cond: false, ok: false, cur: None, in_when: false }),
                    "installDir" if !k.contains(['|', '\t']) => e.dirs.push(k),
                    "steam" if k == "id" => e.steam = v.to_string(),
                    _ => {}
                }
            }
            _ => {
                let Some(x) = p.as_mut() else { continue };
                // `launch` lists its conditions directly: "- when:" then "- os: windows".
                let body = t.trim_start_matches("- ");
                if t == "tags:" {
                    x.in_when = false;
                } else if body == "when:" {
                    x.in_when = true;
                } else if !x.in_when {
                    x.save |= t == "- save";
                } else {
                    if t.starts_with("- ") {
                        x.cond = true;
                        x.ok |= x.cur.unwrap_or(false);
                        x.cur = Some(true);
                    }
                    if let Some(os) = body.strip_prefix("os: ") {
                        x.cur = Some(os == "windows" || os == "dos");
                    }
                }
            }
        }
    }
    close(&mut p, &mut cur, &section);
    flush(cur.take()).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())?;
    drop(w);
    if n < 1000 && !cfg!(test) {
        let _ = std::fs::remove_file(&tmp);
        return Err("The downloaded save database looks incomplete, so the old one was kept.".into());
    }
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    Ok(n)
}

pub fn update() -> Result<usize, String> {
    let (code, body) = crate::steam::http_get(URL_HOST, URL_PATH, None, 60 << 20)?;
    if code != 200 {
        return Err(format!("The download server answered with code {code}."));
    }
    convert(BufReader::new(&body[..]), &crate::config::data_dir().join("savedb.tsv"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_yaml() {
        let y = "\"Foo: Bar\":\n  files:\n    \"<home>/a\":\n      tags:\n        - save\n      when:\n        - os: mac\n    \"<base>/s\":\n      tags:\n        - config\n        - save\n      when:\n        - os: linux\n        - os: windows\n          store: steam\n    <base>/c.ini:\n      tags:\n        - config\n  installDir:\n    Foo: {}\n  launch:\n    \"<base>/foo.exe\":\n      - when:\n          - os: windows\n    \"<base>/foo.sh\":\n      - when:\n          - os: linux\n  steam:\n    id: 42\n";
        let o = std::env::temp_dir().join(format!("gh-sdb-{}.tsv", std::process::id()));
        assert_eq!(convert(y.as_bytes(), &o).unwrap(), 1);
        let t = std::fs::read_to_string(&o).unwrap();
        std::fs::remove_file(&o).unwrap();
        assert_eq!(t, "foobar\tFoo: Bar\t42\tFoo\t<base>/foo.exe\ts<base>/s|c<base>/c.ini\t\n");
    }
}
