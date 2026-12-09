//! Finding World of Warcraft installations and reading what the launcher says about them (new in 0.17.0).
//!
//! Read-only: existence checks and two small launcher files, nothing is written, run or searched for
//! on whole drives. It only runs when you ask (**Find installations…**), and the app never picks a
//! folder by itself: you choose which one is used for which game.
//!
//! Where it looks: the Blizzard / Windows installation records in the registry, and a few usual
//! places on each drive (`World of Warcraft`, `BattleNet\World of Warcraft`, `Program Files`,
//! `Program Files (x86)`, `Games`). In a WoW folder every `_something_` game folder is listed.
//!
//! What it reads: `.flavor.info` in the game folder names the product installed there, and `.build.info`
//! in the WoW folder lists each product's version (`1.60.1.61234` = version 1.60.1, build 61234).
//! The edition is filled in only for products that name one for certain (`wow` = Retail, `wow_classic_era`
//! = Classic Era, `wowf` = Forever); a beta or PTR client, or any other product, is never guessed: you
//! choose. A version is never worked out from an interface number.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ClientInfo {
    /// The game folder (for example `...\World of Warcraft\_forever_`).
    pub game_dir: String,
    /// The launcher's product code from `.flavor.info`.
    pub product: Option<String>,
    pub version: Option<String>,
    pub build: Option<String>,
    /// "", "beta" or "ptr".
    pub channel: String,
    /// A game id from `settings::GAMES`, only when the product names it for certain.
    pub edition: Option<String>,
    /// Why something is not known, in words ("" when everything was read).
    pub note: String,
}

/// An installation found on this PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub root: String,
    pub game_dir: String,
    /// The game folder's own name (`_retail_`).
    pub folder_name: String,
    pub addons: String,
    pub addons_exists: bool,
    pub client: ClientInfo,
    /// "registry" or "usual place".
    pub source: String,
}

/// The first non-empty, non-header line of `.flavor.info` (`Product Flavor!STRING:0` then the product).
pub fn parse_flavor_info(text: &str) -> Option<String> {
    text.lines().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.contains('!')).map(|l| l.to_string()).next()
}

/// (version, build) of `product` from the text of `.build.info` (pipe-separated, header names end in `!TYPE:n`).
pub fn parse_build_info(text: &str, product: &str) -> Option<(String, String)> {
    let mut lines = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty());
    let header: Vec<String> = lines.next()?.split('|').map(|h| h.split('!').next().unwrap_or("").to_ascii_lowercase()).collect();
    let (vi, pi) = (header.iter().position(|h| h == "version")?, header.iter().position(|h| h == "product")?);
    for row in lines {
        let cols: Vec<&str> = row.split('|').collect();
        if cols.get(pi).is_some_and(|p| p.eq_ignore_ascii_case(product)) {
            let full = cols.get(vi)?.trim();
            return match full.rsplit_once('.') {
                Some((v, b)) if v.matches('.').count() >= 2 && b.chars().all(|c| c.is_ascii_digit()) && !b.is_empty() => Some((v.to_string(), b.to_string())),
                _ if !full.is_empty() => Some((full.to_string(), String::new())),
                _ => None,
            };
        }
    }
    None
}

/// The edition a product code names for certain.
pub fn edition_of(product: &str) -> Option<&'static str> {
    match product.to_ascii_lowercase().as_str() {
        "wow" => Some("retail"),
        "wow_classic_era" => Some("classic-era"),
        "wowf" => Some("forever"),
        _ => None,
    }
}

fn channel_of(product: &str) -> &'static str {
    let p = product.to_ascii_lowercase();
    if p.contains("beta") {
        "beta"
    } else if p.contains("ptr") {
        "ptr"
    } else {
        ""
    }
}

/// What the launcher's files say about the game folder `game_dir` (its parent holds `.build.info`).
pub fn client_info_of_game_dir(game_dir: &Path) -> ClientInfo {
    let mut c = ClientInfo { game_dir: game_dir.to_string_lossy().into_owned(), ..Default::default() };
    let product = fs::read_to_string(game_dir.join(".flavor.info")).ok().and_then(|t| parse_flavor_info(&t));
    let Some(product) = product else {
        c.note = "The game folder has no readable .flavor.info, so the product is not known.".into();
        return c;
    };
    c.channel = channel_of(&product).to_string();
    c.edition = edition_of(&product).map(|e| e.to_string());
    let build = game_dir.parent().and_then(|r| fs::read_to_string(r.join(".build.info")).ok());
    match build.as_deref().and_then(|t| parse_build_info(t, &product)) {
        Some((v, b)) => {
            c.version = Some(v);
            c.build = (!b.is_empty()).then_some(b);
        }
        None => c.note = "The version is not known (.build.info missing or without this product).".into(),
    }
    c.product = Some(product);
    c
}

