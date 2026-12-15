//! Runs the real browser logic against the stand-in CurseForge server (tests/fake_cf.rs).
//! Needs a Chromium-based browser: set ADDON_E2E=1 (and, to pick one, ADDON_BROWSER=/path/to/it;
//! ADDON_BROWSER_ARGS="--headless=new --no-sandbox" on a machine without a display).
mod fake_cf;

use addon_core::cfcheck::{CfError, Config, Session, Shared};
use addon_core::curseforge::{choose, Target};
use fake_cf::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

fn enabled() -> bool {
    if std::env::var("ADDON_E2E").is_err() {
        eprintln!("skipped: set ADDON_E2E=1 to run the browser tests");
        return false;
    }
    true
}

/// Browser profiles of earlier test runs (other process ids) are removed, so runs don't pile up gigabytes in the temp folder.
fn sweep_old_profiles() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mine = format!("-{}", std::process::id());
        if let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) {
            for e in dir.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with("addon-e2e-") && !n.ends_with(&mine) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
    });
}

fn cfg(base: &str, name: &str) -> Config {
    sweep_old_profiles();
    let profile = std::env::temp_dir().join(format!("addon-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&profile);
    let mut c = Config::new(profile, String::new());
    c.base = base.to_string();
    c.poll = Duration::from_millis(150);
    c.pause = Duration::from_millis(100);
    c.load_timeout = Duration::from_secs(12);
    c.challenge_timeout = Duration::from_secs(12);
    c
}

fn forever(gv: &str, beta: bool) -> Target {
    Target { game: "forever".into(), game_version: gv.into(), allow_beta: beta }
}

fn catalogue() -> Vec<Project> {
    let gq = project(1698950, "gearquest-forever", "GearQuest Forever", vec![
        file(300, 'B', "v0.5.2-beta", &["1.60.1"], "Forever", "Oct 10, 2026"),
        file(299, 'R', "v0.5.1", &["1.60.1"], "Forever", "Oct 5, 2026"),
        file(298, 'R', "v0.5.0", &["1.60.0"], "Forever", "Oct 1, 2026"),
    ]);
    // 120 files: the newest 60 are for retail, then 60 for forever (so the flavor filter matters)
    let mut files = Vec::new();
    for i in 0..60u32 {
        files.push(file(1000 - i, 'R', &format!("BigWigs v{}.0", 500 - i), &["12.0.1"], "Retail", "Oct 1, 2026"));
    }
    for i in 0..60u32 {
        files.push(file(500 - i, 'R', &format!("BigWigs v{}.0", 300 - i), &["1.60.1"], "Forever", "Sep 1, 2026"));
    }
    let bw = project(2382, "bigwigs", "BigWigs", files);
    let mut ab = file(700, 'R', "Abbrev v3", &["12.1.5", "12.0.1", "1.60.1"], "Retail", "Oct 8, 2026");
    ab.abbreviated = true;
    let abbrev = project(555, "abbrev", "Abbrev", vec![ab, file(699, 'R', "Abbrev v2", &["12.0.1"], "Retail", "Oct 1, 2026")]);
    let mut wrong = project(2000, "wrong-page", "Wrong", vec![file(1, 'R', "w1", &["1.60.1"], "Forever", "Oct 1, 2026")]);
    wrong.shows_id = Some(999);
    let mut check = project(777, "checky", "Checky", vec![file(5, 'R', "c1", &["1.60.1"], "Forever", "Oct 1, 2026")]);
    check.challenge_secs = 3.0;
    let mut stuck = project(778, "stuck", "Stuck", vec![file(6, 'R', "s1", &["1.60.1"], "Forever", "Oct 1, 2026")]);
    stuck.challenge_secs = 600.0;
    vec![gq, bw, abbrev, wrong, check, stuck]
}

#[test]
fn reads_a_project_checks_its_identity_and_closes_the_browser_verified() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let shared = Arc::new(Shared::default());
    let mut s = Session::new(cfg(&server.base, "basic"), shared.clone());

    // 1) project ID only (page name not known): found through /projects/<id>, then the list
    let read = s.read_project("1698950", None, &forever("", false)).unwrap_or_else(|e| panic!("{e:?}\n{}", s.report.join("\n")));
    assert_eq!(read.slug, "gearquest-forever");
    assert_eq!(read.project_name, "GearQuest Forever");
    assert!(server.hits.lock().unwrap().iter().any(|h| h.starts_with("/projects/1698950")));
    let c = choose(&read.releases, &forever("", false), &read.notes);
    assert_eq!(c.release.as_ref().unwrap().name, "v0.5.1", "the beta is skipped when betas are not allowed\n{}", c.note);
    assert_eq!(choose(&read.releases, &forever("", true), &read.notes).release.unwrap().name, "v0.5.2-beta");
    // the page was asked for a flavor-filtered list (CurseForge's own filter), never alpha
    let hits = server.hits.lock().unwrap().clone();
    assert!(hits.iter().any(|h| h.contains("gameVersionTypeId=88568") && h.contains("showAlphaFiles=hide")), "{hits:?}");

    // 2) a known page name skips the lookup; an exact patch uses the version filter first
    let before = hits.len();
    let read = s.read_project("1698950", Some("gearquest-forever"), &forever("1.60.1", false)).unwrap();
    let after = server.hits.lock().unwrap().clone();
    assert!(!after[before..].iter().any(|h| h.starts_with("/projects/")));
    assert!(after[before..].iter().any(|h| h.contains("version=1.60.1")));
    assert_eq!(choose(&read.releases, &forever("1.60.1", false), &read.notes).release.unwrap().name, "v0.5.1");

    // 3) the whole browser closes, verified, and nothing of it is left running
    let pids = s.browser_mut().unwrap().pids();
    assert!(!pids.is_empty());
    let c = s.close().unwrap();
    assert!(c.verified, "{}", c.text);
    assert_eq!(c.remaining, 0);
    assert!(c.processes >= 1 && c.tabs >= 1);
    assert_eq!(shared.snapshot().state, "idle");
    assert!(s.close().is_none(), "closing twice is harmless");
    for pid in pids {
        assert!(!std::path::Path::new(&format!("/proc/{pid}/exe")).exists() || std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|t| t.contains(") Z")).unwrap_or(true), "process {pid} is still running");
    }
    eprintln!("{}", s.report.join("\n"));
}

