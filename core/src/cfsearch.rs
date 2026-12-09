//! Finding an addon's CurseForge project by searching CurseForge for its name (1.0.7), for addons whose .toc names no
//! project and that the public catalogue doesn't list.
//!
//! Uses CurseForge's own search page in the app's own (hidden) browser, the same way the update checks read pages. A
//! result is used only when its name is the addon's own title (colour codes, spaces and punctuation ignored) AND, when the
//! .toc names an author, the result is by that author, AND exactly one result is like that. Its project page is then
//! opened to read the project ID. Anything less certain is left alone. What was found (or that nothing was) is kept
//! in `cfsearch.json`, so a search runs once per addon; a "nothing found" is tried again after a week.

use crate::catalogue::plain_name;
use crate::cfcheck::{CfError, Session};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

pub const RETRY_AFTER_SECS: u64 = 7 * 24 * 3600;

/// One result on CurseForge's search page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Hit {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
}

/// Reads the result cards of a search page: the project's page name (from its link), its name and its author
/// ("<name> By <author> Download ...").
pub const SEARCH_JS: &str = r#"JSON.stringify((() => {
  const out = [], seen = new Set();
  for (const a of document.querySelectorAll('a[href*="/wow/addons/"]')) {
    const m = (a.getAttribute('href') || '').match(/\/wow\/addons\/([a-z0-9-]+)\/?$/i);
    if (!m || seen.has(m[1])) continue;
    let card = a, text = '';
    for (let i = 0; i < 6 && card; i++) { text = (card.innerText || '').replace(/\s+/g, ' ').trim(); if (/ By \S+ Download/.test(text)) break; card = card.parentElement; }
    const t = text.match(/^(.*?) By (\S+) Download/);
    if (!t) continue;
    seen.add(m[1]);
    out.push({ slug: m[1], name: t[1].trim(), author: t[2].trim() });
    if (out.length >= 20) break;
  }
  return { ready: document.readyState, hits: out };
})())"#;

/// The ways a name may be written: as is, and without a part in brackets ("Forever Ultimate Graphics (FUG)").
fn name_forms(s: &str) -> Vec<String> {
    let mut out = vec![plain_name(s)];
    let mut bare = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let b = plain_name(&bare);
    if !b.is_empty() && !out.contains(&b) {
        out.push(b);
    }
    // ... and without the game's own words, which CurseForge names often add ("FlowUp Forever", "Questie Classic")
    for v in [s.to_string(), bare] {
        let kept: Vec<&str> = v.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !["forever", "classic", "wow"].contains(&w.to_lowercase().as_str())).collect();
        let p = plain_name(&kept.join(" "));
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out.retain(|x| !x.is_empty());
    out
}

/// The text without parts in brackets, for searching.
fn bare(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Two author names are the same person: equal, or one is the other with something added ("Exehn" / "ExehnTV").
fn same_author(a: &str, b: &str) -> bool {
    a == b || (a.len() >= 3 && b.len() >= 3 && (a.starts_with(b) || b.starts_with(a)))
}

/// The people a .toc's Author names ("plusmouse, Borjamacare", "A & B", "A and B").
fn authors(s: &str) -> Vec<String> {
    s.replace(" and ", ",").replace('&', ",").replace('/', ",").split(',').map(plain_name).filter(|a| !a.is_empty()).collect()
}

/// The one result that is clearly this addon, if there is one: same name (with or without a part in brackets) and,
/// when the .toc names authors, by one of them.
pub fn pick<'a>(hits: &'a [Hit], title: &str, author: Option<&str>) -> Option<&'a Hit> {
    let names = name_forms(title);
    if names.is_empty() {
        return None;
    }
    let who = author.map(authors).unwrap_or_default();
    let same: Vec<&Hit> = hits
        .iter()
        .filter(|h| name_forms(&h.name).iter().any(|n| names.contains(n)) && (who.is_empty() || who.iter().any(|w| same_author(w, &plain_name(&h.author)))))
        .collect();
    (same.len() == 1).then(|| same[0])
}