/// The client behind an AddOns folder shaped `<game folder>\Interface\AddOns`, if it is shaped like that.
pub fn client_info(addons: &Path) -> Option<ClientInfo> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
    if name(addons)? != "addons" {
        return None;
    }
    let interface = addons.parent()?;
    if name(interface)? != "interface" {
        return None;
    }
    let game_dir = interface.parent()?;
    game_dir.is_dir().then(|| client_info_of_game_dir(game_dir))
}

/// Every `_something_` game folder in a WoW folder.
pub fn scan_root(root: &Path, source: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let Ok(list) = fs::read_dir(root) else { return out };
    for e in list.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.len() > 2 && name.starts_with('_') && name.ends_with('_')) || !e.path().is_dir() {
            continue;
        }
        let addons = e.path().join("Interface").join("AddOns");
        out.push(Found {
            root: root.to_string_lossy().into_owned(),
            game_dir: e.path().to_string_lossy().into_owned(),
            folder_name: name,
            addons: addons.to_string_lossy().into_owned(),
            addons_exists: addons.is_dir(),
            client: client_info_of_game_dir(&e.path()),
            source: source.to_string(),
        });
    }
    out.sort_by(|a, b| a.game_dir.to_lowercase().cmp(&b.game_dir.to_lowercase()));
    out
}

fn same(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    n(a) == n(b)
}

