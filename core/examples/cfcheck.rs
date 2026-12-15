//! A first, safe test of the CurseForge browser reading, without the window.
//!
//!   cargo run --release -p addon-core --example cfcheck -- <project id> [game] [game version]
//!
//! For example:  cfcheck 324944 forever 1.15.1
//! It starts the browser in its own profile (a folder called `cfcheck-browser-profile` next to
//! where you run it; your everyday profile is never touched), reads that project's newest files,
//! prints what it would offer, closes the browser and checks that every process of it is gone.
//! The full log is written to `curseforge-browser-report.txt`. If CurseForge shows a browser
//! check, the program says so and waits; press Enter to open the window yourself.

use addon_core::cfcheck::{Config, Session, Shared};
use addon_core::curseforge::{self as cf, Target};
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(id) = args.first().cloned() else {
        eprintln!("Usage: cfcheck <project id> [game, e.g. forever] [game version, e.g. 1.15.1]");
        std::process::exit(2);
    };
    let target = Target { game: args.get(1).cloned().unwrap_or_else(|| "forever".into()), game_version: args.get(2).cloned().unwrap_or_default(), allow_beta: false };
    let shared = Arc::new(Shared::default());
    let profile = std::env::current_dir().unwrap_or_default().join("cfcheck-browser-profile");
    let mut session = Session::new(Config::new(profile, std::env::var("ADDON_BROWSER").unwrap_or_default()), shared.clone());

    // Prints what the browser is doing, and lets Enter open the window on request.
    let watcher = shared.clone();
    std::thread::spawn(move || {
        let mut last = String::new();
        loop {
            let s = watcher.snapshot();
            if s.text != last && !s.text.is_empty() {
                println!("[browser] {}", s.text);
                if s.state == "challenge" {
                    println!("          (press Enter here to open the browser window and finish the check yourself)");
                }
                last = s.text.clone();
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    let asker = shared.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        // Ok(0) means input is closed or absent (no keyboard, redirected): stop, never treat it as Enter.
        while matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
            asker.request_window(true);
            line.clear();
        }
    });

    println!("Reading CurseForge project {id} ({})...", target.scope());
    match session.read_project(&id, None, &target) {
        Ok(read) => {
            println!("Project: {} (page name: {})", read.project_name, read.slug);
            for r in read.releases.iter().take(8) {
                println!("  {:<8} {:<30} {} {:?} {:?}", r.channel, r.name, r.date, r.versions, r.flavors);
            }
            let chosen = cf::choose(&read.releases, &target, &read.notes);
            match chosen.release {
                Some(r) => println!("Would offer: {} ({})", r.name, r.url),
                None => println!("Would offer nothing. {}", chosen.note),
            }
        }
        Err(e) => println!("Failed: {}", addon_core::update::cf_error_text(e, addon_core::cfcheck::CHALLENGE_TIMEOUT.as_secs())),
    }
    let cleanup = session.close();
    match &cleanup {
        Some(c) => println!("Browser close: verified={} - {}", c.verified, c.text),
        None => println!("No browser was started."),
    }
    let _ = std::fs::write("curseforge-browser-report.txt", session.report.join("\n"));
    println!("Report written to curseforge-browser-report.txt");
    std::process::exit(if cleanup.map(|c| c.verified).unwrap_or(true) { 0 } else { 1 });
}
