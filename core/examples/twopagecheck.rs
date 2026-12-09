//! Two CurseForge pages at once, the way the app runs them (two browsers, two profiles), and what the window watcher saw.
//!
//!   cargo run --release -p addon-core --example twopagecheck -- [profile-1] [profile-2]
//!
//! Reads two small public projects in parallel and prints each browser's report lines about starting and the watcher.
use addon_core::cfcheck::{Config, Session, Shared};
use addon_core::curseforge::Target;
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tmp = std::env::temp_dir();
    let p1 = args.first().map(std::path::PathBuf::from).unwrap_or_else(|| tmp.join("twopage-1"));
    let p2 = args.get(1).map(std::path::PathBuf::from).unwrap_or_else(|| tmp.join("twopage-2"));
    let run = |profile: std::path::PathBuf, id: &'static str| {
        std::thread::spawn(move || {
            let mut s = Session::new(Config::new(profile, String::new()), Arc::new(Shared::default()));
            let t = Target { game: "forever".into(), game_version: "1.15.1".into(), allow_beta: false };
            let r = s.read_project(id, None, &t).map(|r| r.project_name).map_err(|e| format!("{e:?}"));
            let c = s.close();
            (id, r, c.map(|c| c.window_sightings), s.report.clone())
        })
    };
    let (a, b) = (run(p1, "324944"), run(p2, "2154"));
    for h in [a, b] {
        let (id, r, seen, report) = h.join().unwrap();
        println!("project {id}: {r:?}, sightings {seen:?}");
        for l in report.iter().filter(|l| l.contains("launch") || l.contains("window") || l.contains("start")) {
            println!("   {}", l.chars().take(260).collect::<String>());
        }
    }
}
