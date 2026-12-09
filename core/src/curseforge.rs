//! Reading a CurseForge project's public "Files" page (as shown in a real browser window) and
//! deciding which release fits your game. Ported from the AddonKeep checker that was proven on
//! Windows with Brave. Nothing here goes online or touches the browser: it only turns the
//! text that was read from a page into releases, and compares versions.
//!
//! Rules, all shown to you:
//! - A page is only used when it shows the Project ID of the addon's source.
//! - A release is judged from the game versions the page lists; a different game version or
//!   flavor is never offered in its place. Missing information is "can't tell", never a yes.
//! - When the table abbreviates a file's game versions ("12.1.5 +12"), the file's own public page
//!   is read for the full list. Hidden versions are never guessed.
//! - Versions are compared only when both can be read with certainty; otherwise "Differs".

use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SITE: &str = "https://www.curseforge.com";
pub const PAGE_SIZE: u32 = 50;

/// CurseForge's own id for each game version type, as used in its public filter links.
pub fn type_id(game: &str) -> Option<u32> {
    Some(match game {
        "retail" => 517,
        "forever" => 88568,
        "classic-era" => 67408,
        "classic-tbc" => 73246,
        "classic-wrath" => 73713,
        "classic-cata" => 77522,
        "classic-mists" => 79434,
        _ => return None,
    })
}

/// The flavor id (as `flavor_id` names it) a game kind stands for.
pub fn game_flavor(game: &str) -> Option<&'static str> {
    Some(match game {
        "retail" => "retail",
        "forever" => "forever",
        "classic-era" => "vanilla",
        "classic-tbc" => "tbc",
        "classic-wrath" => "wrath",
        "classic-cata" => "cata",
        "classic-mists" => "mists",
        _ => return None,
    })
}

/// Names the site uses for each flavor (compared lower-case, letters and digits only).
pub fn flavor_id(label: &str) -> Option<&'static str> {
    let t: String = label.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let t = t.as_str();
    const TABLE: &[(&str, &[&str])] = &[
        ("retail", &["mainline", "retail"]),
        ("vanilla", &["classic", "vanilla", "classicera", "vanillaclassic", "era"]),
        ("tbc", &["bcc", "tbc", "classictbc", "tbcclassic", "burningcrusadeclassic"]),
        ("wrath", &["wrath", "wotlk", "wotlkc", "wrathclassic", "wrathofthelichkingclassic"]),
        ("cata", &["cata", "cataclysm", "cataclassic", "cataclysmclassic"]),
        ("mists", &["mists", "mop", "mopclassic", "mistsclassic", "mistsofpandariaclassic"]),
        ("forever", &["forever", "foreverclassic"]),
        ("titan", &["titan", "titanclassic", "titanreforgedclassic"]),
    ];
    TABLE.iter().find(|(_, names)| names.contains(&t)).map(|(id, _)| *id)
}

pub type GameVersion = (u32, u32, Option<u32>);

/// "1.60.1" -> (1, 60, Some(1)); "11.1" -> (11, 1, None); a trailing letter is allowed ("1.15.5a").
pub fn parse_game_version(text: &str) -> Option<GameVersion> {
    let t = text.trim().to_lowercase();
    let t = t.strip_suffix(|c: char| c.is_ascii_lowercase()).filter(|r| r.ends_with(|c: char| c.is_ascii_digit())).unwrap_or(&t);
    let parts: Vec<&str> = t.split('.').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 6 || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap()).collect();
    Some((n[0], n[1], n.get(2).copied()))
}

// ---------- the release as the page shows it ----------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Release {
    pub id: String,
    pub name: String,
    /// "release", "beta" or "alpha".
    pub channel: String,
    /// YYYY-MM-DD, or "" when the page gives none.
    pub date: String,
    pub date_note: String,
    pub versions: Vec<String>,
    pub flavors: Vec<String>,
    /// The page abbreviated the version list ("1.60.1 +3").
    pub partial: bool,
    pub url: String,
}

impl Release {
    fn flavor_ids(&self) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = self.flavors.iter().filter_map(|f| flavor_id(f)).collect();
        v.sort();
        v.dedup();
        v
    }
    fn listed(&self) -> Vec<GameVersion> {
        self.versions.iter().filter_map(|v| parse_game_version(v)).collect()
    }
    pub fn supports_text(&self, limit: usize) -> String {
        let mut items: Vec<String> = self.versions.clone();
        let more = items.len().saturating_sub(limit);
        items.truncate(limit);
        let mut text = items.join(", ");
        if more > 0 {
            text += &format!(", +{more} more");
        }
        let fl: Vec<&str> = self.flavors.iter().map(|s| s.as_str()).filter(|s| !s.is_empty()).collect();
        if !fl.is_empty() {
            text += &format!("{}flavors: {}", if text.is_empty() { "" } else { "; " }, fl.join(", "));
        }
        if self.partial {
            text += " (list abbreviated by the page)";
        }
        if text.is_empty() { "nothing listed".into() } else { text }
    }
}

// ---------- addresses ----------

/// A project's public file list, with the query names the site's own filter links use.
pub fn list_url(base: &str, slug: &str, page: u32, version: Option<&str>, type_id: Option<u32>, alpha: bool) -> String {
    let mut url = format!("{base}/wow/addons/{slug}/files/all?page={page}&pageSize={PAGE_SIZE}");
    if let Some(v) = version {
        url += &format!("&version={v}");
    }
    if let Some(t) = type_id {
        url += &format!("&gameVersionTypeId={t}");
    }
    url + &format!("&showAlphaFiles={}", if alpha { "show" } else { "hide" })
}

pub fn file_page(slug: &str, id: &str) -> String {
    format!("{SITE}/wow/addons/{slug}/files/{id}")
}

/// (page name, file id) of a file page address like the ones `file_page` builds; anything else is None.
pub fn parse_file_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix(SITE)?.strip_prefix("/wow/addons/")?;
    let mut parts = rest.split('/');
    let (slug, files, id) = (parts.next()?, parts.next()?, parts.next()?);
    (files == "files" && parts.next().is_none() && valid_slug(slug) && !id.is_empty() && id.len() <= 12 && id.chars().all(|c| c.is_ascii_digit())).then(|| (slug.to_string(), id.to_string()))
}

/// A slug is what appears in a project's address: letters, digits, `-` and `_`.
pub fn valid_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The part after `/wow/addons/` of a page path.
pub fn slug_of_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/wow/addons/")?;
    let slug = rest.split('/').next()?;
    valid_slug(slug).then(|| slug.to_string())
}

// ---------- reading rows ----------

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn date_text(days_since_epoch: i64) -> String {
    let (y, m, d) = civil_from_days(days_since_epoch);
    format!("{y:04}-{m:02}-{d:02}")
}

fn today_days() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| (d.as_secs() / 86_400) as i64).unwrap_or(0)
}

