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
    /// Counted by the store itself: Steam or Epic.
    pub steam_minutes: i64,
    pub last_played: i64,
    pub dir_mtime: i64,
    /// Empty: not looked up yet. "?": looked, not known.
    pub studio: String,
    /// Empty: not looked up yet. "?": looked, not known.
    pub version: String,
    /// Changes when the version has to be looked up again.
    pub ver_mark: i64,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: i64,
    pub start: i64,
    pub secs: i64,
    pub launch_ms: Option<i64>,
    /// Seconds the game was the window in front; unknown for older sessions.
    pub front: Option<i64>,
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
    pub mates: Vec<(String, Option<f64>)>,
    /// Still running.
    pub playing: bool,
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
    pub sessions: i64,
    pub avg_launch: Option<i64>,
    pub last: i64,
}

pub struct Db(pub Connection);

pub type R<T> = Result<T, String>;
fn e<E: std::fmt::Display>(x: E) -> String {
    format!("Database: {x}")
}

const COLS: &str = "id,key,name,source,install_dir,exe,launch,app_id,uninstall,size,setup_dir,save_dir,hidden,installed,steam_minutes,last_played,dir_mtime,studio,version,ver_mark";

fn game(r: &Row) -> rusqlite::Result<Game> {
    Ok(Game {
        id: r.get(0)?, key: r.get(1)?, name: r.get(2)?, source: r.get(3)?, install_dir: r.get(4)?, exe: r.get(5)?,
        launch: r.get(6)?, app_id: r.get(7)?, uninstall: r.get(8)?, size: r.get::<_, i64>(9)? as u64, setup_dir: r.get(10)?,
        save_dir: r.get(11)?, hidden: r.get(12)?, installed: r.get(13)?, steam_minutes: r.get(14)?, last_played: r.get(15)?,
        dir_mtime: r.get(16)?, studio: r.get(17)?, version: r.get(18)?, ver_mark: r.get(19)?,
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
        for (t, col, def) in [("games", "studio", "TEXT NOT NULL DEFAULT ''"), ("games", "version", "TEXT NOT NULL DEFAULT ''"), ("games", "ver_mark", "INTEGER NOT NULL DEFAULT 0"), ("sessions", "front", "INTEGER")] {
            let has: i64 = c.query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name=?2", [t, col], |r| r.get(0)).map_err(e)?;
            if has == 0 {
                if let Err(x) = c.execute(&format!("ALTER TABLE {t} ADD COLUMN {col} {def}"), []) {
                    // The window and the tray helper may both get here at once.
                    if !x.to_string().contains("duplicate column") { return Err(e(x)) }
                }
            }
        }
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
                "INSERT INTO games(key,name,source,install_dir,exe,launch,app_id,uninstall,size,steam_minutes,last_played,dir_mtime,hidden,studio,version,ver_mark,installed)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,1)
                 ON CONFLICT(key) DO UPDATE SET name=?2,source=?3,install_dir=?4,exe=?5,launch=?6,app_id=?7,uninstall=?8,
                   size=CASE WHEN ?9>0 THEN ?9 ELSE size END, steam_minutes=MAX(steam_minutes,?10),
                   last_played=MAX(last_played,?11), dir_mtime=?12, studio=?14, version=?15, ver_mark=?16, installed=1",
                params![g.key, g.name, g.source, g.install_dir, g.exe, g.launch, g.app_id, g.uninstall, g.size as i64,
                        g.steam_minutes, g.last_played, g.dir_mtime, g.hidden, g.studio, g.version, g.ver_mark],
            )
            .map_err(e)?;
        }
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
    /// The game's newest session, if the running game was already open when it was last saved:
    /// then the recorder was only restarted, and it is still the same session.
    pub fn unbroken_session(&self, game: i64, began: i64) -> Option<Session> {
        self.sessions(game, 1).ok()?.pop().filter(|s| began <= s.start + s.secs)
    }
    pub fn delete_session(&self, id: i64) -> R<()> {
        self.0.execute("DELETE FROM sessions WHERE id=?1", [id]).map(|_| ()).map_err(e)
    }

    pub fn sessions(&self, game: i64, limit: i64) -> R<Vec<Session>> {
        let mut s = self.0.prepare_cached("SELECT id,start,secs,launch_ms,front FROM sessions WHERE game_id=?1 ORDER BY start DESC LIMIT ?2").map_err(e)?;
        s.query_map(params![game, limit], |r| Ok(Session { id: r.get(0)?, start: r.get(1)?, secs: r.get(2)?, launch_ms: r.get(3)?, front: r.get(4)? }))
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
                "SELECT COALESCE(SUM(secs),0),COUNT(*),CAST(AVG(launch_ms) AS INTEGER),COALESCE(MAX(start),0) FROM sessions WHERE game_id=?1",
                [game], |r| Ok(Stats { secs: r.get(0)?, sessions: r.get(1)?, avg_launch: r.get(2)?, last: r.get(3)? }),
            )
            .map_err(e)
    }

    pub fn all_stats(&self) -> R<std::collections::HashMap<i64, Stats>> {
        let mut s = self.0.prepare_cached("SELECT game_id,SUM(secs),COUNT(*),CAST(AVG(launch_ms) AS INTEGER),MAX(start) FROM sessions GROUP BY game_id").map_err(e)?;
        s.query_map([], |r| Ok((r.get(0)?, Stats { secs: r.get(1)?, sessions: r.get(2)?, avg_launch: r.get(3)?, last: r.get(4)? }))).map_err(e)?.collect::<Result<_, _>>().map_err(e)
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

    /// Per game: (name, seconds, sessions, average start time). Copies of one game are added together by the caller.
    pub fn totals(&self, since: i64) -> R<Vec<(String, i64, i64, Option<i64>)>> {
        let mut s = self.0.prepare_cached(
            "SELECT g.name,SUM(s.secs),COUNT(*),CAST(AVG(s.launch_ms) AS INTEGER) FROM sessions s JOIN games g ON g.id=s.game_id
             WHERE s.start>=?1 GROUP BY g.name COLLATE NOCASE ORDER BY 2 DESC").map_err(e)?;
        s.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }
    /// Every session that touches this time, oldest first, with who was there.
    pub fn slots(&self, from: i64, to: i64) -> R<Vec<Slot>> {
        let mut s = self.0.prepare_cached("SELECT s.id,s.game_id,g.name,s.start,s.secs,s.launch_ms,s.front FROM sessions s JOIN games g ON g.id=s.game_id
             WHERE s.start<?2 AND s.start+MAX(s.secs,1)>?1 ORDER BY s.start").map_err(e)?;
        let mut v: Vec<Slot> = s.query_map([from, to], |r| Ok(Slot { id: r.get(0)?, game: r.get(1)?, name: r.get(2)?, start: r.get(3)?, secs: r.get(4)?, launch_ms: r.get(5)?, front: r.get(6)?, mates: vec![], playing: false }))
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
        let mut s = self.0.prepare_cached("SELECT start,secs FROM sessions WHERE start+secs>?1 AND (?2=0 OR game_id=?2)").map_err(e)?;
        let rows = s.query_map(params![first * 86400 - off, game], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)?;
        // Play past midnight counts for both days.
        for (d, a, b) in rows.flatten().flat_map(|(t, n)| crate::util::split_days(t, n, off)) {
            if let Some(x) = usize::try_from(d - first).ok().and_then(|i| v.get_mut(i)) { x.1 += b - a }
        }
        Ok(v)
    }
    pub fn mates(&self, since: i64) -> R<Vec<Mate>> {
        let mut s = self.0.prepare_cached(
            "SELECT m.name,g.name,COUNT(*),COALESCE(SUM(m.minutes),0),MAX(s.start) FROM mates m JOIN sessions s ON s.id=m.session_id
             JOIN games g ON g.id=s.game_id WHERE s.start>=?1 GROUP BY m.friend,g.name ORDER BY 4 DESC,5 DESC").map_err(e)?;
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
        self.0.query_row("SELECT COALESCE(SUM(front),0),COALESCE(SUM(MAX(secs-front,0)),0) FROM sessions WHERE front IS NOT NULL AND start>=?1", [since], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0))
    }
    pub fn first_session(&self) -> Option<i64> {
        self.0.query_row("SELECT MIN(start) FROM sessions", [], |r| r.get(0)).optional().ok().flatten().flatten()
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
        d.set_text(a, "setup_dir", "X").unwrap();
        let s = d.start_session(a, 1000).unwrap();
        d.update_session(s, 120, Some(4000), Some(90)).unwrap();
        // The game opened at 1003 and never closed: same session. Opened after the last save: a new one.
        assert_eq!(d.unbroken_session(a, 1003).map(|x| (x.id, x.secs, x.front)), Some((s, 120, Some(90))));
        assert!(d.unbroken_session(a, 1121).is_none());
        d.store_scan(&[g("b")]).unwrap();
        let v = d.games().unwrap();
        assert!(!v[0].installed && v[1].installed);
        assert_eq!(d.stats(a).unwrap().secs, 120);
        d.store_scan(&[g("a"), g("b")]).unwrap();
        let v = d.games().unwrap();
        assert!(v[0].installed && v[0].hidden && v[0].setup_dir == "X");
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
}
