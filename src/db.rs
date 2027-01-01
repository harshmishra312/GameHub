//! The game list and play history (SQLite).
use rusqlite::{Connection, OptionalExtension, Row, params};

#[derive(Clone, Debug, Default)]
pub struct Game {
    pub id: i64,
    /// Normalised install folder; unique.
    pub key: String,
    pub name: String,
    pub source: String,
    pub install_dir: String,
    pub exe: String,
    pub launch: String,
    pub app_id: String,
    pub uninstall: String,
    pub size: u64,
    pub setup_dir: String,
    pub save_dir: String,
    pub hidden: bool,
    pub installed: bool,
    /// Counted by the store itself: Steam, Epic, GOG or EA.
    pub steam_minutes: i64,
    /// When the store wrote that number down.
    pub store_at: i64,
    pub last_played: i64,
    pub dir_mtime: i64,
    /// Empty: not looked up yet. "?": looked, not known.
    pub studio: String,
    /// Empty: not looked up yet. "?": looked, not known.
    pub version: String,
    /// Changes when the version has to be looked up again.
    pub ver_mark: i64,
    /// Start Steam before this game: see `steam_first`.
    pub steam_first: i64,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: i64,
    pub start: i64,
    pub secs: i64,
    pub launch_ms: Option<i64>,
    /// Seconds the game was the window in front; unknown for older sessions.
    pub front: Option<i64>,
    /// When it was in the background: from and to, in seconds since the start.
    pub away: Vec<(i64, i64)>,
}

/// A session with its game, for the calendar.
#[derive(Clone, Debug, Default)]
pub struct Slot {
    pub id: i64,
    pub game: i64,
    pub name: String,
    pub start: i64,
    pub secs: i64,
    pub launch_ms: Option<i64>,
    pub front: Option<i64>,
    pub away: Vec<(i64, i64)>,
    pub mates: Vec<(String, Option<f64>)>,
    /// Still running.
    pub playing: bool,
}

impl Slot {
    /// Seconds in the background.
    pub fn behind(&self) -> i64 {
        self.front.map_or(0, |f| (self.secs - f).max(0))
    }
    /// Stretches in the background. Older sessions only know how long, so theirs is one at the end.
    pub fn gaps(&self) -> Vec<(i64, i64)> {
        if self.away.is_empty() && self.behind() >= 60 { vec![(self.secs - self.behind(), self.secs)] } else { self.away.clone() }
    }
}
/// "60-90,300-420"
fn spans(t: &str) -> Vec<(i64, i64)> {
    t.split(',').filter_map(|x| { let (a, b) = x.split_once('-')?; Some((a.parse().ok()?, b.parse().ok()?)) }).collect()
}

#[derive(Clone, Debug)]
pub struct Mate {
    pub name: String,
    pub game: String,
    pub sessions: i64,
    pub minutes: f64,
    pub last: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub secs: i64,
    /// The part of `secs` after the store last wrote down its own number.
    pub newer: i64,
    /// The part of `secs` in the background, where that is known.
    pub away: i64,
    pub sessions: i64,
    pub avg_launch: Option<i64>,
    pub last: i64,
}

impl Game {
    /// The stores count these games themselves.
    pub fn by_store(&self) -> bool {
        self.steam_minutes > 0 && matches!(self.source.as_str(), "Steam" | "Epic" | "GOG" | "EA")
    }
    /// Seconds played. The store's own number goes first, plus what was played since the store
    /// wrote it down; `more` is the running session's time that is not saved yet.
    pub fn total(&self, own: &Stats, more: i64) -> i64 {
        let store = self.steam_minutes * 60;
        match (self.by_store(), self.store_at > 0) {
            (true, true) => store + own.newer + more,
            // Read before GameHub kept that moment: never add up the same hours twice.
            (true, false) => store.max(own.secs + more),
            _ => own.secs + more,
        }
    }
}

pub struct Db(pub Connection);

pub type R<T> = Result<T, String>;
fn e<E: std::fmt::Display>(x: E) -> String {
    format!("Database: {x}")
}

const COLS: &str = "id,key,name,source,install_dir,exe,launch,app_id,uninstall,size,setup_dir,save_dir,hidden,installed,steam_minutes,last_played,dir_mtime,studio,version,ver_mark,store_at,steam_first";