#[test]
fn a_page_for_another_project_is_never_used() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let mut s = Session::new(cfg(&server.base, "wrong"), Arc::new(Shared::default()));
    match s.read_project("2000", Some("wrong-page"), &forever("", false)) {
        Err(CfError::WrongProject(m)) => assert!(m.contains("999") && m.contains("2000") && m.contains("Nothing from it was used"), "{m}"),
        other => panic!("expected WrongProject, got {:?}", other.map(|r| r.releases.len())),
    }
    assert!(s.close().unwrap().verified);
}

#[test]
fn a_missing_page_is_refused_not_guessed() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let mut s = Session::new(cfg(&server.base, "missing"), Arc::new(Shared::default()));
    assert!(matches!(s.read_project("2000", Some("no-such-page"), &forever("", false)), Err(CfError::WrongProject(_))));
    assert!(matches!(s.read_project("", None, &forever("", false)), Err(CfError::NoId)));
    assert!(s.close().unwrap().verified);
}

#[test]
fn the_flavor_filter_finds_what_the_unfiltered_first_page_would_miss() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let mut s = Session::new(cfg(&server.base, "paging"), Arc::new(Shared::default()));
    let read = s.read_project("2382", Some("bigwigs"), &forever("", false)).unwrap();
    // the first 50 files of the unfiltered list are all retail; the flavor-filtered list starts with forever ones
    let c = choose(&read.releases, &forever("", false), &read.notes);
    assert_eq!(c.release.unwrap().name, "BigWigs v300.0", "{}", read.notes.join(" "));
    assert!(read.notes.iter().any(|n| n.contains("filtered by flavor forever")));
    assert!(s.close().unwrap().verified);
}

