//! Checking GitHub for newer releases of an addon. Nothing here installs or downloads anything:
//! it only asks GitHub for the list of releases and compares versions.
//!
//! Rules (all shown to you, nothing hidden):
//! - Channel: stable releases only, unless "Allow beta addon releases" is on for the game.
//!   A release counts as beta when GitHub marks it "pre-release" or its tag/name has the
//!   word alpha or beta in it.
//! - Only the newest release in your channel is looked at. Drafts are never shown.
//! - Versions are compared as dotted numbers when both look like that ("v1.2.10" is newer than
//!   "1.2.9"). Anything else that differs is reported as "Different", never guessed as newer.
//! - Which ZIP to download is only a hint here (file names with your flavors in them); the
//!   real answer comes from the ZIP's own .toc when downloading arrives.

use crate::cfcheck::{self, CfError, Session};
use crate::curseforge::{self as cf, Target};
use crate::net::{Client, NetError};
use crate::scan;
use crate::source::{self, Kind, Overrides};
use crate::stage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// A result younger than this is reused instead of asking GitHub again (unless forced).
pub const FRESH_SECS: u64 = 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ZipAsset {
    pub name: String,
    pub size: u64,
    /// Where the file can be downloaded (older saved results have none: a download asks GitHub again).
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: Option<String>,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub url: String,
    pub zips: Vec<ZipAsset>,
    /// The ZIP that looks right for your flavors, if it can be told by name.
    pub file: Option<String>,
    pub file_note: Option<String>,
    /// "github" or "curseforge" (older saved results say nothing: they are GitHub's).
    #[serde(default)]
    pub provider: String,
    /// CurseForge only: the game versions the file lists, used to tell a name that merely states
    /// a game version from one that states the addon's version.
    #[serde(default)]
    pub game_versions: Vec<String>,
}

/// What was learned the last time GitHub was asked about one addon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// Repository, channel and flavors at the time. A result is only used while these are unchanged.
    pub key: String,
    pub checked_at: u64,
    /// None: no release fits (see `note`).
    pub release: Option<ReleaseInfo>,
    pub note: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cache {
    /// profile id -> addon folder -> last check
    #[serde(default)]
    pub profiles: BTreeMap<String, BTreeMap<String, Checked>>,
    /// CurseForge project ID -> the name its page has in the address (saved so the next check
    /// doesn't need an extra page load; every page is verified by its Project ID anyway).
    #[serde(default)]
    pub slugs: BTreeMap<String, String>,
}

impl Cache {
    /// Puts into `self` only what `after` changed compared with `before`, so checks that ran at the same time
    /// (each started from its own copy of the file) don't wipe out each other's results.
    pub fn merge_changes(&mut self, before: &Cache, after: &Cache) {
        for (profile, folders) in &after.profiles {
            for (folder, checked) in folders {
                if before.profiles.get(profile).and_then(|f| f.get(folder)) != Some(checked) {
                    self.profiles.entry(profile.clone()).or_default().insert(folder.clone(), checked.clone());
                }
            }
        }
        for (id, slug) in &after.slugs {
            if before.slugs.get(id) != Some(slug) {
                self.slugs.insert(id.clone(), slug.clone());
            }
        }
    }
    pub fn load(path: &Path) -> Cache {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't save update results: {e}"))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self).map_err(|e| e.to_string())?).map_err(|e| format!("Couldn't save update results: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't save update results: {e}"))
    }
}

/// What the page shows for one addon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateInfo {
    /// "update", "up_to_date", "newer" (you have something newer than the latest release),
    /// "different" (can't be compared), "unknown_installed" (no version in the .toc), "no_release".
    pub status: &'static str,
    pub checked_at: u64,
    pub installed: Option<String>,
    pub latest: Option<ReleaseInfo>,
    pub note: Option<String>,
    /// True when beta releases were included in this check.
    pub beta: bool,
}

pub fn key(repo: &str, allow_beta: bool, flavors: &[String]) -> String {
    format!("{}|{}|{}", repo.to_lowercase(), allow_beta, flavors.join(",").to_lowercase())
}

// ---------- reading GitHub's answer ----------

#[derive(Debug, Clone)]
struct Release {
    tag: String,
    name: Option<String>,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    url: String,
    zips: Vec<ZipAsset>,
    /// The address of the release's `release.json`, when it has one.
    release_json: Option<String>,
}

fn parse_releases(body: &str, repo: &str) -> Result<Vec<Release>, NetError> {
    let bad = || NetError::Other("GitHub's answer wasn't in the expected form.".into());
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| bad())?;
    let list = v.as_array().ok_or_else(bad)?;
    let mut out = Vec::new();
    for r in list {
        let Some(tag) = r.get("tag_name").and_then(|x| x.as_str()) else { continue };
        let text = |k: &str| r.get(k).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
        let zips = r
            .get("assets")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let name = x.get("name")?.as_str()?;
                        name.to_ascii_lowercase().ends_with(".zip").then(|| ZipAsset { name: name.to_string(), size: x.get("size").and_then(|s| s.as_u64()).unwrap_or(0), url: x.get("browser_download_url").and_then(|u| u.as_str()).unwrap_or("").to_string() })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(Release {
            tag: tag.to_string(),
            name: text("name"),
            draft: r.get("draft").and_then(|x| x.as_bool()).unwrap_or(false),
            prerelease: r.get("prerelease").and_then(|x| x.as_bool()).unwrap_or(false),
            published_at: text("published_at"),
            url: text("html_url").unwrap_or_else(|| format!("https://github.com/{repo}/releases/tag/{tag}")),
            zips,
            release_json: r.get("assets").and_then(|a| a.as_array()).and_then(|a| a.iter().find(|x| x.get("name").and_then(|n| n.as_str()) == Some("release.json"))).and_then(|x| x.get("browser_download_url")).and_then(|x| x.as_str()).map(|s| s.to_string()),
        });
    }
    Ok(out)
}

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).map(|t| t.to_string()).collect()
}

fn is_beta(r: &Release) -> bool {
    r.prerelease || [Some(&r.tag), r.name.as_ref()].into_iter().flatten().any(|t| tokens(t).iter().any(|w| ["alpha", "beta"].iter().any(|b| w.strip_prefix(b).is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit())))))
}

