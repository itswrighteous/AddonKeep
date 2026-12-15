// Hides the extra console window in release builds on Windows. Debug builds keep it so
// errors are visible while testing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use addon_core::backup::{self, BackupInfo, BackupList, RestoreReport, VerifyReport};
use addon_core::dto::{apply_overrides, apply_updates, run_scan_grouped, ScanReport};
use addon_core::browser;
use addon_core::cfcheck::{self, BrowserInfo, RunEnd, Session, Shared, Status};
use addon_core::curseforge::Target;
use addon_core::install::{self, InstallReport, JournalEntry, UndoReport};
use addon_core::charstate;
use addon_core::reset;
use addon_core::stage::{self, Staged};
use addon_core::update::{self, Cache as UpdateCache, UpdateInfo};
use addon_core::net::{Client, NetError};
use addon_core::source::{self, Kind, Overrides, SourceSaved};
use addon_core::settings::{self, LoadedSettings, Settings};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, RunEvent, State};
use tauri_plugin_dialog::DialogExt;

/// Where the settings file lives: the app's own config folder, never the AddOns folder.
fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("settings.json"))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

/// Where the remembered package groups are kept (the app's config folder, never the AddOns folder).
fn packages_cache_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("packages.json"))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

/// Where the sources you set yourself are kept (the app's config folder, never the AddOns folder).
fn sources_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("sources.json"))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

/// Where the last GitHub update results are kept (the app's config folder).
/// What was found about GitHub sources for CurseForge addons (see `discovery`), and the saved public index.
fn discovered_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map(|dir| dir.join("discovered.json")).map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}
fn cfsearch_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map(|dir| dir.join("cfsearch.json")).map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}
fn catalogue_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map(|dir| dir.join("catalogue.json")).map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}
fn index_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map(|dir| dir.join("github-index.csv")).map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

fn wowi_list_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map(|dir| dir.join("wowinterface-list.json")).map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

fn updates_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("updates.json"))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

/// Where backups go: the folder chosen in Settings, or a `backups` folder in the app's own
/// data folder.
fn backup_root(app: &AppHandle, settings: &Settings) -> Result<PathBuf, String> {
    if !settings.backup_folder.is_empty() {
        return Ok(PathBuf::from(&settings.backup_folder));
    }
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("backups"))
        .map_err(|e| format!("Couldn't find the app's data folder: {e}"))
}

/// The saved settings, read fresh from disk so backups always use what was last saved.
fn saved_settings(app: &AppHandle) -> Result<Settings, String> {
    Ok(settings::load(&settings_path(app)?).settings)
}

#[tauri::command]
fn load_settings(app: AppHandle) -> Result<LoadedSettings, String> {
    Ok(settings::load(&settings_path(&app)?))
}

#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    let clean = settings::normalize(settings)?;
    settings::check_unique_folders(&clean, &settings::load(&settings_path(&app)?).settings)?;
    if !clean.browser_path.is_empty() {
        let why = browser::unsupported_reason(std::path::Path::new(&clean.browser_path));
        if !why.is_empty() {
            return Err(format!("The browser you chose can't be used. {why}"));
        }
    }
    settings::save(&settings_path(&app)?, &clean)?;
    Ok(clean)
}

/// Looks for World of Warcraft installations (registry records and a few usual places; read-only,
/// only when you ask) and what the launcher says about each.
#[tauri::command]
async fn find_installations() -> Result<Vec<addon_core::detect::Found>, String> {
    tauri::async_runtime::spawn_blocking(addon_core::detect::find_installations)
        .await
        .map_err(|e| format!("The search stopped unexpectedly: {e}"))
}

/// What the launcher says about the client behind the selected game's AddOns folder (version, build,
/// channel), or nothing when it cannot be read.
#[tauri::command]
async fn client_info(app: AppHandle) -> Result<Option<addon_core::detect::ClientInfo>, String> {
    let folder = saved_settings(&app)?.active_profile().folder.clone();
    if folder.is_empty() {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || addon_core::detect::client_info(&PathBuf::from(folder)))
        .await
        .map_err(|e| format!("Reading the client stopped unexpectedly: {e}"))
}

/// Reads the AddOns folder. Read-only. Runs off the window's thread so the window never
/// freezes while folders are being read.
#[tauri::command]
async fn scan_folder(app: AppHandle, folder: String, flavors: Vec<String>) -> Result<ScanReport, String> {
    let saved = saved_settings(&app)?;
    let (zip_folder, profile) = (saved.zip_folder.clone(), saved.active_profile().id.clone());
    let (allow_beta, profile_flavors) = (saved.active_profile().allow_beta, saved.active_profile().flavors.clone());
    let (game, game_version) = (saved.active_profile().game.clone(), saved.active_profile().game_version.clone());
    let updates = updates_path(&app)?;
    let cache = packages_cache_path(&app)?;
    let (sources, discovered, catalogue) = (sources_path(&app)?, discovered_path(&app)?, catalogue_path(&app)?);
    let searched = cfsearch_path(&app)?;
    let journal = installs_path(&app)?;
    let auto_github = saved.auto_github;
    tauri::async_runtime::spawn_blocking(move || {
        let mut report = run_scan_grouped(&folder, &flavors, &zip_folder, &cache, Some(&journal))?;
        // CurseForge projects found in the saved public catalogue for addons whose .toc names none (no network here)
        let entries = addon_core::catalogue::saved(&catalogue);
        let installed = addon_core::catalogue::installed_folders(std::path::Path::new(&folder));
        let mut found = Overrides::default();
        let mine = Overrides::load(&sources).0;
        for row in &mut report.addons {
            if row.curse_id.is_some() || mine.get(&profile, &row.folder).is_some() || entries.is_empty() {
                continue;
            }
            let c = addon_core::catalogue::candidates(&entries, &row.folder, &installed, &game);
            if let Some(m) = addon_core::catalogue::clear_for(&c, row.title.as_deref()) {
                found.add_found_via(&profile, &row.folder, Kind::Curseforge, m.id.clone(), "the public addon catalogue");
            } else {
                row.candidates = c.into_iter().take(6).collect();
            }
        }
        // then what a CurseForge search found earlier (1.0.7)
        let searched = addon_core::cfsearch::Store::load(&searched);
        for row in &mut report.addons {
            if row.curse_id.is_some() || mine.get(&profile, &row.folder).is_some() || found.get(&profile, &row.folder).is_some() {
                continue;
            }
            if let Some(e) = searched.get(&profile, &row.folder) {
                if let Some(id) = &e.id {
                    found.add_found_via(&profile, &row.folder, Kind::Curseforge, id.clone(), "a CurseForge search");
                    row.candidates.clear();
                }
            }
        }
        // A sources file that can't be read just means no choices of yours are applied. GitHub sources the app found usable are added.
        let mut shown = if auto_github { addon_core::discovery::effective(&mine, &addon_core::discovery::Store::load(&discovered), &profile) } else { mine.clone() };
        for (f, c) in found.profiles.get(&profile).cloned().unwrap_or_default() {
            let via = c.via.clone().unwrap_or_else(|| "the public addon catalogue".into());
            shown.add_found_via(&profile, &f, c.kind, c.id, &via);
        }
        apply_overrides(&mut report, &shown, &profile);
        apply_updates(&mut report, &UpdateCache::load(&updates), &profile, &game, &game_version, allow_beta, &profile_flavors);
        Ok(report)
    })
    .await
    .map_err(|e| format!("The scan stopped unexpectedly: {e}"))?
}