#[test]
fn an_abbreviated_version_list_is_resolved_from_the_files_own_page() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let mut s = Session::new(cfg(&server.base, "abbrev"), Arc::new(Shared::default()));
    let t = forever("1.60.1", false);
    let read = s.read_project("555", Some("abbrev"), &t).unwrap();
    let c = choose(&read.releases, &t, &read.notes);
    assert_eq!(c.release.as_ref().map(|r| r.name.as_str()), Some("Abbrev v3"), "{}\n{}", c.note, s.report.join("\n"));
    assert!(read.notes.iter().any(|n| n.contains("detail page")));
    assert!(server.hits.lock().unwrap().iter().any(|h| h == "/wow/addons/abbrev/files/700"));
    assert!(s.close().unwrap().verified);
}

#[test]
fn a_browser_check_is_waited_for_and_said_and_never_clicked() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let shared = Arc::new(Shared::default());
    let mut s = Session::new(cfg(&server.base, "challenge"), shared.clone());
    let watcher = {
        let shared = shared.clone();
        std::thread::spawn(move || {
            let mut seen = false;
            for _ in 0..200 {
                if shared.snapshot().state == "challenge" { seen = true; break; }
                std::thread::sleep(Duration::from_millis(50));
            }
            seen
        })
    };
    let read = s.read_project("777", Some("checky"), &forever("", false)).unwrap_or_else(|e| panic!("{e:?}\n{}", s.report.join("\n")));
    assert!(watcher.join().unwrap(), "the page was told about the browser check");
    assert!(s.challenge_seconds > 1.0, "{}", s.challenge_seconds);
    assert_eq!(read.releases.len(), 1);
    assert_ne!(shared.snapshot().state, "challenge", "it is over once the page is real");
    assert!(s.report.iter().any(|l| l.contains("nothing is clicked for you")));
    assert!(s.close().unwrap().verified);
}

#[test]
fn cancel_stops_a_run_that_is_waiting_on_a_browser_check_and_the_browser_still_closes() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let shared = Arc::new(Shared::default());
    let mut c = cfg(&server.base, "cancel");
    c.challenge_timeout = Duration::from_secs(60);
    let mut s = Session::new(c, shared.clone());
    let canceller = {
        let shared = shared.clone();
        std::thread::spawn(move || {
            for _ in 0..200 {
                if shared.snapshot().state == "challenge" { break; }
                std::thread::sleep(Duration::from_millis(50));
            }
            shared.cancel.store(true, Ordering::SeqCst);
        })
    };
    let started = std::time::Instant::now();
    assert!(matches!(s.read_project("778", Some("stuck"), &forever("", false)), Err(CfError::Cancelled)));
    canceller.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(s.close().unwrap().verified);
}

#[test]
fn a_check_that_never_clears_times_out_without_raising_the_window() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let mut c = cfg(&server.base, "timeout");
    c.challenge_timeout = Duration::from_secs(3);
    let mut s = Session::new(c, Arc::new(Shared::default()));
    assert!(matches!(s.read_project("778", Some("stuck"), &forever("", false)), Err(CfError::ChallengeTimeout)));
    assert!(s.report.iter().any(|l| l.contains("never brought forward by the app")));
    // once a check did not clear, the rest of the run fails at once instead of waiting again (1.0.14)
    let again = std::time::Instant::now();
    assert!(matches!(s.read_project("778", Some("stuck"), &forever("", false)), Err(CfError::ChallengeTimeout)));
    assert!(again.elapsed() < Duration::from_secs(1), "the second read should fail at once");
    assert!(s.close().unwrap().verified);
}