fn encode(q: &str) -> String {
    q.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' { (b as char).to_string() } else if b == b' ' { "+".to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Searches CurseForge for `title` and returns (project ID, project name) of the one clear match.
/// The results CurseForge shows for a search (up to 20).
pub fn search(session: &mut Session, base: &str, query: &str) -> Result<Vec<Hit>, CfError> {
    let url = format!("{base}/wow/search?search={}", encode(query));
    session.open(&url, &|snap, secs| snap["ready"] == "complete" && secs > 1.5)?;
    let raw = session.browser_mut().ok_or(CfError::Browser("the browser is not running".into()))?.evaluate(SEARCH_JS).map_err(CfError::Browser)?;
    Ok(serde_json::from_value(raw.get("hits").cloned().unwrap_or(Value::Null)).unwrap_or_default())
}

pub fn find_project(session: &mut Session, base: &str, title: &str, author: Option<&str>) -> Result<Option<(String, String)>, CfError> {
    find_project_as(session, base, title, author, None)
}

/// `find_project`, also trying the addon's folder name when its title finds nothing.
pub fn find_project_as(session: &mut Session, base: &str, title: &str, author: Option<&str>, folder: Option<&str>) -> Result<Option<(String, String)>, CfError> {
    let mut queries = vec![title.to_string()];
    for q in [Some(bare(title)), folder.map(|f| f.to_string())].into_iter().flatten() {
        if !q.trim().is_empty() && !queries.iter().any(|x| x.eq_ignore_ascii_case(&q)) {
            queries.push(q);
        }
    }
    let mut chosen = None;
    for q in &queries {
        let hits = search(session, base, q)?;
        if let Some(h) = pick(&hits, title, author).or_else(|| folder.and_then(|f| pick(&hits, f, author))) {
            chosen = Some(h.clone());
            break;
        }
    }
    let Some(hit) = chosen else { return Ok(None) };
    let page = format!("{base}/wow/addons/{}", hit.slug);
    let snap = session.open(&page, &|snap, _| snap["ready"] == "complete" && !snap["projectId"].as_str().unwrap_or("").is_empty())?;
    let id = snap["projectId"].as_str().unwrap_or("").to_string();
    Ok((!id.is_empty() && id.chars().all(|c| c.is_ascii_digit())).then(|| (id, hit.name.clone())))
}

// ---------- what was found, per addon ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// None: searched, nothing clear was found.
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    pub at: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub profiles: BTreeMap<String, BTreeMap<String, Entry>>,
}

static LOCK: Mutex<()> = Mutex::new(());

