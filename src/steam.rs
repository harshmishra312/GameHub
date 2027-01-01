//! Steam: libraries, play time, friends, and who you played with.
use crate::vdf::{Vdf, cstr, parse_binary, parse_keyed, parse_text};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use windows_sys::Win32::Networking::WinHttp::*;
use winreg::RegKey;
use winreg::enums::*;

const ID_BASE: u64 = 76561197960265728;

pub fn root() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("GAMEHUB_FAKE_STEAM") {
        return Some(PathBuf::from(p));
    }
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam").ok()?;
    let p: String = k.get_value("SteamPath").ok()?;
    let p = PathBuf::from(p.replace('/', "\\"));
    p.is_dir().then_some(p)
}

fn read(p: PathBuf) -> Option<Vdf> {
    std::fs::read(p).ok().map(|b| parse_text(&String::from_utf8_lossy(&b)))
}

/// Every Steam library folder.
pub fn libraries() -> Vec<PathBuf> {
    let Some(r) = root() else { return vec![] };
    let mut v = vec![r.clone()];
    if let Some(f) = read(r.join("steamapps\\libraryfolders.vdf")) {
        for (_, l) in f.get("libraryfolders").map(|x| x.items()).unwrap_or(&[]) {
            let p = PathBuf::from(l.get("path").map(|x| x.str()).unwrap_or(""));
            if p.join("steamapps").is_dir() && !v.iter().any(|x| crate::util::np(x) == crate::util::np(&p)) {
                v.push(p);
            }
        }
    }
    v
}

pub struct App {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    pub size: u64,
    pub last_played: i64,
    pub build: String,
}

pub fn apps() -> Vec<App> {
    let mut v = vec![];
    for l in libraries() {
        for e in std::fs::read_dir(l.join("steamapps")).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !n.starts_with("appmanifest_") || !n.ends_with(".acf") {
                continue;
            }
            let Some(m) = read(e.path()) else { continue };
            let Some(s) = m.get("AppState") else { continue };
            let g = |k: &str| s.get(k).map(|x| x.str().to_string()).unwrap_or_default();
            let (id, name, inst) = (g("appid"), g("name"), g("installdir"));
            let low = name.to_lowercase();
            // Steam's own helper packages are not games.
            if inst.is_empty() || id == "228980" || low.contains("redistributable") || low.starts_with("proton ") || low.starts_with("steam linux runtime") {
                continue;
            }
            let dir = l.join("steamapps\\common").join(&inst);
            if dir.is_dir() {
                v.push(App { id, name, dir, size: g("SizeOnDisk").parse().unwrap_or(0), last_played: g("LastPlayed").parse().unwrap_or(0), build: g("buildid") });
            }
        }
    }
    v
}

fn users() -> Vec<PathBuf> {
    let Some(r) = root() else { return vec![] };
    std::fs::read_dir(r.join("userdata")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().parse::<u32>().is_ok_and(|n| n > 0))).collect()
}

