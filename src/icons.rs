//! Game icons, taken once from the game's program and kept as small PNG files.
use std::path::{Path, PathBuf};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct Pic {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

fn decode(p: &Path, max_w: u32) -> Option<Pic> {
    let i = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let i = if i.width() > max_w { i.resize(max_w, u32::MAX, image::imageops::FilterType::Triangle) } else { i }.into_rgba8();
    Some(Pic { w: i.width() as usize, h: i.height() as usize, rgba: i.into_raw() })
}

pub fn icon(id: i64, exe: &str) -> Option<Pic> {
    let f = crate::config::data_dir().join("icons").join(format!("{id}.png"));
    let fresh = std::fs::metadata(&f).and_then(|a| a.modified()).ok().zip(std::fs::metadata(exe).and_then(|a| a.modified()).ok());
    if fresh.is_none_or(|(a, b)| a >= b) {
        if let Some(p) = decode(&f, 128) {
            return Some(p);
        }
    }
    let p = from_exe(exe)?;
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
pub fn banner(app: &str) -> Option<Pic> {
    if app.is_empty() || !app.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let d = crate::steam::root()?.join("appcache\\librarycache").join(app);
    let mut dirs = vec![d.clone()];
    dirs.extend(std::fs::read_dir(&d).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    let find = |n: &str| dirs.iter().map(|d| d.join(n)).find(|p: &PathBuf| p.is_file());
    decode(&find("library_hero.jpg").or_else(|| find("library_header.jpg")).or_else(|| find("header.jpg"))?, 1200)
}

/// The user's own pictures: art\\dashboard.png and so on, next to the program.
pub fn art(name: &str) -> Option<Pic> {
    decode(&crate::config::app_dir().join("art").join(format!("{name}.png")), 1600)
}
