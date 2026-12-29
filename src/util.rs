//! Small helpers shared by every part of the app.
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::System::Time::*;
use windows_sys::Win32::UI::Shell::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Letters and digits only, lower case: "R.E.P.O." and "REPO" become equal.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Lower-case path with backslashes and no trailing slash, for comparing.
pub fn norm_path(p: &str) -> String {
    let mut s = p.trim().trim_matches('"').replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

pub fn np(p: &Path) -> String {
    norm_path(&p.to_string_lossy())
}

/// True when `child` is `parent` or lies below it. Both must be normalised.
pub fn is_inside(child: &str, parent: &str) -> bool {
    !parent.is_empty()
        && child.starts_with(parent)
        && (child.len() == parent.len()
            || parent.ends_with('\\')
            || child.as_bytes().get(parent.len()) == Some(&b'\\'))
}

/// Turns a download-style folder name into a readable game name.
pub fn clean_name(folder: &str) -> String {
    let mut s = folder.trim().to_string();
    if !s.contains(' ') && s.contains('.') {
        // "R.E.P.O" style names keep their dots; "Fallen.Aces.v0.9" does not.
        if s.split('.').any(|p| p.len() > 2) {
            s = s.replace('.', " ").replace('_', " ");
        }
    } else if !s.contains(' ') {
        s = s.replace('_', " ");
    }
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let l = w.to_lowercase();
        let l = l.trim_matches(|c| c == '(' || c == '[' || c == ')' || c == ']');
        let version = l.len() > 1
            && l.starts_with('v')
            && l[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
        if i > 0 && (version || matches!(l, "build" | "repack" | "setup" | "installer") || w.starts_with('[')) {
            break;
        }
        out.push(w);
    }
    let r = out.join(" ").trim_end_matches(['-', ' ', '_']).to_string();
    if r.is_empty() { folder.to_string() } else { r }
}

/// A name that is safe to use for a folder.
pub fn safe_name(s: &str) -> String {
    let r: String = s
        .chars()
        .map(|c| if c < ' ' || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let r = r.trim_matches([' ', '.']).to_string();
    let stem = r.split('.').next().unwrap_or("").to_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if r.is_empty() { "Unnamed".into() } else if reserved { format!("_{r}") } else { r }
}

pub struct Known {
    pub home: PathBuf,
    pub roaming: PathBuf,
    pub local: PathBuf,
    pub local_low: PathBuf,
    pub documents: PathBuf,
    pub saved_games: PathBuf,
    pub desktop: PathBuf,
    pub public: PathBuf,
    pub public_documents: PathBuf,
    pub public_desktop: PathBuf,
    pub program_data: PathBuf,
    pub program_files: PathBuf,
    pub program_files_x86: PathBuf,
    pub windows: PathBuf,
    pub start_menu: PathBuf,
    pub common_start_menu: PathBuf,
}

fn known_folder(id: &windows_sys::core::GUID, fallback: PathBuf) -> PathBuf {
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p);
        let r = if hr >= 0 && !p.is_null() { PathBuf::from(from_wide_ptr(p)) } else { fallback };
        windows_sys::Win32::System::Com::CoTaskMemFree(p as *const c_void);
        r
    }
}