/// Play time Steam has already recorded: app id -> (minutes, last played, when Steam wrote it down).
pub fn play_times() -> HashMap<String, (i64, i64, i64)> {
    let mut m: HashMap<String, (i64, i64, i64)> = HashMap::new();
    for u in users() {
        // Taken before reading, so nothing written in between goes missing.
        let at = crate::util::written(&u.join("config\\localconfig.vdf"));
        let Some(c) = read(u.join("config\\localconfig.vdf")) else { continue };
        let Some(a) = c.path(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]) else { continue };
        for (id, v) in a.items() {
            let e = m.entry(id.clone()).or_default();
            let n = v.get("Playtime").map(|x| x.num() as i64).unwrap_or(0);
            e.0 += n;
            if n > 0 { e.2 = e.2.max(at) }
            e.1 = e.1.max(v.get("LastPlayed").map(|x| x.num() as i64).unwrap_or(0));
        }
    }
    m
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize) }
fn words(b: &[u8], mut i: usize, n: usize) -> Vec<String> { (0..n).map_while(|_| cstr(b, &mut i)).collect() }
fn title(b: &[u8], w: Option<&[String]>) -> Option<(String, String)> {
    let v = parse_keyed(b, w);
    let c = v.path(&["appinfo", "common"])?;
    let g = |k| c.get(k).map_or(String::new(), |x| x.str().to_string());
    Some((g("name"), g("type")))
}
/// Name and kind of these apps from Steam's own list, also of games that aren't installed.
pub fn names(root: &std::path::Path, want: &HashSet<&str>) -> HashMap<String, (String, String)> {
    let mut m = HashMap::new();
    // Today: a folder with 256 small files.
    for e in std::fs::read_dir(root.join("appcache\\appinfo")).into_iter().flatten().flatten() {
        let _ = names_in(&std::fs::read(e.path()).unwrap_or_default(), want, &mut m);
    }
    if m.is_empty() { let _ = names_old(&root.join("appcache\\appinfo.vdf"), want, &mut m); }
    m
}
/// 44 bytes: kind of file, 1, its number, how many files, how many apps, size of the table, words, their bytes, bytes of data.
/// Then 80 bytes per app (number, place, size …), the words, and the data, each with a checksum of 20 bytes before it.
fn names_in(b: &[u8], want: &HashSet<&str>, m: &mut HashMap<String, (String, String)>) -> Option<()> {
    if u32_at(b, 0)? != 0x0756_442A { return None }
    let (apps, table, n, long) = (u32_at(b, 16)?, u32_at(b, 20)?, u32_at(b, 24)?, u32_at(b, 28)?);
    let mut w = None;
    for i in 0..apps {
        let at = 44 + 80 * i;
        let id = u32_at(b, at)?.to_string();
        if !want.contains(id.as_str()) { continue }
        let from = 44 + table + long + u32_at(b, at + 4)?;
        let w = w.get_or_insert_with(|| words(b, 44 + table, n));
        if let Some(t) = b.get(from + 20..from + u32_at(b, at + 8)?).and_then(|d| title(d, Some(w))) { m.insert(id, t); }
    }
    Some(())
}
/// Older Steam has one large file. Only the apps asked for are read, the others are stepped over.
fn names_old(f: &std::path::Path, want: &HashSet<&str>, m: &mut HashMap<String, (String, String)>) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut r = std::io::BufReader::new(std::fs::File::open(f)?);
    let mut h = [0u8; 8];
    r.read_exact(&mut h)?;
    let kind = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
    // Since 2022 there is a second checksum, since 2024 the words stand at the end.
    let (skip, mut w) = match kind { 0x0756_4427 => (40, None), 0x0756_4428 => (60, None), 0x0756_4429 => (60, Some(vec![])), _ => return Ok(()) };
    if let Some(w) = &mut w {
        r.read_exact(&mut h)?;
        let (back, mut t) = (r.stream_position()?, vec![]);
        r.seek(SeekFrom::Start(u64::from_le_bytes(h)))?;
        r.read_to_end(&mut t)?;
        *w = words(&t, 4, u32_at(&t, 0).unwrap_or(0));
        r.seek(SeekFrom::Start(back))?;
    }
    while m.len() < want.len() {
        r.read_exact(&mut h)?;
        let (id, n) = (u32::from_le_bytes([h[0], h[1], h[2], h[3]]), u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize);
        if id == 0 { break }
        let id = id.to_string();
        if !want.contains(id.as_str()) || n > 64 << 20 { r.seek_relative(n as i64)?; continue }
        let mut b = vec![0; n];
        r.read_exact(&mut b)?;
        if let Some(t) = b.get(skip..).and_then(|d| title(d, w.as_deref())) { m.insert(id, t); }
    }
    Ok(())
}

/// Friends of every Steam account used on this PC: 64-bit id -> name.
pub fn friends() -> HashMap<u64, String> {
    let mut m = HashMap::new();
    let mine: Vec<u64> = users().iter().filter_map(|u| u.file_name()?.to_string_lossy().parse::<u64>().ok()).map(|n| n + ID_BASE).collect();
    for u in users() {
        let Some(c) = read(u.join("config\\localconfig.vdf")) else { continue };
        for (id, v) in c.path(&["UserLocalConfigStore", "friends"]).map(|x| x.items()).unwrap_or(&[]) {
            let (Ok(n), Some(name)) = (id.parse::<u32>(), v.get("name")) else { continue };
            let id = n as u64 + ID_BASE;
            // Groups are listed here too; they have a "tag".
            if n > 0 && !mine.contains(&id) && v.get("tag").is_none() && !name.str().is_empty() {
                m.insert(id, name.str().to_string());
            }
        }
    }
    m
}

/// The account signed in most recently.
pub fn my_id() -> Option<u64> {
    let v = read(root()?.join("config\\loginusers.vdf"))?;
    let u = v.get("users")?;
    u.items().iter().find(|(_, x)| x.get("MostRecent").is_some_and(|m| m.str() == "1")).or(u.items().first()).and_then(|(k, _)| k.parse().ok())
}