/// Words that name a game flavor in release file names.
fn flavor_words(flavor: &str) -> &'static [&'static str] {
    match flavor.to_ascii_lowercase().as_str() {
        "standard" | "mainline" => &["mainline", "retail"],
        "forever" => &["forever"],
        "camelot" => &["camelot"],
        "vanilla" => &["vanilla"],
        "classic" => &["classic"],
        "tbc" => &["tbc", "bcc"],
        "wrath" => &["wrath", "wotlk"],
        "cata" => &["cata", "cataclysm"],
        "mists" => &["mists", "mop"],
        _ => &[],
    }
}
const ALL_FLAVOR_WORDS: &[&str] = &["mainline", "retail", "forever", "camelot", "vanilla", "classic", "tbc", "bcc", "wrath", "wotlk", "cata", "cataclysm", "mists", "mop"];

/// Which ZIP looks right, judged only from file names and your flavor order.
fn guess_file(zips: &[ZipAsset], flavors: &[String]) -> (Option<String>, Option<String>) {
    match zips.len() {
        0 => return (None, Some("No ZIP file is attached to this release.".to_string())),
        1 => return (Some(zips[0].name.clone()), None),
        _ => {}
    }
    for flavor in flavors {
        let words = flavor_words(flavor);
        let hits: Vec<&ZipAsset> = zips.iter().filter(|z| tokens(&z.name).iter().any(|t| words.contains(&t.as_str()))).collect();
        match hits.len() {
            0 => continue,
            1 => return (Some(hits[0].name.clone()), Some(format!("Picked by its name ({flavor})."))),
            _ => return (None, Some(format!("Several ZIP files mention {flavor}, so the app can't tell which one fits."))),
        }
    }
    let plain: Vec<&ZipAsset> = zips.iter().filter(|z| !tokens(&z.name).iter().any(|t| ALL_FLAVOR_WORDS.contains(&t.as_str()))).collect();
    if plain.len() == 1 {
        return (Some(plain[0].name.clone()), Some("Not named for a particular game.".to_string()));
    }
    (None, Some("Several ZIP files are attached and none is named for your flavors. This is settled when downloading arrives.".to_string()))
}

fn build(body: &str, repo: &str, allow_beta: bool, flavors: &[String]) -> Result<(Option<ReleaseInfo>, Option<String>), NetError> {
    let releases = parse_releases(body, repo)?;
    if releases.is_empty() {
        return Ok((None, Some("This repository has no releases (it may only publish tags).".to_string())));
    }
    let Some(r) = releases.iter().find(|r| !r.draft && (allow_beta || !is_beta(r))) else {
        let only_beta = releases.iter().any(|r| !r.draft && is_beta(r));
        return Ok((None, Some(if only_beta { "Only beta releases exist. Turn on \"Allow beta addon releases\" in Settings to see them.".to_string() } else { "This repository has no published releases.".to_string() })));
    };
    let (file, file_note) = guess_file(&r.zips, flavors);
    Ok((
        Some(ReleaseInfo { tag: r.tag.clone(), name: r.name.clone(), published_at: r.published_at.clone(), prerelease: is_beta(r), url: r.url.clone(), zips: r.zips.clone(), file, file_note, provider: "github".into(), game_versions: Vec::new() }),
        None,
    ))
}

// ---------- comparing versions ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Same,
    /// The latest release is newer than what is installed.
    Newer,
    /// What is installed is newer than the latest release.
    Older,
    Different,
}

/// Dotted numbers and what follows them, or nothing when it doesn't look like a version number.
fn split_version(v: &str) -> Option<(Vec<u64>, String)> {
    let t = v.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (num, rest) = t.split_at(end);
    let num = num.trim_end_matches('.');
    if num.is_empty() || num.starts_with('.') || num.contains("..") {
        return None;
    }
    // "1b2c3" (a hash) is not a version: what follows the numbers must be a separator.
    let rest = rest.trim_start_matches('.');
    if !rest.is_empty() && !rest.starts_with(['-', '_', '+', ' ']) && !t[num.len()..].starts_with(['-', '_', '+', ' ']) {
        return None;
    }
    let parts = num.split('.').map(|p| p.parse::<u64>().unwrap_or(u64::MAX)).collect();
    let rest = rest.trim_start_matches(['-', '_', '+', ' ']).to_lowercase();
    // A game name tacked on the end ("12.9.0-Forever") doesn't make it a different version.
    let rest = if ALL_FLAVOR_WORDS.contains(&rest.as_str()) { String::new() } else { rest };
    Some((parts, rest))
}

pub fn compare(installed: &str, latest: &str) -> Cmp {
    match (split_version(installed), split_version(latest)) {
        (Some((a, ra)), Some((b, rb))) => {
            let n = a.len().max(b.len());
            for i in 0..n {
                let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
                if x != y {
                    return if y > x { Cmp::Newer } else { Cmp::Older };
                }
            }
            if ra == rb { Cmp::Same } else { Cmp::Different }
        }
        _ => {
            if installed.trim().eq_ignore_ascii_case(latest.trim()) { Cmp::Same } else { Cmp::Different }
        }
    }
}

pub fn info(entry: &Checked, installed: Option<&str>, beta: bool) -> UpdateInfo {
    let status = match (&entry.release, installed) {
        (None, _) => "no_release",
        (Some(_), None) => "unknown_installed",
        (Some(r), Some(v)) if r.provider == "curseforge" => match cf::compare_versions(v, &r.tag, &r.game_versions).0 {
            cf::Rel::Same => "up_to_date",
            cf::Rel::Older => "update",
            cf::Rel::Newer => "newer",
            cf::Rel::Unknown => "different",
        },
        (Some(r), Some(v)) => match compare(v, &r.tag) {
            Cmp::Same => "up_to_date",
            Cmp::Newer => "update",
            Cmp::Older => "newer",
            Cmp::Different => "different",
        },
    };
    UpdateInfo { status, checked_at: entry.checked_at, installed: installed.map(|s| s.to_string()), latest: entry.release.clone(), note: entry.note.clone(), beta }
}

// ---------- asking GitHub ----------

/// Asks GitHub for the releases of `repo`.
pub fn fetch(client: &Client, api_base: &str, repo: &str, allow_beta: bool, flavors: &[String], now: u64) -> Result<Checked, NetError> {
    let r = client.get(&format!("{api_base}/repos/{repo}/releases?per_page=30"))?;
    let k = key(repo, allow_beta, flavors);
    if r.status == 404 {
        return Ok(Checked { key: k, checked_at: now, release: None, note: Some(format!("GitHub has no repository called {repo}, or it is private.")) });
    }
    from_json(&r.body, repo, allow_beta, flavors, now)
}

