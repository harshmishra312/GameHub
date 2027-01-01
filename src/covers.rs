//! Pictures for games that came without any. Real artwork from the Steam and Microsoft stores
//! first; a picture drawn by a free service only for games no store knows. One request at a
//! time, each game asked for once, and nothing runs after the list is done.
use crate::db::Game;
use crate::icons::{Pic, decode, encode_png};
use crate::steam::{http_get, http_with};
use crate::util::*;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// Drawn pictures per day, so the free service is never leaned on.
const DRAWN_PER_DAY: i64 = 40;
/// The service asks for one picture every 15 seconds.
const PAUSE: Duration = Duration::from_secs(16);
const RETRY: i64 = 21 * 86400;

fn dir() -> PathBuf {
    crate::config::data_dir().join("covers")
}
pub fn wide_file(id: i64) -> PathBuf {
    dir().join(format!("{id}.jpg"))
}
pub fn icon_file(id: i64) -> PathBuf {
    dir().join(format!("{id}-icon.png"))
}
fn note_file(id: i64) -> PathBuf {
    dir().join(format!("{id}.txt"))
}
/// What is known about a game's picture: "store", "drawn", "own", "off", "none", and when.
fn note(id: i64) -> (String, i64) {
    let t = std::fs::read_to_string(note_file(id)).unwrap_or_default();
    let (a, b) = t.trim().split_once(' ').unwrap_or((t.trim(), "0"));
    (a.to_string(), b.parse().unwrap_or(0))
}
fn set_note(id: i64, what: &str) {
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(note_file(id), format!("{what} {}", now()));
}
/// Whole or not at all, so a cut connection never leaves half a picture.
fn put(f: PathBuf, b: &[u8]) -> Option<()> {
    std::fs::create_dir_all(dir()).ok()?;
    let t = f.with_extension("part");
    std::fs::write(&t, b).ok()?;
    std::fs::rename(&t, &f).ok()
}

/// Beside a picture of the person's own: what it was cut from ("src"), where it was cut ("crop"), and the one it took the place of ("was").
fn beside(id: i64, icon: bool, what: &str) -> PathBuf { dir().join(format!("{id}-{}.{what}", if icon { "icon" } else { "wide" })) }
fn shown(id: i64, icon: bool) -> PathBuf { if icon { icon_file(id) } else { wide_file(id) } }
pub fn is_own(id: i64, icon: bool) -> bool { beside(id, icon, "src").is_file() || !icon && note(id).0 == "own" }

/// A picture to work on, never wider or taller than this.
const WORK: u32 = 2560;
pub fn open(b: Vec<u8>) -> Result<Pic, String> {
    let bad = || "That is not a picture GameHub can show. PNG, JPG, WEBP, BMP and ICO work.".to_string();
    if !picture(&b, 16, 16) { return Err(bad()) }
    let i = image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok().and_then(|r| r.decode().ok()).ok_or_else(bad)?;
    let i = if i.width().max(i.height()) > WORK { i.resize(WORK, WORK, image::imageops::FilterType::Triangle) } else { i }.into_rgba8();
    Ok(Pic { w: i.width() as usize, h: i.height() as usize, rgba: i.into_raw() })
}
/// What a game shows now, uncut if the person cut it, and then with the place as parts of its size.
pub fn current(id: i64, exe: &str, app: &str, icon: bool) -> Option<(Pic, Option<[f32; 4]>)> {
    let own = || {
        let p = open(std::fs::read(beside(id, icon, "src")).ok()?).ok()?;
        let v: Vec<f32> = std::fs::read_to_string(beside(id, icon, "crop")).ok()?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        Some((p, v.try_into().ok().filter(|c: &[f32; 4]| c.iter().all(|x| (0.0..=1.0).contains(x)) && c[2] > 0.0 && c[3] > 0.0)))
    };
    own().or_else(|| if icon { crate::icons::icon(id, exe) } else { crate::icons::banner(id, app) }.map(|p| (p, None)))
}

