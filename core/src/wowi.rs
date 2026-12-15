//! WoWInterface (wowinterface.com) as an update source (1.0.19).
//!
//! WoWInterface publishes a documented, public JSON interface (api.mmoui.com, no key, no login) and hands out its files
//! over plain https from cdn.wowinterface.com, so this source needs no browser at all. One request per addon
//! (`filedetails/<id>.json`) gives the newest file: its version, date, file name and download address.
//!
//! The rules are the same as for the other sources: nothing is installed or changed by a check, a download goes only
//! to a host on the allow-list over https (at most 200 MB), the file is inspected before anything is installed, and an
//! addon's saved source is never changed by a fallback.
//!
//! WoWInterface's answer does not say which game version a file is for, so that cannot be checked here; the file's own
//! .toc is what the inspection reads, like for any ZIP.

use crate::net::{Client, NetError};
use crate::scan;
use crate::source::{self, Kind, Overrides};
use crate::stage;
use crate::update::{self, Cache, Checked, ReleaseInfo, UpdateInfo, ZipAsset, FRESH_SECS};
use std::path::Path;

/// The documented API for World of Warcraft addons.
pub const API_BASE: &str = "https://api.mmoui.com/v3/game/WOW";

pub fn cache_key(id: &str, flavors: &[String]) -> String {
    format!("wowinterface:{id}|{}", flavors.join(",").to_lowercase())
}

/// What WoWInterface says about the newest file of one addon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub id: String,
    pub name: String,
    pub version: String,
    pub file_name: String,
    pub download: String,
    /// Unix milliseconds.
    pub date_ms: i64,
}

pub fn page_url(id: &str) -> String {
    source::page_url(Kind::Wowinterface, id)
}

/// Reads `filedetails/<id>.json`. `Ok(None)`: no such addon (an empty answer).
pub fn parse_details(body: &str, id: &str) -> Result<Option<Details>, String> {
    let bad = || "WoWInterface's answer wasn't in the expected form.".to_string();
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| bad())?;
    let list = match &v {
        serde_json::Value::Array(a) => a.as_slice(),
        _ => return Ok(None),
    };
    let Some(o) = list.first() else { return Ok(None) };
    let text = |k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let version = text("UIVersion");
    if version.is_empty() {
        return Err(bad());
    }
    Ok(Some(Details {
        id: if text("UID").is_empty() { id.to_string() } else { text("UID") },
        name: text("UIName"),
        version,
        file_name: text("UIFileName"),
        download: text("UIDownload"),
        date_ms: o.get("UIDate").and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0),
    }))
}

/// "2026-12-14T08:12:45Z" for a Unix time in milliseconds.
fn iso(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    let secs = ms / 1000;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    Some(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60))
}

fn release_of(d: &Details) -> ReleaseInfo {
    let file = (!d.file_name.is_empty()).then(|| d.file_name.clone());
    ReleaseInfo {
        tag: d.version.clone(),
        name: (!d.name.is_empty()).then(|| d.name.clone()),
        published_at: iso(d.date_ms),
        prerelease: false,
        url: page_url(&d.id),
        zips: vec![ZipAsset { name: d.file_name.clone(), size: 0, url: d.download.clone() }],
        file,
        file_note: Some("WoWInterface does not say which game version the file is for; its own .toc is checked when it is downloaded".to_string()),
        provider: "wowinterface".to_string(),
        game_versions: Vec::new(),
    }
}

/// Asks WoWInterface about one addon.
pub fn check_id(client: &Client, api_base: &str, id: &str, flavors: &[String], now: u64) -> Result<Checked, NetError> {
    let key = cache_key(id, flavors);
    let r = client.get(&format!("{api_base}/filedetails/{id}.json"))?;
    if r.status == 404 {
        return Ok(Checked { key, checked_at: now, release: None, note: Some(format!("WoWInterface has no addon with ID {id}.")) });
    }
    match parse_details(&r.body, id).map_err(NetError::Other)? {
        Some(d) => Ok(Checked { key, checked_at: now, release: Some(release_of(&d)), note: None }),
        None => Ok(Checked { key, checked_at: now, release: None, note: Some(format!("WoWInterface has no addon with ID {id}.")) }),
    }
}