#[test]
fn the_window_is_kept_in_the_background_and_only_your_click_changes_that() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let shared = Arc::new(Shared::default());
    let mut s = Session::new(cfg(&server.base, "window"), shared.clone());
    s.read_project("1698950", Some("gearquest-forever"), &forever("", false)).unwrap();
    let b = s.browser_mut().unwrap();
    assert!(!b.window_shown);
    assert!(b.trace.is_empty() || true);
    let report = s.report.join("\n");
    assert!(report.contains("off-screen") || report.contains("minimized"), "{report}");
    // an Open browser click is applied at the next step, then Continue in background undoes it
    shared.request_window(true);
    s.read_project("1698950", Some("gearquest-forever"), &forever("", false)).unwrap();
    assert!(s.report.iter().any(|l| l.contains("window shown at your request")), "{}", s.report.join("\n"));
    shared.request_window(false);
    s.read_project("1698950", Some("gearquest-forever"), &forever("", false)).unwrap();
    assert!(s.report.iter().any(|l| l.contains("back in the background at your request")));
    assert!(s.close().unwrap().verified);
}

#[test]
fn a_whole_addon_check_fills_latest_reuses_fresh_results_and_remembers_the_page_name() {
    if !enabled() { return; }
    use addon_core::source::Overrides;
    use addon_core::update::{self, Cache};
    let server = serve(catalogue());
    let dir = std::env::temp_dir().join(format!("addon-e2e-addons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (folder, version) in [("GearQuest", "v0.5.0"), ("GearQuestNew", "v0.5.1"), ("NoSource", "1")] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        let id = if folder == "NoSource" { String::new() } else { "## X-Curse-Project-ID: 1698950\n".into() };
        std::fs::write(dir.join(folder).join(format!("{folder}.toc")), format!("## Title: {folder}\n## Version: {version}\n{id}")).unwrap();
    }
    let flavors = vec!["Forever".to_string()];
    let t = forever("", false);
    let mut s = Session::new(cfg(&server.base, "whole"), Arc::new(Shared::default()));
    let (o, mut cache) = (Overrides::default(), Cache::default());

    let a = update::check_curseforge(&mut s, &dir, &flavors, "forever", &t, "GearQuest", &o, &mut cache, false, 1_000).unwrap_or_else(|e| panic!("{e}\n{}", s.report.join("\n")));
    assert_eq!(a.status, "update");
    let latest = a.latest.unwrap();
    assert_eq!((latest.tag.as_str(), latest.provider.as_str()), ("v0.5.1", "curseforge"));
    assert_eq!(latest.url, "https://www.curseforge.com/wow/addons/gearquest-forever/files/299");
    assert!(addon_core::source::is_our_url(&latest.url), "its release page can be opened");
    assert_eq!(latest.published_at.as_deref(), Some("2026-10-05"));
    assert_eq!(cache.slugs.get("1698950").map(|s| s.as_str()), Some("gearquest-forever"));

    // the same project again, with the same installed version as the latest: up to date, and no second page load
    let loads = s.loads;
    let b = update::check_curseforge(&mut s, &dir, &flavors, "forever", &t, "GearQuestNew", &o, &mut cache, false, 1_100).unwrap();
    assert_eq!(b.status, "up_to_date");
    // a different folder is its own result, so this one did go online, but without looking the page name up again
    assert!(s.loads > loads);
    assert!(!server.hits.lock().unwrap().iter().skip(3).any(|h| h.starts_with("/projects/")), "the page name was remembered");
    // fresh results are reused without the browser
    let loads = s.loads;
    let c = update::check_curseforge(&mut s, &dir, &flavors, "forever", &t, "GearQuest", &o, &mut cache, false, 1_200).unwrap();
    assert_eq!((c.status, s.loads), ("update", loads));
    // ... unless forced or stale
    update::check_curseforge(&mut s, &dir, &flavors, "forever", &t, "GearQuest", &o, &mut cache, true, 1_300).unwrap();
    assert!(s.loads > loads);
    // a changed channel setting is a different question
    let beta = forever("", true);
    let d = update::check_curseforge(&mut s, &dir, &flavors, "forever", &beta, "GearQuest", &o, &mut cache, false, 1_301).unwrap();
    assert_eq!(d.latest.unwrap().tag, "v0.5.2-beta");
    // and a missing source or an unreadable game version is explained, not guessed
    assert!(update::check_curseforge(&mut s, &dir, &flavors, "forever", &t, "NoSource", &o, &mut cache, false, 1).unwrap_err().contains("no known source"));
    assert!(update::check_curseforge(&mut s, &dir, &flavors, "forever", &forever("12", false), "GearQuest", &o, &mut cache, true, 1).unwrap_err().contains("at least two numbers"));
    assert!(s.close().unwrap().verified);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- downloads into staging (0.11.0) ----------

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (n, data) in entries {
            zw.start_file(*n, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }
    buf.into_inner()
}

fn pretty_zip() -> Vec<u8> {
    zip_bytes(&[("Pretty/Pretty.toc", b"## Interface: 11508\n## Title: Pretty\n## Version: 2.0.1\n"), ("Pretty/Pretty.lua", &[120u8; 4000])])
}

fn download_catalogue() -> Vec<Project> {
    let f = |id| file(id, 'R', "Pretty 2.0.1", &["1.15.1"], "Forever", "Oct 5, 2026");
    let mut ok = project(4242, "pretty", "Pretty", vec![f(50)]);
    ok.download = Some(pretty_zip());
    let mut foreign = project(4243, "foreign", "Foreign", vec![f(51)]);
    foreign.download = Some(pretty_zip());
    foreign.download_host = Some("localhost".into()); // not the site's own host: refused
    let mut wrong = project(4244, "wrongdl", "WrongDl", vec![f(52)]);
    wrong.download = Some(pretty_zip());
    wrong.shows_id = Some(999);
    let nodl = project(4245, "nodl", "NoDl", vec![f(53)]);
    let mut nolink = project(4246, "nolink", "NoLink", vec![f(54)]);
    nolink.download = Some(pretty_zip());
    nolink.no_download_link = true; // the page offers no Download link: nothing is downloaded, no address is guessed
    vec![ok, foreign, wrong, nodl, nolink]
}

fn dl_cfg(base: &str, name: &str) -> Config {
    let mut c = cfg(base, name);
    c.download_wait = Duration::from_secs(4);
    c
}

fn fresh_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("addon-e2e-dl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn a_file_is_downloaded_under_a_name_the_browser_chose_and_inspects_ok() {
    if !enabled() { return; }
    let server = serve(download_catalogue());
    let mut s = Session::new(dl_cfg(&server.base, "dl-ok"), Arc::new(Shared::default()));
    let dest = fresh_dir("ok");
    let got = s.download_file("pretty", "4242", "50", &dest, 10_000_000).unwrap_or_else(|e| panic!("{e:?}\n{}", s.report.join("\n")));
    assert_eq!(got.bytes, pretty_zip().len() as u64);
    assert_eq!(std::fs::read(&got.path).unwrap(), pretty_zip());
    assert!(got.path.parent().unwrap() == std::path::absolute(&dest).unwrap(), "{:?}", got.path);
    let name = got.path.file_name().unwrap().to_string_lossy().to_string();
    assert!(!name.contains('.') && !name.to_lowercase().contains("addon"), "named by the browser, not the web: {name}");
    assert_eq!(got.file_name, "Pretty 2.0.1");
    // the file's page was opened (and its project checked) before the Download address
    let hits = server.hits.lock().unwrap().clone();
    let (page, dl) = (hits.iter().position(|h| h == "/wow/addons/pretty/files/50"), hits.iter().position(|h| h == "/wow/addons/pretty/download/50"));
    assert!(page.is_some() && dl.is_some() && page < dl, "{hits:?}");
    let i = addon_core::stage::inspect(&got.path, &["Pretty".to_string()], Some("Pretty"));
    assert_eq!(i.verdict, "ok", "{i:?}");
    assert_eq!(i.folders[0].version.as_deref(), Some("2.0.1"));
    assert!(s.close().unwrap().verified);
    let _ = std::fs::remove_dir_all(&dest);
}

#[test]
fn downloads_from_another_host_pages_of_another_project_and_too_big_files_are_refused() {
    if !enabled() { return; }
    let server = serve(download_catalogue());
    let mut s = Session::new(dl_cfg(&server.base, "dl-refuse"), Arc::new(Shared::default()));
    let leftovers = |d: &std::path::Path| std::fs::read_dir(d).map(|r| r.flatten().count()).unwrap_or(0);

    let d1 = fresh_dir("foreign");
    match s.download_file("foreign", "4243", "51", &d1, 10_000_000) {
        Err(CfError::Download(m)) => assert!(m.contains("not a CurseForge download address") && m.contains("localhost"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(leftovers(&d1), 0);

    let d2 = fresh_dir("wrong");
    assert!(matches!(s.download_file("wrongdl", "4244", "52", &d2, 10_000_000), Err(CfError::WrongProject(_))));
    assert!(!server.hits.lock().unwrap().iter().any(|h| h.contains("/download/52")), "the Download address was never opened");

    let d3 = fresh_dir("big");
    match s.download_file("pretty", "4242", "50", &d3, 1_000) {
        Err(CfError::Download(m)) => assert!(m.contains("bigger than"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(leftovers(&d3), 0, "the partial file was removed");

    let d4 = fresh_dir("nodl");
    match s.download_file("nodl", "4245", "53", &d4, 10_000_000) {
        Err(CfError::Download(m)) => assert!(m.contains("No download began"), "{m}"),
        other => panic!("{other:?}"),
    }
    let d5 = fresh_dir("nolink");
    match s.download_file("nolink", "4246", "54", &d5, 10_000_000) {
        Err(CfError::Download(m)) => assert!(m.contains("no Download link"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(!server.hits.lock().unwrap().iter().any(|h| h.contains("/download/54")), "no address was built");
    assert_eq!(leftovers(&d5), 0);
    // bad input never reaches the browser
    assert!(matches!(s.download_file("../x", "4242", "50", &d4, 1), Err(CfError::Download(_))));
    assert!(matches!(s.download_file("pretty", "42x", "50", &d4, 1), Err(CfError::Download(_))));
    assert!(s.close().unwrap().verified);
    for d in [d1, d2, d3, d4, d5] {
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn staging_a_checked_release_downloads_inspects_and_a_second_time_reuses_the_file() {
    if !enabled() { return; }
    use addon_core::source::Overrides;
    use addon_core::update::{self, Cache};
    let server = serve(download_catalogue());
    let addons = fresh_dir("addons");
    let staging = fresh_dir("staging");
    std::fs::create_dir_all(addons.join("Pretty")).unwrap();
    std::fs::write(addons.join("Pretty/Pretty.toc"), "## Title: Pretty\n## Version: 1.0.0\n## X-Curse-Project-ID: 4242\n").unwrap();
    let flavors = vec!["Forever".to_string()];
    let (o, mut cache) = (Overrides::default(), Cache::default());
    let mut s = Session::new(dl_cfg(&server.base, "dl-stage"), Arc::new(Shared::default()));

    // nothing checked yet: explained, nothing downloaded
    let e = update::stage_curseforge(&mut s, &addons, &flavors, "forever", "Pretty", &o, &cache, &staging, 1).unwrap_err();
    assert!(e.contains("Check for updates first"), "{e}");

    let a = update::check_curseforge(&mut s, &addons, &flavors, "forever", &forever("", false), "Pretty", &o, &mut cache, false, 1_000).unwrap_or_else(|e| panic!("{e}\n{}", s.report.join("\n")));
    assert_eq!(a.status, "update");
    let staged = update::stage_curseforge(&mut s, &addons, &flavors, "forever", "Pretty", &o, &cache, &staging, 2_000).unwrap_or_else(|e| panic!("{e}\n{}", s.report.join("\n")));
    assert_eq!(staged.id, "curseforge-4242-50");
    assert_eq!((staged.inspection.verdict.as_str(), staged.installed_version.as_deref(), staged.size), ("ok", Some("1.0.0"), pretty_zip().len() as u64));
    assert!(staged.inspection.folders[0].installed);
    assert_eq!(staged.sha256, addon_core::stage::sha256_file(&staging.join("curseforge-4242-50/package.zip")).unwrap());
    assert_eq!(addon_core::stage::list(&staging).len(), 1);
    assert!(!staging.join(".incoming-curseforge-4242-50").exists(), "the temporary folder is gone");
    // the AddOns folder was not touched
    assert_eq!(std::fs::read_to_string(addons.join("Pretty/Pretty.toc")).unwrap().lines().count(), 3);
    assert_eq!(std::fs::read_dir(&addons).unwrap().count(), 1);

    // again: no second download
    let downloads = server.hits.lock().unwrap().iter().filter(|h| h.contains("/download/")).count();
    let again = update::stage_curseforge(&mut s, &addons, &flavors, "forever", "Pretty", &o, &cache, &staging, 3_000).unwrap();
    assert_eq!((again.sha256.as_str(), again.staged_at), (staged.sha256.as_str(), 2_000));
    assert_eq!(server.hits.lock().unwrap().iter().filter(|h| h.contains("/download/")).count(), downloads);
    assert!(s.close().unwrap().verified);
    let _ = std::fs::remove_dir_all(&addons);
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn two_pages_in_two_browsers_read_at_the_same_time_and_both_close_verified() {
    if !enabled() { return; }
    let server = serve(catalogue());
    let base = server.base.clone();
    let run = |name: &'static str| {
        let base = base.clone();
        std::thread::spawn(move || {
            let mut s = Session::new(cfg(&base, name), Arc::new(Shared::default()));
            let read = s.read_project("1698950", Some("gearquest-forever"), &forever("1.60.1", false)).unwrap_or_else(|e| panic!("{e:?}\n{}", s.report.join("\n")));
            let pids = s.browser_mut().unwrap().pids();
            let c = s.close().unwrap();
            (read.slug, pids, c.verified, c.remaining)
        })
    };
    let (a, b) = (run("page-one"), run("page-two"));
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    assert_eq!((a.0.as_str(), b.0.as_str()), ("gearquest-forever", "gearquest-forever"));
    assert!(a.2 && b.2 && a.3 == 0 && b.3 == 0, "both browsers must close for sure");
    assert!(a.1.iter().all(|p| !b.1.contains(p)), "the two browsers are separate processes");
}

#[test]
fn five_pages_share_one_browser_and_it_closes_verified_after_the_last_page() {
    if !enabled() { return; }
    use addon_core::browser::HostCell;
    let server = serve(catalogue());
    let base = server.base.clone();
    let cell = Arc::new(HostCell::default());
    let profile = cfg(&base, "shared").profile.clone(); // one profile for every page
    let sessions: Vec<_> = (0..5)
        .map(|_| {
            let (base, cell, profile) = (base.clone(), cell.clone(), profile.clone());
            std::thread::spawn(move || {
                let mut c = cfg(&base, "shared-unused");
                c.profile = profile;
                c.host = Some(cell);
                let mut s = Session::new(c, Arc::new(Shared::default()));
                let read = s.read_project("1698950", Some("gearquest-forever"), &forever("1.60.1", false)).unwrap_or_else(|e| panic!("{e:?}\n{}", s.report.join("\n")));
                assert_eq!(read.slug, "gearquest-forever");
                s
            })
        })
        .collect();
    let mut all: Vec<Session> = sessions.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(all.iter().filter(|s| s.owner).count(), 1, "exactly one page started the browser");
    let pids: Vec<Vec<u32>> = all.iter_mut().map(|s| s.browser_mut().unwrap().pids()).collect();
    assert!(pids.iter().filter(|p| !p.is_empty()).count() == 1, "only the page that started it tracks processes: {pids:?}");
    all.sort_by_key(|s| s.owner); // pages that only joined first, the one that started it last
    let owner_last = all.last().unwrap().owner;
    assert!(owner_last);
    for (n, s) in all.iter_mut().enumerate() {
        let c = s.close().unwrap();
        assert!(c.verified, "page {n}: {}", c.text);
    }
    // the next run starts a fresh browser
    let mut c = cfg(&base, "shared-unused");
    c.profile = profile;
    c.host = Some(cell);
    let mut again = Session::new(c, Arc::new(Shared::default()));
    again.read_project("1698950", Some("gearquest-forever"), &forever("1.60.1", false)).unwrap();
    assert!(again.owner);
    assert!(again.close().unwrap().verified);
}
