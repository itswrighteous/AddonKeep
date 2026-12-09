//! Where an addon comes from: found in its .toc file (an ID or a GitHub link), or set by you.
//! Nothing here goes online except `github_check`, and only when you ask for it.
//! The folder name is never used to guess a source.

use crate::net::{Client, NetError};
use crate::toc::Toc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// `.toc` keys that may hold a GitHub address, in the order they are tried.
pub const GITHUB_KEYS: &[&str] = &["X-Github", "X-GitHub", "X-Github-Repo", "X-Source", "X-Repository", "X-Repo", "X-Website", "X-Homepage"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Github,
    Curseforge,
    Wowinterface,
    Wago,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Github => "GitHub",
            Kind::Curseforge => "CurseForge",
            Kind::Wowinterface => "WoWInterface",
            Kind::Wago => "Wago",
        }
    }
    pub fn parse(text: &str) -> Option<Kind> {
        match text.trim().to_ascii_lowercase().as_str() {
            "github" => Some(Kind::Github),
            "curseforge" => Some(Kind::Curseforge),
            "wowinterface" => Some(Kind::Wowinterface),
            "wago" => Some(Kind::Wago),
            _ => None,
        }
    }
}

/// One source, in the form the page shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Source {
    pub kind: Kind,
    pub label: &'static str,
    /// GitHub: `owner/repo`. Others: the ID.
    pub id: String,
    /// "toc" (found in the file), "you" (set with Change source) or "found" (a GitHub repository the app found usable).
    pub origin: &'static str,
    /// The .toc key it was read from, for "toc" sources.
    pub from: Option<String>,
    pub url: String,
}

fn make(kind: Kind, id: String, origin: &'static str, from: Option<String>) -> Source {
    let url = page_url(kind, &id);
    Source { kind, label: kind.label(), id, origin, from, url }
}

pub fn page_url(kind: Kind, id: &str) -> String {
    match kind {
        Kind::Github => format!("https://github.com/{id}"),
        Kind::Curseforge => format!("https://www.curseforge.com/projects/{id}"),
        Kind::Wowinterface => format!("https://www.wowinterface.com/downloads/info{id}"),
        Kind::Wago => format!("https://addons.wago.io/addons/{id}"),
    }
}

// ---------- checking what was typed or found ----------

fn digits(text: &str) -> Option<String> {
    let t = text.trim();
    (!t.is_empty() && t.len() <= 10 && t.chars().all(|c| c.is_ascii_digit())).then(|| t.to_string())
}

/// `owner/repo` from `owner/repo` or any github.com address (extra path, `.git`, `www.` ignored).
pub fn parse_github(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let t = t.strip_prefix("www.").unwrap_or(t);
    let t = t.strip_prefix("github.com/").unwrap_or(t);
    let mut parts = t.split(['/', '?', '#']);
    let owner = parts.next()?;
    let repo = parts.next()?.trim_end_matches(".git");
    let owner_ok = !owner.is_empty() && owner.len() <= 39 && !owner.starts_with('-') && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let repo_ok = !repo.is_empty() && repo.len() <= 100 && repo != "." && repo != ".." && repo.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    (owner_ok && repo_ok).then(|| format!("{owner}/{repo}"))
}

fn wowi_id(text: &str) -> Option<String> {
    if let Some(d) = digits(text) {
        return Some(d);
    }
    // https://www.wowinterface.com/downloads/info25031-Name.html
    let after = text.split("info").nth(1)?;
    let n: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    (text.contains("wowinterface.com") && digits(&n).is_some()).then_some(n)
}

fn wago_id(text: &str) -> Option<String> {
    let t = text.trim();
    (t.len() >= 4 && t.len() <= 16 && t.chars().all(|c| c.is_ascii_alphanumeric())).then(|| t.to_string())
}

