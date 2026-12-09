//! What the app remembers between launches: a profile per game install (its AddOns folder, flavor
//! order, game version and whether beta releases are allowed), which profile is selected,
//! where backups are kept, and the folder of addon ZIPs.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Used on first launch for the Forever profile, or when the settings file is unusable.
pub const DEFAULT_ADDONS_PATH: &str = r"D:\BattleNet\World of Warcraft\_forever_\Interface\AddOns";

/// One kind of game install the app knows about.
pub struct Game {
    pub id: &'static str,
    pub name: &'static str,
    /// Which button it lives under: "retail", "forever" or "classic" (the Classic menu).
    pub group: &'static str,
    /// The .toc file name suffixes the game itself looks for, most specific first
    /// (`Name_Suffix.toc`), before falling back to the plain `Name.toc`. The family suffix
    /// (`Mainline` for the retail line, `Classic` for the Classic line) comes after the
    /// game's own, as in Blizzard's lookup order. Source: warcraft.wiki.gg "TOC format".
    pub flavors: &'static [&'static str],
    pub note: &'static str,
}

/// Every game kind, in the order they are shown. Each one always has a profile.
/// Flavors are a setting you can change; they are never detected, and the folder name is never
/// used to work out which game an install is for.
pub const GAMES: &[Game] = &[
    Game { id: "retail", name: "Retail", group: "retail", flavors: &["Standard", "Mainline"], note: "The current retail game" },
    Game { id: "forever", name: "Forever", group: "forever", flavors: &["Forever", "Camelot", "Mainline"], note: "Camelot is an older name for Forever" },
    Game { id: "classic-era", name: "Classic Era", group: "classic", flavors: &["Vanilla", "Classic"], note: "Before the expansions" },
    Game { id: "classic-tbc", name: "Burning Crusade", group: "classic", flavors: &["TBC", "Classic"], note: "Includes Classic Anniversary" },
    Game { id: "classic-wrath", name: "Wrath of the Lich King", group: "classic", flavors: &["Wrath", "Classic"], note: "Includes Titan Reforged" },
    Game { id: "classic-cata", name: "Cataclysm", group: "classic", flavors: &["Cata", "Classic"], note: "Cataclysm Classic" },
    Game { id: "classic-mists", name: "Mists of Pandaria", group: "classic", flavors: &["Mists", "Classic"], note: "Mists of Pandaria Classic" },
];

pub fn game(id: &str) -> Option<&'static Game> {
    GAMES.iter().find(|g| g.id == id)
}

/// The games as the page needs them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameInfo {
    pub id: String,
    pub name: String,
    pub group: String,
    pub flavors: Vec<String>,
    pub note: String,
}

pub fn catalog() -> Vec<GameInfo> {
    GAMES
        .iter()
        .map(|g| GameInfo {
            id: g.id.to_string(),
            name: g.name.to_string(),
            group: g.group.to_string(),
            flavors: g.flavors.iter().map(|f| f.to_string()).collect(),
            note: g.note.to_string(),
        })
        .collect()
}

const MAX_NAME: usize = 32;
const MAX_VERSION: usize = 32;

/// One game: where its addons are and how to read them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Short stable name used in the settings file (the game's id for the built-in ones, or one
    /// made from a custom profile's name).
    pub id: String,
    pub name: String,
    /// Which kind of game this is (an id from `GAMES`). Decides the icon and the default flavors.
    pub game: String,
    /// The AddOns folder. Empty until you choose one.
    pub folder: String,
    pub flavors: Vec<String>,
    /// The game version you play, free text (for example 11.1.5). Empty means not set. Used by
    /// update checking later; scanning doesn't use it.
    pub game_version: String,
    /// Whether beta-channel addon releases may be offered. Used by update checking later.
    pub allow_beta: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Profile { id: String::new(), name: String::new(), game: String::new(), folder: String::new(), flavors: Vec::new(), game_version: String::new(), allow_beta: false }
    }
}

