//! The app's own browser: Brave (or Edge / Chrome) started with its OWN profile folder, one
//! working window kept out of sight, controlled through the browser's standard DevTools
//! connection on this computer. Your everyday browser profile, logins and history are never
//! touched.
//!
//! What this deliberately does not do: no stealth or fingerprint tricks, no CAPTCHA solving, no
//! proxies, no cookies read, nothing clicked on a page. The window is never raised, focused or
//! restored by the app on its own; only your own "Open browser" click (`set_window(true)`) does.
//!
//! Every process the browser starts is tracked from its first moment (see `procs`), and closing
//! it is verified: asked politely first, and only the processes proven to belong to it are
//! stopped if it won't go.

use crate::cdp::Conn;
use crate::procs::{self, Group};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub const START_TIMEOUT: Duration = Duration::from_secs(25);
pub const GRACEFUL_TIMEOUT: Duration = Duration::from_secs(12);
pub const FORCE_TIMEOUT: Duration = Duration::from_secs(6);
const OFFSCREEN: (i64, i64) = (1200, 900);

/// Plain Chromium switches that keep pages running while the window is out of sight.
const BACKGROUND_ARGS: &[&str] = &["--disable-backgrounding-occluded-windows", "--disable-renderer-backgrounding", "--disable-background-timer-throttling"];

pub const NO_BROWSER: &str = "No browser AddonKeep can use for CurseForge was found. It needs Chrome, Brave, Edge, Opera or Vivaldi (Firefox can't be used). Install Chrome or Brave (you don't have to use it yourself: AddonKeep runs it hidden, with its own profile), or choose one in Settings > Browser for CurseForge.";

/// What happened when the browser was closed.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Cleanup {
    pub verified: bool,
    pub graceful: bool,
    pub forced: usize,
    pub remaining: usize,
    pub seconds: f64,
    pub processes: usize,
    pub tabs: usize,
    pub method: String,
    pub text: String,
    /// Times a browser window was visible on a display or had the focus without being asked for (Windows only).
    pub window_sightings: u32,
}

// ---------- finding the browser ----------

pub fn browser_name(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    if stem.starts_with("opera") && path.to_string_lossy().to_lowercase().contains("opera gx") {
        return "Opera GX".to_string();
    }
    for (key, label) in [("brave", "Brave"), ("msedge", "Microsoft Edge"), ("chrome", "Google Chrome"), ("google-chrome", "Google Chrome"), ("chromium", "Chromium"), ("vivaldi", "Vivaldi"), ("opera", "Opera")] {
        if stem.starts_with(key) {
            return label.to_string();
        }
    }
    path.file_name().and_then(|s| s.to_str()).unwrap_or("the browser").to_string()
}