/// Lists the backups in the backup folder. Reads only each backup's manifest.
#[tauri::command]
async fn list_backups(app: AppHandle) -> Result<BackupList, String> {
    let root = backup_root(&app, &saved_settings(&app)?)?;
    tauri::async_runtime::spawn_blocking(move || backup::list(&root))
        .await
        .map_err(|e| format!("Listing backups stopped unexpectedly: {e}"))
}

/// Copies every addon folder into a new, verified backup. Only reads the AddOns folder.
#[tauri::command]
async fn create_backup(app: AppHandle) -> Result<BackupInfo, String> {
    let settings = saved_settings(&app)?;
    let root = backup_root(&app, &settings)?;
    let addons = PathBuf::from(settings.active_profile().folder.clone());
    tauri::async_runtime::spawn_blocking(move || backup::create(&addons, &root))
        .await
        .map_err(|e| format!("The backup stopped unexpectedly: {e}"))?
}

/// Re-reads every file of a backup and compares it to the checksums saved with it.
#[tauri::command]
async fn verify_backup(app: AppHandle, id: String) -> Result<VerifyReport, String> {
    let root = backup_root(&app, &saved_settings(&app)?)?;
    tauri::async_runtime::spawn_blocking(move || backup::verify(&root, &id))
        .await
        .map_err(|e| format!("The check stopped unexpectedly: {e}"))?
}

/// Replaces the named addon folders with their backed-up versions (see `backup::restore`).
/// Allowed while WoW runs (0.18.0, the user's decision): a folder the game holds open makes Windows
/// refuse the move, and everything is put back; afterwards the page asks for /reload.
#[tauri::command]
async fn restore_backup(app: AppHandle, id: String, folders: Vec<String>) -> Result<RestoreReport, String> {
    let settings = saved_settings(&app)?;
    let root = backup_root(&app, &settings)?;
    let addons = PathBuf::from(settings.active_profile().folder.clone());
    tauri::async_runtime::spawn_blocking(move || {
        backup::restore(&addons, &root, &id, &folders)
    })
    .await
    .map_err(|e| format!("The restore stopped unexpectedly: {e}"))?
}

