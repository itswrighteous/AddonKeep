//! "Automatic" sources (0.24.0): is there a direct GitHub release source for an addon that is on CurseForge?
//!
//! A GitHub source needs no browser, so it is quicker and lighter than CurseForge. A repository is only used
//! when more than its name ties it to the addon: the public GitHub addon index (a CSV kept by the community)
//! lists the repository with the SAME CurseForge project ID the addon's .toc states, the repository publishes
//! `release.json` (so compatibility with your game can be proven), and the one check that asks GitHub for its
//! releases really finds a usable one for your game. Anything ambiguous (two repositories claim one project,
//! the .toc names another repository) is not used. If the GitHub side fails or has nothing usable, the
//! CurseForge route is used as before; you can also pin an addon to either side with Change source.
//!
//! What is remembered (`discovered.json`, the app's own folder): per addon, the repository and whether the
//! check found it usable. A failure is remembered for a day, so every scan does not ask again.

use crate::net::{Client, NetError};
use crate::source::{Kind, Overrides};
use crate::update::{self, Cache, UpdateInfo};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

pub const INDEX_URL: &str = "https://raw.githubusercontent.com/layday/github-wow-addon-catalogue/main/addons.csv";
pub const INDEX_HOSTS: &[&str] = &["raw.githubusercontent.com"];
/// The index is looked at again after this long.
pub const INDEX_MAX_AGE_SECS: u64 = 24 * 3600;
/// A GitHub source that did not work is not tried again for this long.
pub const NEGATIVE_SECS: u64 = 24 * 3600;
/// At most this many repositories are asked per window (GitHub's unauthenticated limit is 60 requests an hour).
pub const VERIFY_PER_WINDOW: usize = 8;
const WINDOW_SECS: u64 = 600;

/// The client for the index: raw.githubusercontent.com only, a bigger size limit than the API client.
pub fn index_client() -> Client {
    Client::new(INDEX_HOSTS).with_max_bytes(12 * 1024 * 1024)
}

// ---------- the index ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub repo: String,
    pub curse: String,
    pub release_json: bool,
}

/// Splits CSV text into records (quotes, doubled quotes and line breaks inside quotes are handled).
fn records(text: &str) -> Vec<Vec<String>> {
    let (mut out, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut chars) = (false, text.chars().peekable());
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            }
            (true, _) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    out.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            (false, _) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        out.push(row);
    }
    out
}

fn repo_name_ok(r: &str) -> bool {
    let mut parts = r.split('/');
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else { return false };
    let ok = |s: &str| !s.is_empty() && s.len() <= 100 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    ok(a) && ok(b)
}

/// The rows of the public index that carry a CurseForge project ID.
pub fn parse_index(text: &str) -> Result<Vec<Row>, String> {
    let recs = records(text);
    let head = recs.first().ok_or("The public GitHub index was empty.")?;
    let col = |name: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let (Some(repo), Some(curse)) = (col("full_name"), col("curse_id")) else {
        return Err("The public GitHub index was not in the expected format.".to_string());
    };
    let rj = col("has_release_json");
    let mut rows = Vec::new();
    for r in &recs[1..] {
        let (name, id) = (r.get(repo).map(|s| s.trim()).unwrap_or(""), r.get(curse).map(|s| s.trim()).unwrap_or(""));
        if repo_name_ok(name) && !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
            rows.push(Row { repo: name.to_string(), curse: id.to_string(), release_json: rj.and_then(|i| r.get(i)).is_some_and(|v| v.trim().eq_ignore_ascii_case("true")) });
        }
    }
    Ok(rows)
}

/// The index from the saved copy when it is young enough, otherwise from the web (the saved copy is used
/// again when the web can't be reached). `Err` when there is neither.
pub fn load_index(client: &Client, saved: &Path, now: u64) -> Result<Vec<Row>, String> {
    let age = std::fs::metadata(saved).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|d| d.as_secs());
    if age.is_some_and(|a| a < INDEX_MAX_AGE_SECS) {
        if let Some(rows) = std::fs::read_to_string(saved).ok().and_then(|t| parse_index(&t).ok()) {
            return Ok(rows);
        }
    }
    let _ = now;
    match client.get_accept(INDEX_URL, "text/csv") {
        Ok(r) if r.status == 200 => {
            let rows = parse_index(&r.body)?;
            if let Some(dir) = saved.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = saved.with_extension("csv.tmp");
            if std::fs::write(&tmp, &r.body).is_ok() {
                let _ = std::fs::rename(&tmp, saved);
            }
            Ok(rows)
        }
        other => match std::fs::read_to_string(saved).ok().and_then(|t| parse_index(&t).ok()) {
            Some(rows) => Ok(rows),
            None => Err(match other {
                Ok(r) => format!("The public GitHub index answered with {}.", r.status),
                Err(e) => e.to_string(),
            }),
        },
    }
}