impl Profile {
    /// The profile a game starts with.
    pub fn builtin(id: &str) -> Option<Profile> {
        game(id).map(|g| Profile {
            id: g.id.to_string(),
            name: g.name.to_string(),
            game: g.id.to_string(),
            folder: if g.id == "forever" { DEFAULT_ADDONS_PATH.to_string() } else { String::new() },
            flavors: g.flavors.iter().map(|f| f.to_string()).collect(),
            game_version: String::new(),
            allow_beta: false,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The id of the selected profile.
    pub active: String,
    pub profiles: Vec<Profile>,
    /// Where backups are kept. Empty means the app's own default location.
    pub backup_folder: String,
    /// A folder holding the addon ZIPs you installed from. Their folder lists tell the app which
    /// addon folders belong together. Empty means no grouping.
    pub zip_folder: String,
    /// Whether the app may go online when you ask it to (for now: checking a GitHub repository).
    /// Nothing goes online by itself; scanning never does.
    pub allow_internet: bool,
    /// The browser program used to read CurseForge pages (brave.exe, msedge.exe, chrome.exe).
    /// Empty means "find Brave, Edge or Chrome automatically".
    pub browser_path: String,
    /// Check for updates once when the app starts (off unless you switch it on: it starts the
    /// app's own browser for CurseForge addons).
    pub check_on_start: bool,
    /// Use a GitHub source for a CurseForge addon when the public index ties one to it and it works (see `discovery`).
    /// Off by default: CurseForge stays the source unless you switch this on or pin a source yourself.
    pub auto_github: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            active: "forever".to_string(),
            profiles: GAMES.iter().filter_map(|g| Profile::builtin(g.id)).collect(),
            backup_folder: String::new(),
            zip_folder: String::new(),
            allow_internet: true,
            browser_path: String::new(),
            check_on_start: false,
            auto_github: false,
        }
    }
}

impl Settings {
    /// The selected profile (the first one if the id is somehow unknown).
    pub fn active_profile(&self) -> &Profile {
        self.profiles.iter().find(|p| p.id == self.active).unwrap_or(&self.profiles[0])
    }
}

/// What `load` found, plus a message when the saved file couldn't be used. The app shows
/// that message instead of silently falling back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub warning: Option<String>,
    /// The kinds of game the page offers.
    pub games: Vec<GameInfo>,
}

/// Turn "Forever, Camelot" into ["Forever", "Camelot"]. Names are letters and digits only,
/// because they become part of a file name. Repeats (ignoring case) are dropped.
pub fn parse_flavors(list: &str) -> Result<Vec<String>, String> {
    let names: Vec<String> = list
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    clean_flavors(names)
}

fn clean_flavors(names: Vec<String>) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        if !name.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(format!(
                "Flavor names can only contain letters and digits, but got \"{name}\". Separate several with commas."
            ));
        }
        if !out.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
            out.push(name);
        }
    }
    if out.is_empty() {
        return Err("Enter at least one flavor name, for example: Forever, Camelot".to_string());
    }
    Ok(out)
}

fn tidy_path(s: &str) -> String {
    s.trim().trim_matches('"').trim().to_string()
}

/// "My Server" -> "my-server".
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "game".to_string() } else { out }
}

fn clean_profile(p: Profile) -> Result<Profile, String> {
    let builtin = Profile::builtin(&p.id);
    let (name, game_id) = match &builtin {
        Some(b) => (b.name.clone(), b.game.clone()), // the built-in games keep their names
        None => {
            let g = p.game.trim().to_string();
            if game(&g).is_none() {
                return Err("Choose which game this profile is for.".to_string());
            }
            (p.name.trim().to_string(), g)
        }
    };
    if name.is_empty() {
        return Err("Give the profile a name.".to_string());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Profile names can be at most {MAX_NAME} characters."));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("Profile names can't contain control characters.".to_string());
    }
    let game_version = p.game_version.trim().to_string();
    if game_version.chars().count() > MAX_VERSION || game_version.chars().any(|c| c.is_control()) {
        return Err(format!("The game version can be at most {MAX_VERSION} characters (for example 11.1.5)."));
    }
    let flavors = clean_flavors(p.flavors).map_err(|e| format!("{name}: {e}"))?;
    Ok(Profile { id: p.id, name, game: game_id, folder: tidy_path(&p.folder), flavors, game_version, allow_beta: p.allow_beta })
}

