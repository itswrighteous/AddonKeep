//! Which addon folders belong together, learned from the addon ZIP files you installed from:
//! the ones in the ZIP folder you chose, and the ones this app installed itself (its install
//! journal lists every folder each ZIP held, so those groups survive the ZIP being deleted).
//!
//! A release ZIP lists exactly which top-level folders it contains, so it is the ground truth
//! for "these folders are one package". Nothing here guesses from folder names, folder
//! prefixes or dependencies. A folder is grouped only when it is listed in a ZIP, and only
//! when exactly one package claims it.
//!
//! Only each ZIP's file list is read (never the file contents), and nothing is written except
//! the small `packages.json` cache in the app's own config folder.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// One package: the top-level folders its ZIP(s) contain. Several ZIPs (for example two
/// versions of the same addon) are one package when one's folder list is contained in another's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub zips: Vec<String>,
    /// Folder names as spelled in the ZIP, sorted.
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PackageIndex {
    pub packages: Vec<Package>,
    /// How many .zip files were found (readable or not).
    pub zip_count: usize,
    /// "file.zip: reason" for each ZIP that couldn't be read.
    pub unreadable: Vec<String>,
}

/// What is saved between launches, so groups survive the ZIPs being moved or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    pub zip_folder: String,
    pub learned_unix: u64,
    pub index: PackageIndex,
}

/// One group of installed folders that a package claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    /// Stable id for the page (lowercase name of the first member).
    pub id: String,
    pub zips: Vec<String>,
    /// Installed folders, sorted case-insensitively, spelled as on disk.
    pub members: Vec<String>,
    /// Folders the ZIP contains that aren't installed.
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ambiguous {
    pub folder: String,
    pub zips: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Grouping {
    pub groups: Vec<Group>,
    /// Installed folders that more than one package lists. They stay ungrouped.
    pub ambiguous: Vec<Ambiguous>,
}

fn err_at(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

/// A top-level name that is a plausible addon folder (not a path trick or system junk).
fn plausible(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains([':', '\0', '\\'])
        && !name.starts_with("__MACOSX")
}

/// The top-level folders a ZIP contains, sorted. Loose files at the top are ignored.
/// Only the ZIP's file list is read.
pub fn read_zip_folders(path: &Path) -> Result<Vec<String>, String> {
    let file = File::open(path).map_err(|e| err_at(path, e))?;
    let archive = zip::ZipArchive::new(BufReader::new(file)).map_err(|_| "not a readable ZIP".to_string())?;
    let mut folders: BTreeSet<String> = BTreeSet::new();
    for name in archive.file_names() {
        let name = name.replace('\\', "/");
        let name = name.trim_start_matches("./");
        if name.starts_with('/') {
            continue;
        }
        if let Some((first, _rest)) = name.split_once('/') {
            if plausible(first) {
                folders.insert(first.to_string());
            }
        }
    }
    Ok(folders.into_iter().collect())
}

fn lower_set(folders: &[String]) -> BTreeSet<String> {
    folders.iter().map(|f| f.to_lowercase()).collect()
}

/// Read every .zip directly inside `dir` (not subfolders) and build the package list.
pub fn learn(dir: &Path) -> Result<PackageIndex, String> {
    let mut zips: Vec<(String, Vec<String>)> = Vec::new();
    let mut unreadable = Vec::new();
    let mut zip_count = 0;
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| err_at(dir, e))?
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.to_lowercase().ends_with(".zip") {
            continue;
        }
        zip_count += 1;
        match read_zip_folders(&entry.path()) {
            Ok(folders) if folders.is_empty() => unreadable.push(format!("{name}: no folders inside")),
            Ok(folders) => zips.push((name, folders)),
            Err(e) => unreadable.push(format!("{name}: {e}")),
        }
    }

    let packages = merge(zips.into_iter().map(|(name, folders)| Package { zips: vec![name], folders }).collect());
    Ok(PackageIndex { packages, zip_count, unreadable })
}