/// Why a program can't be used as the browser ("" when it could be).
pub fn unsupported_reason(path: &Path) -> String {
    if !path.is_file() {
        return "That file does not exist.".into();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    if ["firefox", "librewolf", "waterfox", "iexplore", "safari"].iter().any(|n| stem.starts_with(n)) {
        return "That browser can't be used. It needs a Chromium-based browser: Brave, Microsoft Edge, Google Chrome, Vivaldi or Opera.".into();
    }
    if cfg!(windows) && !path.to_string_lossy().to_lowercase().ends_with(".exe") {
        return "Choose the browser's .exe file (for Brave: brave.exe).".into();
    }
    String::new()
}

#[cfg(windows)]
fn registry_path(exe: &str) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    for hive in ["HKCU", "HKLM"] {
        let mut cmd = Command::new("reg");
        cmd.args(["query", &format!(r"{hive}\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}"), "/ve"]);
        cmd.creation_flags(0x0800_0000);
        let Ok(out) = cmd.output() else { continue };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((_, value)) = line.split_once("REG_SZ") {
                let p = PathBuf::from(value.trim().trim_matches('"'));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        let mut roots: Vec<PathBuf> = Vec::new();
        for (name, fallback) in [("ProgramFiles", r"C:\Program Files"), ("ProgramFiles(x86)", r"C:\Program Files (x86)"), ("ProgramW6432", ""), ("LocalAppData", "")] {
            for r in [std::env::var(name).unwrap_or_default(), fallback.to_string()] {
                let p = PathBuf::from(&r);
                if !r.is_empty() && !roots.contains(&p) {
                    roots.push(p);
                }
            }
        }
        // (1.0.3) Brave, Chrome, Vivaldi, Opera, Opera GX, then Edge: Edge comes with Windows and is often never used, so it is the last resort
        for (exe, parts) in [
            ("brave.exe", &["BraveSoftware", "Brave-Browser", "Application"][..]),
            ("chrome.exe", &["Google", "Chrome", "Application"][..]),
            ("vivaldi.exe", &["Vivaldi", "Application"][..]),
            ("opera.exe", &["Programs", "Opera"][..]),
            ("opera.exe", &["Programs", "Opera GX"][..]),
            ("opera.exe", &["Opera"][..]),
            ("msedge.exe", &["Microsoft", "Edge", "Application"][..]),
        ] {
            for r in &roots {
                let mut p = r.clone();
                for part in parts {
                    p.push(part);
                }
                out.push(p.join(exe));
            }
            if let Some(p) = registry_path(exe) {
                out.push(p);
            }
            if exe == "brave.exe" {
                for channel in ["Brave-Browser-Beta", "Brave-Browser-Nightly"] {
                    for r in &roots {
                        out.push(r.join("BraveSoftware").join(channel).join("Application").join(exe));
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var("PATH").unwrap_or_default();
        for name in ["brave-browser", "brave", "microsoft-edge", "google-chrome", "chromium", "chromium-browser"] {
            for dir in path.split(':').filter(|d| !d.is_empty()) {
                out.push(Path::new(dir).join(name));
            }
        }
    }
    out
}

/// Every browser worth trying, best first (1.0.2): `ADDON_BROWSER` alone when set (tests); otherwise the program you chose
/// (if any) and then every Brave, Edge and Chrome found, each file once. If one won't start, the next is tried.
/// One browser on this PC, for the picker in Settings.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Installed {
    pub name: String,
    pub path: String,
    /// False for a browser the app can't drive (Firefox).
    pub usable: bool,
}

fn firefox_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        for v in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Ok(r) = std::env::var(v) {
                out.push(PathBuf::from(r).join("Mozilla Firefox").join("firefox.exe"));
            }
        }
        if let Some(p) = registry_path("firefox.exe") {
            out.push(p);
        }
    }
    out
}

/// Firefox is installed (it can't be used, but the message can say so).
pub fn has_firefox() -> bool {
    firefox_paths().iter().any(|p| p.is_file())
}

/// Every browser found on this PC, usable ones first in the order they are tried, then Firefox (not usable).
pub fn installed_browsers() -> Vec<Installed> {
    let mut out: Vec<Installed> = Vec::new();
    for p in candidates().into_iter().filter(|p| p.is_file()) {
        let path = p.to_string_lossy().into_owned();
        if !out.iter().any(|b| b.path.eq_ignore_ascii_case(&path)) {
            out.push(Installed { name: browser_name(&p), path, usable: true });
        }
    }
    if let Some(p) = firefox_paths().into_iter().find(|p| p.is_file()) {
        out.push(Installed { name: "Firefox".into(), path: p.to_string_lossy().into_owned(), usable: false });
    }
    out
}

pub fn browsers_to_try(saved: &str) -> Vec<(PathBuf, String)> {
    if let Ok(p) = std::env::var("ADDON_BROWSER") {
        let p = PathBuf::from(p);
        if p.is_file() {
            let n = browser_name(&p);
            return vec![(p, n)];
        }
    }
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    let mut push = |p: PathBuf| {
        let key = p.to_string_lossy().to_lowercase();
        if !out.iter().any(|(q, _)| q.to_string_lossy().to_lowercase() == key) {
            let n = browser_name(&p);
            out.push((p, n));
        }
    };
    if !saved.is_empty() {
        let p = PathBuf::from(saved);
        if unsupported_reason(&p).is_empty() {
            push(p);
        }
    }
    for p in candidates().into_iter().filter(|p| p.is_file()) {
        push(p);
    }
    out
}

/// The browser to use: the program you chose earlier, else Brave, Edge, Chrome in their usual
/// places. `ADDON_BROWSER` overrides (for tests).
pub fn find_browser(saved: &str) -> Option<(PathBuf, String)> {
    if let Ok(p) = std::env::var("ADDON_BROWSER") {
        let p = PathBuf::from(p);
        if p.is_file() {
            let n = browser_name(&p);
            return Some((p, n));
        }
    }
    if !saved.is_empty() {
        let p = PathBuf::from(saved);
        if unsupported_reason(&p).is_empty() {
            let n = browser_name(&p);
            return Some((p, n));
        }
    }
    candidates().into_iter().find(|p| p.is_file()).map(|p| {
        let n = browser_name(&p);
        (p, n)
    })
}

// ---------- local HTTP to the DevTools port ----------

fn http_get(port: u16, path: &str, method: &str, timeout: Duration) -> Result<String, String> {
    let mut s = TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().unwrap(), timeout).map_err(|e| format!("could not reach the browser ({e})"))?;
    s.set_read_timeout(Some(timeout)).ok();
    s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).map_err(|e| e.to_string())?;
    // The browser may keep the connection open, so the answer ends where its Content-Length says.
    let mut data: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..at]).to_lowercase();
            let want = head.lines().find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if let Some(n) = want {
                if data.len() >= at + 4 + n {
                    break;
                }
            }
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(format!("could not read the browser's answer ({e})")),
        }
    }
    let text = String::from_utf8_lossy(&data).to_string();
    Ok(text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

// ---------- the browser ----------

/// Where a running browser can be reached, so more pages (each in a window of its own, off-screen like the first) can be
/// opened in the SAME browser instead of starting another one (1.0.17). One browser means one profile, so a browser check
/// passed once counts for every page.
#[derive(Debug, Clone)]
pub struct Host {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub port: u16,
    pub control_url: String,
}

enum HostState {
    Idle,
    Starting,
    Ready(Host),
    Failed(String),
}

/// What a page that needs the browser finds out from the cell: start it, join it, wait for it, or give up.
pub enum Claim {
    Start,
    Attach(Host),
    Wait,
    Failed(String),
}

/// The meeting point of the pages of one run: the first page that needs a browser starts it and publishes where it is;
/// the others join it. Emptied again when the page that started it closes the browser.
pub struct HostCell {
    state: std::sync::Mutex<HostState>,
}

impl Default for HostCell {
    fn default() -> Self {
        HostCell { state: std::sync::Mutex::new(HostState::Idle) }
    }
}

impl HostCell {
    fn lock(&self) -> std::sync::MutexGuard<'_, HostState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn claim(&self) -> Claim {
        let mut s = self.lock();
        match &*s {
            HostState::Idle => {
                *s = HostState::Starting;
                Claim::Start
            }
            HostState::Starting => Claim::Wait,
            HostState::Ready(h) => Claim::Attach(h.clone()),
            HostState::Failed(m) => Claim::Failed(m.clone()),
        }
    }
    pub fn ready(&self, host: Host) {
        *self.lock() = HostState::Ready(host);
    }
    pub fn failed(&self, text: String) {
        *self.lock() = HostState::Failed(text);
    }
    /// The browser is gone (or was never started): the next page that needs one starts it again.
    pub fn reset(&self) {
        *self.lock() = HostState::Idle;
    }
}

