//! The small helper that stays by the clock. Windows tells it when another window comes
//! to the front, so there is no loop watching programs or the disk.
use crate::config::Settings;
use crate::db::{Db, Game};
use crate::library::is_helper_exe;
use crate::util::*;
use std::cell::RefCell;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "GameHubTray";
const MSG_TRAY: u32 = WM_APP + 1;
const MSG_RELOAD: u32 = WM_APP + 2;
const MSG_LAUNCH: u32 = WM_APP + 3;
const MSG_FRIENDS: u32 = WM_APP + 4;
const MSG_QUIT: u32 = WM_APP + 5;
/// Asks which game is running: its number and the seconds so far come back in one value.
const MSG_NOW: u32 = WM_APP + 6;
/// These timers run only while a game is running.
const T_WINDOW: usize = 1;
const T_ALIVE: usize = 2;
const T_SAVE: usize = 3;
const T_FRIENDS: usize = 4;
const T_GRACE: usize = 5;
const T_FRONT: usize = 6;
const FRIEND_MINUTES: f64 = 2.0;

struct Proc {
    pid: u32,
    /// Null when the game does not allow being waited on.
    handle: HANDLE,
}

struct Active {
    game: usize,
    session: i64,
    t0: u64,
    procs: Vec<Proc>,
    /// Clock value (ms) from which start-up time is measured.
    launch_from: Option<u64>,
    launch_ms: Option<i64>,
    ended_at: Option<u64>,
    /// Time as the window in front, and since when it is there now.
    front_ms: u64,
    front_from: Option<u64>,
    /// Since when it is in the background, while `front_from` is empty.
    away_from: u64,
    /// Finished stretches in the background, in ms since `t0`.
    away: Vec<(u64, u64)>,
}
impl Active {
    /// Stretches in the background in seconds. A quick look elsewhere is left out, and so is
    /// the time before the game had a window at all.
    fn gaps(&self, t: u64) -> Vec<(i64, i64)> {
        let end = self.ended_at.unwrap_or(t).saturating_sub(self.t0);
        let open = self.front_from.is_none().then(|| (self.away_from.saturating_sub(self.t0), end));
        self.away.iter().copied().chain(open)
            .map(|(a, b)| (if a == 0 { self.launch_ms.unwrap_or(0).max(0) as u64 } else { a }, b.min(end)))
            .filter(|(a, b)| *b >= a + 20_000).map(|(a, b)| ((a / 1000) as i64, (b / 1000) as i64)).collect()
    }
    fn front_secs(&self, t: u64) -> Option<i64> {
        let t = self.ended_at.unwrap_or(t);
        let all = t.saturating_sub(self.t0);
        Some(((self.front_ms + self.front_from.map_or(0, |f| t.saturating_sub(f))).min(all) / 1000) as i64)
    }
}

struct Watch {
    dir: String,
    id: i64,
    name: String,
}

/// What the icon by the clock may call a running game; None leaves it out.
fn shown_name(name: &str, mut all: Vec<Game>, s: &Settings) -> Option<String> {
    for g in &mut all { g.hidden |= s.hidden_dirs.iter().any(|d| is_inside(&g.key, &norm_path(d))) }
    if !crate::library::secret_names(&all).contains(&name.to_lowercase()) { return Some(name.into()) }
    s.show_hidden.then(|| "Hidden game".into())
}

/// Hidden by its own eye or by the eye of a folder around it. Asked at the moment itself, because
/// an eye can be closed while the game runs. When in doubt: hidden.
fn hides(db: &Db, s: &crate::config::Settings, g: &Watch) -> bool {
    s.hides(&g.dir) || db.games().map_or(true, |v| v.iter().find(|x| x.id == g.id).is_none_or(|x| x.hidden))
}

/// The process that records the game; it listens to what is written to it.
struct Clip { child: std::process::Child, always: bool, game: i64 }

struct Tracker {
    db: Db,
    hwnd: HWND,
    games: Vec<Watch>,
    active: Vec<Active>,
    pending: Option<(i64, u64)>,
    began: u64,
    /// The keys for screenshots and clips that Windows gave us.
    keys: [bool; 3],
    /// The settings they were asked for with, while a game runs.
    clips: Option<crate::config::Clips>,
    clip: Option<Clip>,
    /// How often it went away on its own since the game began.
    gave_up: u32,
    tx: Sender<(i64, Vec<(u64, String)>)>,
    rx: Receiver<(i64, Vec<(u64, String)>)>,
}

thread_local!(static T: RefCell<Option<Tracker>> = const { RefCell::new(None) });

/// Awake time in ms: hours the PC spent asleep are not counted as play.
fn awake_ms() -> u64 {
    let mut t = 0u64;
    unsafe { QueryUnbiasedInterruptTime(&mut t) };
    t / 10_000
}

pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut n);
        CloseHandle(h);
        (ok != 0).then(|| String::from_utf16_lossy(&b[..n as usize]))
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: i32, data: *mut core::ffi::c_void, len: u32, got: *mut u32) -> i32;
}
/// The same without opening the process, for games whose anti-cheat does not allow that.
fn guarded_path(pid: u32) -> Option<String> {
    #[repr(C)]
    struct Ask { pid: usize, len: u16, max: u16, text: *mut u16 }
    let mut b = [0u16; 1024];
    let mut a = Ask { pid: pid as usize, len: 0, max: 2048, text: b.as_mut_ptr() };
    // 88: SystemProcessIdInformation
    if unsafe { NtQuerySystemInformation(88, (&raw mut a).cast(), size_of::<Ask>() as u32, std::ptr::null_mut()) } < 0 { return None }
    let p = String::from_utf16_lossy(&b[..(a.len as usize / 2).min(1024)]);
    // "\\Device\\HarddiskVolume3\\Games\\..." -> "H:\\Games\\..."
    (b'A'..=b'Z').find_map(|c| {
        let mut d = [0u16; 512];
        let n = unsafe { windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW(wide(&format!("{}:", c as char)).as_ptr(), d.as_mut_ptr(), 512) };
        let dev = String::from_utf16_lossy(&d[..d.iter().position(|x| *x == 0).unwrap_or(0)]);
        let rest = (n > 0 && !dev.is_empty()).then(|| p.strip_prefix(&dev)).flatten()?;
        rest.starts_with('\\').then(|| format!("{}:{rest}", c as char))
    })
}

fn pids() -> Vec<u32> {
    let mut v = vec![];
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return v;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(s, &mut e);
        while ok != 0 {
            v.push(e.th32ProcessID);
            ok = Process32NextW(s, &mut e);
        }
        CloseHandle(s);
    }
    v
}

pub fn processes() -> Vec<(u32, String)> {
    pids().into_iter().filter_map(|p| process_path(p).map(|x| (p, x))).collect()
}

/// How long ago (ms) a process started.
fn age_ms(pid: u32) -> Option<u64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let [a, b, c, d] = &mut t;
        let ok = GetProcessTimes(h, a, b, c, d);
        CloseHandle(h);
        let mut n: FILETIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut n);
        let v = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        (ok != 0).then(|| v(&n).saturating_sub(v(&t[0])) / 10_000)
    }
}

impl Tracker {
    fn load_games(&mut self) {
        let mut old: Vec<i64> = self.active.iter().map(|a| self.games[a.game].id).collect();
        let mut g: Vec<Watch> = self.db.games().unwrap_or_default().into_iter().filter(|g| g.installed && crate::library::counts(g))
            .map(|g| Watch { dir: g.key, id: g.id, name: g.name }).collect();
        // Games being played right now stay known even if a refresh just dropped them.
        for w in self.games.drain(..) {
            if old.contains(&w.id) && !g.iter().any(|x| x.id == w.id) {
                g.push(w);
            }
        }
        for (a, id) in self.active.iter_mut().zip(old.drain(..)) {
            a.game = g.iter().position(|x| x.id == id).unwrap_or(0);
        }
        self.games = g;
    }

    fn game_of(&self, path: &str) -> Option<usize> {
        let p = norm_path(path);
        if is_helper_exe(&Path::new(&p).file_stem()?.to_string_lossy()) {
            return None;
        }
        self.games.iter().enumerate().filter(|(_, g)| is_inside(&p, &g.dir)).max_by_key(|(_, g)| g.dir.len()).map(|x| x.0)
    }

    fn seen(&mut self, pid: u32) {
        if pid == 0 || self.active.iter().any(|a| a.procs.iter().any(|p| p.pid == pid)) {
            return;
        }
        let Some(path) = process_path(pid).or_else(|| guarded_path(pid)) else { return };
        let Some(gi) = self.game_of(&path) else { return };
        let id = self.games[gi].id;
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        let p = Proc { pid, handle };
        if let Some(a) = self.active.iter_mut().find(|a| a.game == gi) {
            a.procs.push(p);
            a.ended_at = None;
        } else {
            let now_ms = awake_ms();
            let age = age_ms(pid).unwrap_or(u64::MAX);
            let clicked = self.pending.take_if(|(g, t)| *g == id && now_ms.saturating_sub(*t) < 900_000).map(|x| x.1);
            // Started before GameHub was watching: the start-up time cannot be known.
            let started = (age < 600_000 && now_ms.saturating_sub(age) >= self.began).then(|| now_ms.saturating_sub(age));
            let t0 = clicked.or(started).unwrap_or(now_ms);
            // The recorder was restarted, by an update for example, while the game stayed open.
            let same = if clicked.is_none() && started.is_none() && age != u64::MAX { self.db.unbroken_session(id, now() - (age / 1000) as i64) } else { None };
            if let Some(s) = same {
                let front_ms = s.front.unwrap_or(0).max(0) as u64 * 1000;
                diary(&format!("still playing {}: carries on from {}s", self.games[gi].name, s.secs));
                self.begin(Active { game: gi, session: s.id, t0: now_ms.saturating_sub(s.secs.max(0) as u64 * 1000), procs: vec![p], launch_from: None, launch_ms: s.launch_ms, ended_at: None, front_ms, front_from: (front_pid() == pid).then_some(now_ms), away_from: now_ms, away: s.away.iter().map(|(a, b)| (*a as u64 * 1000, *b as u64 * 1000)).collect() }, handle);
                return;
            }
            let back = ((now_ms - t0.min(now_ms)) / 1000) as i64;
            let Ok(session) = self.db.start_session(id, now() - back) else {
                unsafe { if !handle.is_null() { CloseHandle(handle); } }
                return;
            };
            self.begin(Active { game: gi, session, t0, procs: vec![p], launch_from: clicked.or(started), launch_ms: None, ended_at: None, front_ms: 0, front_from: (front_pid() == pid).then_some(t0), away_from: t0, away: vec![] }, handle);
            return;
        }
        self.look_after(handle);
    }