/// Merge packages whose folder list is contained in a bigger one's (other versions of the same
/// addon, or a version before a module was added). Biggest first, so the list grows.
fn merge(mut items: Vec<Package>) -> Vec<Package> {
    items.sort_by(|a, b| b.folders.len().cmp(&a.folders.len()).then(a.zips[0].to_lowercase().cmp(&b.zips[0].to_lowercase())));
    let mut packages: Vec<Package> = Vec::new();
    for item in items {
        let mine = lower_set(&item.folders);
        let supers: Vec<usize> = packages
            .iter()
            .enumerate()
            .filter(|(_, p)| mine.is_subset(&lower_set(&p.folders)))
            .map(|(i, _)| i)
            .collect();
        match supers.as_slice() {
            [one] => packages[*one].zips.extend(item.zips),
            _ => packages.push(item),
        }
    }
    for p in &mut packages {
        p.zips.sort_by_key(|z| z.to_lowercase());
        p.zips.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        p.folders.sort_by_key(|f| f.to_lowercase());
    }
    packages.sort_by_key(|p| p.zips[0].to_lowercase());
    packages
}

/// The same AddOns folder, however its path is spelled (case, slashes, a trailing separator).
fn same_folder(a: &str, b: &str) -> bool {
    let tidy = |s: &str| s.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    tidy(a) == tidy(b)
}

/// An older package as it stands next to newer ones: a folder a newer package also lists now
/// belongs to the newer one (a module was renamed, moved or dropped since, or another addon
/// now ships it), so the older one gives it up. Keeping it in both would make it "listed by
/// several packages" and ungroup it. An older package contained in a newer one is kept whole
/// (`merge` joins them). None when nothing is left.
fn yield_to(mut older: Package, newer: &[Package]) -> Option<Package> {
    for n in newer {
        let new = lower_set(&n.folders);
        if lower_set(&older.folders).is_subset(&new) {
            continue;
        }
        older.folders.retain(|f| !new.contains(&f.to_lowercase()));
    }
    (!older.folders.is_empty()).then_some(older)
}

/// The packages the app itself installed into `addons`. Each install in the journal that is
/// still in place lists every folder its ZIP held, so it is as good as the ZIP itself, and it
/// stays known after the ZIP leaves the ZIP folder (or when it was only ever in staging).
/// Undone, failed and unfinished installs, and uninstalls, are left out, and a later install
/// takes the folders it shares with an earlier one (see `yield_to`).
pub fn from_installs(journal: &crate::install::Journal, addons: &str) -> Vec<Package> {
    let mut newest_first: Vec<Package> = Vec::new();
    for e in journal.entries.iter().rev() {
        if !((e.kind.is_empty() || e.kind == "install") && e.status == "installed" && same_folder(&e.addons, addons)) {
            continue;
        }
        let label = if e.file_name.trim().is_empty() { e.addon_folder.clone() } else { e.file_name.clone() };
        let p = Package { zips: vec![label], folders: e.folders.iter().filter(|f| plausible(f)).cloned().collect() };
        if let Some(p) = yield_to(p, &newest_first) {
            newest_first.push(p);
        }
    }
    newest_first.reverse();
    newest_first
}

/// The ZIP folder as just read (`fresh`), plus what was remembered from earlier reads of it, so
/// a group stays after its ZIP is deleted or moved out (for example a ZIP you installed by
/// hand and then cleared out of Downloads). A ZIP that is still there is always read again and
/// its current list counts, and it takes any folder it shares with a remembered package (see
/// `yield_to`). Remembered packages whose folders aren't installed group nothing.
pub fn remember(fresh: PackageIndex, previous: Vec<Package>) -> PackageIndex {
    let present: BTreeSet<String> = fresh.packages.iter().flat_map(|p| p.zips.iter().map(|z| z.to_lowercase())).collect();
    let gone: Vec<Package> = previous
        .into_iter()
        .filter_map(|mut p| {
            p.zips.retain(|z| !present.contains(&z.to_lowercase()));
            if p.zips.is_empty() {
                return None;
            }
            yield_to(p, &fresh.packages)
        })
        .collect();
    if gone.is_empty() {
        return fresh;
    }
    let mut all = fresh.packages;
    all.extend(gone);
    PackageIndex { packages: merge(all), zip_count: fresh.zip_count, unreadable: fresh.unreadable }
}

/// The ZIP folder's packages and the ones from your installs as one index, merged the same way
/// ZIPs are, so a ZIP still in the ZIP folder and its install are one package rather than two
/// that claim the same folders.
pub fn combine(index: PackageIndex, installed: Vec<Package>) -> PackageIndex {
    if installed.is_empty() {
        return index;
    }
    let mut all = index.packages;
    all.extend(installed);
    PackageIndex { packages: merge(all), zip_count: index.zip_count, unreadable: index.unreadable }
}