/// "Oct 10, 2026" / "October 10, 2026" -> "2026-10-10".
fn absolute_date(cell: &str) -> Option<String> {
    let (month_part, rest) = cell.split_once(' ')?;
    let month_part = month_part.trim_end_matches('.');
    if month_part.len() < 3 || !month_part.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let m = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|x| month_part[..3].eq_ignore_ascii_case(x))? as u32 + 1;
    let (day, year) = rest.split_once(", ")?;
    if !(1..=2).contains(&day.len()) || year.len() != 4 || !day.chars().all(|c| c.is_ascii_digit()) || !year.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let d: u32 = day.parse().ok()?;
    if !(1..=31).contains(&d) {
        return None;
    }
    Some(format!("{year}-{m:02}-{d:02}"))
}

/// "3 days ago", "yesterday", "an hour ago" -> the date it stands for, today's date as the base.
fn relative_date(cell: &str, today: i64) -> Option<String> {
    let t = cell.trim().to_lowercase();
    match t.as_str() {
        "today" | "just now" => return Some(date_text(today)),
        "yesterday" => return Some(date_text(today - 1)),
        _ => {}
    }
    let rest = t.strip_suffix(" ago")?;
    let (count, unit) = rest.split_once(' ')?;
    let n: i64 = if count == "a" || count == "an" { 1 } else { count.parse().ok()? };
    let unit = unit.strip_suffix('s').unwrap_or(unit);
    let days = match unit {
        "minute" | "hour" => 0,
        "day" => 1,
        "week" => 7,
        "month" => 30,
        "year" => 365,
        _ => return None,
    };
    Some(date_text(today - days * n))
}

fn is_size(cell: &str) -> bool {
    let t = cell.trim();
    let split = t.find(|c: char| c.is_ascii_alphabetic());
    let Some(i) = split else { return false };
    let (num, unit) = t.split_at(i);
    let num = num.trim();
    !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        && num.chars().next().is_some_and(|c| c.is_ascii_digit())
        && ["b", "kb", "mb", "gb"].contains(&unit.to_lowercase().as_str())
}

/// Splits "text +N" into ("text", true when a "+N" was there).
fn split_more(cell: &str) -> (&str, bool) {
    let t = cell.trim_end();
    if let Some(p) = t.rfind('+') {
        let digits = t[p + 1..].trim();
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            return (t[..p].trim_end(), true);
        }
    }
    (t, false)
}

fn channel_of(cell: &str) -> Option<&'static str> {
    match cell.to_lowercase().as_str() {
        "r" | "release" => Some("release"),
        "b" | "beta" => Some("beta"),
        "a" | "alpha" => Some("alpha"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub channel: &'static str,
    pub date: String,
    pub date_note: String,
    pub versions: Vec<String>,
    pub flavors: Vec<String>,
    pub partial: bool,
}

/// Interprets the displayed text of one row of the file table. A row starts with the type letter
/// (R / B / A) and the file name, as on the real page: "B | v0.5.2-beta | 1.60.1 | Forever |
/// 24.4 MB | 6.0K | Oct 10, 2026". The other cells are recognised by what they look like, not by
/// position. Anything else (the sidebar, a "main file" box) is not a row.
pub fn parse_row(text: &str) -> Option<Row> {
    parse_row_on(text, today_days())
}

pub fn parse_row_on(text: &str, today: i64) -> Option<Row> {
    let cells: Vec<&str> = text.split(['\t', '\n', '\r']).map(|c| c.trim()).filter(|c| !c.is_empty()).collect();
    if cells.len() < 3 || cells.len() > 14 {
        return None;
    }
    let channel = channel_of(cells[0])?;
    let mut row = Row { name: cells[1].to_string(), channel, date: String::new(), date_note: String::new(), versions: Vec::new(), flavors: Vec::new(), partial: false };
    for cell in &cells[2..] {
        if let Some(d) = absolute_date(cell) {
            row.date = d;
            continue;
        }
        if let Some(d) = relative_date(cell, today) {
            row.date = d;
            row.date_note = format!("page says \"{cell}\"");
            continue;
        }
        if is_size(cell) {
            continue;
        }
        let (core, more) = split_more(cell);
        if !core.is_empty() && parse_game_version(core).is_some() && core.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.') {
            row.versions.push(core.to_string());
            row.partial |= more;
            continue;
        }
        if core.is_empty() && more {
            row.partial = true; // a lone "+12"
            continue;
        }
        if flavor_id(core).is_some() {
            row.flavors.push(core.to_string());
            row.partial |= more;
        }
    }
    if row.date.is_empty() && row.versions.is_empty() {
        return None;
    }
    Some(row)
}

/// Releases from the row texts of a snapshot, in page order, one per file.
pub fn parse_rows(rows: &[Value], slug: &str) -> Vec<Release> {
    parse_rows_on(rows, slug, today_days())
}

pub fn parse_rows_on(rows: &[Value], slug: &str, today: i64) -> Vec<Release> {
    let mut order: Vec<String> = Vec::new();
    let mut best: Vec<(String, usize, Row)> = Vec::new();
    for item in rows {
        let id = item["id"].as_str().unwrap_or("").to_string();
        if item["aside"].as_bool().unwrap_or(false) || item["tag"].as_str().unwrap_or("").eq_ignore_ascii_case("aside") {
            continue; // the sidebar is not the file table
        }
        let Some(row) = parse_row_on(item["text"].as_str().unwrap_or(""), today) else { continue };
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let score = [true, !row.date.is_empty(), !row.versions.is_empty(), !row.flavors.is_empty()].iter().filter(|b| **b).count();
        match best.iter_mut().find(|(i, _, _)| *i == id) {
            Some(slot) => {
                if score > slot.1 {
                    *slot = (id, score, row);
                }
            }
            None => {
                order.push(id.clone());
                best.push((id, score, row));
            }
        }
    }
    order
        .into_iter()
        .filter_map(|id| {
            let (_, _, row) = best.iter().find(|(i, _, _)| *i == id)?.clone();
            Some(Release { url: file_page(slug, &id), id, name: row.name, channel: row.channel.to_string(), date: row.date, date_note: row.date_note, versions: row.versions, flavors: row.flavors, partial: row.partial })
        })
        .collect()
}

pub struct Detail {
    pub versions: Vec<String>,
    pub flavors: Vec<String>,
    pub channel: String,
}

/// The full game-version list from a file's public page: the "File Detail" block that names
/// exactly the file asked for. Never the sidebar (whose list belongs to the whole project) and
/// never the changelog. None unless the block names that file.
pub fn parse_detail(lines: &[String], wanted: &str) -> Option<Detail> {
    let lines: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let at = lines.iter().position(|l| {
        *l == wanted || {
            let low = l.to_lowercase();
            low.strip_prefix("file id").map(|r| r.trim_start_matches(':').trim() == wanted).unwrap_or(false)
        }
    })?;
    let start = (0..=at).rev().find(|i| lines[*i].to_lowercase().starts_with("file detail")).unwrap_or(at.saturating_sub(14));
    let ends = ["what's new", "whats new", "what\u{2019}s new", "changelog", "additional files", "related projects", "comments"];
    let end = (at..lines.len())
        .find(|i| {
            let low = lines[*i].to_lowercase();
            ends.iter().any(|e| low.strip_prefix(e).is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric())))
        })
        .unwrap_or((at + 70).min(lines.len()));
    let (mut versions, mut flavors, mut channel) = (Vec::new(), Vec::new(), String::new());
    for line in &lines[start..end] {
        if line.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.') && parse_game_version(line).is_some() {
            if !versions.iter().any(|v| v == line) {
                versions.push(line.to_string());
            }
        } else if channel_of(line).is_some() && channel.is_empty() {
            channel = channel_of(line).unwrap().to_string();
        } else if flavor_id(line).is_some() && !flavors.iter().any(|f| f == line) {
            flavors.push(line.to_string());
        }
    }
    if versions.is_empty() {
        return None;
    }
    Some(Detail { versions, flavors, channel })
}