    fn begin(&mut self, a: Active, handle: HANDLE) {
        self.active.push(a);
        unsafe {
            SetTimer(self.hwnd, T_SAVE, 300_000, None);
            SetTimer(self.hwnd, T_FRONT, 5_000, None);
            if !crate::config::Settings::load().steam_key.is_empty() {
                SetTimer(self.hwnd, T_FRIENDS, (FRIEND_MINUTES * 60_000.0) as u32, None);
            }
        }
        self.tip();
        self.look_after(handle);
        self.gave_up = 0;
        self.set_keys();
        nudge();
    }

    /// The keys belong to GameHub only while a game runs.
    fn set_keys(&mut self) {
        let c = crate::config::Settings::load().clips;
        let on = c.on && !self.active.is_empty();
        let new = on.then(|| c.clone());
        if new == self.clips { return }
        self.clips = new;
        for (i, k) in [&c.shot, &c.rec, &c.save].into_iter().enumerate() {
            unsafe {
                if self.keys[i] { UnregisterHotKey(self.hwnd, i as i32 + 1); }
                self.keys[i] = on && crate::clip::key(k).is_some_and(|(held, key)| RegisterHotKey(self.hwnd, i as i32 + 1, held | MOD_NOREPEAT, key) != 0);
            }
            if on && !self.keys[i] { diary(&format!("PROBLEM: another program already uses {k}")) }
        }
        // Always recording works differently now. Or all of it is off: a recording ends too, as no key could end it.
        if !on || self.clip.as_ref().is_some_and(|x| x.always) { self.end_clip() }
    }

    /// The window of the game that is in front, or else the largest one of a running game.
    fn game_window(&self) -> Option<(HWND, usize)> {
        unsafe extern "system" fn each(w: HWND, l: LPARAM) -> i32 {
            unsafe { if IsWindowVisible(w) != 0 { (*(l as *mut Vec<HWND>)).push(w) } }
            1
        }
        let mut v: Vec<HWND> = vec![];
        unsafe { EnumWindows(Some(each), &raw mut v as LPARAM) };
        let front = unsafe { GetForegroundWindow() };
        v.into_iter().filter_map(|w| unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            let a = self.active.iter().find(|a| a.procs.iter().any(|p| p.pid == pid))?;
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(w, &mut r);
            let size = (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64;
            (size >= 320 * 200).then_some((w, a.game, w == front, size))
        }).max_by_key(|x| (x.2, x.3)).map(|x| (x.0, x.1))
    }

    fn clip_dir(&self, g: &Watch) -> std::path::PathBuf {
        let s = crate::config::Settings::load();
        crate::clip::folder(&s.clips, &g.name, hides(&self.db, &s, g))
    }
    fn start_clip(&mut self, how: &str) {
        let Some((w, g)) = self.game_window() else { return };
        let g = &self.games[g];
        let (dir, id) = (self.clip_dir(g), g.id);
        let Ok(exe) = std::env::current_exe() else { return };
        let mut c = std::process::Command::new(exe);
        if how == "shot" { c.arg("--shot").arg((w as isize).to_string()).arg(&dir); } else { c.arg("--clip").arg((w as isize).to_string()).arg(&dir).arg(how).stdin(std::process::Stdio::piped()); }
        match c.spawn() {
            Ok(child) if how != "shot" => self.clip = Some(Clip { child, always: how == "keep", game: id }),
            Ok(_) => {}
            Err(e) => diary(&format!("PROBLEM: clip: {e}")),
        }
    }
    /// Its input ends, so it finishes what it is writing and goes.
    fn end_clip(&mut self) { self.clip = None }
    fn clip_runs(&mut self) -> bool {
        if self.clip.as_mut().is_some_and(|c| !matches!(c.child.try_wait(), Ok(None))) { if self.clip.take().is_some_and(|c| c.always) { self.gave_up += 1 } }
        self.clip.is_some()
    }
    fn tell_clip(&mut self, what: &str) {
        use std::io::Write;
        // The folder goes along each time: the game may have been hidden since the process started.
        let Some(dir) = self.clip.as_ref().and_then(|c| self.games.iter().find(|g| g.id == c.game)).map(|g| self.clip_dir(g)) else { return };
        if let Some(i) = self.clip.as_mut().and_then(|c| c.child.stdin.as_mut()) { let _ = writeln!(i, "{what}\t{}", dir.display()); }
    }
    fn pressed(&mut self, k: usize) {
        match k {
            1 => self.start_clip("shot"),
            2 => if self.clip_runs() { self.tell_clip("rec") } else { self.start_clip("rec") },
            3 => if self.clip_runs() { self.tell_clip("save") } else { crate::clip::refuse() },
            _ => {}
        }
    }
    /// Keeps the last seconds in memory, if the user wants that, as soon as the game has a window.
    fn keep_clip(&mut self) {
        if self.clip_runs() || self.gave_up > 3 || self.active.iter().all(|a| a.front_from.is_none()) { return }
        let c = crate::config::Settings::load().clips;
        if c.on && c.always { self.start_clip("keep") }
    }

