//! A look-only watcher for the app's own browser windows (Windows only; elsewhere it does nothing).
//!
//! AddonKeep's notes record the off-screen working window flashing on screen for about 0.05 s in 1 of ~35
//! starts. The rule here is that the window is never raised or focused except by the user's own "Open
//! browser" click, and this watcher MEASURES that rule instead of assuming it: a background thread looks a
//! few times a second at the top-level windows of the browser's own processes (the process ids come from its
//! job object, never from a program name) and counts every moment a window of it was
//!
//! - visible on a display (not minimized, not outside every display), or
//! - the foreground window (had the focus),
//!
//! except while the user had asked for the window. It only LOOKS (EnumWindows, IsWindowVisible, IsIconic,
//! GetWindowRect, GetForegroundWindow): it changes nothing and reads no window titles or contents.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What was seen, shared between the watcher thread and the browser.
#[derive(Default)]
pub struct Shared {
    /// The user asked for the window (Open browser): sightings are then expected and not counted.
    pub allowed: AtomicBool,
    /// Times a window became visible on a display without being asked for.
    pub on_screen: AtomicU32,
    /// Times a window became the foreground window without being asked for.
    pub foreground: AtomicU32,
    /// A few lines of "what, when" for the report.
    pub events: Mutex<Vec<String>>,
}

/// The result when the watcher is stopped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    pub on_screen: u32,
    pub foreground: u32,
    pub lines: Vec<String>,
}

pub struct Watcher {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    pub shared: Arc<Shared>,
}

const FAST_FOR: Duration = Duration::from_secs(6); // the first seconds after launch are when a flash happens
const FAST_STEP: Duration = Duration::from_millis(30);
const SLOW_STEP: Duration = Duration::from_millis(120);
const MIN_SIZE: i32 = 60; // smaller visible windows are helper windows nobody would see
/// (1.0.7) How much of a window must be on one monitor to count as seen. A browser may first put a new window so that a
/// 30 px strip is left on screen (its rule for windows placed off-screen) before it is moved away; that is not "the window
/// showing", so only a piece at least this wide AND this tall counts.
const MIN_VISIBLE: i32 = 120;
const MAX_LINES: usize = 40;

impl Watcher {
    /// Starts watching the windows of the processes in `job` (the browser's job object). `None` where it
    /// cannot work (not Windows, or the browser's processes could not be put in a job).
    pub fn start(job: isize, launched: Instant) -> Option<Watcher> {
        #[cfg(windows)]
        {
            if job == 0 {
                return None;
            }
            let (stop, shared) = (Arc::new(AtomicBool::new(false)), Arc::new(Shared::default()));
            let (s2, sh2) = (stop.clone(), shared.clone());
            let handle = std::thread::Builder::new().name("window-watch".into()).spawn(move || run(job, launched, s2, sh2)).ok()?;
            Some(Watcher { stop, handle: Some(handle), shared })
        }
        #[cfg(not(windows))]
        {
            let _ = (job, launched);
            None
        }
    }

    /// Stops the watcher (it must be stopped before the job handle is closed) and returns what it saw.
    pub fn finish(mut self) -> Seen {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        Seen {
            on_screen: self.shared.on_screen.load(Ordering::SeqCst),
            foreground: self.shared.foreground.load(Ordering::SeqCst),
            lines: self.shared.events.lock().map(|e| e.clone()).unwrap_or_default(),
        }
    }
}

impl Seen {
    /// One line for the report and the page.
    pub fn summary(&self) -> String {
        if self.on_screen == 0 && self.foreground == 0 {
            "window watcher: the browser's window was never visible on a display and never had the focus (except when you asked for it)".to_string()
        } else {
            format!(
                "window watcher: a browser window was visible on a display {} time(s) and had the focus {} time(s) without being asked for{}",
                self.on_screen,
                self.foreground,
                if self.lines.is_empty() { String::new() } else { format!("; first sightings: {}", self.lines.join("; ")) }
            )
        }
    }
}