impl Store {
    pub fn load(path: &Path) -> Store {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn get(&self, profile: &str, folder: &str) -> Option<&Entry> {
        self.profiles.get(profile)?.get(folder)
    }
    /// A search is still worth doing for this addon (never done, or nothing was found over a week ago).
    pub fn due(&self, profile: &str, folder: &str, now: u64) -> bool {
        match self.get(profile, folder) {
            None => true,
            Some(e) => e.id.is_none() && now.saturating_sub(e.at) > RETRY_AFTER_SECS,
        }
    }
    pub fn remember(path: &Path, profile: &str, folder: &str, entry: Entry) -> Result<(), String> {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Store::load(path);
        s.profiles.entry(profile.to_string()).or_default().insert(folder.to_string(), entry);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(&s).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
    /// For one addon whose .toc names no CurseForge project: its found project, as a found source (never saved as yours).
    pub fn add_found_one(&self, overrides: &mut crate::source::Overrides, profile: &str, folder: &str, toc_has_curse: bool) {
        if toc_has_curse {
            return;
        }
        if let Some(id) = self.get(profile, folder).and_then(|e| e.id.clone()) {
            overrides.add_found_via(profile, folder, crate::source::Kind::Curseforge, id, "a CurseForge search");
        }
    }

    /// Adds every found project as a found source where you set nothing (never saved as yours).
    pub fn add_found(&self, overrides: &mut crate::source::Overrides, profile: &str) {
        if let Some(m) = self.profiles.get(profile) {
            for (folder, e) in m {
                if let Some(id) = &e.id {
                    overrides.add_found_via(profile, folder, crate::source::Kind::Curseforge, id.clone(), "a CurseForge search");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(slug: &str, name: &str, author: &str) -> Hit {
        Hit { slug: slug.into(), name: name.into(), author: author.into() }
    }

    #[test]
    fn only_the_one_result_with_the_same_name_and_author_is_taken() {
        let hits = vec![hit("forever-quest-tint", "Forever Quest Tint", "xanastar"), hit("forever-dungeon-tint", "Forever Dungeon Tint", "nossr50_"), hit("forever-questing", "Forever Questing", "Chr0nicxD3v")];
        assert_eq!(pick(&hits, "|cff00ff00Forever|r Quest Tint", Some("xanastar")).map(|h| h.slug.as_str()), Some("forever-quest-tint"));
        assert_eq!(pick(&hits, "Forever Quest Tint", None).map(|h| h.slug.as_str()), Some("forever-quest-tint"), "no author in the .toc: the name decides");
        assert_eq!(pick(&hits, "Forever Quest Tint", Some("someone-else")), None, "same name, other author: not used");
        assert_eq!(pick(&hits, "Tint", Some("xanastar")), None, "a name that is only similar is not used");
        assert_eq!(pick(&hits, "Quest Tint", Some("xanastar")).map(|h| h.slug.as_str()), Some("forever-quest-tint"), "the game's own word may be added by CurseForge");
        // several authors in the .toc, a part in brackets in either name
        let more = vec![hit("auctionator", "Auctionator", "plusmouse"), hit("fug", "Forever Ultimate Graphics", "Trinoo")];
        assert_eq!(pick(&more, "Auctionator", Some("plusmouse, Borjamacare")).map(|h| h.slug.as_str()), Some("auctionator"));
        assert_eq!(pick(&more, "Forever Ultimate Graphics (FUG)", Some("Trinoo")).map(|h| h.slug.as_str()), Some("fug"));
        // CurseForge names that add the game's name, and authors with something added
        let names = vec![hit("flowup-forever", "FlowUp Forever", "Max31"), hit("dungeonjournal", "DungeonJournal", "ExehnTV")];
        assert_eq!(pick(&names, "FlowUp", Some("Max")).map(|h| h.slug.as_str()), Some("flowup-forever"));
        assert_eq!(pick(&names, "DungeonJournal", Some("Exehn")).map(|h| h.slug.as_str()), Some("dungeonjournal"));
        assert_eq!(pick(&names, "DungeonJournal", Some("Ex")), None, "too short to tell");
        let twice = vec![hit("a", "Tint", "x"), hit("b", "Tint", "x")];
        assert_eq!(pick(&twice, "Tint", Some("x")), None, "two equal results: not used");
    }

    #[test]
    fn a_failed_search_is_tried_again_after_a_week_and_a_found_one_never() {
        let mut s = Store::default();
        s.profiles.entry("p".into()).or_default().insert("A".into(), Entry { id: None, name: String::new(), at: 100 });
        s.profiles.entry("p".into()).or_default().insert("B".into(), Entry { id: Some("5".into()), name: "B".into(), at: 100 });
        assert!(!s.due("p", "A", 100 + 3600));
        assert!(s.due("p", "A", 100 + RETRY_AFTER_SECS + 1));
        assert!(!s.due("p", "B", 100 + RETRY_AFTER_SECS * 10));
        assert!(s.due("p", "C", 0));
        let mut o = crate::source::Overrides::default();
        s.add_found(&mut o, "p");
        let b = o.get("p", "B").unwrap();
        assert_eq!((b.id.as_str(), b.origin, b.from.as_deref()), ("5", "found", Some("a CurseForge search")));
        assert!(o.get("p", "A").is_none());
    }

    #[test]
    fn search_words_are_encoded() {
        assert_eq!(encode("Forever Quest Tint (beta)"), "Forever+Quest+Tint+%28beta%29");
    }
}