/// Shows the folder picker. Returns the chosen folder, or nothing if it was cancelled.
#[tauri::command]
async fn browse_folder(app: AppHandle, start: Option<String>, title: Option<String>) -> Option<String> {
    let title = title.unwrap_or_else(|| "Choose your AddOns folder".to_string());
    let mut dialog = app.dialog().file().set_title(title);
    if let Some(start) = start {
        let start = PathBuf::from(start);
        if start.is_dir() {
            dialog = dialog.set_directory(start);
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        dialog
            .blocking_pick_folder()
            .and_then(|picked| picked.into_path().ok())
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .ok()
    .flatten()
}

/// Shows the selected game's AddOns folder, or one addon folder inside it, in the file manager.
/// Only those folders can be opened; nothing is changed.
#[tauri::command]
async fn open_folder(app: AppHandle, name: Option<String>) -> Result<(), String> {
    let settings = saved_settings(&app)?;
    let folder = settings.active_profile().folder.clone();
    if folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let target = addon_core::openpath::resolve(&PathBuf::from(folder), name.as_deref())?;
    launch(&target.to_string_lossy())
}

/// Hands a folder or a web address to Windows (Explorer / the default browser).
fn launch(target: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    // Explorer reports exit code 1 even when it worked, so only a failure to start is an error.
    std::process::Command::new(program)
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't open it: {e}"))
}

/// Opens an addon's source page in the default browser. Only the exact kinds of address the
/// app builds itself (GitHub, CurseForge, WoWInterface, Wago pages) can be opened.
#[tauri::command]
fn open_source(url: String) -> Result<(), String> {
    if !source::is_our_url(&url) {
        return Err("That isn't a source page the app knows how to open.".to_string());
    }
    launch(&url)
}

/// Saves the source you chose for one addon folder of the selected game. For GitHub it asks
/// GitHub whether the repository exists (when internet access is allowed); no answer from the
/// internet never blocks the save, but "no such repository" does.
#[tauri::command]
async fn set_source(app: AppHandle, folder: String, kind: String, value: String) -> Result<SourceSaved, String> {
    let saved = saved_settings(&app)?;
    let profile = saved.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    addon_core::openpath::resolve(&PathBuf::from(&profile.folder), Some(&folder))?;
    let kind = Kind::parse(&kind).ok_or_else(|| "Choose where the addon comes from.".to_string())?;
    let mut id = source::parse_input(kind, &value)?;
    let allow = saved.allow_internet;
    let path = sources_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut note = None;
        if kind == Kind::Github {
            if !allow {
                note = Some("Saved without checking GitHub, because internet access is turned off in Settings.".to_string());
            } else {
                match source::github_check(&Client::github(), source::GITHUB_API, &id) {
                    Ok(Some(info)) => {
                        id = info.full_name;
                        if info.archived {
                            note = Some("Saved. GitHub marks this repository as archived (no longer updated).".to_string());
                        }
                    }
                    Ok(None) => return Err(format!("GitHub has no repository called {id}. Check the spelling.")),
                    Err(e @ (NetError::Offline(_) | NetError::Status(_) | NetError::TooBig | NetError::Other(_))) => {
                        note = Some(format!("Saved without checking it online. {e}"));
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        let (mut overrides, warning) = Overrides::load(&path);
        let _ = warning; // an unreadable old file is replaced by this save
        overrides.set(&profile.id, &folder, kind, id.clone());
        overrides.save(&path)?;
        let source = overrides.get(&profile.id, &folder).ok_or("The source wasn't saved.")?;
        Ok(SourceSaved { source, note })
    })
    .await
    .map_err(|e| format!("Saving the source stopped unexpectedly: {e}"))?
}

/// Updates may be downloaded side by side, but the AddOns folder and the install journal change one install at a
/// time, and the saved check results are written one at a time.
static INSTALL_LOCK: Mutex<()> = Mutex::new(());
static FILE_LOCK: Mutex<()> = Mutex::new(());

/// What the page needs to know about the browser used for CurseForge: the one session of a run,
/// and the things other threads may touch while it works (cancel, status, Open browser).
struct CfState {
    /// The CurseForge pages (1.0.17: five, `CF_LANES`). All of them are windows of ONE browser with one profile: the
    /// first page that needs a browser starts it (`host`), the others open a window in it. A browser check passed once
    /// therefore counts for every page. (0.23.2 to 1.0.16 had two browsers with two profiles.)
    lanes: Vec<Lane>,
    host: Arc<browser::HostCell>,
}

struct Lane {
    session: Arc<Mutex<Option<Session>>>,
    shared: Arc<Shared>,
}

/// How many CurseForge pages the page may use side by side (the page's `CF_PAGES` is the same number).
const CF_LANES: usize = 5;
/// The app's one browser profile folder.
const BROWSER_PROFILE: &str = "browser-profile";

impl CfState {
    fn new() -> CfState {
        CfState { lanes: (0..CF_LANES).map(|_| Lane { session: Arc::new(Mutex::new(None)), shared: Arc::new(Shared::default()) }).collect(), host: Arc::new(browser::HostCell::default()) }
    }

    /// (session slot, shared status) of page `lane` (0 = the first).
    fn lane(&self, lane: Option<u8>) -> (Arc<Mutex<Option<Session>>>, Arc<Shared>) {
        let l = &self.lanes[usize::from(lane.unwrap_or(0)).min(CF_LANES - 1)];
        (l.session.clone(), l.shared.clone())
    }

    /// The settings of one page's session: the shared profile and the shared browser.
    fn config(&self, profile: PathBuf, browser: String) -> cfcheck::Config {
        let mut cfg = cfcheck::Config::new(profile, browser);
        cfg.host = Some(self.host.clone());
        cfg
    }

    /// Takes every page's session out, those that only joined the browser first and the one that started it last, so
    /// closing them in this order never pulls the browser away from a page that is still closing.
    fn take_sessions(&self) -> Vec<(usize, Session)> {
        let mut all: Vec<(usize, Session)> = self.lanes.iter().enumerate().filter_map(|(n, l)| l.session.lock().map(|mut g| g.take()).unwrap_or(None).map(|s| (n, s))).collect();
        all.sort_by_key(|(n, s)| (s.owner, *n));
        all
    }
}

/// The app's own browser profile folder (never your everyday one).
fn browser_profile_path(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join(name))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

fn browser_report_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("curseforge-browser-report.txt"))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

/// When CurseForge's browser check last did not clear (unix seconds; 0 = never). For half an hour every CurseForge page
/// fails at once instead of waiting again, so a run that already hit the check goes on with GitHub and the fallback.
/// The page clears it with `clear_cf_block` when you press Scan now or ask for a fresh check.
///
/// One block for all pages again (1.0.17): they share one browser and one profile, so a check that did not clear
/// holds for every page.
static CF_BLOCKED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const CF_BLOCK_SECS: u64 = 30 * 60;

fn cf_blocked() -> bool {
    let t = CF_BLOCKED_AT.load(std::sync::atomic::Ordering::SeqCst);
    t != 0 && addon_core::packages::now_unix().saturating_sub(t) < CF_BLOCK_SECS
}

fn cf_block_text() -> String {
    update::cf_error_text(addon_core::cfcheck::CfError::ChallengeTimeout, addon_core::cfcheck::CHALLENGE_TIMEOUT.as_secs())
}

/// Notes a failed CurseForge answer: a browser check that did not clear blocks CurseForge for a while.
fn note_cf_error(e: &str) {
    if e.contains("browser check") {
        CF_BLOCKED_AT.store(addon_core::packages::now_unix(), std::sync::atomic::Ordering::SeqCst);
    }
}

/// The normal browser window the user opened to pass CurseForge's check by hand (1.0.20 "Pass the check"): the app's own
/// profile, opened the way the user would open it, closed by the user. While it is open no check or download runs, because
/// the profile can only be used by one browser at a time.
struct PassWindow {
    child: std::process::Child,
    profile: PathBuf,
    /// When the window's browser process was seen gone.
    gone_at: Option<std::time::Instant>,
}
static PASS_WINDOW: Mutex<Option<PassWindow>> = Mutex::new(None);

/// True while the window is open, and for a moment after it was closed: the browser keeps the profile (its `lockfile`) until
/// it has finished shutting down, and a check that started in that moment could not start its own browser on the profile
/// (found 2026-12-15: "Brave started but did not open its DevTools connection"). Waits at most 20 s for the lock to go.
fn pass_open() -> bool {
    let mut g = PASS_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let Some(w) = g.as_mut() else { return false };
    if w.gone_at.is_none() {
        if let Ok(None) = w.child.try_wait() {
            return true;
        }
        w.gone_at = Some(std::time::Instant::now());
    }
    let since = w.gone_at.map(|t| t.elapsed()).unwrap_or_default();
    let locked = w.profile.join("lockfile").exists();
    if since < std::time::Duration::from_secs(2) || (locked && since < std::time::Duration::from_secs(20)) {
        return true;
    }
    *g = None;
    false
}

const PASS_OPEN_TEXT: &str = "The browser window for passing CurseForge's check is still open. Close it first.";

/// Opens the app's own browser profile in a normal window on CurseForge, so the user can pass the check themselves.
/// Nothing is clicked or read for them; the page asks again when the window is closed. Returns the browser's name.
#[tauri::command]
fn pass_check_open(app: AppHandle, state: State<'_, CfState>) -> Result<String, String> {
    let saved = saved_settings(&app)?;
    if !saved.allow_internet {
        return Err("Internet access is turned off in Settings.".to_string());
    }
    if pass_open() {
        return Ok("the browser".to_string());
    }
    if state.lanes.iter().any(|l| l.session.lock().map(|g| g.is_some()).unwrap_or(true)) {
        return Err("AddonKeep's browser is busy with a check. Wait for it to finish, then try again.".to_string());
    }
    let (path, name) = browser::browsers_to_try(&saved.browser_path).into_iter().next().ok_or_else(|| browser::NO_BROWSER.to_string())?;
    let profile = browser_profile_path(&app, BROWSER_PROFILE)?;
    std::fs::create_dir_all(&profile).map_err(|e| format!("Couldn't create the browser's own profile folder: {e}"))?;
    let child = std::process::Command::new(&path)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(["--no-first-run", "--no-default-browser-check"])
        .arg(format!("{}/wow/addons", addon_core::curseforge::SITE))
        .spawn()
        .map_err(|e| format!("{name} could not be started: {e}"))?;
    *PASS_WINDOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(PassWindow { child, profile: profile.clone(), gone_at: None });
    Ok(name)
}

/// Whether the window opened by `pass_check_open` is still open.
#[tauri::command]
fn pass_check_status() -> bool {
    pass_open()
}

/// Scan now / a fresh check try CurseForge again.
#[tauri::command]
fn clear_cf_block() {
    CF_BLOCKED_AT.store(0, std::sync::atomic::Ordering::SeqCst);
}

/// Addons whose last check read GitHub or WoWInterface instead of CurseForge (its browser check did not clear): "profile/folder" -> (source, repo or ID).
/// Lives only as long as the app runs; the downloads of such an addon follow the same way.
fn fallback_map() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, (Kind, String)>> {
    static MAP: std::sync::OnceLock<Mutex<std::collections::HashMap<String, (Kind, String)>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Asks for the newest release of one addon (selected game, its own flavors and beta setting) and
/// remembers the answer. GitHub is asked directly; CurseForge is read in the app's own browser,
/// which stays open for the whole run (the page calls `end_updates` when the run is over). Results
/// younger than 15 minutes are reused unless `force` is set. Nothing is downloaded or changed.
#[tauri::command]
async fn check_update(app: AppHandle, state: State<'_, CfState>, folder: String, force: bool, lane: Option<u8>) -> Result<UpdateInfo, String> {
    let saved = saved_settings(&app)?;
    if !saved.allow_internet {
        return Err("Internet access is turned off in Settings.".to_string());
    }
    let profile = saved.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let (sources, updates) = (sources_path(&app)?, updates_path(&app)?);
    let (discovered, index, catalogue) = (discovered_path(&app)?, index_path(&app)?, catalogue_path(&app)?);
    let searched = cfsearch_path(&app)?;
    let wowi_list = wowi_list_path(&app)?;
    let auto_github = saved.auto_github;
    let (slot, shared) = state.lane(lane);
    let cfg = state.config(browser_profile_path(&app, BROWSER_PROFILE)?, saved.browser_path.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        addon_core::openpath::resolve(&addons, Some(&folder))?;
        let mut overrides = Overrides::load(&sources).0; // what you set, plus a CurseForge project found in the saved catalogue
        addon_core::catalogue::add_found_one(&mut overrides, &catalogue, &addons, &profile.flavors, &profile.id, &profile.game, &folder);
        let toc_curse = addon_core::scan::scan_one(&addons, &folder, &profile.flavors).curse_id.is_some();
        addon_core::cfsearch::Store::load(&searched).add_found_one(&mut overrides, &profile.id, &folder, toc_curse);
        let before = UpdateCache::load(&updates);
        let mut cache = before.clone();
        let now = addon_core::packages::now_unix();
        // Automatic: a CurseForge addon with a GitHub source the public index ties to it is read from GitHub (no browser);
        // if that cannot be used, the usual CurseForge route follows.
        let (api, index_client) = (Client::github(), addon_core::discovery::index_client());
        let ctx = addon_core::discovery::Ctx { api: &api, api_base: source::GITHUB_API, index: &index_client, addons: &addons, flavors: &profile.flavors, profile: &profile.id, allow_beta: profile.allow_beta, index_path: &index, store_path: &discovered, force, now };
        let mut fallback_note = None;
        let early = if !auto_github {
            None
        } else {
            match addon_core::discovery::check_github_first(&ctx, &overrides, &folder, &mut cache) {
                addon_core::discovery::Auto::Github(info) => Some(info),
                addon_core::discovery::Auto::Normal { note } => {
                    fallback_note = note;
                    None
                }
            }
        };
        let source = update::source_of(&addons, &profile.flavors, &profile.id, &folder, &overrides);
        let mut out = match (early, source.map(|s| s.kind)) {
            (Some(info), _) => info,
            (None, Some(Kind::Curseforge)) => {
                let target = Target { game: profile.game.clone(), game_version: profile.game_version.clone(), allow_beta: profile.allow_beta };
                if pass_open() {
                    return Err(PASS_OPEN_TEXT.to_string());
                }
                let mut guard = slot.lock().map_err(|_| "The browser session stopped unexpectedly.".to_string())?;
                let session = guard.get_or_insert_with(|| Session::new(cfg, shared));
                let key = format!("{}/{folder}", profile.id);
                let read = if cf_blocked() { Err(cf_block_text()) } else { update::check_curseforge(session, &addons, &profile.flavors, &profile.id, &target, &folder, &overrides, &mut cache, force, now) };
                if let Err(e) = &read {
                    note_cf_error(e);
                }
                match read {
                    Ok(info) => {
                        fallback_map().remove(&key);
                        info
                    }
                    // CurseForge's browser check did not clear: use the GitHub project the public index ties to this addon, if any
                    Err(e) if e.contains("browser check") => {
                        let curse = update::source_of(&addons, &profile.flavors, &profile.id, &folder, &overrides).map(|s| s.id).unwrap_or_default();
                        match addon_core::discovery::github_fallback(&ctx, &curse, &folder, &mut cache) {
                            Some((repo, mut info)) => {
                                fallback_map().insert(key, (Kind::Github, repo.clone()));
                                info.note = Some(format!("Read from GitHub ({repo}) because CurseForge's browser check did not clear. Your source for this addon is still CurseForge."));
                                info
                            }
                            // no GitHub project: a WoWInterface page named in the addon's .toc is the next place to look
                            None => match addon_core::wowi::fallback(&Client::wowi(), &Client::wowi_list(), &wowi_list, addon_core::wowi::API_BASE, &addons, &profile.flavors, &folder, &mut cache, &profile.id, now) {
                                Some((id, mut info)) => {
                                    fallback_map().insert(key, (Kind::Wowinterface, id.clone()));
                                    info.note = Some(format!("Read from WoWInterface (addon {id}) because CurseForge's browser check did not clear. Your source for this addon is still CurseForge."));
                                    info
                                }
                                None => return Err(e),
                            },
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            (None, Some(Kind::Wowinterface)) => addon_core::wowi::check_addon(&Client::wowi(), addon_core::wowi::API_BASE, &addons, &profile.flavors, &profile.id, &folder, &overrides, &mut cache, force, now)?,
            _ => update::check_addon(&Client::github(), source::GITHUB_API, &addons, &profile.flavors, &profile.id, &folder, profile.allow_beta, &overrides, &mut cache, force, now)?,
        };
        if out.note.is_none() {
            out.note = fallback_note;
        }
        // Checks can run side by side: save only what this one changed, on top of the file as it is now.
        let _lock = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut fresh = UpdateCache::load(&updates);
        fresh.merge_changes(&before, &cache);
        fresh.save(&updates)?;
        Ok(out)
    })
    .await
    .map_err(|e| format!("The check stopped unexpectedly: {e}"))?
}

/// Where staged downloads are kept: a `staging` folder in the app's own data folder, never the
/// AddOns folder.
fn staging_root(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("staging"))
        .map_err(|e| format!("Couldn't find the app's data folder: {e}"))
}

/// Downloads the release the last check found for one addon (CurseForge through the app's own browser,
/// GitHub directly) into the staging folder and inspects it there. Nothing is extracted or installed and
/// the AddOns folder is not changed. The page calls `end_updates` afterwards.
#[tauri::command]
async fn stage_update(app: AppHandle, state: State<'_, CfState>, folder: String, lane: Option<u8>) -> Result<Staged, String> {
    let saved = saved_settings(&app)?;
    if !saved.allow_internet {
        return Err("Internet access is turned off in Settings.".to_string());
    }
    let profile = saved.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let (sources, updates, staging) = (sources_path(&app)?, updates_path(&app)?, staging_root(&app)?);
    let (discovered, catalogue) = (discovered_path(&app)?, catalogue_path(&app)?);
    let searched = cfsearch_path(&app)?;
    let auto_github = saved.auto_github;
    let (slot, shared) = state.lane(lane);
    let cfg = state.config(browser_profile_path(&app, BROWSER_PROFILE)?, saved.browser_path.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        addon_core::openpath::resolve(&addons, Some(&folder))?;
        // yours, plus a GitHub source the app found usable (the last check read that one)
        let mut overrides = if auto_github { addon_core::discovery::effective(&Overrides::load(&sources).0, &addon_core::discovery::Store::load(&discovered), &profile.id) } else { Overrides::load(&sources).0 };
        addon_core::catalogue::add_found_one(&mut overrides, &catalogue, &addons, &profile.flavors, &profile.id, &profile.game, &folder);
        let toc_curse = addon_core::scan::scan_one(&addons, &folder, &profile.flavors).curse_id.is_some();
        addon_core::cfsearch::Store::load(&searched).add_found_one(&mut overrides, &profile.id, &folder, toc_curse);
        let cache = UpdateCache::load(&updates);
        let now = addon_core::packages::now_unix();
        // CurseForge was blocked at the check: this run takes the addon from the GitHub project the check used
        if let Some((kind, id)) = fallback_map().get(&format!("{}/{folder}", profile.id)).cloned() {
            let mut temp = Overrides::default();
            temp.add_found(&profile.id, &folder, kind, id);
            if kind == Kind::Wowinterface {
                // found by the fallback, not chosen: WoWInterface does not say which game version a file is for, so the person reviews it
                let warn = Some("This file was read from WoWInterface because CurseForge's browser check did not clear. WoWInterface does not say which game version it is for, so it was not checked that it supports your game. Look at it before installing.".to_string());
                return addon_core::wowi::stage_addon(&Client::wowi(), &Client::wowi_files(), addon_core::wowi::API_BASE, &addons, &profile.flavors, &profile.id, &folder, &temp, &cache, &staging, now, warn);
            }
            return update::stage_github(&Client::github(), &Client::github_files(), source::GITHUB_API, &addons, &profile.flavors, &profile.id, &profile.game_version, &folder, &temp, &cache, &staging, now);
        }
        // GitHub: plain https, no browser (the release file comes from GitHub's own hosts only)
        // WoWInterface: plain https from its own file host, no browser
        if update::source_of(&addons, &profile.flavors, &profile.id, &folder, &overrides).is_some_and(|s| s.kind == Kind::Wowinterface) {
            return addon_core::wowi::stage_addon(&Client::wowi(), &Client::wowi_files(), addon_core::wowi::API_BASE, &addons, &profile.flavors, &profile.id, &folder, &overrides, &cache, &staging, now, None);
        }
        if update::source_of(&addons, &profile.flavors, &profile.id, &folder, &overrides).is_some_and(|s| s.kind == Kind::Github) {
            return update::stage_github(&Client::github(), &Client::github_files(), source::GITHUB_API, &addons, &profile.flavors, &profile.id, &profile.game_version, &folder, &overrides, &cache, &staging, now);
        }
        if pass_open() {
            return Err(PASS_OPEN_TEXT.to_string());
        }
        if cf_blocked() {
            return Err(cf_block_text());
        }
        let mut guard = slot.lock().map_err(|_| "The browser session stopped unexpectedly.".to_string())?;
        let session = guard.get_or_insert_with(|| Session::new(cfg, shared));
        let staged = update::stage_curseforge(session, &addons, &profile.flavors, &profile.id, &folder, &overrides, &cache, &staging, now);
        if let Err(e) = &staged {
            note_cf_error(e);
        }
        staged
    })
    .await
    .map_err(|e| format!("The download stopped unexpectedly: {e}"))?
}

/// Every staged download (newest first), for the page to show next to its addon.
#[tauri::command]
fn list_staged(app: AppHandle) -> Result<Vec<Staged>, String> {
    Ok(stage::list(&staging_root(&app)?))
}

/// Removes one staged download from the staging folder.
#[tauri::command]
fn discard_staged(app: AppHandle, id: String) -> Result<(), String> {
    stage::discard(&staging_root(&app)?, &id)
}

/// Shows the staging folder in the file manager.
#[tauri::command]
fn open_staging(app: AppHandle) -> Result<(), String> {
    let root = staging_root(&app)?;
    std::fs::create_dir_all(&root).map_err(|e| format!("Couldn't create the staging folder: {e}"))?;
    launch(&root.to_string_lossy())
}

/// The install journal: every install, so it can be undone and an interrupted one put right.
fn installs_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("installs.json"))
        .map_err(|e| format!("Couldn't find the app's settings folder: {e}"))
}

/// Installs a staged download into the selected game's AddOns folder (see `install::install`):
/// backup first, all or nothing, checked afterwards. Allowed while WoW runs (then /reload).
#[tauri::command]
async fn install_staged(app: AppHandle, id: String) -> Result<InstallReport, String> {
    let settings = saved_settings(&app)?;
    let profile = settings.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let (backups, staging, journal) = (backup_root(&app, &settings)?, staging_root(&app)?, installs_path(&app)?);
    tauri::async_runtime::spawn_blocking(move || {
        let _one_at_a_time = INSTALL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let addons = PathBuf::from(&profile.folder);
        let at = install::Places { addons: &addons, backups: &backups, staging: &staging, journal: &journal };
        install::install(&at, &profile.id, &profile.flavors, &id, addon_core::packages::now_unix())
    })
    .await
    .map_err(|e| format!("The install stopped unexpectedly: {e}"))?
}

/// "Restore previous version" / "Undo last uninstall": undoes journal entry `id` (see `install::undo`).
/// Allowed while WoW runs (then /reload).
#[tauri::command]
async fn undo_install(app: AppHandle, id: String) -> Result<UndoReport, String> {
    let settings = saved_settings(&app)?;
    let profile = settings.active_profile().clone();
    let (backups, staging, journal) = (backup_root(&app, &settings)?, staging_root(&app)?, installs_path(&app)?);
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        let at = install::Places { addons: &addons, backups: &backups, staging: &staging, journal: &journal };
        install::undo(&at, &profile.id, &id, addon_core::packages::now_unix())
    })
    .await
    .map_err(|e| format!("Restoring the previous version stopped unexpectedly: {e}"))?
}

/// Every install in the journal, oldest first.
#[tauri::command]
fn list_installs(app: AppHandle) -> Result<Vec<JournalEntry>, String> {
    Ok(install::Journal::load(&installs_path(&app)?)?.entries)
}

/// Puts right an install that stopped in the middle last time. The page calls this when it starts;
/// it says what it did, or nothing.
#[tauri::command]
async fn recover_installs(app: AppHandle) -> Result<Option<String>, String> {
    let journal = installs_path(&app)?;
    let states = state_paths(&app)?.1;
    tauri::async_runtime::spawn_blocking(move || {
        let a = install::recover(&journal)?;
        let b = charstate::recover(&states)?;
        let said: Vec<String> = [a, b].into_iter().flatten().collect();
        Ok((!said.is_empty()).then(|| said.join(" ")))
    })
    .await
    .map_err(|e| format!("Checking for an unfinished change stopped unexpectedly: {e}"))?
}

/// Whether a WoW client is running, so the page can ask for /reload after a change (and clear that
/// notice once the game has exited). `None` when Windows could not be asked.
#[tauri::command]
fn wow_status() -> Option<bool> {
    backup::wow_running()
}

/// What uninstalling these folders would remove (with the other folders of the same project) and
/// which installed addons require them. Nothing is changed.
#[tauri::command]
async fn plan_uninstall(app: AppHandle, folders: Vec<String>) -> Result<install::UninstallPlan, String> {
    let profile = saved_settings(&app)?.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || install::plan_uninstall(&PathBuf::from(&profile.folder), &profile.flavors, &folders))
        .await
        .map_err(|e| format!("Planning stopped unexpectedly: {e}"))?
}

