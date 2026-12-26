//! Settings, kept in a small file next to the program.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub game_dirs: Vec<String>,
    pub setup_dirs: Vec<String>,
    pub backup_dir: String,
    pub extract_dest: String,
    /// Encrypted for this Windows account.
    pub extract_pw: String,
    pub extract_name_from_folder: bool,
    pub extract_open_done: bool,
    pub reg_backup: bool,
    pub to_recycle: bool,
    pub scan_level: u8,
    /// Encrypted for this Windows account.
    pub steam_key: String,
    /// Slowly moving lights behind the pages.
    pub motion: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            game_dirs: vec![], setup_dirs: vec![], backup_dir: String::new(), extract_dest: String::new(),
            extract_pw: String::new(), extract_name_from_folder: false, extract_open_done: true,
            reg_backup: true, to_recycle: true, scan_level: 1, steam_key: String::new(), motion: true,
        }
    }
}

pub fn app_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_else(|| PathBuf::from("."))
}

pub fn data_dir() -> PathBuf {
    let d = std::env::var("GAMEHUB_DATA").map(PathBuf::from).unwrap_or_else(|_| app_dir().join("data"));
    let _ = std::fs::create_dir_all(&d);
    d
}

fn file() -> PathBuf {
    data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        match std::fs::read_to_string(file()) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_else(|_| {
                // Keep a damaged file for inspection instead of silently overwriting it.
                let _ = std::fs::copy(file(), data_dir().join("settings.damaged.json"));
                Settings::default()
            }),
            Err(_) => {
                let s = Settings::first_run();
                let _ = s.save();
                s
            }
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let tmp = file().with_extension("tmp");
        let t = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, t).and_then(|_| std::fs::rename(&tmp, file())).map_err(|e| format!("Could not save settings: {e}"))
    }

    /// Looks only at the top of each drive for the usual folder names.
    fn first_run() -> Settings {
        let mut s = Settings::default();
        for d in 'C'..='Z' {
            let r = PathBuf::from(format!("{d}:\\"));
            if !r.is_dir() {
                continue;
            }
            let add = |v: &mut Vec<String>, n: &str| {
                let p = r.join(n);
                if p.is_dir() {
                    v.push(p.to_string_lossy().into_owned());
                }
            };
            add(&mut s.game_dirs, "Games");
            add(&mut s.setup_dirs, "Game Setups");
            add(&mut s.setup_dirs, "Game Setup");
            let b = r.join("Games\\Save Games");
            if s.backup_dir.is_empty() && b.is_dir() {
                s.backup_dir = b.to_string_lossy().into_owned();
            }
        }
        s.extract_dest = s.game_dirs.last().cloned().unwrap_or_default();
        s
    }
}