/// Everything for one addon whose source is WoWInterface: reuse a fresh result or ask WoWInterface, remember the
/// answer. Nothing in the AddOns folder is changed and nothing is downloaded.
#[allow(clippy::too_many_arguments)]
pub fn check_addon(client: &Client, api_base: &str, addons_dir: &Path, flavors: &[String], profile: &str, folder: &str, overrides: &Overrides, cache: &mut Cache, force: bool, now: u64) -> Result<UpdateInfo, String> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let src = match source::primary(&addon.sources, overrides.get(profile, folder)) {
        Some(s) if s.kind == Kind::Wowinterface => s,
        Some(s) => return Err(format!("This addon's source is {}, not WoWInterface.", s.label)),
        None => return Err("This addon has no known source. Use Change source to set one.".to_string()),
    };
    let k = cache_key(&src.id, flavors);
    if !force {
        if let Some(c) = cache.profiles.get(profile).and_then(|m| m.get(folder)) {
            if c.key == k && now.saturating_sub(c.checked_at) < FRESH_SECS {
                return Ok(update::info(c, addon.version.as_deref(), false));
            }
        }
    }
    let entry = check_id(client, api_base, &src.id, flavors, now).map_err(|e| e.to_string())?;
    let out = update::info(&entry, addon.version.as_deref(), false);
    cache.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), entry);
    Ok(out)
}

/// CurseForge's browser check did not clear: if the addon's .toc names a WoWInterface page, or the saved WoWInterface list
/// ties exactly one addon to this folder, read that instead (this run only; the addon's saved source is not changed).
/// Returns the WoWInterface ID and what it says.
#[allow(clippy::too_many_arguments)]
pub fn fallback(client: &Client, list_client: &Client, list_path: &Path, api_base: &str, addons_dir: &Path, flavors: &[String], folder: &str, cache: &mut Cache, profile: &str, now: u64) -> Option<(String, UpdateInfo)> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let id = match addon.sources.iter().find(|s| s.kind == Kind::Wowinterface) {
        Some(s) => s.id.clone(),
        None => {
            let list = List::ensure(list_client, list_path, now, false).ok()?;
            clear_match(&candidates(&list, folder, addon.title.as_deref().unwrap_or(folder)))?.id
        }
    };
    let entry = check_id(client, api_base, &id, flavors, now).ok()?;
    entry.release.as_ref()?;
    let info = update::info(&entry, addon.version.as_deref(), false);
    cache.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), entry);
    Some((id, info))
}

// ---------- finding an addon's WoWInterface page by its folder name (1.0.20) ----------

/// One addon of WoWInterface's complete list, reduced to what is needed to match a folder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    /// The folders its download contains.
    pub dirs: Vec<String>,
}

/// The saved copy of WoWInterface's list. Fetched only when something asks for it, and at most once a day.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct List {
    pub fetched_at: u64,
    pub entries: Vec<Entry>,
}