/// Uninstalls exactly these folders (see `install::uninstall`). Allowed while WoW runs (then /reload).
#[tauri::command]
async fn uninstall_addons(app: AppHandle, folders: Vec<String>) -> Result<install::UninstallReport, String> {
    let settings = saved_settings(&app)?;
    let profile = settings.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let (backups, staging, journal) = (backup_root(&app, &settings)?, staging_root(&app)?, installs_path(&app)?);
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        let at = install::Places { addons: &addons, backups: &backups, staging: &staging, journal: &journal };
        install::uninstall(&at, &profile.id, &folders, addon_core::packages::now_unix())
    })
    .await
    .map_err(|e| format!("The uninstall stopped unexpectedly: {e}"))?
}

/// Deletes one backup (cannot be undone).
#[tauri::command]
fn delete_backup(app: AppHandle, id: String) -> Result<(), String> {
    let settings = saved_settings(&app)?;
    backup::delete(&backup_root(&app, &settings)?, &id)
}

/// What Clean up offers to delete (old automatic backups and staged files that are no longer needed).
#[tauri::command]
fn cleanup_plan(app: AppHandle) -> Result<Vec<install::CleanupItem>, String> {
    let settings = saved_settings(&app)?;
    let journal = install::Journal::load(&installs_path(&app)?)?;
    Ok(install::cleanup_plan(&backup_root(&app, &settings)?, &staging_root(&app)?, &journal, addon_core::packages::now_unix()))
}