/// Check and tidy settings from the page before saving or using them. The three games are always
/// there (missing ones are added), custom profiles get an id made from their name, and the
/// selected profile is always one that exists.
pub fn normalize(settings: Settings) -> Result<Settings, String> {
    let mut given = settings.profiles;
    let mut profiles: Vec<Profile> = Vec::new();

    for g in GAMES {
        let found = given.iter().position(|p| p.id == g.id);
        let p = match found {
            Some(i) => given.remove(i),
            None => Profile::builtin(g.id).unwrap(),
        };
        profiles.push(clean_profile(p)?);
    }

    for mut p in given {
        let mut id = if p.id.trim().is_empty() { slug(&p.name) } else { slug(&p.id) };
        let base = id.clone();
        let mut n = 2;
        while profiles.iter().any(|q| q.id == id) || GAMES.iter().any(|g| g.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        p.id = id;
        let p = clean_profile(p)?;
        if profiles.iter().any(|q| q.name.eq_ignore_ascii_case(&p.name)) {
            return Err(format!("A profile named \"{}\" already exists.", p.name));
        }
        profiles.push(p);
    }

    let active = if profiles.iter().any(|p| p.id == settings.active) { settings.active } else { "forever".to_string() };
    let browser_path = tidy_path(&settings.browser_path);
    Ok(Settings { active, profiles, backup_folder: tidy_path(&settings.backup_folder), zip_folder: tidy_path(&settings.zip_folder), allow_internet: settings.allow_internet, browser_path, check_on_start: settings.check_on_start, auto_github: settings.auto_github })
}

fn folder_key(s: &str) -> String {
    s.trim().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// One AddOns folder belongs to one profile (so its sources, groups and results are never mixed up).
/// Only a folder that was changed in this save is checked, so a file saved by an older version that
/// already shares a folder never blocks unrelated changes.
pub fn check_unique_folders(new: &Settings, old: &Settings) -> Result<(), String> {
    for (i, a) in new.profiles.iter().enumerate() {
        let ka = folder_key(&a.folder);
        if ka.is_empty() {
            continue;
        }
        for b in new.profiles.iter().skip(i + 1) {
            if folder_key(&b.folder) != ka {
                continue;
            }
            let changed = |p: &Profile| old.profiles.iter().find(|o| o.id == p.id).map(|o| folder_key(&o.folder)) != Some(folder_key(&p.folder));
            if changed(a) || changed(b) {
                return Err(format!("The AddOns folder {} is already used by the profile \"{}\". One folder belongs to one profile, so each keeps its own sources and results.", a.folder, if changed(a) { &b.name } else { &a.name }));
            }
        }
    }
    Ok(())
}

/// Settings files from before profiles had one AddOns folder and one flavor list. They move into
/// the Forever profile, which is what those defaults were for.
#[derive(Deserialize)]
struct Legacy {
    folder: Option<String>,
    flavors: Option<Vec<String>>,
    #[serde(default)]
    backup_folder: String,
    #[serde(default)]
    zip_folder: String,
}

fn from_text(text: &str) -> Result<Settings, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if value.get("profiles").is_some() {
        return normalize(serde_json::from_value::<Settings>(value).map_err(|e| e.to_string())?);
    }
    let old: Legacy = serde_json::from_value(value).map_err(|e| e.to_string())?;
    let mut s = Settings::default();
    if let Some(p) = s.profiles.iter_mut().find(|p| p.id == "forever") {
        if let Some(folder) = old.folder {
            p.folder = folder;
        }
        if let Some(flavors) = old.flavors {
            p.flavors = flavors;
        }
    }
    s.backup_folder = old.backup_folder;
    s.zip_folder = old.zip_folder;
    normalize(s)
}

/// Read the settings file. A missing file is normal (first launch). A file that exists but
/// can't be used gives the defaults plus a warning.
pub fn load(path: &Path) -> LoadedSettings {
    let defaults = Settings::default;

    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LoadedSettings { settings: defaults(), warning: None, games: catalog() };
        }
        Err(e) => {
            return LoadedSettings {
                settings: defaults(),
                warning: Some(format!("Couldn't read your saved settings ({e}). Using the defaults.")),
                games: catalog(),
            };
        }
    };

    match from_text(&text) {
        Ok(settings) => LoadedSettings { settings, warning: None, games: catalog() },
        Err(e) => LoadedSettings {
            settings: defaults(),
            warning: Some(format!("Your saved settings couldn't be used ({e}). Using the defaults.")),
            games: catalog(),
        },
    }
}