/// Is the page a browser check rather than the site itself?
pub fn is_challenge(snap: &Value) -> bool {
    let title = snap["title"].as_str().unwrap_or("").to_lowercase();
    let head = snap["head"].as_str().unwrap_or("").to_lowercase();
    if snap["rows"].as_array().is_some_and(|r| !r.is_empty()) || snap["projectId"].as_str().is_some_and(|p| !p.is_empty()) {
        return false;
    }
    title.starts_with("just a moment")
        || title.contains("attention required")
        || head.contains("verify you are human")
        || head.contains("verifying you are human")
        || head.contains("enable javascript and cookies to continue")
        || head.contains("checking if the site connection is secure")
        || snap["challengeFrame"].as_bool().unwrap_or(false)
        || snap["challengeForm"].as_bool().unwrap_or(false)
}

// ---------- does a release fit the game? ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Compatible,
    Incompatible,
    CantTell,
    /// Nothing to judge by: no game version is set and the page names no flavor.
    NeedSettings,
}

/// What the profile says about the game, as far as judging a release is concerned.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub game: String,
    pub game_version: String,
    pub allow_beta: bool,
}

impl Target {
    pub fn version(&self) -> Result<Option<GameVersion>, String> {
        let t = self.game_version.trim();
        if t.is_empty() {
            return Ok(None);
        }
        parse_game_version(t).map(Some).ok_or_else(|| format!("The game version \"{t}\" in this game's settings needs at least two numbers, like 1.60 or 1.60.1."))
    }
    pub fn flavor(&self) -> Option<&'static str> {
        game_flavor(&self.game)
    }
    pub fn allows(&self, channel: &str) -> bool {
        channel == "release" || (self.allow_beta && channel == "beta")
    }
    /// What a search depended on; a saved answer is only valid for the same text.
    pub fn scope(&self) -> String {
        format!("{}|{}|{}", self.game, self.game_version.trim(), self.allow_beta)
    }
}

/// Does this release support the game? Never widens the match: a different version line or
/// flavor is incompatible, and missing information is "can't tell", not a yes.
pub fn judge(release: &Release, t: &Target) -> (Fit, String) {
    let target = t.version().ok().flatten();
    let flavor = t.flavor();
    let listed = release.listed();
    let labels = release.flavor_ids();
    if let Some(tv) = target {
        let wanted = format!("{}.{}", tv.0, tv.1);
        if !listed.is_empty() {
            let line: Vec<&GameVersion> = listed.iter().filter(|v| (v.0, v.1) == (tv.0, tv.1)).collect();
            if line.is_empty() && release.partial {
                return (Fit::CantTell, format!("the page shows only part of its game-version list ({}, and more that are not shown)", release.supports_text(8)));
            }
            if line.is_empty() {
                return (Fit::Incompatible, format!("it lists {}, nothing for {wanted}.x", release.supports_text(8)));
            }
            let exact = tv.2.is_none() || line.iter().any(|v| v.2 == tv.2 || v.2.is_none());
            let mut versions: Vec<String> = line.iter().map(|v| match v.2 { Some(p) => format!("{}.{}.{}", v.0, v.1, p), None => format!("{}.{}", v.0, v.1) }).collect();
            versions.sort();
            versions.dedup();
            return (Fit::Compatible, format!("it lists {}{}", versions.join(", "), if exact { "" } else { " (same game line, not your exact patch)" }));
        }
        if let (Some(f), false) = (flavor, labels.is_empty()) {
            return if labels.contains(&f) { (Fit::Compatible, format!("it is labelled for {f} (no version numbers listed)")) } else { (Fit::Incompatible, format!("it is labelled for {} only", labels.join(", "))) };
        }
        return (Fit::CantTell, "the page lists no game versions for it".into());
    }
    if let Some(f) = flavor {
        if !labels.is_empty() {
            return if labels.contains(&f) { (Fit::Compatible, format!("it is labelled for {f}")) } else { (Fit::Incompatible, format!("it is labelled for {}, not {f}", labels.join(", "))) };
        }
        return (Fit::NeedSettings, "the page lists game versions but no flavor names".into());
    }
    (Fit::NeedSettings, String::new())
}

// ---------- comparing versions ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ver {
    pub nums: Vec<u64>,
    /// 0 alpha, 1 beta, 2 pre/rc, 3 final.
    pub stage: u8,
    pub stage_n: u64,
    pub letter: Option<char>,
}

fn alnum(c: char) -> bool {
    c.is_ascii_digit() || c.is_ascii_lowercase()
}

fn is_sep(c: char) -> bool {
    matches!(c, '-' | '_' | '.' | ' ')
}

fn starts_with_at(c: &[char], at: usize, word: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    c.len() >= at + w.len() && c[at..at + w.len()] == w[..]
}

fn digits_from(c: &[char], at: usize) -> usize {
    let mut e = at;
    while e < c.len() && c[e].is_ascii_digit() {
        e += 1;
    }
    e
}

/// The lookahead that ends a version: not followed by a letter or digit, nor by ".digit".
fn version_ends_at(c: &[char], e: usize) -> bool {
    match c.get(e) {
        None => true,
        Some(&x) if alnum(x) => false,
        Some('.') => !c.get(e + 1).is_some_and(|d| d.is_ascii_digit()),
        _ => true,
    }
}

const STAGES: [&str; 4] = ["alpha", "beta", "rc", "pre"];

fn stage_rank(word: &str) -> u8 {
    match word {
        "alpha" | "a" => 0,
        "beta" | "b" => 1,
        "pre" | "rc" => 2,
        _ => 3,
    }
}