/// Decide which installed folders form groups.
pub fn group(installed: &[String], index: &PackageIndex) -> Grouping {
    let by_lower: BTreeMap<String, &String> = installed.iter().map(|f| (f.to_lowercase(), f)).collect();

    // Which packages list each installed folder?
    let mut claims: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, p) in index.packages.iter().enumerate() {
        for f in &p.folders {
            if by_lower.contains_key(&f.to_lowercase()) {
                claims.entry(f.to_lowercase()).or_default().push(i);
            }
        }
    }

    let mut ambiguous = Vec::new();
    let mut contested: BTreeSet<String> = BTreeSet::new();
    for (lower, pkgs) in &claims {
        if pkgs.len() > 1 {
            contested.insert(lower.clone());
            let mut zips: Vec<String> = pkgs.iter().flat_map(|&i| index.packages[i].zips.clone()).collect();
            zips.sort_by_key(|z| z.to_lowercase());
            ambiguous.push(Ambiguous { folder: by_lower[lower].clone(), zips });
        }
    }
    ambiguous.sort_by_key(|a| a.folder.to_lowercase());

    let mut groups = Vec::new();
    for p in &index.packages {
        let mut members: Vec<String> = p
            .folders
            .iter()
            .filter(|f| !contested.contains(&f.to_lowercase()))
            .filter_map(|f| by_lower.get(&f.to_lowercase()).map(|a| (*a).clone()))
            .collect();
        members.sort_by_key(|m| m.to_lowercase());
        members.dedup();
        if members.len() < 2 {
            continue; // one folder is just an ordinary row
        }
        let present: BTreeSet<String> = members.iter().map(|m| m.to_lowercase()).collect();
        let missing: Vec<String> = p
            .folders
            .iter()
            .filter(|f| !by_lower.contains_key(&f.to_lowercase()) && !present.contains(&f.to_lowercase()))
            .cloned()
            .collect();
        groups.push(Group { id: members[0].to_lowercase(), zips: p.zips.clone(), members, missing });
    }
    groups.sort_by(|a, b| a.id.cmp(&b.id));
    Grouping { groups, ambiguous }
}

pub fn load_cache(path: &Path) -> Option<Cache> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

