//! Updates from GitHub: one small question when the window opens, nothing in between.
//! The new files are put in place at once; the old program keeps running until it is closed.
use crate::config::{app_dir, data_dir};
use crate::util::*;
use std::path::Path;
use std::process::Command;

const REPO: &str = "harshmishra312/GameHub";
const FILE: &str = "GameHub.zip";

fn number(v: &str) -> Option<[u32; 3]> {
    let mut i = v.trim().trim_start_matches('v').split('.').map(|x| x.parse().ok());
    let r = [i.next()??, i.next()??, i.next()??];
    i.next().is_none().then_some(r)
}

#[derive(Debug, PartialEq)]
struct Offer {
    version: String,
    path: String,
    sha: String,
}

/// Reads GitHub's answer. Only this project's own file counts, and only with a fingerprint.
fn offer(v: &serde_json::Value, have: &str) -> Option<Offer> {
    let tag = v["tag_name"].as_str()?;
    if number(tag)? <= number(have)? {
        return None;
    }
    let path = format!("/{REPO}/releases/download/{tag}/{FILE}");
    let a = v["assets"].as_array()?.iter().find(|a| a["name"] == FILE)?;
    let sha = a["digest"].as_str()?.strip_prefix("sha256:")?.to_lowercase();
    (a["browser_download_url"].as_str()? == format!("https://github.com{path}") && sha.len() == 64)
        .then(|| Offer { version: tag.trim_start_matches('v').into(), path, sha })
}

/// Unpacks the download and swaps the files in. On any failure the old program stays.
fn install(zip: &[u8], app: &Path, work: &Path) -> Result<(), String> {
    let e = |w: &'static str| move |e: std::io::Error| format!("{w}: {e}");
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).map_err(e("Could not make room for the update"))?;
    let z = work.join(FILE);
    std::fs::write(&z, zip).map_err(e("Could not save the update"))?;
    let new = work.join("new");
    use std::os::windows::process::CommandExt;
    let ok = Command::new(crate::extract::seven_zip().map_err(|_| "7-Zip is missing from GameHub's bin folder.")?)
        .arg("x").arg("-y").arg(format!("-o{}", new.display())).arg(&z).creation_flags(0x0800_0000)
        .output().map_err(e("Could not unpack the update"))?.status.success();
    if !ok || !new.join("GameHub.exe").is_file() {
        return Err("The update could not be unpacked, so nothing was changed.".into());
    }
    let (exe, old) = (app.join("GameHub.exe"), app.join("GameHub.old.exe"));
    if old.exists() {
        std::fs::remove_file(&old).map_err(|_| "The last update is still settling in. It will be tried again next time.")?;
    }
    std::fs::copy(new.join("GameHub.exe"), app.join("GameHub.new.exe")).map_err(e("Could not copy the update"))?;
    for d in ["bin", "art"] {
        let Ok(l) = std::fs::read_dir(new.join(d)) else { continue };
        let _ = std::fs::create_dir_all(app.join(d));
        for f in l.flatten().filter(|f| f.path().is_file()) {
            // Not fatal: a file in use keeps its older copy until the next update.
            let _ = std::fs::copy(f.path(), app.join(d).join(f.file_name()));
        }
    }
    // A running program can be renamed but not overwritten.
    std::fs::rename(&exe, &old).map_err(e("Could not set the old version aside"))?;
    if let Err(x) = std::fs::rename(app.join("GameHub.new.exe"), &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("Could not put the update in place: {x}"));
    }
    let _ = std::fs::remove_dir_all(work);
    Ok(())
}

/// The new version's number when one was installed.
pub fn run() -> Result<Option<String>, String> {
    // Test copies never update themselves.
    if std::env::var_os("GAMEHUB_DATA").is_some() {
        return Ok(None);
    }
    let (code, b) = crate::steam::http_get("api.github.com", &format!("/repos/{REPO}/releases/latest"), None, 4 << 20)?;
    if code != 200 {
        return Err(format!("GitHub answered with code {code}."));
    }
    let Some(o) = offer(&serde_json::from_slice(&b).map_err(|e| e.to_string())?, env!("CARGO_PKG_VERSION")) else { return Ok(None) };
    let (code, z) = crate::steam::http_get("github.com", &o.path, None, 200 << 20)?;
    if code != 200 || crate::uninstall::sha256(&z) != o.sha {
        return Err("The update did not arrive intact, so nothing was changed.".into());
    }
    install(&z, &app_dir(), &data_dir().join("update"))?;
    Ok(Some(o.version))
}

/// Opens the new version once this window is gone.
pub fn restart() {
    if let Err(e) = Command::new(app_dir().join("GameHub.exe")).arg("--after").arg(std::process::id().to_string()).spawn() {
        diary(&format!("PROBLEM: restart: {e}"));
    }
}

pub fn wait_for(pid: &str) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::*;
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid.parse().unwrap_or(0));
        if !h.is_null() {
            WaitForSingleObject(h, 15_000);
            CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_newer_and_genuine() {
        let sha = "a".repeat(64);
        let j = |tag: &str, url: &str, digest: &str| json!({"tag_name": tag, "assets": [{"name": "GameHub.zip", "browser_download_url": url, "digest": digest}]});
        let url = |t: &str| format!("https://github.com/{REPO}/releases/download/{t}/GameHub.zip");
        let d = format!("sha256:{sha}");
        assert_eq!(offer(&j("v0.10.0", &url("v0.10.0"), &d), "0.9.9").unwrap().version, "0.10.0");
        assert_eq!(offer(&j("v0.9.9", &url("v0.9.9"), &d), "0.9.9"), None);
        assert_eq!(offer(&j("v0.9.8", &url("v0.9.8"), &d), "0.9.9"), None);
        assert_eq!(offer(&j("v1.0.0", "https://evil.example/GameHub.zip", &d), "0.9.9"), None);
        assert_eq!(offer(&j("v1.0.0", &url("v1.0.0"), ""), "0.9.9"), None);
        assert_eq!(offer(&j("newest", &url("newest"), &d), "0.9.9"), None);
        assert_eq!(offer(&json!({"message": "Not Found"}), "0.9.9"), None);
    }
    #[test]
    fn swaps_files_and_keeps_data() {
        let r = std::env::temp_dir().join(format!("gh-upd-{}", std::process::id()));
        let (app, pack) = (r.join("app"), r.join("pack"));
        for (p, t) in [(app.join("GameHub.exe"), "old"), (app.join("data/gamehub.db"), "mine"), (app.join("bin/x"), "old"), (pack.join("GameHub.exe"), "new"), (pack.join("bin/x"), "new")] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
        let z = r.join("p.zip");
        let s = Command::new(crate::extract::seven_zip().ok().unwrap()).current_dir(&pack).arg("a").arg(&z).arg(".").output().unwrap();
        assert!(s.status.success());
        let read = |p: &str| std::fs::read_to_string(app.join(p)).unwrap();
        assert!(install(b"not a zip", &app, &r.join("work")).is_err());
        assert_eq!(read("GameHub.exe"), "old");
        install(&std::fs::read(&z).unwrap(), &app, &r.join("work")).unwrap();
        assert_eq!((read("GameHub.exe"), read("GameHub.old.exe"), read("bin/x"), read("data/gamehub.db")), ("new".into(), "old".into(), "new".into(), "mine".into()));
        std::fs::remove_dir_all(&r).unwrap();
    }
}