    fn look_after(&mut self, handle: HANDLE) {
        unsafe {
            if self.active.iter().any(|a| a.launch_from.is_some() && a.launch_ms.is_none()) {
                SetTimer(self.hwnd, T_WINDOW, 250, None);
            }
            if handle.is_null() {
                SetTimer(self.hwnd, T_ALIVE, 15_000, None);
            }
        }
        self.check_window();
    }

    /// Another window came to the front: start or stop the "in front" clock of each game.
    fn focus(&mut self, pid: u32) -> bool {
        let t = awake_ms();
        let mut changed = false;
        for a in &mut self.active {
            let on = a.procs.iter().any(|p| p.pid == pid);
            match a.front_from {
                None if on => {
                    changed = true;
                    a.front_from = Some(t);
                    a.away.push((a.away_from.saturating_sub(a.t0), t.saturating_sub(a.t0)));
                }
                Some(f) if !on => {
                    a.front_ms += t.saturating_sub(f);
                    a.front_from = None;
                    a.away_from = t;
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    /// Windows does not announce every change of window, and one missed change would count
    /// hours of play as background. So while a game runs, look now and then.
    fn look(&mut self) {
        let pid = front_pid();
        if pid == 0 { return }
        self.seen(pid);
        self.keep_clip();
        if self.focus(pid) { diary("a change of window was not announced, the regular look found it") }
    }

    /// Start-up is over once the game shows a real window (not a small splash picture).
    fn check_window(&mut self) {
        let now_ms = awake_ms();
        unsafe {
            let w = GetForegroundWindow();
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(w, &mut r);
            let big = IsWindowVisible(w) != 0 && r.right - r.left >= 640 && r.bottom - r.top >= 400;
            for a in &mut self.active {
                let Some(f) = a.launch_from.filter(|_| a.launch_ms.is_none()) else { continue };
                if big && a.procs.iter().any(|p| p.pid == pid) {
                    a.launch_ms = Some(now_ms.saturating_sub(f) as i64);
                    let _ = self.db.update_session(a.session, ((now_ms - a.t0) / 1000) as i64, a.launch_ms, a.front_secs(now_ms));
                } else if now_ms.saturating_sub(f) > 600_000 {
                    a.launch_from = None;
                }
            }
            if !self.active.iter().any(|a| a.launch_from.is_some() && a.launch_ms.is_none()) {
                KillTimer(self.hwnd, T_WINDOW);
            }
        }
    }

    fn drop_dead(&mut self) {
        let live = if self.active.iter().any(|a| a.procs.iter().any(|p| p.handle.is_null())) { Some(pids()) } else { None };
        let mut check = vec![];
        let t = awake_ms();
        for a in &mut self.active {
            let had = !a.procs.is_empty();
            a.procs.retain(|p| {
                let dead = if p.handle.is_null() { !live.as_ref().is_some_and(|l| l.contains(&p.pid)) } else { unsafe { WaitForSingleObject(p.handle, 0) == WAIT_OBJECT_0 } };
                if dead && !p.handle.is_null() {
                    unsafe { CloseHandle(p.handle) };
                }
                !dead
            });
            if had && a.procs.is_empty() {
                a.ended_at = Some(t);
                check.push(a.game);
            }
        }
        if !check.is_empty() {
            // A launcher may have handed over to the real game: look once, then allow 20 seconds.
            self.adopt(&check);
            self.save();
            nudge();
            unsafe { SetTimer(self.hwnd, T_GRACE, 20_000, None) };
        }
        if !self.active.iter().any(|a| a.procs.iter().any(|p| p.handle.is_null())) {
            unsafe { KillTimer(self.hwnd, T_ALIVE) };
        }
    }

    fn adopt(&mut self, games: &[usize]) {
        for (pid, path) in processes() {
            if self.game_of(&path).is_some_and(|g| games.contains(&g)) {
                self.seen(pid);
            }
        }
    }

    fn finish(&mut self, all: bool) {
        let t = awake_ms();
        let mut i = 0;
        let mut ended = false;
        while i < self.active.len() {
            let a = &self.active[i];
            if !all && a.ended_at.is_none_or(|e| t.saturating_sub(e) < 19_000) {
                i += 1;
                continue;
            }
            let a = self.active.remove(i);
            let secs = (a.ended_at.unwrap_or(t).saturating_sub(a.t0) / 1000) as i64;
            diary(&format!("played {}: {secs}s, {} in front, start took {}{}", self.games[a.game].name, a.front_secs(t).map_or("?".into(), |s| format!("{s}s")), a.launch_ms.map_or("?".into(), fmt_ms), if secs < 15 { " (too short, not kept)" } else { "" }));
            // A few seconds is a failed start, not a session.
            let _ = if secs < 15 { self.db.delete_session(a.session) } else { self.db.update_session(a.session, secs, a.launch_ms, a.front_secs(t)) };
            if secs >= 15 { let _ = self.db.set_away(a.session, &a.gaps(t)); }
            for p in a.procs {
                if !p.handle.is_null() {
                    unsafe { CloseHandle(p.handle) };
                }
            }
            ended = true;
        }
        if ended {
            crate::steam::match_coplay(&self.db);
            self.tip();
            nudge();
        }
        if self.active.is_empty() {
            self.end_clip();
            self.set_keys();
            for t in [T_WINDOW, T_ALIVE, T_SAVE, T_FRIENDS, T_FRONT] {
                unsafe { KillTimer(self.hwnd, t) };
            }
        }
        if !self.active.iter().any(|a| a.ended_at.is_some()) {
            unsafe { KillTimer(self.hwnd, T_GRACE) };
        }
    }

    fn save(&self) {
        let t = awake_ms();
        for a in &self.active {
            let _ = self.db.update_session(a.session, (a.ended_at.unwrap_or(t).saturating_sub(a.t0) / 1000) as i64, a.launch_ms, a.front_secs(t));
            let _ = self.db.set_away(a.session, &a.gaps(t));
        }
    }

    fn ask_steam(&self) {
        let Some(a) = self.active.iter().rev().find(|a| a.ended_at.is_none()) else { return };
        let Some(key) = unprotect(&crate::config::Settings::load().steam_key) else { return };
        let (tx, s, h) = (self.tx.clone(), a.session, self.hwnd as isize);
        std::thread::spawn(move || {
            let Some(me) = crate::steam::my_id() else { return };
            if let Ok(v) = crate::steam::together_now(&key, me, &crate::steam::friends()) {
                if tx.send((s, v)).is_ok() {
                    unsafe { PostMessageW(h as HWND, MSG_FRIENDS, 0, 0) };
                }
            }
        });
    }

    fn tip(&self) {
        let t = match self.active.iter().rev().find(|a| a.ended_at.is_none()) {
            // Asked anew each time, because a game can be hidden while it runs. Without an answer it stays unnamed.
            Some(a) => match self.db.games().ok().and_then(|v| shown_name(&self.games[a.game].name, v, &Settings::load())) {
                Some(n) => format!("GameHub: playing {n}"),
                None => "GameHub".into(),
            },
            None => "GameHub".into(),
        };
        icon(self.hwnd, NIM_MODIFY, &t);
    }
}

fn icon(hwnd: HWND, what: u32, tip: &str) {
    unsafe {
        let mut d: NOTIFYICONDATAW = std::mem::zeroed();
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = MSG_TRAY;
        d.hIcon = app_icon();
        for (a, b) in d.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
            *a = b;
        }
        Shell_NotifyIconW(what, &d);
    }
}

/// The app's picture at the wanted size.
pub fn app_icon_rgba(n: usize) -> Vec<u8> {
    let i = image::load_from_memory(include_bytes!("../assets/icon-64.png")).map(|i| i.into_rgba8()).unwrap_or_default();
    image::imageops::resize(&i, n as u32, n as u32, image::imageops::FilterType::Lanczos3).into_raw()
}

fn app_icon() -> HICON {
    thread_local!(static I: HICON = unsafe {
        let n = 32usize;
        let px = app_icon_rgba(n);
        let bgra: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        let and = vec![0u8; n * n / 8];
        CreateIcon(GetModuleHandleW(std::ptr::null()), n as i32, n as i32, 1, 32, and.as_ptr(), bgra.as_ptr())
    });
    I.with(|i| *i)
}

fn with<R>(f: impl FnOnce(&mut Tracker) -> R) -> Option<R> {
    // try_borrow: Windows can deliver a message while another one is being handled.
    T.with(|t| t.try_borrow_mut().ok().and_then(|mut t| t.as_mut().map(f)))
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, w: HWND, _: i32, _: i32, _: u32, _: u32) {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, &mut pid) };
    with(|t| {
        t.seen(pid);
        // The news can be old by the time it gets here: what counts is who is in front now.
        let front = front_pid();
        if front != 0 && front != pid { t.seen(front) }
        t.focus(if front == 0 { pid } else { front });
    });
}

fn front_pid() -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid
}

