//! Finding the CurseForge project of an addon whose .toc doesn't name one (1.0.6).
//!
//! Many addons leave `X-Curse-Project-ID` out of their .toc. The community's public addon catalogue (instawow's
//! base catalogue: one JSON file on raw.githubusercontent.com, about 4 MB, kept for a day in `catalogue.json`) lists,
//! for the most-used CurseForge projects, the folders each one installs and the games it is for. An addon folder that
//! exactly one project for your game installs is that project. When the folder belongs to several projects, the one
//! whose folders are ALL installed here wins; if that still leaves more than one, nothing is chosen and the
//! candidates are offered in Change source instead.
//!
//! Scanning stays offline: matching reads only the saved copy. The copy is fetched (when older than a day) only when
//! you check for updates with internet access allowed. A found source is used like one from the .toc, every download
//! is still checked (the ZIP must contain the addon's folder), and a source you set yourself always wins.

use crate::net::Client;
use crate::source::{Kind, Overrides};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

pub const URL: &str = "https://raw.githubusercontent.com/layday/instawow-data/data/base-catalogue-v8.compact.json";
pub const MAX_AGE_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, Deserialize)]
struct RawEntry {
    source: String,
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    folders: Vec<Vec<String>>,
    #[serde(default)]
    game_flavours: Vec<String>,
    #[serde(default)]
    download_count: u64,
}

#[derive(Debug, Deserialize)]
struct RawFile {
    entries: Vec<RawEntry>,
}

/// One CurseForge project from the catalogue.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub slug: String,
    /// Each list is one way the project installs: the top-level folders it puts in AddOns (lower case).
    pub folders: Vec<Vec<String>>,
    pub flavours: Vec<String>,
    pub downloads: u64,
}

/// A project that could be the one for an addon folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Match {
    pub id: String,
    pub name: String,
    pub slug: String,
    /// Every folder this project installs is installed here.
    pub complete: bool,
    pub downloads: u64,
}

/// The catalogue's game names for one of this app's games.
pub fn flavours_for(game: &str) -> &'static [&'static str] {
    match game {
        "retail" => &["mainline"],
        "forever" => &["forever_classic"],
        "classic-era" => &["vanilla_classic"],
        "classic-tbc" => &["tbc_classic"],
        "classic-wrath" => &["wrath_classic", "titan_classic"],
        "classic-cata" => &["cata_classic"],
        "classic-mists" => &["mists_classic"],
        _ => &[],
    }
}

/// The CurseForge projects in the catalogue text.
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let raw: RawFile = serde_json::from_str(text).map_err(|_| "The public addon catalogue was not in the expected format.".to_string())?;
    Ok(raw
        .entries
        .into_iter()
        .filter(|e| e.source == "curse" && !e.id.is_empty() && e.id.chars().all(|c| c.is_ascii_digit()))
        .map(|e| Entry {
            id: e.id,
            name: e.name,
            slug: e.slug,
            folders: e.folders.into_iter().map(|s| s.into_iter().map(|f| f.to_lowercase()).collect()).collect(),
            flavours: e.game_flavours,
            downloads: e.download_count,
        })
        .collect())
}

static LOADED: Mutex<Option<(std::time::SystemTime, std::sync::Arc<Vec<Entry>>)>> = Mutex::new(None);

/// The saved catalogue (no network), read once per change of the file. Empty when there is none yet.
pub fn saved(path: &Path) -> std::sync::Arc<Vec<Entry>> {
    let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut cache = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(s), Some((t, list))) = (stamp, cache.as_ref()) {
        if *t == s {
            return list.clone();
        }
    }
    let list = std::sync::Arc::new(std::fs::read_to_string(path).ok().and_then(|t| parse(&t).ok()).unwrap_or_default());
    if let Some(s) = stamp {
        *cache = Some((s, list.clone()));
    }
    list
}