/// Write the settings file. Writes a temporary file first and then swaps it in, so a crash
/// can't leave a half-written file.
pub fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("Couldn't write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Couldn't save {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn profile<'a>(s: &'a Settings, id: &str) -> &'a Profile {
        s.profiles.iter().find(|p| p.id == id).unwrap()
    }

    #[test]
    fn parses_flavor_lists() {
        assert_eq!(parse_flavors("Forever,Camelot").unwrap(), vec!["Forever", "Camelot"]);
        assert_eq!(parse_flavors(" Forever , Camelot ,").unwrap(), vec!["Forever", "Camelot"]);
        assert_eq!(parse_flavors("Mists").unwrap(), vec!["Mists"]);
        // Repeats are dropped, ignoring case; the first spelling is kept.
        assert_eq!(parse_flavors("Forever, forever, Camelot").unwrap(), vec!["Forever", "Camelot"]);
    }

    #[test]
    fn rejects_empty_or_odd_flavor_lists() {
        assert!(parse_flavors("").is_err());
        assert!(parse_flavors(" , ").is_err());
        assert!(parse_flavors("Forever;Camelot").is_err());
        assert!(parse_flavors("../Forever").is_err());
    }

    #[test]
    fn defaults_have_every_game_and_are_valid() {
        let d = Settings::default();
        assert_eq!(normalize(d.clone()).unwrap(), d);
        assert_eq!(
            d.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["Retail", "Forever", "Classic Era", "Burning Crusade", "Wrath of the Lich King", "Cataclysm", "Mists of Pandaria"]
        );
        assert_eq!(d.active, "forever");
        assert_eq!(d.active_profile().folder, DEFAULT_ADDONS_PATH);
        assert_eq!(d.active_profile().flavors, vec!["Forever", "Camelot", "Mainline"]);
        for p in &d.profiles {
            assert_eq!(p.id, p.game);
            if p.id != "forever" {
                assert_eq!(p.folder, "", "no folder is guessed for {}", p.id);
            }
        }
    }

    #[test]
    fn each_game_looks_for_its_own_toc_suffix_before_the_family_one() {
        let flavors = |id: &str| Profile::builtin(id).unwrap().flavors;
        assert_eq!(flavors("retail"), vec!["Standard", "Mainline"]);
        assert_eq!(flavors("classic-era"), vec!["Vanilla", "Classic"]);
        assert_eq!(flavors("classic-tbc"), vec!["TBC", "Classic"]);
        assert_eq!(flavors("classic-wrath"), vec!["Wrath", "Classic"]);
        assert_eq!(flavors("classic-cata"), vec!["Cata", "Classic"]);
        assert_eq!(flavors("classic-mists"), vec!["Mists", "Classic"]);
        let c = catalog();
        assert_eq!(c.iter().filter(|g| g.group == "classic").count(), 5, "the Classic menu has five versions");
        assert_eq!(c.iter().filter(|g| g.group != "classic").map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["retail", "forever"]);
        // Every default passes the same check as anything typed in.
        for g in &c {
            assert!(clean_flavors(g.flavors.clone()).is_ok(), "{}", g.id);
        }
    }

    #[test]
    fn normalize_tidies_each_profile() {
        let mut s = Settings::default();
        let f = s.profiles.iter_mut().find(|p| p.id == "forever").unwrap();
        f.folder = "  \"D:\\Games\\AddOns\"  ".to_string();
        f.flavors = vec![" Forever ".to_string()];
        f.game_version = "  11.1.5 ".to_string();
        s.backup_folder = "  \"E:\\Backups\"  ".to_string();
        s.zip_folder = " \"E:\\Zips\" ".to_string();
        let s = normalize(s).unwrap();
        let f = profile(&s, "forever");
        assert_eq!(f.folder, "D:\\Games\\AddOns");
        assert_eq!(f.flavors, vec!["Forever"]);
        assert_eq!(f.game_version, "11.1.5");
        assert_eq!(s.backup_folder, "E:\\Backups");
        assert_eq!(s.zip_folder, "E:\\Zips");
    }

    #[test]
    fn missing_built_in_games_come_back_and_keep_their_names() {
        let s = normalize(Settings {
            active: "retail".to_string(),
            profiles: vec![Profile { id: "retail".to_string(), name: "Hacked".to_string(), flavors: vec!["Mainline".to_string()], ..Profile::default() }],
            ..Settings::default()
        })
        .unwrap();
        assert_eq!(s.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["retail", "forever", "classic-era", "classic-tbc", "classic-wrath", "classic-cata", "classic-mists"]);
        assert_eq!(profile(&s, "retail").name, "Retail");
        assert_eq!(s.active, "retail");
    }

    #[test]
    fn custom_profiles_get_ids_and_must_be_distinct() {
        let mut s = Settings::default();
        s.profiles.push(Profile { name: "Test Server".to_string(), game: "retail".to_string(), folder: "E:\\PTR\\AddOns".to_string(), flavors: vec!["Mainline".to_string()], ..Profile::default() });
        s.profiles.push(Profile { name: "test server".to_string(), game: "classic-era".to_string(), flavors: vec!["Vanilla".to_string()], ..Profile::default() });
        let e = normalize(s.clone()).unwrap_err();
        assert!(e.contains("already exists"), "{e}");

        s.profiles.pop();
        let n = normalize(s).unwrap();
        assert_eq!(n.profiles.len(), 8);
        assert_eq!(n.profiles[7].id, "test-server");
        assert_eq!(n.profiles[7].name, "Test Server");
        assert_eq!(n.profiles[7].game, "retail", "a custom profile keeps the game kind it was made for");
        // Normalizing again changes nothing (ids are stable).
        assert_eq!(normalize(n.clone()).unwrap(), n);

        // A custom profile can't take a built-in game's name or id.
        let mut t = Settings::default();
        t.profiles.push(Profile { name: "Retail".to_string(), game: "retail".to_string(), flavors: vec!["Mainline".to_string()], ..Profile::default() });
        assert!(normalize(t).unwrap_err().contains("already exists"));
    }

    #[test]
    fn bad_profile_values_are_refused_in_plain_words() {
        let mut s = Settings::default();
        s.profiles[1].flavors = vec!["../Forever".to_string()];
        let e = normalize(s).unwrap_err();
        assert!(e.starts_with("Forever:") && e.contains("letters and digits"), "{e}");

        let mut s = Settings::default();
        s.profiles[0].game_version = "x".repeat(40);
        assert!(normalize(s).unwrap_err().contains("at most 32"));

        let mut s = Settings::default();
        s.profiles.push(Profile { name: " ".to_string(), game: "retail".to_string(), flavors: vec!["Mainline".to_string()], ..Profile::default() });
        assert!(normalize(s).unwrap_err().contains("Give the profile a name"));

        // A custom profile has to say which game it is for, and only known games are accepted.
        for game in ["", "diablo"] {
            let mut s = Settings::default();
            s.profiles.push(Profile { name: "Mine".to_string(), game: game.to_string(), flavors: vec!["Mainline".to_string()], ..Profile::default() });
            assert!(normalize(s).unwrap_err().contains("Choose which game"), "{game:?}");
        }
    }

    #[test]
    fn an_unknown_active_profile_falls_back() {
        let mut s = Settings::default();
        s.active = "nope".to_string();
        assert_eq!(normalize(s).unwrap().active, "forever");
    }

    #[test]
    fn save_then_load_round_trips() {
        let tmp = TempDir::new("settings-roundtrip");
        let path = tmp.0.join("nested").join("settings.json");
        let mut wanted = Settings::default();
        wanted.active = "classic-era".to_string();
        wanted.profiles[2].folder = r"E:\WoW\_classic_era_\Interface\AddOns".to_string();
        wanted.profiles[2].allow_beta = true;
        wanted.profiles[2].game_version = "1.15.7".to_string();
        wanted.backup_folder = r"E:\WoW Backups".to_string();
        wanted.zip_folder = r"E:\Addon Zips".to_string();
        save(&path, &wanted).unwrap();
        // Saving again over an existing file works (this is the rename-over case).
        save(&path, &wanted).unwrap();

        let loaded = load(&path);
        assert_eq!(loaded.settings, wanted);
        assert_eq!(loaded.warning, None);
        assert!(!path.with_extension("json.tmp").exists(), "temporary file should be gone");
    }

    #[test]
    fn old_settings_move_into_the_forever_profile() {
        let tmp = TempDir::new("settings-legacy");
        tmp.write("s.json", r#"{"folder":"D:\\Other\\AddOns","flavors":["Camelot","Forever"],"backup_folder":"E:\\B","zip_folder":"E:\\Z"}"#);
        let loaded = load(&tmp.0.join("s.json"));
        assert_eq!(loaded.warning, None);
        let s = loaded.settings;
        assert_eq!(s.active, "forever");
        assert_eq!(profile(&s, "forever").folder, "D:\\Other\\AddOns");
        assert_eq!(profile(&s, "forever").flavors, vec!["Camelot", "Forever"]);
        assert_eq!(s.backup_folder, "E:\\B");
        assert_eq!(s.zip_folder, "E:\\Z");
        assert_eq!(profile(&s, "retail").folder, "");

        // The oldest files only had a folder.
        tmp.write("only.json", r#"{"folder":"D:\\Only\\Folder"}"#);
        let s = load(&tmp.0.join("only.json")).settings;
        assert_eq!(profile(&s, "forever").folder, "D:\\Only\\Folder");
        assert_eq!(profile(&s, "forever").flavors, vec!["Forever", "Camelot", "Mainline"]);
    }

    #[test]
    fn missing_file_is_first_launch_not_a_problem() {
        let tmp = TempDir::new("settings-missing");
        let loaded = load(&tmp.0.join("settings.json"));
        assert_eq!(loaded.settings, Settings::default());
        assert_eq!(loaded.warning, None);
    }

    #[test]
    fn unusable_file_gives_defaults_and_a_warning() {
        let tmp = TempDir::new("settings-bad");
        tmp.write("garbage.json", "{ this is not json");
        let loaded = load(&tmp.0.join("garbage.json"));
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.warning.unwrap().contains("couldn't be used"));

        tmp.write("badflavor.json", r#"{"folder":"D:\\x","flavors":["../Forever"]}"#);
        let loaded = load(&tmp.0.join("badflavor.json"));
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.warning.is_some());

        tmp.write("badprofile.json", r#"{"active":"retail","profiles":[{"id":"retail","flavors":["a b"]}]}"#);
        assert!(load(&tmp.0.join("badprofile.json")).warning.is_some());
    }

    #[test]
    fn check_on_start_is_off_by_default_for_old_and_new_files_and_survives_saving() {
        let tmp = TempDir::new("start-switch");
        assert!(!Settings::default().check_on_start);
        tmp.write("old.json", r#"{"folder":"D:\A","flavors":["Forever"]}"#);
        assert!(!load(&tmp.0.join("old.json")).settings.check_on_start);
        let mut on = Settings::default();
        on.check_on_start = true;
        save(&tmp.0.join("s.json"), &normalize(on).unwrap()).unwrap();
        assert!(load(&tmp.0.join("s.json")).settings.check_on_start);
    }

    #[test]
    fn one_folder_belongs_to_one_profile_but_old_sharing_never_blocks_other_saves() {
        let old = Settings::default();
        let mut new = old.clone();
        let forever = new.profiles.iter().position(|p| p.id == "forever").unwrap();
        let retail = new.profiles.iter().position(|p| p.id == "retail").unwrap();
        new.profiles[retail].folder = new.profiles[forever].folder.to_uppercase().replace("\\", "/") + "/";
        let e = check_unique_folders(&new, &old).unwrap_err();
        assert!(e.contains("already used by the profile"), "{e}");
        // a different folder is fine, and so is the same one when it was already shared before
        new.profiles[retail].folder = r"C:\Games\WoW\_retail_\Interface\AddOns".into();
        assert!(check_unique_folders(&new, &old).is_ok());
        let mut shared_old = old.clone();
        shared_old.profiles[retail].folder = shared_old.profiles[forever].folder.clone();
        let mut shared_new = shared_old.clone();
        shared_new.allow_internet = false;
        assert!(check_unique_folders(&shared_new, &shared_old).is_ok());
        // empty folders never count as shared
        assert!(check_unique_folders(&old, &old).is_ok());
    }

    #[test]
    fn internet_switch_defaults_on_survives_saving_and_old_files_keep_it_on() {
        let tmp = TempDir::new("net-switch");
        assert!(Settings::default().allow_internet);
        tmp.write("old.json", r#"{"folder":"D:\\A","flavors":["Forever"]}"#);
        assert!(load(&tmp.0.join("old.json")).settings.allow_internet);
        tmp.write("mid.json", &serde_json::to_string(&{ let mut s = Settings::default(); s.allow_internet = true; s }).unwrap().replace("\"allow_internet\":true,", "").replace(",\"allow_internet\":true", ""));
        assert!(load(&tmp.0.join("mid.json")).settings.allow_internet);
        let mut off = Settings::default();
        off.allow_internet = false;
        let clean = normalize(off).unwrap();
        save(&tmp.0.join("s.json"), &clean).unwrap();
        assert!(!load(&tmp.0.join("s.json")).settings.allow_internet);
    }
}
