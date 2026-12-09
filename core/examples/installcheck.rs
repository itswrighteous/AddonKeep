//! A safe test of installing and "Restore previous version" with a real downloaded ZIP, without the
//! window and without your real AddOns folder.
//!
//!   cargo run --release -p addon-core --example installcheck -- <staging folder> <staged id>
//!
//! For example, after `stagecheck`:  installcheck stagecheck-staging curseforge-324944-9700946
//! It makes a throwaway AddOns folder (in the temp directory) holding an "old version" of each
//! folder in the ZIP plus one unrelated addon, installs the staged file there (backup first), checks
//! the result, undoes it, checks that everything is exactly as before, and removes the throwaway
//! folders. The staged file itself is only read.

use addon_core::install::{self, Journal, Places};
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(staging), Some(id)) = (args.first().map(PathBuf::from), args.get(1).cloned()) else {
        eprintln!("Usage: installcheck <staging folder> <staged id>");
        std::process::exit(2);
    };
    let staged = stage::read_manifest(&staging, &id).unwrap_or_else(|e| panic!("{e}"));
    let world = std::env::temp_dir().join(format!("installcheck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&world);
    let (addons, backups, journal) = (world.join("World of Warcraft/_forever_/Interface/AddOns"), world.join("backups"), world.join("config/installs.json"));
    // an "old version" of every folder the ZIP has, plus an unrelated addon
    for f in &staged.inspection.folders {
        std::fs::create_dir_all(addons.join(&f.name)).unwrap();
        std::fs::write(addons.join(&f.name).join(format!("{}.toc", f.name)), "## Title: old\n## Version: 0.0.1\n").unwrap();
        std::fs::write(addons.join(&f.name).join("old-only.lua"), "-- only in the old version").unwrap();
    }
    std::fs::create_dir_all(addons.join("SomethingElse")).unwrap();
    std::fs::write(addons.join("SomethingElse/SomethingElse.toc"), "## Version: 9\n").unwrap();
    let before = snapshot(&addons);
    let at = Places { addons: &addons, backups: &backups, staging: &staging, journal: &journal };

    println!("Installing {} ({}) into a throwaway AddOns folder...", staged.file_name, id);
    let t = std::time::Instant::now();
    let r = install::install(&at, &staged.profile, &["Forever".to_string()], &id, addon_core::packages::now_unix()).unwrap_or_else(|e| panic!("install failed: {e}"));
    println!("  installed {:?}, replaced {:?}, added {:?}, {} files in {:.2} s", r.installed, r.replaced, r.added, r.files, t.elapsed().as_secs_f64());
    println!("  version {:?} -> {:?}; backup {:?}", r.version_before, r.version_after, r.backup_id);
    for f in &r.installed {
        assert!(!addons.join(f).join("old-only.lua").exists(), "{f} was replaced whole");
    }
    assert!(addons.join("SomethingElse/SomethingElse.toc").exists());
    assert!(!addons.parent().unwrap().join(install::WORK).exists(), "work folder removed");
    let entry = Journal::load(&journal).unwrap().entries.pop().unwrap();
    assert_eq!(entry.status, "installed");

    println!("Restoring the previous version...");
    let u = install::undo(&at, &staged.profile, &r.journal_id, addon_core::packages::now_unix()).unwrap_or_else(|e| panic!("undo failed: {e}"));
    println!("  restored {:?}, removed {:?}, kept {:?}, safety copies {:?}", u.restored, u.removed, u.kept, u.safety_ids);
    let after = snapshot(&addons);
    assert_eq!(before.len(), after.len(), "same number of files and folders");
    assert!(before == after, "every file is byte-for-byte as before");
    println!("OK: the throwaway AddOns folder is byte-for-byte as it was before the install ({} entries).", after.len());
    let _ = std::fs::remove_dir_all(&world);
}
