//! Keeps the icon on people's own GameHub shortcuts up to date. Windows remembers icons by file
//! name and goes on showing the old picture after an update, whatever it is told. So each new
//! icon gets a file name of its own, and shortcuts to this program are pointed at it.
use crate::util::*;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::UI::Shell::{SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify};
use windows_sys::core::GUID;

const ICO: &[u8] = include_bytes!("../assets/icon.ico");
const LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const ISHELLLINK: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IPERSISTFILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

/// A Windows object: a pointer to a table of functions, released when dropped.
struct Com(*mut c_void);
impl Com {
    /// Function number `n` of the table.
    unsafe fn f(&self, n: usize) -> *const c_void {
        unsafe { *(*(self.0 as *const *const *const c_void)).add(n) }
    }
    fn cast(&self, id: &GUID) -> Option<Com> {
        let mut p = std::ptr::null_mut();
        let r = unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32>(self.f(0))(self.0, id, &mut p) };
        (r >= 0 && !p.is_null()).then_some(Com(p))
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(self.f(2))(self.0) };
    }
}

/// An open .lnk file.
struct Link { link: Com, file: Com }
impl Link {
    fn new() -> Option<Link> {
        let mut p = std::ptr::null_mut();
        let r = unsafe { CoCreateInstance(&LINK, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &ISHELLLINK, &mut p) };
        if r < 0 || p.is_null() { return None }
        let link = Com(p);
        let file = link.cast(&IPERSISTFILE)?;
        Some(Link { link, file })
    }
    fn open(p: &Path) -> Option<Link> {
        let l = Link::new()?;
        let w = wide(&p.to_string_lossy());
        let r = unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32>(l.file.f(5))(l.file.0, w.as_ptr(), 0) };
        (r >= 0).then_some(l)
    }
    fn target(&self) -> String {
        let mut b = [0u16; 1024];
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32>(self.link.f(3))(self.link.0, b.as_mut_ptr(), 1024, std::ptr::null_mut(), 0) };
        text(&b)
    }
    fn icon(&self) -> String {
        let (mut b, mut i) = ([0u16; 1024], 0);
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut i32) -> i32>(self.link.f(16))(self.link.0, b.as_mut_ptr(), 1024, &mut i) };
        text(&b)
    }
    fn set_icon(&self, p: &Path) -> bool {
        let w = wide(&p.to_string_lossy());
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32>(self.link.f(17))(self.link.0, w.as_ptr(), 0) >= 0 }
    }
    #[cfg(test)]
    fn set_target(&self, p: &Path) -> bool {
        let w = wide(&p.to_string_lossy());
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *const u16) -> i32>(self.link.f(20))(self.link.0, w.as_ptr()) >= 0 }
    }
    fn save(&self, p: &Path) -> bool {
        let w = wide(&p.to_string_lossy());
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32>(self.file.f(6))(self.file.0, w.as_ptr(), 1) >= 0 }
    }
}
fn text(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

/// The same file, also when one name is written the short way (C:\\Users\\RUNNER~1).
fn same(a: &Path, b: &Path) -> bool {
    norm_path(&a.to_string_lossy()) == norm_path(&b.to_string_lossy()) || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn icon_name() -> String {
    let h = ICO.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
    format!("gamehub-icon-{h:016x}.ico")
}

/// Points one shortcut at the icon file. Leaves alone what opens something else, and what was
/// given an icon of its own by the person.
fn point(p: &Path, exe: &Path, ico: &Path) -> bool {
    let Some(l) = Link::open(p) else { return false };
    let i = l.icon();
    let i = Path::new(&i);
    if !same(Path::new(&l.target()), exe) { return false }
    let ours = i.as_os_str().is_empty() || same(i, exe) || i.file_name().is_some_and(|n| n.to_string_lossy().starts_with("gamehub-icon-"));
    if !ours || same(i, ico) || !l.set_icon(ico) || !l.save(p) { return false }
    let w = wide(&p.to_string_lossy());
    unsafe { SHChangeNotify(SHCNE_UPDATEITEM as _, SHCNF_PATHW, w.as_ptr() as _, std::ptr::null()) };
    true
}

/// Runs once per new icon: the file's presence says it was done.
pub fn refresh() {
    let ico = crate::config::data_dir().join(icon_name());
    if ico.is_file() { return }
    let Ok(exe) = std::env::current_exe() else { return };
    if std::fs::write(&ico, ICO).is_err() { return }
    let k = known();
    let pins = k.roaming.join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    let l: Vec<PathBuf> = [(&k.desktop, 0), (&k.public_desktop, 0), (&k.start_menu, 2), (&k.common_start_menu, 2), (&pins, 0)].into_iter()
        .flat_map(|(d, n)| crate::uninstall::shortcuts(d, n)).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))).collect();
    let n = with_com(|| l.iter().filter(|p| point(p, &exe, &ico)).count());
    diary(&format!("new icon: {n} shortcuts updated"));
}
fn with_com<R>(f: impl FnOnce() -> R) -> R {
    unsafe {
        let ok = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as _) >= 0;
        let r = f();
        if ok { CoUninitialize() }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_its_own_shortcuts_change() {
        let d = std::env::temp_dir().join(format!("gamehub-lnk-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe, other, a, b, mine) = (d.join("GameHub.exe"), d.join("Other.exe"), d.join(icon_name()), d.join("gamehub-icon-2.ico"), d.join("mine.ico"));
        for f in [&exe, &other, &a, &b, &mine] { std::fs::write(f, ICO).unwrap() }
        with_com(|| {
            let make = |n: &str, t: &Path, i: Option<&Path>| {
                let (l, p) = (Link::new().unwrap(), d.join(n));
                assert!(l.set_target(t) && i.is_none_or(|i| l.set_icon(i)) && l.save(&p));
                p
            };
            let shows = |p: &Path, i: &Path| same(Path::new(&Link::open(p).unwrap().icon()), i);
            let l = make("plain.lnk", &exe, None);
            assert!(point(&l, &exe, &a));
            assert!(shows(&l, &a));
            assert!(!point(&l, &exe, &a), "nothing left to do");
            assert!(point(&l, &exe, &b), "the next icon replaces it");
            assert!(shows(&l, &b) && same(Path::new(&Link::open(&l).unwrap().target()), &exe));
            let l = make("other.lnk", &other, None);
            assert!(!point(&l, &exe, &a));
            let l = make("own.lnk", &exe, Some(&mine));
            assert!(!point(&l, &exe, &a));
            assert!(shows(&l, &mine));
        });
        let _ = std::fs::remove_dir_all(&d);
    }
}
