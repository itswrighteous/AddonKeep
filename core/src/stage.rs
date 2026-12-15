//! Staging (new in 0.11.0): a downloaded addon ZIP is kept in the app's own staging folder and
//! inspected there. Nothing is installed, extracted or changed in the AddOns folder.
//!
//! Inspecting reads the ZIP's directory and the small `.toc` files inside it. It refuses (the
//! verdict is "blocked") anything that could not be installed safely later:
//! - paths that leave the folder they belong to (`..`, absolute, drive letters, backslashes),
//!   Windows device names (`CON`, `NUL`, ...), names ending in a dot or space;
//! - links, encrypted entries, two names that differ only by upper/lower case;
//! - program files (`.exe`, `.dll`, scripts, ...): addons are Lua, XML and media;
//! - an unreasonable size or compression ratio (a "ZIP bomb").
//! Softer findings are warnings (a folder with no `.toc`, loose files at the top, nested ZIPs, the
//! folder you have is not in the ZIP). The sizes are only what the ZIP says about itself; the
//! installer (0.12.0) still has to count real bytes while it extracts.

use crate::toc::{self, Toc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Biggest download that is kept.
pub const MAX_ZIP_BYTES: u64 = 200 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
pub(crate) const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_RATIO: u64 = 1000;
const RATIO_FROM: u64 = 10 * 1024 * 1024;
const MAX_NAME: usize = 240;
const MAX_TOC_BYTES: u64 = 64 * 1024;
pub(crate) const PROGRAM_EXTENSIONS: &[&str] = &["exe", "dll", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "msi", "scr", "lnk", "jar", "sh", "reg", "cpl", "hta"];
const DEVICE_NAMES: &[&str] = &["con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FolderInfo {
    pub name: String,
    pub files: usize,
    pub bytes: u64,
    /// The .toc file that was read, if the folder has one.
    pub toc: Option<String>,
    pub title: Option<String>,
    pub version: Option<String>,
    pub interface: Option<String>,
    /// A folder of this name is already in the AddOns folder (it would be replaced when installing).
    pub installed: bool,
    /// The CurseForge project the folder's .toc names (`X-Curse-Project-ID`), if it names one.
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Inspection {
    /// "ok", "warnings" or "blocked".
    pub verdict: String,
    pub folders: Vec<FolderInfo>,
    pub entries: usize,
    pub bytes: u64,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
}

fn finish(mut i: Inspection) -> Inspection {
    i.verdict = if !i.blockers.is_empty() { "blocked" } else if !i.warnings.is_empty() { "warnings" } else { "ok" }.to_string();
    i
}

/// Why one ZIP entry name can't be used, or None when it is fine.
pub fn unsafe_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("an entry with no name".into());
    }
    if name.contains('\0') {
        return Some("a name with a hidden NUL character".into());
    }
    if name.contains('\\') {
        return Some(format!("\"{name}\" uses a backslash"));
    }
    if name.starts_with('/') {
        return Some(format!("\"{name}\" is an absolute path"));
    }
    if name.contains(':') {
        return Some(format!("\"{name}\" contains a colon (drive letter or data stream)"));
    }
    if name.chars().any(|c| c.is_control()) {
        return Some(format!("\"{}\" contains control characters", name.escape_default()));
    }
    for part in name.trim_end_matches('/').split('/') {
        if part == ".." {
            return Some(format!("\"{name}\" climbs out of its folder (..)"));
        }
        if part.is_empty() {
            return Some(format!("\"{name}\" has an empty folder name"));
        }
        if part != "." && (part.ends_with('.') || part.ends_with(' ')) {
            return Some(format!("\"{name}\" has a name ending in a dot or space"));
        }
        let stem = part.split('.').next().unwrap_or("").trim_end().to_lowercase();
        if DEVICE_NAMES.contains(&stem.as_str()) {
            return Some(format!("\"{name}\" uses the Windows device name {}", stem.to_uppercase()));
        }
    }
    None
}