/// Checks what a person typed for a source of the given kind.
pub fn parse_input(kind: Kind, text: &str) -> Result<String, String> {
    match kind {
        Kind::Github => parse_github(text).ok_or_else(|| "Enter a GitHub address like https://github.com/owner/repo, or just owner/repo.".to_string()),
        Kind::Curseforge => digits(text).ok_or_else(|| "Enter the CurseForge project ID (numbers only, shown on the project page under About Project).".to_string()),
        Kind::Wowinterface => wowi_id(text).ok_or_else(|| "Enter the WoWInterface ID (numbers) or the addon's wowinterface.com address.".to_string()),
        Kind::Wago => wago_id(text).ok_or_else(|| "Enter the Wago addon ID (letters and numbers only).".to_string()),
    }
}

/// True only for the exact kinds of address this app builds itself. Used before opening a link.
pub fn is_our_url(url: &str) -> bool {
    let rest_of = |prefix: &str| url.strip_prefix(prefix);
    if url == "https://www.curseforge.com/wow/addons" {
        return true; // "Get addons": the site's own list of WoW addons
    }
    if let Some(r) = rest_of("https://github.com/") {
        if let Some((repo, tag)) = r.split_once("/releases/tag/") {
            // a release page: https://github.com/owner/repo/releases/tag/<tag>
            let tag_ok = !tag.is_empty() && tag.len() <= 100 && !tag.contains("..") && tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'));
            return tag_ok && repo.matches('/').count() == 1 && parse_github(repo).as_deref() == Some(repo);
        }
        return !r.contains(['?', '#']) && r.matches('/').count() == 1 && parse_github(r).as_deref() == Some(r);
    }
    if let Some(r) = rest_of("https://www.curseforge.com/projects/") {
        return digits(r).as_deref() == Some(r);
    }
    if let Some(r) = rest_of("https://www.curseforge.com/wow/addons/") {
        // a file page found by an update check: <project>/files/<number>
        let parts: Vec<&str> = r.split('/').collect();
        return parts.len() == 3 && crate::curseforge::valid_slug(parts[0]) && parts[1] == "files" && !parts[2].is_empty() && parts[2].len() <= 12 && parts[2].chars().all(|c| c.is_ascii_digit());
    }
    if let Some(r) = rest_of("https://www.wowinterface.com/downloads/info") {
        return digits(r).as_deref() == Some(r);
    }
    if let Some(r) = rest_of("https://addons.wago.io/addons/") {
        return wago_id(r).as_deref() == Some(r);
    }
    false
}

// ---------- reading the .toc ----------