/// How round an icon's corners are, as a part of its size.
pub const CORNER: f32 = 44.0 / 256.0;
/// Whole pixels of a frame, inside the picture.
fn whole(p: &Pic, [x, y, w, h]: [f32; 4]) -> [u32; 4] {
    let (pw, ph) = (p.w as u32, p.h as u32);
    let (x, y) = ((x.round().max(0.0) as u32).min(pw - 1), (y.round().max(0.0) as u32).min(ph - 1));
    [x, y, (w.round().max(1.0) as u32).min(pw - x), (h.round().max(1.0) as u32).min(ph - y)]
}
/// A square cut from a solid picture gets round corners; one that is see-through there has its own shape.
pub fn rounds(p: &Pic, c: [f32; 4]) -> bool {
    let [x, y, w, h] = whole(p, c);
    (w as f32 / h as f32 - 1.0).abs() < 0.03 && [(x, y), (x + w - 1, y), (x, y + h - 1), (x + w - 1, y + h - 1)].iter().all(|(x, y)| p.rgba[(*y as usize * p.w + *x as usize) * 4 + 3] > 200)
}
fn jpg(i: &image::RgbaImage, quality: u8) -> Option<Vec<u8>> {
    // What is see-through gets GameHub's own dark blue.
    let rgb = image::RgbImage::from_fn(i.width(), i.height(), |x, y| { let q = i.get_pixel(x, y); let a = q[3] as u32; image::Rgb([0, 1, 2].map(|k| ((q[k] as u32 * a + [22, 27, 50][k] * (255 - a)) / 255) as u8)) });
    let mut o = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut o, quality).encode_image(&rgb).ok()?;
    Some(o)
}
fn cut(p: &Pic, c: [f32; 4], icon: bool) -> Option<Vec<u8>> {
    use image::imageops::*;
    let i = image::RgbaImage::from_raw(p.w as u32, p.h as u32, p.rgba.clone())?;
    let [x, y, w, h] = whole(p, c);
    let k = crop_imm(&i, x, y, w, h).to_image();
    if !icon { return jpg(&if w > 1920 { resize(&k, 1920, (h * 1920 / w).max(1), FilterType::Triangle) } else { k }, 90) }
    let z = 256.0 / w.max(h) as f32;
    // A hair off square is square; anything else stands in the middle, never stretched.
    let (nw, nh) = if rounds(p, c) { (256, 256) } else { ((w as f32 * z).round().max(1.0) as u32, (h as f32 * z).round().max(1.0) as u32) };
    let k = resize(&k, nw, nh, FilterType::CatmullRom);
    let mut o = image::RgbaImage::new(256, 256);
    replace(&mut o, &k, ((256 - nw) / 2) as i64, ((256 - nh) / 2) as i64);
    if rounds(p, c) { round(&mut o) }
    encode_png(&Pic { w: 256, h: 256, rgba: o.into_raw() })
}
/// Takes a picture of the person's own into use, cut at this place (in its pixels).
pub fn keep(id: i64, icon: bool, p: &Pic, c: [f32; 4]) -> Result<(), String> {
    let bad = "Could not save the picture.";
    let out = cut(p, c, icon).ok_or(bad)?;
    let solid = p.rgba.chunks_exact(4).all(|q| q[3] == 255);
    let src = if solid { image::RgbaImage::from_raw(p.w as u32, p.h as u32, p.rgba.clone()).and_then(|i| jpg(&i, 93)) } else { encode_png(p) }.ok_or(bad)?;
    if !is_own(id, icon) { let _ = std::fs::copy(shown(id, icon), beside(id, icon, "was")); }
    put(beside(id, icon, "src"), &src).ok_or(bad)?;
    let (w, h) = (p.w as f32, p.h as f32);
    put(beside(id, icon, "crop"), format!("{} {} {} {}", c[0] / w, c[1] / h, c[2] / w, c[3] / h).as_bytes()).ok_or(bad)?;
    put(shown(id, icon), &out).ok_or(bad)?;
    if !icon { set_note(id, "own") }
    Ok(())
}
/// Back to what was there before; if that was nothing, it may be looked for again.
pub fn back(id: i64, icon: bool) {
    for w in ["src", "crop"] { let _ = std::fs::remove_file(beside(id, icon, w)); }
    if std::fs::rename(beside(id, icon, "was"), shown(id, icon)).is_ok() {
        if !icon { set_note(id, "store") }
    } else {
        let _ = std::fs::remove_file(shown(id, icon));
        if !icon { let _ = std::fs::remove_file(note_file(id)); }
    }
}