#[cfg(windows)]
mod sys {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct MonitorInfo {
        pub size: u32,
        pub monitor: Rect,
        pub work: Rect,
        pub flags: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        pub fn EnumWindows(cb: extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        pub fn IsWindowVisible(hwnd: isize) -> i32;
        pub fn IsIconic(hwnd: isize) -> i32;
        pub fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
        pub fn GetForegroundWindow() -> isize;
        pub fn MonitorFromRect(rect: *const Rect, flags: u32) -> isize;
        pub fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
        pub fn GetClassNameW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
    }
    #[link(name = "dwmapi")]
    extern "system" {
        pub fn DwmGetWindowAttribute(hwnd: isize, attr: u32, out: *mut u32, size: u32) -> i32;
    }
}

#[cfg(windows)]
struct Ctx {
    pids: Vec<u32>,
    found: Vec<(isize, sys::Rect, bool, bool, String)>, // hwnd, rect, minimized, cloaked (hidden by Windows itself), class
}

#[cfg(windows)]
extern "system" fn each(hwnd: isize, lparam: isize) -> i32 {
    unsafe {
        let ctx = &mut *(lparam as *mut Ctx);
        let mut pid = 0u32;
        sys::GetWindowThreadProcessId(hwnd, &mut pid);
        if ctx.pids.contains(&pid) && sys::IsWindowVisible(hwnd) != 0 {
            let mut r = sys::Rect::default();
            if sys::GetWindowRect(hwnd, &mut r) != 0 {
                // a "visible" window can still be cloaked: kept invisible by Windows (other virtual desktop, not yet shown)
                let mut cloaked = 0u32;
                let _ = sys::DwmGetWindowAttribute(hwnd, 14 /* DWMWA_CLOAKED */, &mut cloaked, 4);
                let mut buf = [0u16; 64];
                let n = sys::GetClassNameW(hwnd, buf.as_mut_ptr(), 64).max(0) as usize;
                ctx.found.push((hwnd, r, sys::IsIconic(hwnd) != 0, cloaked != 0, String::from_utf16_lossy(&buf[..n])));
            }
        }
    }
    1
}

#[cfg(windows)]
fn run(job: isize, launched: Instant, stop: Arc<AtomicBool>, shared: Arc<Shared>) {
    use std::collections::HashSet;
    let (mut seen_on, mut seen_fg): (HashSet<isize>, HashSet<isize>) = (HashSet::new(), HashSet::new());
    let note = |shared: &Shared, text: String| {
        if let Ok(mut e) = shared.events.lock() {
            if e.len() < MAX_LINES {
                e.push(text);
            }
        }
    };
    while !stop.load(Ordering::SeqCst) {
        let pids = crate::procs::job_pids(job);
        if !pids.is_empty() {
            let mut ctx = Ctx { pids, found: Vec::new() };
            unsafe {
                sys::EnumWindows(each, &mut ctx as *mut Ctx as isize);
            }
            let fg = unsafe { sys::GetForegroundWindow() };
            let mut on_now: HashSet<isize> = HashSet::new();
            let mut where_: std::collections::HashMap<isize, String> = std::collections::HashMap::new();
            let mut fg_now: HashSet<isize> = HashSet::new();
            for (hwnd, r, iconic, cloaked, class) in &ctx.found {
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                if *iconic || *cloaked || w < MIN_SIZE || h < MIN_SIZE {
                    continue;
                }
                // on a real monitor (1.0.4): the area between monitors of different sizes is not a display
                let on_display = unsafe {
                    let mon = sys::MonitorFromRect(r, 0 /* MONITOR_DEFAULTTONULL */);
                    let mut mi = sys::MonitorInfo { size: std::mem::size_of::<sys::MonitorInfo>() as u32, ..Default::default() };
                    mon != 0 && sys::GetMonitorInfoW(mon, &mut mi) != 0 && {
                        let m = mi.monitor;
                        let (vw, vh) = (r.right.min(m.right) - r.left.max(m.left), r.bottom.min(m.bottom) - r.top.max(m.top));
                        vw >= MIN_VISIBLE && vh >= MIN_VISIBLE
                    }
                };
                if on_display {
                    on_now.insert(*hwnd);
                    where_.insert(*hwnd, format!("{w}x{h} at ({},{}), window class {class}", r.left, r.top));
                    if *hwnd == fg {
                        fg_now.insert(*hwnd);
                    }
                }
            }
            let asked = shared.allowed.load(Ordering::SeqCst);
            let when = launched.elapsed().as_secs_f64();
            for h in on_now.difference(&seen_on) {
                if !asked {
                    shared.on_screen.fetch_add(1, Ordering::SeqCst);
                    note(&shared, format!("on a display at {when:.2} s after launch, {}", where_.get(h).cloned().unwrap_or_default()));
                }
            }
            for h in fg_now.difference(&seen_fg) {
                if !asked {
                    shared.foreground.fetch_add(1, Ordering::SeqCst);
                    note(&shared, format!("had the focus at {when:.2} s after launch, {}", where_.get(h).cloned().unwrap_or_default()));
                }
            }
            seen_on = on_now;
            seen_fg = fg_now;
        }
        std::thread::sleep(if launched.elapsed() < FAST_FOR { FAST_STEP } else { SLOW_STEP });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_browser_is_reported_as_never_seen_and_a_sighting_is_counted_in_words() {
        assert!(Seen::default().summary().contains("never visible"));
        let s = Seen { on_screen: 1, foreground: 0, lines: vec!["on a display at 1.20 s after launch".into()] };
        assert!(s.summary().contains("visible on a display 1 time(s)") && s.summary().contains("1.20 s"));
    }

    #[test]
    fn without_a_job_there_is_nothing_to_watch() {
        assert!(Watcher::start(0, Instant::now()).is_none());
    }
}