fn game(r: &Row) -> rusqlite::Result<Game> {
    Ok(Game {
        id: r.get(0)?, key: r.get(1)?, name: r.get(2)?, source: r.get(3)?, install_dir: r.get(4)?, exe: r.get(5)?,
        launch: r.get(6)?, app_id: r.get(7)?, uninstall: r.get(8)?, size: r.get::<_, i64>(9)? as u64, setup_dir: r.get(10)?,
        save_dir: r.get(11)?, hidden: r.get(12)?, installed: r.get(13)?, steam_minutes: r.get(14)?, last_played: r.get(15)?,
        dir_mtime: r.get(16)?, studio: r.get(17)?, version: r.get(18)?, ver_mark: r.get(19)?, store_at: r.get(20)?, steam_first: r.get(21)?,
    })
}

impl Db {
    pub fn open() -> R<Db> {
        Self::init(Connection::open(crate::config::data_dir().join("gamehub.db")).map_err(e)?)
    }

    pub fn init(c: Connection) -> R<Db> {
        c.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        c.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS games(
               id INTEGER PRIMARY KEY, key TEXT UNIQUE NOT NULL, name TEXT NOT NULL, source TEXT NOT NULL,
               install_dir TEXT NOT NULL, exe TEXT NOT NULL DEFAULT '', launch TEXT NOT NULL DEFAULT '',
               app_id TEXT NOT NULL DEFAULT '', uninstall TEXT NOT NULL DEFAULT '', size INTEGER NOT NULL DEFAULT 0,
               setup_dir TEXT NOT NULL DEFAULT '', save_dir TEXT NOT NULL DEFAULT '', hidden INTEGER NOT NULL DEFAULT 0,
               installed INTEGER NOT NULL DEFAULT 1, steam_minutes INTEGER NOT NULL DEFAULT 0,
               last_played INTEGER NOT NULL DEFAULT 0, dir_mtime INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS sessions(
               id INTEGER PRIMARY KEY, game_id INTEGER NOT NULL REFERENCES games(id), start INTEGER NOT NULL,
               secs INTEGER NOT NULL DEFAULT 0, launch_ms INTEGER);
             CREATE INDEX IF NOT EXISTS sessions_game ON sessions(game_id, start);
             CREATE TABLE IF NOT EXISTS mates(
               session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, friend TEXT NOT NULL,
               name TEXT NOT NULL, minutes REAL, PRIMARY KEY(session_id, friend));
             CREATE TABLE IF NOT EXISTS extracted(source TEXT PRIMARY KEY, dest TEXT NOT NULL, at INTEGER NOT NULL);",
        )
        .map_err(e)?;
        // Columns added after the first version.
        for (t, col, def) in [("games", "studio", "TEXT NOT NULL DEFAULT ''"), ("games", "version", "TEXT NOT NULL DEFAULT ''"), ("games", "ver_mark", "INTEGER NOT NULL DEFAULT 0"), ("games", "store_at", "INTEGER NOT NULL DEFAULT 0"), ("games", "steam_first", "INTEGER NOT NULL DEFAULT 0"), ("sessions", "front", "INTEGER"), ("sessions", "away", "TEXT NOT NULL DEFAULT ''")] {
            let has: i64 = c.query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name=?2", [t, col], |r| r.get(0)).map_err(e)?;
            if has == 0 {
                if let Err(x) = c.execute(&format!("ALTER TABLE {t} ADD COLUMN {col} {def}"), []) {
                    // The window and the tray helper may both get here at once.
                    if !x.to_string().contains("duplicate column") { return Err(e(x)) }
                }
            }
        }
        // What counts as play: everything except hidden launchers and tools.
        let tools: Vec<String> = crate::library::NOT_GAMES.iter().map(|n| format!("name LIKE '%{n}%'")).collect();
        c.execute_batch(&format!("CREATE TEMP VIEW IF NOT EXISTS plays AS SELECT * FROM sessions WHERE game_id NOT IN (SELECT id FROM games WHERE hidden=1 AND ({}))", tools.join(" OR "))).map_err(e)?;
        Ok(Db(c))
    }

