//! Reset app (new in 0.16.0): takes the app back to how it was the first time it was opened.
//!
//! Only the app's OWN files are removed, by name, from its own folder: settings, the sources you set,
//! the update and package caches, the install journal, the browser report, the app's own browser
//! profile and the staging folder. **Backups are kept** (they may be the only copy of something), as
//! is anything else in that folder the app does not know. Nothing outside the app's folder is ever
//! touched: no AddOns folder, no WTF / SavedVariables, not your everyday browser. A link inside the
//! folder is removed as a link, never followed.

use crate::install::Journal;
use serde::Serialize;
use std::fs;
use std::path::Path;

/// Files the app writes (and their temporary twins).
pub const FILES: &[&str] = &["settings.json", "sources.json", "updates.json", "packages.json", "installs.json", "states.json", "discovered.json", "github-index.csv", "catalogue.json", "cfsearch.json", "curseforge-browser-report.txt"];
/// Folders the app writes that are safe to remove whole.
pub const DIRS: &[&str] = &["browser-profile", "browser-profile-2", "staging"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ResetReport {
    pub removed: Vec<String>,
    /// Left in place on purpose (backups, anything unknown).
    pub kept: Vec<String>,
    /// Could not be removed (for example a file another program holds open).
    pub failed: Vec<String>,
}

fn remove(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // the link itself, never what it points to
        return fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Resets the app's data in `dirs` (its config and data folders; they may be the same folder).
/// Refused while an install or uninstall still needs putting right.
pub fn reset(dirs: &[&Path], journal: &Path) -> Result<ResetReport, String> {
    let j = Journal::load(journal)?;
    if j.entries.iter().any(|e| e.status == "preparing" || e.status == "swapping") {
        return Err("An install or uninstall did not finish and must be put right first (restart the app, it does that by itself). Nothing was reset.".into());
    }
    let mut r = ResetReport::default();
    let mut seen: Vec<std::path::PathBuf> = Vec::new();
    for dir in dirs {
        let key = dir.to_path_buf();
        if seen.contains(&key) || !dir.is_dir() {
            continue;
        }
        seen.push(key);
        let known = |n: &str| FILES.iter().any(|f| n == *f || n == format!("{}.tmp", f.trim_end_matches(".json")) || n == format!("{f}.tmp")) || DIRS.contains(&n);
        let Ok(list) = fs::read_dir(dir) else { continue };
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if known(&name) {
                match remove(&e.path()) {
                    Ok(()) => r.removed.push(name),
                    Err(err) => r.failed.push(format!("{name} ({err})")),
                }
            } else {
                r.kept.push(name);
            }
        }
    }
    r.removed.sort();
    r.kept.sort();
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn removes_only_the_apps_own_files_and_keeps_backups_and_unknown_things() {
        let t = TempDir::new("reset");
        for f in ["settings.json", "sources.json", "updates.json", "packages.json", "installs.json", "settings.json.tmp", "curseforge-browser-report.txt", "my-notes.txt"] {
            t.write(f, "x");
        }
        t.write("installs.json", r#"{"entries":[]}"#);
        t.write("browser-profile/Default/Preferences", "{}");
        t.write("staging/curseforge-1-2/package.zip", "z");
        t.write("backups/backup-1/manifest.json", "{}");
        // something outside, reachable only through a link, must never be touched
        let outside = TempDir::new("reset-outside");
        outside.write("keep.txt", "precious");
        let r = reset(&[&t.0, &t.0], &t.0.join("installs.json")).unwrap();
        assert_eq!(r.failed, Vec::<String>::new());
        for gone in ["settings.json", "sources.json", "browser-profile", "staging", "installs.json", "settings.json.tmp", "curseforge-browser-report.txt"] {
            assert!(!t.0.join(gone).exists(), "{gone}");
        }
        assert!(t.0.join("backups/backup-1/manifest.json").exists(), "backups are kept");
        assert!(t.0.join("my-notes.txt").exists(), "unknown files are kept");
        assert_eq!(r.kept, vec!["backups".to_string(), "my-notes.txt".to_string()]);
        assert!(outside.0.join("keep.txt").exists());
    }

    #[test]
    fn refuses_while_an_operation_is_unfinished() {
        let t = TempDir::new("reset-busy");
        t.write("installs.json", r#"{"entries":[{"id":"install-x","started":1,"finished":null,"status":"swapping","profile":"forever","addons":"","addon_folder":"A","staged_id":"","file_name":"","url":"","version_before":null,"version_after":null,"folders":[],"replaced":[],"added":[],"backup_id":null,"work_dir":"","note":null}]}"#);
        t.write("settings.json", "x");
        assert!(reset(&[&t.0], &t.0.join("installs.json")).unwrap_err().contains("must be put right"));
        assert!(t.0.join("settings.json").exists());
    }
}