/// Fetches a fresh copy when the saved one is missing or older than a day. Returns true when a new copy was saved.
/// A failure keeps the old copy (and says why).
pub fn refresh(client: &Client, path: &Path) -> Result<bool, String> {
    let age = std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|d| d.as_secs());
    if age.is_some_and(|a| a < MAX_AGE_SECS) {
        return Ok(false);
    }
    let r = client.get_accept(URL, "application/json").map_err(|e| e.to_string())?;
    if r.status != 200 {
        return Err(format!("The public addon catalogue answered with {}.", r.status));
    }
    parse(&r.body)?; // never save something that can't be read
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &r.body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The projects for this game that install `folder`, best first (all their folders installed here, then most used).
pub fn candidates(entries: &[Entry], folder: &str, installed: &HashSet<String>, game: &str) -> Vec<Match> {
    let want = flavours_for(game);
    let f = folder.to_lowercase();
    let mut out: Vec<Match> = entries
        .iter()
        .filter(|e| want.iter().any(|w| e.flavours.iter().any(|x| x == w)))
        .filter(|e| e.folders.iter().any(|set| set.contains(&f)))
        .map(|e| Match {
            id: e.id.clone(),
            name: e.name.clone(),
            slug: e.slug.clone(),
            complete: e.folders.iter().any(|set| set.contains(&f) && set.iter().all(|x| installed.contains(x))),
            downloads: e.downloads,
        })
        .collect();
    out.sort_by(|a, b| b.complete.cmp(&a.complete).then(b.downloads.cmp(&a.downloads)));
    out
}

/// The one project that is clearly it: the only candidate, or the only one whose folders are all installed here.
pub fn clear(c: &[Match]) -> Option<&Match> {
    if c.len() == 1 {
        return c.first();
    }
    let complete: Vec<&Match> = c.iter().filter(|m| m.complete).collect();
    (complete.len() == 1).then(|| complete[0])
}

/// An addon or project name for comparing: colour codes (|cffrrggbb ... |r) removed, letters and digits only, lower case.
pub fn plain_name(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '|' {
            match chars.peek() {
                Some('c') | Some('C') => {
                    chars.next();
                    for _ in 0..8 {
                        chars.next();
                    }
                    continue;
                }
                Some('r') | Some('R') => {
                    chars.next();
                    continue;
                }
                _ => {}
            }
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// `clear`, and when that leaves several: the one whose name is the addon's own title (1.0.7).
pub fn clear_for<'a>(c: &'a [Match], title: Option<&str>) -> Option<&'a Match> {
    if let Some(m) = clear(c) {
        return Some(m);
    }
    let t = plain_name(title?);
    if t.is_empty() {
        return None;
    }
    let named: Vec<&Match> = c.iter().filter(|m| plain_name(&m.name) == t).collect();
    (named.len() == 1).then(|| named[0])
}

/// Top-level folder names in the AddOns folder, lower case.
pub fn installed_folders(addons: &Path) -> HashSet<String> {
    std::fs::read_dir(addons)
        .map(|d| d.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect())
        .unwrap_or_default()
}

/// Adds the clearly found CurseForge project for every folder in `folders` (folder, its .toc already names a
/// CurseForge project) whose .toc names none and for which you set nothing. NEVER save the result.
pub fn add_found(overrides: &mut Overrides, entries: &[Entry], folders: &[(String, bool, Option<String>)], installed: &HashSet<String>, profile: &str, game: &str) {
    if entries.is_empty() {
        return;
    }
    for (folder, has_curse, title) in folders {
        if *has_curse || overrides.get(profile, folder).is_some() {
            continue;
        }
        if let Some(m) = clear_for(&candidates(entries, folder, installed, game), title.as_deref()) {
            overrides.add_found_via(profile, folder, Kind::Curseforge, m.id.clone(), "the public addon catalogue");
        }
    }
}

