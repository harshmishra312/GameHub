//! Game icons, taken once from the game's program and kept as small PNG files.
use std::path::{Path, PathBuf};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct Pic {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

pub fn decode(b: Vec<u8>, max_w: u32) -> Option<Pic> {
    let i = image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.decode().ok()?;
    let i = if i.width() > max_w { i.resize(max_w, u32::MAX, image::imageops::FilterType::Triangle) } else { i }.into_rgba8();
    Some(Pic { w: i.width() as usize, h: i.height() as usize, rgba: i.into_raw() })
}

fn open(p: &Path, max_w: u32) -> Option<Pic> {
    decode(std::fs::read(p).ok()?, max_w)
}
pub fn encode_png(p: &Pic) -> Option<Vec<u8>> {
    let mut o = std::io::Cursor::new(vec![]);
    image::write_buffer_with_format(&mut o, &p.rgba, p.w as u32, p.h as u32, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).ok()?;
    Some(o.into_inner())
}

/// The square logo that Xbox app games carry next to their program.
fn package_logo(exe: &str) -> Option<Pic> {
    let d = Path::new(exe).parent()?;
    if !d.join("appxmanifest.xml").is_file() { return None }
    let n = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut v: Vec<PathBuf> = std::fs::read_dir(d).ok()?.flatten().map(|e| e.path()).filter(|p| { let n = n(p); n.ends_with(".png") && n.contains("logo") && !n.contains("contrast") && !n.contains("wide") }).collect();
    v.sort_by_key(|p| { let n = n(p); (!n.contains("targetsize-256"), n.contains("light"), std::cmp::Reverse(std::fs::metadata(p).map_or(0, |m| m.len()))) });
    v.iter().find_map(|p| open(p, 256).filter(|p| p.w == p.h && p.w >= 64))
}

/// The largest size the program's first icon really has; Windows stretches smaller ones.
fn real_size(exe: &str) -> u32 {
    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::*;
    unsafe extern "system" fn first(_: HMODULE, _: *const u16, n: *const u16, o: isize) -> i32 {
        unsafe {
            // The name is a number, or a text that is only valid during this call.
            let v = &mut *(o as *mut Vec<u16>);
            if (n as usize) >> 16 == 0 { *v = vec![0, n as u16] } else {
                let mut i = 0;
                while *n.add(i) != 0 { v.push(*n.add(i)); i += 1 }
                v.push(0);
            }
        }
        0
    }
    unsafe {
        let m = LoadLibraryExW(crate::util::wide(exe).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE);
        if m.is_null() { return 0 }
        let kind = 14 as *const u16; // RT_GROUP_ICON
        let mut name: Vec<u16> = vec![];
        EnumResourceNamesW(m, kind, Some(first), &mut name as *mut _ as isize);
        let mut best = 0;
        if !name.is_empty() {
            let r = FindResourceW(m, if name[0] == 0 { name[1] as usize as *const u16 } else { name.as_ptr() }, kind);
            if !r.is_null() {
                let (h, n) = (LoadResource(m, r), SizeofResource(m, r) as usize);
                let p = LockResource(h) as *const u8;
                if !p.is_null() && n >= 6 {
                    // Six bytes, then 14 per size; the first of each is the width, 0 meaning 256.
                    let b = std::slice::from_raw_parts(p, n);
                    best = b[6..].chunks_exact(14).map(|e| if e[0] == 0 { 256 } else { e[0] as u32 }).max().unwrap_or(0);
                }
            }
        }
        FreeLibrary(m);
        best
    }
}
/// No icon, or one too small to look good.
pub fn poor(g: &crate::db::Game) -> bool {
    package_logo(&g.exe).is_none() && real_size(&g.exe) < 64
}

pub fn icon(id: i64, exe: &str) -> Option<Pic> {
    if let Some(p) = open(&crate::covers::icon_file(id), 256) { return Some(p) }
    let f = crate::config::data_dir().join("icons").join(format!("{id}.png"));
    let fresh = std::fs::metadata(&f).and_then(|a| a.modified()).ok().zip(std::fs::metadata(exe).and_then(|a| a.modified()).ok());
    if fresh.is_none_or(|(a, b)| a >= b) {
        if let Some(p) = open(&f, 256) {
            return Some(p);
        }
    }
    let p = package_logo(exe).or_else(|| from_exe(exe))?;
    let _ = std::fs::create_dir_all(f.parent()?);
    let _ = image::save_buffer(&f, &p.rgba, p.w as u32, p.h as u32, image::ExtendedColorType::Rgba8);
    Some(p)
}

fn from_exe(exe: &str) -> Option<Pic> {
    if exe.is_empty() || exe.encode_utf16().count() >= 260 {
        return None;
    }
    let mut path = [0u16; 260];
    for (a, b) in path.iter_mut().zip(exe.encode_utf16()) {
        *a = b;
    }
    unsafe {
        let mut ic: HICON = std::ptr::null_mut();
        let mut id = 0u32;
        let n = PrivateExtractIconsW(path.as_ptr() as _, 0, 128, 128, &mut ic, &mut id, 1, 0);
        if n == 0 || n == u32::MAX || ic.is_null() {
            return None;
        }
        let mut ii: ICONINFO = std::mem::zeroed();
        let ok = GetIconInfo(ic, &mut ii);
        DestroyIcon(ic);
        if ok == 0 {
            return None;
        }
        let (w, h) = (128usize, 128usize);
        let dc = GetDC(std::ptr::null_mut());
        let grab = |bmp: HBITMAP| {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w as i32;
            bi.bmiHeader.biHeight = -(h as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut b = vec![0u8; w * h * 4];
            (GetDIBits(dc, bmp, 0, h as u32, b.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS) != 0).then_some(b)
        };
        let color = if ii.hbmColor.is_null() { None } else { grab(ii.hbmColor) };
        let mask = grab(ii.hbmMask);
        ReleaseDC(std::ptr::null_mut(), dc);
        DeleteObject(ii.hbmColor);
        DeleteObject(ii.hbmMask);
        let mut b = color?;
        // Old icons have no transparency channel; theirs is in a separate mask.
        if b.chunks_exact(4).all(|p| p[3] == 0) {
            for (i, p) in b.chunks_exact_mut(4).enumerate() {
                p[3] = if mask.as_ref().is_some_and(|m| m[i * 4] != 0) { 0 } else { 255 };
            }
        }
        b.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        Some(Pic { w, h, rgba: b })
    }
}

/// The wide picture Steam already keeps for its own library.
fn steam_banner(app: &str) -> Option<PathBuf> {
    if app.is_empty() || !app.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let d = crate::steam::root()?.join("appcache\\librarycache").join(app);
    let mut dirs = vec![d.clone()];
    dirs.extend(std::fs::read_dir(&d).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    ["library_hero.jpg", "library_header.jpg", "header.jpg"].iter().find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}
pub fn has_banner(app: &str) -> bool {
    steam_banner(app).is_some()
}
/// The game's wide picture: chosen or fetched, else Steam's.
pub fn banner(id: i64, app: &str) -> Option<Pic> {
    open(&crate::covers::wide_file(id), 1600).or_else(|| open(&steam_banner(app)?, 1600))
}

fn art_file(name: &str) -> PathBuf {
    crate::config::app_dir().join("art").join(format!("{name}.png"))
}
/// The first of these pictures that is there.
pub fn first_art(names: &[&'static str]) -> Option<&'static str> {
    names.iter().copied().find(|n| art_file(n).is_file())
}
/// The user's own pictures: art\\dashboard.png and so on, next to the program.
pub fn art(name: &str) -> Option<Pic> {
    open(&art_file(name), 1600)
}
