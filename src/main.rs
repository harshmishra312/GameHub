#![cfg_attr(not(test), windows_subsystem = "windows")]
//! GameHub: one small program with two jobs. Without arguments it opens the window;
//! with --tray it is the tiny helper by the clock. Closing the window ends that process
//! completely, so nothing heavy stays in memory.
mod clip;
mod config;
mod covers;
mod db;
mod extract;
mod fx;
mod hours;
mod icons;
mod library;
mod motion;
mod savedb;
mod picks;
mod player;
mod saves;
mod setups;
mod shortcut;
mod sound;
mod steam;
mod steam_first;
mod track;
mod ui;
mod uninstall;
mod update;
mod util;
mod vdf;
mod version;
mod wizard;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| a.get(i).map(|s| s.as_str()).unwrap_or("");
    match arg(0) {
        "--tray" => {
            let _ = track::run_tray();
        }
        "--quit" => track::quit_own(),
        "--shot" => clip::shot(arg(1), arg(2)),
        "--clip" => clip::run(arg(1), arg(2), arg(3)),
        "--elevated" => uninstall::elevated_main(arg(1), arg(2)),
        "--convert-savedb" => match std::fs::File::open(arg(1)).map_err(|e| e.to_string()).and_then(|f| savedb::convert(std::io::BufReader::new(f), arg(2).as_ref())) {
            Ok(n) => println!("{n} games"),
            Err(e) => println!("failed: {e}"),
        },
        "--after" => {
            update::wait_for(arg(1));
            ui::run(false);
        }
        "--startup" => ui::run(config::Settings::load().start_min),
        "--check" => check(arg(1), arg(2), arg(3)),
        _ => ui::run(false),
    }
}

/// Read-only reports for testing: --check scan | saves <name> | leftovers <name> <level> | setups
fn check(what: &str, name: &str, level: &str) {
    let s = config::Settings::load();
    let mut d = db::Db::open().expect("database");
    if what == "scan" {
        let r = library::scan(&s, &d.games().unwrap_or_default(), &d.extracted());
        println!("{} games, {} folders searched, {} ms", r.games.len(), r.searched, r.ms);
        d.store_scan(&r.games).expect("store");
        d.store_away(&r.away).expect("store");
        println!("{} more with hours from a store, {} h", r.away.len(), r.away.iter().map(|g| g.steam_minutes).sum::<i64>() / 60);
        for g in &r.games {
            println!("{:8} {}{:42} {:18} {:28} {}", library::runs_from(g), if g.hidden { "(hidden) " } else { "" }, g.name, version::label(&g.version), g.studio, g.exe);
        }
        return;
    }
    let all = d.games().unwrap_or_default();
    if what == "setups" {
        let t = std::time::Instant::now();
        let v = setups::list(&s.setup_dirs);
        println!("{} setups, {} ms", v.len(), t.elapsed().as_millis());
        for x in v {
            println!("{:10} {} | {:?} | {}", format!("{:?}", x.kind), util::fmt_date(x.when), setups::status(&x, &all, &d.extracted()), x.name);
        }
        return;
    }
    for g in all.iter().filter(|g| g.installed && (name == "*" || g.name.to_lowercase().contains(&name.to_lowercase()))) {
        println!("== {} ({})", g.name, g.install_dir);
        let hits = saves::find(g);
        if what == "saves" {
            for h in &hits {
                println!("   {:?} | {} | {} files, {} | {}", h.grade, h.label(), h.files, util::fmt_bytes(h.bytes), h.why);
            }
            if hits.is_empty() {
                println!("   NOT FOUND");
            }
        } else {
            let c = uninstall::Ctx::new(g, &all, level.parse().unwrap_or(1), s.game_dirs.iter().chain(&s.setup_dirs).cloned().chain([s.backup_dir.clone()]).collect(), s.setup_dirs.clone());
            let t = std::time::Instant::now();
            for i in uninstall::scan_registry(&c) {
                println!("   R {} | {} | {}", i.target.parts().join("\\"), i.why, if i.sure { "" } else { "CHECK" });
            }
            println!("   registry took {} ms", t.elapsed().as_millis());
            let p: Vec<_> = hits.iter().filter(|h| h.grade > saves::Grade::SettingsOnly).flat_map(|h| h.paths.clone()).collect();
            for i in uninstall::scan_files(&c, &p, true) {
                println!("   F {} | {} | {} | {}", i.target.parts().join("\\"), i.why, i.detail, if i.sure { "" } else { "CHECK" });
            }
        }
    }
}