    pub fn games(&self) -> R<Vec<Game>> {
        let mut s = self.0.prepare_cached(&format!("SELECT {COLS} FROM games ORDER BY name COLLATE NOCASE")).map_err(e)?;
        s.query_map([], game).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// Writes one refresh in a single transaction. Choices the user made (hidden,
    /// setup folder, save folder) are kept. Games that are gone keep their history.
    pub fn store_scan(&mut self, found: &[Game]) -> R<()> {
        let t = self.0.transaction().map_err(e)?;
        t.execute("UPDATE games SET installed=0", []).map_err(e)?;
        for g in found {
            t.execute(
                "INSERT INTO games(key,name,source,install_dir,exe,launch,app_id,uninstall,size,steam_minutes,last_played,dir_mtime,hidden,studio,version,ver_mark,store_at,installed)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,1)
                 ON CONFLICT(key) DO UPDATE SET name=?2,source=?3,install_dir=?4,exe=?5,launch=?6,app_id=?7,uninstall=?8,
                   size=CASE WHEN ?9>0 THEN ?9 ELSE size END, 
                   steam_minutes=CASE WHEN ?10>0 OR source<>?3 THEN ?10 ELSE steam_minutes END,
                   store_at=CASE WHEN ?10>0 OR source<>?3 THEN ?17 ELSE store_at END,
                   last_played=MAX(last_played,?11), dir_mtime=?12, studio=?14, version=?15, ver_mark=?16, installed=1",
                params![g.key, g.name, g.source, g.install_dir, g.exe, g.launch, g.app_id, g.uninstall, g.size as i64,
                        g.steam_minutes, g.last_played, g.dir_mtime, g.hidden, g.studio, g.version, g.ver_mark, g.store_at],
            )
            .map_err(e)?;
        }
        t.commit().map_err(e)
    }

    /// Hours of games that aren't installed. They have no sessions, so the calendar doesn't know them.
    pub fn store_away(&mut self, v: &[Game]) -> R<()> {
        let t = self.0.transaction().map_err(e)?;
        for g in v {
            // A game that was installed once keeps its name and everything else.
            t.execute(
                "INSERT INTO games(key,name,source,install_dir,app_id,steam_minutes,store_at,last_played,installed) VALUES(?1,?2,?3,'',?4,?5,?6,?7,0)
                 ON CONFLICT(key) DO UPDATE SET steam_minutes=?5,store_at=?6,last_played=MAX(last_played,?7),name=CASE WHEN install_dir='' THEN ?2 ELSE name END WHERE installed=0",
                params![g.key, g.name, g.source, g.app_id, g.steam_minutes, g.store_at, g.last_played]).map_err(e)?;
        }
        // Installed again, or the store no longer lists it. A store that isn't there at all right now keeps its games.
        let keys: std::collections::HashSet<&str> = v.iter().map(|g| g.key.as_str()).collect();
        let gone: Vec<i64> = {
            let mut s = t.prepare("SELECT id,key,source FROM games WHERE install_dir='' AND installed=0 AND id NOT IN (SELECT game_id FROM sessions)").map_err(e)?;
            s.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(e)?.flatten()
                .filter(|(_, k, s)| crate::hours::is_away(k) && !keys.contains(k.as_str()) && v.iter().any(|g| g.source == *s)).map(|x| x.0).collect()
        };
        for id in gone { t.execute("DELETE FROM games WHERE id=?1", [id]).map_err(e)?; }
        t.commit().map_err(e)
    }

    pub fn set_text(&self, id: i64, col: &'static str, v: &str) -> R<()> {
        assert!(matches!(col, "setup_dir" | "save_dir"));
        self.0.execute(&format!("UPDATE games SET {col}=?2 WHERE id=?1"), params![id, v]).map(|_| ()).map_err(e)
    }
    pub fn set_size(&self, id: i64, n: u64) -> R<()> {
        self.0.execute("UPDATE games SET size=?2 WHERE id=?1", params![id, n as i64]).map(|_| ()).map_err(e)
    }
    pub fn set_hidden(&self, id: i64, v: bool) -> R<()> {
        self.0.execute("UPDATE games SET hidden=?2 WHERE id=?1", params![id, v]).map(|_| ()).map_err(e)
    }
    pub fn set_steam_first(&self, id: i64, v: i64) -> R<()> {
        self.0.execute("UPDATE games SET steam_first=?2 WHERE id=?1", params![id, v]).map(|_| ()).map_err(e)
    }
    pub fn set_installed(&self, id: i64, v: bool) -> R<()> {
        self.0.execute("UPDATE games SET installed=?2 WHERE id=?1", params![id, v]).map(|_| ()).map_err(e)
    }

    pub fn start_session(&self, game: i64, start: i64) -> R<i64> {
        self.0.execute("INSERT INTO sessions(game_id,start) VALUES(?1,?2)", params![game, start]).map_err(e)?;
        let id = self.0.last_insert_rowid();
        self.0.execute("UPDATE games SET last_played=MAX(last_played,?2) WHERE id=?1", params![game, start]).map_err(e)?;
        Ok(id)
    }
    pub fn update_session(&self, id: i64, secs: i64, launch: Option<i64>, front: Option<i64>) -> R<()> {
        self.0.execute("UPDATE sessions SET secs=?2,launch_ms=?3,front=?4 WHERE id=?1", params![id, secs, launch, front]).map(|_| ()).map_err(e)
    }
    pub fn set_away(&self, id: i64, v: &[(i64, i64)]) -> R<()> {
        let t = v.iter().map(|(a, b)| format!("{a}-{b}")).collect::<Vec<_>>().join(",");
        self.0.execute("UPDATE sessions SET away=?2 WHERE id=?1", params![id, t]).map(|_| ()).map_err(e)
    }
    /// The game's newest session, if the running game was already open when it was last saved:
    /// then the recorder was only restarted, and it is still the same session.
    pub fn unbroken_session(&self, game: i64, began: i64) -> Option<Session> {
        self.sessions(game, 1).ok()?.pop().filter(|s| began <= s.start + s.secs)
    }
    pub fn delete_session(&self, id: i64) -> R<()> {
        self.0.execute("DELETE FROM sessions WHERE id=?1", [id]).map(|_| ()).map_err(e)
    }

    pub fn sessions(&self, game: i64, limit: i64) -> R<Vec<Session>> {
        let mut s = self.0.prepare_cached("SELECT id,start,secs,launch_ms,front,away FROM sessions WHERE game_id=?1 ORDER BY start DESC LIMIT ?2").map_err(e)?;
        s.query_map(params![game, limit], |r| Ok(Session { id: r.get(0)?, start: r.get(1)?, secs: r.get(2)?, launch_ms: r.get(3)?, front: r.get(4)?, away: spans(&r.get::<_, String>(5)?) }))
            .map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// (session, app id, start, seconds) of recent sessions, for matching against Steam's own log.
    pub fn recent_sessions(&self, since: i64) -> R<Vec<(i64, String, i64, i64)>> {
        let mut s = self.0.prepare("SELECT s.id,g.app_id,s.start,s.secs FROM sessions s JOIN games g ON g.id=s.game_id WHERE s.start>=?1").map_err(e)?;
        s.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    pub fn stats(&self, game: i64) -> R<Stats> {
        self.0
            .query_row(
                "SELECT COALESCE(SUM(secs),0),COUNT(*),CAST(AVG(launch_ms) AS INTEGER),COALESCE(MAX(start),0),COALESCE(SUM(MAX(0,MIN(secs,start+secs-store_at))),0),COALESCE(SUM(MAX(secs-front,0)),0) FROM sessions JOIN games g ON g.id=game_id WHERE game_id=?1",
                [game], |r| Ok(Stats { secs: r.get(0)?, sessions: r.get(1)?, avg_launch: r.get(2)?, last: r.get(3)?, newer: r.get(4)?, away: r.get(5)? }),
            )
            .map_err(e)
    }

    pub fn all_stats(&self) -> R<std::collections::HashMap<i64, Stats>> {
        let mut s = self.0.prepare_cached("SELECT game_id,SUM(secs),COUNT(*),CAST(AVG(launch_ms) AS INTEGER),MAX(start),SUM(MAX(0,MIN(secs,start+secs-store_at))),COALESCE(SUM(MAX(secs-front,0)),0) FROM plays JOIN games g ON g.id=game_id GROUP BY game_id").map_err(e)?;
        s.query_map([], |r| Ok((r.get(0)?, Stats { secs: r.get(1)?, sessions: r.get(2)?, avg_launch: r.get(3)?, last: r.get(4)?, newer: r.get(5)?, away: r.get(6)? }))).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// Adds `minutes` to a friend for a session; `None` means "was there, length unknown".
    pub fn add_mate(&self, session: i64, friend: &str, name: &str, minutes: Option<f64>) -> R<()> {
        self.0
            .execute(
                "INSERT INTO mates(session_id,friend,name,minutes) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(session_id,friend) DO UPDATE SET name=?3,
                   minutes=CASE WHEN ?4 IS NULL THEN minutes ELSE COALESCE(minutes,0)+?4 END",
                params![session, friend, name, minutes],
            )
            .map(|_| ()).map_err(e)
    }
    pub fn set_mate(&self, session: i64, name: &str, minutes: f64) -> R<()> {
        self.0
            .execute("INSERT OR REPLACE INTO mates(session_id,friend,name,minutes) VALUES(?1,?2,?3,?4)",
                params![session, format!("manual:{}", name.to_lowercase()), name, minutes])
            .map(|_| ()).map_err(e)
    }
    pub fn session_mates(&self, session: i64) -> R<Vec<(String, Option<f64>)>> {
        let mut s = self.0.prepare_cached("SELECT name,minutes FROM mates WHERE session_id=?1 ORDER BY minutes DESC").map_err(e)?;
        s.query_map([session], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }
    pub fn known_mates(&self) -> R<Vec<String>> {
        let mut s = self.0.prepare("SELECT DISTINCT name FROM mates ORDER BY name").map_err(e)?;
        s.query_map([], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// Per game: (name, seconds, sessions, average start time, seconds in the background). Copies of one game are added together by the caller.
    pub fn totals(&self, since: i64) -> R<Vec<(String, i64, i64, Option<i64>, i64)>> {
        let mut s = self.0.prepare_cached(
            "SELECT g.name,SUM(s.secs),COUNT(*),CAST(AVG(s.launch_ms) AS INTEGER),COALESCE(SUM(MAX(s.secs-s.front,0)),0) FROM plays s JOIN games g ON g.id=s.game_id
             WHERE s.start>=?1 GROUP BY g.name COLLATE NOCASE ORDER BY 2 DESC").map_err(e)?;
        let mut v: Vec<(String, i64, i64, Option<i64>, i64)> = s.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
        for (name, secs, away) in self.carried(since) {
            match v.iter_mut().find(|x| x.0.eq_ignore_ascii_case(&name)) {
                Some(x) => { x.1 += secs; x.2 += 1; x.4 += away }
                None => v.push((name, secs, 1, None, away)),
            }
        }
        v.sort_by_key(|x| -x.1);
        Ok(v)
    }
    /// Sessions already running when a period began: (name, seconds, seconds in the background) of the part inside it.
    fn carried(&self, since: i64) -> Vec<(String, i64, i64)> {
        if since <= 0 { return vec![] }
        self.slots(since, since + 1).unwrap_or_default().into_iter().filter(|s| s.start < since).map(|s| {
            let cut = since - s.start;
            let away = s.gaps().iter().map(|(a, b)| (b - (*a).max(cut)).max(0)).sum();
            (s.name, s.secs - cut, away)
        }).collect()
    }
    /// Every session that touches this time, oldest first, with who was there.
    pub fn slots(&self, from: i64, to: i64) -> R<Vec<Slot>> {
        let mut s = self.0.prepare_cached("SELECT s.id,s.game_id,g.name,s.start,s.secs,s.launch_ms,s.front,s.away FROM plays s JOIN games g ON g.id=s.game_id
             WHERE s.start<?2 AND s.start+MAX(s.secs,1)>?1 ORDER BY s.start").map_err(e)?;
        let mut v: Vec<Slot> = s.query_map([from, to], |r| Ok(Slot { id: r.get(0)?, game: r.get(1)?, name: r.get(2)?, start: r.get(3)?, secs: r.get(4)?, launch_ms: r.get(5)?, front: r.get(6)?, away: spans(&r.get::<_, String>(7)?), mates: vec![], playing: false }))
            .map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
        for x in &mut v { x.mates = self.session_mates(x.id).unwrap_or_default() }
        Ok(v)
    }
    /// Seconds per local day, oldest first.
    pub fn per_day(&self, days: i64) -> R<Vec<(i64, i64)>> {
        self.days(days, 0)
    }
    /// The same for one game, or for all with 0.
    pub fn days(&self, days: i64, game: i64) -> R<Vec<(i64, i64)>> {
        let off = crate::util::utc_offset();
        let today = (crate::util::now() + off) / 86400;
        let mut v: Vec<(i64, i64)> = (today - days + 1..=today).map(|d| (d * 86400 - off, 0)).collect();
        let first = today - days + 1;
        let mut s = self.0.prepare_cached("SELECT start,secs FROM plays WHERE start+secs>?1 AND (?2=0 OR game_id=?2)").map_err(e)?;
        let rows = s.query_map(params![first * 86400 - off, game], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)?;
        // Play past midnight counts for both days.
        for (d, a, b) in rows.flatten().flat_map(|(t, n)| crate::util::split_days(t, n, off)) {
            if let Some(x) = usize::try_from(d - first).ok().and_then(|i| v.get_mut(i)) { x.1 += b - a }
        }
        Ok(v)
    }
    pub fn mates(&self, since: i64) -> R<Vec<Mate>> {
        let mut s = self.0.prepare_cached(
            "SELECT m.name,g.name,COUNT(*),COALESCE(SUM(m.minutes),0),MAX(s.start) FROM mates m JOIN plays s ON s.id=m.session_id
             JOIN games g ON g.id=s.game_id WHERE s.start+s.secs>?1 GROUP BY m.friend,g.name ORDER BY 4 DESC,5 DESC").map_err(e)?;
        s.query_map([since], |r| Ok(Mate { name: r.get(0)?, game: r.get(1)?, sessions: r.get(2)?, minutes: r.get(3)?, last: r.get(4)? }))
            .map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }
    /// Remembers which download became which game folder.
    pub fn add_extracted(&self, source: &str, dest: &str) -> R<()> {
        self.0.execute("INSERT OR REPLACE INTO extracted(source,dest,at) VALUES(?1,?2,?3)", params![crate::util::norm_path(source), dest, crate::util::now()]).map(|_| ()).map_err(e)
    }
    pub fn extracted(&self) -> std::collections::HashMap<String, String> {
        let Ok(mut s) = self.0.prepare_cached("SELECT source,dest FROM extracted") else { return Default::default() };
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|x| x.flatten().collect()).unwrap_or_default()
    }
    /// Game folder -> when it was extracted.
    pub fn extracted_at(&self) -> std::collections::HashMap<String, i64> {
        let Ok(mut s) = self.0.prepare_cached("SELECT dest,at FROM extracted") else { return Default::default() };
        s.query_map([], |r| Ok((crate::util::norm_path(&r.get::<_, String>(0)?), r.get(1)?))).map(|x| x.flatten().collect()).unwrap_or_default()
    }
    /// (seconds in front, seconds in the background) where it is known.
    pub fn front_split(&self, since: i64) -> (i64, i64) {
        let (f, b) = self.0.query_row("SELECT COALESCE(SUM(front),0),COALESCE(SUM(MAX(secs-front,0)),0) FROM plays WHERE front IS NOT NULL AND start>=?1", [since], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0));
        self.carried(since).iter().fold((f, b), |(f, b), x| (f + x.1 - x.2, b + x.2))
    }
    pub fn first_session(&self) -> Option<i64> {
        self.0.query_row("SELECT MIN(start) FROM plays", [], |r| r.get(0)).optional().ok().flatten().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn g(k: &str) -> Game {
        Game { key: k.into(), name: k.into(), source: "Folder".into(), install_dir: k.into(), ..Default::default() }
    }
    #[test]
    fn rescan_keeps_history_and_choices() {
        let mut d = Db::init(Connection::open_in_memory().unwrap()).unwrap();
        d.store_scan(&[g("a"), g("b")]).unwrap();
        let a = d.games().unwrap()[0].id;
        d.set_hidden(a, true).unwrap();
        d.set_steam_first(a, 2).unwrap();
        d.set_text(a, "setup_dir", "X").unwrap();
        let s = d.start_session(a, 1000).unwrap();
        d.update_session(s, 120, Some(4000), Some(90)).unwrap();
        // The game opened at 1003 and never closed: same session. Opened after the last save: a new one.
        assert_eq!(d.unbroken_session(a, 1003).map(|x| (x.id, x.secs, x.front)), Some((s, 120, Some(90))));
        assert!(d.unbroken_session(a, 1121).is_none());
        // Only the length of the background time is known, then also when it was.
        let slot = |d: &Db| d.slots(0, 5000).unwrap().remove(0);
        assert_eq!((slot(&d).behind(), slot(&d).gaps(), d.stats(a).unwrap().away, d.totals(0).unwrap()[0].4), (30, vec![], 30, 30));
        d.update_session(s, 120, Some(4000), Some(50)).unwrap();
        assert_eq!(slot(&d).gaps(), [(50, 120)]);
        d.set_away(s, &[(10, 40), (60, 100)]).unwrap();
        assert_eq!((slot(&d).gaps(), d.sessions(a, 1).unwrap()[0].away.len(), d.all_stats().unwrap()[&a].away), (vec![(10, 40), (60, 100)], 2, 70));
        d.update_session(s, 120, Some(4000), Some(90)).unwrap();
        d.store_scan(&[g("b")]).unwrap();
        let v = d.games().unwrap();
        assert!(!v[0].installed && v[1].installed);
        assert_eq!(d.stats(a).unwrap().secs, 120);
        d.store_scan(&[g("a"), g("b")]).unwrap();
        let v = d.games().unwrap();
        assert!(v[0].installed && v[0].hidden && v[0].setup_dir == "X" && v[0].steam_first == 2);
    }
    #[test]
    fn games_without_a_folder_count_but_have_no_sessions() {
        let mut d = Db::init(Connection::open_in_memory().unwrap()).unwrap();
        let away = |k: &str, m| Game { key: k.into(), name: k.into(), source: "Steam".into(), steam_minutes: m, store_at: 50, ..Default::default() };
        let real = Game { source: "Steam".into(), steam_minutes: 10, store_at: 40, ..g("h:\\a") };
        d.store_scan(&[real.clone()]).unwrap();
        d.store_away(&[away("steam:1", 60), away("steam:2", 90)]).unwrap();
        let v = d.games().unwrap();
        assert_eq!(v.iter().map(|g| (g.key.as_str(), g.installed, g.total(&Stats::default(), 0))).collect::<Vec<_>>(), [("h:\\a", true, 600), ("steam:1", false, 3600), ("steam:2", false, 5400)]);
        assert!(d.slots(0, i64::MAX / 2).unwrap().is_empty());
        d.set_hidden(v[1].id, true).unwrap();
        // The first was uninstalled, 2 is gone, and hiding 1 is remembered.
        d.store_scan(&[]).unwrap();
        d.store_away(&[away("h:\\a", 20), away("steam:1", 61)]).unwrap();
        let v = d.games().unwrap();
        assert_eq!(v.iter().map(|g| (g.key.as_str(), g.installed, g.hidden, g.steam_minutes, g.install_dir.as_str())).collect::<Vec<_>>(), [("h:\\a", false, false, 20, "h:\\a"), ("steam:1", false, true, 61, "")]);
        // No Steam right now: nothing is forgotten, and an installed game isn't touched.
        d.store_away(&[]).unwrap();
        assert_eq!(d.games().unwrap().len(), 2);
        d.store_scan(&[real]).unwrap();
        d.store_away(&[away("h:\\a", 999)]).unwrap();
        assert_eq!(d.games().unwrap()[0].steam_minutes, 10);
    }
    #[test]
    fn the_store_counts_first() {
        let mut d = Db::init(Connection::open_in_memory().unwrap()).unwrap();
        let steam = |m, at| Game { source: "Steam".into(), steam_minutes: m, store_at: at, ..g("a") };
        let total = |d: &Db| { let x = d.games().unwrap().remove(0); assert_eq!(d.stats(x.id).unwrap().newer, d.all_stats().unwrap()[&x.id].newer); x.total(&d.stats(x.id).unwrap(), 5) };
        d.store_scan(&[steam(100, 10_000)]).unwrap();
        // One session Steam knows, one that was half over when Steam saved, one after that.
        for (start, secs) in [(1_000, 2_000), (9_000, 2_000), (20_000, 600)] {
            let s = d.start_session(1, start).unwrap();
            d.update_session(s, secs, None, None).unwrap();
        }
        assert_eq!(total(&d), 6_000 + 1_000 + 600 + 5);
        // Steam has caught up. Its number counts even when GameHub's own is higher.
        d.store_scan(&[steam(50, 30_000)]).unwrap();
        assert_eq!(total(&d), 3_000 + 5);
        // Steam's file could not be read: its last number stays.
        d.store_scan(&[steam(0, 0)]).unwrap();
        assert_eq!(total(&d), 3_000 + 5);
        // The same folder is no Steam game any more.
        d.store_scan(&[g("a")]).unwrap();
        assert_eq!(total(&d), 4_600 + 5);
        assert_eq!(steam(10, 0).total(&Stats { secs: 700, newer: 700, ..Default::default() }, 0), 700);
    }
    #[test]
    fn mates_add_up() {
        let mut d = Db::init(Connection::open_in_memory().unwrap()).unwrap();
        d.store_scan(&[g("a")]).unwrap();
        // Today at midnight, so the test never runs over into tomorrow.
        let t = d.per_day(1).unwrap()[0].0;
        let s = d.start_session(1, t).unwrap();
        d.add_mate(s, "1", "Sam", None).unwrap();
        assert_eq!(d.session_mates(s).unwrap()[0].1, None);
        d.add_mate(s, "1", "Sam", Some(2.0)).unwrap();
        d.add_mate(s, "1", "Sam", Some(2.0)).unwrap();
        d.add_mate(s, "1", "Sam", None).unwrap();
        assert_eq!(d.mates(0).unwrap()[0].minutes, 4.0);
        d.update_session(s, 300, None, None).unwrap();
        assert_eq!(d.per_day(7).unwrap().iter().map(|x| x.1).sum::<i64>(), 300);
        assert_eq!(d.per_day(7).unwrap().last().unwrap().1, 300);
        // Ten minutes across the last midnight belong half to each day.
        let n = d.start_session(1, t - 300).unwrap();
        d.update_session(n, 600, None, None).unwrap();
        assert_eq!(d.per_day(2).unwrap().iter().map(|x| x.1).collect::<Vec<_>>(), [300, 600]);
        let v = d.slots(t, t + 86400).unwrap();
        assert_eq!(v.iter().map(|x| (x.id, x.mates.len())).collect::<Vec<_>>(), [(n, 0), (s, 1)]);
    }
    #[test]
    fn launchers_and_midnight() {
        let mut d = Db::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut l = g("Rockstar Games Launcher");
        l.hidden = true;
        d.store_scan(&[g("GTA"), l]).unwrap();
        let id = |n: &str| d.games().unwrap().iter().find(|g| g.name == n).unwrap().id;
        let (a, l) = (id("GTA"), id("Rockstar Games Launcher"));
        // Starts 100 s before the period and runs 1000 s, of which 50..300 in the background.
        let s = d.start_session(a, 9_900).unwrap();
        d.update_session(s, 1000, None, Some(750)).unwrap();
        d.set_away(s, &[(50, 300)]).unwrap();
        let x = d.start_session(l, 10_000).unwrap();
        d.update_session(x, 1000, None, Some(0)).unwrap();
        assert_eq!(d.totals(10_000).unwrap(), [("GTA".to_string(), 900, 1, None, 200)]);
        assert_eq!(d.front_split(10_000), (700, 200));
        assert_eq!(d.totals(0).unwrap(), [("GTA".to_string(), 1000, 1, None, 250)]);
        assert_eq!(d.slots(9_000, 12_000).unwrap().len(), 1);
        // Shown on purpose: it counts again, nothing was thrown away.
        d.set_hidden(l, false).unwrap();
        assert_eq!(d.totals(0).unwrap().len(), 2);
    }
}