unsafe extern "system" fn enum_window(w: HWND, _: LPARAM) -> i32 {
    unsafe {
        if IsWindowVisible(w) != 0 {
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            with(|t| t.seen(pid));
        }
    }
    1
}

pub fn open_ui() {
    if let Ok(e) = std::env::current_exe() {
        let _ = std::process::Command::new(e).spawn();
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            MSG_TRAY => match l as u32 {
                WM_LBUTTONUP => open_ui(),
                WM_RBUTTONUP => {
                    let menu = CreatePopupMenu();
                    AppendMenuW(menu, MF_STRING, 1, wide("Open GameHub").as_ptr());
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                    AppendMenuW(menu, MF_STRING, 2, wide("Quit (stops recording play time)").as_ptr());
                    let mut p: POINT = std::mem::zeroed();
                    GetCursorPos(&mut p);
                    SetForegroundWindow(h);
                    let c = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, 0, h, std::ptr::null());
                    DestroyMenu(menu);
                    match c {
                        1 => open_ui(),
                        2 => PostQuitMessage(0),
                        _ => {}
                    }
                }
                _ => {}
            },
            MSG_RELOAD => { with(|t| { t.load_games(); t.set_keys(); t.tip() }); }
            WM_HOTKEY => { with(|t| t.pressed(w)); }
            MSG_LAUNCH => { with(|t| t.pending = Some((l as i64, awake_ms()))); }
            MSG_FRIENDS => {
                with(|t| while let Ok((s, v)) = t.rx.try_recv() {
                    for (id, n) in v {
                        let _ = t.db.add_mate(s, &id.to_string(), &n, Some(FRIEND_MINUTES));
                    }
                });
            }
            MSG_QUIT => PostQuitMessage(0),
            MSG_NOW => return with(|t| {
                if w == 1 { t.save() }
                t.active.iter().rev().find(|a| a.ended_at.is_none()).map_or(0, |a| ((t.games[a.game].id << 32) | (awake_ms().saturating_sub(a.t0) / 1000) as i64) as LRESULT)
            }).unwrap_or(-1),
            WM_TIMER => {
                with(|t| match w {
                    T_WINDOW => t.check_window(),
                    T_ALIVE => t.drop_dead(),
                    T_SAVE => t.save(),
                    T_FRONT => t.look(),
                    T_FRIENDS => t.ask_steam(),
                    T_GRACE => {
                        let g: Vec<usize> = t.active.iter().filter(|a| a.ended_at.is_some()).map(|a| a.game).collect();
                        t.adopt(&g);
                        t.finish(false);
                    }
                    _ => {}
                });
            }
            WM_ENDSESSION if w != 0 => { with(|t| t.finish(true)); }
            m if m == taskbar_created() => icon(h, NIM_ADD, "GameHub"), // Explorer restarted
            _ => return DefWindowProcW(h, m, w, l),
        }
        0
    }
}