/// Builds a result from GitHub's list of releases (the part of `fetch` that needs no internet).
pub fn from_json(body: &str, repo: &str, allow_beta: bool, flavors: &[String], now: u64) -> Result<Checked, NetError> {
    let (release, note) = build(body, repo, allow_beta, flavors)?;
    Ok(Checked { key: key(repo, allow_beta, flavors), checked_at: now, release, note })
}

/// Everything for one addon of the selected game: read its .toc, find its GitHub source, reuse a
/// fresh result or ask GitHub, remember the answer. Nothing in the AddOns folder is changed.
#[allow(clippy::too_many_arguments)]
pub fn check_addon(
    client: &Client,
    api_base: &str,
    addons_dir: &Path,
    flavors: &[String],
    profile: &str,
    folder: &str,
    allow_beta: bool,
    overrides: &Overrides,
    cache: &mut Cache,
    force: bool,
    now: u64,
) -> Result<UpdateInfo, String> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let src = source::primary(&addon.sources, overrides.get(profile, folder));
    let src = match src {
        Some(s) if s.kind == Kind::Github => s,
        Some(s) => return Err(format!("This addon's source is {}. Only GitHub can be checked so far.", s.label)),
        None => return Err("This addon has no known source. Use Change source to set one.".to_string()),
    };
    let k = key(&src.id, allow_beta, flavors);
    if !force {
        if let Some(c) = cache.profiles.get(profile).and_then(|m| m.get(folder)) {
            if c.key == k && now.saturating_sub(c.checked_at) < FRESH_SECS {
                return Ok(info(c, addon.version.as_deref(), allow_beta));
            }
        }
    }
    let entry = fetch(client, api_base, &src.id, allow_beta, flavors, now).map_err(|e| e.to_string())?;
    let out = info(&entry, addon.version.as_deref(), allow_beta);
    cache.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), entry);
    Ok(out)
}

/// The saved result for an addon, if it is still about the same repository, channel and flavors.
pub fn saved(cache: &Cache, profile: &str, folder: &str, repo: &str, allow_beta: bool, flavors: &[String], installed: Option<&str>) -> Option<UpdateInfo> {
    saved_with_key(cache, profile, folder, &key(repo, allow_beta, flavors), installed, allow_beta)
}

/// Like `saved`, for a result whose key was made by the caller (CurseForge's, see `cf_key`).
pub fn saved_with_key(cache: &Cache, profile: &str, folder: &str, k: &str, installed: Option<&str>, beta: bool) -> Option<UpdateInfo> {
    let c = cache.profiles.get(profile)?.get(folder)?;
    (c.key == k).then(|| info(c, installed, beta))
}

// ---------- CurseForge ----------

/// A CurseForge result is only used while it is about the same project, game, game version and channel.
pub fn cf_key(project_id: &str, t: &Target) -> String {
    format!("curseforge:{project_id}|{}", t.scope())
}

/// The source of one addon folder as the checks see it (your choice first, then the .toc).
pub fn source_of(addons_dir: &Path, flavors: &[String], profile: &str, folder: &str, overrides: &Overrides) -> Option<source::Source> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    source::primary(&addon.sources, overrides.get(profile, folder))
}

/// What the person is told when reading CurseForge in the browser did not work. The first words
/// are what the page uses to decide whether it is worth carrying on with the other addons.
pub fn cf_error_text(e: CfError, challenge_secs: u64) -> String {
    match e {
        CfError::Cancelled => "Cancelled.".to_string(),
        CfError::ChallengeTimeout => format!("CurseForge's browser check did not clear (waited about {challenge_secs} seconds), so CurseForge was skipped. Nothing was changed. You can open the addon's CurseForge page and use Install from ZIP."),
        CfError::WrongProject(m) => m,
        CfError::NoId => "This source has no CurseForge project ID, so a page can't be verified. Nothing was read.".to_string(),
        CfError::Download(m) => m,
        CfError::Unreadable(title) => format!("A page loaded in the browser (no browser check), but the expected content was not recognised on it. Page title: \"{title}\". The page layout may have changed."),
        CfError::Browser(m) => {
            if ["ERR_INTERNET_DISCONNECTED", "ERR_NAME_NOT_RESOLVED", "ERR_CONNECTION", "ERR_NETWORK", "ERR_TIMED_OUT"].iter().any(|n| m.contains(n)) {
                format!("Couldn't reach CurseForge. Check your internet connection. ({m})")
            } else {
                format!("Browser problem: {m}")
            }
        }
    }
}

/// Everything for one addon whose source is CurseForge: reuse a fresh result or read the project's
/// public file list in the app's own browser, remember the answer. Nothing in the AddOns folder is
/// changed, and nothing is downloaded.
#[allow(clippy::too_many_arguments)]
pub fn check_curseforge(
    session: &mut Session,
    addons_dir: &Path,
    flavors: &[String],
    profile: &str,
    target: &Target,
    folder: &str,
    overrides: &Overrides,
    cache: &mut Cache,
    force: bool,
    now: u64,
) -> Result<UpdateInfo, String> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let src = match source::primary(&addon.sources, overrides.get(profile, folder)) {
        Some(s) if s.kind == Kind::Curseforge => s,
        Some(s) => return Err(format!("This addon's source is {}, not CurseForge.", s.label)),
        None => return Err("This addon has no known source. Use Change source to set one.".to_string()),
    };
    target.version()?; // a game version that can't be read is explained, not ignored
    let k = cf_key(&src.id, target);
    if !force {
        if let Some(c) = cache.profiles.get(profile).and_then(|m| m.get(folder)) {
            if c.key == k && now.saturating_sub(c.checked_at) < FRESH_SECS {
                return Ok(info(c, addon.version.as_deref(), target.allow_beta));
            }
        }
    }
    let known = cache.slugs.get(&src.id).cloned();
    let read = match session.read_project(&src.id, known.as_deref(), target) {
        Ok(r) => r,
        Err(e) => {
            if known.is_some() && matches!(e, CfError::WrongProject(_) | CfError::Unreadable(_)) {
                cache.slugs.remove(&src.id); // the remembered page name is looked up again next time
            }
            return Err(cf_error_text(e, session_challenge_secs(session)));
        }
    };
    cache.slugs.insert(src.id.clone(), read.slug.clone());
    let chosen = cf::choose(&read.releases, target, &read.notes);
    let release = chosen.release.map(|r| ReleaseInfo {
        tag: r.name.clone(),
        name: Some(r.name.clone()),
        published_at: (!r.date.is_empty()).then(|| r.date.clone()),
        prerelease: r.channel != "release",
        url: r.url.clone(),
        zips: Vec::new(),
        file: None,
        file_note: Some(format!("Supports {}", r.supports_text(6))),
        provider: "curseforge".into(),
        game_versions: r.versions.clone(),
    });
    let entry = Checked { key: k, checked_at: now, release, note: Some(chosen.note) };
    let out = info(&entry, addon.version.as_deref(), target.allow_beta);
    cache.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), entry);
    Ok(out)
}