/// `add_found` for one folder, reading what is needed from disk (for checks and downloads).
pub fn add_found_one(overrides: &mut Overrides, catalogue: &Path, addons: &Path, flavors: &[String], profile: &str, game: &str, folder: &str) {
    let entries = saved(catalogue);
    if entries.is_empty() {
        return;
    }
    let a = crate::scan::scan_one(addons, folder, flavors);
    add_found(overrides, &entries, &[(folder.to_string(), a.curse_id.is_some(), a.title.clone())], &installed_folders(addons), profile, game);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> Vec<Entry> {
        parse(r#"{"version":8,"entries":[
            {"source":"curse","id":"334372","name":"Questie","slug":"questie","folders":[["Questie","QuestieTrace"]],"game_flavours":["forever_classic","vanilla_classic"],"download_count":900},
            {"source":"curse","id":"1811561","name":"Outrider","slug":"outrider","folders":[["Outrider","QuestieDB"]],"game_flavours":["forever_classic"],"download_count":50},
            {"source":"curse","id":"1696795","name":"QuestieDB","slug":"questiedb","folders":[["QuestieDB"]],"game_flavours":["forever_classic"],"download_count":300},
            {"source":"curse","id":"1707971","name":"DungeonJournal","slug":"dj","folders":[["ForeverDungeonJournal"]],"game_flavours":["forever_classic"],"download_count":10},
            {"source":"curse","id":"1770084","name":"Forever Dungeon Quest Journal","slug":"fdqj","folders":[["ForeverDungeonJournal"]],"game_flavours":["forever_classic"],"download_count":20},
            {"source":"curse","id":"6124","name":"Auctionator","slug":"auctionator","folders":[["Auctionator"]],"game_flavours":["mainline"],"download_count":5000},
            {"source":"github","id":"1","name":"x","slug":"a/b","folders":[["Auctionator"]],"game_flavours":["forever_classic"]}
        ]}"#).unwrap()
    }
    fn inst(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_lowercase()).collect()
    }

    #[test]
    fn reads_only_curseforge_projects() {
        assert_eq!(cat().len(), 6);
        assert!(parse("nonsense").is_err());
    }

    #[test]
    fn the_only_project_or_the_only_complete_one_is_chosen_and_a_tie_is_left_to_you() {
        let e = cat();
        let i = inst(&["Questie", "QuestieTrace", "QuestieDB", "ForeverDungeonJournal"]);
        // a package member finds its package
        assert_eq!(clear(&candidates(&e, "QuestieTrace", &i, "forever")).map(|m| m.id.as_str()), Some("334372"));
        // QuestieDB is in two projects; only one has all its folders here
        let c = candidates(&e, "QuestieDB", &i, "forever");
        assert_eq!(c.len(), 2);
        assert_eq!(clear(&c).map(|m| m.id.as_str()), Some("1696795"));
        // two complete candidates: nothing is chosen, both are offered (most used first)
        let c = candidates(&e, "ForeverDungeonJournal", &i, "forever");
        assert_eq!(clear(&c), None);
        assert_eq!(c.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["1770084", "1707971"]);
        // ... unless the addon's own title names one of them (colour codes and spacing don't matter)
        assert_eq!(clear_for(&c, Some("|cff33ccffDungeon Journal|r")).map(|m| m.id.as_str()), Some("1707971"));
        assert_eq!(clear_for(&c, Some("Something else")), None);
        assert_eq!(plain_name("|cFF00FF00Forever|r Quest Tint"), "foreverquesttint");
        // another game: no match; a GitHub entry never counts
        assert!(candidates(&e, "Auctionator", &inst(&["Auctionator"]), "forever").is_empty());
        assert_eq!(clear(&candidates(&e, "Auctionator", &inst(&["Auctionator"]), "retail")).map(|m| m.id.as_str()), Some("6124"));
    }

    #[test]
    fn found_projects_never_replace_the_toc_or_your_choice() {
        let e = cat();
        let i = inst(&["Questie", "QuestieTrace", "QuestieDB"]);
        let mut o = Overrides::default();
        o.set("forever", "QuestieDB", Kind::Github, "a/b".into());
        add_found(&mut o, &e, &[("Questie".into(), true, None), ("QuestieTrace".into(), false, None), ("QuestieDB".into(), false, None)], &i, "forever", "forever");
        assert!(o.get("forever", "Questie").is_none(), "its .toc already names a project");
        let t = o.get("forever", "QuestieTrace").unwrap();
        assert_eq!((t.kind, t.id.as_str(), t.origin, t.from.as_deref()), (Kind::Curseforge, "334372", "found", Some("the public addon catalogue")));
        assert_eq!(o.get("forever", "QuestieDB").unwrap().kind, Kind::Github, "yours wins");
    }
}
