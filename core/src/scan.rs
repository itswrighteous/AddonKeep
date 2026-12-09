//! Walks an AddOns folder and reads each addon's .toc file. Read-only: nothing is written,
//! downloaded or changed.

use crate::toc::{strip_formatting, Toc};
use std::fs;
use std::io;
use std::path::Path;

/// Why a particular .toc file was the one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TocKind {
    /// `<Folder>_<Flavor>.toc` or `<Folder>-<Flavor>.toc` for one of the flavors given.
    Flavor(String),
    /// The plain `<Folder>.toc`.
    Plain,
}

/// What we learned about one addon folder. `None` means the value is unknown, either
/// because the .toc file doesn't have it or because there was no .toc file to read.
#[derive(Debug, Clone, Default)]
pub struct Addon {
    pub folder: String,
    /// The .toc file that was read, and why it was chosen.
    pub toc_file: Option<String>,
    pub toc_kind: Option<TocKind>,
    /// Other .toc files in the same folder that were NOT read.
    pub other_tocs: Vec<String>,
    pub title: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
    pub interface: Option<String>,
    pub curse_id: Option<String>,
    pub wowi_id: Option<String>,
    pub wago_id: Option<String>,
    /// Sources named in the .toc (GitHub, CurseForge, WoWInterface, Wago), best first.
    pub sources: Vec<crate::source::Source>,
    /// Anything the user should know about how these values were obtained.
    pub notes: Vec<String>,
}

/// Reads one addon folder inside `addons_dir`.
pub fn scan_one(addons_dir: &Path, folder: &str, flavors: &[String]) -> Addon {
    scan_folder(folder, &addons_dir.join(folder), flavors)
}

/// Scan every subfolder of `addons_dir`, sorted by folder name (case-insensitive).
///
/// `flavors` is the explicit, ordered list of flavor suffixes to look for (for example
/// `["Forever", "Camelot"]`). It is never guessed from the folder's location.
pub fn scan(addons_dir: &Path, flavors: &[String]) -> io::Result<Vec<Addon>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(addons_dir)? {
        let entry = entry?;
        let path = entry.path();
        // `is_dir` follows links, so junctions and symlinked addon folders are included.
        if path.is_dir() {
            folders.push((entry.file_name().to_string_lossy().into_owned(), path));
        }
    }
    folders.sort_by_key(|(name, _)| name.to_lowercase());

    Ok(folders
        .into_iter()
        .map(|(name, path)| scan_folder(&name, &path, flavors))
        .collect())
}

/// Choose which .toc file to read.
///
/// 1. The first flavor in the list that has a file: `<Folder>_<Flavor>.toc` or
///    `<Folder>-<Flavor>.toc`. Flavor files are preferred over the plain file because
///    the plain file is sometimes only a stub for clients the addon doesn't support.
/// 2. Otherwise the plain `<Folder>.toc`.
/// 3. Otherwise nothing. We never read a file just because it exists: a .toc whose name
///    doesn't match the folder isn't loaded by the game either.
///
/// Names are matched ignoring upper/lower case.
fn pick_toc(folder: &str, tocs: &[String], flavors: &[String]) -> Option<(usize, TocKind)> {
    let lower: Vec<String> = tocs.iter().map(|n| n.to_lowercase()).collect();
    let find = |wanted: String| lower.iter().position(|n| *n == wanted.to_lowercase());

    for flavor in flavors {
        for sep in ['_', '-'] {
            if let Some(i) = find(format!("{folder}{sep}{flavor}.toc")) {
                return Some((i, TocKind::Flavor(flavor.clone())));
            }
        }
    }
    find(format!("{folder}.toc")).map(|i| (i, TocKind::Plain))
}

