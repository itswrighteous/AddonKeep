//! Starts the app's own browser on a profile folder, loads one CurseForge page and says whether the browser check showed.
//! Usage: cargo run --release -p addon-core --example startcheck -- <profile folder>
use addon_core::cfcheck::{Config, Session, Shared};
use std::sync::Arc;

fn main() {
    let Some(profile) = std::env::args().nth(1) else { return println!("give the profile folder") };
    let mut s = Session::new(Config::new(profile.into(), String::new()), Arc::new(Shared::default()));
    let r = s.open("https://www.curseforge.com/wow/addons", &|snap, _| snap["ready"] == "complete");
    match r {
        Ok(snap) => println!("page loaded: title {:?}", snap["title"]),
        Err(e) => println!("failed: {}", addon_core::update::cf_error_text(e, addon_core::cfcheck::CHALLENGE_TIMEOUT.as_secs())),
    }
    println!("{}", s.report.join("\n"));
    println!("closed: {:?}", s.close().map(|c| c.text));
}