/// A suffix after the number: (end, stage word, stage number, letter), trying the options in the
/// order the pattern lists them. None if no way of ending gives a clean end.
fn suffix_after(c: &[char], e: usize) -> Option<(usize, String, u64, Option<char>)> {
    // "-beta2", " rc 1", ".alpha"
    for sep1 in [true, false] {
        let mut p = e;
        if sep1 {
            if c.get(p).is_some_and(|x| is_sep(*x)) {
                p += 1;
            } else {
                continue;
            }
        }
        for kw in STAGES {
            if starts_with_at(c, p, kw) {
                let q = p + kw.len();
                for sep2 in [true, false] {
                    let mut r = q;
                    if sep2 {
                        if c.get(r).is_some_and(|x| is_sep(*x)) {
                            r += 1;
                        } else {
                            continue;
                        }
                    }
                    let de = digits_from(c, r);
                    if version_ends_at(c, de) {
                        let n: u64 = c[r..de].iter().collect::<String>().parse().unwrap_or(0);
                        return Some((de, kw.to_string(), n, None));
                    }
                }
            }
        }
        // ".b8", "-a2"
        if c.get(p).is_some_and(|x| *x == 'a' || *x == 'b') {
            let de = digits_from(c, p + 1);
            if de > p + 1 && version_ends_at(c, de) {
                let n: u64 = c[p + 1..de].iter().collect::<String>().parse().unwrap_or(0);
                return Some((de, c[p].to_string(), n, None));
            }
        }
    }
    // a single letter glued to the number: "2.1.9b"
    if c.get(e).is_some_and(|x| x.is_ascii_lowercase()) && version_ends_at(c, e + 1) {
        return Some((e + 1, String::new(), 0, Some(c[e])));
    }
    if version_ends_at(c, e) {
        return Some((e, String::new(), 0, None));
    }
    None
}

/// One version number inside the text starting at `m`, as (match end, version, number span start).
fn token_at(c: &[char], m: usize) -> Option<(usize, Ver, usize)> {
    if m > 0 {
        let p = c[m - 1];
        if alnum(p) || (p == '.' && m >= 2 && c[m - 2].is_ascii_digit()) {
            return None;
        }
    }
    let mut starts: Vec<usize> = Vec::new();
    for prefix in ["v", "r", "version"] {
        if starts_with_at(c, m, prefix) && c.get(m + prefix.len()).is_some_and(|d| d.is_ascii_digit()) {
            starts.push(m + prefix.len());
        }
    }
    if c.get(m).is_some_and(|d| d.is_ascii_digit()) {
        starts.push(m);
    }
    for s in starts {
        let mut e = digits_from(c, s);
        while e < c.len() && c[e] == '.' && c.get(e + 1).is_some_and(|d| d.is_ascii_digit()) {
            e = digits_from(c, e + 1);
        }
        let nums: Vec<u64> = c[s..e].iter().collect::<String>().split('.').map(|p| p.parse().unwrap_or(u64::MAX)).collect();
        if let Some((end, word, n, letter)) = suffix_after(c, e) {
            return Some((end, Ver { nums, stage: stage_rank(&word), stage_n: n, letter }, s));
        }
    }
    None
}

/// The one version number in a text, or None when the text doesn't contain exactly one
/// recognisable version number. '340' / 'v426.3' / '1.60.1.b8' / '0.5.2-beta' / 'Plater-v612-Retail'
/// / '2.1.9b' all work; git hashes, or names with two different numbers ('Questie v10.3.0 (1.15.5)'),
/// do not.
pub fn extract_version(text: &str) -> Option<Ver> {
    let c: Vec<char> = text.trim().to_lowercase().chars().collect();
    let mut found: Vec<(usize, usize, Ver, usize)> = Vec::new(); // (start, end, version, number start)
    let mut m = 0;
    while m < c.len() {
        match token_at(&c, m) {
            Some((end, v, s)) => {
                found.push((m, end, v, s));
                m = end.max(m + 1);
            }
            None => m += 1,
        }
    }
    if found.is_empty() {
        return glued(&c);
    }
    if found.len() != 1 {
        return None;
    }
    let (start, end, v, s) = found.remove(0);
    let _ = start;
    if c[..s].iter().chain(c[end..].iter()).any(|x| x.is_ascii_digit()) {
        return None; // another number elsewhere in the text: ambiguous
    }
    if v.letter.is_some() && v.nums.len() < 2 {
        return None; // "340a": not a dotted version with a suffix
    }
    Some(v)
}

