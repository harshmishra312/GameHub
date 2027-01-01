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
    /// All movement; off beats everything in `effects`.
    pub motion: bool,
    pub effects: Effects,
    /// The window's own sounds.
    pub sounds: bool,
    /// Percent, for everything GameHub plays; `sound::gain` turns it into a factor.
    pub volume: f32,
    /// Get missing pictures from the stores.
    pub fetch_art: bool,
    /// Have a free service draw what no store has. Its first name was on by default in 0.6.0.
    #[serde(rename = "draw_missing_art")]
    pub draw_art: bool,
    /// Opened by Windows at sign-in, the window waits in the taskbar.
    pub start_min: bool,
    /// Hidden games stand in the dashboard and calendar as "Hidden game"; off leaves them out. Their time counts either way.
    pub show_hidden: bool,
    /// Game and setup folders with a closed eye: everything inside is hidden, also what comes later.
    pub hidden_dirs: Vec<String>,
    pub clips: Clips,
    pub monkey: Monkey,
    /// For the picture search, encrypted for this Windows account.
    pub sgdb_key: String,
}

/// Screenshots and clips while a game runs.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Clips {
    /// All of it: the keys, keeping the last seconds, and the gallery.
    pub on: bool,
    /// Gallery stands in the menu.
    pub gallery: bool,
    /// Keys as text, such as "Ctrl+Shift+F9".
    pub shot: String,
    pub rec: String,
    pub save: String,
    /// Keep the last `secs` seconds in memory all the time.
    pub always: bool,
    pub secs: u32,
    pub mbit: u32,
    pub fps: u32,
    /// Lines of the clip; 0 is as large as the game.
    pub height: u32,
    /// Empty: Videos\GameHub.
    pub dir: String,
}
impl Default for Clips {
    fn default() -> Self { Clips { on: false, gallery: true, shot: "Ctrl+Shift+F8".into(), rec: "Ctrl+Shift+F9".into(), save: "Ctrl+Shift+F10".into(), always: false, secs: 30, mbit: 12, fps: 30, height: 1080, dir: String::new() } }
}

impl Clips {
    pub fn shown(&self) -> bool { self.on && self.gallery }
}

/// The movements that can be switched off one by one.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    pub lights: bool,
    pub party: bool,
    pub live: bool,
    pub play: bool,
    pub metal: bool,
    pub mouse: bool,
    /// The large game pictures move with the mouse; only while `mouse` is on too.
    pub banner: bool,
    pub pages: bool,
    pub level: bool,
    /// How far the metal rim reaches for the mouse, in percent.
    pub reach: f32,
}
impl Default for Effects {
    fn default() -> Self { Effects { lights: true, party: true, live: true, play: true, metal: true, mouse: true, banner: true, pages: true, level: true, reach: 35.0 } }
}

/// Looks for people without taste. Each one is asked about once, before it is switched on.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Monkey {
    /// Switches without the streak of light behind the knob.
    pub plain: bool,
    /// The Play button and the back arrow without their rim of metal.
    pub bare: bool,
    /// What was already confessed.
    pub sworn: Vec<String>,
}
impl Monkey {
    pub fn switch(&mut self, what: &str) -> &mut bool { if what == "bare" { &mut self.bare } else { &mut self.plain } }
    /// "Yes" to the question: switched on, and not asked again.
    pub fn swear(&mut self, what: &str) {
        *self.switch(what) = true;
        if !self.swore(what) { self.sworn.push(what.into()) }
    }
    pub fn swore(&self, what: &str) -> bool { self.sworn.iter().any(|x| x == what) }
}

/// Where the window was left. Kept apart from the settings: it changes often and may be lost.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub page: String,
    pub game: i64,
    pub scroll: f32,
    pub sort: String,
    pub show: String,
    /// Newest first.
    pub searches: Vec<String>,
    /// The dashboard's period in days (0 is all time) and whether its capsule shows the 18 weeks.
    pub dash_days: Option<i64>,
    pub dash_weeks: bool,
    pub cal_week: bool,
    /// The highest level the badge has shown, so each new one is celebrated once.
    pub level: Option<i64>,
}
impl Place {
    fn file() -> PathBuf {
        data_dir().join("place.json")
    }
    pub fn load() -> Place {
        std::fs::read_to_string(Self::file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let t = Self::file().with_extension("tmp");
        if let Ok(j) = serde_json::to_string(self) {
            let _ = std::fs::write(&t, j).and_then(|_| std::fs::rename(&t, Self::file()));
        }
    }
    pub fn searched(&mut self, t: &str) {
        let t = t.trim();
        if t.chars().count() < 2 { return }
        self.searches.retain(|x| !x.eq_ignore_ascii_case(t));
        self.searches.insert(0, t.to_string());
        self.searches.truncate(5);
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            game_dirs: vec![], setup_dirs: vec![], backup_dir: String::new(), extract_dest: String::new(),
            extract_pw: String::new(), extract_name_from_folder: false, extract_open_done: true,
            reg_backup: true, to_recycle: true, scan_level: 1, steam_key: String::new(), motion: true, effects: Effects::default(), sounds: true, volume: 50.0, fetch_art: true, draw_art: false, start_min: true, clips: Clips::default(), monkey: Monkey::default(), sgdb_key: String::new(),
            show_hidden: true, hidden_dirs: vec![],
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
    /// Inside a folder whose eye is closed. `path` is normalised.
    pub fn hides(&self, path: &str) -> bool {
        self.hidden_dirs.iter().any(|d| crate::util::is_inside(path, &crate::util::norm_path(d)))
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remembers_five_searches() {
        let mut p = Place::default();
        for t in ["one", "two", "three", "x", "four", "five", "six", "TWO"] { p.searched(t) }
        assert_eq!(p.searches, ["TWO", "six", "five", "four", "three"]);
        let back: Place = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, back);
        // A file from another version still opens.
        assert_eq!(serde_json::from_str::<Place>(r#"{"sort":"Recent","new":1}"#).unwrap().sort, "Recent");
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    /// A file from before the single switches keeps its main switch, and everything else starts on.
    #[test]
    fn older_settings_keep_their_choice() {
        let s: Settings = serde_json::from_str(r#"{"motion":false}"#).unwrap();
        assert!(!s.motion && s.effects.party && s.effects.level);
        assert!(s.show_hidden && s.hidden_dirs.is_empty());
        assert!(s.sounds && s.volume == 50.0);
        let s = Settings { hidden_dirs: vec!["D:\\Quiet\\".into()], ..s };
        assert!(s.hides("d:\\quiet\\a game") && !s.hides("d:\\quieter\\a game") && !s.hides("d:\\games\\a game"));
        let mut s: Settings = serde_json::from_str(r#"{"effects":{"metal":false}}"#).unwrap();
        assert!(s.motion && !s.effects.metal && s.effects.mouse && s.effects.banner && s.effects.reach == 35.0 && !s.monkey.plain && !s.monkey.swore("plain"));
        assert!(!s.monkey.bare);
        s.monkey.swear("bare");
        assert!(s.monkey.bare && !s.monkey.plain && s.monkey.swore("bare") && !s.monkey.swore("plain"));
        s.effects.party = false;
        let s: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!s.effects.party && !s.effects.metal && s.effects.lights && s.monkey.bare);
    }
}