/// # Safety
/// `p` must point to a NUL-terminated UTF-16 string.
pub unsafe fn from_wide_ptr(p: *const u16) -> String {
    unsafe {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

pub fn known() -> &'static Known {
    static K: OnceLock<Known> = OnceLock::new();
    K.get_or_init(|| {
        let env = |k: &str, d: &str| PathBuf::from(std::env::var(k).unwrap_or_else(|_| d.into()));
        let home = env("USERPROFILE", "C:\\Users\\Default");
        // Tests point the whole app at a fake user profile.
        if let Ok(fake) = std::env::var("GAMEHUB_FAKE_HOME") {
            let h = PathBuf::from(fake);
            return Known {
                roaming: h.join("AppData\\Roaming"),
                local: h.join("AppData\\Local"),
                local_low: h.join("AppData\\LocalLow"),
                documents: h.join("Documents"),
                saved_games: h.join("Saved Games"),
                desktop: h.join("Desktop"),
                public: h.join("Public"),
                public_documents: h.join("Public\\Documents"),
                public_desktop: h.join("Public\\Desktop"),
                program_data: h.join("ProgramData"),
                program_files: h.join("Program Files"),
                program_files_x86: h.join("Program Files (x86)"),
                windows: env("SystemRoot", "C:\\Windows"),
                start_menu: h.join("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs"),
                common_start_menu: h.join("ProgramData\\Microsoft\\Windows\\Start Menu\\Programs"),
                home: h,
            };
        }
        let public = env("PUBLIC", "C:\\Users\\Public");
        Known {
            roaming: known_folder(&FOLDERID_RoamingAppData, home.join("AppData\\Roaming")),
            local: known_folder(&FOLDERID_LocalAppData, home.join("AppData\\Local")),
            local_low: known_folder(&FOLDERID_LocalAppDataLow, home.join("AppData\\LocalLow")),
            documents: known_folder(&FOLDERID_Documents, home.join("Documents")),
            saved_games: known_folder(&FOLDERID_SavedGames, home.join("Saved Games")),
            desktop: known_folder(&FOLDERID_Desktop, home.join("Desktop")),
            public_documents: public.join("Documents"),
            public_desktop: public.join("Desktop"),
            public,
            program_data: env("ProgramData", "C:\\ProgramData"),
            program_files: env("ProgramFiles", "C:\\Program Files"),
            program_files_x86: env("ProgramFiles(x86)", "C:\\Program Files (x86)"),
            windows: env("SystemRoot", "C:\\Windows"),
            start_menu: known_folder(&FOLDERID_Programs, home.join("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs")),
            common_start_menu: known_folder(&FOLDERID_CommonPrograms, PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs")),
            home,
        }
    })
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub const FT_EPOCH: i64 = 116_444_736_000_000_000;

pub fn local_time(ts: i64) -> SYSTEMTIME {
    unsafe {
        let t = (ts.max(0) * 10_000_000 + FT_EPOCH) as u64;
        let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut loc: SYSTEMTIME = std::mem::zeroed();
        FileTimeToSystemTime(&ft, &mut utc);
        SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut loc);
        loc
    }
}

/// Seconds to add to UTC to get local time right now.
pub fn utc_offset() -> i64 {
    unsafe {
        let n = now();
        let l = local_time(n);
        let mut ft: FILETIME = std::mem::zeroed();
        SystemTimeToFileTime(&l, &mut ft);
        let t = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
        (t - FT_EPOCH) / 10_000_000 - n
    }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

pub fn fmt_date(ts: i64) -> String {
    let t = local_time(ts);
    format!("{} {} {}", t.wDay, MONTHS[(t.wMonth.clamp(1, 12) - 1) as usize], t.wYear)
}

/// A backup folder's name, "2026-12-26 16-30-05", as "26 Dec 2026, 16:30".
pub fn fmt_stamp(s: &str) -> Option<String> {
    let p: Vec<usize> = s.get(..19)?.split(['-', ' ']).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (p.len() == 6).then(|| Some(format!("{} {} {}, {:02}:{:02}", p[2], MONTHS.get(p[1].checked_sub(1)?)?, p[0], p[3], p[4])))?
}

pub fn fmt_datetime(ts: i64) -> String {
    let t = local_time(ts);
    format!("{}, {:02}:{:02}", fmt_date(ts), t.wHour, t.wMinute)
}

/// Sortable and valid as a folder name: 2026-12-26 16-30-05
pub fn stamp() -> String {
    let t = local_time(now());
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// One line in data\activity.txt: what GameHub did and when. Written only when something
/// happens, never holds passwords, and starts over at 1 MB.
pub fn diary(t: &str) {
    use std::io::Write;
    let f = crate::config::data_dir().join("activity.txt");
    let big = std::fs::metadata(&f).is_ok_and(|m| m.len() > 1 << 20);
    if let Ok(mut o) = std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(f) {
        let _ = o.write_all(format!("{}  {}\r\n", stamp(), t.replace(['\r', '\n'], " ")).as_bytes());
    }
}

pub fn fmt_dur(secs: i64) -> String {
    match secs {
        s if s < 60 => format!("{}s", s.max(0)),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

/// When a file was last written, in seconds since 1970; 0 if it can't be told.
pub fn written(p: &std::path::Path) -> i64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// A stretch of time as (day, from, to) per local day, seconds counted from its midnight.
pub fn split_days(start: i64, secs: i64, off: i64) -> Vec<(i64, i64, i64)> {
    let (mut a, b) = (start + off, start + off + secs.max(0));
    let mut v = vec![];
    while a < b {
        let d = a.div_euclid(86400);
        let e = b.min((d + 1) * 86400);
        v.push((d, a - d * 86400, e - d * 86400));
        a = e;
    }
    v
}
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub const WEEKDAYS_LONG: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
pub const MONTHS_LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
/// 0 is Monday. Day 0 was a Thursday.
pub fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}
/// Year, month (1 to 12) and day of the month of a day number.
pub fn civil(day: i64) -> (i64, i64, i64) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}
pub fn from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - (m <= 2) as i64;
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    y.div_euclid(400) * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
/// Sun 27 Dec
pub fn fmt_day(day: i64) -> String {
    let (_, m, d) = civil(day);
    format!("{} {d} {}", WEEKDAYS[weekday(day)], MONTHS[m as usize - 1])
}
pub fn fmt_day_long(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{}, {d} {} {y}", WEEKDAYS_LONG[weekday(day)], MONTHS_LONG[m as usize - 1])
}
/// 21 – 27 Dec 2026, or 28 Dec 2026 – 3 Jan 2027
pub fn fmt_span(a: i64, b: i64) -> String {
    let ((y, m, d), (y2, m2, d2)) = (civil(a), civil(b));
    let (n, n2) = (MONTHS[m as usize - 1], MONTHS[m2 as usize - 1]);
    if y != y2 { format!("{d} {n} {y} – {d2} {n2} {y2}") } else if m != m2 { format!("{d} {n} – {d2} {n2} {y2}") } else { format!("{d} – {d2} {n2} {y2}") }
}
/// Seconds since midnight as 6:39 PM.
pub fn fmt_ampm(s: i64) -> String {
    let h = s / 3600 % 24;
    format!("{}:{:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, s % 3600 / 60, if h < 12 { "AM" } else { "PM" })
}

/// A running clock: 5:07, 1:05:07.
pub fn fmt_clock(s: i64) -> String {
    let s = s.max(0);
    if s < 3600 { format!("{}:{:02}", s / 60, s % 60) } else { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) }
}

pub fn fmt_ms(ms: i64) -> String {
    if ms < 60_000 { format!("{:.1}s", ms as f64 / 1000.0) } else { format!("{}m {:02}s", ms / 60_000, ms % 60_000 / 1000) }
}

pub fn fmt_bytes(b: u64) -> String {
    let u = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else if v >= 100.0 { format!("{v:.0} {}", u[i]) } else { format!("{v:.1} {}", u[i]) }
}

/// Encrypts text so only this Windows user account can read it back.
pub fn protect(s: &str) -> Option<String> {
    crypt(s.as_bytes(), true).map(|v| v.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn unprotect(hex: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..hex.len() / 2).map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    crypt(&bytes?, false).and_then(|v| String::from_utf8(v).ok())
}

fn crypt(data: &[u8], enc: bool) -> Option<Vec<u8>> {
    if data.is_empty() {
        return None;
    }
    unsafe {
        let i = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut o = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let n = std::ptr::null();
        let ok = if enc {
            CryptProtectData(&i, n, std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o)
        } else {
            CryptUnprotectData(&i, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o)
        };
        if ok == 0 {
            return None;
        }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        LocalFree(o.pbData as _);
        Some(v)
    }
}

/// Opens a file, folder or link the way double-clicking it would.
pub fn shell_open(target: &str, args: &str, dir: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (t, a, d, v) = (wide(target), wide(args), wide(dir), wide("open"));
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(), v.as_ptr(), t.as_ptr(),
            if args.is_empty() { std::ptr::null() } else { a.as_ptr() },
            if dir.is_empty() { std::ptr::null() } else { d.as_ptr() },
            SW_SHOWNORMAL,
        )
    } as isize;
    if r > 32 { Ok(()) } else { Err(format!("Windows could not open {target} (code {r})")) }
}

/// Splits `"C:\a b\x.exe" /arg` into program and arguments.
pub fn split_cmd(cmd: &str) -> (String, String) {
    let c = cmd.trim();
    if let Some(r) = c.strip_prefix('"') {
        if let Some(e) = r.find('"') {
            return (r[..e].to_string(), r[e + 1..].trim().to_string());
        }
    }
    let l = c.to_ascii_lowercase();
    if let Some(i) = l.find(".exe") {
        return (c[..i + 4].to_string(), c[i + 4..].trim().to_string());
    }
    match c.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (c.to_string(), String::new()),
    }
}

/// Links and junctions must never be walked into: they can point anywhere.
pub fn is_link(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}

/// Size and file count. Only called when the user opens something that needs it.
/// Runs `f` over a list on a few threads at once; the answers keep the list's order.
pub fn par<T: Sync, R: Send>(v: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get()).min(6).min(v.len());
    if n < 2 { return v.iter().map(f).collect() }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut r: Vec<(usize, R)> = std::thread::scope(|s| {
        let t: Vec<_> = (0..n).map(|_| s.spawn(|| {
            let mut o = vec![];
            while let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) && let Some(x) = v.get(i) { o.push((i, f(x))) }
            o
        })).collect();
        t.into_iter().flat_map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    r.sort_by_key(|x| x.0);
    r.into_iter().map(|x| x.1).collect()
}

/// Bytes and files. The folders on the first two levels are shared out over a few threads.
pub fn dir_size(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return (0, 0) };
    if !m.is_dir() || is_link(&m) { return size_below(p) }
    let (mut t, mut dirs) = ((0, 0), vec![p.to_path_buf()]);
    for _ in 0..2 {
        let mut next = vec![];
        for e in dirs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()) {
            match e.metadata() {
                Ok(m) if is_link(&m) => {}
                Ok(m) if m.is_dir() => next.push(e.path()),
                Ok(m) => { t.0 += m.len(); t.1 += 1 }
                Err(_) => {}
            }
        }
        dirs = next;
    }
    par(&dirs, |d| size_below(d)).into_iter().fold(t, |a, b| (a.0 + b.0, a.1 + b.1))
}
fn size_below(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return (0, 0) };
    if is_link(&m) {
        return (0, 0);
    }
    if m.is_file() {
        return (m.len(), 1);
    }
    let (mut b, mut n) = (0, 0);
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if is_link(&m) {
                continue;
            }
            if m.is_dir() {
                stack.push(e.path());
            } else {
                b += m.len();
                n += 1;
            }
        }
    }
    (b, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        for (d, c, w) in [(0, (1970, 1, 1), 3), (20_814, (2026, 12, 27), 6), (19_782, (2024, 2, 29), 3), (20_819, (2027, 1, 1), 4)] {
            assert_eq!((civil(d), from_civil(c.0, c.1, c.2), weekday(d)), (c, d, w));
        }
        assert_eq!(fmt_span(20_815, 20_821), "28 Dec 2026 – 3 Jan 2027");
        assert_eq!([0, 43_200, 67_140, 86_400].map(fmt_ampm), ["12:00 AM", "12:00 PM", "6:39 PM", "12:00 AM"]);
        // 11:30 PM local for an hour, five and a half hours ahead of UTC.
        assert_eq!(split_days(86_400 - 1800 - 19_800, 3600, 19_800), [(0, 84_600, 86_400), (1, 0, 1800)]);
    }
    #[test]
    fn names() {
        assert_eq!(clean_name("Buckshot.Roulette.v2.1.0-OFME"), "Buckshot Roulette");
        assert_eq!(clean_name("ASTRONEER.v1.31.79.0.ALL.DLC"), "ASTRONEER");
        assert_eq!(clean_name("Scam.Line.Build.23042026-OFME"), "Scam Line");
        assert_eq!(clean_name("Subnautica 2"), "Subnautica 2");
        assert_eq!(clean_name("Cyberpunk 2077 [FitGirl Repack]"), "Cyberpunk 2077");
        assert_eq!(norm("R.E.P.O."), norm("REPO"));
        assert_eq!(safe_name("Sam & Max: The Devil's?"), "Sam & Max_ The Devil's_");
        assert_eq!(safe_name("..\\.."), "_");
    }
    #[test]
    fn inside() {
        assert!(is_inside("h:\\games\\a\\b", "h:\\games\\a"));
        assert!(!is_inside("h:\\games\\ab", "h:\\games\\a"));
        assert!(is_inside("h:\\games", "h:\\"));
        assert!(!is_inside("h:\\games", ""));
    }
    #[test]
    fn secrets_round_trip() {
        let e = protect("pä ss\"word").unwrap();
        assert!(!e.contains("word"));
        assert_eq!(unprotect(&e).unwrap(), "pä ss\"word");
    }
    #[test]
    fn commands() {
        assert_eq!(split_cmd("\"C:\\a b\\u.exe\" /x"), ("C:\\a b\\u.exe".into(), "/x".into()));
        assert_eq!(split_cmd("C:\\a b\\u.exe /x"), ("C:\\a b\\u.exe".into(), "/x".into()));
    }
}