fn scan_folder(folder: &str, path: &Path, flavors: &[String]) -> Addon {
    let mut addon = Addon {
        folder: folder.to_string(),
        ..Default::default()
    };

    let entries = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(e) => {
            addon.notes.push(format!("Could not read the folder: {e}"));
            return addon;
        }
    };

    let mut tocs: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.to_lowercase().ends_with(".toc"))
        .collect();
    tocs.sort_by_key(|n| n.to_lowercase());

    if tocs.is_empty() {
        addon.notes.push("No .toc file found in this folder.".to_string());
        return addon;
    }

    let Some((index, kind)) = pick_toc(folder, &tocs, flavors) else {
        addon.notes.push(format!(
            "No .toc file matches this folder for flavor(s) {} and there is no plain {folder}.toc. \
             .toc files present: {}.",
            if flavors.is_empty() { "(none given)".to_string() } else { flavors.join(", ") },
            tocs.join(", ")
        ));
        addon.other_tocs = tocs;
        return addon;
    };

    let chosen = tocs[index].clone();
    addon.other_tocs = tocs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != index)
        .map(|(_, n)| n.clone())
        .collect();
    if !addon.other_tocs.is_empty() {
        addon.notes.push(format!(
            "Other .toc files exist and were not read (their values may differ): {}.",
            addon.other_tocs.join(", ")
        ));
    }
    addon.toc_file = Some(chosen.clone());
    addon.toc_kind = Some(kind);

    let bytes = match fs::read(path.join(&chosen)) {
        Ok(b) => b,
        Err(e) => {
            addon.notes.push(format!("Could not read {chosen}: {e}"));
            return addon;
        }
    };

    let toc = Toc::parse(&String::from_utf8_lossy(&bytes));

    addon.title = field(&toc, "Title", &mut addon.notes).map(|v| strip_formatting(&v));
    addon.title = addon.title.filter(|t| !t.is_empty());

    addon.author = field(&toc, "Author", &mut addon.notes).map(|v| strip_formatting(&v));
    addon.author = addon.author.filter(|a| !a.is_empty());

    addon.interface = field(&toc, "Interface", &mut addon.notes);
    addon.curse_id = field(&toc, "X-Curse-Project-ID", &mut addon.notes);
    addon.wowi_id = field(&toc, "X-WoWI-ID", &mut addon.notes);
    addon.wago_id = field(&toc, "X-Wago-ID", &mut addon.notes);
    addon.sources = crate::source::detect(&toc);

    addon.version = field(&toc, "Version", &mut addon.notes);
    if let Some(v) = &addon.version {
        // Addons run straight from source control can have "@project-version@" left in
        // place of a real version. That is not a version, so it is shown as unknown.
        if v.starts_with('@') && v.ends_with('@') && v.len() > 1 {
            addon
                .notes
                .push(format!("Version is an unfilled placeholder ({v}), shown as unknown."));
            addon.version = None;
        }
    }

    addon
}

