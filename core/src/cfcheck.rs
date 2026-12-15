//! Reading a CurseForge project's public file list in the app's own browser, one page at a time.
//!
//! One browser is started for a whole "Check for updates" run and closed (and verified closed)
//! at the end. Projects are read one after the other, with a pause between page loads. If
//! CurseForge shows its browser check, the app WAITS and says so; it never clicks or fills in a
//! check, and never brings the window forward by itself. Every page must show the Project ID of
//! the addon's source, or nothing from it is used.

use crate::browser::{self, Browser, Cleanup};
use crate::curseforge::{self as cf, Release, Target};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const LOAD_TIMEOUT: Duration = Duration::from_secs(45);
pub const EMPTY_WAIT: f64 = 6.0;
/// How long a browser check is waited for while nobody has opened the window. Once the user opens it, the wait
/// restarts and lasts three times as long (1.0.12; it was 240 s for everyone, which stalled whole runs; 60 s until 1.0.16).
pub const CHALLENGE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a page waits for the page that is starting the shared browser.
const HOST_WAIT: Duration = Duration::from_secs(90);
/// Only one download at a time: the browser has one download folder setting for all its windows.
static DOWNLOAD_GATE: Mutex<()> = Mutex::new(());
pub const MAX_PAGES_FILTERED: u32 = 3;
pub const MAX_PAGES_ALL: u32 = 2;
pub const MAX_DETAILS: u32 = 4;
pub const MAX_LOADS: u32 = 9;

/// What the page shows about the browser while a run uses it.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Status {
    /// "idle", "starting", "reading", "challenge", "closing".
    pub state: String,
    pub text: String,
    /// The window is up because you asked for it.
    pub shown: bool,
    /// The last verified close, for the report.
    pub cleanup: Option<Cleanup>,
}

/// Things other threads need while a check is running: the cancel flag, the status, and your
/// Open browser click. (The session itself is busy while it works.)
#[derive(Default)]
pub struct Shared {
    pub cancel: AtomicBool,
    pub status: Mutex<Status>,
    wanted: Mutex<Option<bool>>,
}

impl Shared {
    pub fn set(&self, state: &str, text: &str) {
        let mut s = self.status.lock().unwrap();
        s.state = state.to_string();
        s.text = text.to_string();
    }
    pub fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    /// Your own Open browser / Continue in background click. Applied at the session's next step.
    pub fn request_window(&self, shown: bool) {
        *self.wanted.lock().unwrap() = Some(shown);
    }
}

/// What ending a run tells the page: how the browser was closed, and where the report is.
#[derive(Debug, Clone, Serialize, Default)]
pub struct RunEnd {
    pub cleanup: Option<Cleanup>,
    pub report: Option<String>,
}

/// Which browser would be used for CurseForge pages.
#[derive(Debug, Clone, Serialize)]
pub struct BrowserInfo {
    pub found: bool,
    pub name: String,
    pub path: String,
    /// True when the program is the one chosen in Settings rather than found automatically.
    pub chosen: bool,
}

#[derive(Debug)]
pub enum CfError {
    /// The browser could not be started or stopped answering.
    Browser(String),
    ChallengeTimeout,
    Cancelled,
    /// The page shows another project than the addon's source.
    WrongProject(String),
    /// A page loaded (no browser check) but its content was not recognised.
    Unreadable(String),
    /// No CurseForge project ID to verify the page against.
    NoId,
    /// The file could not be downloaded (refused address, too big, no download began, ...).
    Download(String),
}

/// A downloaded file as the browser left it (named by the browser, not by the web).
#[derive(Debug, Clone)]
pub struct Downloaded {
    pub path: PathBuf,
    pub url: String,
    pub bytes: u64,
    /// The name of the file on its page.
    pub file_name: String,
}