/// The one repository the index ties to this CurseForge project, if that is clear: exactly one repository claims it,
/// it publishes release.json, and the addon's own .toc names no other repository.
pub fn candidate(rows: &[Row], curse_id: &str, toc_repos: &[String]) -> Option<String> {
    let mut repos: Vec<&Row> = Vec::new();
    for r in rows.iter().filter(|r| r.curse == curse_id) {
        if !repos.iter().any(|x| x.repo.eq_ignore_ascii_case(&r.repo)) {
            repos.push(r);
        }
    }
    if repos.len() != 1 || !repos[0].release_json {
        return None;
    }
    let repo = &repos[0].repo;
    if toc_repos.iter().any(|t| !t.eq_ignore_ascii_case(repo)) {
        return None;
    }
    Some(repo.clone())
}

// ---------- what was learned, per addon ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub repo: String,
    /// The check found a usable release there.
    pub usable: bool,
    pub checked_at: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Store {
    #[serde(default)]
    pub profiles: BTreeMap<String, BTreeMap<String, Entry>>,
}

static FILE_LOCK: Mutex<()> = Mutex::new(());

impl Store {
    pub fn load(path: &Path) -> Store {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't save what was found about sources: {e}"))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self).map_err(|e| e.to_string())?).map_err(|e| format!("Couldn't save what was found about sources: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't save what was found about sources: {e}"))
    }

    pub fn get(&self, profile: &str, folder: &str) -> Option<&Entry> {
        self.profiles.get(profile)?.get(folder)
    }

    /// Records one answer on top of the file as it is now (checks may run side by side).
    pub fn remember(path: &Path, profile: &str, folder: &str, entry: Entry) -> Result<(), String> {
        let _lock = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Store::load(path);
        s.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), entry);
        s.save(path)
    }

    /// Forgets what was found for one addon (for example when you pin its source).
    pub fn forget(path: &Path, profile: &str, folder: &str) {
        let _lock = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Store::load(path);
        if let Some(m) = s.profiles.get_mut(profile) {
            m.remove(folder);
        }
        let _ = s.save(path);
    }
}

/// `overrides` as the checks and the list should see them: the sources you set, plus (where you set none) the GitHub
/// repositories that were found usable. NEVER save the result: found sources are not yours.
pub fn effective(overrides: &Overrides, store: &Store, profile: &str) -> Overrides {
    let mut out = overrides.clone();
    if let Some(m) = store.profiles.get(profile) {
        for (folder, e) in m {
            if e.usable {
                out.add_found(profile, folder, Kind::Github, e.repo.clone());
            }
        }
    }
    out
}

// ---------- a limit on how many repositories are asked ----------

static ASKED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// True (and counts it) while fewer than `VERIFY_PER_WINDOW` repositories were asked in the last ten minutes.
pub fn may_ask(now: u64) -> bool {
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|t| now.saturating_sub(*t) < WINDOW_SECS);
    if asked.len() >= VERIFY_PER_WINDOW {
        return false;
    }
    asked.push(now);
    true
}

// ---------- the check ----------

pub enum Auto {
    /// The answer came from GitHub (a source you set, a found one, or one just found).
    Github(UpdateInfo),
    /// Nothing automatic applies or GitHub could not be used: go on with the addon's own source as before (CurseForge,
    /// for the addons this is about). `note` says why GitHub was not used, when something deserves a word.
    Normal { note: Option<String> },
}

/// Everything the check needs besides the addon itself.
pub struct Ctx<'a> {
    pub api: &'a Client,
    pub api_base: &'a str,
    pub index: &'a Client,
    pub addons: &'a Path,
    pub flavors: &'a [String],
    pub profile: &'a str,
    pub allow_beta: bool,
    pub index_path: &'a Path,
    pub store_path: &'a Path,
    pub force: bool,
    pub now: u64,
}

fn usable(info: &UpdateInfo) -> bool {
    info.status != "no_release"
}

