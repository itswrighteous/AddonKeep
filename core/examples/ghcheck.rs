//! A safe test of GitHub updates against the real GitHub, without the window.
//!
//!   cargo run --release -p addon-core --example ghcheck -- <owner/repo> [game version, e.g. 1.60.1] [--download <addon folder>]
//!
//! Asks GitHub's public API for the repository's releases (no login), reads the newest stable release
//! and says which of its files the app would use for the game version you give.
//! With `--download <folder>` it then does the whole update in a THROWAWAY AddOns folder (in the temp
//! directory) that holds a fake old version of `<folder>` naming this repository: check, download the
//! release file chosen by its release.json, inspect, install (backup first), undo, and checks that the
//! throwaway folder is byte-for-byte as before. Everything it made is removed at the end. No real AddOns
//! folder is read or changed.

use addon_core::install::{self, Places};
use addon_core::net::Client;
use addon_core::source::Overrides;
use addon_core::update::{self, Cache};
use std::path::Path;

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
    let Some(repo) = args.first().cloned() else {
        eprintln!("Usage: ghcheck <owner/repo> [game version] [--download <addon folder>]");
        std::process::exit(2);
    };
    let game_version = args.get(1).filter(|a| !a.starts_with("--")).cloned().unwrap_or_default();
    let download = args.iter().position(|a| a == "--download").and_then(|i| args.get(i + 1)).cloned();
    let flavors = vec!["Forever".to_string(), "Camelot".to_string(), "Mainline".to_string()];
    let api = Client::github();

    let checked = match update::fetch(&api, "https://api.github.com", &repo, false, &flavors, 0) {
        Ok(c) => c,
        Err(e) => {
            println!("GitHub: {e}");
            std::process::exit(1);
        }
    };
    let Some(rel) = checked.release else {
        println!("No usable release: {}", checked.note.unwrap_or_default());
        return;
    };
    println!("Newest stable release: {} ({})", rel.tag, rel.url);
    for z in &rel.zips {
        println!("  {:<48} {:>10} bytes  {}", z.name, z.size, if z.url.is_empty() { "(no address)" } else { "address ok" });
    }
    match update::wanted_interface(&game_version) {
        Some(n) => println!("Game version {game_version} = interface {n}"),
        None => println!("No game version given (three numbers, like 1.60.1): a release.json cannot be matched."),
    }
    let Some(folder) = download else { return };

    // ---- the whole update, in a throwaway world ----
    let world = std::env::temp_dir().join(format!("ghcheck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&world);
    let (addons, backups, staging, journal) = (world.join("WoW/_forever_/Interface/AddOns"), world.join("backups"), world.join("staging"), world.join("config/installs.json"));
    std::fs::create_dir_all(addons.join(&folder)).unwrap();
    std::fs::write(addons.join(&folder).join(format!("{folder}.toc")), format!("## Title: {folder} (old)\n## Version: v1\n## X-Github: {repo}\n")).unwrap();
    std::fs::write(addons.join(&folder).join("old-only.lua"), "-- only in the old version").unwrap();
    std::fs::create_dir_all(addons.join("SomethingElse")).unwrap();
    std::fs::write(addons.join("SomethingElse/SomethingElse.toc"), "## Version: 9\n").unwrap();
    let before = snapshot(&addons);
    let (overrides, mut cache) = (Overrides::default(), Cache::default());
    let now = addon_core::packages::now_unix();

    let info = update::check_addon(&api, "https://api.github.com", &addons, &flavors, "forever", &folder, false, &overrides, &mut cache, true, now).unwrap_or_else(|e| panic!("check failed: {e}"));
    println!("Check: {} (installed v1, latest {})", info.status, info.latest.as_ref().map(|l| l.tag.as_str()).unwrap_or("?"));
    let t = std::time::Instant::now();
    let staged = update::stage_github(&api, &Client::github_files(), "https://api.github.com", &addons, &flavors, "forever", &game_version, &folder, &overrides, &cache, &staging, now)
        .unwrap_or_else(|e| panic!("download failed: {e}"));
    println!("Downloaded and staged {} as {} ({} bytes, sha256 {}) in {:.1} s", staged.file_name, staged.id, staged.size, &staged.sha256[..16], t.elapsed().as_secs_f64());
    println!("Inspection: {}", staged.inspection.verdict);
    for f in &staged.inspection.folders {
        println!("  folder {:<32} {:>4} files  version {:?}  interface {:?}", f.name, f.files, f.version, f.interface);
    }
    for b in &staged.inspection.blockers {
        println!("  BLOCKED: {b}");
    }
    for w in &staged.inspection.warnings {
        println!("  warning: {w}");
    }
    let at = Places { addons: &addons, backups: &backups, staging: &staging, journal: &journal };
    let t = std::time::Instant::now();
    let r = install::install(&at, "forever", &flavors, &staged.id, now).unwrap_or_else(|e| panic!("install failed: {e}"));
    println!("Installed {} folders, {} files in {:.2} s (replaced {:?}, added {} new); version {:?} -> {:?}", r.installed.len(), r.files, t.elapsed().as_secs_f64(), r.replaced, r.added.len(), r.version_before, r.version_after);
    assert!(!addons.join(&folder).join("old-only.lua").exists(), "the folder is replaced whole");
    let u = install::undo(&at, "forever", &r.journal_id, now + 1).unwrap_or_else(|e| panic!("undo failed: {e}"));
    println!("Undone: restored {:?}, removed {} added folders, kept {:?}", u.restored, u.removed.len(), u.kept);
    let after = snapshot(&addons);
    assert!(before == after, "the throwaway AddOns folder is not as it was");
    println!("OK: the throwaway AddOns folder is byte-for-byte as before ({} entries).", after.len());
    let _ = std::fs::remove_dir_all(&world);
}