#[cfg(windows)]
fn registry_roots() -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    let keys = [
        (r"HKLM\SOFTWARE\WOW6432Node\Blizzard Entertainment\World of Warcraft", "InstallPath"),
        (r"HKLM\SOFTWARE\Blizzard Entertainment\World of Warcraft", "InstallPath"),
        (r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\World of Warcraft", "InstallLocation"),
        (r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\World of Warcraft", "InstallLocation"),
        (r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\World of Warcraft", "InstallLocation"),
    ];
    let mut out = Vec::new();
    for (key, value) in keys {
        let mut cmd = std::process::Command::new("reg");
        cmd.args(["query", key, "/v", value]).creation_flags(0x0800_0000);
        let Ok(o) = cmd.output() else { continue };
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            if let Some((_, v)) = line.split_once("REG_SZ") {
                let p = PathBuf::from(v.trim().trim_matches('"'));
                // the record may name the game folder (`..\_retail_\`) or the WoW folder itself
                let root = if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('_')) { p.parent().map(|x| x.to_path_buf()).unwrap_or(p) } else { p };
                if root.is_dir() {
                    out.push(root);
                }
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn registry_roots() -> Vec<PathBuf> {
    Vec::new()
}

/// Usual places on each drive (existence checks only; no drive is searched).
fn usual_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        for d in b'C'..=b'Z' {
            let drive = format!("{}:\\", d as char);
            for sub in ["World of Warcraft", r"BattleNet\World of Warcraft", r"Program Files\World of Warcraft", r"Program Files (x86)\World of Warcraft", r"Games\World of Warcraft"] {
                let p = PathBuf::from(&drive).join(sub);
                if p.is_dir() {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Everything found, from the registry first, then the usual places, each WoW folder listed once.
pub fn find_installations() -> Vec<Found> {
    let mut roots: Vec<(PathBuf, &str)> = Vec::new();
    for (list, src) in [(registry_roots(), "registry"), (usual_roots(), "usual place")] {
        for r in list {
            if !roots.iter().any(|(x, _)| same(x, &r)) {
                roots.push((r, src));
            }
        }
    }
    roots.iter().flat_map(|(r, s)| scan_root(r, s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    const BUILD: &str = "Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|Version!STRING:0|Product!STRING:0|Tags!STRING:0\n\
        us|1|abc|1.60.1.61234|wowf|Windows x86_64 enUS\n\
        us|1|def|12.0.1.65000|wow|Windows x86_64 enUS\n\
        us|1|ghi|5.5.0|wow_classic_beta|Windows";

    #[test]
    fn reads_the_product_and_the_version_the_launcher_names() {
        assert_eq!(parse_flavor_info("Product Flavor!STRING:0\nwowf\n").as_deref(), Some("wowf"));
        assert_eq!(parse_flavor_info("\r\nwow_classic_era\r\n").as_deref(), Some("wow_classic_era"));
        assert_eq!(parse_flavor_info("Product Flavor!STRING:0\n"), None);
        assert_eq!(parse_build_info(BUILD, "wowf"), Some(("1.60.1".into(), "61234".into())));
        assert_eq!(parse_build_info(BUILD, "WOW"), Some(("12.0.1".into(), "65000".into())));
        assert_eq!(parse_build_info(BUILD, "wow_classic_beta"), Some(("5.5.0".into(), String::new())));
        assert_eq!(parse_build_info(BUILD, "wow_classic_ptr"), None);
        assert_eq!(parse_build_info("garbage", "wow"), None);
        assert_eq!(edition_of("wowf"), Some("forever"));
        assert_eq!(edition_of("wow"), Some("retail"));
        assert_eq!(edition_of("wow_classic_beta"), None, "a beta client can hold any edition: never guessed");
        assert_eq!(edition_of("wow_classic"), None);
        assert_eq!((channel_of("wow_classic_beta"), channel_of("wowt_ptr"), channel_of("wow")), ("beta", "ptr", ""));
    }

    #[test]
    fn lists_game_folders_with_their_clients_and_never_guesses_from_folder_names() {
        let t = TempDir::new("detect-root");
        t.write(".build.info", BUILD);
        t.write("_forever_/.flavor.info", "Product Flavor!STRING:0\nwowf\n");
        t.write("_forever_/Interface/AddOns/Some/Some.toc", "x");
        t.write("_retail_/.flavor.info", "Product Flavor!STRING:0\nwow\n");
        t.write("_classic_beta_/.flavor.info", "Product Flavor!STRING:0\nwow_classic_beta\n");
        t.write("_classic_era_/Notes.txt", "no flavor file");
        t.write("Data/x", "not a game folder");
        let found = scan_root(&t.0, "usual place");
        let names: Vec<&str> = found.iter().map(|f| f.folder_name.as_str()).collect();
        assert_eq!(names, vec!["_classic_beta_", "_classic_era_", "_forever_", "_retail_"]);
        let by = |n: &str| found.iter().find(|f| f.folder_name == n).unwrap();
        let f = by("_forever_");
        assert!(f.addons_exists && f.addons.ends_with("AddOns"));
        assert_eq!((f.client.version.as_deref(), f.client.build.as_deref(), f.client.edition.as_deref()), (Some("1.60.1"), Some("61234"), Some("forever")));
        assert!(!by("_retail_").addons_exists);
        assert_eq!(by("_retail_").client.edition.as_deref(), Some("retail"));
        let b = by("_classic_beta_");
        assert_eq!((b.client.channel.as_str(), b.client.edition.clone(), b.client.version.as_deref()), ("beta", None, Some("5.5.0")));
        // "_classic_era_" looks like Classic Era but nothing in the launcher files says so
        let e = by("_classic_era_");
        assert_eq!((e.client.product.clone(), e.client.edition.clone()), (None, None));
        assert!(e.client.note.contains("no readable .flavor.info"));
    }

    #[test]
    fn the_client_of_an_addons_folder_is_read_only_when_it_has_the_usual_shape() {
        let t = TempDir::new("detect-addons");
        t.write(".build.info", BUILD);
        t.write("_forever_/.flavor.info", "Product Flavor!STRING:0\nwowf\n");
        t.write("_forever_/Interface/AddOns/a.txt", "x");
        let c = client_info(&t.0.join("_forever_").join("Interface").join("AddOns")).unwrap();
        assert_eq!((c.version.as_deref(), c.channel.as_str()), (Some("1.60.1"), ""));
        assert!(client_info(&t.0.join("_forever_").join("Interface")).is_none());
        assert!(client_info(&t.0.join("Somewhere").join("AddOns")).is_none());
        assert!(client_info(Path::new("D:/definitely/not/here/Interface/AddOns")).is_none());
    }
}