/// How old the saved list may be before it is fetched again.
pub const LIST_FRESH_SECS: u64 = 24 * 60 * 60;
static LIST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl List {
    pub fn load(path: &Path) -> List {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't save the WoWInterface list: {e}"))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self).map_err(|e| e.to_string())?).map_err(|e| format!("Couldn't save the WoWInterface list: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't save the WoWInterface list: {e}"))
    }

    /// Reads WoWInterface's `filelist.json`.
    pub fn parse(body: &str, now: u64) -> Result<List, String> {
        let v: serde_json::Value = serde_json::from_str(body).map_err(|_| "WoWInterface's list wasn't in the expected form.".to_string())?;
        let all = v.as_array().ok_or("WoWInterface's list wasn't in the expected form.")?;
        let text = |o: &serde_json::Value, k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let entries: Vec<Entry> = all
            .iter()
            .filter_map(|o| {
                let id = text(o, "UID");
                let dirs: Vec<String> = o.get("UIDir").and_then(|d| d.as_array()).map(|d| d.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
                (!id.is_empty() && !dirs.is_empty()).then(|| Entry { id, name: text(o, "UIName"), author: text(o, "UIAuthorName"), version: text(o, "UIVersion"), dirs })
            })
            .collect();
        if entries.is_empty() {
            return Err("WoWInterface's list was empty.".to_string());
        }
        Ok(List { fetched_at: now, entries })
    }

    /// The saved list when it is fresh (or `force` is false and fetching fails), otherwise a new copy from WoWInterface.
    /// Several pages asking at once fetch it once.
    pub fn ensure(client: &Client, path: &Path, now: u64, force: bool) -> Result<List, String> {
        let _guard = LIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = List::load(path);
        if !saved.entries.is_empty() && (!force && now.saturating_sub(saved.fetched_at) < LIST_FRESH_SECS) {
            return Ok(saved);
        }
        let fetched = client.get(&format!("{API_BASE}/filelist.json")).map_err(|e| e.to_string()).and_then(|r| if r.status == 200 { List::parse(&r.body, now) } else { Err(format!("WoWInterface's list could not be read (answer {}).", r.status)) });
        match fetched {
            Ok(list) => {
                let _ = list.save(path); // a list that can't be saved is still used this time
                Ok(list)
            }
            Err(e) if !saved.entries.is_empty() => {
                let _ = e; // an older copy is better than none
                Ok(saved)
            }
            Err(e) => Err(e),
        }
    }
}

/// A WoWInterface addon that could be the one installed in a folder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Cand {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub url: String,
    /// The folder is the first one of its download (the addon's own, not a bundled library).
    pub primary: bool,
    /// Its name is the addon's name (spaces, punctuation and capitals ignored).
    pub same_name: bool,
}

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Every addon whose download contains `folder`, the likeliest first.
pub fn candidates(list: &List, folder: &str, title: &str) -> Vec<Cand> {
    let (want_t, want_f) = (plain(title), plain(folder));
    let mut out: Vec<Cand> = list
        .entries
        .iter()
        .filter(|e| e.dirs.iter().any(|d| d.eq_ignore_ascii_case(folder)))
        .map(|e| {
            let n = plain(&e.name);
            Cand {
                id: e.id.clone(),
                name: e.name.clone(),
                author: e.author.clone(),
                version: e.version.clone(),
                url: page_url(&e.id),
                primary: e.dirs.first().is_some_and(|d| d.eq_ignore_ascii_case(folder)),
                same_name: !n.is_empty() && (n == want_t || n == want_f),
            }
        })
        .collect();
    out.sort_by_key(|c| (!c.same_name, !c.primary, c.name.to_lowercase()));
    out
}

/// What the page is told about one folder: the candidates, and the one that is clear enough to use without asking.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Lookup {
    pub clear: Option<Cand>,
    pub candidates: Vec<Cand>,
}

/// The one to use without asking: the only one that has the addon's name AND ships the folder first. A single candidate
/// under another name is not enough (a fork or a bundle can ship the same folder name), so the person picks.
pub fn clear_match(c: &[Cand]) -> Option<Cand> {
    let strong: Vec<&Cand> = c.iter().filter(|x| x.primary && x.same_name).collect();
    (strong.len() == 1).then(|| strong[0].clone())
}

