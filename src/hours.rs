//! Hours of games that aren't installed: what Steam, Epic, GOG and EA wrote down on this PC.
//! Only files are read. No sign-in, no key, and nothing leaves the PC.
use crate::db::Game;
use crate::util::{known, norm, written};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// "Spacewar", Steam's example for developers. Other games borrow its number to play online, so its hours are theirs.
const TEST_APP: &str = "480";

/// What a store knows about one game.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Hours {
    pub store: &'static str,
    pub id: String,
    pub name: String,
    pub secs: i64,
    /// When the store wrote that down, and when the game was last played (0: not known).
    pub at: i64,
    pub last: i64,
}

/// A row in the database that stands for a game without a folder: "steam:620".
pub fn key(store: &str, id: &str) -> String { format!("{}:{}", store.to_lowercase(), id.to_lowercase()) }
/// Folders begin with a drive letter, so a longer word before the colon is a store.
pub fn is_away(key: &str) -> bool { key.find(':').is_some_and(|i| i > 1) }

/// A name to compare across stores: "Battlefield™ V" and "battlefield-5" are one game.
pub fn plain(name: &str) -> String {
    let t: String = name.chars().filter(|c| !matches!(c, '™' | '®' | '\'' | '’')).map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect();
    t.split_whitespace().enumerate().map(|(i, w)| match w {
        "ii" => "2", "iii" => "3", "iv" => "4", "v" if i > 0 => "5", "vi" => "6", "vii" => "7", "viii" => "8", "ix" => "9", "x" if i > 0 => "10", w => w,
    }).collect()
}

/// Every game with hours that is not among the installed ones. Rows of games that were installed once are used again.
pub fn away(found: &[Game], old: &[Game], steam: &HashMap<String, (i64, i64, i64)>, ea: &[Hours], epic: &[Hours], epic_here: &HashSet<String>) -> Vec<Game> {
    let here: HashSet<&str> = found.iter().filter(|g| g.source == "Steam").map(|g| g.app_id.as_str()).collect();
    let mut want: Vec<(&String, &(i64, i64, i64))> = steam.iter().filter(|(id, t)| t.0 > 0 && id.as_str() != TEST_APP && !here.contains(id.as_str())).collect();
    want.sort();
    // Looked up once. As long as Steam hasn't written its hours again, the database knows every name, and what isn't there is no game.
    let was: HashMap<&str, &Game> = old.iter().filter(|g| g.source == "Steam" && !g.installed).map(|g| (g.app_id.as_str(), g)).collect();
    let told: HashSet<i64> = old.iter().filter(|g| g.source == "Steam" && is_away(&g.key)).map(|g| g.store_at).collect();
    want.retain(|(id, t)| !told.contains(&t.2) || was.contains_key(id.as_str()));
    let fresh = want.iter().any(|(_, t)| !told.contains(&t.2));
    let names = if !fresh { want.iter().map(|(id, _)| (id.to_string(), (was[id.as_str()].name.clone(), String::new()))).collect() } else { crate::steam::root().map(|r| crate::steam::names(&r, &want.iter().map(|x| x.0.as_str()).collect())).unwrap_or_default() };
    let mut v: Vec<Hours> = want.into_iter().filter_map(|(id, t)| {
        let (name, kind) = names.get(id).cloned().unwrap_or_default();
        // Tools, videos and soundtracks are not games. Without a kind Steam has taken it off the shop.
        if !matches!(kind.to_lowercase().as_str(), "" | "game" | "demo" | "beta" | "mod") { return None }
        Some(Hours { store: "Steam", id: id.clone(), name: if name.is_empty() { format!("Steam game {id}") } else { name }, secs: t.0 * 60, at: t.2, last: t.1 })
    }).collect();
    let name_here = |store: &str, n: &str| found.iter().any(|g| g.source == store && plain(&g.name) == plain(n));
    v.extend(epic.iter().filter(|h| !epic_here.contains(&h.id) && !name_here("Epic", &h.name)).cloned());
    v.extend(gog(&known().program_data).into_iter().filter(|h| !name_here("GOG", &h.name)));
    // EA also counts its games that were bought on Steam or Epic, and those hours are there already.
    let both: HashSet<String> = v.iter().filter(|h| h.store != "GOG").map(|h| plain(&h.name)).chain(found.iter().map(|g| plain(&g.name))).collect();
    v.extend(ea.iter().filter(|h| !both.contains(&plain(&h.name))).cloned());
    v.into_iter().filter(|h| h.secs >= 60).filter_map(|h| {
        let name = h.name.replace(['™', '®'], "").trim().to_string();
        let l = name.to_lowercase();
        if crate::library::NOT_GAMES.iter().any(|x| l.contains(x)) { return None }
        let was = old.iter().find(|g| !is_away(&g.key) && g.source == h.store && if h.store == "Steam" { g.app_id == h.id } else { plain(&g.name) == plain(&name) });
        let k = was.map_or_else(|| key(h.store, &h.id), |g| g.key.clone());
        // Installed under another store's name meanwhile: then that row is in use.
        if found.iter().any(|g| g.key == k) { return None }
        Some(Game { key: k, name, source: h.store.into(), app_id: if h.store == "Steam" { h.id } else { String::new() }, steam_minutes: h.secs / 60, store_at: h.at, last_played: h.last, ..Default::default() })
    }).collect()
}

