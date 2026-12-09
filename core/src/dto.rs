//! The shapes sent to the page: one row per addon folder, and a report for a whole scan.

use crate::packages::{self, Cache, Group};
use crate::scan::{self, Addon, TocKind};
use crate::source::{self, Kind, Overrides, Source};
use crate::update::{self, Cache as UpdateCache, UpdateInfo};
use serde::Serialize;
use std::path::Path;

/// One addon folder, in the form the page shows. Missing values are `null`, never guesses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddonRow {
    pub folder: String,
    pub title: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
    pub interface: Option<String>,
    pub curse_id: Option<String>,
    pub wowi_id: Option<String>,
    pub wago_id: Option<String>,
    /// Every source the .toc names, best first.
    pub sources: Vec<Source>,
    /// The source to use: the one you set, or else the best one from the .toc. Null when there is none.
    pub source: Option<Source>,
    /// The source the .toc names best, even when you have set another one.
    pub toc_source: Option<Source>,
    /// The last GitHub update check for this addon, when its source is GitHub and one was made.
    pub update: Option<UpdateInfo>,
    /// The .toc file that was read, if any.
    pub toc_file: Option<String>,
    /// "plain" or "flavor" when a file was read; null when none was.
    pub read_kind: Option<String>,
    /// The flavor name when `read_kind` is "flavor".
    pub flavor: Option<String>,
    /// .toc files that were present but not read.
    pub other_tocs: Vec<String>,
    /// Anything unusual about how the values were obtained. The "other .toc files" note is
    /// left out because the page builds that sentence itself from `other_tocs`.
    pub notes: Vec<String>,
    /// CurseForge projects from the public catalogue that could be this addon, when none is clearly it (1.0.6).
    #[serde(default)]
    pub candidates: Vec<crate::catalogue::Match>,
}