/// One picture on SteamGridDB: in full, and small.
#[derive(Clone, PartialEq, Debug)]
pub struct Art { pub url: String, pub thumb: String }
/// What can be a key; it goes into a header, so nothing else may.
pub fn good_key(k: &str) -> bool { (16..=128).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric()) }
fn sgdb(key: &str, path: &str) -> Result<Value, String> {
    if !good_key(key) { return Err("The SteamGridDB key can't be read. Remove it in Settings and save it again.".into()) }
    let (c, b) = http_with("www.steamgriddb.com", &format!("/api/v2/{path}"), Some(format!("Authorization: Bearer {key}\r\n")), 4 << 20)?;
    match c {
        200 => serde_json::from_slice(&b).map_err(|e| e.to_string()),
        401 | 403 => Err("SteamGridDB doesn't accept this key. Settings, Game pictures, can remove it.".into()),
        404 => Ok(Value::Null),
        _ => Err(format!("SteamGridDB answered with code {c}. Try again in a while.")),
    }
}
fn games_in(v: &Value) -> Vec<(u64, String)> {
    v["data"].as_array().into_iter().flatten().filter_map(|g| Some((g["id"].as_u64()?, g["name"].as_str()?.to_string()))).take(20).collect()
}
/// Only addresses of SteamGridDB itself count.
fn place(u: &str) -> Option<(&str, &str)> {
    let (h, p) = u.strip_prefix("https://")?.split_once('/')?;
    (h.ends_with(".steamgriddb.com") && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')).then(|| (h, &u[8 + h.len()..])).filter(|_| !p.is_empty())
}
fn art_in(v: &Value) -> Vec<Art> {
    v["data"].as_array().into_iter().flatten().filter_map(|a| Some(Art { url: a["url"].as_str()?.into(), thumb: a["thumb"].as_str()?.into() })).filter(|a| place(&a.url).is_some() && place(&a.thumb).is_some()).collect()
}
pub fn find_games(key: &str, name: &str) -> Result<Vec<(u64, String)>, String> {
    let v = games_in(&sgdb(key, &format!("search/autocomplete/{}", enc(name)))?);
    // Editions and repacks are only known by the plain name.
    if v.is_empty() && plain(name) != name { return Ok(games_in(&sgdb(key, &format!("search/autocomplete/{}", enc(&plain(name))))?)) }
    Ok(v)
}
/// Icons, and square covers after them; or the wide pictures.
pub fn find_art(key: &str, game: u64, icon: bool) -> Result<Vec<Art>, String> {
    let all = "types=static&nsfw=false&humor=false";
    if !icon { return Ok(art_in(&sgdb(key, &format!("heroes/game/{game}?{all}"))?)) }
    let mut v = art_in(&sgdb(key, &format!("icons/game/{game}?{all}"))?);
    v.extend(art_in(&sgdb(key, &format!("grids/game/{game}?{all}&dimensions=512x512,1024x1024"))?));
    Ok(v)
}
pub fn get_art(u: &str) -> Result<Pic, String> {
    let (h, p) = place(u).ok_or("That address is not one of SteamGridDB's.")?;
    let (c, b) = http_get(h, p, None, 32 << 20)?;
    if c != 200 { return Err(format!("SteamGridDB answered with code {c}.")) }
    open(b)
}
/// Takes the picture away and does not fetch one again.
pub fn remove(id: i64) {
    let _ = std::fs::remove_file(wide_file(id));
    set_note(id, "off");
}

fn picture(b: &[u8], min_w: u32, min_h: u32) -> bool {
    image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok()).is_some_and(|(w, h)| w >= min_w && h >= min_h && w < 12000 && h < 12000)
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
fn json(host: &str, path: &str) -> Result<Value, String> {
    let (c, b) = http_get(host, path, None, 4 << 20)?;
    if c != 200 { return Err(format!("{host} answered with code {c}")) }
    serde_json::from_slice(&b).map_err(|e| e.to_string())
}

/// The name without what only describes the edition or the download.
fn plain(s: &str) -> String {
    let s = s.replace(['™', '®', '©'], "");
    // "Dying Light 2 Stay Human: Reloaded Edition" is still Dying Light 2 Stay Human.
    let s = match s.rsplit_once(':') {
        Some((a, b)) if !a.trim().is_empty() && b.trim_end().to_lowercase().ends_with(" edition") && b.split_whitespace().count() <= 3 => a.to_string(),
        _ => s,
    };
    let mut w: Vec<&str> = s.split_whitespace().collect();
    if let Some(i) = w.iter().position(|x| x.to_lowercase().contains("repack")) { w.truncate(i.max(1)) }
    while w.len() > 1 && matches!(w[w.len() - 1].trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str(), "" | "edition" | "definitive" | "deluxe" | "complete" | "anniversary" | "special" | "goty" | "playtest" | "demo") { w.pop(); }
    w.join(" ")
}

/// Names worth asking for, best first.
fn names(g: &Game) -> Vec<String> {
    let mut v = vec![g.name.clone(), plain(&g.name)];
    // The program's own name counts when it agrees with the folder's.
    let stem = std::path::Path::new(&g.exe).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    for x in [crate::library::exe_text(&g.exe, "ProductName").unwrap_or_default(), stem] {
        let (a, b) = (norm(&x), norm(&g.name));
        if a.len() > 4 && b.starts_with(&a) { v.push(x) }
    }
    // So does the folder's name when it starts with the same word.
    let folder = clean_name(&std::path::Path::new(&g.install_dir).file_name().unwrap_or_default().to_string_lossy());
    let first = |s: &str| norm(s.split_whitespace().next().unwrap_or(""));
    if first(&folder).len() > 2 && first(&folder) == first(&g.name) { v.push(folder) }
    let mut seen = std::collections::HashSet::new();
    v.retain(|x| norm(x).len() > 1 && seen.insert(norm(x)));
    v
}

/// The store's game with exactly this name. A near miss is somebody else's game.
fn match_name(v: &Value, name: &str) -> Option<u64> {
    let l = v["items"].as_array()?;
    let find = |f: &dyn Fn(&str) -> bool| l.iter().filter(|i| i["type"] == "app").find(|i| i["name"].as_str().is_some_and(f)).and_then(|i| i["id"].as_u64());
    find(&|n| norm(n) == norm(name)).or_else(|| find(&|n| norm(&plain(n)) == norm(&plain(name))))
}

fn steam_id(g: &Game) -> Result<Option<u64>, String> {
    if let Ok(n) = g.app_id.parse() { return Ok(Some(n)) }
    for n in names(g) {
        let v = json("store.steampowered.com", &format!("/api/storesearch/?term={}&cc=us&l=en", enc(&n)))?;
        if let Some(i) = match_name(&v, &n) { return Ok(Some(i)) }
    }
    // The save list knows some games by their program, with their Steam number.
    Ok(crate::saves::entries_for(g).first().and_then(|e| e.steam.parse().ok()).filter(|n| *n > 0))
}

fn is_game(v: &Value) -> bool {
    v["response"]["store_items"][0]["type"] == 0
}

struct Assets { wide: Vec<String>, tall: Option<String> }
/// Where Steam keeps this game's pictures, widest first.
fn assets(v: &Value) -> Option<Assets> {
    let a = &v["response"]["store_items"][0]["assets"];
    let f = a["asset_url_format"].as_str()?;
    let at = |k: &str| a[k].as_str().filter(|x| !x.is_empty() && !x.contains("..")).map(|x| format!("/store_item_assets/{}", f.replace("${FILENAME}", x)));
    Some(Assets { wide: ["library_hero", "main_capsule", "header", "raw_page_background"].iter().filter_map(|k| at(k)).collect(), tall: at("library_capsule") })
}

fn from_steam(g: &Game) -> Result<Option<(Option<Vec<u8>>, Option<String>)>, String> {
    let Some(id) = steam_id(g)? else { return Ok(None) };
    let q = format!("{{\"ids\":[{{\"appid\":{id}}}],\"context\":{{\"language\":\"english\",\"country_code\":\"US\"}},\"data_request\":{{\"include_assets\":true}}}}");
    let v = json("api.steampowered.com", &format!("/IStoreBrowseService/GetItems/v1/?input_json={}", enc(&q)))?;
    // Found by name only: it has to be a game, not an album or an add-on that shares the name.
    if g.app_id.is_empty() && !is_game(&v) { return Ok(None) }
    let Some(a) = assets(&v) else { return Ok(None) };
    for p in &a.wide {
        let (c, b) = http_get("shared.akamai.steamstatic.com", p, None, 12 << 20)?;
        if c == 200 && picture(&b, 400, 32) { return Ok(Some((Some(b), a.tall))) }
    }
    Ok(Some((None, a.tall)))
}

/// Microsoft's store has square icons for Xbox app games.
fn from_microsoft(g: &Game) -> Option<Pic> {
    let v = json("displaycatalog.mp.microsoft.com", &format!("/v7.0/productFamilies/autosuggest?market=US&languages=en-US&query={}&productFamilyNames=Games,Apps", enc(&g.name))).ok()?;
    let p = v["Results"].as_array()?.iter().flat_map(|r| r["Products"].as_array().into_iter().flatten()).find(|p| p["Title"].as_str().is_some_and(|t| norm(t) == norm(&g.name)))?;
    let u = p["Icon"].as_str()?.strip_prefix("//store-images.s-microsoft.com")?.to_string();
    let (c, b) = http_get("store-images.s-microsoft.com", &u, None, 8 << 20).ok()?;
    if c != 200 { return None }
    decode(b, 256)
}

/// The square around the middle of a tall poster, with rounded corners like an app icon.
fn square(p: Pic) -> Option<Pic> {
    let i = image::RgbaImage::from_raw(p.w as u32, p.h as u32, p.rgba)?;
    let s = i.width().min(i.height());
    let (x, y) = ((i.width() - s) / 2, (i.height() - s) / 2);
    let c = image::imageops::crop_imm(&i, x, y, s, s).to_image();
    let mut c = image::imageops::resize(&c, 256, 256, image::imageops::FilterType::Triangle);
    round(&mut c);
    Some(Pic { w: 256, h: 256, rgba: c.into_raw() })
}
/// Rounds the corners of an icon of 256 by 256.
fn round(c: &mut image::RgbaImage) {
    let r = 256.0 * CORNER;
    for (x, y, q) in c.enumerate_pixels_mut() {
        let f = |v: u32| { let v = v as f32 + 0.5; (r - v).max(v - (256.0 - r)).max(0.0) };
        q[3] = (q[3] as f32 * (r + 0.5 - f(x).hypot(f(y))).clamp(0.0, 1.0)) as u8;
    }
}

/// A banner in GameHub's own style. Only the game's name is sent.
fn drawn(g: &Game) -> Result<Vec<u8>, String> {
    let t = format!("flat 2D vector illustration, wide cinematic banner inspired by the video game title '{}', one clear subject on the right side, left half plain dark navy, midnight blue, violet and magenta neon with warm amber light, no text, no letters, no logo", plain(&g.name));
    let (c, b) = http_get("image.pollinations.ai", &format!("/prompt/{}?width=1200&height=400&nologo=true&safe=true&seed={}", enc(&t), g.id), None, 8 << 20)?;
    if c == 200 && picture(&b, 400, 32) { Ok(b) } else { Err(format!("the drawing service answered with code {c}")) }
}

/// Which games still need something. Hidden games are never asked about.
fn wants(g: &Game, store: bool, draw: bool) -> (bool, bool) {
    if !g.installed || g.hidden { return (false, false) }
    let (what, when) = note(g.id);
    let waited = now() - when > RETRY;
    // "none": no store knows it, and it was not drawn either.
    let wide = !wide_file(g.id).is_file() && !crate::icons::has_banner(&g.app_id) && match what.as_str() { "" => store || draw, "none" => draw || (store && waited), "own" | "off" => false, _ => true };
    let icon = store && !icon_file(g.id).is_file() && (what.is_empty() || waited) && crate::icons::poor(g);
    (wide, icon)
}

/// Fills the gaps, then ends. `got(id, icon)` is called for every new picture.
pub fn fill(games: &[Game], store: bool, draw: bool, got: impl Fn(i64, bool)) {
    let mut later = vec![];
    for g in games {
        let (mut wide, mut icon) = wants(g, store, draw);
        if !wide && !icon { continue }
        let (what, when) = note(g.id);
        if store && (what != "none" || now() - when > RETRY) {
            match from_steam(g) {
                // Offline or refused: leave the rest for the next time the window opens.
                Err(e) => { diary(&format!("artwork: {e}")); return }
                Ok(r) => {
                    let (w, tall) = r.unwrap_or_default();
                    if let Some(b) = w.filter(|_| wide) {
                        if put(wide_file(g.id), &b).is_some() { wide = false; got(g.id, false) }
                    }
                    if icon {
                        let p = from_microsoft(g).filter(|_| g.source == "Xbox").or_else(|| {
                            let (c, b) = http_get("shared.akamai.steamstatic.com", &tall?, None, 8 << 20).ok()?;
                            if c != 200 { return None }
                            square(decode(b, 600)?)
                        });
                        if let Some(b) = p.and_then(|p| encode_png(&p)) {
                            if put(icon_file(g.id), &b).is_some() { icon = false; got(g.id, true) }
                        }
                    }
                    let _ = icon;
                    set_note(g.id, if wide { "none" } else { "store" });
                }
            }
        }
        if wide && draw { later.push(g) }
    }
    let count = dir().join("drawn.txt");
    let today = now() / 86400;
    let mut n = std::fs::read_to_string(&count).ok().and_then(|t| { let (d, n) = t.split_once(' ')?; (d.parse() == Ok(today)).then(|| n.trim().parse::<i64>().ok())? }).unwrap_or(0);
    for (i, g) in later.into_iter().enumerate() {
        if n >= DRAWN_PER_DAY { return }
        if i > 0 { std::thread::sleep(PAUSE) }
        n += 1;
        let _ = std::fs::create_dir_all(dir());
        let _ = std::fs::write(&count, format!("{today} {n}"));
        match drawn(g) {
            Ok(b) => if put(wide_file(g.id), &b).is_some() { set_note(g.id, "drawn"); got(g.id, false) },
            Err(e) => {
                // Refused: leave the service alone until tomorrow.
                if e.contains("code 4") { let _ = std::fs::write(&count, format!("{today} {DRAWN_PER_DAY}")); }
                diary(&format!("artwork: {e}"));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_same_game_matches() {
        let v = json!({"items": [{"type": "app", "id": 1, "name": "Battlefield™ 6"}, {"type": "app", "id": 2, "name": "Battlefield™ V"}, {"type": "app", "id": 3, "name": "Subnautica: Below Zero Original Soundtrack"}, {"type": "app", "id": 4, "name": "Subnautica: Below Zero"}]});
        assert_eq!(match_name(&v, "Battlefield V"), Some(2));
        assert_eq!(match_name(&v, "Battlefield"), None);
        assert_eq!(match_name(&v, "Subnautica Below Zero REPACK-KaOs"), Some(4));
        assert_eq!(plain("Skyrim - Anniversary Edition"), "Skyrim");
        assert_eq!(plain("Dying Light 2 Stay Human: Reloaded Edition"), "Dying Light 2 Stay Human");
        assert_eq!(plain("Sam & Max: The Devil's Playhouse"), "Sam & Max: The Devil's Playhouse");
        assert_eq!(enc("a b/ü"), "a%20b%2F%C3%BC");
    }
    #[test]
    fn asset_paths() {
        let v = json!({"response": {"store_items": [{"assets": {"asset_url_format": "steam/apps/7/${FILENAME}?t=1", "library_hero": "ab/library_hero.jpg", "header": "header.jpg", "library_capsule": "c.jpg"}}]}});
        let a = assets(&v).unwrap();
        assert_eq!(a.wide, ["/store_item_assets/steam/apps/7/ab/library_hero.jpg?t=1", "/store_item_assets/steam/apps/7/header.jpg?t=1"]);
        assert!(a.tall.unwrap().contains("/c.jpg"));
        assert!(assets(&json!({"response": {}})).is_none());
        assert!(is_game(&json!({"response": {"store_items": [{"type": 0}]}})));
        assert!(!is_game(&json!({"response": {"store_items": [{"type": 11}]}})) && !is_game(&json!({"response": {}})));
    }
    #[test]
    fn answers_from_the_picture_search() {
        assert_eq!(games_in(&json!({"success": true, "data": [{"id": 7, "name": "A"}, {"name": "no id"}]})), [(7, "A".to_string())]);
        assert!(games_in(&Value::Null).is_empty());
        let a = |u: &str, t: &str| json!({"data": [{"url": u, "thumb": t}]});
        let ok = "https://cdn2.steamgriddb.com/hero/1.png";
        assert_eq!(art_in(&a(ok, ok)), [Art { url: ok.into(), thumb: ok.into() }]);
        for u in ["http://cdn2.steamgriddb.com/a.png", "https://evil.com/a.png", "https://steamgriddb.com.evil.com/a", "https://evil.com/.steamgriddb.com/a", "https://u@cdn2.steamgriddb.com/a", "https://cdn2.steamgriddb.com/"] { assert!(art_in(&a(ok, u)).is_empty() && art_in(&a(u, ok)).is_empty(), "{u}") }
        assert_eq!(place(ok), Some(("cdn2.steamgriddb.com", "/hero/1.png")));
        assert!(good_key(&"a1".repeat(16)) && !good_key("short") && !good_key(&format!("{}\r\nX: y", "a1".repeat(16))));
    }
    #[test]
    fn own_pictures_are_cut_and_never_stretched() {
        // Left half red, right half blue.
        let p = |a: u8| Pic { w: 400, h: 200, rgba: (0..400 * 200).flat_map(|i| if i % 400 < 200 { [255, 0, 0, a] } else { [0, 0, 255, a] }).collect() };
        let see = |b: Vec<u8>| decode(b, 9999).unwrap();
        let at = |p: &Pic, x: usize, y: usize| <[u8; 4]>::try_from(&p.rgba[(y * p.w + x) * 4..][..4]).unwrap();
        let i = see(cut(&p(255), [200.0, 0.0, 200.0, 200.0], true).unwrap());
        assert_eq!((i.w, i.h, at(&i, 128, 128), at(&i, 0, 0)[3]), (256, 256, [0, 0, 255, 255], 0));
        // Wider than high: bars above and below, and nothing is rounded.
        let i = see(cut(&p(255), [0.0, 0.0, 400.0, 200.0], true).unwrap());
        assert_eq!((at(&i, 128, 20)[3], at(&i, 0, 70), at(&i, 255, 190)), (0, [255, 0, 0, 255], [0, 0, 255, 255]));
        let w = see(cut(&p(255), [0.0, 50.0, 400.0, 100.0], false).unwrap());
        assert_eq!((w.w, w.h), (400, 100));
        assert!(at(&w, 20, 50)[0] > 240 && at(&w, 380, 50)[2] > 240);
        // See-through becomes dark blue, and a frame that hangs over the edge is brought back.
        let w = see(cut(&p(0), [390.0, 190.0, 50.0, 50.0], false).unwrap());
        assert!((w.w, w.h) == (10, 10) && at(&w, 5, 5)[2] < 60);
        assert!(open(b"no picture".to_vec()).is_err());
    }
    #[test]
    fn posters_become_round_squares() {
        let p = square(Pic { w: 60, h: 90, rgba: [9, 9, 9, 255].repeat(5400) }).unwrap();
        assert_eq!((p.w, p.h, p.rgba[3], p.rgba[(128 * 256 + 128) * 4 + 3]), (256, 256, 0, 255));
    }
}
