//! A safe test of "Install from ZIP" with a real ZIP file from this PC, without the window and without
//! your real AddOns folder.
//!
//!   cargo run --release -p addon-core --example zipcheck -- <path to an addon .zip>
//!
//! It makes a throwaway AddOns folder (in the temp directory) with an "old version" of each folder the
//! ZIP holds plus an unrelated addon, copies the ZIP into a throwaway staging folder, prints the plan,
//! installs it, undoes it, and checks that the throwaway folder is byte-for-byte as it was and that your
//! ZIP file was not changed. Everything it made is removed at the end.

use addon_core::install::{self, Places};
use addon_core::stage;
use std::path::{Path, PathBuf};

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn go(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                out.push((rel + "/", Vec::new()));
                go(base, &p, out);
            } else {
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    go(dir, dir, &mut out);
    out
}

fn main() {
    let Some(zip) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("Usage: zipcheck <path to an addon .zip>");
        std::process::exit(2);
    };
    let original = std::fs::read(&zip).unwrap_or_else(|e| panic!("can't read {}: {e}", zip.display()));
    let world = std::env::temp_dir().join(format!("zipcheck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&world);
    let (addons, backups, staging, journal) = (world.join("WoW/_forever_/Interface/AddOns"), world.join("backups"), world.join("staging"), world.join("config/installs.json"));
    std::fs::create_dir_all(&addons).unwrap();
    let flavors = vec!["Forever".to_string()];

    // learn the folder names from the ZIP, then make an "old version" of each
    let probe = stage::stage_local(&zip, &staging, &addons, &flavors, "forever", 1).unwrap_or_else(|e| panic!("{e}"));
    for f in &probe.inspection.folders {
        std::fs::create_dir_all(addons.join(&f.name)).unwrap();
        std::fs::write(addons.join(&f.name).join(format!("{}.toc", f.name)), "## Version: 0.0.1\n").unwrap();
        std::fs::write(addons.join(&f.name).join("old-only.lua"), "-- only in the old version").unwrap();
    }
    std::fs::create_dir_all(addons.join("SomethingElse")).unwrap();
    std::fs::write(addons.join("SomethingElse/SomethingElse.toc"), "## Version: 9\n").unwrap();
    let before = snapshot(&addons);

    let staged = stage::stage_local(&zip, &staging, &addons, &flavors, "forever", 2).unwrap();
    let plan = install::plan_zip(&staged, &addons, &flavors);
    println!("Staged {} as {} ({} bytes), verdict {}", staged.file_name, staged.id, staged.size, staged.inspection.verdict);
    for f in &plan.folders {
        println!("  {:<24} {:<10} {:?} -> {:?}", f.name, f.kind, f.installed_version, f.zip_version);
    }
    for n in &plan.needs_ok {
        println!("  ! {n}");
    }
    assert!(plan.can_install, "{:?}", staged.inspection.blockers);

    let at = Places { addons: &addons, backups: &backups, staging: &staging, journal: &journal };
    let t = std::time::Instant::now();
    let r = install::install(&at, "forever", &flavors, &staged.id, 3).unwrap_or_else(|e| panic!("install failed: {e}"));
    println!("Installed {:?} ({} files) in {:.2} s; backup {:?}", r.installed, r.files, t.elapsed().as_secs_f64(), r.backup_id);
    let u = install::undo(&at, "forever", &r.journal_id, 4).unwrap_or_else(|e| panic!("undo failed: {e}"));
    println!("Undone: restored {:?}, removed {:?}", u.restored, u.removed);
    let after = snapshot(&addons);
    assert!(before == after, "the throwaway AddOns folder is not as it was");
    assert_eq!(std::fs::read(&zip).unwrap(), original, "your ZIP file was changed");
    println!("OK: the throwaway AddOns folder is byte-for-byte as before ({} entries) and your ZIP is unchanged.", after.len());
    let _ = std::fs::remove_dir_all(&world);
}