/// Tries GitHub first for an addon whose source is CurseForge and that you did not pin, and uses it only when the
/// check there finds a usable release. `plain` are the sources as you set them (not `effective`).
pub fn check_github_first(c: &Ctx, plain: &Overrides, folder: &str, cache: &mut Cache) -> Auto {
    if plain.get(c.profile, folder).is_some() {
        return Auto::Normal { note: None }; // you chose; nothing automatic
    }
    let addon = crate::scan::scan_one(c.addons, folder, c.flavors);
    let toc_repos: Vec<String> = addon.sources.iter().filter(|s| s.kind == Kind::Github).map(|s| s.id.clone()).collect();
    let Some(curse) = addon.sources.iter().find(|s| s.kind == Kind::Curseforge).map(|s| s.id.clone()) else {
        return Auto::Normal { note: None };
    };
    let store = Store::load(c.store_path);
    let known = store.get(c.profile, folder).cloned();
    // a repository that was found usable earlier: ask it again; if it no longer works, remember that and fall back
    // a failed one is left alone for a day
    let repo = match &known {
        Some(e) if e.usable => e.repo.clone(),
        Some(e) if c.now.saturating_sub(e.checked_at) < NEGATIVE_SECS => return Auto::Normal { note: None },
        _ => {
            let Ok(rows) = load_index(c.index, c.index_path, c.now) else { return Auto::Normal { note: None } };
            match candidate(&rows, &curse, &toc_repos) {
                Some(r) => r,
                None => return Auto::Normal { note: None },
            }
        }
    };
    let was_usable = known.as_ref().is_some_and(|e| e.usable);
    if !was_usable && !may_ask(c.now) {
        return Auto::Normal { note: None }; // over the limit for now; stays on CurseForge until a later check
    }
    let mut temp = plain.clone();
    temp.add_found(c.profile, folder, Kind::Github, repo.clone());
    let result = update::check_addon(c.api, c.api_base, c.addons, c.flavors, c.profile, folder, c.allow_beta, &temp, cache, c.force, c.now);
    match result {
        Ok(info) if usable(&info) => {
            if !was_usable {
                let _ = Store::remember(c.store_path, c.profile, folder, Entry { repo, usable: true, checked_at: c.now });
            }
            Auto::Github(info)
        }
        other => {
            let rate = matches!(&other, Err(m) if m.contains("request limit"));
            if !rate {
                let _ = Store::remember(c.store_path, c.profile, folder, Entry { repo: repo.clone(), usable: false, checked_at: c.now });
            }
            let why = match other {
                Err(m) => m,
                Ok(_) => "it has no release for your game".to_string(),
            };
            Auto::Normal { note: Some(format!("GitHub ({repo}) was tried first and could not be used ({why}); CurseForge is used instead.")) }
        }
    }
}

/// CurseForge could not be read (its browser check did not clear): the GitHub project the public index ties to this
/// CurseForge project, when exactly one repository claims it, it publishes release.json and it has a usable release for
/// this game. Used for this run only: nothing is saved about the addon's source, whatever you set stays as it is.
pub fn github_fallback(c: &Ctx, curse_id: &str, folder: &str, cache: &mut Cache) -> Option<(String, UpdateInfo)> {
    let addon = crate::scan::scan_one(c.addons, folder, c.flavors);
    let toc_repos: Vec<String> = addon.sources.iter().filter(|s| s.kind == Kind::Github).map(|s| s.id.clone()).collect();
    let rows = load_index(c.index, c.index_path, c.now).ok()?;
    let repo = candidate(&rows, curse_id, &toc_repos)?;
    if !may_ask(c.now) {
        return None;
    }
    let mut temp = Overrides::default();
    temp.add_found(c.profile, folder, Kind::Github, repo.clone());
    match update::check_addon(c.api, c.api_base, c.addons, c.flavors, c.profile, folder, c.allow_beta, &temp, cache, c.force, c.now) {
        Ok(info) if usable(&info) => Some((repo, info)),
        _ => None,
    }
}