impl From<Addon> for AddonRow {
    fn from(a: Addon) -> AddonRow {
        let (read_kind, flavor) = match &a.toc_kind {
            Some(TocKind::Flavor(f)) => (Some("flavor".to_string()), Some(f.clone())),
            Some(TocKind::Plain) => (Some("plain".to_string()), None),
            None => (None, None),
        };
        AddonRow {
            folder: a.folder,
            title: a.title,
            version: a.version,
            author: a.author,
            interface: a.interface,
            curse_id: a.curse_id,
            wowi_id: a.wowi_id,
            wago_id: a.wago_id,
            source: a.sources.first().cloned(),
            toc_source: a.sources.first().cloned(),
            update: None,
            sources: a.sources,
            toc_file: a.toc_file,
            read_kind,
            flavor,
            other_tocs: a.other_tocs,
            notes: a
                .notes
                .into_iter()
                .filter(|n| !n.starts_with("Other .toc files exist"))
                .collect(),
            candidates: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanReport {
    pub folder: String,
    pub flavors: Vec<String>,
    pub addons: Vec<AddonRow>,
    pub with_version: usize,
    pub unknown_version: usize,
    /// Folders that belong together according to the addon ZIPs (empty when no ZIP folder is set).
    pub groups: Vec<Group>,
    /// Plain sentences about grouping that the page shows: unreadable ZIPs, remembered groups, folders claimed twice.
    pub package_notes: Vec<String>,
}

/// Scan a folder and package the result for the page. Errors are plain sentences that the
/// page shows as they are.
pub fn run_scan(folder: &str, flavors: &[String]) -> Result<ScanReport, String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err("No AddOns folder is set. Use Browse\u{2026} to choose one.".to_string());
    }
    let path = Path::new(folder);
    if !path.is_dir() {
        return Err(format!("Folder not found: {folder}"));
    }

    let addons = scan::scan(path, flavors).map_err(|e| format!("Couldn't read {folder}: {e}"))?;
    let addons: Vec<AddonRow> = addons.into_iter().map(AddonRow::from).collect();
    let with_version = addons.iter().filter(|a| a.version.is_some()).count();

    Ok(ScanReport {
        folder: folder.to_string(),
        flavors: flavors.to_vec(),
        with_version,
        unknown_version: addons.len() - with_version,
        addons,
        groups: Vec::new(),
        package_notes: Vec::new(),
    })
}

/// `run_scan`, then group folders using the addon ZIPs in `zip_folder` (when it is set) and the
/// ZIPs this app installed into `folder` (from the install journal at `journal_path`, when given).
/// The ZIP folder's file lists are read fresh each time and remembered in `cache_path`, together
/// with ZIPs read before that have since left the folder (so a hand-installed addon stays
/// grouped after its ZIP is deleted); if the ZIP folder can't be found, the remembered groups
/// are used and the page is told so.
pub fn run_scan_grouped(folder: &str, flavors: &[String], zip_folder: &str, cache_path: &Path, journal_path: Option<&Path>) -> Result<ScanReport, String> {
    let mut report = run_scan(folder, flavors)?;
    let mut notes = Vec::new();
    let from_zips = zip_index(zip_folder.trim(), cache_path, &mut notes);
    let installed = match journal_path.map(crate::install::Journal::load) {
        Some(Ok(journal)) => packages::from_installs(&journal, folder.trim()),
        Some(Err(_)) => {
            notes.push("The install journal couldn't be read, so the addons installed here aren't grouped by what their ZIPs held.".to_string());
            Vec::new()
        }
        None => Vec::new(),
    };
    let index = match from_zips {
        Some(index) => Some(packages::combine(index, installed)),
        None if !installed.is_empty() => Some(packages::combine(packages::PackageIndex::default(), installed)),
        None => None,
    };

    if let Some(index) = index {
        let installed: Vec<String> = report.addons.iter().map(|a| a.folder.clone()).collect();
        let grouping = packages::group(&installed, &index);
        for a in &grouping.ambiguous {
            notes.push(format!("{} is listed by several packages ({}), so it isn't grouped.", a.folder, a.zips.join(", ")));
        }
        report.groups = grouping.groups;
    }
    report.package_notes = notes;
    Ok(report)
}

/// The packages in the ZIP folder (or the ones remembered from it), with notes for the page.
fn zip_index(zip_folder: &str, cache_path: &Path, notes: &mut Vec<String>) -> Option<packages::PackageIndex> {
    if zip_folder.is_empty() {
        return None;
    }
    let dir = Path::new(zip_folder);
    if dir.is_dir() {
        match packages::learn(dir) {
            Ok(index) => {
                // ZIPs read in earlier scans that have since left the folder keep their groups.
                let previous = packages::load_cache(cache_path).filter(|c| c.zip_folder == zip_folder).map(|c| c.index.packages).unwrap_or_default();
                let index = packages::remember(index, previous);
                if index.zip_count == 0 && index.packages.is_empty() {
                    notes.push(format!("No .zip files were found in {zip_folder}, so no groups come from it."));
                }
                if !index.unreadable.is_empty() {
                    notes.push(format!(
                        "{} couldn't be read: {}.",
                        if index.unreadable.len() == 1 { "1 ZIP".to_string() } else { format!("{} ZIPs", index.unreadable.len()) },
                        index.unreadable.join("; ")
                    ));
                }
                let cache = Cache { zip_folder: zip_folder.to_string(), learned_unix: packages::now_unix(), index: index.clone() };
                if let Err(e) = packages::save_cache(cache_path, &cache) {
                    notes.push(format!("The groups couldn't be remembered for later: {e}"));
                }
                Some(index)
            }
            Err(e) => {
                notes.push(format!("Couldn't read the ZIP folder: {e}"));
                None
            }
        }
    } else {
        match packages::load_cache(cache_path).filter(|c| c.zip_folder == zip_folder) {
            Some(c) => {
                notes.push(format!("The ZIP folder {zip_folder} wasn't found, so the groups remembered from the last time it was read are used."));
                Some(c.index)
            }
            None => {
                notes.push(format!("The ZIP folder {zip_folder} wasn't found, so no groups come from it."));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn flavors() -> Vec<String> {
        vec!["Forever".to_string(), "Camelot".to_string()]
    }

    #[test]
    fn report_counts_and_rows() {
        let tmp = TempDir::new("dto-report");
        tmp.write(
            "Questie/Questie.toc",
            "## Title: Questie game client not supported\n## Interface: 00000\n",
        );
        tmp.write(
            "Questie/Questie_Forever.toc",
            "## Title: Questie|cFF00FF00 v12.9.0|r\n## Version: 12.9.0\n## Author: Aero\n## Interface: 16001\n## X-Curse-Project-ID: 334372\n## X-Wago-ID: qv634BKb\n",
        );
        tmp.write("Questie/Questie_Wrath.toc", "## Version: 3\n");
        tmp.write("Pawn/Pawn.toc", "## Title: Pawn\n## Version: 2.14.3\n## X-Wago-ID: R4N2k46L\n");
        tmp.write("NoToc/readme.txt", "nothing");

        let report = run_scan(tmp.0.to_str().unwrap(), &flavors()).unwrap();
        assert_eq!(report.addons.len(), 3);
        assert_eq!(report.with_version, 2);
        assert_eq!(report.unknown_version, 1);

        let q = report.addons.iter().find(|a| a.folder == "Questie").unwrap();
        assert_eq!(q.title.as_deref(), Some("Questie v12.9.0"));
        assert_eq!(q.read_kind.as_deref(), Some("flavor"));
        assert_eq!(q.flavor.as_deref(), Some("Forever"));
        assert_eq!(q.toc_file.as_deref(), Some("Questie_Forever.toc"));
        assert_eq!(q.curse_id.as_deref(), Some("334372"));
        assert_eq!(q.wago_id.as_deref(), Some("qv634BKb"));
        assert_eq!(q.other_tocs, vec!["Questie.toc", "Questie_Wrath.toc"]);
        // The "other .toc files" note is built by the page from other_tocs, so it isn't repeated.
        assert!(q.notes.is_empty(), "unexpected notes: {:?}", q.notes);

        let p = report.addons.iter().find(|a| a.folder == "Pawn").unwrap();
        assert_eq!(p.read_kind.as_deref(), Some("plain"));
        assert_eq!(p.flavor, None);
        assert_eq!(p.author, None);
        assert_eq!(p.wago_id.as_deref(), Some("R4N2k46L"));

        let n = report.addons.iter().find(|a| a.folder == "NoToc").unwrap();
        assert_eq!(n.read_kind, None);
        assert_eq!(n.toc_file, None);
        assert!(n.notes.iter().any(|m| m.contains("No .toc")));
    }

    #[test]
    fn serializes_missing_values_as_null() {
        let tmp = TempDir::new("dto-json");
        tmp.write("Plain/Plain.toc", "## Title: Plain\n");
        let report = run_scan(tmp.0.to_str().unwrap(), &flavors()).unwrap();
        let json: serde_json::Value = serde_json::to_value(&report).unwrap();
        let row = &json["addons"][0];
        assert_eq!(row["folder"], "Plain");
        assert!(row["version"].is_null());
        assert!(row["author"].is_null());
        assert_eq!(row["read_kind"], "plain");
        assert!(row["flavor"].is_null());
        assert_eq!(json["unknown_version"], 1);
    }

    #[test]
    fn friendly_errors() {
        let err = run_scan("", &flavors()).unwrap_err();
        assert!(err.contains("No AddOns folder"));

        let err = run_scan("   ", &flavors()).unwrap_err();
        assert!(err.contains("No AddOns folder"));

        let tmp = TempDir::new("dto-missing");
        let gone = tmp.0.join("does-not-exist");
        let err = run_scan(gone.to_str().unwrap(), &flavors()).unwrap_err();
        assert!(err.starts_with("Folder not found:"));

        // A file is not a folder.
        tmp.write("a-file.txt", "x");
        let file = tmp.0.join("a-file.txt");
        assert!(run_scan(file.to_str().unwrap(), &flavors()).is_err());
    }

    fn grouped_fixture(name: &str) -> (TempDir, String, std::path::PathBuf, String) {
        let t = TempDir::new(name);
        for f in ["Questie", "QuestieDB", "QuestieTrace", "Pawn", "QuestLog"] {
            t.write(&format!("AddOns/{f}/{f}.toc"), &format!("## Title: {f}\n## Version: 1\n"));
        }
        crate::testutil::make_zip(&t.0.join("zips/Questie.zip"), &["Questie/a", "QuestieDB/a", "QuestieTrace/a"]);
        let addons = t.0.join("AddOns").to_string_lossy().into_owned();
        let cache = t.0.join("cfg/packages.json");
        let zips = t.0.join("zips").to_string_lossy().into_owned();
        (t, addons, cache, zips)
    }

    #[test]
    fn groups_come_from_the_zips_and_nothing_else() {
        let (_t, addons, cache, zips) = grouped_fixture("dto-groups");
        std::fs::create_dir_all(std::path::Path::new(&zips)).unwrap();
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.addons.len(), 5);
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].members, vec!["Questie", "QuestieDB", "QuestieTrace"]);
        assert!(r.package_notes.is_empty(), "{:?}", r.package_notes);
        assert!(cache.exists(), "groups are remembered");
        // QuestLog shares a prefix but isn't in any ZIP, so it is not grouped.
        assert!(!r.groups[0].members.iter().any(|m| m == "QuestLog"));
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["groups"][0]["id"], "questie");
    }

