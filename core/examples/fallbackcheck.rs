//! Checks that a browser that won't start is skipped and the next one found is used (1.0.2).
//!
//!   cargo run --release -p addon-core --example fallbackcheck
//!
//! Makes a fake "brave.exe" in a temp folder (a copy of Windows' where.exe, which exits at once), sets it as the chosen
//! browser, and reads one small public CurseForge project page. EXPECTED: the fake fails, the real browser on this PC
//! is started instead, the page is read, and the browser closes verified. Touches only temp folders.

use addon_core::cfcheck::{Config, Session, Shared};
use addon_core::curseforge::Target;
use std::sync::Arc;

fn main() {
    let dir = std::env::temp_dir().join(format!("fallbackcheck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("fake")).unwrap();
    let fake = dir.join("fake").join("brave.exe");
    std::fs::copy(r"C:\Windows\System32\where.exe", &fake).expect("copy where.exe");
    let mut session = Session::new(Config::new(dir.join("profile"), fake.to_string_lossy().into_owned()), Arc::new(Shared::default()));
    let target = Target { game: "forever".into(), game_version: "1.15.1".into(), allow_beta: false };
    match session.read_project("324944", None, &target) {
        Ok(r) => println!("OK: read {} with {} (the fake was skipped)", r.project_name, session.browser_name()),
        Err(e) => println!("FAILED: {e:?}"),
    }
    let c = session.close();
    println!("browser closed: {:?}", c.map(|c| c.verified));
    for line in session.report.iter().filter(|l| l.contains("failed to start") || l.contains("browser:")) {
        println!("  {line}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