pub fn save_cache(path: &Path, cache: &Cache) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| err_at(dir, e))?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(cache).map_err(|e| e.to_string())?;
    fs::write(&tmp, json).map_err(|e| err_at(&tmp, e))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        err_at(path, e)
    })
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    use crate::testutil::make_zip;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reads_top_level_folders_only() {
        let t = TempDir::new("pk-read");
        make_zip(
            &t.0.join("Questie.zip"),
            &["Questie/Questie.toc", "Questie/Modules/a.lua", "QuestieDB/QuestieDB.toc", "QuestieTrace/", "README.txt", "__MACOSX/x/._y", "Questie\\win.lua"],
        );
        assert_eq!(read_zip_folders(&t.0.join("Questie.zip")).unwrap(), vec!["Questie", "QuestieDB", "QuestieTrace"]);
    }

    #[test]
    fn rejects_non_zips_politely() {
        let t = TempDir::new("pk-bad");
        t.write("fake.zip", "this is not a zip");
        let e = read_zip_folders(&t.0.join("fake.zip")).unwrap_err();
        assert!(e.contains("not a readable ZIP"), "{e}");
        assert!(read_zip_folders(&t.0.join("missing.zip")).is_err());
    }

    #[test]
    fn learns_a_folder_of_zips() {
        let t = TempDir::new("pk-learn");
        make_zip(&t.0.join("Questie-v12.9.0.zip"), &["Questie/a.toc", "QuestieDB/b.toc", "QuestieTrace/c.toc"]);
        // An older version of the same addon (one module fewer): same package.
        make_zip(&t.0.join("Questie-v12.8.0.zip"), &["Questie/a.toc", "QuestieDB/b.toc"]);
        make_zip(&t.0.join("pawn.ZIP"), &["Pawn/Pawn.toc"]);
        t.write("notes.txt", "ignored");
        t.write("broken.zip", "garbage");
        t.write("sub/Deep.zip", "ignored: subfolders aren't read");
        let idx = learn(&t.0).unwrap();
        assert_eq!(idx.zip_count, 4, "{idx:?}");
        assert_eq!(idx.unreadable.len(), 1);
        assert!(idx.unreadable[0].starts_with("broken.zip: not a readable ZIP"));
        assert_eq!(idx.packages.len(), 2);
        let q = idx.packages.iter().find(|p| p.folders.len() == 3).unwrap();
        assert_eq!(q.zips, vec!["Questie-v12.8.0.zip", "Questie-v12.9.0.zip"]);
        assert_eq!(q.folders, vec!["Questie", "QuestieDB", "QuestieTrace"]);
    }

    fn index(pkgs: &[(&[&str], &[&str])]) -> PackageIndex {
        PackageIndex {
            packages: pkgs.iter().map(|(z, f)| Package { zips: names(z), folders: names(f) }).collect(),
            zip_count: pkgs.len(),
            unreadable: vec![],
        }
    }

    #[test]
    fn groups_only_what_a_zip_lists() {
        let installed = names(&["Auctionator", "Pawn", "Questie", "QuestieDB", "QuestieTrace", "QuestionableOther"]);
        let idx = index(&[(&["q.zip"], &["Questie", "QuestieDB", "QuestieTrace"]), (&["p.zip"], &["Pawn"])]);
        let g = group(&installed, &idx);
        assert_eq!(g.groups.len(), 1, "a single-folder package is an ordinary row");
        assert_eq!(g.groups[0].members, vec!["Questie", "QuestieDB", "QuestieTrace"]);
        assert!(g.groups[0].missing.is_empty());
        assert_eq!(g.groups[0].id, "questie");
        // Similar names are NOT grouped unless a ZIP says so.
        assert!(!g.groups[0].members.contains(&"QuestionableOther".to_string()));
        assert!(g.ambiguous.is_empty());
    }

    #[test]
    fn matching_ignores_case_and_keeps_the_disk_spelling() {
        let installed = names(&["questie", "QUESTIEDB"]);
        let idx = index(&[(&["q.zip"], &["Questie", "QuestieDB"])]);
        let g = group(&installed, &idx);
        assert_eq!(g.groups[0].members, vec!["questie", "QUESTIEDB"]);
    }

    #[test]
    fn partly_installed_packages_list_what_is_missing() {
        let installed = names(&["Questie", "QuestieDB"]);
        let idx = index(&[(&["q.zip"], &["Questie", "QuestieDB", "QuestieTrace"])]);
        let g = group(&installed, &idx);
        assert_eq!(g.groups[0].members, vec!["Questie", "QuestieDB"]);
        assert_eq!(g.groups[0].missing, vec!["QuestieTrace"]);
        // Only one installed folder from a package: nothing to group.
        assert!(group(&names(&["Questie"]), &idx).groups.is_empty());
    }

    #[test]
    fn a_folder_claimed_by_two_packages_stays_ungrouped() {
        // Two different addons both ship a Libs folder: Libs can't be assigned to either.
        let installed = names(&["Alpha", "AlphaUI", "Beta", "BetaUI", "SharedLib"]);
        let idx = index(&[
            (&["a.zip"], &["Alpha", "AlphaUI", "SharedLib"]),
            (&["b.zip"], &["Beta", "BetaUI", "SharedLib"]),
        ]);
        let g = group(&installed, &idx);
        assert_eq!(g.groups.len(), 2);
        assert_eq!(g.groups[0].members, vec!["Alpha", "AlphaUI"]);
        assert_eq!(g.groups[1].members, vec!["Beta", "BetaUI"]);
        assert_eq!(g.ambiguous, vec![Ambiguous { folder: "SharedLib".to_string(), zips: names(&["a.zip", "b.zip"]) }]);
    }

    #[test]
    fn learn_keeps_overlapping_but_different_addons_apart() {
        let t = TempDir::new("pk-overlap");
        make_zip(&t.0.join("a.zip"), &["Alpha/x", "AlphaUI/x", "SharedLib/x"]);
        make_zip(&t.0.join("b.zip"), &["Beta/x", "BetaUI/x", "SharedLib/x"]);
        let idx = learn(&t.0).unwrap();
        assert_eq!(idx.packages.len(), 2, "neither list contains the other");
    }

    #[test]
    fn cache_round_trips_and_a_bad_cache_is_ignored() {
        let t = TempDir::new("pk-cache");
        let cache = Cache { zip_folder: "D:\\Zips".to_string(), learned_unix: 5, index: index(&[(&["q.zip"], &["Questie", "QuestieDB"])]) };
        let p = t.0.join("cfg").join("packages.json");
        save_cache(&p, &cache).unwrap();
        save_cache(&p, &cache).unwrap();
        assert_eq!(load_cache(&p), Some(cache));
        t.write("bad.json", "{ nope");
        assert_eq!(load_cache(&t.0.join("bad.json")), None);
        assert_eq!(load_cache(&t.0.join("missing.json")), None);
    }

    fn pkg(zips: &[&str], folders: &[&str]) -> Package {
        Package { zips: names(zips), folders: names(folders) }
    }

    #[test]
    fn remember_keeps_deleted_zips_and_lets_the_zips_still_there_win() {
        let fresh = index(&[(&["Dominos-12.2.0.zip"], &["Dominos", "Dominos_Cast", "Dominos_Roll"]), (&["Beta.zip"], &["Beta", "BetaUI", "SharedLib"])]);
        let previous = vec![
            // Deleted from the folder: kept as it was.
            pkg(&["Bagnon-12.1.16.zip"], &["BagBrother", "Bagnon", "Bagnon_Bank"]),
            // Still there: what was read just now counts, not the remembered list.
            pkg(&["Beta.zip"], &["Beta", "OldBetaThing"]),
            // An older Dominos (deleted) whose module was renamed since: the new ZIP takes the
            // folders both list, the old one keeps only what is its alone.
            pkg(&["Dominos-11.0.zip"], &["Dominos", "Dominos_Cast", "Dominos_Bars"]),
            // An older Dominos contained in the new one: joined to it.
            pkg(&["Dominos-12.1.0.zip"], &["Dominos", "Dominos_Cast"]),
            // Another addon that ships the same library: keeps its own folders, not the library.
            pkg(&["Alpha.zip"], &["Alpha", "AlphaUI", "SharedLib"]),
        ];
        let idx = remember(fresh, previous);
        let find = |zip: &str| idx.packages.iter().find(|p| p.zips.iter().any(|z| z == zip)).unwrap().clone();
        assert_eq!(find("Bagnon-12.1.16.zip").folders, names(&["BagBrother", "Bagnon", "Bagnon_Bank"]));
        assert_eq!(find("Beta.zip").folders, names(&["Beta", "BetaUI", "SharedLib"]));
        assert_eq!(find("Dominos-11.0.zip").folders, names(&["Dominos_Bars"]));
        assert_eq!(find("Dominos-12.2.0.zip").zips, names(&["Dominos-12.1.0.zip", "Dominos-12.2.0.zip"]));
        assert_eq!(find("Alpha.zip").folders, names(&["Alpha", "AlphaUI"]));

        let installed = names(&["Alpha", "AlphaUI", "BagBrother", "Bagnon", "Bagnon_Bank", "Beta", "BetaUI", "Dominos", "Dominos_Cast", "Dominos_Roll", "SharedLib"]);
        let g = group(&installed, &idx);
        assert!(g.ambiguous.is_empty(), "{:?}", g.ambiguous);
        let members: Vec<Vec<String>> = g.groups.iter().map(|g| g.members.clone()).collect();
        assert_eq!(
            members,
            vec![
                names(&["Alpha", "AlphaUI"]),
                names(&["BagBrother", "Bagnon", "Bagnon_Bank"]),
                names(&["Beta", "BetaUI", "SharedLib"]),
                names(&["Dominos", "Dominos_Cast", "Dominos_Roll"]),
            ]
        );
        // Nothing remembered: the index is what was read.
        let fresh = index(&[(&["q.zip"], &["Questie", "QuestieDB"])]);
        assert_eq!(remember(fresh.clone(), vec![]), fresh);
    }

    #[test]
    fn a_later_install_takes_the_folders_it_shares_with_an_earlier_one() {
        let entry = |id: &str, file: &str, folders: &[&str]| crate::install::JournalEntry {
            id: id.into(),
            status: "installed".into(),
            addons: "D:\\AddOns".into(),
            file_name: file.into(),
            folders: names(folders),
            ..Default::default()
        };
        let journal = crate::install::Journal {
            entries: vec![
                entry("1", "Pack-1.zip", &["Pack", "Pack_Old"]),
                entry("2", "Other.zip", &["Other", "Other_UI", "SharedLib"]),
                entry("3", "Pack-2.zip", &["Pack", "Pack_New", "SharedLib"]),
            ],
        };
        let p = from_installs(&journal, "d:/addons/");
        assert_eq!(p, vec![pkg(&["Pack-1.zip"], &["Pack_Old"]), pkg(&["Other.zip"], &["Other", "Other_UI"]), pkg(&["Pack-2.zip"], &["Pack", "Pack_New", "SharedLib"])]);
    }
}