/// Where a download may really come from: CurseForge's own file hosts over https (or, in tests,
/// the fake site's own address).
pub fn download_host_allowed(url: &str, base: &str) -> bool {
    let Some((scheme, host, _)) = browser::url_parts(url) else { return false };
    let site = browser::url_parts(base);
    if site.as_ref().is_some_and(|(s, h, _)| *s == scheme && *h == host && base != cf::SITE) {
        return true; // only a test base is accepted this way
    }
    scheme == "https" && ["forgecdn.net", "curseforge.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

pub const DOWNLOAD_START_WAIT: Duration = Duration::from_secs(45);
pub const DOWNLOAD_TOTAL_WAIT: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub struct Config {
    /// The site to read. Only tests change this.
    pub base: String,
    pub profile: PathBuf,
    pub saved_browser: String,
    pub poll: Duration,
    pub pause: Duration,
    pub load_timeout: Duration,
    pub challenge_timeout: Duration,
    /// How long to wait for a download to begin after its address was opened.
    pub download_wait: Duration,
    /// Set when several pages share one browser: the first page to need it starts it, the others open a window in it.
    pub host: Option<Arc<browser::HostCell>>,
}

impl Config {
    pub fn new(profile: PathBuf, saved_browser: String) -> Config {
        Config { base: cf::SITE.to_string(), profile, saved_browser, poll: Duration::from_millis(250), pause: Duration::from_millis(500), load_timeout: LOAD_TIMEOUT, challenge_timeout: CHALLENGE_TIMEOUT, download_wait: DOWNLOAD_START_WAIT, host: None }
    }
}

pub struct Read {
    pub slug: String,
    pub project_name: String,
    pub releases: Vec<Release>,
    pub notes: Vec<String>,
}

pub struct Session {
    cfg: Config,
    shared: Arc<Shared>,
    browser: Option<Browser>,
    pub loads: u32,
    pub challenge_seconds: f64,
    started: Instant,
    pub report: Vec<String>,
    /// A browser check did not clear in this run: every later page fails at once instead of waiting again (1.0.14).
    pub blocked: bool,
    /// This session started the (shared) browser, so closing it ends the browser for every page.
    pub owner: bool,
}

impl Session {
    pub fn new(cfg: Config, shared: Arc<Shared>) -> Session {
        shared.cancel.store(false, Ordering::SeqCst);
        Session { cfg, shared, browser: None, owner: false, loads: 0, challenge_seconds: 0.0, started: Instant::now(), blocked: false, report: vec!["cookies/credentials: never read, never written here; the app uses a separate browser profile".into()] }
    }

    fn log(&mut self, text: impl Into<String>) {
        self.report.push(format!("[{:6.1}s] {}", self.started.elapsed().as_secs_f64(), text.into()));
    }

    pub fn browser_name(&self) -> String {
        self.browser.as_ref().map(|b| b.name.clone()).unwrap_or_default()
    }

    pub fn browser_mut(&mut self) -> Option<&mut Browser> {
        self.browser.as_mut()
    }

    fn ensure(&mut self) -> Result<(), CfError> {
        if self.browser.is_some() {
            return Ok(());
        }
        let Some(cell) = self.cfg.host.clone() else { return self.start_own(None) };
        let deadline = Instant::now() + HOST_WAIT;
        loop {
            match cell.claim() {
                browser::Claim::Start => return self.start_own(Some(cell)),
                browser::Claim::Attach(host) => return self.attach_to(&host),
                browser::Claim::Failed(text) => return Err(CfError::Browser(text)),
                browser::Claim::Wait => {
                    if self.cancelled() {
                        self.shared.set("idle", "");
                        return Err(CfError::Cancelled);
                    }
                    if Instant::now() > deadline {
                        return Err(CfError::Browser("the browser did not finish starting in time".to_string()));
                    }
                    self.shared.set("starting", "Waiting for the browser to start in the background\u{2026}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    /// Opens a window of this page in the browser another page started.
    fn attach_to(&mut self, host: &browser::Host) -> Result<(), CfError> {
        let mut b = Browser::new(host.path.clone(), host.name.clone(), self.cfg.profile.clone());
        let r = b.attach(host);
        self.report.extend(b.trace.drain(..));
        match r {
            Ok(()) => {
                self.log(format!("joined the browser ({}), own window in the background ({})", b.name, b.background_mode));
                self.browser = Some(b);
                self.shared.set("reading", "");
                Ok(())
            }
            Err(e) => {
                self.log(format!("could not open a window in the running browser: {e}"));
                self.shared.set("idle", "");
                Err(CfError::Browser(format!("could not open a window in the running browser ({e})")))
            }
        }
    }

    /// Starts the browser (this page then owns it). With a cell, the answer is published for the other pages.
    fn start_own(&mut self, cell: Option<Arc<browser::HostCell>>) -> Result<(), CfError> {
        let r = self.start_browser();
        if let Some(c) = &cell {
            match &r {
                Ok(()) => match self.browser.as_ref().and_then(|b| b.host()) {
                    Some(h) => {
                        self.owner = true;
                        c.ready(h);
                    }
                    None => c.reset(),
                },
                Err(CfError::Cancelled) => c.reset(),
                Err(e) => c.failed(match e {
                    CfError::Browser(t) => t.clone(),
                    other => format!("{other:?}"),
                }),
            }
        }
        r
    }

    fn start_browser(&mut self) -> Result<(), CfError> {
        let list = browser::browsers_to_try(&self.cfg.saved_browser);
        if list.is_empty() {
            return Err(CfError::Browser(browser::NO_BROWSER.to_string()));
        }
        let mut tried: Vec<String> = Vec::new();
        for (path, name) in list {
            if self.cancelled() {
                self.shared.set("idle", "");
                return Err(CfError::Cancelled);
            }
            self.shared.set("starting", &format!("Starting {name} in the background, with the app's own profile (not your everyday one)\u{2026}"));
            let mut b = Browser::new(path.clone(), name.clone(), self.cfg.profile.clone());
            match b.start() {
                Ok(()) => {
                    self.log(format!("browser: {} ({}); started in the background ({}); process tracking: {}", b.name, b.version, b.background_mode, b.process_method()));
                    self.report.extend(b.trace.drain(..));
                    self.browser = Some(b);
                    self.shared.set("reading", "");
                    return Ok(());
                }
                Err(e) => {
                    let c = b.close(true); // whatever did start is closed and verified
                    self.report.extend(b.trace.drain(..));
                    self.log(format!("{name} ({}) failed to start: {e}; {}; trying the next browser if there is one", path.display(), c.text));
                    let short = e.split(". ").next().unwrap_or(&e).trim_end_matches('.').to_string();
                    tried.push(format!("{name} ({short})"));
                }
            }
        }
        self.shared.set("idle", "");
        let only_edge = tried.iter().all(|t| t.starts_with("Microsoft Edge"));
        let firefox = if browser::has_firefox() { " Firefox is installed but can't be used: AddonKeep needs a Chromium-based browser." } else { "" };
        Err(CfError::Browser(if only_edge {
            format!(
                "AddonKeep needs Chrome or Brave for CurseForge. The only browser it found is Microsoft Edge, which comes with Windows, and it wouldn't start ({}).{firefox} Install Chrome or Brave: you don't have to use it yourself, AddonKeep runs it hidden with its own profile and never touches your everyday browser",
                tried.first().map(|t| t.trim_start_matches("Microsoft Edge (").trim_end_matches(')')).unwrap_or("")
            )
        } else {
            format!(
                "no browser could be started for the CurseForge checks. Tried: {}.{firefox} Choose another browser in Settings > Browser for CurseForge, or install Chrome or Brave. On a work or school PC a policy may block the connection the app uses",
                tried.join("; ")
            )
        }))
    }

    /// Applies your Open browser / Continue in background click. Called between steps.
    fn tick(&mut self) {
        let wanted = self.shared.wanted.lock().unwrap().take();
        let Some(show) = wanted else { return };
        if let Some(b) = self.browser.as_mut() {
            if show != b.window_shown && b.set_window(show) {
                self.shared.status.lock().unwrap().shown = show;
                self.log(if show { "window shown at your request" } else { "window back in the background at your request" });
            }
        }
    }

    fn cancelled(&self) -> bool {
        self.shared.cancel.load(Ordering::SeqCst)
    }

    fn sleep_checking(&mut self, total: Duration) -> Result<(), CfError> {
        let end = Instant::now() + total;
        while Instant::now() < end {
            if self.cancelled() {
                return Err(CfError::Cancelled);
            }
            self.tick();
            std::thread::sleep(Duration::from_millis(50).min(total));
        }
        Ok(())
    }

    /// True when a browser check has been waited for long enough: `limit` since it appeared, or three times that
    /// since the user last opened the window (`opened` remembers when).
    fn challenge_expired(&self, since: Instant, opened: &mut Option<Instant>, was_shown: &mut bool) -> bool {
        let shown = self.shared.status.lock().unwrap().shown;
        if shown && !*was_shown {
            *opened = Some(Instant::now());
        }
        *was_shown = shown;
        match opened {
            Some(t) => t.elapsed() > self.cfg.challenge_timeout * 3,
            None => since.elapsed() > self.cfg.challenge_timeout,
        }
    }

    /// Loads a page and waits until `ready(snapshot, seconds_shown)` is true. Waits for you if a
    /// browser check is shown.
    pub fn open(&mut self, url: &str, ready: &dyn Fn(&Value, f64) -> bool) -> Result<Value, CfError> {
        if self.blocked {
            return Err(CfError::ChallengeTimeout);
        }
        self.ensure()?;
        if self.loads > 0 {
            let pause = self.cfg.pause;
            self.sleep_checking(pause)?;
        }
        self.loads += 1;
        let short = url.strip_prefix(&self.cfg.base).unwrap_or(url).to_string();
        self.log(format!("GET {short}"));
        self.browser.as_mut().unwrap().navigate(url).map_err(CfError::Browser)?;
        let (mut challenge_since, mut shown_since, mut last_state, mut announced) = (None::<Instant>, Instant::now(), String::new(), false);
        let (mut opened, mut was_shown) = (None::<Instant>, false);
        loop {
            if self.cancelled() {
                self.shared.set("reading", "");
                return Err(CfError::Cancelled);
            }
            self.tick();
            std::thread::sleep(self.cfg.poll);
            let snap = self.browser.as_mut().unwrap().evaluate(cf::SNAPSHOT_JS).map_err(CfError::Browser)?;
            if !snap.is_object() {
                continue;
            }
            let challenged = cf::is_challenge(&snap);
            let state = format!(
                "title=\"{}\" ready={} challenge={challenged} rows={} project={} showing={}",
                snap["title"].as_str().unwrap_or("").chars().take(60).collect::<String>(),
                snap["ready"].as_str().unwrap_or(""),
                snap["rows"].as_array().map(|r| r.len()).unwrap_or(0),
                snap["projectId"].as_str().filter(|p| !p.is_empty()).unwrap_or("-"),
                snap["showing"]
            );
            if state != last_state {
                self.log(format!("   {state}"));
                last_state = state;
            }
            if challenged {
                let since = *challenge_since.get_or_insert_with(Instant::now);
                if !announced {
                    announced = true;
                    self.log("   browser check detected - waiting for it to clear (nothing is clicked for you)");
                    self.shared.set("challenge", &format!("CurseForge is showing its browser check. If it does not pass within about {} seconds, CurseForge is skipped for this run and everything else carries on. You can click Open browser and tick the box yourself; nothing is clicked for you.", self.cfg.challenge_timeout.as_secs()));
                }
                if self.challenge_expired(since, &mut opened, &mut was_shown) {
                    self.log("   the browser check did not clear in time; the window was never brought forward by the app");
                    self.shared.set("reading", "");
                    self.blocked = true;
                    return Err(CfError::ChallengeTimeout);
                }
                continue;
            }
            if let Some(since) = challenge_since.take() {
                announced = false;
                let waited = since.elapsed().as_secs_f64();
                self.challenge_seconds += waited;
                self.log(format!("   browser check passed after {waited:.0} seconds"));
                self.shared.set("reading", "");
                shown_since = Instant::now();
            }
            if ready(&snap, shown_since.elapsed().as_secs_f64()) {
                return Ok(snap);
            }
            if shown_since.elapsed() > self.cfg.load_timeout {
                let lines: Vec<String> = snap["lines"].as_array().map(|l| l.iter().filter_map(|x| x.as_str()).take(40).map(|s| format!("      | {s}")).collect()).unwrap_or_default();
                self.report.push("      page lines:".into());
                self.report.extend(lines);
                return Err(CfError::Unreadable(snap["title"].as_str().unwrap_or("").chars().take(80).collect()));
            }
        }
    }

    fn verify(snap: &Value, project_id: &str) -> Result<(), CfError> {
        let shown = snap["projectId"].as_str().unwrap_or("");
        if shown == project_id {
            return Ok(());
        }
        Err(CfError::WrongProject(format!(
            "{}, but this addon's source is project {project_id}. Nothing from it was used.",
            if shown.is_empty() { "The page shows no project ID".to_string() } else { format!("The page shows project ID {shown}") }
        )))
    }

    /// The site's own /projects/<id> address leads to the project page.
    fn find_slug(&mut self, project_id: &str) -> Result<String, CfError> {
        let url = format!("{}/projects/{project_id}", self.cfg.base);
        let snap = self.open(&url, &|snap, _| cf::slug_of_path(snap["path"].as_str().unwrap_or("")).is_some() && snap["ready"] == "complete")?;
        Self::verify(&snap, project_id)?;
        cf::slug_of_path(snap["path"].as_str().unwrap_or("")).ok_or_else(|| CfError::Unreadable(String::new()))
    }

    /// Finds the newest releases of one project that fit the game. `known_slug` is the page name
    /// remembered from before (the page is verified by its Project ID anyway).
    pub fn read_project(&mut self, project_id: &str, known_slug: Option<&str>, target: &Target) -> Result<Read, CfError> {
        if project_id.is_empty() || !project_id.chars().all(|c| c.is_ascii_digit()) {
            return Err(CfError::NoId);
        }
        self.report.push(String::new());
        self.report.push(format!("=== project {project_id}  {}   search: {}", known_slug.unwrap_or("(page name not known yet)"), target.scope()));
        let before = self.loads;
        let slug = match known_slug.filter(|s| cf::valid_slug(s)) {
            Some(s) => s.to_string(),
            None => self.find_slug(project_id)?,
        };
        let read = self.search(&slug, project_id, target)?;
        self.log(format!("RESULT: OK - {} files read, {} pages loaded", read.releases.len(), self.loads - before));
        Ok(read)
    }

    fn search(&mut self, slug: &str, project_id: &str, target: &Target) -> Result<Read, CfError> {
        let version = target.version().map_err(|_| CfError::Unreadable(String::new())).ok().flatten();
        let flavor = target.flavor();
        let alpha = false;
        let mut queries: Vec<(String, Option<String>, Option<u32>, u32)> = Vec::new();
        if let Some(v) = version.filter(|v| v.2.is_some()) {
            let text = format!("{}.{}.{}", v.0, v.1, v.2.unwrap());
            queries.push((format!("game version {text}"), Some(text), None, MAX_PAGES_FILTERED));
        }
        if flavor.is_some() {
            if let Some(t) = cf::type_id(&target.game) {
                queries.push((format!("flavor {}", flavor.unwrap()), None, Some(t), MAX_PAGES_FILTERED));
            }
        }
        queries.push(("all files".into(), None, None, MAX_PAGES_ALL));

        let mut merged: Vec<Release> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let (mut details, mut loads) = (MAX_DETAILS, 0u32);
        let mut project_name = String::new();
        let base = self.cfg.base.clone();
        for (label, ver, tid, max_pages) in &queries {
            let mut read = 0;
            let mut found = None::<Release>;
            for page in 1..=*max_pages {
                if loads >= MAX_LOADS {
                    break;
                }
                loads += 1;
                let url = cf::list_url(&base, slug, page, ver.as_deref(), *tid, alpha);
                let slug_s = slug.to_string();
                let snap = self.open(&url, &|snap, shown| {
                    if snap["ready"] != "complete" {
                        return false;
                    }
                    let title = snap["title"].as_str().unwrap_or("").to_lowercase();
                    if title.contains("404") || title.contains("not found") {
                        return true; // the identity check below refuses it
                    }
                    !cf::parse_rows(snap["rows"].as_array().map(|v| v.as_slice()).unwrap_or(&[]), &slug_s).is_empty() || (snap["projectId"].as_str().is_some_and(|p| !p.is_empty()) && shown >= EMPTY_WAIT)
                })?;
                Self::verify(&snap, project_id)?;
                let title = snap["title"].as_str().unwrap_or("");
                project_name = title.split(" - Files").next().unwrap_or(title).trim().to_string();
                let rows = snap["rows"].as_array().cloned().unwrap_or_default();
                let page_releases = cf::parse_rows(&rows, slug);
                let fresh: Vec<Release> = page_releases.iter().filter(|r| !merged.iter().any(|m| m.id == r.id)).cloned().collect();
                for item in rows.iter().filter(|i| !i["aside"].as_bool().unwrap_or(false)).take(4) {
                    let text: String = item["text"].as_str().unwrap_or("").split('\n').collect::<Vec<_>>().join(" | ");
                    self.report.push(format!("      row [{}] <{}> {}", item["id"].as_str().unwrap_or(""), item["tag"].as_str().unwrap_or(""), text.chars().take(200).collect::<String>()));
                }
                if page > 1 && fresh.is_empty() {
                    break; // the site ignored the page number
                }
                read += page_releases.len();
                merged.extend(fresh);
                if page_releases.is_empty() {
                    break;
                }
                let (hit, stop) = self.first_compatible(&page_releases, &mut merged, slug, project_id, target, &mut details, &mut loads)?;
                found = hit;
                if found.is_some() || stop {
                    break;
                }
                let showing = snap["showing"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).collect::<Vec<_>>()).unwrap_or_default();
                if showing.len() < 3 || showing[1] >= showing[2] {
                    break; // that was the last page
                }
            }
            if read > 0 {
                notes.push(if ver.is_some() || tid.is_some() { format!("{read} files read from the list filtered by {label}") } else { format!("{read} newest files read from the unfiltered list") });
            } else if ver.is_some() || tid.is_some() {
                notes.push(format!("the list filtered by {label} was empty"));
            }
            self.log(format!("   search \"{label}\": {read} files{}", match &found { Some(f) => format!(", compatible: \"{}\"", f.name), None => ", nothing compatible".into() }));
            if found.is_some() || (read > 0 && version.is_none() && flavor.is_none()) {
                break;
            }
        }
        if merged.iter().all(|r| !r.date.is_empty()) {
            merged.sort_by(|a, b| b.date.cmp(&a.date)); // stable within a day
        }
        let name = self.browser_name();
        let mut out = vec![format!("Read from the rendered pages in a real {name} window. Project on page: \"{project_name}\", project ID {project_id} (matches the addon's source).")];
        if !notes.is_empty() {
            out.push(format!("Searched: {}.", notes.join("; ")));
        }
        let opened = MAX_DETAILS - details;
        if opened > 0 {
            out.push(format!("{opened} file detail page(s) opened to read game-version lists the file table abbreviates."));
        }
        let any_partial = merged.iter().any(|r| r.partial && target.allows(&r.channel));
        if any_partial && !merged.iter().any(|r| !r.partial && cf::judge(r, target).0 == cf::Fit::Compatible) {
            out.push(format!("Some files still have an abbreviated game-version list that was not opened (limit of {MAX_DETAILS} detail pages per project); they are not counted as compatible."));
        }
        Ok(Read { slug: slug.to_string(), project_name, releases: merged, notes: out })
    }

    /// (release or None, stop). Walks the page newest-first; a file whose version list is
    /// abbreviated gets its own page opened instead of being guessed. stop = the game can't be
    /// judged at all.
    #[allow(clippy::too_many_arguments)]
    fn first_compatible(&mut self, page: &[Release], merged: &mut [Release], slug: &str, project_id: &str, target: &Target, details: &mut u32, loads: &mut u32) -> Result<(Option<Release>, bool), CfError> {
        for cand in page {
            let Some(idx) = merged.iter().position(|m| m.id == cand.id) else { continue };
            if !target.allows(&merged[idx].channel) {
                continue;
            }
            let (mut fit, _) = cf::judge(&merged[idx], target);
            if fit == cf::Fit::NeedSettings {
                return Ok((None, true));
            }
            if fit == cf::Fit::CantTell && merged[idx].partial {
                if *details == 0 || *loads >= MAX_LOADS {
                    continue;
                }
                *details -= 1;
                *loads += 1;
                self.resolve(&mut merged[idx], slug, project_id)?;
                fit = cf::judge(&merged[idx], target).0;
            }
            if fit == cf::Fit::Compatible {
                return Ok((Some(merged[idx].clone()), false));
            }
        }
        Ok((None, false))
    }

    /// Replaces an abbreviated version list by the one on the file's own page.
    fn resolve(&mut self, release: &mut Release, slug: &str, project_id: &str) -> Result<(), CfError> {
        let id = release.id.clone();
        let url = format!("{}/wow/addons/{slug}/files/{id}", self.cfg.base);
        let id2 = id.clone();
        let snap = match self.open(&url, &|snap, _| {
            let lines: Vec<String> = snap["lines"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            snap["ready"] == "complete" && cf::parse_detail(&lines, &id2).is_some()
        }) {
            Ok(s) => s,
            Err(CfError::Unreadable(_)) => {
                self.log(format!("   file {id}: detail page not understood - its versions stay unknown"));
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        Self::verify(&snap, project_id)?;
        let lines: Vec<String> = snap["lines"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        if let Some(d) = cf::parse_detail(&lines, &id) {
            self.log(format!("   file {id} \"{}\": full list from its page: {}", release.name, d.versions.join(", ")));
            release.versions = d.versions;
            if !d.flavors.is_empty() {
                release.flavors = d.flavors;
            }
            if release.channel.is_empty() && !d.channel.is_empty() {
                release.channel = d.channel;
            }
            release.partial = false;
        }
        Ok(())
    }

    /// Downloads one file of a project into `dest` (a folder the app owns). The file's own page is
    /// opened first and must show this project's ID and this file's ID; only then is the page's
    /// Download address opened, and the browser may only fetch from CurseForge's file hosts and up
    /// to `max` bytes. The file is left under the name the browser gave it; nothing is opened or run.
    pub fn download_file(&mut self, slug: &str, project_id: &str, file_id: &str, dest: &std::path::Path, max: u64) -> Result<Downloaded, CfError> {
        let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        if !cf::valid_slug(slug) || !digits(project_id) || !digits(file_id) {
            return Err(CfError::Download("That file's address is not in the expected form.".into()));
        }
        self.report.push(String::new());
        self.report.push(format!("=== download: project {project_id} ({slug}), file {file_id}"));
        // 1. the file's own page: right project, right file
        let page = format!("{}/wow/addons/{slug}/files/{file_id}", self.cfg.base);
        let id = file_id.to_string();
        let snap = self.open(&page, &|snap, _| {
            let lines: Vec<String> = snap["lines"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            snap["ready"] == "complete" && cf::parse_detail(&lines, &id).is_some()
        })?;
        Self::verify(&snap, project_id)?;
        let title = snap["title"].as_str().unwrap_or("");
        let file_name = title.split(" - ").next().unwrap_or(title).trim().to_string();
        // 2. start the download from the page's OWN Download link (never an address the app builds)
        let base = self.cfg.base.clone();
        let links: Vec<Value> = match self.browser.as_mut().unwrap().evaluate(cf::DOWNLOAD_LINKS_JS) {
            Ok(Value::Array(a)) => a,
            Ok(_) => Vec::new(),
            Err(e) => return Err(CfError::Browser(e)),
        };
        for l in links.iter().take(6) {
            self.log(format!("   page link: {} -> {}", l["text"].as_str().unwrap_or(""), l["path"].as_str().unwrap_or("")));
        }
        let Some(url) = cf::pick_download_link(&links, slug, file_id) else {
            self.log("download: the file's page shows no Download link for this file");
            return Err(CfError::Download("The file's page shows no Download link for this file, so nothing was downloaded. CurseForge may have changed its page.".into()));
        };
        if !download_host_allowed(&url, &base) {
            self.log(format!("download: the page's Download link points to a host that is not allowed ({})", browser::url_parts(&url).map(|p| p.1).unwrap_or_default()));
            return Err(CfError::Download("The page's Download link does not point to CurseForge, so it was not used.".into()));
        }
        self.log("download: opening the page's Download link".to_string());
        // one download at a time across the pages of a shared browser (it has one download folder setting); held until this returns
        let _gate = DOWNLOAD_GATE.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.set("reading", "Waiting for the download to begin\u{2026}");
        self.browser.as_mut().unwrap().start_download(&url, dest).map_err(CfError::Download)?;
        let allowed = move |u: &str| download_host_allowed(u, &base);
        let (mut since, mut last_check, mut began) = (Instant::now(), Instant::now(), false);
        let total_limit = Instant::now() + DOWNLOAD_TOTAL_WAIT;
        let mut challenge_since = None::<Instant>;
        let (mut opened, mut was_shown) = (None::<Instant>, false);
        loop {
            if self.cancelled() {
                self.browser.as_mut().unwrap().abandon_download();
                self.shared.set("reading", "");
                return Err(CfError::Cancelled);
            }
            self.tick();
            let state = match self.browser.as_mut().unwrap().poll_download(max, &allowed) {
                Ok(s) => s,
                Err(e) => {
                    self.log(format!("download failed: {e}"));
                    self.shared.set("reading", "");
                    return Err(CfError::Download(e));
                }
            };
            match state {
                browser::DownloadState::Done { path, url, bytes } => {
                    self.shared.set("reading", "");
                    self.log(format!("download OK: {bytes} bytes"));
                    return Ok(Downloaded { path, url, bytes, file_name });
                }
                browser::DownloadState::Running { received, total } => {
                    began = true;
                    let mb = |n: u64| format!("{:.1}", n as f64 / 1_000_000.0);
                    self.shared.set("reading", &match total {
                        Some(t) => format!("Downloading {} of {} MB\u{2026}", mb(received), mb(t)),
                        None => format!("Downloading {} MB\u{2026}", mb(received)),
                    });
                    if Instant::now() > total_limit {
                        self.browser.as_mut().unwrap().abandon_download();
                        return Err(CfError::Download("The download took longer than 10 minutes and was stopped.".into()));
                    }
                }
                browser::DownloadState::Waiting => {
                    if !began && last_check.elapsed() > Duration::from_secs(2) {
                        last_check = Instant::now();
                        let snap = self.browser.as_mut().unwrap().evaluate(cf::SNAPSHOT_JS).unwrap_or(Value::Null);
                        if snap.is_object() && cf::is_challenge(&snap) {
                            let c = *challenge_since.get_or_insert_with(Instant::now);
                            self.shared.set("challenge", &format!("CurseForge is showing its browser check before the download. If it does not pass within about {} seconds, this download is skipped. You can click Open browser and tick the box yourself; nothing is clicked for you.", self.cfg.challenge_timeout.as_secs()));
                            if self.challenge_expired(c, &mut opened, &mut was_shown) {
                                self.browser.as_mut().unwrap().abandon_download();
                                self.shared.set("reading", "");
                                self.blocked = true;
                                return Err(CfError::ChallengeTimeout);
                            }
                            since = Instant::now();
                        } else if challenge_since.take().is_some() {
                            self.shared.set("reading", "Waiting for the download to begin\u{2026}");
                            since = Instant::now();
                        }
                    }
                    if !began && since.elapsed() > self.cfg.download_wait {
                        self.browser.as_mut().unwrap().abandon_download();
                        self.shared.set("reading", "");
                        self.log("download did not begin in time");
                        return Err(CfError::Download(format!("No download began within {} seconds. CurseForge may have changed how its Download button works.", self.cfg.download_wait.as_secs())));
                    }
                }
            }
        }
    }

    /// Closes the whole browser and verifies it is gone. Safe to call more than once.
    pub fn close(&mut self) -> Option<Cleanup> {
        let mut b = self.browser.take()?;
        self.shared.set("closing", "Closing the browser\u{2026}");
        let c = b.close(true);
        if self.owner {
            self.owner = false;
            if let Some(cell) = &self.cfg.host {
                cell.reset(); // the browser is gone: the next run starts a new one
            }
        }
        self.report.extend(b.trace.drain(..));
        self.log(format!("{} pages loaded in this run; tabs open at close: {}", self.loads, c.tabs));
        let mut s = self.shared.status.lock().unwrap();
        s.state = "idle".into();
        s.text = String::new();
        s.shown = false;
        s.cleanup = Some(c.clone());
        Some(c)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_curseforge_file_hosts_over_https_may_serve_a_download() {
        let site = cf::SITE;
        for ok in ["https://edge.forgecdn.net/files/1/2/a.zip", "https://mediafilez.forgecdn.net/files/1/a.zip", "https://www.curseforge.com/api/v1/x"] {
            assert!(download_host_allowed(ok, site), "{ok}");
        }
        for bad in ["http://edge.forgecdn.net/a.zip", "https://forgecdn.net.evil.example/a.zip", "https://evilforgecdn.net/a.zip", "https://evil.example/forgecdn.net/a.zip", "https://user@edge.forgecdn.net/a.zip", "https://localhost/a.zip", "blob:https://www.curseforge.com/abc", "file:///c:/x.zip", "data:application/zip;base64,AAAA", ""] {
            assert!(!download_host_allowed(bad, site), "{bad}");
        }
        // a test site is accepted only as itself, never any other host
        let test = "http://127.0.0.1:5555";
        assert!(download_host_allowed("http://127.0.0.1:5555/cdn/1.zip", test));
        assert!(!download_host_allowed("http://localhost:5555/cdn/1.zip", test));
        assert!(!download_host_allowed("http://127.0.0.1:5555/cdn/1.zip", site));
    }
}