/// Deletes the chosen Clean up items ("backup:<id>" / "staged:<id>"), each only if still offered.
#[tauri::command]
async fn cleanup_run(app: AppHandle, keys: Vec<String>) -> Result<install::CleanupReport, String> {
    let settings = saved_settings(&app)?;
    let (backups, staging, journal) = (backup_root(&app, &settings)?, staging_root(&app)?, installs_path(&app)?);
    tauri::async_runtime::spawn_blocking(move || install::cleanup_run(&backups, &staging, &journal, &keys, addon_core::packages::now_unix()))
        .await
        .map_err(|e| format!("Clean up stopped unexpectedly: {e}"))?
}

/// Reset app: closes the app's own browser, then removes the app's own files by name (settings,
/// sources, caches, journal, report, browser profile, staging). Backups and unknown files are kept.
#[tauri::command]
async fn reset_app(app: AppHandle, state: State<'_, CfState>) -> Result<reset::ResetReport, String> {
    let config = app.path().app_config_dir().map_err(|e| format!("Couldn't find the app's settings folder: {e}"))?;
    let data = app.path().app_data_dir().map_err(|e| format!("Couldn't find the app's data folder: {e}"))?;
    let journal = installs_path(&app)?;
    let sessions = state.take_sessions();
    tauri::async_runtime::spawn_blocking(move || {
        for (_, mut s) in sessions {
            if let Some(c) = s.close() {
                if !c.verified {
                    return Err(format!("The app's browser could not be closed for sure ({}), so nothing was reset.", c.text));
                }
            }
        }
        reset::reset(&[&config, &data], &journal)
    })
    .await
    .map_err(|e| format!("The reset stopped unexpectedly: {e}"))?
}