/// Steam's own "recently played with" log: (friend id, app id, time).
pub fn coplay() -> Vec<(u64, u64, i64)> {
    let mut out = vec![];
    let Some(r) = root() else { return out };
    for e in std::fs::read_dir(r.join("config")).into_iter().flatten().flatten() {
        if !e.file_name().to_string_lossy().starts_with("coplay_") {
            continue;
        }
        let v = parse_binary(&std::fs::read(e.path()).unwrap_or_default());
        for (_, x) in v.get("coplay").map(|x| x.items()).unwrap_or(&[]) {
            let n = |k: &str| x.get(k).map(|x| x.num()).unwrap_or(0);
            out.push((n("SteamID"), n("gameid"), n("Playtime") as i64));
        }
    }
    out
}

/// Adds friends from Steam's log to recorded sessions they fall inside. Length is unknown here.
pub fn match_coplay(db: &crate::db::Db) {
    let since = crate::util::now() - 14 * 86400;
    let Ok(sessions) = db.recent_sessions(since) else { return };
    if sessions.is_empty() {
        return;
    }
    let log = coplay();
    if !log.iter().any(|x| x.2 >= since) {
        return;
    }
    let fr = friends();
    for (id, app, start, secs) in sessions {
        for (f, game, t) in &log {
            let same_game = app.is_empty() || app.parse() == Ok(*game);
            if *t >= start - 60 && *t <= start + secs + 60 && same_game {
                if let Some(n) = fr.get(f) {
                    let _ = db.add_mate(id, &f.to_string(), n, None);
                }
            }
        }
    }
}

/// Asks Steam which friends share your lobby or server right now.
pub fn together_now(key: &str, me: u64, friends: &HashMap<u64, String>) -> Result<Vec<(u64, String)>, String> {
    let mut ids: Vec<u64> = friends.keys().copied().collect();
    ids.sort();
    let mut mine: Option<serde_json::Value> = None;
    let mut others = vec![];
    // Steam answers for at most 100 people per question.
    for (i, c) in ids.chunks(99).enumerate() {
        let mut l: Vec<String> = c.iter().map(|x| x.to_string()).collect();
        if i == 0 {
            l.push(me.to_string());
        }
        let path = format!("/ISteamUser/GetPlayerSummaries/v2/?steamids={}", l.join(","));
        let (code, b) = http_get("api.steampowered.com", &path, Some(key), 4 << 20)?;
        if code == 401 || code == 403 {
            return Err("Steam did not accept the Web API key.".into());
        }
        if code != 200 {
            return Err(format!("Steam answered with code {code}."));
        }
        let v: serde_json::Value = serde_json::from_slice(&b).map_err(|_| "Steam sent an unreadable answer.")?;
        for p in v["response"]["players"].as_array().into_iter().flatten() {
            if p["steamid"] == me.to_string().as_str() { mine = Some(p.clone()) } else { others.push(p.clone()) }
        }
    }
    let Some(m) = mine else { return Err("Steam did not return your own profile.".into()) };
    Ok(others.iter().filter(|p| same_place(&m, p)).filter_map(|p| {
        let id: u64 = p["steamid"].as_str()?.parse().ok()?;
        Some((id, p["personaname"].as_str().map(String::from).or_else(|| friends.get(&id).cloned())?))
    }).collect())
}

/// Same lobby or same server. Merely owning the same running game does not count.
fn same_place(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    ["lobbysteamid", "gameserversteamid", "gameserverip"].iter().any(|k| {
        let x = a[*k].as_str().unwrap_or("");
        !x.is_empty() && x != "0" && !x.starts_with("0.0.0.0") && b[*k].as_str() == Some(x)
    }) && a["gameid"] == b["gameid"]
}