/// File-name style: "dungeonjournal1.6.2". Accepted only when unmistakable: the name before the
/// version is letters and separators only, and the version is the only number.
fn glued(c: &[char]) -> Option<Ver> {
    if !c.first().is_some_and(|x| x.is_ascii_lowercase()) {
        return None;
    }
    let f = c.iter().position(|x| x.is_ascii_digit())?;
    if !c[..f].iter().all(|x| x.is_ascii_lowercase() || matches!(x, ' ' | '_' | '-')) {
        return None;
    }
    let mut e = digits_from(c, f);
    let mut dots = 0;
    while e < c.len() && c[e] == '.' && c.get(e + 1).is_some_and(|d| d.is_ascii_digit()) {
        e = digits_from(c, e + 1);
        dots += 1;
    }
    if dots == 0 {
        return None;
    }
    let nums: Vec<u64> = c[f..e].iter().collect::<String>().split('.').map(|p| p.parse().unwrap_or(u64::MAX)).collect();
    if e == c.len() {
        return Some(Ver { nums, stage: 3, stage_n: 0, letter: None });
    }
    // an optional pre-release suffix that must run to the very end
    for sep1 in [true, false] {
        let mut p = e;
        if sep1 {
            if c.get(p).is_some_and(|x| is_sep(*x)) { p += 1 } else { continue }
        }
        for kw in STAGES {
            if starts_with_at(c, p, kw) {
                let q = p + kw.len();
                for sep2 in [true, false] {
                    let mut r = q;
                    if sep2 {
                        if c.get(r).is_some_and(|x| is_sep(*x)) { r += 1 } else { continue }
                    }
                    let de = digits_from(c, r);
                    if de == c.len() {
                        let n: u64 = c[r..de].iter().collect::<String>().parse().unwrap_or(0);
                        return Some(Ver { nums, stage: stage_rank(kw), stage_n: n, letter: None });
                    }
                }
            }
        }
        if c.get(p).is_some_and(|x| *x == 'a' || *x == 'b') {
            let de = digits_from(c, p + 1);
            if de > p + 1 && de == c.len() {
                let n: u64 = c[p + 1..de].iter().collect::<String>().parse().unwrap_or(0);
                return Some(Ver { nums, stage: stage_rank(&c[p].to_string()), stage_n: n, letter: None });
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rel {
    Same,
    /// The release is newer than what is installed.
    Older,
    /// What is installed is newer than the release.
    Newer,
    Unknown,
}

/// Ordering of two extracted versions, or None when it can't be told with certainty. A letter
/// suffix ("2.1.9b") may be a hotfix after 2.1.9 or a pre-release of it, so it is ordered only
/// where both readings agree: not against 2.1.9 itself nor anything that extends it, but 2.1.9b is
/// older than 2.2.0 and newer than 2.1.8 either way.
fn order(mine: &Ver, theirs: &Ver) -> Option<Rel> {
    for (one, other) in [(mine, theirs), (theirs, mine)] {
        if one.letter.is_some() && other.nums.len() >= one.nums.len() && other.nums[..one.nums.len()] == one.nums[..] {
            return if mine == theirs { Some(Rel::Same) } else { None };
        }
    }
    let width = mine.nums.len().max(theirs.nums.len());
    let pad = |v: &Ver| -> (Vec<u64>, u8, u64) {
        let mut n = v.nums.clone();
        n.resize(width, 0);
        (n, v.stage, v.stage_n)
    };
    let (a, b) = (pad(mine), pad(theirs));
    Some(if a == b { Rel::Same } else if a < b { Rel::Older } else { Rel::Newer })
}

fn clean(text: &str) -> String {
    let t = text.trim().to_lowercase();
    t.strip_suffix(".zip").map(|s| s.to_string()).unwrap_or(t)
}

/// `needle` appears in `hay` as a whole version (not as part of a longer one).
fn contains_version(hay: &str, needle: &str) -> bool {
    if needle.is_empty() || hay.replacen(needle, "", 1).chars().any(|c| c.is_ascii_digit()) {
        return false; // the text holds another number too: not a clear match
    }
    let h: Vec<char> = hay.chars().collect();
    let n: Vec<char> = needle.chars().collect();
    if h.len() < n.len() {
        return false;
    }
    'at: for i in 0..=h.len() - n.len() {
        if h[i..i + n.len()] != n[..] {
            continue;
        }
        if i > 0 {
            let p = h[i - 1];
            if alnum(p) || (p == '.' && i >= 2 && alnum(h[i - 2])) {
                continue;
            }
        }
        let j = i + n.len();
        match h.get(j) {
            Some(&x) if alnum(x) => continue,
            Some('.') if h.get(j + 1).is_some_and(|d| d.is_ascii_digit()) => continue,
            _ => {}
        }
        for k in [j, j + 1] {
            if k == j + 1 && !h.get(j).is_some_and(|x| is_sep(*x)) {
                continue;
            }
            if STAGES.iter().any(|w| starts_with_at(&h, k, w)) || (h.get(k).is_some_and(|x| *x == 'a' || *x == 'b') && h.get(k + 1).is_some_and(|d| d.is_ascii_digit())) {
                continue 'at;
            }
        }
        return true;
    }
    false
}

/// A name whose only number IS one of the release's own game versions ("Classic 1.15.5") says
/// which game it is for, not which version of the addon it is.
fn names_game_version_only(found: &Ver, game_versions: &[String]) -> bool {
    if found.stage != 3 || found.letter.is_some() {
        return false;
    }
    game_versions.iter().any(|g| {
        parse_game_version(g).map(|p| {
            let parts: Vec<u64> = [Some(p.0), Some(p.1), p.2].iter().flatten().map(|x| *x as u64).collect();
            parts == found.nums
        }) == Some(true)
    })
}

/// Is the installed version the same as, older than, or newer than the release named `name`?
/// `Older` means the release is an update. Returns the relation and a plain-words explanation.
pub fn compare_versions(installed: &str, name: &str, game_versions: &[String]) -> (Rel, String) {
    let mine = clean(installed);
    if mine.is_empty() {
        return (Rel::Unknown, "the installed version is unknown".into());
    }
    let theirs = clean(name);
    if let Some(found) = extract_version(&theirs) {
        if names_game_version_only(&found, game_versions) {
            return (Rel::Unknown, format!("release name \"{name}\" only states a game version, not the addon's version"));
        }
    }
    if mine == theirs || mine.trim_start_matches('v') == theirs.trim_start_matches('v') || contains_version(&theirs, &mine) {
        return (Rel::Same, format!("installed {installed} matches release \"{name}\""));
    }
    let Some(my_v) = extract_version(&mine) else { return (Rel::Unknown, format!("installed version \"{installed}\" is not in a format that can be ordered")) };
    let Some(their_v) = extract_version(&theirs) else { return (Rel::Unknown, format!("release name \"{name}\" is not in a format that can be ordered")) };
    if my_v.nums.len().abs_diff(their_v.nums.len()) >= 2 {
        return (Rel::Unknown, format!("installed {installed} and release \"{name}\" use different numbering schemes"));
    }
    match order(&my_v, &their_v) {
        None => (Rel::Unknown, format!("installed {installed} and release \"{name}\" cannot be ordered with certainty (a letter after the number may mean a fix after it or a test version before it)")),
        Some(Rel::Same) => (Rel::Same, format!("installed {installed} equals release \"{name}\"")),
        Some(Rel::Older) => (Rel::Older, format!("installed {installed} is older than release \"{name}\"")),
        Some(r) => (r, format!("installed {installed} is newer than release \"{name}\"")),
    }
}

// ---------- choosing the release ----------

pub struct Chosen {
    pub release: Option<Release>,
    pub note: String,
}

/// From the releases read (newest first), the newest one on an allowed channel that fits the game.
pub fn choose(releases: &[Release], t: &Target, searched: &[String]) -> Chosen {
    let allowed: Vec<&Release> = releases.iter().filter(|r| t.allows(&r.channel)).collect();
    let skipped = releases.len() - allowed.len();
    let channel_note = if skipped > 0 { format!("{skipped} of the {} newest files were skipped because beta and alpha releases are not allowed for this game.", releases.len()) } else { String::new() };
    let tail = searched.join(" ");
    let join = |parts: Vec<String>| parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    if releases.is_empty() {
        return Chosen { release: None, note: join(vec!["CurseForge lists no files for this project.".into(), tail]) };
    }
    if allowed.is_empty() {
        return Chosen { release: None, note: join(vec!["No release on an allowed channel.".into(), channel_note, "Turn on \"Allow beta addon releases\" in Settings to include beta files.".into(), tail]) };
    }
    let verdicts: Vec<(&Release, Fit, String)> = allowed.iter().map(|r| { let (f, w) = judge(r, t); (*r, f, w) }).collect();
    if let Some(v) = verdicts.iter().find(|v| v.1 == Fit::Compatible) {
        let passed = verdicts.iter().take_while(|x| !std::ptr::eq(*x, v)).filter(|x| x.1 == Fit::CantTell).count();
        return Chosen {
            release: Some(v.0.clone()),
            note: join(vec![
                format!("Compatible because {}.", v.2),
                if passed > 0 { format!("{passed} newer release(s) could not be judged and were passed over.") } else { String::new() },
                channel_note,
                tail,
            ]),
        };
    }
    if let Some(v) = verdicts.iter().find(|v| v.1 == Fit::NeedSettings) {
        return Chosen {
            release: None,
            note: join(vec![
                format!("Can't tell which release fits your game: {}.", if v.2.is_empty() { "no game version is set and the page names no flavor" } else { &v.2 }),
                "Set the game version for this game in Settings (for example 1.60.1) so releases can be matched.".into(),
                format!("Newest release: \"{}\".", v.0.name),
                tail,
            ]),
        };
    }
    if let Some(v) = verdicts.iter().find(|v| v.1 == Fit::CantTell) {
        return Chosen { release: None, note: join(vec![format!("Can't tell whether the newest release fits your game: {}.", v.2), format!("Newest release: \"{}\".", v.0.name), channel_note, tail]) };
    }
    let newest = &verdicts[0];
    Chosen {
        release: None,
        note: join(vec![
            format!("None of the {} newest allowed releases supports your game. No release for a different game version or flavor is offered in its place.", verdicts.len()),
            format!("Newest release: \"{}\", not compatible: {}.", newest.0.name, newest.2),
            channel_note,
            tail,
        ]),
    }
}


/// Reads the page's own Download links (address and where it points); nothing is clicked.
pub const DOWNLOAD_LINKS_JS: &str = r#"
(() => {
  const out = [];
  for (const a of document.querySelectorAll('a[href]')) {
    let u;
    try { u = new URL(a.getAttribute('href'), location.href); } catch (e) { continue; }
    if (!/download/i.test(u.pathname)) continue;
    out.push({ href: u.href, path: u.pathname, text: (a.innerText || '').trim().slice(0, 40) });
  }
  return JSON.stringify(out.slice(0, 40));
})()
"#;

/// The Download link of file `file_id` of project page `slug` among the links a file page shows:
/// the page's own link, in one of the two shapes the site uses, never an address built by the app.
pub fn pick_download_link(links: &[serde_json::Value], slug: &str, file_id: &str) -> Option<String> {
    let shapes = [format!("/wow/addons/{slug}/download/{file_id}"), format!("/wow/addons/{slug}/files/{file_id}/download")];
    links
        .iter()
        .find(|l| l["path"].as_str().is_some_and(|p| shapes.iter().any(|s| s == p.trim_end_matches('/'))))
        .and_then(|l| l["href"].as_str())
        .map(|h| h.to_string())
}

/// The script that runs inside the page. It reads only what is displayed: title, address, the
/// start of the visible text, the text of each file row, and the visible lines outside the sidebar.
/// A "row" is found by shape (the smallest block holding the links of exactly one file), so no CSS
/// class names or internal data are relied on. It clicks nothing and changes nothing.
pub const SNAPSHOT_JS: &str = r#"
(() => {
  const re = /\/wow\/addons\/[^\/]+\/(?:download|files)\/(\d+)(?:[\/?#]|$)/;
  const idOf = a => ((a.getAttribute('href') || '').match(re) || [])[1];
  const idsIn = el => new Set([...el.querySelectorAll('a[href]')].map(idOf).filter(Boolean));
  const body = document.body;
  const text = body ? (body.innerText || '') : '';
  const pieces = (el, skipSidebar) => {
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    const out = [];
    let node;
    while ((node = walker.nextNode())) {
      const value = node.nodeValue.trim();
      const parent = node.parentElement;
      if (!value || !parent) continue;
      if (parent.checkVisibility && !parent.checkVisibility()) continue;
      if (skipSidebar && parent.closest('aside')) continue;
      if (parent.closest('script, style, noscript')) continue;
      out.push(value.slice(0, 200));
    }
    return out;
  };
  const TYPES = new Set(['r', 'b', 'a', 'release', 'beta', 'alpha']);
  const rows = [];
  const seen = new Set();
  if (body) {
    for (const a of body.querySelectorAll('a[href]')) {
      const id = idOf(a);
      if (!id) continue;
      let el = null;
      for (let c = a, depth = 0; c && c !== body && depth < 8; c = c.parentElement, depth++) {
        const p = pieces(c, false);
        const fits = p.length >= 3 && p.length <= 14 && TYPES.has(p[0].toLowerCase()) && idsIn(c).size === 1;
        if (fits) el = c;
        else if (el) break;
      }
      if (!el) {
        el = a;
        while (el.parentElement && el.parentElement !== body
               && idsIn(el.parentElement).size === 1
               && (el.parentElement.innerText || '').length < 600) el = el.parentElement;
      }
      const rowText = pieces(el, false).join('\n');
      const key = id + '|' + rowText;
      if (seen.has(key)) continue;
      seen.add(key);
      rows.push({id: id, text: rowText, tag: el.tagName, aside: !!el.closest('aside')});
    }
  }
  const frames = [...document.querySelectorAll('iframe')].map(f => f.src || '');
  const showing = text.match(/Showing\s+([\d,]+)\s*-\s*([\d,]+)\s+of\s+([\d,]+)\s+results/i);
  return JSON.stringify({
    title: document.title || '',
    url: location.href,
    path: location.pathname,
    ready: document.readyState,
    head: text.slice(0, 4000),
    projectId: (text.match(/Project ID\s*:?\s*(\d+)/i) || [])[1] || '',
    showing: showing ? showing.slice(1, 4).map(s => parseInt(s.replace(/,/g, ''), 10)) : null,
    rows: rows.slice(0, 160),
    lines: body ? pieces(body, true).slice(0, 500) : [],
    challengeFrame: frames.some(s => s.includes('challenges.cloudflare.com')),
    challengeForm: !!document.querySelector('#challenge-form, #challenge-running, #cf-challenge-running, .cf-turnstile')
  });
})()
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TODAY: i64 = 20_000; // 2024-10-04

    #[test]
    fn the_real_row_from_the_windows_test_is_read() {
        let r = parse_row_on("B\nv0.5.2-beta\n1.60.1\nForever\n24.4 MB\n6.0K\nOct 10, 2026", TODAY).unwrap();
        assert_eq!((r.name.as_str(), r.channel, r.date.as_str()), ("v0.5.2-beta", "beta", "2026-10-10"));
        assert_eq!((r.versions.clone(), r.flavors.clone(), r.partial), (vec!["1.60.1".to_string()], vec!["Forever".to_string()], false));
    }

    #[test]
    fn rows_cells_are_recognised_by_shape_and_abbreviations_are_noticed() {
        let r = parse_row_on("R\nBigWigs v426.3\n12.1.5 +12\nRetail\n1.2 MB\n3 days ago", TODAY).unwrap();
        assert!(r.partial && r.versions == ["12.1.5"] && r.flavors == ["Retail"]);
        assert_eq!(r.date, date_text(TODAY - 3));
        assert!(r.date_note.contains("3 days ago"));
        let r = parse_row_on("R\nX\n1.15.5\nClassic +1\nyesterday", TODAY).unwrap();
        assert!(r.partial && r.date == date_text(TODAY - 1));
        let r = parse_row_on("A\nX\n+12\nOctober 3, 2026", TODAY).unwrap();
        assert!(r.partial && r.date == "2026-10-03" && r.channel == "alpha");
        // not rows: the sidebar, a main-file box, a header, nothing recognisable
        assert!(parse_row_on("Project ID\n1698950\nCreated\nJun 1, 2026", TODAY).is_none());
        assert!(parse_row_on("R\nOnly a name\nnothing else", TODAY).is_none());
        assert!(parse_row_on("Main File\nv1\nOct 1, 2026", TODAY).is_none());
        assert!(parse_row_on("R\nA\nB", TODAY).is_none());
        let long: String = (0..15).map(|i| format!("c{i}\n")).collect();
        assert!(parse_row_on(&format!("R\n{long}Oct 1, 2026"), TODAY).is_none());
    }

    #[test]
    fn dates_sizes_and_versions_in_cells() {
        assert_eq!(absolute_date("Sept 3, 2026").as_deref(), Some("2026-09-03"));
        assert_eq!(absolute_date("Foo 3, 2026"), None);
        assert_eq!(absolute_date("Oct 40, 2026"), None);
        assert!(is_size("24.4 MB") && is_size("6KB") && is_size("1,200 KB") && !is_size("Forever") && !is_size("MB"));
        assert_eq!(parse_game_version("1.60.1"), Some((1, 60, Some(1))));
        assert_eq!(parse_game_version("11.1"), Some((11, 1, None)));
        assert_eq!(parse_game_version("1.15.5a"), Some((1, 15, Some(5))));
        assert_eq!(parse_game_version("12"), None);
        assert_eq!(parse_game_version("1.2.3.4"), None);
        assert_eq!(parse_game_version("v1.2"), None);
        assert_eq!(date_text(0), "1970-01-01");
        assert_eq!(date_text(20_000), "2024-10-04");
    }

    #[test]
    fn rows_become_releases_once_each_and_the_sidebar_is_ignored() {
        let rows = vec![
            json!({"id":"2","text":"R\nv2\n1.60.1\nForever\nOct 10, 2026","tag":"DIV","aside":false}),
            json!({"id":"2","text":"R\nv2","tag":"A","aside":false}),
            json!({"id":"1","text":"R\nv1\n1.60.0\nOct 1, 2026","tag":"DIV","aside":false}),
            json!({"id":"9","text":"R\nside\n1.1.1\nOct 1, 2026","tag":"DIV","aside":true}),
            json!({"id":"x","text":"R\nbad id\n1.1.1\nOct 1, 2026","tag":"DIV","aside":false}),
        ];
        let rel = parse_rows_on(&rows, "demo", TODAY);
        assert_eq!(rel.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["2", "1"]);
        assert_eq!(rel[0].url, "https://www.curseforge.com/wow/addons/demo/files/2");
        assert_eq!(rel[0].flavors, ["Forever"]);
    }

    #[test]
    fn a_detail_page_gives_the_full_version_list_of_exactly_that_file() {
        let lines: Vec<String> = ["Sidebar", "1.1.1", "File Detail", "Name", "v2", "File ID: 123", "Type:", "R", "Forever", "Supported game versions", "1.60.1", "1.60.0", "1.60.0", "What's new", "Fixed 2.5.1 bug", "9.9.9"].iter().map(|s| s.to_string()).collect();
        let d = parse_detail(&lines, "123").unwrap();
        assert_eq!(d.versions, ["1.60.1", "1.60.0"]);
        assert_eq!((d.channel.as_str(), d.flavors.clone()), ("release", vec!["Forever".to_string()]));
        assert!(parse_detail(&lines, "999").is_none(), "another file's id is not this block");
        let none: Vec<String> = ["File Detail", "File ID: 5", "R"].iter().map(|s| s.to_string()).collect();
        assert!(parse_detail(&none, "5").is_none(), "no versions listed: nothing is guessed");
    }

    #[test]
    fn browser_checks_are_recognised_and_real_pages_are_not() {
        assert!(is_challenge(&json!({"title":"Just a moment...","head":"","rows":[]})));
        assert!(is_challenge(&json!({"title":"x","head":"Verify you are human","rows":[]})));
        assert!(is_challenge(&json!({"title":"x","head":"","challengeFrame":true,"rows":[]})));
        assert!(!is_challenge(&json!({"title":"Just a moment","head":"","rows":[{"id":"1"}]})), "rows mean it is the real page");
        assert!(!is_challenge(&json!({"title":"BigWigs - Files","head":"","projectId":"2382","rows":[]})));
    }

    fn rel(name: &str, channel: &str, versions: &[&str], flavors: &[&str], partial: bool) -> Release {
        Release { id: "1".into(), name: name.into(), channel: channel.into(), versions: versions.iter().map(|s| s.to_string()).collect(), flavors: flavors.iter().map(|s| s.to_string()).collect(), partial, ..Default::default() }
    }
    fn target(game: &str, gv: &str, beta: bool) -> Target {
        Target { game: game.into(), game_version: gv.into(), allow_beta: beta }
    }

    #[test]
    fn a_release_is_judged_by_its_game_versions_and_never_widened() {
        let t = target("forever", "1.60.1", false);
        assert_eq!(judge(&rel("a", "release", &["1.60.1"], &["Forever"], false), &t).0, Fit::Compatible);
        let (f, why) = judge(&rel("a", "release", &["1.60.0"], &[], false), &t);
        assert!(f == Fit::Compatible && why.contains("not your exact patch"));
        assert_eq!(judge(&rel("a", "release", &["12.0.1"], &[], false), &t).0, Fit::Incompatible);
        assert_eq!(judge(&rel("a", "release", &["12.0.1"], &[], true), &t).0, Fit::CantTell, "abbreviated: more versions may be hidden");
        assert_eq!(judge(&rel("a", "release", &[], &[], false), &t).0, Fit::CantTell);
        assert_eq!(judge(&rel("a", "release", &[], &["Forever"], false), &t).0, Fit::Compatible);
        assert_eq!(judge(&rel("a", "release", &[], &["Retail"], false), &t).0, Fit::Incompatible);
        // no game version set: the flavor label decides
        let f = target("forever", "", false);
        assert_eq!(judge(&rel("a", "release", &["1.60.1"], &["Forever"], false), &f).0, Fit::Compatible);
        assert_eq!(judge(&rel("a", "release", &["12.0.1"], &["Retail"], false), &f).0, Fit::Incompatible);
        assert_eq!(judge(&rel("a", "release", &["1.60.1"], &[], false), &f).0, Fit::NeedSettings);
        assert_eq!(judge(&rel("a", "release", &["1.60.1"], &["Forever"], false), &target("custom-game", "", false)).0, Fit::NeedSettings);
        assert!(target("forever", "1", false).version().is_err());
    }

    #[test]
    fn the_newest_compatible_release_on_an_allowed_channel_is_chosen() {
        let list = vec![
            rel("v3-beta", "beta", &["1.60.1"], &["Forever"], false),
            rel("v2.5", "release", &["12.0.1"], &["Retail"], false),
            rel("v2.4", "release", &["1.60.1"], &["Forever"], false),
            rel("v2.3", "release", &["1.60.1"], &["Forever"], false),
        ];
        let c = choose(&list, &target("forever", "", false), &[]);
        assert_eq!(c.release.unwrap().name, "v2.4");
        assert!(c.note.contains("1 of the 4"));
        assert_eq!(choose(&list, &target("forever", "", true), &[]).release.unwrap().name, "v3-beta");
        let none = choose(&list[1..2], &target("forever", "", false), &["Searched: x.".into()]);
        assert!(none.release.is_none() && none.note.contains("None of the 1 newest") && none.note.contains("Searched: x."));
        let only_beta = choose(&list[..1], &target("forever", "", false), &[]);
        assert!(only_beta.release.is_none() && only_beta.note.contains("Allow beta"));
        assert!(choose(&[], &target("forever", "", false), &[]).note.contains("no files"));
        let need = choose(&[rel("x", "release", &["1.60.1"], &[], false)], &target("forever", "", false), &[]);
        assert!(need.release.is_none() && need.note.contains("Set the game version"));
        // an abbreviated newer release that can't be judged is passed over, and said
        let list2 = vec![rel("v9", "release", &["12.0.1"], &[], true), rel("v8", "release", &["1.60.1"], &["Forever"], false)];
        let c = choose(&list2, &target("forever", "1.60.1", false), &[]);
        assert_eq!(c.release.unwrap().name, "v8");
        assert!(c.note.contains("could not be judged"));
    }

    fn ev(s: &str) -> Option<(Vec<u64>, u8, u64, Option<char>)> {
        extract_version(s).map(|v| (v.nums, v.stage, v.stage_n, v.letter))
    }

    #[test]
    fn versions_are_extracted_only_when_unmistakable() {
        assert_eq!(ev("340"), Some((vec![340], 3, 0, None)));
        assert_eq!(ev("v426.3"), Some((vec![426, 3], 3, 0, None)));
        assert_eq!(ev("1.60.1.b8"), Some((vec![1, 60, 1], 1, 8, None)));
        assert_eq!(ev("0.5.2-beta"), Some((vec![0, 5, 2], 1, 0, None)));
        assert_eq!(ev("Plater-v612-Retail"), Some((vec![612], 3, 0, None)));
        assert_eq!(ev("2.1.9b"), Some((vec![2, 1, 9], 3, 0, Some('b'))));
        assert_eq!(ev("ForeverDungeonJournal1.6.2"), Some((vec![1, 6, 2], 3, 0, None)));
        assert_eq!(ev("BigWigs v426.3"), Some((vec![426, 3], 3, 0, None)));
        assert_eq!(ev("1.0.0-rc2"), Some((vec![1, 0, 0], 2, 2, None)));
        assert_eq!(ev("Questie v10.3.0 (1.15.5)"), None, "two numbers: ambiguous");
        assert_eq!(ev("a1b2c3d"), None);
        assert_eq!(ev("340a"), None);
        assert_eq!(ev("no digits"), None);
        assert_eq!(ev("Journal1.6.2x2"), None);
        assert_eq!(ev("1.2.3.x"), Some((vec![1, 2, 3], 3, 0, None)));
    }

    fn cmp(installed: &str, name: &str, gv: &[&str]) -> Rel {
        compare_versions(installed, name, &gv.iter().map(|s| s.to_string()).collect::<Vec<_>>()).0
    }

    #[test]
    fn versions_compare_the_careful_way() {
        use Rel::*;
        assert_eq!(cmp("v426.3", "BigWigs v426.3", &[]), Same);
        assert_eq!(cmp("426.3", "BigWigs v426.3", &[]), Same);
        assert_eq!(cmp("v426.2", "BigWigs v426.3", &[]), Older);
        assert_eq!(cmp("v426.4", "BigWigs v426.3", &[]), Newer);
        assert_eq!(cmp("1.2.9", "v1.2.10", &[]), Older);
        assert_eq!(cmp("2.0", "2.0.0", &[]), Same);
        assert_eq!(cmp("1.0.0", "1.0.1-beta", &[]), Older);
        assert_eq!(cmp("1.0.1", "1.0.1-beta", &[]), Newer, "a final release is newer than its own beta");
        assert_eq!(cmp("1.0.0-beta", "1.0.0", &[]), Older);
        // the early version of a version number never reads as a later one
        assert_eq!(cmp("1.6.2.1.0", "DungeonJournal 6.2", &[]), Unknown, "different numbering");
        assert_eq!(cmp("6.2", "DungeonJournal1.6.2", &[]), Newer);
        // a name that only states the game version says nothing about the addon
        assert_eq!(cmp("1.0", "Classic 1.15.5", &["1.15.5"]), Unknown);
        // a letter after the number is not guessed against its own number
        assert_eq!(cmp("2.1.9", "2.1.9b", &[]), Unknown);
        assert_eq!(cmp("2.1.8", "2.1.9b", &[]), Older);
        assert_eq!(cmp("2.2.0", "2.1.9b", &[]), Newer);
        assert_eq!(cmp("abc", "v2", &[]), Unknown);
        assert_eq!(cmp("", "v2", &[]), Unknown);
        assert_eq!(cmp("12.9.0-Forever", "v12.9.0", &[]), Same);
        assert_eq!(cmp("1.5", "v1.5.zip", &[]), Same);
        // installed 1.6 must not be found inside 11.6.2
        assert_eq!(cmp("1.6", "Thing 11.6.2", &[]), Older);
    }

    #[test]
    fn addresses_are_built_from_the_sites_own_filter_names() {
        let u = list_url(SITE, "bigwigs", 2, Some("1.60.1"), Some(88568), false);
        assert_eq!(u, "https://www.curseforge.com/wow/addons/bigwigs/files/all?page=2&pageSize=50&version=1.60.1&gameVersionTypeId=88568&showAlphaFiles=hide");
        assert!(valid_slug("gearquest-forever") && !valid_slug("a/b") && !valid_slug("") && !valid_slug("-x") && !valid_slug("a b"));
        assert_eq!(slug_of_path("/wow/addons/bigwigs/files"), Some("bigwigs".into()));
        let links: Vec<serde_json::Value> = serde_json::from_str(r#"[
            {"href":"https://www.curseforge.com/wow/addons/a/download/7?x=1","path":"/wow/addons/a/download/8","text":"Download"},
            {"href":"https://www.curseforge.com/wow/addons/a/download/9","path":"/wow/addons/a/download/9","text":"Download"},
            {"href":"https://www.curseforge.com/wow/addons/other/download/9","path":"/wow/addons/other/download/9","text":"Download"}]"#).unwrap();
        assert_eq!(pick_download_link(&links, "a", "9").as_deref(), Some("https://www.curseforge.com/wow/addons/a/download/9"));
        assert_eq!(pick_download_link(&links, "a", "7"), None, "only a link whose own path names this file counts");
        assert_eq!(pick_download_link(&links, "b", "9"), None);
        assert_eq!(pick_download_link(&[], "a", "9"), None);
        assert_eq!(slug_of_path("/wow/addons/"), None);
        assert_eq!(parse_file_url("https://www.curseforge.com/wow/addons/whats-training/files/9700946"), Some(("whats-training".into(), "9700946".into())));
        for bad in ["https://evil.example/wow/addons/a/files/1", "https://www.curseforge.com/wow/addons/a/files/1/extra", "https://www.curseforge.com/wow/addons/a/files/x1", "https://www.curseforge.com/wow/addons/a/download/1", "https://www.curseforge.com/wow/addons/../files/1"] {
            assert_eq!(parse_file_url(bad), None, "{bad}");
        }
        assert_eq!(slug_of_path("/other"), None);
        assert_eq!(type_id("forever"), Some(88568));
        assert_eq!(flavor_id("Forever"), Some("forever"));
        assert_eq!(flavor_id("Mainline"), Some("retail"));
    }
}