pub(crate) fn extension(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or("");
    file.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// Looks inside `zip_path` and says what installing it would bring. `installed` are the folder
/// names that already exist in the AddOns folder; `expected` is the addon folder this ZIP is meant
/// to update (a warning if the ZIP does not contain it). Never extracts.
pub fn inspect(zip_path: &Path, installed: &[String], expected: Option<&str>) -> Inspection {
    let mut out = Inspection::default();
    let file = match fs::File::open(zip_path) {
        Ok(f) => f,
        Err(e) => {
            out.blockers.push(format!("The downloaded file could not be opened ({e})."));
            return finish(out);
        }
    };
    let mut zip = match zip::ZipArchive::new(file) {
        Ok(z) => z,
        Err(_) => {
            out.blockers.push("The downloaded file is not a readable ZIP (it may be a web page or a damaged download).".into());
            return finish(out);
        }
    };
    if zip.len() > MAX_ENTRIES {
        out.blockers.push(format!("The ZIP holds {} entries; more than {MAX_ENTRIES} is not accepted.", zip.len()));
        return finish(out);
    }
    out.entries = zip.len();
    let installed_lower: HashSet<String> = installed.iter().map(|s| s.to_lowercase()).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut folders: BTreeMap<String, FolderInfo> = BTreeMap::new();
    let mut tocs: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    let (mut loose, mut programs, mut nested) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new());
    let mut problems: Vec<String> = Vec::new();

    for i in 0..zip.len() {
        let entry = match zip.by_index_raw(i) {
            Ok(e) => e,
            Err(_) => {
                problems.push(format!("entry {} could not be read", i + 1));
                continue;
            }
        };
        let name = entry.name().to_string();
        if let Some(why) = unsafe_name(&name) {
            problems.push(why);
            continue;
        }
        if name.len() > MAX_NAME {
            problems.push(format!("\"{}...\" has a path longer than {MAX_NAME} characters", name.chars().take(60).collect::<String>()));
            continue;
        }
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            problems.push(format!("\"{name}\" appears twice (names that differ only by upper/lower case count as the same on Windows)"));
            continue;
        }
        if entry.encrypted() {
            problems.push(format!("\"{name}\" is password-protected"));
            continue;
        }
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            problems.push(format!("\"{name}\" is a link"));
            continue;
        }
        let size = entry.size();
        out.bytes = out.bytes.saturating_add(size);
        if size >= RATIO_FROM && entry.compressed_size().max(1) * MAX_RATIO < size {
            problems.push(format!("\"{name}\" expands {}x or more (looks like a ZIP bomb)", MAX_RATIO));
            continue;
        }
        let is_dir = entry.is_dir();
        let trimmed = name.trim_end_matches('/');
        let (top, rest) = match trimmed.split_once('/') {
            Some((t, r)) => (t.to_string(), Some(r.to_string())),
            None => (trimmed.to_string(), None),
        };
        if rest.is_none() && !is_dir {
            loose.push(top);
            continue;
        }
        let info = folders.entry(top.clone()).or_insert_with(|| FolderInfo { name: top.clone(), installed: installed_lower.contains(&top.to_lowercase()), ..Default::default() });
        if is_dir {
            continue;
        }
        info.files += 1;
        info.bytes = info.bytes.saturating_add(size);
        let ext = extension(&name);
        if PROGRAM_EXTENSIONS.contains(&ext.as_str()) {
            programs.push(name.clone());
        } else if ext == "zip" || ext == "7z" || ext == "rar" {
            nested.push(name.clone());
        }
        let rest = rest.unwrap_or_default();
        if ext == "toc" && !rest.contains('/') {
            tocs.entry(top).or_default().push((i, rest));
        }
    }
    if out.bytes > MAX_TOTAL_BYTES {
        problems.push(format!("it would unpack to {} MB; more than {} MB is not accepted", out.bytes / 1_000_000, MAX_TOTAL_BYTES / 1_000_000));
    }
    if !problems.is_empty() {
        let more = problems.len().saturating_sub(5);
        problems.truncate(5);
        for p in problems {
            out.blockers.push(format!("Unsafe or unusable content: {p}."));
        }
        if more > 0 {
            out.blockers.push(format!("...and {more} more problem(s) of that kind."));
        }
    }
    if !programs.is_empty() {
        let shown: Vec<&str> = programs.iter().take(4).map(|s| s.as_str()).collect();
        out.blockers.push(format!("It contains {} program file(s) ({}{}). Addons are Lua, XML and media files, so this is refused.", programs.len(), shown.join(", "), if programs.len() > 4 { ", ..." } else { "" }));
    }
    if !loose.is_empty() {
        out.warnings.push(format!("{} file(s) sit outside any folder ({}). Only folders are ever installed, so these would be ignored.", loose.len(), loose.iter().take(3).cloned().collect::<Vec<_>>().join(", ")));
    }
    if !nested.is_empty() {
        out.warnings.push(format!("It contains another archive inside ({}). That is unusual for an addon and is never opened.", nested.iter().take(2).cloned().collect::<Vec<_>>().join(", ")));
    }
    if folders.is_empty() && out.blockers.is_empty() {
        out.blockers.push("The ZIP contains no addon folder.".into());
    }
    for (name, mut info) in folders {
        let found = tocs.get(&name).map(|v| v.as_slice()).unwrap_or(&[]);
        if let Err(why) = read_toc(&mut zip, &mut info, found) {
            out.warnings.push(format!("Folder \"{name}\": its .toc could not be read ({why})."));
        } else if info.toc.is_none() {
            out.warnings.push(format!("Folder \"{name}\" has no .toc file, so WoW would not list it as an addon."));
        }
        out.folders.push(info);
    }
    if let Some(want) = expected {
        if !out.folders.iter().any(|f| f.name.eq_ignore_ascii_case(want)) {
            out.warnings.push(format!("The ZIP has no folder named \"{want}\", the one you have installed. Its folders are: {}.", out.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    finish(out)
}

/// The .toc that WoW reads for the folder itself (`Name.toc`, then `Name_Flavor.toc` / `Name-Flavor.toc`,
/// then any other .toc directly in the folder).
fn pick_toc<'a>(folder: &str, tocs: &'a [(usize, String)]) -> Option<&'a (usize, String)> {
    let lower = folder.to_lowercase();
    tocs.iter().find(|(_, n)| n.to_lowercase() == format!("{lower}.toc")).or_else(|| tocs.iter().find(|(_, n)| {
        let n = n.to_lowercase();
        n.starts_with(&format!("{lower}_")) || n.starts_with(&format!("{lower}-"))
    })).or_else(|| tocs.first())
}

fn read_toc(zip: &mut zip::ZipArchive<fs::File>, info: &mut FolderInfo, tocs: &[(usize, String)]) -> Result<(), String> {
    let Some((index, name)) = pick_toc(&info.name, tocs) else { return Ok(()) };
    let entry = zip.by_index(*index).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    entry.take(MAX_TOC_BYTES).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let parsed = Toc::parse(&String::from_utf8_lossy(&bytes));
    let get = |k: &str| parsed.get(k).map(|f| toc::strip_formatting(&f.value)).filter(|v| !v.is_empty());
    info.toc = Some(name.clone());
    info.title = get("Title");
    info.version = get("Version");
    info.interface = get("Interface");
    info.project_id = get("X-Curse-Project-ID");
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

// ---------- the staging folder ----------

pub const MANIFEST: &str = "staged.json";
/// A number no other call in this run has used, so downloads running at the same time never share a work folder.
pub fn unique_part() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub const ZIP_NAME: &str = "package.zip";

/// What is remembered next to a staged ZIP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Staged {
    /// The folder name inside the staging folder.
    pub id: String,
    pub profile: String,
    /// The addon folder in the AddOns folder this was fetched for.
    pub addon_folder: String,
    pub project_id: String,
    pub slug: String,
    pub file_id: String,
    pub file_name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub staged_at: u64,
    /// The version installed when it was fetched (from its .toc).
    pub installed_version: Option<String>,
    pub inspection: Inspection,
}

/// The folder name for one staged file. Only digits go into it.
pub fn staged_id(project_id: &str, file_id: &str) -> Option<String> {
    let digits = |s: &str| !s.is_empty() && s.len() <= 12 && s.chars().all(|c| c.is_ascii_digit());
    (digits(project_id) && digits(file_id)).then(|| format!("curseforge-{project_id}-{file_id}"))
}

fn valid_id(id: &str) -> bool {
    is_local(id) || is_github(id) || is_wowi(id) || id.strip_prefix("curseforge-").and_then(|r| r.split_once('-')).is_some_and(|(p, f)| staged_id(p, f).as_deref() == Some(id))
}

pub fn dir_of(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("That is not a staged file.".into());
    }
    Ok(root.join(id))
}