/// One HTTPS download using Windows' own networking (nothing extra to load or update).
pub fn http_get(host: &str, path: &str, steam_key: Option<&str>, max: usize) -> Result<(u32, Vec<u8>), String> { http_with(host, path, steam_key.map(|k| format!("x-webapi-key: {k}\r\n")), max) }
/// The same with any header. Keys go there, so they never appear in an address.
pub fn http_with(host: &str, path: &str, header: Option<String>, max: usize) -> Result<(u32, Vec<u8>), String> {
    use crate::util::wide;
    struct H(*mut std::ffi::c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }
    // The number is Windows' own reason, such as 12002 for "took too long".
    let err = |w: &str| Err(format!("Could not {w} {host} (code {}). Check the internet connection.", std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    unsafe {
        let s = H(WinHttpOpen(wide("GameHub").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0));
        if s.0.is_null() { return err("start a connection to") }
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 30_000);
        let c = H(WinHttpConnect(s.0, wide(host).as_ptr(), 443, 0));
        if c.0.is_null() { return err("connect to") }
        let r = H(WinHttpOpenRequest(c.0, wide("GET").as_ptr(), wide(path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() { return err("prepare the request to") }
        let h = header.map(|h| wide(&h));
        let (hp, hl) = h.as_ref().map(|h| (h.as_ptr(), u32::MAX)).unwrap_or((std::ptr::null(), 0));
        if WinHttpSendRequest(r.0, hp, hl, std::ptr::null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(r.0, std::ptr::null_mut()) == 0 {
            return err("reach");
        }
        let (mut code, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), &mut code as *mut u32 as _, &mut len, std::ptr::null_mut());
        let mut out = vec![];
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let mut n = 0u32;
            if WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n) == 0 { return err("finish the download from") }
            if n == 0 { break }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > max { return Err("The download was larger than expected, so it was stopped.".into()) }
        }
        Ok((code, out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The three layouts of Steam's app list, made up by hand.
    #[test]
    fn names_from_every_kind_of_list() {
        let n = |v: &mut Vec<u8>, x: usize| v.extend((x as u32).to_le_bytes());
        let keys = ["appinfo", "common", "name", "type"];
        // An app's data, with the words written out or as numbers.
        let data = |name: &str, num: bool| {
            let mut v = vec![];
            let k = |v: &mut Vec<u8>, t: u8, i: usize| { v.push(t); if num { v.extend((i as u32).to_le_bytes()) } else { v.extend(keys[i].as_bytes()); v.push(0) } };
            k(&mut v, 0, 0);
            k(&mut v, 0, 1);
            for (i, t) in [(2, name), (3, "Game")] { k(&mut v, 1, i); v.extend(t.as_bytes()); v.push(0) }
            v.extend([8, 8, 8]);
            v
        };
        let table: Vec<u8> = keys.iter().flat_map(|k| k.bytes().chain([0])).collect();
        let d = std::env::temp_dir().join(format!("gh-appinfo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("appcache")).unwrap();
        let want: HashSet<&str> = ["20", "30"].into();
        let check = |what: &str| { let m = names(&d, &want); assert_eq!((m.len(), m["20"].clone(), m["30"].0.as_str()), (2, ("Two".into(), "Game".into()), "Three"), "{what}") };
        for (kind, skip) in [(0x0756_4427usize, 40), (0x0756_4428, 60), (0x0756_4429, 60)] {
            let num = kind == 0x0756_4429;
            let mut v = vec![];
            n(&mut v, kind);
            n(&mut v, 1);
            if num { v.extend([0; 8]) }
            for (id, t) in [(10, "One"), (20, "Two"), (30, "Three")] { let b = data(t, num); n(&mut v, id); n(&mut v, skip + b.len()); v.extend(vec![0; skip]); v.extend(b) }
            n(&mut v, 0);
            if num { let at = (v.len() as u64).to_le_bytes(); v[8..16].copy_from_slice(&at); n(&mut v, 4); v.extend(&table) }
            std::fs::write(d.join("appcache\\appinfo.vdf"), v).unwrap();
            check("one file");
        }
        std::fs::create_dir_all(d.join("appcache\\appinfo")).unwrap();
        let (mut v, mut all, mut list) = (vec![], vec![], vec![]);
        for (id, t) in [(10, "One"), (20, "Two"), (30, "Three")] { let b = data(t, true); n(&mut list, id); n(&mut list, all.len()); n(&mut list, 20 + b.len()); list.extend([0; 68]); all.extend([0; 20]); all.extend(b) }
        for x in [0x0756_442A, 1, 0, 256, 3, 240, 4, table.len(), all.len(), 0, 0] { n(&mut v, x) }
        v.extend(list);
        v.extend(&table);
        v.extend(all);
        std::fs::remove_file(d.join("appcache\\appinfo.vdf")).unwrap();
        std::fs::write(d.join("appcache\\appinfo\\appinfo_00.vdf"), &v).unwrap();
        check("many files");
        // Cut off anywhere it gives less, never a crash.
        for i in 0..v.len() { let _ = names_in(&v[..i], &want, &mut HashMap::new()); }
        let _ = std::fs::remove_dir_all(&d);
    }
    use serde_json::json;
    #[test]
    fn only_shared_lobbies_count() {
        let me = json!({"gameid":"620","lobbysteamid":"1"});
        assert!(same_place(&me, &json!({"gameid":"620","lobbysteamid":"1"})));
        assert!(!same_place(&me, &json!({"gameid":"620","lobbysteamid":"2"})));
        assert!(!same_place(&me, &json!({"gameid":"620"})));
        assert!(!same_place(&json!({"gameid":"620"}), &json!({"gameid":"620"})));
    }
}