// ---------- GitHub: download, choose the right file, stage (0.20.0) ----------

/// The interface number of a game version written as three numbers (1.60.1 -> 16001).
pub fn wanted_interface(game_version: &str) -> Option<u64> {
    let parts: Vec<&str> = game_version.trim().split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let n: Vec<u64> = parts.iter().map(|s| s.parse().ok()).collect::<Option<_>>()?;
    Some(n[0] * 10000 + n[1] * 100 + n[2])
}

/// The ZIP a release's `release.json` (the addon packager's own file) lists for the game with interface
/// number `wanted`: never a library-less ("nolib") build. None when it lists nothing for that game;
/// an error when it names more than one file, because then it is not clear which one to use.
pub fn pick_from_release_json(body: &str, wanted: u64) -> Result<Option<String>, String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| "release.json is not readable".to_string())?;
    let list = v.get("releases").and_then(|r| r.as_array()).ok_or("release.json has no list of releases")?;
    let iface = |x: Option<&serde_json::Value>| x.and_then(|n| n.as_u64().or_else(|| n.as_str().and_then(|s| s.trim().parse().ok())));
    let mut names: Vec<String> = Vec::new();
    for r in list {
        if r.get("nolib").and_then(|x| x.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(file) = r.get("filename").and_then(|x| x.as_str()) else { continue };
        let hit = r.get("metadata").and_then(|m| m.as_array()).is_some_and(|m| m.iter().any(|e| iface(e.get("interface")) == Some(wanted)));
        if hit && !names.iter().any(|n| n == file) {
            names.push(file.to_string());
        }
    }
    match names.len() {
        0 => Ok(None),
        1 => Ok(Some(names.remove(0))),
        _ => Err(format!("release.json lists more than one file for your game ({}), so it is not clear which to use", names.join(", "))),
    }
}

/// Downloads the release the last check found for one GitHub addon into the staging folder and inspects
/// it there. Plain https, no browser. Which file: the one the release's own `release.json` lists for your
/// game version (no list for your game = nothing is downloaded); without a `release.json` only a file that
/// the names settle is used, and the result carries a warning (so Update all leaves it for you). Files come
/// only from GitHub's own hosts, at most 200 MB. Nothing is installed or changed in the AddOns folder.
#[allow(clippy::too_many_arguments)]
pub fn stage_github(
    api: &Client,
    files: &Client,
    api_base: &str,
    addons_dir: &Path,
    flavors: &[String],
    profile: &str,
    game_version: &str,
    folder: &str,
    overrides: &Overrides,
    cache: &Cache,
    staging: &Path,
    now: u64,
) -> Result<stage::Staged, String> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let src = match source::primary(&addon.sources, overrides.get(profile, folder)) {
        Some(s) if s.kind == Kind::Github => s,
        Some(s) => return Err(format!("This addon's source is {}, not GitHub.", s.label)),
        None => return Err("This addon has no known source. Use Change source to set one.".to_string()),
    };
    let cached = cache
        .profiles
        .get(profile)
        .and_then(|m| m.get(folder))
        .and_then(|c| c.release.as_ref())
        .filter(|r| r.provider != "curseforge")
        .ok_or("There is no checked release to download. Check for updates first.")?;
    let repo = src.id.clone();
    let resp = api.get(&format!("{api_base}/repos/{repo}/releases?per_page=30")).map_err(|e| e.to_string())?;
    if resp.status == 404 {
        return Err(format!("GitHub has no repository called {repo}, or it is private."));
    }
    let releases = parse_releases(&resp.body, &repo).map_err(|e| e.to_string())?;
    let rel = releases.iter().find(|r| r.tag == cached.tag && !r.draft).ok_or_else(|| format!("The release {} is no longer listed on GitHub. Check for updates again.", cached.tag))?;

    let (asset_name, verified) = match &rel.release_json {
        Some(url) => {
            let want = wanted_interface(game_version).ok_or("Set this game's game version in Settings (three numbers, like 1.60.1) so the release's release.json can be matched to your game. Nothing was downloaded.")?;
            let got = files.get_accept(url, "application/json").map_err(|e| e.to_string())?;
            if got.status != 200 {
                return Err(format!("The release's release.json could not be read (answer {}). Nothing was downloaded.", got.status));
            }
            match pick_from_release_json(&got.body, want).map_err(|e| format!("{e}. Nothing was downloaded."))? {
                Some(n) => (n, true),
                None => return Err(format!("This release's release.json lists no file for your game (interface {want}), so nothing was downloaded.")),
            }
        }
        None => match guess_file(&rel.zips, flavors).0 {
            Some(n) => (n, false),
            None => return Err("This release has no release.json and its ZIP files can't be told apart by name, so nothing was downloaded. Use Install from ZIP with the right file.".to_string()),
        },
    };
    let asset = rel.zips.iter().find(|z| z.name == asset_name).ok_or("The release's release.json names a file that is not attached to the release. Nothing was downloaded.")?;
    if asset.url.is_empty() || !crate::backup::valid_name(&asset.name) {
        return Err("The release file has no usable address. Nothing was downloaded.".to_string());
    }
    let incoming = staging.join(format!(".download-github-{}-{}", std::process::id(), stage::unique_part()));
    let _ = std::fs::remove_dir_all(&incoming);
    let file = incoming.join(&asset.name);
    let result = files
        .download(&asset.url, &file, stage::MAX_ZIP_BYTES, std::time::Duration::from_secs(600))
        .map_err(|e| e.to_string())
        .and_then(|_| {
            let origin = stage::Origin {
                kind: "github",
                name: Some(format!("{repo} {}", rel.tag)),
                url: rel.url.clone(),
                slug: repo.clone(),
                expected: Some(folder.to_string()),
                warning: (!verified).then(|| "This release has no release.json, so it could not be checked that this file supports your game; it was chosen by its name.".to_string()),
            };
            stage::stage_from(&file, staging, addons_dir, flavors, profile, now, &origin)
        });
    let _ = std::fs::remove_dir_all(&incoming);
    result
}

