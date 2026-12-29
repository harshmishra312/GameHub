//! Some games run from their own EXE but still talk to Steam, so Steam has to be ready before they
//! start. This finds out which ones do, starts Steam and waits until somebody is signed in.
use crate::db::Game;
use crate::util::{is_link, np, shell_open, wide};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows_sys::Win32::Security::WinTrust::*;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

/// What the person chose for one game.
pub const AUTO: i64 = 0;
pub const ALWAYS: i64 = 1;
pub const NEVER: i64 = 2;

/// Steam may update itself first, or ask for a password.
const PATIENCE: Duration = Duration::from_secs(180);
/// Steam leaves for a moment when it updates itself. Gone for longer means somebody closed it.
const GONE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Off,
    /// Open, but still loading or waiting for a sign-in.
    Opening,
    Ready,
}

/// Steam writes down its process and who is signed in. After a crash the old numbers stay behind,
/// so the process has to be Steam's right now.
pub fn state() -> State {
    let Some(root) = crate::steam::root() else { return State::Off };
    let key = if std::env::var_os("GAMEHUB_FAKE_STEAM").is_some() { "Software\\GameHubTest\\ActiveProcess" } else { "Software\\Valve\\Steam\\ActiveProcess" };
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(key).ok();
    let n = |v: &str| k.as_ref().and_then(|k| k.get_value::<u32, _>(v).ok()).unwrap_or(0);
    let alive = n("pid") != 0 && crate::track::process_path(n("pid")).is_some_and(|p| np(Path::new(&p)) == np(&root.join("steam.exe")));
    match (alive, n("ActiveUser") != 0) {
        // It opens its sign-in window before it writes anything down.
        (false, _) => if open(&root) { State::Opening } else { State::Off },
        (true, false) => State::Opening,
        (true, true) => State::Ready,
    }
}

fn open(root: &Path) -> bool {
    let p = np(&root.join("steam.exe"));
    crate::track::processes().iter().any(|(_, x)| np(Path::new(x)) == p)
}

/// Part of this version or not.
const ON: bool = true;
pub fn offered(g: &Game) -> bool {
    ON && applies(g)
}
/// Only games started straight from their EXE: the stores look after their own.
pub fn applies(g: &Game) -> bool {
    g.source == "Folder" && g.launch.is_empty() && !g.exe.is_empty()
}

/// The game uses Steam's own library. Copies that were changed to work without Steam have the same
/// file name, but no valid signature from Valve.
pub fn wants_steam(g: &Game) -> bool {
    applies(g) && libraries(Path::new(&g.install_dir), Path::new(&g.exe)).iter().any(|p| signer(p).is_some_and(|n| n.to_lowercase().starts_with("valve")))
}

/// The Steam libraries closest to the program. Tools and spare copies further away say nothing about the game.
fn libraries(dir: &Path, exe: &Path) -> Vec<PathBuf> {
    let home: Vec<String> = exe.parent().unwrap_or(dir).components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    let (mut todo, mut best, mut near) = (vec![(dir.to_path_buf(), 0)], vec![], usize::MAX);
    while let Some((d, deep)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if deep < 9 && !is_link(&m) { todo.push((e.path(), deep + 1)) }
                continue;
            }
            if !matches!(e.file_name().to_string_lossy().to_lowercase().as_str(), "steam_api.dll" | "steam_api64.dll") { continue }
            // Folders to walk from the program to this file.
            let here: Vec<String> = d.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
            let same = here.iter().zip(&home).take_while(|(a, b)| a == b).count();
            let far = here.len() + home.len() - 2 * same;
            if far < near { near = far; best.clear() }
            if far == near { best.push(e.path()) }
        }
    }
    best
}

/// Who signed a file, if the signature is valid and the file unchanged. Never goes online.
fn signer(p: &Path) -> Option<String> {
    let path = wide(&p.to_string_lossy());
    unsafe {
        let mut f = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: path.as_ptr(), ..std::mem::zeroed() };
        let mut d: WINTRUST_DATA = std::mem::zeroed();
        d.cbStruct = size_of::<WINTRUST_DATA>() as u32;
        d.dwUIChoice = WTD_UI_NONE;
        d.fdwRevocationChecks = WTD_REVOKE_NONE;
        d.dwUnionChoice = WTD_CHOICE_FILE;
        d.Anonymous.pFile = &mut f;
        d.dwStateAction = WTD_STATEACTION_VERIFY;
        d.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
        let mut what = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let ok = WinVerifyTrust(std::ptr::null_mut(), &mut what, &mut d as *mut _ as *mut _) == 0;
        let name = if ok { signer_name(&d) } else { None };
        d.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(std::ptr::null_mut(), &mut what, &mut d as *mut _ as *mut _);
        name
    }
}