    #[test]
    fn no_zip_folder_means_no_groups_and_no_cache() {
        let (_t, addons, cache, _) = grouped_fixture("dto-nozips");
        let r = run_scan_grouped(&addons, &flavors(), "  ", &cache, None).unwrap();
        assert!(r.groups.is_empty() && r.package_notes.is_empty());
        assert!(!cache.exists());
    }

    #[test]
    fn missing_zip_folder_uses_what_was_remembered() {
        let (t, addons, cache, zips) = grouped_fixture("dto-remembered");
        run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        std::fs::remove_dir_all(&zips).unwrap();

        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.groups.len(), 1);
        assert!(r.package_notes[0].contains("wasn't found") && r.package_notes[0].contains("remembered"), "{:?}", r.package_notes);

        // A cache made for a different ZIP folder is not used.
        let other = t.0.join("other-zips").to_string_lossy().into_owned();
        let r = run_scan_grouped(&addons, &flavors(), &other, &cache, None).unwrap();
        assert!(r.groups.is_empty());
        assert!(r.package_notes[0].contains("no groups come from it"));
    }

    #[test]
    fn unreadable_empty_and_ambiguous_cases_are_explained() {
        let (t, addons, cache, zips) = grouped_fixture("dto-notes");
        t.write("zips/broken.zip", "not a zip");
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.groups.len(), 1, "one bad ZIP doesn't stop the good ones");
        assert!(r.package_notes.iter().any(|n| n.contains("1 ZIP couldn't be read") && n.contains("broken.zip")), "{:?}", r.package_notes);

        // A second, different package that also lists Pawn makes Pawn ambiguous only if Pawn is also in a group.
        crate::testutil::make_zip(&t.0.join("zips/Other.zip"), &["Questie/a", "Pawn/a", "OtherThing/a"]);
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert!(r.package_notes.iter().any(|n| n.starts_with("Questie is listed by several packages")), "{:?}", r.package_notes);
        assert!(r.groups.iter().all(|g| !g.members.iter().any(|m| m == "Questie")));

        let empty = t.0.join("empty-zips");
        std::fs::create_dir_all(&empty).unwrap();
        let r = run_scan_grouped(&addons, &flavors(), empty.to_str().unwrap(), &cache, None).unwrap();
        assert!(r.groups.is_empty() && r.package_notes[0].contains("No .zip files"));
    }

    fn install_entry(id: &str, addons: &str, file: &str, status: &str, folders: &[&str]) -> crate::install::JournalEntry {
        crate::install::JournalEntry {
            id: id.into(),
            status: status.into(),
            profile: "forever".into(),
            addons: addons.into(),
            addon_folder: folders[0].into(),
            file_name: file.into(),
            folders: folders.iter().map(|f| f.to_string()).collect(),
            ..Default::default()
        }
    }

    /// The user's report (1.0.10): Bagnon and Dominos, installed from their ZIPs in Downloads,
    /// stopped grouping once those ZIPs left Downloads; each sub-addon became its own row.
    /// Their sub-addon .toc files have no Version and only a Dependencies line, which grouping
    /// must not need: the install journal says which folders each ZIP held.
    #[test]
    fn bagnon_and_dominos_stay_grouped_after_their_zips_are_gone() {
        let t = TempDir::new("dto-journal-groups");
        let toc = |dir: &str, body: &str| t.write(&format!("AddOns/{dir}/{dir}.toc"), body);
        toc("Bagnon", "## Title: Bagnon\n## Version: 12.1.16\n## Author: Jaliborc\n## X-Curse-Project-ID: 1592\n");
        toc("BagBrother", "## Title: BagBrother\n## Author: Jaliborc\n");
        for sub in ["Bagnon_Bank", "Bagnon_Config", "Bagnon_GuildBank"] {
            toc(sub, &format!("## Title: {sub}\n## Author: Jaliborc\n## Dependencies: Bagnon\n## LoadOnDemand: 1\n"));
        }
        toc("Dominos", "## Title: Dominos\n## Version: 12.2.0\n## Author: Tuller\n## X-Curse-Project-ID: 6650\n");
        for sub in ["Dominos_Cast", "Dominos_Config", "Dominos_Progress", "Dominos_Roll"] {
            toc(sub, &format!("## Title: {sub}\n## Author: Tuller\n## RequiredDeps: Dominos\n"));
        }
        toc("Masque_Dominos", "## Title: Masque: Dominos\n## Version: 12.1.6\n## Author: StormFX\n");
        toc("Pawn", "## Title: Pawn\n## Version: 2.14.12\n");
        // Downloads (the ZIP folder) no longer holds those ZIPs; something else is there.
        crate::testutil::make_zip(&t.0.join("Downloads/ForeverUnitFrames-0.81.3.zip"), &["ForeverUnitFrames/a.toc"]);

        let addons = t.0.join("AddOns").to_string_lossy().into_owned();
        let zips = t.0.join("Downloads").to_string_lossy().into_owned();
        let cache = t.0.join("cfg/packages.json");
        let journal_path = t.0.join("cfg/installs.json");

        // No journal yet: the bug as seen, no groups at all.
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, Some(&journal_path)).unwrap();
        assert_eq!(r.addons.len(), 12);
        assert!(r.groups.is_empty(), "{:?}", r.groups);

        let other_game = t.0.join("OtherGame/AddOns").to_string_lossy().into_owned();
        let journal = crate::install::Journal {
            entries: vec![
                // Dominos 12.1.0 from a ZIP, then a CurseForge update that also ships Masque_Dominos.
                install_entry("i1", &addons, "Dominos-12.1.0.zip", "installed", &["Dominos", "Dominos_Cast", "Dominos_Config", "Dominos_Progress", "Dominos_Roll"]),
                install_entry("i2", &addons, "Dominos", "installed", &["Dominos", "Dominos_Cast", "Dominos_Config", "Dominos_Progress", "Dominos_Roll", "Masque_Dominos"]),
                // Bagnon from its ZIP, with the AddOns path spelled differently from the scan's.
                install_entry("i3", &format!("{}\\", addons.to_uppercase()), "Bagnon-12.1.16.zip", "installed", &["BagBrother", "Bagnon_Bank", "Bagnon_Config", "Bagnon_GuildBank", "Bagnon"]),
                // Not used: undone, another game's folder, an uninstall.
                install_entry("i4", &addons, "Odd.zip", "undone", &["Pawn", "Bagnon_Bank"]),
                install_entry("i5", &other_game, "Pawn-pack.zip", "installed", &["Pawn", "Dominos"]),
                crate::install::JournalEntry { kind: "uninstall".into(), ..install_entry("i6", &addons, "", "uninstalled", &["Pawn", "Bagnon"]) },
            ],
        };
        journal.save(&journal_path).unwrap();

        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, Some(&journal_path)).unwrap();
        assert!(r.package_notes.is_empty(), "{:?}", r.package_notes);
        assert_eq!(r.groups.len(), 2, "{:?}", r.groups);
        let bagnon = r.groups.iter().find(|g| g.members.contains(&"Bagnon".to_string())).unwrap();
        assert_eq!(bagnon.members, vec!["BagBrother", "Bagnon", "Bagnon_Bank", "Bagnon_Config", "Bagnon_GuildBank"]);
        assert_eq!(bagnon.zips, vec!["Bagnon-12.1.16.zip"]);
        let dominos = r.groups.iter().find(|g| g.members.contains(&"Dominos".to_string())).unwrap();
        assert_eq!(dominos.members, vec!["Dominos", "Dominos_Cast", "Dominos_Config", "Dominos_Progress", "Dominos_Roll", "Masque_Dominos"]);
        assert_eq!(dominos.zips, vec!["Dominos", "Dominos-12.1.0.zip"], "both installs are one package");
        assert!(dominos.missing.is_empty() && bagnon.missing.is_empty());
        assert!(r.groups.iter().all(|g| !g.members.contains(&"Pawn".to_string())));

        // The same with no ZIP folder set at all, and with the Bagnon ZIP back in the ZIP
        // folder (the ZIP and its install are one package, not two claiming the same folders).
        let r = run_scan_grouped(&addons, &flavors(), "", &cache, Some(&journal_path)).unwrap();
        assert_eq!(r.groups.len(), 2);
        crate::testutil::make_zip(&t.0.join("Downloads/Bagnon-12.1.16.zip"), &["BagBrother/a", "Bagnon/a", "Bagnon_Bank/a", "Bagnon_Config/a", "Bagnon_GuildBank/a"]);
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, Some(&journal_path)).unwrap();
        assert!(r.package_notes.is_empty(), "{:?}", r.package_notes);
        assert_eq!(r.groups.len(), 2);

        // A journal that can't be read is said, and the scan still works.
        t.write("cfg/installs.json", "{ nope");
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, Some(&journal_path)).unwrap();
        assert_eq!(r.groups.len(), 1, "the ZIP folder's Bagnon still groups");
        assert!(r.package_notes.iter().any(|n| n.contains("install journal couldn't be read")), "{:?}", r.package_notes);
    }

    /// An addon unpacked by hand (not through the app) from a ZIP in Downloads stays grouped
    /// after that ZIP is deleted, as long as a scan read it while it was there.
    #[test]
    fn a_hand_installed_zip_stays_grouped_after_it_is_deleted() {
        let (t, addons, cache, zips) = grouped_fixture("dto-hand-zip");
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.groups[0].members, vec!["Questie", "QuestieDB", "QuestieTrace"]);

        std::fs::remove_file(t.0.join("zips/Questie.zip")).unwrap();
        crate::testutil::make_zip(&t.0.join("zips/Pawn.zip"), &["Pawn/a"]);
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.groups.len(), 1, "{:?}", r.groups);
        assert_eq!(r.groups[0].members, vec!["Questie", "QuestieDB", "QuestieTrace"]);
        assert_eq!(r.groups[0].zips, vec!["Questie.zip"]);
        assert!(r.package_notes.is_empty(), "{:?}", r.package_notes);

        // Still remembered on the scan after that (the cache keeps it), even with the folder empty.
        std::fs::remove_file(t.0.join("zips/Pawn.zip")).unwrap();
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.groups.len(), 1);
        assert!(r.package_notes.is_empty(), "no 'no .zip files' note while groups come from it: {:?}", r.package_notes);

        // A newer Questie ZIP that dropped QuestieDB: the new list wins.
        crate::testutil::make_zip(&t.0.join("zips/Questie-2.zip"), &["Questie/a", "QuestieTrace/a"]);
        let r = run_scan_grouped(&addons, &flavors(), &zips, &cache, None).unwrap();
        assert_eq!(r.groups.len(), 1, "{:?}", r.groups);
        assert_eq!(r.groups[0].members, vec!["Questie", "QuestieTrace"]);
        assert!(r.package_notes.is_empty(), "{:?}", r.package_notes);
    }
}