/// Downloads the file the last check found for one WoWInterface addon into the staging folder and inspects it there.
/// Plain https from WoWInterface's own file host, at most 200 MB. Nothing is installed or changed in the AddOns folder.
#[allow(clippy::too_many_arguments)]
pub fn stage_addon(api: &Client, files: &Client, api_base: &str, addons_dir: &Path, flavors: &[String], profile: &str, folder: &str, overrides: &Overrides, cache: &Cache, staging: &Path, now: u64, warning: Option<String>) -> Result<stage::Staged, String> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let src = match source::primary(&addon.sources, overrides.get(profile, folder)) {
        Some(s) if s.kind == Kind::Wowinterface => s,
        Some(s) => return Err(format!("This addon's source is {}, not WoWInterface.", s.label)),
        None => return Err("This addon has no known source. Use Change source to set one.".to_string()),
    };
    let cached = cache
        .profiles
        .get(profile)
        .and_then(|m| m.get(folder))
        .and_then(|c| c.release.as_ref())
        .filter(|r| r.provider == "wowinterface")
        .ok_or("There is no checked release to download. Check for updates first.")?;
    // the address is read again, so a file that was replaced since the check is not downloaded under the old version's name
    let r = api.get(&format!("{api_base}/filedetails/{}.json", src.id)).map_err(|e| e.to_string())?;
    let d = parse_details(&r.body, &src.id)?.ok_or_else(|| format!("WoWInterface has no addon with ID {}.", src.id))?;
    if d.version != cached.tag {
        return Err(format!("WoWInterface now offers {} instead of {}. Check for updates again.", d.version, cached.tag));
    }
    if d.download.is_empty() {
        return Err("WoWInterface gave no download address for this addon. Nothing was downloaded.".to_string());
    }
    let name = if crate::backup::valid_name(&d.file_name) && d.file_name.to_ascii_lowercase().ends_with(".zip") { d.file_name.clone() } else { format!("wowinterface-{}.zip", src.id) };
    let incoming = staging.join(format!(".download-wowi-{}-{}", std::process::id(), stage::unique_part()));
    let _ = std::fs::remove_dir_all(&incoming);
    let file = incoming.join(&name);
    let result = files.download(&d.download, &file, stage::MAX_ZIP_BYTES, std::time::Duration::from_secs(600)).map_err(|e| e.to_string()).and_then(|_| {
        let origin = stage::Origin {
            kind: "wowinterface",
            name: Some(format!("{} {}", if d.name.is_empty() { folder } else { &d.name }, d.version)),
            url: page_url(&src.id),
            slug: src.id.clone(),
            expected: Some(folder.to_string()),
            warning: warning.clone(),
        };
        stage::stage_from(&file, staging, addons_dir, flavors, profile, now, &origin)
    });
    let _ = std::fs::remove_dir_all(&incoming);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"[{"UID":"5086","UICATID":"45","UIVersion":"v431.1","UIDate":1797235965000,"UIMD5":"f9035324f6f35e45db3adf4601e14a48","UIFileName":"BigWigs-v431.1.zip","UIDownload":"https:\/\/cdn.wowinterface.com\/downloads\/getfile.php?id=5086&d=1797235965&minion","UIName":"BigWigs (Boss Timers & Tools)"}]"#;

    #[test]
    fn reads_the_answer_of_filedetails() {
        let d = parse_details(ANSWER, "5086").unwrap().unwrap();
        assert_eq!((d.id.as_str(), d.version.as_str(), d.file_name.as_str()), ("5086", "v431.1", "BigWigs-v431.1.zip"));
        assert_eq!(d.download, "https://cdn.wowinterface.com/downloads/getfile.php?id=5086&d=1797235965&minion");
        assert_eq!(d.date_ms, 1_797_235_965_000);
    }

    #[test]
    fn an_empty_or_odd_answer_is_no_addon_not_a_guess() {
        assert_eq!(parse_details("[]", "1").unwrap(), None);
        assert_eq!(parse_details("{\"ERROR\":\"x\"}", "1").unwrap(), None);
        assert!(parse_details("not json", "1").is_err());
        assert!(parse_details("[{\"UID\":\"1\"}]", "1").is_err(), "no version at all is not a release");
    }

    #[test]
    fn unix_milliseconds_become_a_date() {
        assert_eq!(iso(0), None);
        assert_eq!(iso(1_797_235_965_000).as_deref(), Some("2026-12-14T08:12:45Z"));
        assert_eq!(iso(951_782_400_000).as_deref(), Some("2000-02-29T00:00:00Z"));
    }

    #[test]
    fn the_release_carries_the_provider_and_the_download() {
        let r = release_of(&parse_details(ANSWER, "5086").unwrap().unwrap());
        assert_eq!((r.provider.as_str(), r.tag.as_str()), ("wowinterface", "v431.1"));
        assert_eq!(r.zips[0].name, "BigWigs-v431.1.zip");
        assert!(r.zips[0].url.starts_with("https://cdn.wowinterface.com/"));
        assert_eq!(r.url, "https://www.wowinterface.com/downloads/info5086");
    }

    #[test]
    fn a_newer_version_is_an_update_and_the_same_is_not() {
        let entry = Checked { key: cache_key("5086", &[]), checked_at: 1, release: Some(release_of(&parse_details(ANSWER, "5086").unwrap().unwrap())), note: None };
        assert_eq!(update::info(&entry, Some("v430.2"), false).status, "update");
        assert_eq!(update::info(&entry, Some("431.1"), false).status, "up_to_date");
        assert_eq!(update::info(&entry, Some("v432.0"), false).status, "newer");
    }

    fn list() -> List {
        let e = |id: &str, name: &str, dirs: &[&str]| Entry { id: id.into(), name: name.into(), author: "a".into(), version: "1".into(), dirs: dirs.iter().map(|d| d.to_string()).collect() };
        List { fetched_at: 1, entries: vec![e("1", "WhatsTraining", &["WhatsTraining"]), e("2", "Bundle of Libs", &["Ace3", "LibStub"]), e("3", "Ace3", &["Ace3"]), e("4", "Some Pack", &["Pack", "Ace3"]), e("5", "Pawn", &["Pawn", "PawnLib"])] }
    }

    #[test]
    fn the_list_is_read_from_the_filelist_answer() {
        let body = r#"[{"UID":"7","UIName":"CTMod","UIAuthorName":"X","UIVersion":"1.0","UIDir":["CT_Core","CT_BarMod"]},{"UID":"8","UIName":"NoDirs","UIDir":[]}]"#;
        let l = List::parse(body, 5).unwrap();
        assert_eq!((l.fetched_at, l.entries.len()), (5, 1), "an entry with no folders can never be matched");
        assert!(List::parse("[]", 5).is_err());
        assert!(List::parse("{}", 5).is_err());
    }

    #[test]
    fn a_folder_that_only_one_addon_ships_is_a_clear_match() {
        let c = candidates(&list(), "WhatsTraining", "What's Training");
        assert_eq!(c.len(), 1);
        assert_eq!(clear_match(&c).unwrap().id, "1");
        assert!(c[0].primary && c[0].same_name);
    }

    #[test]
    fn a_folder_many_addons_ship_is_clear_only_with_its_own_name() {
        let c = candidates(&list(), "Ace3", "Ace3");
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].id, "3", "the addon of that name comes first");
        assert_eq!(clear_match(&c).unwrap().id, "3");
        // two addons of the same name that both ship the folder first: nothing is clear, the person picks
        let mut twice = list();
        twice.entries.push(Entry { id: "9".into(), name: "Ace3".into(), author: "b".into(), version: "2".into(), dirs: vec!["Ace3".into()] });
        let c = candidates(&twice, "Ace3", "Ace3");
        assert_eq!(c.len(), 4);
        assert!(clear_match(&c).is_none());
        // a folder only shipped inside bundles, under another title: nothing is clear either
        let bundled = candidates(&list(), "LibStub", "Something Else");
        assert_eq!(bundled.len(), 1, "the only addon that ships it is still a candidate to pick");
        assert!(clear_match(&bundled).is_none(), "but not one to use without asking");
    }

    #[test]
    fn a_folder_nobody_ships_matches_nothing() {
        assert!(candidates(&list(), "Missing", "Missing").is_empty());
        assert!(clear_match(&[]).is_none());
    }

    #[test]
    fn folder_names_match_without_regard_to_capitals() {
        assert_eq!(candidates(&list(), "pawn", "Pawn").len(), 1);
    }
}