pub struct Browser {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub profile: PathBuf,
    group: Option<Group>,
    port: u16,
    /// A page that joined a browser another page started: closing it closes only its own window.
    attached: bool,
    control_url: String,
    control: Option<Conn>,
    page: Option<Conn>,
    target_id: String,
    /// "offscreen" (open but outside every display) or "minimized" (the fallback).
    pub background_mode: &'static str,
    pub window_shown: bool,
    pub trace: Vec<String>,
    started: Instant,
    pub cleanup: Option<Cleanup>,
    start_style: String,
    download: Option<Download>,
    watcher: Option<crate::winwatch::Watcher>,
}

struct Download {
    dir: PathBuf,
    guid: String,
    url: String,
    total: Option<u64>,
    received: u64,
}

/// Where a download started with `start_download` stands.
#[derive(Debug, Clone, PartialEq)]
pub enum DownloadState {
    /// Nothing has begun yet.
    Waiting,
    Running { received: u64, total: Option<u64> },
    /// The finished file (named by the browser, not by the web) and the address it came from.
    Done { path: PathBuf, url: String, bytes: u64 },
}

/// An address shortened for messages: scheme and host plus the start of the path.
fn brief(url: &str) -> String {
    let (host, rest) = url_parts(url).map(|(_, h, r)| (h, r)).unwrap_or_default();
    format!("{host}{}", rest.chars().take(40).collect::<String>())
}

/// (scheme, host, rest) of an http(s) address, host in lower case without port or login.
pub fn url_parts(url: &str) -> Option<(String, String, String)> {
    let (scheme, after) = url.split_once("://")?;
    let (auth, rest) = match after.find(['/', '?', '#']) {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, ""),
    };
    if auth.contains('@') || auth.contains('\\') {
        return None;
    }
    let host = auth.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(h, _)| h).unwrap_or(auth);
    (!host.is_empty()).then(|| (scheme.to_lowercase(), host.to_lowercase(), rest.to_string()))
}

impl Browser {
    pub fn new(path: PathBuf, name: String, profile: PathBuf) -> Browser {
        Browser {
            path, name, version: String::new(), profile, group: None, port: 0, attached: false, control_url: String::new(), control: None, page: None, target_id: String::new(),
            background_mode: "minimized", window_shown: false, trace: Vec::new(), started: Instant::now(), cleanup: None, start_style: String::new(), download: None, watcher: None,
        }
    }

    fn log(&mut self, text: impl Into<String>) {
        self.trace.push(format!("[{:6.1}s] {}", self.started.elapsed().as_secs_f64(), text.into()));
    }

