//! Measures whether the app's own browser window ever shows on screen by itself.
//!
//!   cargo run --release -p addon-core --example flashcheck -- [runs] [seconds-each]
//!
//! Starts the browser the way the app does (its own throw-away profile in the temp folder, off-screen working
//! window), keeps it open a moment, closes it, and prints what the look-only window watcher saw each time:
//! how often a window of it was visible on a display or had the focus without being asked for. Opens no
//! page; touches only that temp profile. Needs Brave, Edge or Chrome.

use addon_core::browser::{find_browser, Browser};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runs: u32 = args.first().and_then(|a| a.parse().ok()).unwrap_or(10);
    let secs: u64 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(2);
    let fixed = args.get(2).map(std::path::PathBuf::from); // a profile folder to reuse (kept), e.g. the app's own
    let Some((path, name)) = find_browser("") else {
        eprintln!("{}", addon_core::browser::NO_BROWSER);
        std::process::exit(1);
    };
    println!("{name} ({}), {runs} start(s), {secs} s each", path.display());
    let (mut sightings, mut bad) = (0u32, 0u32);
    for n in 1..=runs {
        let profile = fixed.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("addon-flashcheck-{}-{n}", std::process::id())));
        let mut b = Browser::new(path.clone(), name.clone(), profile.clone());
        let started = b.start();
        std::thread::sleep(Duration::from_secs(secs));
        let c = b.close(true);
        if fixed.is_none() {
            let _ = std::fs::remove_dir_all(&profile);
        }
        let trace: Vec<&String> = b.trace.iter().filter(|l| l.contains("window watcher")).collect();
        println!("run {n:>2}: start {} | sightings {} | closed verified: {} | {}", if started.is_ok() { "ok" } else { "FAILED" }, c.window_sightings, c.verified, trace.first().map(|s| s.as_str()).unwrap_or("(no watcher line)"));
        sightings += c.window_sightings;
        if started.is_err() || !c.verified {
            bad += 1;
        }
    }
    println!("total: {sightings} sighting(s) in {runs} start(s); {bad} run(s) that did not start or close cleanly");
}