pub fn write_manifest(root: &Path, staged: &Staged) -> Result<(), String> {
    let dir = dir_of(root, &staged.id)?;
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the staging folder ({e})"))?;
    let text = serde_json::to_string_pretty(staged).map_err(|e| e.to_string())?;
    let (tmp, path) = (dir.join("staged.json.tmp"), dir.join(MANIFEST));
    fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, &path)).map_err(|e| format!("couldn't save the staging note ({e})"))
}

pub fn read_manifest(root: &Path, id: &str) -> Result<Staged, String> {
    let path = dir_of(root, id)?.join(MANIFEST);
    let text = fs::read_to_string(&path).map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("the staging note is damaged ({e})"))
}

/// Every staged file, newest first. Folders without a readable note are left out (and left alone).
pub fn list(root: &Path) -> Vec<Staged> {
    let mut out: Vec<Staged> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
        .filter(|n| valid_id(n))
        .filter_map(|n| read_manifest(root, &n).ok())
        .collect();
    out.sort_by(|a, b| b.staged_at.cmp(&a.staged_at).then(a.id.cmp(&b.id)));
    out
}

/// Removes one staged file. Only a folder in the staging folder with the exact staged name and
/// a note inside is ever removed.
pub fn discard(root: &Path, id: &str) -> Result<(), String> {
    let dir = dir_of(root, id)?;
    if !dir.join(MANIFEST).is_file() {
        return Err("That staged file is already gone.".into());
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("couldn't remove it ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{make_zip, TempDir};
    use std::io::Write;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zw = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (n, data) in entries {
            if n.ends_with('/') {
                zw.add_directory(*n, opts).unwrap();
            } else {
                zw.start_file(*n, opts).unwrap();
                zw.write_all(data).unwrap();
            }
        }
        zw.finish().unwrap();
    }

    const TOC: &[u8] = b"## Interface: 11508\n## Title: |cff00ff00Pretty|r Addon\n## Version: 2.0.1\nPretty.lua\n";

    #[test]
    fn a_normal_addon_zip_is_ok_and_its_toc_is_read() {
        let d = TempDir::new("stage-ok");
        let z = d.0.join("a.zip");
        write_zip(&z, &[("Pretty/", b""), ("Pretty/Pretty.toc", TOC), ("Pretty/Pretty.lua", b"print(1)"), ("PrettyOptions/PrettyOptions.toc", b"## Title: Options\n")]);
        let i = inspect(&z, &["Pretty".to_string()], Some("Pretty"));
        assert_eq!(i.verdict, "ok", "{:?}", i);
        assert_eq!(i.folders.len(), 2);
        let p = &i.folders[0];
        assert_eq!((p.name.as_str(), p.files, p.installed), ("Pretty", 2, true));
        assert_eq!(p.title.as_deref(), Some("Pretty Addon"));
        assert_eq!((p.version.as_deref(), p.interface.as_deref(), p.toc.as_deref()), (Some("2.0.1"), Some("11508"), Some("Pretty.toc")));
        assert!(!i.folders[1].installed);
    }

    #[test]
    fn paths_that_escape_are_blocked() {
        for bad in ["../evil.lua", "Addon/../../evil.lua", "/abs/x.lua", "C:/x.lua", "Addon\\x.lua", "Addon/x.lua:stream", "Addon/CON.lua", "Addon/nul", "Addon/x. "] {
            let d = TempDir::new("stage-bad");
            let z = d.0.join("a.zip");
            write_zip(&z, &[("Addon/Addon.toc", b"## Title: A\n"), (bad, b"x")]);
            let i = inspect(&z, &[], None);
            assert_eq!(i.verdict, "blocked", "{bad}: {:?}", i);
        }
        assert!(unsafe_name("Addon/Sub/file.lua").is_none());
        assert!(unsafe_name("Addon/Libs/").is_none());
    }

    #[test]
    fn programs_duplicates_and_non_zips_are_blocked() {
        let d = TempDir::new("stage-more");
        let z = d.0.join("a.zip");
        write_zip(&z, &[("Addon/Addon.toc", b"## Title: A\n"), ("Addon/helper.EXE", b"MZ")]);
        let i = inspect(&z, &[], None);
        assert_eq!(i.verdict, "blocked");
        assert!(i.blockers.iter().any(|b| b.contains("program file")), "{:?}", i.blockers);

        let z2 = d.0.join("b.zip");
        write_zip(&z2, &[("Addon/Addon.toc", b"## Title: A\n"), ("Addon/File.lua", b"1"), ("Addon/file.lua", b"2")]);
        assert_eq!(inspect(&z2, &[], None).verdict, "blocked");

        let page = d.0.join("page.zip");
        fs::write(&page, "<html>Just a moment...</html>").unwrap();
        let i = inspect(&page, &[], None);
        assert_eq!(i.verdict, "blocked");
        assert!(i.blockers[0].contains("not a readable ZIP"));
        assert_eq!(inspect(&d.0.join("missing.zip"), &[], None).verdict, "blocked");
    }

    #[test]
    fn softer_findings_are_warnings() {
        let d = TempDir::new("stage-warn");
        let z = d.0.join("a.zip");
        write_zip(&z, &[("Other/Other.toc", b"## Title: O\n"), ("README.txt", b"hi"), ("NoToc/File.lua", b"1"), ("Other/more.zip", b"PK")]);
        let i = inspect(&z, &[], Some("Mine"));
        assert_eq!(i.verdict, "warnings", "{:?}", i);
        let all = i.warnings.join(" | ");
        for want in ["sit outside any folder", "no .toc", "another archive", "no folder named \"Mine\""] {
            assert!(all.contains(want), "{want} in {all}");
        }
        let empty = d.0.join("e.zip");
        make_zip(&empty, &[]);
        assert_eq!(inspect(&empty, &[], None).verdict, "blocked");
    }

    #[test]
    fn a_flavored_toc_is_read_when_there_is_no_plain_one() {
        let d = TempDir::new("stage-flavor");
        let z = d.0.join("a.zip");
        write_zip(&z, &[("Fl/Fl_Vanilla.toc", b"## Version: 9.9\n"), ("Fl/Fl.lua", b"1")]);
        let i = inspect(&z, &[], None);
        assert_eq!(i.verdict, "ok");
        assert_eq!(i.folders[0].toc.as_deref(), Some("Fl_Vanilla.toc"));
        assert_eq!(i.folders[0].version.as_deref(), Some("9.9"));
    }

    #[test]
    fn a_compressed_zip_like_the_real_ones_is_read_too() {
        // CurseForge's ZIPs are Deflate-compressed; the first real download exposed that the
        // tests only used stored (uncompressed) entries.
        let d = TempDir::new("stage-deflate");
        let z = d.0.join("a.zip");
        let mut zw = zip::ZipWriter::new(fs::File::create(&z).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("Real/Real.toc", opts).unwrap();
        zw.write_all(&[TOC, &b"## Notes: padding padding padding padding\n".repeat(50)].concat()).unwrap();
        zw.start_file("Real/Real.lua", opts).unwrap();
        zw.write_all(&[b'a'; 5000]).unwrap();
        zw.finish().unwrap();
        let i = inspect(&z, &[], Some("Real"));
        assert_eq!(i.verdict, "ok", "{i:?}");
        assert_eq!((i.folders[0].toc.as_deref(), i.folders[0].version.as_deref()), (Some("Real.toc"), Some("2.0.1")));
    }

    #[test]
    fn the_projects_id_in_the_toc_must_match_and_missing_sibling_folders_are_flagged() {
        let d = TempDir::new("stage-project");
        let z = d.0.join("a.zip");
        write_zip(&z, &[("A/A.toc", b"## Title: A\n## X-Curse-Project-ID: 5\n"), ("A/a.lua", b"1")]);
        // right project, nothing missing
        let ok = apply_project(inspect(&z, &[], None), "5", &["A".to_string()]);
        assert_eq!((ok.verdict.as_str(), ok.folders[0].project_id.as_deref()), ("ok", Some("5")), "{ok:?}");
        // another project: refused
        let bad = apply_project(inspect(&z, &[], None), "6", &[]);
        assert_eq!(bad.verdict, "blocked");
        assert!(bad.blockers[0].contains("project 5, not 6"), "{:?}", bad.blockers);
        // an installed folder of the same project that the ZIP lacks: an incomplete package is refused
        let part = apply_project(inspect(&z, &[], None), "5", &["A".to_string(), "A_Options".to_string()]);
        assert_eq!(part.verdict, "blocked");
        assert!(part.blockers.iter().any(|w| w.contains("Incomplete package") && w.contains("A_Options") && w.contains("mixed versions")), "{:?}", part.blockers);
        // a package that carries another project's small addon (Dominos + Masque_Dominos) is fine when it is clearly this
        // project's package, unless that folder would replace an installed addon of yet another project
        let zb = d.0.join("bundle.zip");
        write_zip(&zb, &[("Dom/Dom.toc", b"## Title: Dom
"), ("Masque_Dom/Masque_Dom.toc", b"## X-Curse-Project-ID: 99
")]);
        let fine = apply_project_with(inspect(&zb, &[], Some("Dom")), "6", &[], Some("Dom"), &|_| None);
        assert_eq!(fine.verdict, "ok", "{:?}", fine.blockers);
        let same_here = apply_project_with(inspect(&zb, &[], Some("Dom")), "6", &[], Some("Dom"), &|n| (n == "Masque_Dom").then(|| "99".to_string()));
        assert_eq!(same_here.verdict, "ok");
        let other_here = apply_project_with(inspect(&zb, &[], Some("Dom")), "6", &[], Some("Dom"), &|n| (n == "Masque_Dom").then(|| "77".to_string()));
        assert_eq!(other_here.verdict, "blocked");
        let not_ours = apply_project_with(inspect(&zb, &[], Some("Other")), "6", &[], Some("Other"), &|_| None);
        assert_eq!(not_ours.verdict, "blocked", "nothing in it is this project's");
        // a .toc that names no project is not held against the file
        let z2 = d.0.join("b.zip");
        write_zip(&z2, &[("B/B.toc", b"## Title: B\n"), ("B/b.lua", b"1")]);
        assert_eq!(apply_project(inspect(&z2, &[], None), "9", &["B".to_string()]).verdict, "ok");
    }

    #[test]
    fn installed_folders_are_matched_to_a_project_by_their_own_toc() {
        let d = TempDir::new("stage-siblings");
        d.write("A/A.toc", "## X-Curse-Project-ID: 5\n");
        d.write("A_Options/A_Options.toc", "## X-Curse-Project-ID: 5\n");
        d.write("Other/Other.toc", "## X-Curse-Project-ID: 7\n");
        d.write("NoId/NoId.toc", "## Title: x\n");
        assert_eq!(installed_of_project(&d.0, &[], "5"), vec!["A".to_string(), "A_Options".to_string()]);
        assert!(installed_of_project(&d.0, &[], "99").is_empty());
    }

    #[test]
    fn sha256_matches_the_known_value() {
        let d = TempDir::new("stage-sha");
        d.write("abc.txt", "abc");
        assert_eq!(sha256_file(&d.0.join("abc.txt")).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    fn staged(id: &str, at: u64) -> Staged {
        Staged { id: id.into(), profile: "forever".into(), addon_folder: "Pretty".into(), project_id: "1".into(), slug: "pretty".into(), file_id: "2".into(), file_name: "2.0.1".into(), url: "u".into(), sha256: "s".into(), size: 3, staged_at: at, installed_version: None, inspection: Inspection::default() }
    }

    #[test]
    fn staged_files_are_listed_newest_first_and_only_exact_ones_are_removed() {
        let d = TempDir::new("stage-list");
        assert_eq!(staged_id("324944", "9700946").as_deref(), Some("curseforge-324944-9700946"));
        assert!(staged_id("../x", "1").is_none() && staged_id("1", "").is_none());
        write_manifest(&d.0, &staged("curseforge-1-2", 10)).unwrap();
        write_manifest(&d.0, &staged("curseforge-1-3", 20)).unwrap();
        fs::create_dir_all(d.0.join("not-staged")).unwrap();
        fs::write(d.0.join("not-staged").join("keep.txt"), "x").unwrap();
        let l = list(&d.0);
        assert_eq!(l.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["curseforge-1-3", "curseforge-1-2"]);
        assert!(discard(&d.0, "not-staged").is_err());
        assert!(discard(&d.0, "..").is_err());
        assert!(d.0.join("not-staged/keep.txt").exists());
        discard(&d.0, "curseforge-1-2").unwrap();
        assert!(!d.0.join("curseforge-1-2").exists());
        assert!(discard(&d.0, "curseforge-1-2").is_err());
        assert_eq!(list(&d.0).len(), 1);
    }
}

// ---------- is this really that project's file? ----------

/// The installed addon folders whose own .toc names CurseForge project `project_id` (they belong
/// to the same package as the addon being updated).
pub fn installed_of_project(addons: &Path, flavors: &[String], project_id: &str) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(addons)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
        .filter(|n| crate::scan::scan_one(addons, n, flavors).curse_id.as_deref() == Some(project_id))
        .collect();
    out.sort();
    out
}

/// Adds what is known about the project to an inspection and settles its verdict again:
/// - a folder whose .toc names a DIFFERENT CurseForge project is refused (the file is not that
///   project's, whatever the page said);
/// - installed folders of the same project that are missing from the ZIP are a warning: they
///   would stay at the old version next to the new ones (mixed versions), so the file needs a look.
/// A .toc that names no project is not held against the file: the page it came from was checked.
pub fn apply_project(i: Inspection, project_id: &str, installed_same_project: &[String]) -> Inspection {
    apply_project_with(i, project_id, installed_same_project, None, &|_| None)
}

/// `apply_project` with what is installed here (1.0.9). A package may carry a small addon of another project alongside its
/// own folders (Dominos ships Masque_Dominos, a Masque skin whose .toc names Masque's project). Such a folder is allowed
/// when the ZIP is clearly this project's (a folder names this project, or the ZIP holds the addon being updated and that
/// folder names no other project) and the folder would not replace an installed addon of yet another project.
pub fn apply_project_with(mut i: Inspection, project_id: &str, installed_same_project: &[String], expected: Option<&str>, installed_project: &dyn Fn(&str) -> Option<String>) -> Inspection {
    let own = i.folders.iter().any(|f| f.project_id.as_deref() == Some(project_id))
        || expected.is_some_and(|e| i.folders.iter().any(|f| f.name.eq_ignore_ascii_case(e) && f.project_id.is_none()));
    for f in &i.folders {
        if let Some(p) = f.project_id.as_deref().filter(|p| *p != project_id) {
            if !own {
                i.blockers.push(format!("Folder \"{}\" says it belongs to CurseForge project {p}, not {project_id} (this addon's source). Refused.", f.name));
            } else if let Some(other) = installed_project(&f.name).filter(|z| z != p) {
                i.blockers.push(format!("Folder \"{}\" in this ZIP says it belongs to CurseForge project {p}, but the installed \"{}\" is project {other}. Installing would replace one addon with another, so it is refused.", f.name, f.name));
            }
        }
    }
    let missing: Vec<&String> = installed_same_project.iter().filter(|n| !i.folders.iter().any(|f| f.name.eq_ignore_ascii_case(n))).collect();
    if !missing.is_empty() {
        i.blockers.push(incomplete_package(&missing));
    }
    finish(i)
}

/// AddonKeep's rule (0.23.3): one package is one archive. Folders of the same project that are installed but not in the
/// ZIP would stay at the old version next to the new ones, so the file is refused instead of half-installed.
fn incomplete_package(missing: &[&String]) -> String {
    format!(
        "Incomplete package: the installed folder{} of this same project {} not in this ZIP: {}. Installing it would leave {} at the old version next to the new ones (mixed versions), so it is refused. If a part was removed on purpose, uninstall that folder first and try again.",
        if missing.len() == 1 { "" } else { "s" },
        if missing.len() == 1 { "is" } else { "are" },
        missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
        if missing.len() == 1 { "it" } else { "them" }
    )
}

/// `inspect` plus the project checks, reading the installed addons from `addons`.
pub fn inspect_for_project(zip_path: &Path, addons: &Path, flavors: &[String], installed: &[String], expected: Option<&str>, project_id: &str) -> Inspection {
    let same = installed_of_project(addons, flavors, project_id);
    let here = |name: &str| if addons.join(name).is_dir() { crate::scan::scan_one(addons, name, flavors).curse_id } else { None };
    apply_project_with(inspect(zip_path, installed, expected), project_id, &same, expected, &here)
}

// ---------- ZIPs from this PC and from GitHub (0.19.0, 0.20.0) ----------

fn hex16(sha256: &str) -> Option<String> {
    (sha256.len() >= 16 && sha256.chars().take(16).all(|c| c.is_ascii_hexdigit())).then(|| sha256[..16].to_ascii_lowercase())
}

/// The staged name of a ZIP that came from this PC: its first 16 SHA-256 digits (the same file is
/// the same staged item, whatever it is called).
pub fn local_id(sha256: &str) -> Option<String> {
    hex16(sha256).map(|h| format!("local-{h}"))
}

/// The staged name of a release file fetched from GitHub (named by its content, like a local ZIP).
pub fn github_id(sha256: &str) -> Option<String> {
    hex16(sha256).map(|h| format!("github-{h}"))
}

/// The staged name of a file fetched from WoWInterface.
pub fn wowi_id(sha256: &str) -> Option<String> {
    hex16(sha256).map(|h| format!("wowi-{h}"))
}

fn has_hex16(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|h| h.len() == 16 && h.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn is_local(id: &str) -> bool {
    has_hex16(id, "local-")
}

pub fn is_github(id: &str) -> bool {
    has_hex16(id, "github-")
}

pub fn is_wowi(id: &str) -> bool {
    has_hex16(id, "wowi-")
}

/// A ZIP with no CurseForge page to check it against (from this PC or from GitHub): the checks are about
/// what the files say about themselves. A folder whose .toc names a project other than the one the
/// installed folder of the same name belongs to is refused (it would replace one addon with another);
/// installed folders of a project the ZIP carries a part of are flagged when the ZIP lacks them. With
/// `expected` (the addon being updated) a ZIP without that folder is flagged too.
pub fn inspect_local_for(zip_path: &Path, addons: &Path, flavors: &[String], installed: &[String], expected: Option<&str>) -> Inspection {
    let mut i = inspect(zip_path, installed, expected);
    let mut projects: Vec<String> = Vec::new();
    for f in &i.folders {
        if let Some(p) = &f.project_id {
            if !projects.contains(p) {
                projects.push(p.clone());
            }
        }
        if f.installed {
            let have = crate::scan::scan_one(addons, &f.name, flavors).curse_id;
            if let (Some(a), Some(b)) = (&f.project_id, have) {
                if *a != b {
                    i.blockers.push(format!("Folder \"{}\" in this ZIP says it belongs to CurseForge project {a}, but the installed \"{}\" is project {b}. Installing would replace one addon with another. Refused.", f.name, f.name));
                }
            }
        }
    }
    for p in projects {
        let siblings = installed_of_project(addons, flavors, &p);
        let missing: Vec<&String> = siblings.iter().filter(|n| !i.folders.iter().any(|f| f.name.eq_ignore_ascii_case(n))).collect();
        if !missing.is_empty() {
            i.blockers.push(incomplete_package(&missing));
        }
    }
    finish(i)
}

pub fn inspect_local(zip_path: &Path, addons: &Path, flavors: &[String], installed: &[String]) -> Inspection {
    inspect_local_for(zip_path, addons, flavors, installed, None)
}

/// Where a staged file came from and what is known about it.
pub struct Origin {
    /// "local", "github" or "wowinterface".
    pub kind: &'static str,
    /// The name to show (a local file's own name when None).
    pub name: Option<String>,
    /// The release page (GitHub) or empty.
    pub url: String,
    /// `owner/repo` (GitHub) or empty.
    pub slug: String,
    /// The addon folder this was fetched for (GitHub), or None.
    pub expected: Option<String>,
    /// Something to say about the file that the inspection can't, shown as a warning.
    pub warning: Option<String>,
}

impl Origin {
    pub fn local() -> Origin {
        Origin { kind: "local", name: None, url: String::new(), slug: String::new(), expected: None, warning: None }
    }
}

pub fn stage_local(src: &Path, staging: &Path, addons: &Path, flavors: &[String], profile: &str, now: u64) -> Result<Staged, String> {
    stage_from(src, staging, addons, flavors, profile, now, &Origin::local())
}

/// Copies a ZIP into staging (the source is only read, never changed or deleted), checks the copy
/// against the original, and inspects it. The same file again is reused.
pub fn stage_from(src: &Path, staging: &Path, addons: &Path, flavors: &[String], profile: &str, now: u64, origin: &Origin) -> Result<Staged, String> {
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let meta = fs::metadata(src).map_err(|_| format!("\"{name}\" can't be read."))?;
    if !meta.is_file() {
        return Err(format!("\"{name}\" is not a file."));
    }
    if !name.to_ascii_lowercase().ends_with(".zip") {
        return Err(format!("\"{name}\" is not a .zip file (only ZIP archives can be installed)."));
    }
    if meta.len() > MAX_ZIP_BYTES {
        return Err(format!("\"{name}\" is bigger than the {} MB limit.", MAX_ZIP_BYTES / 1_000_000));
    }
    fs::create_dir_all(staging).map_err(|e| format!("couldn't create the staging folder ({e})"))?;
    let incoming = staging.join(format!(".incoming-{}-{}-{}", origin.kind, std::process::id(), unique_part()));
    let _ = fs::remove_dir_all(&incoming);
    fs::create_dir_all(&incoming).map_err(|e| e.to_string())?;
    let tmp = incoming.join(ZIP_NAME);
    let result = (|| -> Result<Staged, String> {
        let (size, sha) = crate::backup::copy_hashed(src, &tmp)?;
        if sha256_file(&tmp)? != sha {
            return Err(format!("The copy of \"{name}\" didn't match the original. Nothing was kept."));
        }
        let id = match origin.kind {
            "github" => github_id(&sha),
            "wowinterface" => wowi_id(&sha),
            _ => local_id(&sha),
        }
        .ok_or("The file could not be fingerprinted.")?;
        let dir = dir_of(staging, &id)?;
        let installed: Vec<String> = fs::read_dir(addons).map(|d| d.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        if !dir.join(ZIP_NAME).is_file() || sha256_file(&dir.join(ZIP_NAME)).ok().as_deref() != Some(&sha) {
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the staging folder ({e})"))?;
            fs::rename(&tmp, dir.join(ZIP_NAME)).map_err(|e| format!("couldn't move the copy into staging ({e})"))?;
        }
        let zip = dir.join(ZIP_NAME);
        let mut inspection = inspect_local_for(&zip, addons, flavors, &installed, origin.expected.as_deref());
        if let Some(w) = &origin.warning {
            inspection.warnings.push(w.clone());
            inspection = finish(inspection);
        }
        let first = origin.expected.clone().unwrap_or_else(|| inspection.folders.first().map(|f| f.name.clone()).unwrap_or_default());
        let staged = Staged {
            id: id.clone(),
            profile: profile.to_string(),
            addon_folder: first.clone(),
            project_id: String::new(),
            slug: origin.slug.clone(),
            file_id: String::new(),
            file_name: origin.name.clone().unwrap_or_else(|| name.clone()),
            url: origin.url.clone(),
            sha256: sha,
            size,
            staged_at: now,
            installed_version: (!first.is_empty()).then(|| crate::scan::scan_one(addons, &first, flavors).version).flatten(),
            inspection,
        };
        write_manifest(staging, &staged)?;
        Ok(staged)
    })();
    let _ = fs::remove_dir_all(&incoming);
    result
}