/// The file picker for addon ZIPs (several at once). Returns the chosen paths, or nothing.
#[tauri::command]
async fn browse_zips(app: AppHandle) -> Vec<String> {
    let dialog = app.dialog().file().set_title("Choose addon ZIP files").add_filter("ZIP archives", &["zip"]);
    tauri::async_runtime::spawn_blocking(move || {
        dialog
            .blocking_pick_files()
            .map(|list| list.into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

/// Copies a ZIP from this PC into staging and inspects it there (your file is only read), and says
/// what installing it would do. Nothing in the AddOns folder is changed.
#[tauri::command]
async fn stage_zip(app: AppHandle, path: String) -> Result<install::ZipPlan, String> {
    let settings = saved_settings(&app)?;
    let profile = settings.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let staging = staging_root(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        if !addons.is_dir() {
            return Err(format!("The AddOns folder doesn't exist: {}", addons.display()));
        }
        let staged = stage::stage_local(&PathBuf::from(&path), &staging, &addons, &profile.flavors, &profile.id, addon_core::packages::now_unix())?;
        Ok(install::plan_zip(&staged, &addons, &profile.flavors))
    })
    .await
    .map_err(|e| format!("Inspecting the file stopped unexpectedly: {e}"))?
}

fn state_paths(app: &AppHandle) -> Result<(PathBuf, PathBuf), String> {
    let data = app.path().app_data_dir().map_err(|e| format!("Couldn't find the app's data folder: {e}"))?;
    let config = app.path().app_config_dir().map_err(|e| format!("Couldn't find the app's settings folder: {e}"))?;
    Ok((data.join("state-backups"), config.join("states.json")))
}

fn active_addons(app: &AppHandle) -> Result<(PathBuf, Vec<String>), String> {
    let p = saved_settings(app)?.active_profile().clone();
    if p.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    Ok((PathBuf::from(p.folder), p.flavors))
}

/// The characters of the selected game (from its WTF\Account folder). Read-only.
#[tauri::command]
fn list_characters(app: AppHandle) -> Result<Vec<charstate::Character>, String> {
    Ok(charstate::characters(&active_addons(&app)?.0))
}

/// How each installed addon stands (enabled / disabled / not listed) for the chosen characters. Read-only.
#[tauri::command]
fn char_states(app: AppHandle, keys: Vec<String>) -> Result<Vec<charstate::AddonState>, String> {
    charstate::states(&active_addons(&app)?.0, &keys)
}

/// What enabling / disabling would change (with dependencies and the same project). Nothing is written.
#[tauri::command]
fn plan_state(app: AppHandle, keys: Vec<String>, folders: Vec<String>, enable: bool) -> Result<charstate::StatePlan, String> {
    let (addons, flavors) = active_addons(&app)?;
    charstate::plan(&addons, &flavors, &keys, &folders, enable)
}

/// Enables / disables (see `charstate::apply`): only the state word of existing lines, backups first.
#[tauri::command]
async fn apply_state(app: AppHandle, keys: Vec<String>, folders: Vec<String>, enable: bool) -> Result<charstate::StateReport, String> {
    let (addons, flavors) = active_addons(&app)?;
    let (backups, journal) = state_paths(&app)?;
    tauri::async_runtime::spawn_blocking(move || charstate::apply(&addons, &flavors, &keys, &folders, enable, &backups, &journal, addon_core::packages::now_unix()))
        .await
        .map_err(|e| format!("The change stopped unexpectedly: {e}"))?
}

/// The last enable / disable of the selected game that can be undone, if any.
#[tauri::command]
fn last_state(app: AppHandle) -> Result<Option<charstate::StateEntry>, String> {
    let (addons, _) = active_addons(&app)?;
    Ok(charstate::StateJournal::load(&state_paths(&app)?.1)?.last_done(&addons).cloned())
}

/// Undo last enable / disable (only files still exactly as the app left them).
#[tauri::command]
fn undo_state(app: AppHandle, id: String) -> Result<String, String> {
    let (addons, _) = active_addons(&app)?;
    charstate::undo(&state_paths(&app)?.1, &addons, &id)
}

/// What importing your AddonKeep data would bring over (its settings file is only read). Nothing is changed.
#[tauri::command]
fn import_plan(app: AppHandle) -> Result<addon_core::import::ImportPlan, String> {
    let saved = saved_settings(&app)?;
    let id = saved.active_profile().id.clone();
    let path = addon_core::import::default_path().ok_or("AddonKeep's data was not found on this PC (%APPDATA% has no WoWAddonManager folder).")?;
    let (overrides, _) = Overrides::load(&sources_path(&app)?);
    let cache = UpdateCache::load(&updates_path(&app)?);
    Ok(addon_core::import::plan(&path, &saved, &id, &overrides, &cache))
}

/// Imports the ticked sources and settings into THIS app's own files. AddonKeep's file is never written.
#[tauri::command]
fn import_apply(app: AppHandle, folders: Vec<String>, labels: Vec<String>) -> Result<addon_core::import::ImportReport, String> {
    let mut saved = saved_settings(&app)?;
    let id = saved.active_profile().id.clone();
    let path = addon_core::import::default_path().ok_or("AddonKeep's data was not found on this PC.")?;
    let (sources, updates) = (sources_path(&app)?, updates_path(&app)?);
    let (mut overrides, _) = Overrides::load(&sources);
    let mut cache = UpdateCache::load(&updates);
    let plan = addon_core::import::plan(&path, &saved, &id, &overrides, &cache);
    if plan.installation.is_none() {
        return Err(if plan.note.is_empty() { "No matching AddonKeep installation.".to_string() } else { plan.note });
    }
    let report = addon_core::import::apply(&plan, &folders, &labels, &id, &mut saved, &mut overrides, &mut cache);
    overrides.save(&sources)?;
    cache.save(&updates)?;
    if !report.settings_changed.is_empty() {
        let clean = settings::normalize(saved)?;
        settings::save(&settings_path(&app)?, &clean)?;
    }
    Ok(report)
}

#[tauri::command]
fn app_info(app: AppHandle) -> Result<addon_core::dto::AppInfo, String> {
    let settings = saved_settings(&app)?;
    let s = |r: Result<PathBuf, String>| r.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(addon_core::dto::AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        config_dir: s(app.path().app_config_dir().map_err(|e| e.to_string())),
        data_dir: s(app.path().app_data_dir().map_err(|e| e.to_string())),
        staging: s(staging_root(&app)),
        backups: s(backup_root(&app, &settings)),
        browser_profile: s(browser_profile_path(&app, BROWSER_PROFILE)),
        os: std::env::consts::OS.to_string(),
    })
}

/// Shows the app's own settings folder in the file manager (never the AddOns folder).
#[tauri::command]
fn open_data_folder(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_config_dir().map_err(|e| format!("Couldn't find the app's settings folder: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't open it: {e}"))?;
    launch(&dir.to_string_lossy())
}

/// Saves text the page built (the addon report) where the user chooses in a Save dialog. Returns the
/// chosen path, or nothing when the dialog was cancelled.
#[tauri::command]
async fn save_text(app: AppHandle, name: String, text: String) -> Result<Option<String>, String> {
    if text.len() > 5_000_000 {
        return Err("That report is too large to save.".to_string());
    }
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let dialog = app.dialog().file().set_title("Save report").set_file_name(safe).add_filter("Text file", &["txt"]);
    tauri::async_runtime::spawn_blocking(move || {
        let Some(picked) = dialog.blocking_save_file() else { return Ok(None) };
        let path = picked.into_path().map_err(|e| format!("Couldn't use that location: {e}"))?;
        std::fs::write(&path, text).map_err(|e| format!("Couldn't save the report: {e}"))?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| format!("Saving stopped unexpectedly: {e}"))?
}

/// Ends a run of update checks: the browser (if one was used) is closed and its shutdown verified.
/// Call it when a run is over, however it ended. Safe to call when no browser was started.
#[tauri::command]
async fn end_updates(app: AppHandle, state: State<'_, CfState>) -> Result<RunEnd, String> {
    let report_path = browser_report_path(&app)?;
    let sessions = state.take_sessions(); // pages that only joined the browser first, the one that started it last
    let shareds: Vec<Arc<Shared>> = state.lanes.iter().map(|l| l.shared.clone()).collect();
    tauri::async_runtime::spawn_blocking(move || {
        let mut out = RunEnd { cleanup: None, report: None };
        let mut text = String::new();
        let mut sightings = 0u32;
        let mut first = true;
        for (n, mut session) in sessions {
            let c = session.close();
            let ran = c.is_some(); // a browser really ran in this page
            sightings += c.as_ref().map(|c| c.window_sightings).unwrap_or(0);
            // a page whose browser could not be closed for sure is the one the page must report; otherwise the one that started it
            if out.cleanup.is_none() || c.as_ref().is_some_and(|c| !c.verified || c.processes > 0) {
                out.cleanup = c;
            }
            if ran {
                let head = if first { format!("AddonKeep {} - CurseForge browser report (page {})", env!("CARGO_PKG_VERSION"), n + 1) } else { format!("\nCurseForge browser report (page {})", n + 1) };
                first = false;
                text += &format!("{head}\n{}\n", session.report.join("\n")); // a run without a browser keeps the last real report
            }
        }
        for shared in shareds {
            shared.cancel.store(false, std::sync::atomic::Ordering::SeqCst);
            shared.set("idle", "");
        }
        if let Some(c) = out.cleanup.as_mut() {
            c.window_sightings = sightings;
        }
        if !text.is_empty() {
            if let Some(dir) = report_path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if std::fs::write(&report_path, text).is_ok() {
                out.report = Some(report_path.to_string_lossy().into_owned());
            }
        }
        out
    })
    .await
    .map_err(|e| format!("Closing the browser stopped unexpectedly: {e}"))
}

/// Stops the check that is running (it ends at its next step, even while waiting for a browser check).
#[tauri::command]
fn cancel_updates(state: State<'_, CfState>) {
    for l in &state.lanes {
        l.shared.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// What the browser is doing right now, for the page to show while a run is waiting.
#[tauri::command]
fn browser_status(state: State<'_, CfState>) -> Status {
    // a page showing the browser check is the one the user may have to look at; otherwise the first page that is doing something
    let all: Vec<Status> = state.lanes.iter().map(|l| l.shared.snapshot()).collect();
    all.iter().find(|s| s.state == "challenge").or_else(|| all.iter().find(|s| s.state != "idle")).or(all.first()).cloned().unwrap_or_default()
}

/// Your own Open browser / Continue in background click. Nothing else ever raises the window. Open browser brings
/// forward only the window that shows the browser check; Continue sends every window back.
#[tauri::command]
fn browser_window(state: State<'_, CfState>, show: bool) {
    let all: Vec<&Lane> = state.lanes.iter().collect();
    let challenged: Vec<&&Lane> = all.iter().filter(|l| l.shared.snapshot().state == "challenge" || l.shared.snapshot().shown).collect();
    if show {
        for l in challenged {
            l.shared.request_window(true);
        }
    } else {
        for l in all {
            l.shared.request_window(false);
        }
    }
}

/// Which browser would be used for CurseForge pages.
#[tauri::command]
fn browser_info(app: AppHandle) -> Result<BrowserInfo, String> {
    let saved = saved_settings(&app)?;
    Ok(match browser::find_browser(&saved.browser_path) {
        Some((path, name)) => BrowserInfo { found: true, name, chosen: !saved.browser_path.is_empty() && path.to_string_lossy() == saved.browser_path, path: path.to_string_lossy().into_owned() },
        None => BrowserInfo { found: false, name: String::new(), path: String::new(), chosen: false },
    })
}

/// Fetches the public addon catalogue when the saved copy is older than a day (only with internet access allowed).
/// Returns true when a new copy was saved, so the page scans again to use it.
#[tauri::command]
async fn refresh_catalogue(app: AppHandle) -> Result<bool, String> {
    let saved = saved_settings(&app)?;
    if !saved.allow_internet {
        return Ok(false);
    }
    let path = catalogue_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || addon_core::catalogue::refresh(&addon_core::discovery::index_client(), &path))
        .await
        .map_err(|e| format!("Loading the addon catalogue stopped unexpectedly: {e}"))?
}

/// Searches CurseForge (in the app's own browser) for one addon whose .toc names no project, the catalogue doesn't list
/// and you set nothing for. Returns the project name when one clear match was found and remembered. Searches each
/// addon once (a miss is tried again after a week). The page calls `end_updates` afterwards, like after checks.
#[tauri::command]
async fn find_source(app: AppHandle, state: State<'_, CfState>, folder: String, force: Option<bool>) -> Result<Option<String>, String> {
    let saved = saved_settings(&app)?;
    if !saved.allow_internet {
        return Ok(None);
    }
    let profile = saved.active_profile().clone();
    if profile.folder.is_empty() {
        return Ok(None);
    }
    let (sources, searched) = (sources_path(&app)?, cfsearch_path(&app)?);
    let (slot, shared) = state.lane(Some(0));
    let cfg = state.config(browser_profile_path(&app, BROWSER_PROFILE)?, saved.browser_path.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        addon_core::openpath::resolve(&addons, Some(&folder))?;
        let now = addon_core::packages::now_unix();
        let store = addon_core::cfsearch::Store::load(&searched);
        let a = addon_core::scan::scan_one(&addons, &folder, &profile.flavors);
        if a.curse_id.is_some() || Overrides::load(&sources).0.get(&profile.id, &folder).is_some() || (!force.unwrap_or(false) && !store.due(&profile.id, &folder, now)) {
            return Ok(None);
        }
        if pass_open() {
            return Err(PASS_OPEN_TEXT.to_string());
        }
        if cf_blocked() {
            return Err(cf_block_text());
        }
        let title = a.title.clone().unwrap_or_else(|| folder.clone());
        let mut guard = slot.lock().map_err(|_| "The browser session stopped unexpectedly.".to_string())?;
        let session = guard.get_or_insert_with(|| Session::new(cfg, shared));
        match addon_core::cfsearch::find_project_as(session, addon_core::curseforge::SITE, &title, a.author.as_deref(), Some(&folder)) {
            Ok(Some((id, name))) => {
                addon_core::cfsearch::Store::remember(&searched, &profile.id, &folder, addon_core::cfsearch::Entry { id: Some(id), name: name.clone(), at: now })?;
                Ok(Some(name))
            }
            Ok(None) => {
                addon_core::cfsearch::Store::remember(&searched, &profile.id, &folder, addon_core::cfsearch::Entry { id: None, name: String::new(), at: now })?;
                Ok(None)
            }
            Err(e) => {
                let text = update::cf_error_text(e, addon_core::cfcheck::CHALLENGE_TIMEOUT.as_secs());
                note_cf_error(&text);
                Err(text)
            }
        }
    })
    .await
    .map_err(|e| format!("The search stopped unexpectedly: {e}"))?
}

/// What WoWInterface's list says about the folder of one addon: every addon that ships that folder, and the one that is
/// clear enough to use without asking. Fetches the complete list when the saved copy is older than a day (or `refresh`).
#[tauri::command]
async fn wowi_lookup(app: AppHandle, folder: String, refresh: Option<bool>) -> Result<addon_core::wowi::Lookup, String> {
    let saved = saved_settings(&app)?;
    if !saved.allow_internet {
        return Err("Internet access is turned off in Settings.".to_string());
    }
    let profile = saved.active_profile().clone();
    if profile.folder.is_empty() {
        return Err("This game has no AddOns folder yet.".to_string());
    }
    let path = wowi_list_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let addons = PathBuf::from(&profile.folder);
        addon_core::openpath::resolve(&addons, Some(&folder))?;
        let addon = addon_core::scan::scan_one(&addons, &folder, &profile.flavors);
        let list = addon_core::wowi::List::ensure(&Client::wowi_list(), &path, addon_core::packages::now_unix(), refresh.unwrap_or(false))?;
        let candidates = addon_core::wowi::candidates(&list, &folder, addon.title.as_deref().unwrap_or(&folder));
        Ok(addon_core::wowi::Lookup { clear: addon_core::wowi::clear_match(&candidates), candidates })
    })
    .await
    .map_err(|e| format!("The WoWInterface lookup stopped unexpectedly: {e}"))?
}

/// Every browser on this PC, for the picker in Settings (Firefox listed as not usable).
#[tauri::command]
fn list_browsers() -> Vec<browser::Installed> {
    browser::installed_browsers()
}

/// Shows the file picker for a program (the browser). Returns the chosen file, or nothing.
#[tauri::command]
async fn browse_program(app: AppHandle, title: Option<String>) -> Option<String> {
    let dialog = app.dialog().file().set_title(title.unwrap_or_else(|| "Choose your browser".to_string()));
    tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file().and_then(|picked| picked.into_path().ok()).map(|path| path.to_string_lossy().into_owned()))
        .await
        .ok()
        .flatten()
}