/// Puts the sources you set yourself (for this game profile) on top of what the .toc files name.
pub fn apply_overrides(report: &mut ScanReport, overrides: &Overrides, profile: &str) {
    for row in &mut report.addons {
        row.source = source::primary(&row.sources, overrides.get(profile, &row.folder));
    }
}

/// Adds the remembered GitHub update results (only those still about the same repository,
/// channel and flavors).
pub fn apply_updates(report: &mut ScanReport, cache: &UpdateCache, profile: &str, game: &str, game_version: &str, allow_beta: bool, flavors: &[String]) {
    let target = crate::curseforge::Target { game: game.to_string(), game_version: game_version.to_string(), allow_beta };
    for row in &mut report.addons {
        row.update = match &row.source {
            Some(s) if s.kind == Kind::Github => update::saved(cache, profile, &row.folder, &s.id, allow_beta, flavors, row.version.as_deref()),
            Some(s) if s.kind == Kind::Curseforge => update::saved_with_key(cache, profile, &row.folder, &update::cf_key(&s.id, &target), row.version.as_deref(), allow_beta),
            _ => None,
        };
    }
}

/// Where the app keeps things, for the About window.
#[derive(Debug, Clone, Serialize, Default)]
pub struct AppInfo {
    pub version: String,
    pub config_dir: String,
    pub data_dir: String,
    pub staging: String,
    pub backups: String,
    pub browser_profile: String,
    pub os: String,
}