/// Used when the network answer is an error that should not be remembered as "no source".
pub fn is_temporary(e: &NetError) -> bool {
    matches!(e, NetError::Offline(_) | NetError::RateLimited(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSV: &str = "full_name,description,curse_id,wowi_id,wago_id,has_release_json\n\
        a/one,\"A, with comma\",100,,,true\n\
        b/two,\"multi\nline \"\"quoted\"\"\",200,,,false\n\
        c/three,x,300,,,true\n\
        d/three-fork,x,300,,,true\n\
        e/four,x,,,,true\n\
        bad name,x,400,,,true\n";

    #[test]
    fn reads_the_index_with_quotes_and_line_breaks_inside_fields() {
        let rows = parse_index(CSV).unwrap();
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert_eq!(rows[0], Row { repo: "a/one".into(), curse: "100".into(), release_json: true });
        assert_eq!(rows[1], Row { repo: "b/two".into(), curse: "200".into(), release_json: false });
        assert!(parse_index("nonsense\n1,2").is_err());
        assert!(parse_index("").is_err());
    }

    #[test]
    fn only_a_clear_repository_with_release_json_is_a_candidate() {
        let rows = parse_index(CSV).unwrap();
        assert_eq!(candidate(&rows, "100", &[]).as_deref(), Some("a/one"));
        assert_eq!(candidate(&rows, "200", &[]), None, "no release.json: compatibility could never be proven");
        assert_eq!(candidate(&rows, "300", &[]), None, "two repositories claim it: a fork may be one of them");
        assert_eq!(candidate(&rows, "999", &[]), None);
        assert_eq!(candidate(&rows, "100", &["A/One".to_string()]).as_deref(), Some("a/one"), "the same repository named in the .toc agrees");
        assert_eq!(candidate(&rows, "100", &["z/other".to_string()]), None, "the .toc names another repository");
    }

    #[test]
    fn found_sources_are_added_for_reading_but_yours_win_and_nothing_found_is_ever_yours() {
        let mut yours = Overrides::default();
        yours.set("forever", "Pinned", Kind::Curseforge, "5".into());
        let mut store = Store::default();
        let e = |repo: &str, usable| Entry { repo: repo.into(), usable, checked_at: 1 };
        let m = store.profiles.entry("forever".into()).or_default();
        m.insert("Found".into(), e("a/one", true));
        m.insert("Pinned".into(), e("a/two", true));
        m.insert("Failed".into(), e("a/three", false));
        let eff = effective(&yours, &store, "forever");
        let s = eff.get("forever", "Found").unwrap();
        assert_eq!((s.kind, s.id.as_str(), s.origin), (Kind::Github, "a/one", "found"));
        assert_eq!(eff.get("forever", "Pinned").unwrap().kind, Kind::Curseforge, "your choice wins");
        assert!(eff.get("forever", "Failed").is_none());
        assert!(yours.get("forever", "Found").is_none(), "the original is untouched");
    }

    #[test]
    fn the_store_round_trips_and_remembers_one_answer_at_a_time() {
        let dir = std::env::temp_dir().join(format!("disc-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("discovered.json");
        Store::remember(&path, "forever", "A", Entry { repo: "a/one".into(), usable: true, checked_at: 5 }).unwrap();
        Store::remember(&path, "forever", "B", Entry { repo: "b/two".into(), usable: false, checked_at: 6 }).unwrap();
        let s = Store::load(&path);
        assert_eq!(s.get("forever", "A").unwrap().repo, "a/one");
        assert!(!s.get("forever", "B").unwrap().usable);
        Store::forget(&path, "forever", "A");
        assert!(Store::load(&path).get("forever", "A").is_none());
        assert!(Store::load(&path).get("forever", "B").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_automatic_happens_for_a_source_you_set_or_a_failure_left_alone_for_a_day() {
        let dir = std::env::temp_dir().join(format!("disc-auto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let addons = dir.join("AddOns");
        std::fs::create_dir_all(addons.join("A")).unwrap();
        std::fs::write(addons.join("A").join("A.toc"), "## Interface: 11508
## Version: 1
## X-Curse-Project-ID: 100
").unwrap();
        let (store, index) = (dir.join("discovered.json"), dir.join("github-index.csv"));
        std::fs::write(&index, CSV).unwrap(); // a fresh saved index: nothing is fetched
        let (api, idx, flavors) = (Client::github(), index_client(), Vec::<String>::new());
        let ctx = Ctx { api: &api, api_base: "http://127.0.0.1:9", index: &idx, addons: &addons, flavors: &flavors, profile: "forever", allow_beta: false, index_path: &index, store_path: &store, force: true, now: 100_000 };
        let mut cache = Cache::default();
        // you pinned CurseForge: no GitHub is tried
        let mut pinned = Overrides::default();
        pinned.set("forever", "A", Kind::Curseforge, "100".into());
        assert!(matches!(check_github_first(&ctx, &pinned, "A", &mut cache), Auto::Normal { note: None }));
        // an earlier failure, 1 hour ago: left alone (no request is made, no note)
        Store::remember(&store, "forever", "A", Entry { repo: "a/one".into(), usable: false, checked_at: 100_000 - 3600 }).unwrap();
        assert!(matches!(check_github_first(&ctx, &Overrides::default(), "A", &mut cache), Auto::Normal { note: None }));
        // an addon with no CurseForge ID at all: nothing to look up
        std::fs::create_dir_all(addons.join("B")).unwrap();
        std::fs::write(addons.join("B").join("B.toc"), "## Interface: 11508
").unwrap();
        assert!(matches!(check_github_first(&ctx, &Overrides::default(), "B", &mut cache), Auto::Normal { note: None }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_few_repositories_are_asked_per_window() {
        ASKED.lock().unwrap().clear();
        let base = 1_000_000;
        for _ in 0..VERIFY_PER_WINDOW {
            assert!(may_ask(base));
        }
        assert!(!may_ask(base + 1));
        assert!(may_ask(base + WINDOW_SECS + 1), "the window moves on");
        ASKED.lock().unwrap().clear();
    }
}