/// Look up a key and note it when the only values come with load conditions.
fn field(toc: &Toc, key: &str, notes: &mut Vec<String>) -> Option<String> {
    let f = toc.get(key)?;
    if f.conditional {
        notes.push(format!(
            "{key} only appears on lines with load conditions; showing the first one."
        ));
    }
    Some(f.value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    const WHATS_TRAINING: &str = include_str!("../tests/fixtures/WhatsTraining.toc");

    fn flavors(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn scans_a_mixed_addons_folder() {
        let tmp = TempDir::new("mixed");
        tmp.write("WhatsTraining/WhatsTraining.toc", WHATS_TRAINING);
        tmp.write(
            "BigWigs_Core/BigWigs_Core.toc",
            "## Title: BigWigs [Core]\n## Version: v1.0\n",
        );
        tmp.write(
            "BigWigs_Core/BigWigs_Core_Mainline.toc",
            "## Version: v9.9\n",
        );
        tmp.write("NoVersion/NoVersion.toc", "## Title: |cff00ff00Plain|r\n");
        tmp.write("Dev/Dev.toc", "## Title: Dev\n## Version: @project-version@\n");
        tmp.write("Empty/readme.txt", "no toc here");
        tmp.write("stray-file.txt", "not an addon folder");

        let addons = scan(&tmp.0, &flavors(&["Forever", "Camelot"])).unwrap();
        let names: Vec<&str> = addons.iter().map(|a| a.folder.as_str()).collect();
        assert_eq!(
            names,
            vec!["BigWigs_Core", "Dev", "Empty", "NoVersion", "WhatsTraining"]
        );

        let wt = addons.iter().find(|a| a.folder == "WhatsTraining").unwrap();
        assert_eq!(wt.title.as_deref(), Some("What's Training?"));
        assert_eq!(wt.version.as_deref(), Some("11.4.7"));
        assert_eq!(wt.author.as_deref(), Some("Sveng"));
        assert_eq!(wt.curse_id.as_deref(), Some("324944"));
        assert_eq!(wt.wowi_id.as_deref(), Some("25031"));
        assert_eq!(wt.toc_kind, Some(TocKind::Plain));

        // A flavor file that isn't in the list (Mainline) is listed but never read.
        let bw = addons.iter().find(|a| a.folder == "BigWigs_Core").unwrap();
        assert_eq!(bw.version.as_deref(), Some("v1.0"));
        assert_eq!(bw.title.as_deref(), Some("BigWigs [Core]"));
        assert_eq!(bw.other_tocs, vec!["BigWigs_Core_Mainline.toc"]);
        assert!(bw.notes.iter().any(|n| n.contains("not read")));

        // Missing version stays unknown instead of being guessed.
        let nv = addons.iter().find(|a| a.folder == "NoVersion").unwrap();
        assert_eq!(nv.title.as_deref(), Some("Plain"));
        assert_eq!(nv.version, None);

        // Unfilled placeholder is not shown as a version.
        let dev = addons.iter().find(|a| a.folder == "Dev").unwrap();
        assert_eq!(dev.version, None);
        assert!(dev.notes.iter().any(|n| n.contains("placeholder")));

        // A folder with no .toc is still listed, with a note.
        let empty = addons.iter().find(|a| a.folder == "Empty").unwrap();
        assert_eq!(empty.toc_file, None);
        assert!(empty.notes.iter().any(|n| n.contains("No .toc")));
    }

    /// Mirrors the layouts seen in a real _forever_ AddOns folder: a plain stub next to
    /// per-flavor files, a folder with no plain file, and a folder using "-" instead of "_".
    #[test]
    fn prefers_flavor_files_over_a_plain_stub() {
        let tmp = TempDir::new("flavors");
        tmp.write(
            "StubAddon/StubAddon.toc",
            "## Title: StubAddon game client not supported\n## Interface: 00000\n",
        );
        tmp.write(
            "StubAddon/StubAddon_Forever.toc",
            "## Title: StubAddon\n## Version: 10.0.0\n## Author: A. Author\n## Interface: 16001\n",
        );
        tmp.write(
            "StubAddon/StubAddon_Camelot.toc",
            "## Title: StubAddon\n## Version: 9.9.9\n## Interface: 16001\n",
        );
        tmp.write("StubAddon/StubAddon_Vanilla.toc", "## Version: 1.1.1\n");

        tmp.write(
            "DashAddon/DashAddon-Camelot.toc",
            "## Title: DashAddon\n## Version: 2.0\n## Interface: 16001\n",
        );
        tmp.write("DashAddon/DashAddon-Classic.toc", "## Version: 3.0\n");

        let addons = scan(&tmp.0, &flavors(&["Forever", "Camelot"])).unwrap();

        // First flavor in the list wins over both the plain stub and later flavors.
        let stub = addons.iter().find(|a| a.folder == "StubAddon").unwrap();
        assert_eq!(stub.toc_file.as_deref(), Some("StubAddon_Forever.toc"));
        assert_eq!(stub.toc_kind, Some(TocKind::Flavor("Forever".to_string())));
        assert_eq!(stub.title.as_deref(), Some("StubAddon"));
        assert_eq!(stub.version.as_deref(), Some("10.0.0"));
        assert_eq!(stub.author.as_deref(), Some("A. Author"));
        assert_eq!(
            stub.other_tocs,
            vec![
                "StubAddon.toc",
                "StubAddon_Camelot.toc",
                "StubAddon_Vanilla.toc"
            ]
        );

        // No plain file: the second flavor is found, using "-" as the separator.
        let dash = addons.iter().find(|a| a.folder == "DashAddon").unwrap();
        assert_eq!(dash.toc_file.as_deref(), Some("DashAddon-Camelot.toc"));
        assert_eq!(dash.toc_kind, Some(TocKind::Flavor("Camelot".to_string())));
        assert_eq!(dash.version.as_deref(), Some("2.0"));

        // Changing the order changes the pick; nothing is hard-wired.
        let swapped = scan(&tmp.0, &flavors(&["Camelot", "Forever"])).unwrap();
        let stub = swapped.iter().find(|a| a.folder == "StubAddon").unwrap();
        assert_eq!(stub.toc_file.as_deref(), Some("StubAddon_Camelot.toc"));
        assert_eq!(stub.version.as_deref(), Some("9.9.9"));

        // With no flavors given, only the plain file is used (here, the stub).
        let plain_only = scan(&tmp.0, &[]).unwrap();
        let stub = plain_only.iter().find(|a| a.folder == "StubAddon").unwrap();
        assert_eq!(stub.toc_kind, Some(TocKind::Plain));
        assert_eq!(stub.version, None);
    }

    #[test]
    fn matching_ignores_upper_and_lower_case() {
        let tmp = TempDir::new("case");
        tmp.write("MixedCase/mixedcase_forever.TOC", "## Version: 4.5\n");

        let addons = scan(&tmp.0, &flavors(&["forever"])).unwrap();
        assert_eq!(addons[0].toc_file.as_deref(), Some("mixedcase_forever.TOC"));
        assert_eq!(addons[0].version.as_deref(), Some("4.5"));
    }

    #[test]
    fn no_matching_toc_means_unknown_not_a_guess() {
        let tmp = TempDir::new("nomatch");
        // Only a flavor that wasn't asked for, and a file that doesn't match the folder.
        tmp.write("OnlyVanilla/OnlyVanilla_Vanilla.toc", "## Version: 7\n");
        tmp.write("Odd/Other.toc", "## Title: Odd\n## Version: 3\n");

        let addons = scan(&tmp.0, &flavors(&["Forever", "Camelot"])).unwrap();
        assert_eq!(addons.len(), 2);
        for a in &addons {
            assert_eq!(a.toc_file, None, "{} should not read any file", a.folder);
            assert_eq!(a.version, None);
            assert!(a.notes.iter().any(|n| n.contains("No .toc file matches")));
        }
        // The note lists what is present so nothing is hidden.
        let ov = addons.iter().find(|a| a.folder == "OnlyVanilla").unwrap();
        assert_eq!(ov.other_tocs, vec!["OnlyVanilla_Vanilla.toc"]);
        assert!(ov.notes[0].contains("OnlyVanilla_Vanilla.toc"));
    }

    #[test]
    fn missing_folder_is_an_error() {
        let tmp = TempDir::new("missing");
        assert!(scan(&tmp.0.join("does-not-exist"), &[]).is_err());
    }
}