/// Goes back to the source named in the addon's .toc (removes your choice).
#[tauri::command]
fn clear_source(app: AppHandle, folder: String) -> Result<(), String> {
    let profile = saved_settings(&app)?.active_profile().id.clone();
    let path = sources_path(&app)?;
    let (mut overrides, _) = Overrides::load(&path);
    overrides.clear(&profile, &folder);
    overrides.save(&path)
}

fn main() {
    tauri::Builder::default()
        .manage(CfState::new())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            load_settings,
            save_settings,
            scan_folder,
            list_backups,
            create_backup,
            verify_backup,
            restore_backup,
            browse_folder,
            open_folder,
            open_source,
            set_source,
            clear_source,
            check_update,
            end_updates,
            cancel_updates,
            browser_status,
            browser_window,
            browser_info,
            list_browsers,
            refresh_catalogue,
            wowi_lookup,
            pass_check_open,
            pass_check_status,
            clear_cf_block,
            find_source,
            browse_program,
            stage_update,
            list_staged,
            discard_staged,
            open_staging,
            install_staged,
            undo_install,
            list_installs,
            recover_installs,
            wow_status,
            app_info,
            open_data_folder,
            save_text,
            import_plan,
            import_apply,
            list_characters,
            char_states,
            plan_state,
            apply_state,
            last_state,
            undo_state,
            browse_zips,
            stage_zip,
            find_installations,
            client_info,
            plan_uninstall,
            uninstall_addons,
            delete_backup,
            cleanup_plan,
            cleanup_run,
            reset_app
        ])
        .build(tauri::generate_context!())
        .expect("the AddonKeep window failed to start")
        .run(|handle, event| {
            // Leaving the app never leaves the app's own browser running.
            if let RunEvent::Exit = event {
                if let Some(state) = handle.try_state::<CfState>() {
                    for (_, mut session) in state.take_sessions() {
                        session.close();
                    }
                }
            }
        });
}