/// Every source the .toc names, best first: CurseForge, GitHub, WoWInterface, Wago.
/// (Most addons are distributed on CurseForge, so it comes first.)
pub fn detect(toc: &Toc) -> Vec<Source> {
    let mut github = None;
    for key in GITHUB_KEYS {
        if let Some(f) = toc.get(key) {
            if let Some(id) = parse_github(&f.value) {
                if f.value.to_ascii_lowercase().contains("github.com") || key.to_ascii_lowercase().contains("github") {
                    github = Some(make(Kind::Github, id, "toc", Some((*key).to_string())));
                    break;
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(id) = toc.get("X-Curse-Project-ID").and_then(|f| digits(&f.value)) {
        out.push(make(Kind::Curseforge, id, "toc", Some("X-Curse-Project-ID".into())));
    }
    out.extend(github);
    if let Some(id) = toc.get("X-WoWI-ID").and_then(|f| digits(&f.value)) {
        out.push(make(Kind::Wowinterface, id, "toc", Some("X-WoWI-ID".into())));
    }
    if let Some(id) = toc.get("X-Wago-ID").and_then(|f| wago_id(&f.value)) {
        out.push(make(Kind::Wago, id, "toc", Some("X-Wago-ID".into())));
    }
    out
}

// ---------- what you set yourself ----------

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Overrides {
    /// profile id -> addon folder name -> (kind, id)
    #[serde(default)]
    pub profiles: BTreeMap<String, BTreeMap<String, Chosen>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Chosen {
    pub kind: Kind,
    pub id: String,
    /// Found by the app (a GitHub repository that was found usable), not set by you. Only ever lives in memory.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub found: bool,
    /// Where a found source came from, in words (shown to you). Never saved.
    #[serde(skip)]
    pub via: Option<String>,
}

impl Overrides {
    /// A missing file is normal (nothing set yet). An unreadable one gives an empty set and a warning.
    pub fn load(path: &Path) -> (Overrides, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(o) => (o, None),
                Err(_) => (Overrides::default(), Some("Your saved sources couldn't be read, so they were ignored.".to_string())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Overrides::default(), None),
            Err(_) => (Overrides::default(), Some("Your saved sources couldn't be read, so they were ignored.".to_string())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't save sources: {e}"))?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| format!("Couldn't save sources: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't save sources: {e}"))
    }

    pub fn set(&mut self, profile: &str, folder: &str, kind: Kind, id: String) {
        self.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), Chosen { kind, id, found: false, via: None });
    }

    /// A source the app found for an addon you set nothing for (see `discovery`). Not for saving.
    pub fn add_found(&mut self, profile: &str, folder: &str, kind: Kind, id: String) {
        self.profiles.entry(profile.to_string()).or_default().entry(folder.to_string()).or_insert(Chosen { kind, id, found: true, via: None });
    }

    /// `add_found`, saying where it was found (for example "the public addon catalogue").
    pub fn add_found_via(&mut self, profile: &str, folder: &str, kind: Kind, id: String, via: &str) {
        self.profiles.entry(profile.to_string()).or_default().entry(folder.to_string()).or_insert(Chosen { kind, id, found: true, via: Some(via.to_string()) });
    }

    pub fn clear(&mut self, profile: &str, folder: &str) {
        if let Some(map) = self.profiles.get_mut(profile) {
            map.remove(folder);
            if map.is_empty() {
                self.profiles.remove(profile);
            }
        }
    }

    pub fn get(&self, profile: &str, folder: &str) -> Option<Source> {
        self.profiles.get(profile)?.get(folder).map(|c| make(c.kind, c.id.clone(), if c.found { "found" } else { "you" }, c.via.clone()))
    }
}

/// The source to use: yours if you set one, otherwise the best one the .toc names.
pub fn primary(found: &[Source], chosen: Option<Source>) -> Option<Source> {
    chosen.or_else(|| found.first().cloned())
}

/// What the page gets back after saving a source.
#[derive(Debug, Clone, Serialize)]
pub struct SourceSaved {
    pub source: Source,
    /// A plain sentence when something about the save deserves a word (for example: not checked online).
    pub note: Option<String>,
}

// ---------- the one online check ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoInfo {
    /// `Owner/Repo` with GitHub's own capitalisation.
    pub full_name: String,
    pub archived: bool,
    pub description: Option<String>,
}

/// Asks GitHub whether a repository exists. `Ok(None)` means it does not.
pub fn github_check(client: &Client, api_base: &str, id: &str) -> Result<Option<RepoInfo>, NetError> {
    let r = client.get(&format!("{api_base}/repos/{id}"))?;
    if r.status == 404 {
        return Ok(None);
    }
    let v: serde_json::Value = serde_json::from_str(&r.body).map_err(|_| NetError::Other("GitHub's answer wasn't in the expected form.".into()))?;
    let full_name = v.get("full_name").and_then(|x| x.as_str()).ok_or_else(|| NetError::Other("GitHub's answer wasn't in the expected form.".into()))?;
    Ok(Some(RepoInfo {
        full_name: full_name.to_string(),
        archived: v.get("archived").and_then(|x| x.as_bool()).unwrap_or(false),
        description: v.get("description").and_then(|x| x.as_str()).map(|s| s.to_string()),
    }))
}

pub const GITHUB_API: &str = "https://api.github.com";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn toc(text: &str) -> Toc {
        Toc::parse(text)
    }

    #[test]
    fn parses_github_addresses_every_way_people_write_them() {
        for ok in ["owner/repo", "https://github.com/owner/repo", "http://www.github.com/owner/repo/", "github.com/owner/repo.git", "https://github.com/owner/repo/issues", "https://github.com/owner/repo#readme"] {
            assert_eq!(parse_github(ok).as_deref(), Some("owner/repo"), "{ok}");
        }
        for bad in ["", "owner", "https://github.com/", "https://github.com/owner", "-owner/repo", "ow ner/repo", "owner/..", "owner/repo name", "https://example.com/owner/repo/x/y"] {
            // the last one is read as owner "example.com" which has a dot, so it must fail
            assert_eq!(parse_github(bad), None, "{bad}");
        }
    }

    #[test]
    fn get_addons_may_open_the_curseforge_list_and_nothing_near_it() {
        assert!(is_our_url("https://www.curseforge.com/wow/addons"));
        for bad in ["https://www.curseforge.com/wow/addons/", "https://www.curseforge.com/wow/addons?x=1", "https://www.curseforge.com/wow", "http://www.curseforge.com/wow/addons", "https://curseforge.com.evil.example/wow/addons"] {
            assert!(!is_our_url(bad), "{bad}");
        }
    }

    #[test]
    fn finds_ids_and_github_in_a_toc_and_orders_them() {
        let t = toc("## Title: X\n## X-Curse-Project-ID: 324944\n## X-WoWI-ID: 25031\n## X-Wago-ID: R4N2k46L\n## X-Website: https://github.com/Zireael/Questie\n");
        let s = detect(&t);
        let kinds: Vec<_> = s.iter().map(|x| x.kind).collect();
        assert_eq!(kinds, vec![Kind::Curseforge, Kind::Github, Kind::Wowinterface, Kind::Wago]);
        assert_eq!(s[1].id, "Zireael/Questie");
        assert_eq!(s[1].from.as_deref(), Some("X-Website"));
        assert_eq!(s[1].url, "https://github.com/Zireael/Questie");
        assert_eq!(s[0].url, "https://www.curseforge.com/projects/324944");
        assert_eq!(s[2].url, "https://www.wowinterface.com/downloads/info25031");
        assert_eq!(s[3].url, "https://addons.wago.io/addons/R4N2k46L");
        assert!(s.iter().all(|x| x.origin == "toc"));
    }

    #[test]
    fn a_website_that_is_not_github_is_not_a_source_and_junk_ids_are_ignored() {
        let t = toc("## X-Website: https://www.curseforge.com/wow/addons/pawn\n## X-Curse-Project-ID: abc\n## X-WoWI-ID: 12 34\n## X-Wago-ID: ??\n");
        assert!(detect(&t).is_empty());
        assert!(detect(&toc("## Title: nothing here\n")).is_empty());
    }

    #[test]
    fn typed_input_is_checked_per_kind() {
        assert_eq!(parse_input(Kind::Curseforge, " 324944 "), Ok("324944".to_string()));
        assert!(parse_input(Kind::Curseforge, "https://www.curseforge.com/wow/addons/pawn").is_err());
        assert_eq!(parse_input(Kind::Wowinterface, "https://www.wowinterface.com/downloads/info25031-Pawn.html"), Ok("25031".to_string()));
        assert_eq!(parse_input(Kind::Wowinterface, "25031"), Ok("25031".to_string()));
        assert!(parse_input(Kind::Wowinterface, "https://evil.example/info999").is_err());
        assert_eq!(parse_input(Kind::Wago, "R4N2k46L"), Ok("R4N2k46L".to_string()));
        assert!(parse_input(Kind::Wago, "a b").is_err());
        assert_eq!(parse_input(Kind::Github, "https://github.com/a/b"), Ok("a/b".to_string()));
    }

    #[test]
    fn only_addresses_the_app_builds_can_be_opened() {
        for k in [(Kind::Github, "owner/repo"), (Kind::Curseforge, "1"), (Kind::Wowinterface, "25031"), (Kind::Wago, "R4N2k46L")] {
            assert!(is_our_url(&page_url(k.0, k.1)), "{:?}", k);
        }
        assert!(is_our_url("https://github.com/a/b/releases/tag/v1.2.3-beta+4"));
        assert!(is_our_url("https://www.curseforge.com/wow/addons/gearquest-forever/files/9017404"));
        for bad in ["https://www.curseforge.com/wow/addons/x/files/", "https://www.curseforge.com/wow/addons/x/files/12/extra", "https://www.curseforge.com/wow/addons/x/files/1?x=1", "https://www.curseforge.com/wow/addons/../files/1", "https://www.curseforge.com/wow/addons/x/other/1", "https://www.curseforge.com/wow/addons/x/files/abc"] {
            assert!(!is_our_url(bad), "{bad}");
        }
        for bad in ["https://evil.example/", "http://github.com/a/b", "https://github.com/a/b/../../x", "https://github.com/a/b/c", "https://github.com/a/b?x=1", "https://github.com/a/b/releases/tag/", "https://github.com/a/b/releases/tag/../../x", "https://github.com/a/b/releases/tag/v1/extra", "https://github.com/a/b/releases/tag/v1?x=1", "https://github.com/a/b/c/releases/tag/v1", "https://www.curseforge.com/projects/12/../x", "file:///C:/Windows", "https://github.com.evil.example/a/b", "javascript:alert(1)", "https://www.curseforge.com/projects/abc"] {
            assert!(!is_our_url(bad), "{bad}");
        }
    }

    #[test]
    fn your_choice_beats_the_toc_and_can_be_cleared() {
        let found = detect(&toc("## X-Curse-Project-ID: 5\n"));
        let mut o = Overrides::default();
        assert_eq!(primary(&found, o.get("forever", "Pawn")).unwrap().kind, Kind::Curseforge);
        o.set("forever", "Pawn", Kind::Github, "a/b".into());
        let p = primary(&found, o.get("forever", "Pawn")).unwrap();
        assert_eq!((p.kind, p.origin), (Kind::Github, "you"));
        assert!(o.get("retail", "Pawn").is_none(), "another game's profile is not affected");
        o.clear("forever", "Pawn");
        assert!(o.profiles.is_empty());
        assert_eq!(primary(&found, o.get("forever", "Pawn")).unwrap().origin, "toc");
    }

    #[test]
    fn overrides_survive_a_restart_and_a_broken_file_is_ignored_with_a_warning() {
        let t = TempDir::new("overrides");
        let path = t.0.join("sub/sources.json");
        assert_eq!(Overrides::load(&path), (Overrides::default(), None));
        let mut o = Overrides::default();
        o.set("forever", "Pawn", Kind::Wago, "R4N2k46L".into());
        o.save(&path).unwrap();
        assert_eq!(Overrides::load(&path).0, o);
        std::fs::write(&path, "{ nope").unwrap();
        let (empty, warn) = Overrides::load(&path);
        assert!(empty.profiles.is_empty() && warn.is_some());
    }
}

#[cfg(test)]
mod github_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve_once(reply: &str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let reply = reply.to_string();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut b = [0u8; 2048];
                let _ = s.read(&mut b);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn github_check_reads_the_answer_and_knows_not_found() {
        let body = r#"{"full_name":"Zireael/Questie","archived":false,"description":"Quest helper"}"#;
        let base = serve_once(&format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
        let c = Client::for_tests("127.0.0.1");
        let info = github_check(&c, &base, "zireael/questie").unwrap().unwrap();
        assert_eq!(info.full_name, "Zireael/Questie");
        assert!(!info.archived);
        let base = serve_once("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(github_check(&c, &base, "no/such").unwrap(), None);
        let base = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope");
        assert!(matches!(github_check(&c, &base, "a/b"), Err(NetError::Other(_))));
    }
}