fn taskbar_created() -> u32 {
    thread_local!(static M: u32 = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) });
    M.with(|m| *m)
}

pub fn window() -> HWND {
    unsafe { FindWindowW(wide(&class()).as_ptr(), std::ptr::null()) }
}

/// Test copies use their own name so they never talk to the real one.
fn class() -> String {
    match std::env::var("GAMEHUB_DATA") {
        Ok(d) => format!("{CLASS}-{}", norm(&d)).chars().take(200).collect(),
        _ => CLASS.into(),
    }
}

/// The game being played and its seconds so far; `save` writes them down first.
/// The outer None means the recorder was busy: ask again later.
pub fn playing(save: bool) -> Option<Option<(i64, i64)>> {
    let w = window();
    if w.is_null() { return Some(None) }
    let mut r = 0usize;
    let ok = unsafe { SendMessageTimeoutW(w, MSG_NOW, save as WPARAM, 0, SMTO_ABORTIFHUNG, 60, &mut r) };
    let r = r as i64;
    if ok == 0 || r < 0 { return None }
    Some((r > 0).then_some((r >> 32, r & 0xffff_ffff)))
}
/// Asks GameHub's window, if it is open, to draw itself once.
fn nudge() {
    let (c, n) = (wide("Window Class"), wide("GameHub"));
    let mut w = std::ptr::null_mut();
    unsafe {
        loop {
            w = FindWindowExW(std::ptr::null_mut(), w, c.as_ptr(), n.as_ptr());
            if w.is_null() { break }
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(w, std::ptr::null(), 0);
        }
    }
}
/// True when the window in front hides all of `r` (screen pixels). The desktop does not count.
pub fn covered(r: [f32; 4]) -> bool {
    unsafe {
        let w = GetForegroundWindow();
        let mut c = [0u16; 32];
        let n = GetClassNameW(w, c.as_mut_ptr(), 32).max(0) as usize;
        let mut q: RECT = std::mem::zeroed();
        !w.is_null() && !matches!(String::from_utf16_lossy(&c[..n]).as_str(), "WorkerW" | "Progman") && GetWindowRect(w, &mut q) != 0
            && q.left as f32 <= r[0] + 8.0 && q.top as f32 <= r[1] + 8.0 && q.right as f32 >= r[2] - 8.0 && q.bottom as f32 >= r[3] - 8.0
    }
}

