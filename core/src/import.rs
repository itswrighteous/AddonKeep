//! Importing your AddonKeep data (new in 0.22.0).
//!
//! AddonKeep's settings file (`%APPDATA%\WoWAddonManager\settings.json`) is only READ, never written,
//! moved or deleted. From the installation record that matches this game's AddOns folder it can bring over:
//! - the **sources you set yourself** (`sources`: one CurseForge project per addon folder), plus the page
//!   name saved with each (which saves the update check one page load);
//! - the **game version** and whether **beta releases** are allowed (only into a game where you have not
//!   set one yourself);
//! - the **Check for updates when the app starts** choice.
//! Never imported: install history, list widths, groups and package records (they describe how AddonKeep
//! worked), and nothing is ever replaced: an existing choice of yours is kept and shown as such.
//! Nothing happens until you click Import in the preview.

use crate::backup::same_folder;
use crate::settings::Settings;
use crate::source::{Kind, Overrides};
use crate::update::Cache;
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// AddonKeep's settings file, if its data folder exists on this PC.
pub fn default_path() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var("APPDATA").ok()?).join("WoWAddonManager").join("settings.json");
    p.is_file().then_some(p)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceItem {
    pub folder: String,
    pub kind: String,
    pub id: String,
    pub slug: String,
    /// "new", "same" (you already have exactly this), "differs" (you set another source: kept) or "unsupported".
    pub status: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub label: String,
    pub theirs: String,
    pub ours: String,
    /// True when importing would change something (and is allowed).
    pub apply: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ImportPlan {
    /// AddonKeep's data was found and readable.
    pub found: bool,
    /// Why not, or what to know ("" when all is well).
    pub note: String,
    /// The AddonKeep installation used (its AddOns folder), when one matches this game.
    pub installation: Option<String>,
    /// Every installation AddonKeep has, for the "none matches" case.
    pub installations: Vec<String>,
    pub sources: Vec<SourceItem>,
    pub settings: Vec<Change>,
    pub ignored: Vec<String>,
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string()
}

/// Reads and plans. `profile` is the selected game's profile; `ours` the current settings.
pub fn plan(path: &Path, ours: &Settings, profile_id: &str, overrides: &Overrides, cache: &Cache) -> ImportPlan {
    let mut p = ImportPlan::default();
    let raw = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => {
            p.note = "AddonKeep's settings file could not be read.".into();
            return p;
        }
    };
    let Ok(j) = serde_json::from_str::<Value>(&raw) else {
        p.note = "AddonKeep's settings file is not in a form this app understands, so nothing is imported.".into();
        return p;
    };
    let Some(installs) = j.get("installations").and_then(|i| i.as_object()) else {
        p.note = "AddonKeep's settings file has no installations.".into();
        return p;
    };
    p.found = true;
    p.installations = installs.values().map(|v| text(v, "path")).filter(|s| !s.is_empty()).collect();
    let Some(profile) = ours.profiles.iter().find(|x| x.id == profile_id) else {
        p.note = "This game has no profile.".into();
        return p;
    };
    let Some(inst) = installs.values().find(|v| !profile.folder.is_empty() && same_folder(&text(v, "path"), &profile.folder)) else {
        p.note = if profile.folder.is_empty() { "This game has no AddOns folder yet. Choose it first, then import.".into() } else { "None of AddonKeep's installations is this game's AddOns folder, so nothing is imported (nothing is matched by guessing).".into() };
        return p;
    };
    p.installation = Some(text(inst, "path"));

    // ---- sources you set yourself ----
    if let Some(src) = inst.get("sources").and_then(|s| s.as_object()) {
        let mut keys: Vec<&String> = src.keys().collect();
        keys.sort();
        for k in keys {
            let v = &src[k];
            let Some(folder) = k.strip_prefix("folder:").filter(|f| crate::backup::valid_name(f)) else {
                p.ignored.push(format!("{k}: a source of something other than one addon folder"));
                continue;
            };
            let (kind, id, slug) = (text(v, "kind"), text(v, "curse_project_id"), text(v, "slug"));
            let mut item = SourceItem { folder: folder.to_string(), kind: kind.clone(), id: id.clone(), slug, status: "unsupported".into(), note: String::new() };
            if kind == "curseforge" && !id.is_empty() && id.len() <= 12 && id.chars().all(|c| c.is_ascii_digit()) {
                item.status = match overrides.get(profile_id, folder) {
                    Some(o) if o.kind == Kind::Curseforge && o.id == id => "same",
                    Some(o) => {
                        item.note = format!("you already set {} {} for it", o.label, o.id);
                        "differs"
                    }
                    None => "new",
                }
                .into();
            } else {
                item.note = format!("a \"{kind}\" source is not something this app can import");
            }
            p.sources.push(item);
        }
    }

    // ---- settings ----
    let prof = inst.get("profile").cloned().unwrap_or(Value::Null);
    let their_flavor = text(&prof, "flavor");
    let matches_game = their_flavor.is_empty() || their_flavor.eq_ignore_ascii_case(&profile.game);
    let gv = text(&prof, "game_version");
    if !gv.is_empty() {
        let (apply, note) = if !matches_game {
            (false, format!("AddonKeep's profile is for \"{their_flavor}\", not this game"))
        } else if !profile.game_version.is_empty() {
            (false, "you already set one (kept)".to_string())
        } else {
            (true, String::new())
        };
        p.settings.push(Change { label: "Game version".into(), theirs: gv, ours: profile.game_version.clone(), apply, note });
    }
    let channels = text(&prof, "release_channels");
    if !channels.is_empty() {
        let beta = channels.to_ascii_lowercase().contains("beta");
        let (apply, note) = if !matches_game { (false, format!("AddonKeep's profile is for \"{their_flavor}\", not this game")) } else if beta == profile.allow_beta { (false, "same as yours".to_string()) } else { (true, String::new()) };
        p.settings.push(Change { label: "Allow beta addon releases".into(), theirs: if beta { "yes" } else { "no" }.into(), ours: if profile.allow_beta { "yes" } else { "no" }.into(), apply, note });
    }
    if let Some(on) = j.get("check_on_start").and_then(|c| c.as_bool()) {
        p.settings.push(Change { label: "Check for updates when the app starts".into(), theirs: if on { "yes" } else { "no" }.into(), ours: if ours.check_on_start { "yes" } else { "no" }.into(), apply: on != ours.check_on_start, note: if on == ours.check_on_start { "same as yours".into() } else { String::new() } });
    }
    let _ = cache;
    for k in ["install_origins", "zip_origins", "package_records", "providers", "list_view"] {
        if inst.get(k).and_then(|x| x.as_object()).is_some_and(|o| !o.is_empty()) {
            p.ignored.push(format!("{k}: how AddonKeep worked, not needed here"));
        }
    }
    p
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ImportReport {
    pub sources_added: usize,
    pub settings_changed: Vec<String>,
    pub skipped: Vec<String>,
}

/// Applies the chosen parts of a plan to this app's own files (never to AddonKeep's). `folders` are the
/// source folders ticked in the preview; `labels` the setting labels ticked. Anything that is no longer
/// importable when this runs (you set something meanwhile) is skipped and named.
pub fn apply(plan: &ImportPlan, folders: &[String], labels: &[String], profile_id: &str, settings: &mut Settings, overrides: &mut Overrides, cache: &mut Cache) -> ImportReport {
    let mut r = ImportReport::default();
    for s in plan.sources.iter().filter(|s| folders.iter().any(|f| f == &s.folder)) {
        if s.status != "new" {
            r.skipped.push(format!("{}: {}", s.folder, if s.status == "same" { "already set".to_string() } else if s.note.is_empty() { "not importable".to_string() } else { s.note.clone() }));
            continue;
        }
        if overrides.get(profile_id, &s.folder).is_some() {
            r.skipped.push(format!("{}: you set a source meanwhile (kept)", s.folder));
            continue;
        }
        overrides.set(profile_id, &s.folder, Kind::Curseforge, s.id.clone());
        if crate::curseforge::valid_slug(&s.slug) {
            cache.slugs.entry(s.id.clone()).or_insert_with(|| s.slug.clone());
        }
        r.sources_added += 1;
    }
    for c in plan.settings.iter().filter(|c| labels.iter().any(|l| l == &c.label)) {
        if !c.apply {
            r.skipped.push(format!("{}: {}", c.label, if c.note.is_empty() { "nothing to change" } else { &c.note }));
            continue;
        }
        match c.label.as_str() {
            "Game version" => {
                if let Some(p) = settings.profiles.iter_mut().find(|p| p.id == profile_id) {
                    if p.game_version.is_empty() {
                        p.game_version = c.theirs.clone();
                        r.settings_changed.push(format!("Game version {}", c.theirs));
                    } else {
                        r.skipped.push("Game version: you set one meanwhile (kept)".into());
                    }
                }
            }
            "Allow beta addon releases" => {
                if let Some(p) = settings.profiles.iter_mut().find(|p| p.id == profile_id) {
                    p.allow_beta = c.theirs == "yes";
                    r.settings_changed.push(format!("Allow beta addon releases: {}", c.theirs));
                }
            }
            "Check for updates when the app starts" => {
                settings.check_on_start = c.theirs == "yes";
                r.settings_changed.push(format!("Check for updates at start: {}", c.theirs));
            }
            _ => {}
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn ak(path: &str) -> String {
        format!(
            r#"{{"schema":2,"check_on_start":true,"installations":{{"x":{{"path":{path:?},"profile":{{"flavor":"forever","game_version":"1.60.1","release_channels":"release"}},
            "sources":{{"folder:Pawn":{{"kind":"curseforge","url":"u","slug":"pawn","curse_project_id":"4646"}},
                        "folder:Same":{{"kind":"curseforge","slug":"same","curse_project_id":"11"}},
                        "folder:Differs":{{"kind":"curseforge","slug":"d","curse_project_id":"22"}},
                        "folder:Odd":{{"kind":"wowinterface","curse_project_id":""}},
                        "folder:..":{{"kind":"curseforge","curse_project_id":"5"}},
                        "other:thing":{{"kind":"curseforge"}}}},
            "install_origins":{{"a":{{}}}},"list_view":{{"sort":"x"}}}}}}}}"#
        )
    }

    fn world(name: &str, folder: &str) -> (TempDir, PathBuf, Settings) {
        let t = TempDir::new(name);
        let f = t.0.join("settings.json");
        std::fs::write(&f, ak(folder)).unwrap();
        let mut s = Settings::default();
        s.profiles.iter_mut().find(|p| p.id == "forever").unwrap().folder = folder.to_string();
        (t, f, s)
    }

    #[test]
    fn plans_only_what_it_can_import_and_keeps_what_you_have() {
        let (_t, f, s) = world("imp-plan", r"D:\BattleNet\World of Warcraft\_forever_\Interface\AddOns");
        let (mut o, c) = (Overrides::default(), Cache::default());
        o.set("forever", "Same", Kind::Curseforge, "11".into());
        o.set("forever", "Differs", Kind::Curseforge, "99".into());
        let p = plan(&f, &s, "forever", &o, &c);
        assert!(p.found && p.installation.is_some());
        let st = |n: &str| p.sources.iter().find(|x| x.folder == n).map(|x| x.status.clone());
        assert_eq!((st("Pawn").as_deref(), st("Same").as_deref(), st("Differs").as_deref(), st("Odd").as_deref()), (Some("new"), Some("same"), Some("differs"), Some("unsupported")));
        assert!(st("..").is_none(), "names that are not plain folder names are never imported");
        assert!(p.ignored.iter().any(|i| i.starts_with("other:thing")) && p.ignored.iter().any(|i| i.starts_with("install_origins")));
        let gv = p.settings.iter().find(|c| c.label == "Game version").unwrap();
        assert_eq!((gv.theirs.as_str(), gv.apply), ("1.60.1", true));
        assert!(p.settings.iter().find(|c| c.label == "Check for updates when the app starts").unwrap().apply);
        assert!(!p.settings.iter().find(|c| c.label == "Allow beta addon releases").unwrap().apply, "same as yours");
    }

    #[test]
    fn nothing_is_matched_by_guessing_and_other_games_and_bad_files_import_nothing() {
        let (_t, f, s) = world("imp-nomatch", r"D:\BattleNet\World of Warcraft\_forever_\Interface\AddOns");
        let (o, c) = (Overrides::default(), Cache::default());
        // another game's profile has another folder: no AddonKeep installation matches it
        let p = plan(&f, &s, "retail", &o, &c);
        assert!(p.installation.is_none() && p.sources.is_empty() && p.note.contains("no AddOns folder yet"), "{:?}", p.note);
        let mut s2 = s.clone();
        s2.profiles.iter_mut().find(|p| p.id == "forever").unwrap().folder = r"E:\Elsewhere\AddOns".into();
        let p2 = plan(&f, &s2, "forever", &o, &c);
        assert!(p2.found && p2.installation.is_none() && p2.note.contains("None of AddonKeep"));
        std::fs::write(&f, "not json").unwrap();
        assert!(!plan(&f, &s, "forever", &o, &c).found);
        assert!(!plan(&_t.0.join("missing.json"), &s, "forever", &o, &c).found);
        // a game version is only taken into a game where it matches and none is set
        let (_t3, f3, mut s3) = world("imp-gv", r"D:\x\AddOns");
        s3.profiles.iter_mut().find(|p| p.id == "forever").unwrap().game_version = "1.15.1".into();
        let p3 = plan(&f3, &s3, "forever", &o, &c);
        let gv = p3.settings.iter().find(|c| c.label == "Game version").unwrap();
        assert!(!gv.apply && gv.note.contains("kept"));
    }

    #[test]
    fn apply_writes_only_this_apps_data_and_only_what_was_ticked() {
        let (t, f, mut s) = world("imp-apply", r"D:\x\AddOns");
        let (mut o, mut c) = (Overrides::default(), Cache::default());
        let before = std::fs::read(&f).unwrap();
        let p = plan(&f, &s, "forever", &o, &c);
        let r = apply(&p, &["Pawn".into(), "Same".into(), "Differs".into()], &["Game version".into()], "forever", &mut s, &mut o, &mut c);
        assert_eq!(r.sources_added, 3, "{r:?}");
        assert_eq!(o.get("forever", "Pawn").unwrap().id, "4646");
        assert!(o.get("forever", "Odd").is_none(), "not ticked");
        assert_eq!(c.slugs.get("4646").map(|x| x.as_str()), Some("pawn"));
        let fp = s.profiles.iter().find(|p| p.id == "forever").unwrap();
        assert_eq!(fp.game_version, "1.60.1");
        assert!(!s.check_on_start, "not ticked, not changed");
        assert_eq!(std::fs::read(&f).unwrap(), before, "AddonKeep's file is never written");
        // importing again, or after you set something yourself, changes nothing it should not
        let p2 = plan(&f, &s, "forever", &o, &c);
        let again = apply(&p2, &["Pawn".into()], &["Game version".into(), "Check for updates when the app starts".into()], "forever", &mut s, &mut o, &mut c);
        assert_eq!(again.sources_added, 0);
        assert!(again.skipped.iter().any(|x| x.contains("Pawn")) && again.settings_changed == vec!["Check for updates at start: yes".to_string()], "{again:?}");
        drop(t);
    }
}