/// Epic's hours with names. Extras for a game count the same hours once more, and the engine is no game.
pub fn epic(local: &Path, times: &HashMap<String, (i64, i64)>) -> Vec<Hours> {
    if times.is_empty() { return vec![] }
    let dir = local.join("com.epicgames.eglv2\\cache\\prod");
    let json = |p: &Path| serde_json::from_slice::<Value>(&std::fs::read(p).unwrap_or_default()).unwrap_or_default();
    // Title, and whether it is a game.
    let mut m: HashMap<String, (String, bool)> = HashMap::new();
    for x in json(&dir.join("catalog-cache.json"))["items"].as_object().into_iter().flat_map(|o| o.values()) {
        let i = &x["item"];
        let cat = |t: &str| i["categories"].as_array().into_iter().flatten().any(|c| c["path"].as_str().is_some_and(|p| p.split('/').next() == Some(t)));
        let game = i["mainGameItem"].is_null() && i["namespace"] != "ue" && !["addons", "plugins", "engines"].into_iter().any(cat);
        for r in i["releaseInfo"].as_array().into_iter().flatten() {
            if let (Some(a), Some(t)) = (r["appId"].as_str(), i["title"].as_str()) { m.insert(a.to_lowercase(), (t.into(), game)); }
        }
    }
    if times.keys().any(|k| !m.contains_key(k)) {
        for a in std::fs::read_dir(dir.join("account")).into_iter().flatten().flatten() {
            for x in json(&a.path().join("library-cache.json"))["items"].as_array().into_iter().flatten() {
                if let (Some(a), Some(t)) = (x["appId"]["appName"].as_str(), x["title"].as_str()) { m.entry(a.to_lowercase()).or_insert((t.into(), x["appId"]["namespaceId"] != "ue")); }
            }
        }
    }
    let mut v: Vec<Hours> = times.iter().filter_map(|(id, (secs, at))| {
        let (name, game) = m.get(id).cloned().unwrap_or((format!("Epic game {}", id.chars().take(6).collect::<String>()), true));
        game.then(|| Hours { store: "Epic", id: id.clone(), name, secs: *secs, at: *at, last: 0 })
    }).collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// GOG Galaxy keeps its hours in a small database. It is opened for reading only.
fn gog(program_data: &Path) -> Vec<Hours> {
    let f = program_data.join("GOG.com\\Galaxy\\storage\\galaxy-2.0.db");
    if !f.is_file() { return vec![] }
    let at = written(&f).max(written(&f.with_extension("db-wal")));
    let read = || -> rusqlite::Result<Vec<Hours>> {
        let c = rusqlite::Connection::open_with_flags(&f, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let _ = c.busy_timeout(std::time::Duration::from_secs(1));
        let mut s = c.prepare("SELECT t.releaseKey,SUM(t.minutesInGame),(SELECT p.value FROM GamePieces p JOIN GamePieceTypes y ON y.id=p.gamePieceTypeId WHERE p.releaseKey=t.releaseKey AND y.type IN ('title','originalTitle') ORDER BY y.type DESC LIMIT 1)
             FROM GameTimes t WHERE t.releaseKey LIKE 'gog\\_%' ESCAPE '\\' GROUP BY t.releaseKey")?;
        s.query_map([], |r| {
            let (k, m, t): (String, i64, Option<String>) = (r.get(0)?, r.get(1)?, r.get(2)?);
            let id = k.trim_start_matches("gog_").to_string();
            let name = t.and_then(|t| serde_json::from_str::<Value>(&t).ok()?["title"].as_str().map(String::from)).unwrap_or_else(|| format!("GOG game {id}"));
            Ok(Hours { store: "GOG", id, name, secs: m * 60, at, last: 0 })
        })?.collect()
    };
    read().unwrap_or_default()
}
/// The same for the installed ones: game number -> (seconds, when it was written down).
pub fn gog_times() -> HashMap<String, (i64, i64)> { gog(&known().program_data).into_iter().map(|h| (h.id, (h.secs, h.at))).collect() }

/// The EA app shows hours on its own pages and Windows keeps the last answers for a while. What is still there counts.
pub fn ea(local: &Path) -> Vec<Hours> {
    let mut m: HashMap<String, Hours> = HashMap::new();
    for a in std::fs::read_dir(local.join("Electronic Arts\\EA Desktop\\CEF")).into_iter().flatten().flatten() {
        // Short answers lie open in the cache's first files; the large files hold pictures and scripts.
        for f in ["data_1", "data_2", "data_3"] {
            for h in ea_in(&std::fs::read(a.path().join("EADesktop\\Default\\Cache\\Cache_Data").join(f)).unwrap_or_default()) {
                let x = m.entry(h.id.clone()).or_default();
                if h.secs > x.secs { *x = h }
            }
        }
    }
    let mut v: Vec<Hours> = m.into_values().collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}
fn ea_in(b: &[u8]) -> Vec<Hours> {
    const A: &[u8] = b"\"gameSlug\":\"";
    let (mut v, mut i) = (vec![], 0);
    let find = memchr::memmem::Finder::new(A);
    while let Some(n) = b.get(i..).and_then(|r| find.find(r)) {
        i += n + A.len();
        // One small object; what comes after it is something else.
        let t = String::from_utf8_lossy(&b[i..(i + 260).min(b.len())]).into_owned();
        let t = t.split('}').next().unwrap_or("");
        let after = |k: &str| t.split_once(&format!("\"{k}\":")).map(|x| x.1.trim_start_matches('"'));
        let (Some((slug, _)), Some(secs)) = (t.split_once('"'), after("totalPlayTimeSeconds")) else { continue };
        let secs: i64 = secs.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
        if secs == 0 || slug.is_empty() || !slug.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') { continue }
        let at = after("lastSessionEndDate").and_then(stamp).unwrap_or(0);
        let name = slug.split('-').map(|w| { let mut c = w.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()) }).collect::<Vec<_>>().join(" ");
        v.push(Hours { store: "EA", id: slug.into(), name, secs, at, last: at });
    }
    v
}
/// "2026-12-26T18:04:05.000Z"
fn stamp(t: &str) -> Option<i64> {
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    Some(crate::util::from_civil(n(0, 4)?, n(5, 7)?, n(8, 10)?) * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?)
}
/// An installed EA game's hours by its name.
pub fn ea_time(all: &[Hours], name: &str) -> Option<(i64, i64)> { all.iter().find(|h| plain(&h.name) == plain(name) || norm(&h.id) == norm(name)).map(|h| (h.secs, h.at)) }

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> std::path::PathBuf { let d = std::env::temp_dir().join(format!("gh-hours-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
    #[test]
    fn names_across_stores() {
        assert_eq!(plain("Battlefield™ V"), plain("battlefield-5"));
        assert_eq!(plain("Marvel's Game II"), plain("Marvels Game 2"));
        assert_ne!(plain("V Rising"), plain("5 Rising"));
        assert!(is_away("steam:620") && !is_away("h:\\games\\x"));
    }
    #[test]
    fn epic_extras_and_engine_do_not_count() {
        let d = tmp("epic");
        let p = d.join("com.epicgames.eglv2\\cache\\prod");
        std::fs::create_dir_all(p.join("account\\me")).unwrap();
        let item = |id: &str, t: &str, ns: &str, main: Value, cat: &str| serde_json::json!({"item": {"title": t, "namespace": ns, "mainGameItem": main, "categories": [{"path": cat}], "releaseInfo": [{"appId": id}]}});
        std::fs::write(p.join("catalog-cache.json"), serde_json::json!({"items": {
            "a": item("Game1", "Big Game", "x", Value::Null, "games"), "b": item("Extra1", "Big Game: Hat", "x", serde_json::json!({"id": "a"}), "games"),
            "c": item("UE_5", "Engine", "ue", Value::Null, "engines/ue5"), "d": item("Add", "More", "y", Value::Null, "addons"),
        }}).to_string()).unwrap();
        std::fs::write(p.join("account\\me\\library-cache.json"), serde_json::json!({"items": [{"appId": {"namespaceId": "z", "appName": "Old1"}, "title": "Old Game"}]}).to_string()).unwrap();
        let t: HashMap<String, (i64, i64)> = ["game1", "extra1", "ue_5", "add", "old1", "abcdefgh"].iter().map(|k| (k.to_string(), (3600, 9))).collect();
        assert_eq!(epic(&d, &t).iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["Epic game abcdef", "Big Game", "Old Game"]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn gog_reads_its_own_games_only() {
        let d = tmp("gog");
        let p = d.join("GOG.com\\Galaxy\\storage");
        std::fs::create_dir_all(&p).unwrap();
        assert!(gog(&d).is_empty());
        let c = rusqlite::Connection::open(p.join("galaxy-2.0.db")).unwrap();
        c.execute_batch("CREATE TABLE GamePieceTypes(id INTEGER, type TEXT); CREATE TABLE GamePieces(releaseKey TEXT, gamePieceTypeId INTEGER, userId INTEGER, value TEXT); CREATE TABLE GameTimes(userId INTEGER, releaseKey TEXT, minutesInGame INTEGER);
            INSERT INTO GamePieceTypes VALUES(1,'originalTitle'),(2,'title'),(3,'meta');
            INSERT INTO GamePieces VALUES('gog_7',1,1,'{\"title\":\"Original\"}'),('gog_7',2,1,'{\"title\":\"Fish\"}'),('gog_7',3,1,'{}');
            INSERT INTO GameTimes VALUES(1,'gog_7',90),(1,'steam_7',500),(1,'gog_8',5);").unwrap();
        drop(c);
        assert_eq!(gog(&d).iter().map(|h| (h.id.as_str(), h.name.as_str(), h.secs)).collect::<Vec<_>>(), [("7", "Fish", 5400), ("8", "GOG game 8", 300)]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn ea_answers_between_other_bytes() {
        let t = b"\0\x01{\"data\":{\"items\":[{\"gameSlug\":\"a-way-out\",\"lastSessionEndDate\":\"1970-01-02T00:00:05.000Z\",\"totalPlayTimeSeconds\":12630,\"__typename\":\"RecentGame\"},{\"gameSlug\":\"none\",\"lastSessionEndDate\":null,\"totalPlayTimeSeconds\":0}]}}\xff\xfe\"gameSlug\":\"cut";
        assert_eq!(ea_in(t), [Hours { store: "EA", id: "a-way-out".into(), name: "A Way Out".into(), secs: 12630, at: 86405, last: 86405 }]);
        assert!(ea_in(b"").is_empty());
    }
}