    pub fn process_method(&self) -> &'static str {
        self.group.as_ref().map(|g| g.method).unwrap_or("")
    }

    pub fn pids(&mut self) -> Vec<u32> {
        self.group.as_mut().map(|g| g.pids()).unwrap_or_default()
    }

    /// Starts the browser without a window, then opens its one working window in the background,
    /// off-screen. Returns an error (after closing whatever did start) if that can't be done.
    pub fn start(&mut self) -> Result<(), String> {
        std::fs::create_dir_all(&self.profile).map_err(|e| format!("couldn't create the browser's own profile folder ({e})"))?;
        self.quiet_downloads();
        self.forget_tabs();
        let mut outcome = String::new();
        for style in ["no-startup-window", "classic"] {
            outcome = self.launch(style)?;
            if outcome == "ok" || outcome == "no-devtools" {
                break;
            }
        }
        if outcome != "ok" {
            return Err(format!(
                "{} started but did not open its DevTools connection within {} seconds. If a browser window from an earlier check is still open, close it and try again. If it keeps happening, the chosen program may not be a Chromium-based browser (Brave, Edge, Chrome, Vivaldi, Opera).",
                self.name,
                START_TIMEOUT.as_secs()
            ));
        }
        let info: Value = serde_json::from_str(&http_get(self.port, "/json/version", "GET", Duration::from_secs(10))?).map_err(|e| format!("could not read {}'s version ({e})", self.name))?;
        self.version = info["Browser"].as_str().unwrap_or("").to_string();
        let ws_path = info["webSocketDebuggerUrl"].as_str().unwrap_or("").to_string();
        let control_url = if ws_path.is_empty() { return Err(format!("{} gave no browser DevTools address.", self.name)) } else { ws_path };
        self.control_url = control_url.clone();
        self.control = Some(Conn::open(&control_url, Duration::from_secs(10))?);

        let page_info;
        if self.start_style == "no-startup-window" {
            page_info = self.create_window()?;
            let extras: Vec<Value> = self.page_list()?.into_iter().filter(|t| t["id"] != self.target_id.as_str()).collect();
            for extra in extras {
                let _ = http_get(self.port, &format!("/json/close/{}", extra["id"].as_str().unwrap_or("")), "GET", Duration::from_secs(5));
                self.log("closed an extra tab the browser opened by itself");
            }
        } else {
            let pages = self.page_list()?;
            let first = match pages.into_iter().next() {
                Some(p) => p,
                None => serde_json::from_str(&http_get(self.port, "/json/new?about:blank", "PUT", Duration::from_secs(10))?).map_err(|e| e.to_string())?,
            };
            self.target_id = first["id"].as_str().unwrap_or("").to_string();
            page_info = Some(first);
        }
        let ws = page_info.as_ref().and_then(|p| p["webSocketDebuggerUrl"].as_str()).ok_or("could not open a tab in the browser")?.to_string();
        self.page = Some(Conn::open(&ws, Duration::from_secs(10))?);
        self.settle_window();
        Ok(())
    }

    /// Opens a window of its own in the background, off-screen if the browser allows it, and remembers its target.
    /// Returns the tab's entry from the browser's tab list.
    fn create_window(&mut self) -> Result<Option<Value>, String> {
        let (w, h) = OFFSCREEN;
        let (left, top) = match procs::virtual_screen() {
            Some((l, t, _, _)) => ((l as i64 - w - 4000).max(-30000), t as i64),
            None => (-20000, 0),
        };
        let attempts = [
            json!({"url":"about:blank","newWindow":true,"background":true,"left":left,"top":top,"width":w,"height":h}),
            json!({"url":"about:blank","newWindow":true,"background":true,"windowState":"minimized"}),
            json!({"url":"about:blank","newWindow":true,"background":true}),
        ];
        let mut created = None;
        for params in attempts {
            let off = params.get("left").is_some();
            match self.control_call("Target.createTarget", params) {
                Ok(v) => {
                    if off {
                        self.background_mode = "offscreen";
                    }
                    self.log(if off { format!("working window created in the background, off-screen at ({left},{top}) {w}x{h}") } else { "working window created in the background (minimized or default placement)".into() });
                    created = Some(v);
                    break;
                }
                Err(e) => self.log(format!("creating the window was refused: {e}")),
            }
        }
        let created = created.ok_or("the browser would not open a window")?;
        self.target_id = created["targetId"].as_str().unwrap_or("").to_string();
        Ok(self.page_list()?.into_iter().find(|t| t["id"] == self.target_id.as_str()))
    }

    /// Where this running browser can be reached by other pages (see `Host`). None before it started or for a joined page.
    pub fn host(&self) -> Option<Host> {
        (self.group.is_some() && !self.attached && self.port != 0 && !self.control_url.is_empty())
            .then(|| Host { path: self.path.clone(), name: self.name.clone(), version: self.version.clone(), port: self.port, control_url: self.control_url.clone() })
    }

    /// Joins a browser another page started: opens a window of its own in it, with its own connections. Closing this
    /// page closes only that window; the browser belongs to the page that started it.
    pub fn attach(&mut self, host: &Host) -> Result<(), String> {
        self.attached = true;
        self.port = host.port;
        self.version = host.version.clone();
        self.control_url = host.control_url.clone();
        self.start_style = "no-startup-window".to_string();
        self.control = Some(Conn::open(&host.control_url, Duration::from_secs(10))?);
        let page_info = match self.create_window() {
            Ok(p) => p,
            Err(e) => {
                self.release_window();
                return Err(e);
            }
        };
        let ws = match page_info.as_ref().and_then(|p| p["webSocketDebuggerUrl"].as_str()) {
            Some(w) => w.to_string(),
            None => {
                self.release_window();
                return Err("could not open a tab in the browser".into());
            }
        };
        match Conn::open(&ws, Duration::from_secs(10)) {
            Ok(c) => self.page = Some(c),
            Err(e) => {
                self.release_window();
                return Err(e);
            }
        }
        self.settle_window();
        Ok(())
    }

    /// A joined page lets go of its window and its connections (the browser itself is not touched).
    fn release_window(&mut self) {
        if !self.target_id.is_empty() && self.control.is_some() {
            let _ = self.control_call("Target.closeTarget", json!({"targetId": self.target_id}));
        }
        for mut c in [self.page.take(), self.control.take()].into_iter().flatten() {
            c.close();
        }
        self.target_id.clear();
    }

    fn page_list(&mut self) -> Result<Vec<Value>, String> {
        let text = http_get(self.port, "/json/list", "GET", Duration::from_secs(10))?;
        let all: Vec<Value> = serde_json::from_str(&text).map_err(|e| format!("could not read the browser's tab list ({e})"))?;
        Ok(all.into_iter().filter(|t| t["type"] == "page").collect())
    }

    /// Makes sure the window really is in the background as intended, and logs what the browser says.
    fn settle_window(&mut self) {
        let bounds = self.bounds();
        let state = bounds.as_ref().and_then(|b| b["windowState"].as_str()).unwrap_or("").to_string();
        self.log(format!("window reported by the browser at first contact: {} {}", if state.is_empty() { "not readable" } else { &state }, bounds.as_ref().map(describe).unwrap_or_default()));
        if self.background_mode == "offscreen" {
            if state == "normal" && bounds.as_ref().map(is_offscreen).unwrap_or(false) {
                return;
            }
            let (l, t) = (-20000, 0);
            if self.place(l, t, None) && self.bounds().as_ref().map(is_offscreen).unwrap_or(false) {
                self.log("the window was not created off-screen; moved off-screen now");
                return;
            }
            self.background_mode = "minimized";
            self.log("the browser would not keep the window off-screen; falling back to minimized");
        }
        if state != "minimized" {
            let ok = self.set_state("minimized");
            self.log(if ok { "the window was not created minimized; minimized now" } else { "the browser refused to minimize the window" });
        }
    }

    fn control_call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.control.as_mut().ok_or("the browser is not running")?.call(method, params, Duration::from_secs(15))
    }

    fn window_id_and_bounds(&mut self) -> Option<(i64, Value)> {
        let w = self.control_call("Browser.getWindowForTarget", json!({"targetId": self.target_id})).ok()?;
        Some((w["windowId"].as_i64()?, w["bounds"].clone()))
    }

    pub fn bounds(&mut self) -> Option<Value> {
        self.window_id_and_bounds().map(|(_, b)| b)
    }

    fn place(&mut self, left: i64, top: i64, size: Option<(i64, i64)>) -> bool {
        let Some((id, _)) = self.window_id_and_bounds() else { return false };
        let mut b = json!({"left": left, "top": top});
        if let Some((w, h)) = size {
            b["width"] = json!(w);
            b["height"] = json!(h);
        }
        self.control_call("Browser.setWindowBounds", json!({"windowId": id, "bounds": b})).is_ok()
    }

    fn set_state(&mut self, state: &str) -> bool {
        let Some((id, _)) = self.window_id_and_bounds() else { return false };
        self.control_call("Browser.setWindowBounds", json!({"windowId": id, "bounds": {"windowState": state}})).is_ok()
    }

    /// `true`: put the window on screen and bring it forward (only ever from the user's own
    /// "Open browser" click). `false`: back to the background. Returns whether the browser accepted it.
    pub fn set_window(&mut self, shown: bool) -> bool {
        let Some((id, b)) = self.window_id_and_bounds() else { return false };
        let current = b["windowState"].as_str().unwrap_or("").to_string();
        let ok = if shown {
            if current != "normal" {
                let _ = self.control_call("Browser.setWindowBounds", json!({"windowId": id, "bounds": {"windowState": "normal"}}));
            }
            if self.background_mode == "offscreen" {
                let (dl, dt) = procs::virtual_screen().map(|d| (d.0 as i64, d.1 as i64)).unwrap_or((0, 0));
                self.place(dl + 80, dt + 60, Some(OFFSCREEN));
            }
            self.page_call("Page.bringToFront", json!({}), 8).is_ok() // the ONE place the window is raised
        } else if self.background_mode == "offscreen" {
            (current == "normal" || self.set_state("normal")) && self.place(-20000, 0, None)
        } else {
            self.set_state("minimized")
        };
        if ok {
            self.window_shown = shown;
            if let Some(w) = &self.watcher {
                w.shared.allowed.store(shown, std::sync::atomic::Ordering::SeqCst); // the user's own click: sightings are expected
            }
        }
        ok
    }

    /// Starts a file download into `dir` by opening `url` in the working tab. The browser names
    /// the file itself (a random name, no extension), so nothing from the web decides a file name.
    /// Follow it with `poll_download`.
    pub fn start_download(&mut self, url: &str, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create the download folder ({e})"))?;
        let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        self.control_call("Browser.setDownloadBehavior", json!({"behavior": "allowAndName", "downloadPath": abs.to_string_lossy(), "eventsEnabled": true}))?;
        if let Some(c) = self.control.as_mut() {
            c.events.clear();
        }
        self.download = Some(Download { dir: abs, guid: String::new(), url: String::new(), total: None, received: 0 });
        let r = self.page_call("Page.navigate", json!({"url": url}), 20)?;
        if let Some(e) = r.get("errorText").and_then(|e| e.as_str()) {
            // a link that turns into a download is reported as "aborted"; that is the expected case
            if !e.is_empty() && !e.contains("ERR_ABORTED") {
                self.download = None;
                if e.contains("ERR_HTTP_RESPONSE_CODE_FAILURE") {
                    return Err("CurseForge answered the file's Download address with an error page, so nothing was downloaded.".into());
                }
                return Err(format!("the browser could not load the page ({e})"));
            }
        }
        Ok(())
    }

    /// Listens for the download to begin, progress and finish. `allowed` decides whether the address
    /// the file really comes from may be used; `max` is the biggest size accepted. A refused or
    /// too-big download is cancelled in the browser and its file is removed.
    pub fn poll_download(&mut self, max: u64, allowed: &dyn Fn(&str) -> bool) -> Result<DownloadState, String> {
        if self.download.is_none() {
            return Err("no download was started".into());
        }
        if let Some(c) = self.control.as_mut() {
            c.pump(Duration::from_millis(200))?;
        }
        let events: Vec<Value> = self.control.as_mut().map(|c| std::mem::take(&mut c.events)).unwrap_or_default();
        for e in events {
            let p = &e["params"];
            match e["method"].as_str().unwrap_or("") {
                "Browser.downloadWillBegin" => {
                    let url = p["url"].as_str().unwrap_or("").to_string();
                    let guid = p["guid"].as_str().unwrap_or("").to_string();
                    if self.download.as_ref().is_some_and(|d| !d.guid.is_empty()) {
                        self.log(format!("a second download was refused: {}", brief(&url)));
                        let _ = self.control_call("Browser.cancelDownload", json!({"guid": guid}));
                        continue;
                    }
                    if !allowed(&url) {
                        self.log(format!("download refused, it comes from an address that is not allowed: {}", brief(&url)));
                        let _ = self.control_call("Browser.cancelDownload", json!({"guid": guid}));
                        self.download = None;
                        return Err(format!("The file would come from {}, which is not a CurseForge download address, so it was refused.", brief(&url)));
                    }
                    self.log(format!("download begins from {}", brief(&url)));
                    if let Some(d) = self.download.as_mut() {
                        d.guid = guid;
                        d.url = url;
                    }
                }
                "Browser.downloadProgress" => {
                    let guid = p["guid"].as_str().unwrap_or("");
                    let Some(d) = self.download.as_mut().filter(|d| !d.guid.is_empty() && d.guid == guid) else { continue };
                    d.received = p["receivedBytes"].as_f64().unwrap_or(0.0) as u64;
                    let total = p["totalBytes"].as_f64().unwrap_or(0.0) as u64;
                    d.total = (total > 0).then_some(total);
                    let (r, t, dir, g) = (d.received, d.total, d.dir.clone(), d.guid.clone());
                    if r > max || t.is_some_and(|t| t > max) {
                        let _ = self.control_call("Browser.cancelDownload", json!({"guid": g}));
                        let _ = std::fs::remove_file(dir.join(&g));
                        self.download = None;
                        return Err(format!("The file is bigger than the {} MB limit, so the download was stopped.", max / 1_000_000));
                    }
                    match p["state"].as_str().unwrap_or("") {
                        "completed" => {
                            let path = dir.join(&g);
                            let url = self.download.take().map(|d| d.url).unwrap_or_default();
                            if !path.is_file() {
                                return Err("The browser said the download finished, but the file is not there.".into());
                            }
                            self.log(format!("download finished: {r} bytes"));
                            return Ok(DownloadState::Done { path, url, bytes: r });
                        }
                        "canceled" => {
                            self.download = None;
                            return Err("The browser cancelled the download.".into());
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(match self.download.as_ref() {
            Some(d) if !d.guid.is_empty() => DownloadState::Running { received: d.received, total: d.total },
            _ => DownloadState::Waiting,
        })
    }

    /// Stops a download that is still running and removes what it wrote.
    pub fn abandon_download(&mut self) {
        if let Some(d) = self.download.take() {
            if !d.guid.is_empty() {
                let _ = self.control_call("Browser.cancelDownload", json!({"guid": d.guid}));
                let _ = std::fs::remove_file(d.dir.join(&d.guid));
                let _ = std::fs::remove_file(d.dir.join(format!("{}.crdownload", d.guid)));
            }
        }
    }

    pub fn tabs(&mut self) -> usize {
        if self.port == 0 {
            return 0;
        }
        self.page_list().map(|l| l.len()).unwrap_or(0)
    }

    fn page_call(&mut self, method: &str, params: Value, secs: u64) -> Result<Value, String> {
        self.page.as_mut().ok_or("the browser is not running")?.call(method, params, Duration::from_secs(secs))
    }

    pub fn navigate(&mut self, url: &str) -> Result<(), String> {
        let r = self.page_call("Page.navigate", json!({"url": url}), 20)?;
        if let Some(e) = r.get("errorText").and_then(|e| e.as_str()) {
            if !e.is_empty() {
                return Err(format!("the browser could not load the page ({e})"));
            }
        }
        Ok(())
    }

    /// Runs the page-reading script and returns its JSON.
    pub fn evaluate(&mut self, expression: &str) -> Result<Value, String> {
        let r = self.page_call("Runtime.evaluate", json!({"expression": expression, "returnByValue": true, "awaitPromise": false}), 20)?;
        let v = &r["result"]["value"];
        match v {
            Value::String(s) => serde_json::from_str(s).map_err(|e| format!("the page answer was not readable ({e})")),
            Value::Null => Ok(Value::Null),
            other => Ok(other.clone()),
        }
    }

    fn quiet_downloads(&mut self) {
        // In the app's OWN profile only: the setting that pops the download list up on its own.
        let path = self.profile.join("Default").join("Preferences");
        let mut prefs: Value = match std::fs::read_to_string(&path) {
            Ok(t) => match serde_json::from_str(&t) {
                Ok(v) => v,
                Err(_) => return,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(_) => return,
        };
        if !prefs.is_object() {
            return;
        }
        if prefs["download_bubble"]["partial_view_enabled"] == json!(false) {
            return;
        }
        if !prefs["download_bubble"].is_object() {
            prefs["download_bubble"] = json!({});
        }
        prefs["download_bubble"]["partial_view_enabled"] = json!(false);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, prefs.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    fn forget_tabs(&mut self) {
        // Session restore would reopen the previous run's last page (and its window). In the app's
        // OWN profile only, the saved-tabs files are removed before each start.
        let default = self.profile.join("Default");
        let mut removed = 0;
        let mut targets: Vec<PathBuf> = ["Current Session", "Current Tabs", "Last Session", "Last Tabs"].iter().map(|n| default.join(n)).collect();
        if let Ok(dir) = std::fs::read_dir(default.join("Sessions")) {
            targets.extend(dir.flatten().map(|e| e.path()));
        }
        for t in targets {
            if t.is_file() && std::fs::remove_file(&t).is_ok() {
                removed += 1;
            }
        }
        self.log(if removed > 0 { format!("saved tabs of the previous run removed from the app's own profile: {removed}") } else { "no saved tabs from a previous run".to_string() });
    }

    fn launch(&mut self, style: &str) -> Result<String, String> {
        let marker = self.profile.join("DevToolsActivePort");
        let _ = std::fs::remove_file(&marker);
        let mut cmd = Command::new(&self.path);
        cmd.arg(format!("--user-data-dir={}", self.profile.display()))
            .args(["--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check"])
            .arg(if style == "no-startup-window" { "--no-startup-window" } else { "--new-window" })
            .args(BACKGROUND_ARGS);
        for a in std::env::var("ADDON_BROWSER_ARGS").unwrap_or_default().split_whitespace() {
            cmd.arg(a);
        }
        if style != "no-startup-window" {
            cmd.arg("about:blank");
        }
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let group = Group::launch(cmd).map_err(|e| format!("{} could not be started ({e}).", self.name))?;
        if let Some(old) = self.watcher.take() {
            old.finish();
        }
        self.watcher = crate::winwatch::Watcher::start(group.job_handle(), self.started);
        self.group = Some(group);
        self.start_style = style.to_string();
        self.log(format!("launch ({style}): {}", if style == "no-startup-window" { "no window at start; the working window is created in the background afterwards" } else { "the browser opens its own first window" }));
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(&marker) {
                let mut lines = text.split_whitespace();
                if let Some(port) = lines.next().and_then(|p| p.parse::<u16>().ok()) {
                    self.port = port;
                    return Ok("ok".into());
                }
            }
            if !self.group.as_mut().map(|g| g.main_alive()).unwrap_or(false) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let exited = !self.group.as_mut().map(|g| g.main_alive()).unwrap_or(false);
        self.log(format!("start ({style}) did not work: {}", if exited { "the browser exited by itself".to_string() } else { format!("no DevTools connection within {} s", START_TIMEOUT.as_secs()) }));
        if exited && style == "no-startup-window" {
            if let Some(mut g) = self.group.take() {
                g.terminate();
                g.wait_gone(FORCE_TIMEOUT);
                if let Some(w) = self.watcher.take() {
                    w.finish();
                }
                g.release();
            }
            return Ok("exited".into());
        }
        Ok(if exited { "exited" } else { "no-devtools" }.into())
    }

    /// Closes the whole browser (every tab, every process) and verifies its processes are gone.
    /// The profile folder on disk is kept. Safe to call again.
    pub fn close(&mut self, polite: bool) -> Cleanup {
        if self.attached {
            // a page that joined the browser: only its own window goes; the browser belongs to the page that started it
            self.abandon_download();
            let had = self.page.is_some();
            self.release_window();
            self.attached = false;
            let c = Cleanup { verified: true, graceful: true, text: if had { "A window of the app's own browser was closed.".into() } else { "The browser was not running.".into() }, ..Default::default() };
            self.cleanup = Some(c.clone());
            return c;
        }
        let started = Instant::now();
        let Some(mut group) = self.group.take() else {
            return self.cleanup.clone().unwrap_or(Cleanup { verified: true, graceful: true, text: "The browser was not running.".into(), ..Default::default() });
        };
        self.abandon_download(); // a download still running is cancelled and its partial file removed
        let tabs = self.tabs();
        if self.page.is_some() {
            let _ = self.page_call("Page.navigate", json!({"url": "about:blank"}), 3); // nothing worth restoring is left behind
            std::thread::sleep(Duration::from_millis(200));
        }
        let before = group.active();
        let mut asked = false;
        if polite {
            if let Some(c) = self.control.as_mut() {
                if c.send_only("Browser.close").is_ok() {
                    asked = true;
                    c.wait_a_little(Duration::from_secs(2));
                }
            }
        }
        for mut c in [self.page.take(), self.control.take()].into_iter().flatten() {
            c.close();
        }
        let patience = if asked { GRACEFUL_TIMEOUT } else { Duration::from_secs(1) };
        let mut left = group.wait_gone(patience);
        let graceful = left == 0;
        let mut forced = 0;
        if left > 0 {
            forced = group.terminate(); // only processes proven to be this session's
            left = group.wait_gone(FORCE_TIMEOUT);
        }
        let remaining = left;
        let verified = group.reliable && remaining == 0;
        let secs = started.elapsed().as_secs_f64();
        let count = group.peak.max(before);
        let method = group.method;
        let text = if verified {
            format!("Browser closed: all {count} processes of the app's own browser exited{}; verified by {method} in {secs:.1} s.", if graceful { String::new() } else { format!(" ({forced} had to be stopped after {} s without a clean exit)", patience.as_secs()) })
        } else if remaining > 0 {
            format!("BROWSER CLEANUP INCOMPLETE: {remaining} process(es) of the app's own browser are still running after {secs:.1} s and could not be stopped. Nothing outside that browser was touched.")
        } else {
            format!("Browser closed, but cleanup could NOT be fully verified: only the main browser process can be tracked on this system ({method}). Whether helper processes are left cannot be told.")
        };
        let seen = self.watcher.take().map(|w| w.finish());
        group.release();
        if let Some(s) = &seen {
            self.log(s.summary());
        }
        let window_sightings = seen.as_ref().map(|s| s.on_screen + s.foreground).unwrap_or(0);
        let c = Cleanup { verified, graceful, forced, remaining, seconds: (secs * 100.0).round() / 100.0, processes: count, tabs, method: method.to_string(), text, window_sightings };
        self.log(format!("cleanup: {}", c.text));
        self.cleanup = Some(c.clone());
        c
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if self.group.is_some() || self.attached {
            self.close(true);
        }
    }
}

fn describe(b: &Value) -> String {
    format!("{} at ({},{}) {}x{}", b["windowState"].as_str().unwrap_or("?"), b["left"], b["top"], b["width"], b["height"])
}

/// Entirely outside every display (Windows: the whole desktop; elsewhere: far to the left).
fn is_offscreen(b: &Value) -> bool {
    if !matches!(b["windowState"].as_str(), None | Some("normal")) {
        return false;
    }
    let g = |k: &str| b[k].as_i64().unwrap_or(0);
    let (left, top, w, h) = (g("left"), g("top"), g("width"), g("height"));
    match procs::virtual_screen() {
        None => left + w < -1000,
        Some((dl, dt, dw, dh)) => {
            let (dl, dt, dw, dh) = (dl as i64, dt as i64, dw as i64, dh as i64);
            left + w <= dl || left >= dl + dw || top + h <= dt || top >= dt + dh
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_rejects_browsers() {
        assert_eq!(browser_name(Path::new("C:/x/brave.exe")), "Brave");
        assert_eq!(browser_name(Path::new("/usr/bin/google-chrome")), "Google Chrome");
        assert_eq!(browser_name(Path::new("msedge.exe")), "Microsoft Edge");
        assert_eq!(browser_name(Path::new("C:/Users/x/AppData/Local/Programs/Opera GX/opera.exe")), "Opera GX");
        assert_eq!(browser_name(Path::new("C:/Users/x/AppData/Local/Programs/Opera/opera.exe")), "Opera");
        assert_eq!(browser_name(Path::new("C:/x/vivaldi.exe")), "Vivaldi");
        assert!(unsupported_reason(Path::new("/definitely/not/here")).contains("does not exist"));
        let d = std::env::temp_dir().join(format!("br-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("firefox.exe");
        std::fs::write(&f, "x").unwrap();
        assert!(unsupported_reason(&f).contains("Chromium"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn offscreen_means_outside_every_display() {
        assert!(is_offscreen(&json!({"windowState":"normal","left":-20000,"top":0,"width":1200,"height":900})));
        assert!(!is_offscreen(&json!({"windowState":"normal","left":100,"top":100,"width":1200,"height":900})));
        assert!(!is_offscreen(&json!({"windowState":"minimized","left":-20000,"top":0,"width":1200,"height":900})));
    }

    #[test]
    fn preferences_in_the_apps_own_profile_get_the_download_list_turned_off() {
        let d = std::env::temp_dir().join(format!("br-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Default")).unwrap();
        std::fs::write(d.join("Default/Preferences"), r#"{"keep":1,"download_bubble":{"x":2}}"#).unwrap();
        std::fs::write(d.join("Default/Current Session"), "x").unwrap();
        let mut b = Browser::new(PathBuf::from("x"), "X".into(), d.clone());
        b.quiet_downloads();
        b.forget_tabs();
        let p: Value = serde_json::from_str(&std::fs::read_to_string(d.join("Default/Preferences")).unwrap()).unwrap();
        assert_eq!(p["keep"], 1);
        assert_eq!(p["download_bubble"]["partial_view_enabled"], false);
        assert!(!d.join("Default/Current Session").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