unsafe fn signer_name(d: &WINTRUST_DATA) -> Option<String> {
    unsafe {
        let p = WTHelperProvDataFromStateData(d.hWVTStateData);
        if p.is_null() { return None }
        let s = WTHelperGetProvSignerFromChain(p, 0, 0, 0);
        if s.is_null() { return None }
        let c = WTHelperGetProvCertFromChain(s, 0);
        if c.is_null() { return None }
        let mut b = [0u16; 256];
        let n = CertGetNameStringW((*c).pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, std::ptr::null(), b.as_mut_ptr(), b.len() as u32);
        (n > 1).then(|| String::from_utf16_lossy(&b[..n as usize - 1]))
    }
}

/// Starts Steam if needed and waits until it is ready. Ok(false): the person started something else meanwhile.
pub fn get_ready(go_on: impl Fn() -> bool) -> Result<bool, String> {
    let root = crate::steam::root().ok_or("This game needs Steam, but Steam isn't installed on this PC.")?;
    let first = state();
    if first != State::Ready {
        // Quietly in the background. If it is open without anyone signed in, its window has to come up.
        shell_open(&root.join("steam.exe").to_string_lossy(), if first == State::Off { "-silent" } else { "" }, &root.to_string_lossy())?;
    }
    let r = wait(state, go_on, PATIENCE, GONE, Duration::from_millis(500));
    // Signed in is a moment before games are let in.
    if r == Ok(true) && first != State::Ready { std::thread::sleep(Duration::from_secs(2)) }
    r
}

fn wait(mut now: impl FnMut() -> State, go_on: impl Fn() -> bool, limit: Duration, gone: Duration, step: Duration) -> Result<bool, String> {
    let t = Instant::now();
    // When it was last seen open.
    let mut seen: Option<Instant> = None;
    loop {
        if !go_on() { return Ok(false) }
        let s = now();
        if s != State::Off { seen = Some(Instant::now()) }
        if seen.is_some_and(|x| x.elapsed() >= gone) { return Err("Steam was closed, so the game was not started.".into()) }
        if s == State::Ready { return Ok(true) }
        if t.elapsed() >= limit {
            return Err(if s == State::Opening { "Steam is open, but nobody is signed in. Sign in, then press Play again." } else { "Steam didn't start. Open it yourself, then press Play again." }.into());
        }
        std::thread::sleep(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waits_for_the_sign_in() {
        let ms = Duration::from_millis;
        let mut v = vec![State::Ready, State::Opening, State::Opening, State::Off];
        assert_eq!(wait(|| v.pop().unwrap(), || true, ms(5000), ms(5000), ms(1)), Ok(true));
        assert!(v.is_empty());
        assert!(wait(|| State::Opening, || true, ms(5), ms(5000), ms(1)).unwrap_err().contains("signed in"));
        assert!(wait(|| State::Off, || true, ms(5), ms(1), ms(1)).unwrap_err().contains("didn't start"));
        // Closed at the sign-in window: give up at once. Back after an update: carry on.
        let mut n = 0;
        assert!(wait(|| { n += 1; if n < 4 { State::Opening } else { State::Off } }, || true, ms(60_000), ms(20), ms(1)).unwrap_err().contains("closed"));
        let mut v = vec![State::Ready, State::Opening, State::Off, State::Off, State::Opening];
        assert_eq!(wait(|| v.pop().unwrap(), || true, ms(60_000), ms(5000), ms(1)), Ok(true));
        assert_eq!(wait(|| State::Ready, || false, ms(5), ms(5), ms(1)), Ok(false));
    }
    #[test]
    fn looks_next_to_the_game() {
        let d = std::env::temp_dir().join(format!("gh-steam-first-{}", std::process::id()));
        for f in ["Game/bin/Game.exe", "Game/Game_Data/Plugins/steam_api64.dll", "Tools/Editor/Editor_Data/Plugins/steam_api64.dll", "Spare/a/b/steam_api.dll"] {
            let f = d.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "not really").unwrap();
        }
        let exe = d.join("Game").join("bin").join("Game.exe");
        assert_eq!(libraries(&d, &exe), [d.join("Game").join("Game_Data").join("Plugins").join("steam_api64.dll")]);
        let g = Game { source: "Folder".into(), install_dir: d.to_string_lossy().into(), exe: exe.to_string_lossy().into(), ..Default::default() };
        // The name alone is not enough.
        assert!(applies(&g) && !wants_steam(&g));
        assert!(!applies(&Game { source: "Steam".into(), ..g.clone() }));
        std::fs::remove_dir_all(&d).unwrap();
    }
    /// Prints what is decided for a real library, read-only: GAMEHUB_LIST names a copy of its database.
    #[test]
    fn real_library() {
        let Ok(f) = std::env::var("GAMEHUB_LIST") else { return };
        for g in crate::db::Db::init(rusqlite::Connection::open(f).unwrap()).unwrap().games().unwrap().iter().filter(|g| g.installed && applies(g)) {
            let t = Instant::now();
            println!("{:<5} {:>5} ms  {}", wants_steam(g), t.elapsed().as_millis(), g.name);
        }
    }
}
