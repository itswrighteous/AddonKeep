//! A safe first test of "Download to staging" against the real CurseForge, without the window.
//!
//!   cargo run --release -p addon-core --example stagecheck -- <project id> [game] [game version] [installed folder name]
//!
//! It makes a throwaway AddOns folder in the temp directory holding one fake installed addon
//! (version 0.0.1) with that project ID, checks CurseForge for its newest release, downloads that
//! one file into `stagecheck-staging` (next to where you run it) and inspects it. Nothing is
//! unpacked or installed, and your real AddOns folder is never looked at. The browser uses its own
//! profile (`stagecheck-browser-profile`) and is closed and verified at the end. Log:
//! `stagecheck-report.txt`.

use addon_core::cfcheck::{Config, Session, Shared};
use addon_core::curseforge::Target;
use addon_core::source::Overrides;
use addon_core::update::{self, Cache};
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(id) = args.first().cloned() else {
        eprintln!("Usage: stagecheck <project id> [game, e.g. forever] [game version, e.g. 1.15.1] [installed folder name, default Throwaway]");
        std::process::exit(2);
    };
    let game = args.get(1).cloned().unwrap_or_else(|| "forever".into());
    let target = Target { game: game.clone(), game_version: args.get(2).cloned().unwrap_or_default(), allow_beta: false };
    let folder = args.get(3).cloned().unwrap_or_else(|| "Throwaway".into()); // a real package's installed folder carries its real name
    let cwd = std::env::current_dir().unwrap_or_default();
    let (staging, profile) = (cwd.join("stagecheck-staging"), cwd.join("stagecheck-browser-profile"));
    let addons = std::env::temp_dir().join(format!("stagecheck-addons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&addons);
    std::fs::create_dir_all(addons.join(&folder)).unwrap();
    std::fs::write(addons.join(&folder).join(format!("{folder}.toc")), format!("## Title: Throwaway\n## Version: 0.0.1\n## X-Curse-Project-ID: {id}\n")).unwrap();

    let shared = Arc::new(Shared::default());
    let mut session = Session::new(Config::new(profile, std::env::var("ADDON_BROWSER").unwrap_or_default()), shared.clone());
    let flavors = vec!["Forever".to_string()];
    let (overrides, mut cache) = (Overrides::default(), Cache::default());
    let now = addon_core::packages::now_unix();

    println!("Checking CurseForge project {id} ({})...", target.scope());
    let mut ok = false;
    match update::check_curseforge(&mut session, &addons, &flavors, &game, &target, &folder, &overrides, &mut cache, true, now) {
        Ok(info) => {
            println!("Check: {} (latest: {})", info.status, info.latest.as_ref().map(|l| l.tag.as_str()).unwrap_or("none"));
            if info.latest.is_some() {
                println!("Downloading it into {} ...", staging.display());
                match update::stage_curseforge(&mut session, &addons, &flavors, &game, &folder, &overrides, &cache, &staging, now) {
                    Ok(s) => {
                        ok = true;
                        println!("Staged: {} ({} bytes, sha256 {})", s.file_name, s.size, s.sha256);
                        println!("From:   {}", s.url);
                        println!("Verdict: {}", s.inspection.verdict);
                        for f in &s.inspection.folders {
                            println!("  folder {:<28} {:>3} files  version {:?}  interface {:?}  toc {:?}", f.name, f.files, f.version, f.interface, f.toc);
                        }
                        for b in &s.inspection.blockers {
                            println!("  BLOCKED: {b}");
                        }
                        for w in &s.inspection.warnings {
                            println!("  warning: {w}");
                        }
                    }
                    Err(e) => println!("Download failed: {e}"),
                }
            }
        }
        Err(e) => println!("Check failed: {e}"),
    }
    let cleanup = session.close();
    match &cleanup {
        Some(c) => println!("Browser close: verified={} - {}", c.verified, c.text),
        None => println!("No browser was started."),
    }
    let _ = std::fs::write("stagecheck-report.txt", session.report.join("\n"));
    let _ = std::fs::remove_dir_all(&addons);
    println!("Report written to stagecheck-report.txt");
    std::process::exit(if ok && cleanup.map(|c| c.verified).unwrap_or(true) { 0 } else { 1 });
}