fn session_challenge_secs(_s: &Session) -> u64 {
    cfcheck::CHALLENGE_TIMEOUT.as_secs()
}

/// Downloads the release the last check found for one CurseForge addon into the staging folder and
/// inspects it there (new in 0.11.0). The AddOns folder is only read (to know which folders exist);
/// nothing is extracted, installed or changed. A file that is already staged is inspected again
/// instead of being downloaded a second time.
#[allow(clippy::too_many_arguments)]
pub fn stage_curseforge(
    session: &mut Session,
    addons_dir: &Path,
    flavors: &[String],
    profile: &str,
    folder: &str,
    overrides: &Overrides,
    cache: &Cache,
    staging: &Path,
    now: u64,
) -> Result<stage::Staged, String> {
    let addon = scan::scan_one(addons_dir, folder, flavors);
    let src = match source::primary(&addon.sources, overrides.get(profile, folder)) {
        Some(s) if s.kind == Kind::Curseforge => s,
        Some(s) => return Err(format!("This addon's source is {}, not CurseForge.", s.label)),
        None => return Err("This addon has no known source. Use Change source to set one.".to_string()),
    };
    let release = cache
        .profiles
        .get(profile)
        .and_then(|m| m.get(folder))
        .and_then(|c| c.release.as_ref())
        .filter(|r| r.provider == "curseforge")
        .ok_or("There is no checked release to download. Check for updates first.")?;
    let (slug, file_id) = cf::parse_file_url(&release.url).ok_or("The checked release has no usable file address. Check for updates again.")?;
    let id = stage::staged_id(&src.id, &file_id).ok_or("This addon's CurseForge project ID is not usable.")?;
    let installed: Vec<String> = std::fs::read_dir(addons_dir)
        .map(|d| d.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();

    let dir = stage::dir_of(staging, &id)?;
    let zip = dir.join(stage::ZIP_NAME);
    if let (Ok(mut old), true) = (stage::read_manifest(staging, &id), zip.is_file()) {
        if stage::sha256_file(&zip).is_ok_and(|h| h == old.sha256) {
            old.inspection = stage::inspect_for_project(&zip, addons_dir, flavors, &installed, Some(folder), &src.id);
            old.profile = profile.to_string();
            old.addon_folder = folder.to_string();
            old.installed_version = addon.version.clone();
            stage::write_manifest(staging, &old)?;
            return Ok(old);
        }
    }
    let incoming = staging.join(format!(".incoming-{id}"));
    let _ = std::fs::remove_dir_all(&incoming);
    let got = session.download_file(&slug, &src.id, &file_id, &incoming, stage::MAX_ZIP_BYTES).map_err(|e| cf_error_text(e, session_challenge_secs(session)));
    let result = got.and_then(|got| {
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the staging folder ({e})"))?;
        let _ = std::fs::remove_file(&zip);
        std::fs::rename(&got.path, &zip).map_err(|e| format!("couldn't move the download into staging ({e})"))?;
        let size = std::fs::metadata(&zip).map(|m| m.len()).map_err(|e| e.to_string())?;
        let staged = stage::Staged {
            id: id.clone(),
            profile: profile.to_string(),
            addon_folder: folder.to_string(),
            project_id: src.id.clone(),
            slug: slug.clone(),
            file_id: file_id.clone(),
            file_name: if got.file_name.is_empty() { release.tag.clone() } else { got.file_name.clone() },
            url: release.url.clone(),
            sha256: stage::sha256_file(&zip)?,
            size,
            staged_at: now,
            installed_version: addon.version.clone(),
            inspection: stage::inspect_for_project(&zip, addons_dir, flavors, &installed, Some(folder), &src.id),
        };
        stage::write_manifest(staging, &staged)?;
        Ok(staged)
    });
    let _ = std::fs::remove_dir_all(&incoming);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_that_ran_side_by_side_keep_each_others_results() {
        let checked = |tag: &str| Checked { key: "k".into(), checked_at: 1, release: None, note: Some(tag.into()) };
        let mut start = Cache::default();
        start.profiles.entry("p".into()).or_default().insert("Old".into(), checked("old"));
        // two checks each began from the same file and each learned one new thing
        let (mut one, mut two) = (start.clone(), start.clone());
        one.profiles.get_mut("p").unwrap().insert("A".into(), checked("a"));
        one.slugs.insert("1".into(), "slug-one".into());
        two.profiles.get_mut("p").unwrap().insert("B".into(), checked("b"));
        let mut file = start.clone();
        file.merge_changes(&start, &one);
        file.merge_changes(&start, &two);
        let folders = &file.profiles["p"];
        assert_eq!(folders.keys().map(String::as_str).collect::<Vec<_>>(), ["A", "B", "Old"]);
        assert_eq!(file.slugs.get("1").map(String::as_str), Some("slug-one"));
        // an entry another check changed meanwhile is not put back to the stale copy
        let mut newer = file.clone();
        newer.profiles.get_mut("p").unwrap().insert("Old".into(), checked("newer"));
        newer.merge_changes(&start, &start);
        assert_eq!(newer.profiles["p"]["Old"].note.as_deref(), Some("newer"));
    }
    use crate::testutil::TempDir;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn fl(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    const RELEASES: &str = r#"[
      {"tag_name":"v2.1.0-beta1","name":"2.1.0 beta","draft":false,"prerelease":true,"published_at":"2026-11-01T10:00:00Z","html_url":"https://github.com/a/b/releases/tag/v2.1.0-beta1","assets":[{"name":"B-v2.1.0-beta1.zip","size":100}]},
      {"tag_name":"v2.0.0","name":"Release 2.0.0","draft":false,"prerelease":false,"published_at":"2026-10-01T10:00:00Z","html_url":"https://github.com/a/b/releases/tag/v2.0.0","assets":[{"name":"B-v2.0.0.zip","size":2048},{"name":"B-v2.0.0-classic.zip","size":2000},{"name":"release.json","size":300}]},
      {"tag_name":"v1.9.0","draft":false,"prerelease":false,"assets":[]}
    ]"#;

    #[test]
    fn compares_versions_the_careful_way() {
        use Cmp::*;
        let cases = [
            ("1.2.9", "v1.2.10", Newer), ("1.2.10", "1.2.9", Older), ("2.0", "2.0.0", Same), ("v12.9.0", "12.9.0", Same),
            ("12.9.0-Forever", "v12.9.0", Same), ("12.9.0-Forever", "v12.10.0", Newer), ("2.14.3", "2.14.3", Same),
            ("1.0.0-beta", "1.0.0", Different), ("1.0.0", "1.0.0-beta", Different), ("2024.11.05", "2024.12.01", Newer),
            ("a1b2c3d", "e4f5a6b", Different), ("a1b2c3d", "A1B2C3D", Same), ("1b2c3", "2f9e1", Different),
            ("r123", "r124", Different), ("", "1.0", Different), ("1..2", "1.2", Different),
        ];
        for (a, b, want) in cases {
            assert_eq!(compare(a, b), want, "{a} vs {b}");
        }
    }

    #[test]
    fn stable_channel_skips_betas_and_beta_channel_takes_the_newest() {
        let (stable, _) = build(RELEASES, "a/b", false, &fl(&["Standard"])).unwrap();
        assert_eq!(stable.unwrap().tag, "v2.0.0");
        let (beta, _) = build(RELEASES, "a/b", true, &fl(&["Standard"])).unwrap();
        let beta = beta.unwrap();
        assert_eq!((beta.tag.as_str(), beta.prerelease), ("v2.1.0-beta1", true));
    }

    #[test]
    fn a_beta_in_the_name_counts_even_without_githubs_flag_and_drafts_never_show() {
        let body = r#"[{"tag_name":"v3-draft","draft":true,"prerelease":false,"assets":[]},{"tag_name":"v3.0.0-Beta2","draft":false,"prerelease":false,"assets":[]},{"tag_name":"v2.9.9","draft":false,"prerelease":false,"assets":[]}]"#;
        assert_eq!(build(body, "a/b", false, &fl(&[])).unwrap().0.unwrap().tag, "v2.9.9");
        assert_eq!(build(body, "a/b", true, &fl(&[])).unwrap().0.unwrap().tag, "v3.0.0-Beta2");
        let only = r#"[{"tag_name":"v1-beta","draft":false,"prerelease":true,"assets":[]}]"#;
        let (none, note) = build(only, "a/b", false, &fl(&[])).unwrap();
        assert!(none.is_none() && note.unwrap().contains("Allow beta"));
        assert!(build("[]", "a/b", false, &fl(&[])).unwrap().1.unwrap().contains("no releases"));
        assert!(build("{\"message\":\"x\"}", "a/b", false, &fl(&[])).is_err());
    }

    #[test]
    fn file_hints_follow_your_flavor_order_and_admit_when_unsure() {
        let z = |n: &str| ZipAsset { name: n.into(), size: 1, url: String::new() };
        assert_eq!(guess_file(&[z("Only.zip")], &fl(&["Forever"])).0.as_deref(), Some("Only.zip"));
        let many = [z("B-v2.zip"), z("B-v2-classic.zip"), z("B-v2-mainline.zip")];
        assert_eq!(guess_file(&many, &fl(&["Standard", "Mainline"])).0.as_deref(), Some("B-v2-mainline.zip"));
        assert_eq!(guess_file(&many, &fl(&["Vanilla", "Classic"])).0.as_deref(), Some("B-v2-classic.zip"));
        // Forever has no file named for it: falls to the one that isn't named for any game
        let (f, note) = guess_file(&many, &fl(&["Forever", "Camelot"]));
        assert_eq!(f.as_deref(), Some("B-v2.zip"));
        assert!(note.unwrap().contains("Not named"));
        let two_plain = [z("a.zip"), z("b.zip")];
        let (f, note) = guess_file(&two_plain, &fl(&["Forever"]));
        assert!(f.is_none() && note.is_some());
        let dup = [z("x-classic.zip"), z("x-classic-nolib.zip")];
        assert!(guess_file(&dup, &fl(&["Classic"])).0.is_none());
        assert!(guess_file(&[], &fl(&["Classic"])).0.is_none());
        // release.json is not a ZIP, so the real RELEASES sample has two candidates
        let (r, _) = build(RELEASES, "a/b", false, &fl(&["Classic"])).unwrap();
        assert_eq!(r.unwrap().file.as_deref(), Some("B-v2.0.0-classic.zip"));
    }

    #[test]
    fn status_from_installed_version() {
        let (rel, _) = build(RELEASES, "a/b", false, &fl(&["Standard"])).unwrap();
        let c = Checked { key: "k".into(), checked_at: 5, release: rel, note: None };
        assert_eq!(info(&c, Some("1.5"), false).status, "update");
        assert_eq!(info(&c, Some("2.0.0"), false).status, "up_to_date");
        assert_eq!(info(&c, Some("2.0.1"), false).status, "newer");
        assert_eq!(info(&c, Some("weird"), false).status, "different");
        assert_eq!(info(&c, None, false).status, "unknown_installed");
        let none = Checked { key: "k".into(), checked_at: 5, release: None, note: Some("n".into()) };
        assert_eq!(info(&none, Some("1"), false).status, "no_release");
    }

    fn serve(replies: Vec<String>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for reply in replies {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}")
    }
    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    #[test]
    fn checks_one_addon_end_to_end_and_reuses_a_fresh_result() {
        let t = TempDir::new("upd-e2e");
        t.write("Bee/Bee.toc", "## Title: Bee\n## Version: 1.5\n## X-Github: a/b\n");
        t.write("Pawn/Pawn.toc", "## Title: Pawn\n## Version: 1\n## X-Curse-Project-ID: 5\n");
        t.write("None/None.toc", "## Title: None\n## Version: 1\n");
        let base = serve(vec![ok(&RELEASES.replace("          ", ""))]);
        let c = {
            // a client whose time limit is long enough for the test machine
            crate::net::Client::for_tests("127.0.0.1")
        };
        let mut cache = Cache::default();
        let o = Overrides::default();
        let f = fl(&["Standard"]);
        let run = |cache: &mut Cache, folder: &str, force: bool| check_addon(&c, &base, &t.0, &f, "retail", folder, false, &o, cache, force, 1_000);
        // body limit in for_tests is 1000 bytes, so this sample must fit
        let first = run(&mut cache, "Bee", false);
        let first = first.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((first.status, first.latest.as_ref().unwrap().tag.as_str()), ("update", "v2.0.0"));
        assert_eq!(cache.profiles["retail"]["Bee"].checked_at, 1_000);
        // the server answered once and is gone: a fresh result must not need it
        let again = check_addon(&c, &base, &t.0, &f, "retail", "Bee", false, &o, &mut cache, false, 1_000 + 60).unwrap();
        assert_eq!(again.status, "update");
        // forced, or after it went stale, it asks again (and the dead server makes that an error)
        assert!(run(&mut cache, "Bee", true).unwrap_err().contains("Couldn't reach"));
        assert!(check_addon(&c, &base, &t.0, &f, "retail", "Bee", false, &o, &mut cache, false, 1_000 + FRESH_SECS + 1).is_err());
        // other sources and no source are explained, and nothing was asked
        assert!(run(&mut cache, "Pawn", false).unwrap_err().contains("CurseForge"));
        assert!(run(&mut cache, "None", false).unwrap_err().contains("no known source"));
        // a saved result stops applying when the channel changes
        assert!(saved(&cache, "retail", "Bee", "a/b", false, &f, Some("1.5")).is_some());
        assert!(saved(&cache, "retail", "Bee", "a/b", true, &f, Some("1.5")).is_none());
        assert!(saved(&cache, "retail", "Bee", "other/repo", false, &f, Some("1.5")).is_none());
        assert!(saved(&cache, "forever", "Bee", "a/b", false, &f, Some("1.5")).is_none(), "another game's results are separate");
    }


    // ----- GitHub downloads (0.20.0): a local server stands in for GitHub -----

    fn zip_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (n, d) in entries {
                zw.start_file(*n, opts).unwrap();
                zw.write_all(d.as_bytes()).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    fn raw_ok(body: &[u8]) -> Vec<u8> {
        let mut r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    fn releases_json(base: &str, with_release_json: bool, zip_url_for_forever: &str) -> String {
        let rj = if with_release_json { format!(r#",{{"name":"release.json","size":300,"browser_download_url":"{base}/rj/release.json"}}"#) } else { String::new() };
        format!(
            r#"[{{"tag_name":"v2.0.0","name":"2.0.0","draft":false,"prerelease":false,"published_at":"2026-11-01T10:00:00Z","html_url":"https://github.com/a/b/releases/tag/v2.0.0","assets":[
              {{"name":"B-v2.0.0.zip","size":100,"browser_download_url":"{zip_url_for_forever}"}},
              {{"name":"B-v2.0.0-retail.zip","size":100,"browser_download_url":"{base}/files/retail.zip"}},
              {{"name":"B-v2.0.0-nolib.zip","size":100,"browser_download_url":"{base}/files/nolib.zip"}}{rj}]}}]"#
        )
    }
    const RELEASE_JSON: &str = r#"{"releases":[
        {"name":"B","version":"v2.0.0","filename":"B-v2.0.0.zip","nolib":false,"metadata":[{"flavor":"forever","interface":16001}]},
        {"name":"B","version":"v2.0.0","filename":"B-v2.0.0-nolib.zip","nolib":true,"metadata":[{"flavor":"forever","interface":16001}]},
        {"name":"B","version":"v2.0.0","filename":"B-v2.0.0-retail.zip","nolib":false,"metadata":[{"flavor":"mainline","interface":110105}]}]}"#;

    #[test]
    fn release_json_picks_the_file_for_your_game_and_never_a_nolib_build() {
        assert_eq!(wanted_interface("1.60.1"), Some(16001));
        assert_eq!(wanted_interface("11.1.5"), Some(110105));
        assert_eq!(wanted_interface("1.60"), None);
        assert_eq!(pick_from_release_json(RELEASE_JSON, 16001).unwrap().as_deref(), Some("B-v2.0.0.zip"));
        assert_eq!(pick_from_release_json(RELEASE_JSON, 110105).unwrap().as_deref(), Some("B-v2.0.0-retail.zip"));
        assert_eq!(pick_from_release_json(RELEASE_JSON, 50500).unwrap(), None, "no metadata is never counted as compatible");
        let two = r#"{"releases":[{"filename":"a.zip","metadata":[{"interface":"16001"}]},{"filename":"b.zip","metadata":[{"interface":16001}]}]}"#;
        assert!(pick_from_release_json(two, 16001).unwrap_err().contains("more than one"));
        assert!(pick_from_release_json("nope", 1).is_err() && pick_from_release_json("{}", 1).is_err());
    }

    #[test]
    fn a_github_release_is_downloaded_through_a_redirect_checked_staged_and_installed() {
        let t = TempDir::new("gh-stage");
        t.write("Bee/Bee.toc", "## Title: Bee\n## Version: 1.5\n## X-Github: a/b\n");
        let staging = t.0.join("staging");
        let zip = zip_bytes(&[("Bee/Bee.toc", "## Title: Bee\n## Version: 2.0.0\n"), ("Bee/Bee.lua", "print(1)")]);
        let retail = zip_bytes(&[("Bee/Bee.toc", "## Version: 2.0.0\n")]);
        // the placeholder base is replaced once the port is known: build routes in two steps
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", probe.local_addr().unwrap().port());
        drop(probe);
        let l = TcpListener::bind(base.trim_start_matches("http://")).unwrap();
        let routes: Vec<(&'static str, Vec<u8>)> = vec![
            ("/repos/a/b/releases", raw_ok(releases_json(&base, true, &format!("{base}/redirect/forever.zip")).as_bytes())),
            ("/rj/release.json", raw_ok(RELEASE_JSON.as_bytes())),
            ("/redirect/forever.zip", b"HTTP/1.1 302 Found\r\nLocation: /files/forever.zip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()),
            ("/files/forever.zip", raw_ok(&zip)),
            ("/files/retail.zip", raw_ok(&retail)),
        ];
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                let reply = routes.iter().find(|(p, _)| *p == path).map(|(_, r)| r.clone()).unwrap_or_else(|| b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec());
                let _ = s.write_all(&reply);
            }
        });
        let c = crate::net::Client::for_tests_files("127.0.0.1");
        let f = fl(&["Forever"]);
        let (o, mut cache) = (Overrides::default(), Cache::default());
        // nothing checked yet
        assert!(stage_github(&c, &c, &base, &t.0, &f, "forever", "1.60.1", "Bee", &o, &cache, &staging, 1).unwrap_err().contains("Check for updates first"));
        check_addon(&c, &base, &t.0, &f, "forever", "Bee", false, &o, &mut cache, true, 1_000).unwrap();
        // no game version set: with a release.json that cannot be matched, so nothing is downloaded
        assert!(stage_github(&c, &c, &base, &t.0, &f, "forever", "", "Bee", &o, &cache, &staging, 2).unwrap_err().contains("game version"));
        assert!(!staging.exists() || std::fs::read_dir(&staging).unwrap().count() == 0);
        // another game's interface: release.json lists nothing for it
        assert!(stage_github(&c, &c, &base, &t.0, &f, "forever", "5.5.0", "Bee", &o, &cache, &staging, 2).unwrap_err().contains("lists no file for your game"));
        // the right one
        let s = stage_github(&c, &c, &base, &t.0, &f, "forever", "1.60.1", "Bee", &o, &cache, &staging, 3).unwrap_or_else(|e| panic!("{e}"));
        assert!(stage::is_github(&s.id), "{}", s.id);
        assert_eq!((s.file_name.as_str(), s.slug.as_str(), s.addon_folder.as_str(), s.inspection.verdict.as_str()), ("a/b v2.0.0", "a/b", "Bee", "ok"));
        assert_eq!(s.url, "https://github.com/a/b/releases/tag/v2.0.0");
        assert_eq!(std::fs::read(staging.join(&s.id).join(stage::ZIP_NAME)).unwrap(), zip);
        assert!(!std::fs::read_dir(&staging).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".download-github-")));
    }

    #[test]
    fn without_a_release_json_only_a_name_settled_file_is_used_and_it_carries_a_warning_and_other_hosts_are_blocked() {
        let t = TempDir::new("gh-noj");
        t.write("addons/Bee/Bee.toc", "## Title: Bee\n## Version: 1.5\n## X-Github: a/b\n");
        let addons = t.0.join("addons");
        let staging = t.0.join("staging");
        let zip = zip_bytes(&[("Bee/Bee.toc", "## Version: 2.0.0\n")]);
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", probe.local_addr().unwrap().port());
        drop(probe);
        let l = TcpListener::bind(base.trim_start_matches("http://")).unwrap();
        // one plain ZIP and no release.json
        let rel = format!(r#"[{{"tag_name":"v2.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/a/b/releases/tag/v2.0.0","assets":[{{"name":"Bee-v2.0.0.zip","size":10,"browser_download_url":"{base}/files/bee.zip"}}]}}]"#);
        let evil = format!(r#"[{{"tag_name":"v2.0.0","draft":false,"prerelease":false,"html_url":"x","assets":[{{"name":"Bee-v2.0.0.zip","size":10,"browser_download_url":"http://evil.example/bee.zip"}}]}}]"#);
        let which = std::sync::Arc::new(std::sync::Mutex::new(rel.clone()));
        let w2 = which.clone();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                let reply = if path == "/repos/a/b/releases" { raw_ok(w2.lock().unwrap().as_bytes()) } else if path == "/files/bee.zip" { raw_ok(&zip) } else { b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec() };
                let _ = s.write_all(&reply);
            }
        });
        let c = crate::net::Client::for_tests_files("127.0.0.1");
        let f = fl(&["Forever"]);
        let (o, mut cache) = (Overrides::default(), Cache::default());
        check_addon(&c, &base, &addons, &f, "forever", "Bee", false, &o, &mut cache, true, 1).unwrap();
        let s = stage_github(&c, &c, &base, &addons, &f, "forever", "", "Bee", &o, &cache, &staging, 2).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s.inspection.verdict, "warnings");
        assert!(s.inspection.warnings.iter().any(|w| w.contains("no release.json")), "{:?}", s.inspection.warnings);
        // a file on any other host is refused and nothing is kept
        *which.lock().unwrap() = evil;
        check_addon(&c, &base, &addons, &f, "forever", "Bee", false, &o, &mut cache, true, 3).unwrap();
        let before = std::fs::read_dir(&staging).unwrap().count();
        let e = stage_github(&c, &c, &base, &addons, &f, "forever", "", "Bee", &o, &cache, &staging, 4).unwrap_err();
        assert!(e.contains("not allowed to contact evil.example"), "{e}");
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), before);
    }

    #[test]
    fn the_real_bigwigs_release_json_is_understood_and_lists_forever() {
        // a real release.json from github.com/BigWigsMods/BigWigs (v428.2), kept as it was served
        let real = include_str!("../tests/fixtures/BigWigs-release.json");
        assert_eq!(pick_from_release_json(real, wanted_interface("1.60.1").unwrap()).unwrap().as_deref(), Some("BigWigs-v428.2.zip"));
        assert_eq!(pick_from_release_json(real, 11509).unwrap().as_deref(), Some("BigWigs-v428.2.zip"), "Classic Era 1.15.9");
        assert_eq!(pick_from_release_json(real, 16002).unwrap(), None, "a game it does not list is never counted as compatible");
    }

    #[test]
    fn a_missing_repository_is_a_result_not_a_failure() {
        let base = serve(vec!["HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]);
        let c = Client::for_tests("127.0.0.1");
        let e = fetch(&c, &base, "no/such", false, &fl(&[]), 7).unwrap();
        assert!(e.release.is_none() && e.note.unwrap().contains("no repository"));
    }

    #[test]
    fn the_cache_survives_a_restart() {
        let t = TempDir::new("upd-cache");
        let path = t.0.join("x/updates.json");
        assert_eq!(Cache::load(&path), Cache::default());
        let mut c = Cache::default();
        c.profiles.entry("forever".into()).or_default().insert("Bee".into(), Checked { key: "k".into(), checked_at: 9, release: None, note: Some("n".into()) });
        c.save(&path).unwrap();
        assert_eq!(Cache::load(&path), c);
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(Cache::load(&path), Cache::default());
    }
}