pub fn reload() {
    unsafe { PostMessageW(window(), MSG_RELOAD, 0, 0) };
}
pub fn launching(id: i64) {
    unsafe { PostMessageW(window(), MSG_LAUNCH, 0, id as LPARAM) };
}
pub fn quit() {
    unsafe { PostMessageW(window(), MSG_QUIT, 0, 0) };
}
/// Quits only a helper that runs from this program's own folder, never another copy's.
pub fn quit_own() {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window(), &mut pid) };
    let own = norm(&crate::config::app_dir().to_string_lossy());
    if process_path(pid).is_some_and(|p| Path::new(&p).parent().is_some_and(|d| norm(&d.to_string_lossy()) == own)) { quit() }
}
/// Starts the tray helper. After an update the old helper is replaced by the new one.
pub fn ensure() {
    let v = crate::config::data_dir().join("tray-version.txt");
    if !window().is_null() && std::fs::read_to_string(&v).unwrap_or_default() != env!("CARGO_PKG_VERSION") {
        quit();
        for _ in 0..40 {
            if window().is_null() { break }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Its process needs a moment to let go of the "only one" lock.
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    // Left by an update; Windows refuses while it still runs.
    let _ = std::fs::remove_file(crate::config::app_dir().join("GameHub.old.exe"));
    if window().is_null() {
        if let Ok(e) = std::env::current_exe() {
            let _ = std::process::Command::new(e).arg("--tray").spawn();
        }
    }
}

pub fn run_tray() -> Result<(), String> {
    unsafe {
        let m = CreateMutexW(std::ptr::null(), 0, wide(&format!("Local\\{}", class())).as_ptr());
        if m.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let inst = GetModuleHandleW(std::ptr::null());
        let name = wide(&class());
        let mut c: WNDCLASSW = std::mem::zeroed();
        c.lpfnWndProc = Some(wndproc);
        c.hInstance = inst;
        c.lpszClassName = name.as_ptr();
        RegisterClassW(&c);
        let h = CreateWindowExW(0, name.as_ptr(), name.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
        if h.is_null() {
            return Err("Could not create the tray icon.".into());
        }
        icon(h, NIM_ADD, "GameHub");
        diary(concat!("clock-side icon started, version ", env!("CARGO_PKG_VERSION")));
        let _ = std::fs::write(crate::config::data_dir().join("tray-version.txt"), env!("CARGO_PKG_VERSION"));
        std::thread::spawn(crate::shortcut::refresh);
        let (tx, rx) = channel();
        let mut t = Tracker { db: Db::open()?, hwnd: h, games: vec![], active: vec![], pending: None, began: awake_ms(), keys: [false; 3], clips: None, clip: None, gave_up: 0, tx, rx };
        t.load_games();
        crate::steam::match_coplay(&t.db);
        T.with(|x| *x.borrow_mut() = Some(t));
        EnumWindows(Some(enum_window), 0);
        let hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        // Give memory used while starting back to Windows.
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        'run: loop {
            let hs: Vec<HANDLE> = with(|t| t.active.iter().flat_map(|a| a.procs.iter().map(|p| p.handle)).filter(|h| !h.is_null()).take(60).collect()).unwrap_or_default();
            // Sleeps until Windows has something to say or a game closes.
            let r = MsgWaitForMultipleObjects(hs.len() as u32, if hs.is_empty() { std::ptr::null() } else { hs.as_ptr() }, 0, INFINITE, QS_ALLINPUT);
            if r < WAIT_OBJECT_0 + hs.len() as u32 {
                with(|t| t.drop_dead());
            }
            let mut m: MSG = std::mem::zeroed();
            while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if m.message == WM_QUIT {
                    break 'run;
                }
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        UnhookWinEvent(hook);
        with(|t| t.finish(true));
        icon(h, NIM_DELETE, "");
    }
    Ok(())
}

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// (the icon starts with Windows, the window opens too)
pub fn autostart() -> (bool, bool) {
    let v = crate::library::hive("HKCU").open_subkey(RUN).and_then(|k| k.get_value::<String, _>("GameHub")).ok();
    (v.is_some(), v.is_some_and(|v| !v.contains("--tray")))
}
/// Entries from before 0.6.6 don't say that Windows is the one opening the window.
pub fn renew_autostart() {
    let v = crate::library::hive("HKCU").open_subkey(RUN).and_then(|k| k.get_value::<String, _>("GameHub")).unwrap_or_default();
    if std::env::current_exe().is_ok_and(|e| v == format!("\"{}\"", e.display())) { let _ = set_autostart(true, true); }
}
pub fn set_autostart(on: bool, window: bool) -> Result<(), String> {
    let k = crate::library::hive("HKCU").open_subkey_with_flags(RUN, winreg::enums::KEY_SET_VALUE).map_err(|e| e.to_string())?;
    if on {
        let e = std::env::current_exe().map_err(|e| e.to_string())?;
        // Opening the window also starts the icon.
        k.set_value("GameHub", &format!("\"{}\"{}", e.display(), if window { " --startup" } else { " --tray" })).map_err(|e| e.to_string())
    } else {
        k.delete_value("GameHub").map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_programs_without_opening_them() {
        let me = std::process::id();
        assert_eq!(norm_path(&guarded_path(me).unwrap()), norm_path(&process_path(me).unwrap()));
        assert_eq!(guarded_path(u32::MAX - 3), None);
    }
    #[test]
    fn the_icon_keeps_hidden_games_to_itself() {
        let game = |name: &str, key: &str, hidden| Game { name: name.into(), key: key.into(), hidden, installed: true, ..Default::default() };
        let all = || vec![game("Open Meadow", "d:\\games\\open meadow", false), game("Quiet Cellar", "d:\\games\\quiet cellar", true), game("Far Attic", "e:\\attic\\far attic", false)];
        let mut s = Settings { hidden_dirs: vec!["E:\\Attic\\".into()], ..Default::default() };
        let name = |n: &str, s: &Settings| shown_name(n, all(), s);
        assert_eq!(name("Open Meadow", &s).as_deref(), Some("Open Meadow"));
        assert_eq!(name("Quiet Cellar", &s).as_deref(), Some("Hidden game"));
        assert_eq!(name("Far Attic", &s).as_deref(), Some("Hidden game"), "the folder's eye");
        s.show_hidden = false;
        assert_eq!(name("Open Meadow", &s).as_deref(), Some("Open Meadow"));
        assert_eq!((name("Quiet Cellar", &s), name("Far Attic", &s)), (None, None));
    }
    #[test]
    fn captures_know_every_way_to_hide_a_game() {
        let mut db = Db::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let open = crate::config::Settings::default();
        let shut = |d: &str| crate::config::Settings { hidden_dirs: vec![d.into()], ..Default::default() };
        let mut w = Watch { dir: "d:\\games\\secret".into(), id: -1, name: "Secret".into() };
        assert!(hides(&db, &open, &w), "an unknown game stays unnamed");
        db.store_scan(&[crate::db::Game { key: w.dir.clone(), name: w.name.clone(), ..Default::default() }]).unwrap();
        w.id = db.games().unwrap()[0].id;
        assert!(!hides(&db, &open, &w));
        assert!(hides(&db, &shut("D:\\Games\\"), &w), "the folder's eye");
        assert!(!hides(&db, &shut("D:\\Game"), &w), "another folder");
        db.set_hidden(w.id, true).unwrap();
        assert!(hides(&db, &open, &w), "its own eye, closed while it runs");
    }
    #[test]
    fn notices_a_change_nobody_announced() {
        let front = front_pid();
        if front == 0 { return } // nobody signed in at the screen
        let (tx, rx) = channel();
        let t0 = awake_ms();
        let game = |pid, front_from| Active { game: 0, session: 1, t0, procs: vec![Proc { pid, handle: std::ptr::null_mut() }], launch_from: None, launch_ms: None, ended_at: None, front_ms: 0, front_from, away_from: t0, away: vec![] };
        let db = Db::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let mut t = Tracker { db, hwnd: std::ptr::null_mut(), games: vec![], active: vec![game(front, None), game(u32::MAX - 3, Some(t0))], pending: None, began: t0, keys: [false; 3], clips: None, clip: None, gave_up: 0, tx, rx };
        t.look();
        if front_pid() != front { return } // somebody switched windows meanwhile
        assert!(t.active[0].front_from.is_some(), "back in front");
        assert!(t.active[1].front_from.is_none(), "no longer in front");
    }
    #[test]
    fn background_time_is_kept_apart() {
        let nap = || std::thread::sleep(std::time::Duration::from_millis(600));
        let (tx, rx) = channel();
        let t0 = awake_ms();
        let a = Active { game: 0, session: 1, t0, procs: vec![Proc { pid: 7, handle: std::ptr::null_mut() }], launch_from: None, launch_ms: None, ended_at: None, front_ms: 0, front_from: None, away_from: t0, away: vec![] };
        let db = Db::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let mut t = Tracker { db, hwnd: std::ptr::null_mut(), games: vec![], active: vec![a], pending: None, began: t0, keys: [false; 3], clips: None, clip: None, gave_up: 0, tx, rx };
        t.focus(7);
        nap();
        t.focus(9); // another program comes to the front
        nap();
        t.focus(7);
        nap();
        t.focus(7); // the same game again changes nothing
        let now = awake_ms();
        let a = &t.active[0];
        let front = a.front_ms + now - a.front_from.unwrap();
        assert!((1150..1500).contains(&front), "{front}");
        assert_eq!(a.front_secs(now), Some(1));
        assert!(now - t0 >= 1750);
        assert!(a.gaps(now).is_empty(), "short looks elsewhere");
        // A slow start, half a minute in another window, and closed while in the background.
        let t0 = 5000;
        let mut b = Active { game: 0, session: 1, t0, procs: vec![], launch_from: None, launch_ms: Some(9000), ended_at: None, front_ms: 0, front_from: None, away_from: t0 + 200_000, away: vec![(0, 9500), (60_000, 90_000), (95_000, 97_000)] };
        assert_eq!(b.gaps(t0 + 260_000), [(60, 90), (200, 260)]);
        b.ended_at = Some(t0 + 230_000);
        assert_eq!(b.gaps(t0 + 260_000), [(60, 90), (200, 230)]);
        b.front_from = Some(t0);
        assert_eq!(b.gaps(t0 + 260_000), [(60, 90)]);
    }
}
