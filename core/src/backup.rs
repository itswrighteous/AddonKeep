//! Backups of the AddOns folder, with a SHA-256 checksum for every file, and restoring them.
//!
//! A backup is an ordinary folder you can open in Explorer:
//!
//! ```text
//! <backup folder>/backup-20261116-113000/
//!     manifest.json        every addon folder and file, with size and SHA-256
//!     AddOns/<addon folder>/...   exact copies
//! ```
//!
//! Making a backup only reads the AddOns folder. Restoring is the one operation that changes
//! it, and it only ever replaces whole addon folders the caller names. It never deletes
//! folders that aren't in the request, and never touches anything outside the AddOns folder
//! except a short-lived staging folder next to it (removed afterwards).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MANIFEST: &str = "manifest.json";
const DATA_DIR: &str = "AddOns";
const STAGING: &str = ".addon-scanner-staging";
const MAX_PROBLEMS_SHOWN: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Path inside the addon folder, always with "/" separators.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderEntry {
    pub name: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// "manual" for a backup you asked for, "safety" for the copy made before a restore.
    pub kind: String,
    pub created_unix: u64,
    /// The AddOns folder this was taken from.
    pub source: String,
    pub folders: Vec<FolderEntry>,
    /// Things that were left out (links, which are never followed).
    #[serde(default)]
    pub skipped: Vec<String>,
}

/// What the page shows for one backup. Listing never re-reads the files; use `verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupInfo {
    pub id: String,
    pub kind: String,
    pub created_unix: u64,
    pub source: String,
    pub folder_count: usize,
    pub file_count: usize,
    pub bytes: u64,
    pub folders: Vec<String>,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupList {
    pub root: String,
    pub backups: Vec<BackupInfo>,
    /// Folders in the backup location that look like backups but couldn't be read.
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyReport {
    pub ok: bool,
    pub files_checked: usize,
    pub problem_count: usize,
    /// The first few problems, in plain words.
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreReport {
    pub restored: Vec<String>,
    /// The automatic copy of what was replaced, if anything was replaced.
    pub safety_id: Option<String>,
    pub files_checked: usize,
    pub cleanup_note: Option<String>,
}

// ---------- small helpers ----------

fn err_at(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

/// A name that can safely be joined onto a folder: no separators, no dots-only, no drive.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// "20261116-113000" (UTC). The page shows local time from `created_unix`; this is only
/// for folder names, which sort in time order.
pub fn stamp(unix: u64) -> String {
    let (y, m, d) = civil((unix / 86_400) as i64);
    let s = unix % 86_400;
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Size and SHA-256 of a file.
pub(crate) fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut f = File::open(path).map_err(|e| err_at(path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| err_at(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hex(&hasher.finalize())))
}

/// Copy a file and hash what was read from the source while copying.
pub(crate) fn copy_hashed(src: &Path, dst: &Path) -> Result<(u64, String), String> {
    let mut input = File::open(src).map_err(|e| err_at(src, e))?;
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir).map_err(|e| err_at(dir, e))?;
    }
    let mut output = File::create(dst).map_err(|e| err_at(dst, e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buf).map_err(|e| err_at(src, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n]).map_err(|e| err_at(dst, e))?;
        total += n as u64;
    }
    output.flush().map_err(|e| err_at(dst, e))?;
    Ok((total, hex(&hasher.finalize())))
}

/// Every regular file under `dir` (relative, "/"-separated, sorted). Links are not followed;
/// they are returned in the second list instead.
pub(crate) fn walk(dir: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    fn go(base: &Path, dir: &Path, files: &mut Vec<String>, links: &mut Vec<String>) -> Result<(), String> {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .map_err(|e| err_at(dir, e))?
            .collect::<Result<_, _>>()
            .map_err(|e| err_at(dir, e))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| err_at(&path, e))?;
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if kind.is_symlink() {
                links.push(rel);
            } else if kind.is_dir() {
                go(base, &path, files, links)?;
            } else if kind.is_file() {
                files.push(rel);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    let mut links = Vec::new();
    go(dir, dir, &mut files, &mut links)?;
    Ok((files, links))
}

pub(crate) fn join_rel(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, part| p.join(part))
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join(MANIFEST);
    let text = fs::read_to_string(&path).map_err(|e| err_at(&path, e))?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if m.format != 1 {
        return Err(format!("{}: unknown backup format {}", path.display(), m.format));
    }
    if let Some(bad) = m.folders.iter().find(|f| !valid_name(&f.name)) {
        return Err(format!("{}: unsafe folder name {:?}", path.display(), bad.name));
    }
    Ok(m)
}

fn info_from(id: &str, m: &Manifest) -> BackupInfo {
    BackupInfo {
        id: id.to_string(),
        kind: m.kind.clone(),
        created_unix: m.created_unix,
        source: m.source.clone(),
        folder_count: m.folders.len(),
        file_count: m.folders.iter().map(|f| f.files.len()).sum(),
        bytes: m.folders.iter().flat_map(|f| f.files.iter()).map(|f| f.size).sum(),
        folders: m.folders.iter().map(|f| f.name.clone()).collect(),
        skipped: m.skipped.len(),
    }
}

/// Whether two folder paths are the same place, ignoring case, slash direction and a trailing slash.
pub fn same_folder(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().replace('\\', "/").trim_end_matches('/').to_lowercase();
    norm(a) == norm(b)
}

/// The two folders must not contain each other, or a backup would back itself up.
fn check_separate(addons: &Path, root: &Path) -> Result<(), String> {
    let a = fs::canonicalize(addons).map_err(|e| err_at(addons, e))?;
    let r = fs::canonicalize(root).map_err(|e| err_at(root, e))?;
    if r.starts_with(&a) {
        return Err("The backup folder is inside the AddOns folder. Choose a folder outside it in Settings.".to_string());
    }
    if a.starts_with(&r) {
        return Err("The AddOns folder is inside the backup folder. Choose a different backup folder in Settings.".to_string());
    }
    Ok(())
}

fn check_id(id: &str) -> Result<(), String> {
    if valid_name(id) && !id.starts_with('.') {
        Ok(())
    } else {
        Err(format!("\"{id}\" isn't a valid backup name."))
    }
}

// ---------- making backups ----------

/// Back up addon folders (all of them, or just those in `only`) into a new folder under
/// `root`. The copy is verified before it appears in the list. Returns `None` only when
/// `only` was given and none of those folders exist.
fn create_inner(addons: &Path, root: &Path, only: Option<&[String]>, kind: &str) -> Result<Option<BackupInfo>, String> {
    if !addons.is_dir() {
        return Err(format!("The AddOns folder doesn't exist: {}", addons.display()));
    }
    fs::create_dir_all(root).map_err(|e| format!("Couldn't create the backup folder {}: {e}", root.display()))?;
    check_separate(addons, root)?;

    // Addon folders = the directories directly inside AddOns (links are not followed).
    let mut names: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for entry in fs::read_dir(addons).map_err(|e| err_at(addons, e))? {
        let entry = entry.map_err(|e| err_at(addons, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry.file_type().map_err(|e| err_at(&entry.path(), e))?;
        if ft.is_symlink() {
            skipped.push(name);
        } else if ft.is_dir() {
            names.push(name);
        }
    }
    names.sort();
    if let Some(only) = only {
        names.retain(|n| only.iter().any(|o| o == n));
    }
    if names.is_empty() {
        return if only.is_some() { Ok(None) } else { Err("The AddOns folder has no addon folders to back up.".to_string()) };
    }

    let created = now_unix();
    let prefix = match kind {
        "safety" => "safety",
        "pre-install" => "preinstall",
        "pre-uninstall" => "preuninstall",
        _ => "backup",
    };
    let mut id = format!("{prefix}-{}", stamp(created));
    let mut n = 2;
    while root.join(&id).exists() {
        id = format!("{prefix}-{}-{n}", stamp(created));
        n += 1;
    }

    let tmp = root.join(format!(".partial-{id}"));
    let _ = fs::remove_dir_all(&tmp);
    let result = (|| -> Result<Manifest, String> {
        let data = tmp.join(DATA_DIR);
        fs::create_dir_all(&data).map_err(|e| err_at(&data, e))?;
        let mut folders = Vec::new();
        for name in &names {
            let src_dir = addons.join(name);
            let (files, links) = walk(&src_dir)?;
            for l in links {
                skipped.push(format!("{name}/{l}"));
            }
            let mut entries = Vec::new();
            // An empty addon folder still gets recreated on restore.
            fs::create_dir_all(data.join(name)).map_err(|e| err_at(&data.join(name), e))?;
            for rel in files {
                let (size, sha256) = copy_hashed(&join_rel(&src_dir, &rel), &join_rel(&data.join(name), &rel))?;
                entries.push(FileEntry { path: rel, size, sha256 });
            }
            folders.push(FolderEntry { name: name.clone(), files: entries });
        }
        let manifest = Manifest {
            format: 1,
            kind: kind.to_string(),
            created_unix: created,
            source: addons.to_string_lossy().into_owned(),
            folders,
            skipped,
        };
        let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
        fs::write(tmp.join(MANIFEST), json).map_err(|e| err_at(&tmp.join(MANIFEST), e))?;
        // The copy is read back and compared before the backup is allowed to exist.
        let report = verify_dir(&tmp)?;
        if !report.ok {
            return Err(format!(
                "The new backup didn't match its checksums ({} problem(s), e.g. {}). It was discarded.",
                report.problem_count,
                report.problems.first().cloned().unwrap_or_default()
            ));
        }
        Ok(manifest)
    })();

    match result {
        Ok(manifest) => {
            fs::rename(&tmp, root.join(&id)).map_err(|e| {
                let _ = fs::remove_dir_all(&tmp);
                format!("Couldn't finish the backup: {e}")
            })?;
            Ok(Some(info_from(&id, &manifest)))
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            Err(e)
        }
    }
}

/// Back up only the named addon folders (those that exist) with the given kind ("safety",
/// "pre-install"). `None` when none of them exist.
pub fn create_some(addons: &Path, root: &Path, only: &[String], kind: &str) -> Result<Option<BackupInfo>, String> {
    create_inner(addons, root, Some(only), kind)
}

/// Back up every addon folder in `addons` into a new folder under `root`.
pub fn create(addons: &Path, root: &Path) -> Result<BackupInfo, String> {
    create_inner(addons, root, None, "manual")?.ok_or_else(|| "Nothing to back up.".to_string())
}

// ---------- listing and verifying ----------

/// The backups under `root`, newest first. Doesn't read file contents.
pub fn list(root: &Path) -> BackupList {
    let mut backups = Vec::new();
    let mut unreadable = Vec::new();
    if let Ok(read) = fs::read_dir(root) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !entry.path().is_dir() {
                continue;
            }
            match read_manifest(&entry.path()) {
                Ok(m) => backups.push(info_from(&name, &m)),
                Err(_) if !entry.path().join(MANIFEST).exists() => {} // some other folder; not ours
                Err(_) => unreadable.push(name),
            }
        }
    }
    backups.sort_by(|a, b| b.created_unix.cmp(&a.created_unix).then(b.id.cmp(&a.id)));
    unreadable.sort();
    BackupList { root: root.to_string_lossy().into_owned(), backups, unreadable }
}

/// Read every file of the backup at `dir` and compare it to the manifest.
fn verify_dir(dir: &Path) -> Result<VerifyReport, String> {
    let manifest = read_manifest(dir)?;
    let data = dir.join(DATA_DIR);
    let mut problems: Vec<String> = Vec::new();
    let mut checked = 0usize;
    let mut expected: BTreeSet<String> = BTreeSet::new();

    for folder in &manifest.folders {
        let base = data.join(&folder.name);
        if !base.is_dir() {
            problems.push(format!("Missing folder: {}", folder.name));
        }
        for f in &folder.files {
            let shown = format!("{}/{}", folder.name, f.path);
            expected.insert(shown.clone());
            checked += 1;
            let path = join_rel(&base, &f.path);
            if !path.is_file() {
                problems.push(format!("Missing file: {shown}"));
                continue;
            }
            match hash_file(&path) {
                Ok((size, sum)) if size == f.size && sum == f.sha256 => {}
                Ok(_) => problems.push(format!("Changed (checksum differs): {shown}")),
                Err(e) => problems.push(format!("Couldn't read: {e}")),
            }
        }
    }
    // Files that are in the backup folder but not in the manifest.
    if data.is_dir() {
        let (on_disk, _) = walk(&data)?;
        for rel in on_disk {
            if !expected.contains(&rel) {
                problems.push(format!("Unexpected file: {rel}"));
            }
        }
    }
    let problem_count = problems.len();
    problems.truncate(MAX_PROBLEMS_SHOWN);
    Ok(VerifyReport { ok: problem_count == 0, files_checked: checked, problem_count, problems })
}

/// Deletes backup `id` from `root`: only a real folder (not a link) of that exact name with a readable
/// manifest inside, i.e. something this app made. Cannot be undone.
pub fn delete(root: &Path, id: &str) -> Result<(), String> {
    check_id(id)?;
    let dir = root.join(id);
    let meta = fs::symlink_metadata(&dir).map_err(|_| format!("The backup \"{id}\" is already gone."))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(format!("\"{id}\" is not a backup folder, so it was not deleted."));
    }
    read_manifest(&dir).map_err(|_| format!("\"{id}\" has no readable manifest, so it is not deleted (it may not be a backup)."))?;
    fs::remove_dir_all(&dir).map_err(|e| format!("Couldn't delete the backup \"{id}\" ({e}). Part of it may remain."))
}

/// Re-read every file in backup `id` and compare it to the checksums recorded when it was made.
pub fn verify(root: &Path, id: &str) -> Result<VerifyReport, String> {
    check_id(id)?;
    verify_dir(&root.join(id))
}

// ---------- restoring ----------

/// Put back the named addon folders from backup `id`.
///
/// 1. The whole backup is checked against its checksums; any problem stops here.
/// 2. The current versions of the folders about to be replaced are saved as a "safety" backup.
/// 3. The backed-up folders are copied to a staging folder beside AddOns and checked again.
/// 4. Each live folder is moved aside and the staged one moved in (all or nothing: if any
///    step fails, everything already swapped is put back).
/// 5. The restored folders are checked against the checksums once more before cleanup.
///
/// Addon folders that aren't named are never touched, even if they aren't in the backup.
pub fn restore(addons: &Path, root: &Path, id: &str, folders: &[String]) -> Result<RestoreReport, String> {
    restore_inner(addons, root, id, folders, &|| {})
}

/// `before_final_check` runs after the folders are swapped in and before they are checked.
/// It does nothing in the app; tests use it to prove the put-everything-back path works.
fn restore_inner(
    addons: &Path,
    root: &Path,
    id: &str,
    folders: &[String],
    before_final_check: &dyn Fn(),
) -> Result<RestoreReport, String> {
    check_id(id)?;
    if folders.is_empty() {
        return Err("Pick at least one addon folder to restore.".to_string());
    }
    let backup_dir = root.join(id);
    let manifest = read_manifest(&backup_dir)?;
    let mut wanted: Vec<&FolderEntry> = Vec::new();
    for name in folders {
        if !valid_name(name) {
            return Err(format!("\"{name}\" isn't a valid addon folder name."));
        }
        match manifest.folders.iter().find(|f| &f.name == name) {
            Some(f) if !wanted.iter().any(|w| w.name == f.name) => wanted.push(f),
            Some(_) => {}
            None => return Err(format!("\"{name}\" isn't in this backup.")),
        }
    }
    if !same_folder(&manifest.source, &addons.to_string_lossy()) {
        return Err(format!(
            "This backup was taken from {}, but the selected AddOns folder is {}. Switch to that game first. Nothing was changed.",
            manifest.source,
            addons.display()
        ));
    }
    if !addons.is_dir() {
        return Err(format!("The AddOns folder doesn't exist: {}", addons.display()));
    }
    check_separate(addons, root)?;

    // 1. The backup itself must be intact.
    let report = verify_dir(&backup_dir)?;
    if !report.ok {
        return Err(format!(
            "This backup failed its checksum check ({} problem(s), e.g. {}). Nothing was changed.",
            report.problem_count,
            report.problems.first().cloned().unwrap_or_default()
        ));
    }

    // 2. Save what is about to be replaced.
    let existing: Vec<String> = wanted.iter().filter(|f| addons.join(&f.name).is_dir()).map(|f| f.name.clone()).collect();
    let safety_id = if existing.is_empty() {
        None
    } else {
        create_inner(addons, root, Some(&existing), "safety")
            .map_err(|e| format!("Couldn't make the safety copy, so nothing was changed. {e}"))?
            .map(|i| i.id)
    };

    // 3. Stage the backed-up copies next to AddOns (same drive, so the swap is a rename).
    let parent = addons.parent().ok_or("The AddOns folder has no parent folder.")?;
    let staging = parent.join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    let new_dir = staging.join("new");
    let old_dir = staging.join("old");
    let abort = |e: String| -> String {
        let _ = fs::remove_dir_all(&staging);
        e
    };
    fs::create_dir_all(&new_dir).map_err(|e| abort(err_at(&new_dir, e)))?;
    fs::create_dir_all(&old_dir).map_err(|e| abort(err_at(&old_dir, e)))?;
    for f in &wanted {
        let src = backup_dir.join(DATA_DIR).join(&f.name);
        let dst = new_dir.join(&f.name);
        fs::create_dir_all(&dst).map_err(|e| abort(err_at(&dst, e)))?;
        for file in &f.files {
            let (size, sum) = copy_hashed(&join_rel(&src, &file.path), &join_rel(&dst, &file.path)).map_err(&abort)?;
            if size != file.size || sum != file.sha256 {
                return Err(abort(format!("{}/{} changed while copying. Nothing was changed.", f.name, file.path)));
            }
        }
    }

    // 4. Swap, all or nothing.
    let mut done: Vec<(String, bool)> = Vec::new(); // (name, an old copy was moved aside)
    let rollback = |done: &[(String, bool)]| {
        for (name, had_old) in done.iter().rev() {
            let live = addons.join(name);
            let _ = fs::remove_dir_all(&live);
            if *had_old {
                let _ = fs::rename(old_dir.join(name), &live);
            }
        }
    };
    for f in &wanted {
        let live = addons.join(&f.name);
        let had_old = live.exists();
        if had_old {
            if let Err(e) = fs::rename(&live, old_dir.join(&f.name)) {
                rollback(&done);
                return Err(abort(format!(
                    "Couldn't replace {}: {e}. Is WoW (or another program) using it? Everything was put back as it was.",
                    f.name
                )));
            }
        }
        if let Err(e) = fs::rename(new_dir.join(&f.name), &live) {
            if had_old {
                let _ = fs::rename(old_dir.join(&f.name), &live);
            }
            rollback(&done);
            return Err(abort(format!("Couldn't put {} in place: {e}. Everything was put back as it was.", f.name)));
        }
        done.push((f.name.clone(), had_old));
    }

    // 5. Check what is now live.
    before_final_check();
    let mut files_checked = 0usize;
    for f in &wanted {
        let live = addons.join(&f.name);
        for file in &f.files {
            files_checked += 1;
            let ok = matches!(hash_file(&join_rel(&live, &file.path)), Ok((s, h)) if s == file.size && h == file.sha256);
            if !ok {
                rollback(&done);
                return Err(abort(format!(
                    "After restoring, {}/{} didn't match its checksum. Everything was put back as it was.",
                    f.name, file.path
                )));
            }
        }
    }

    let cleanup_note = fs::remove_dir_all(&staging)
        .err()
        .map(|e| format!("The restore worked, but the temporary folder {} couldn't be removed ({e}). It is safe to delete.", staging.display()));
    Ok(RestoreReport {
        restored: wanted.iter().map(|f| f.name.clone()).collect(),
        safety_id,
        files_checked,
        cleanup_note,
    })
}

// ---------- is WoW running? ----------

/// True if a line list from `tasklist /FO CSV /NH` contains a WoW client (Wow.exe, WowClassic.exe, …).
pub fn csv_lists_wow(tasklist_csv: &str) -> bool {
    tasklist_csv.lines().any(|line| {
        let name = line.trim_start().trim_start_matches('"').split('"').next().unwrap_or("").to_ascii_lowercase();
        name.starts_with("wow") && name.ends_with(".exe")
    })
}

/// `Some(true/false)` when Windows could be asked, `None` when it couldn't (or not on Windows).
#[cfg(windows)]
pub fn wow_running() -> Option<bool> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(0x0800_0000) // no flashing console window
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(csv_lists_wow(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(windows))]
pub fn wow_running() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap()
    }

    /// A small AddOns folder: two addons (one with a subfolder, one empty folder) and a loose file.
    fn addons_fixture(t: &TempDir) -> (PathBuf, PathBuf) {
        t.write("wow/Interface/AddOns/Alpha/Alpha.toc", "## Title: Alpha\n");
        t.write("wow/Interface/AddOns/Alpha/libs/Lib.lua", "return 1\n");
        t.write("wow/Interface/AddOns/Beta/Beta.toc", "## Title: Beta\n");
        t.write("wow/Interface/AddOns/Beta/data/\u{e9}t\u{e9}.txt", "unicode name");
        fs::create_dir_all(t.0.join("wow/Interface/AddOns/Empty")).unwrap();
        t.write("wow/Interface/AddOns/loose.txt", "not in an addon folder");
        (t.0.join("wow/Interface/AddOns"), t.0.join("backups"))
    }

    #[test]
    fn stamps_are_utc_and_sortable() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_700_000_000), "20231114-221320");
        assert_eq!(stamp(951_782_400), "20000229-000000"); // leap day
        assert!(stamp(1_700_000_000) < stamp(1_700_000_001));
    }

    #[test]
    fn names_are_checked() {
        assert!(valid_name("Questie"));
        assert!(valid_name("Leatrix_Maps"));
        for bad in ["", ".", "..", "a/b", "a\\b", "C:", "x\0y"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn wow_process_lines() {
        let csv = "\"System\",\"4\",\"Services\",\"0\",\"8 K\"\r\n\"WowClassic.exe\",\"123\",\"Console\",\"1\",\"2 K\"\r\n";
        assert!(csv_lists_wow(csv));
        assert!(csv_lists_wow("\"Wow.exe\",\"1\"\n"));
        assert!(csv_lists_wow("\"wowt.exe\",\"1\"\n"));
        assert!(!csv_lists_wow("\"explorer.exe\",\"1\"\n\"WowUpdater.dll\",\"2\"\n"));
        assert!(!csv_lists_wow(""));
    }

    #[test]
    fn backup_copies_everything_and_verifies() {
        let t = TempDir::new("bk-create");
        let (addons, root) = addons_fixture(&t);
        let info = create(&addons, &root).unwrap();

        assert!(info.id.starts_with("backup-"));
        assert_eq!(info.kind, "manual");
        assert_eq!(info.folders, vec!["Alpha", "Beta", "Empty"]);
        assert_eq!(info.file_count, 4);
        assert_eq!(info.folder_count, 3);
        assert_eq!(read(&root.join(&info.id).join("AddOns/Alpha/libs/Lib.lua")), "return 1\n");
        assert!(root.join(&info.id).join("AddOns/Empty").is_dir(), "empty folders are kept");
        assert!(!root.join(&info.id).join("AddOns/loose.txt").exists(), "loose files aren't addon folders");

        let v = verify(&root, &info.id).unwrap();
        assert!(v.ok && v.files_checked == 4 && v.problem_count == 0, "{v:?}");

        // The AddOns folder itself is untouched.
        assert_eq!(read(&addons.join("Alpha/Alpha.toc")), "## Title: Alpha\n");
        // No half-finished leftovers.
        assert!(!fs::read_dir(&root).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".partial")));
    }

    #[test]
    fn checksums_are_the_real_sha256() {
        let t = TempDir::new("bk-sha");
        t.write("a/AddOns/X/x.txt", "abc");
        let (size, sum) = hash_file(&t.0.join("a/AddOns/X/x.txt")).unwrap();
        assert_eq!(size, 3);
        assert_eq!(sum, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn listing_is_newest_first_and_ignores_other_folders() {
        let t = TempDir::new("bk-list");
        let (addons, root) = addons_fixture(&t);
        let a = create(&addons, &root).unwrap();
        let b = create(&addons, &root).unwrap(); // same second: gets a -2 suffix
        assert_ne!(a.id, b.id);
        fs::create_dir_all(root.join("some other folder")).unwrap();
        fs::create_dir_all(root.join("broken")).unwrap();
        fs::write(root.join("broken").join(MANIFEST), "{ nope").unwrap();

        let l = list(&root);
        assert_eq!(l.backups.len(), 2);
        assert_eq!(l.unreadable, vec!["broken"]);
        assert!(l.backups[0].created_unix >= l.backups[1].created_unix);
        assert!(list(&t.0.join("does-not-exist")).backups.is_empty());
    }

    #[test]
    fn refuses_backup_folder_inside_addons_and_the_reverse() {
        let t = TempDir::new("bk-nested");
        let (addons, _) = addons_fixture(&t);
        let e = create(&addons, &addons.join("backups")).unwrap_err();
        assert!(e.contains("inside the AddOns folder"), "{e}");
        let e = create(&addons, t.0.join("wow").as_path()).unwrap_err();
        assert!(e.contains("inside the backup folder"), "{e}");
        assert!(!addons.join("backups").join("x").exists());
    }

    #[test]
    fn empty_or_missing_addons_folder_is_an_error() {
        let t = TempDir::new("bk-empty");
        fs::create_dir_all(t.0.join("AddOns")).unwrap();
        assert!(create(&t.0.join("AddOns"), &t.0.join("b")).unwrap_err().contains("no addon folders"));
        assert!(create(&t.0.join("nope"), &t.0.join("b")).unwrap_err().contains("doesn't exist"));
    }

    #[test]
    fn verify_finds_changed_missing_and_extra_files() {
        let t = TempDir::new("bk-verify");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        let data = root.join(&id).join("AddOns");

        fs::write(data.join("Alpha/Alpha.toc"), "## Title: Hacked\n").unwrap();
        fs::remove_file(data.join("Alpha/libs/Lib.lua")).unwrap();
        fs::write(data.join("Beta/extra.lua"), "x").unwrap();
        let v = verify(&root, &id).unwrap();
        assert!(!v.ok);
        assert_eq!(v.problem_count, 3);
        let all = v.problems.join("\n");
        assert!(all.contains("Changed") && all.contains("Alpha/Alpha.toc"), "{all}");
        assert!(all.contains("Missing file: Alpha/libs/Lib.lua"), "{all}");
        assert!(all.contains("Unexpected file: Beta/extra.lua"), "{all}");

        // A same-size change is still caught (checksum, not just size).
        let id2 = create(&addons, &root).unwrap().id;
        fs::write(root.join(&id2).join("AddOns/Alpha/libs/Lib.lua"), "return 2\n").unwrap();
        assert_eq!(fs::metadata(root.join(&id2).join("AddOns/Alpha/libs/Lib.lua")).unwrap().len(), 9);
        assert!(!verify(&root, &id2).unwrap().ok);
        assert!(verify(&root, "../x").is_err());
    }

    #[test]
    fn restore_puts_folders_back_exactly_and_keeps_a_safety_copy() {
        let t = TempDir::new("bk-restore");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;

        // Things change afterwards: edit, add, delete, and a folder the backup doesn't have.
        fs::write(addons.join("Alpha/Alpha.toc"), "## Title: Alpha 2\n").unwrap();
        fs::write(addons.join("Alpha/new.lua"), "new").unwrap();
        fs::remove_file(addons.join("Alpha/libs/Lib.lua")).unwrap();
        t.write("wow/Interface/AddOns/Gamma/Gamma.toc", "## Title: Gamma\n");
        fs::write(addons.join("Beta/Beta.toc"), "## Title: Beta 2\n").unwrap();

        let rep = restore(&addons, &root, &id, &["Alpha".to_string()]).unwrap();
        assert_eq!(rep.restored, vec!["Alpha"]);
        assert_eq!(rep.files_checked, 2);
        assert!(rep.cleanup_note.is_none());

        // Alpha is exactly the backed-up state: the later edit and extra file are gone.
        assert_eq!(read(&addons.join("Alpha/Alpha.toc")), "## Title: Alpha\n");
        assert_eq!(read(&addons.join("Alpha/libs/Lib.lua")), "return 1\n");
        assert!(!addons.join("Alpha/new.lua").exists());
        // Folders that weren't named are untouched, including one the backup never had.
        assert_eq!(read(&addons.join("Beta/Beta.toc")), "## Title: Beta 2\n");
        assert!(addons.join("Gamma/Gamma.toc").exists());
        assert!(addons.join("loose.txt").exists());

        // The replaced version was saved first, and is a verified backup of its own.
        let safety = rep.safety_id.unwrap();
        assert!(safety.starts_with("safety-"));
        assert_eq!(read(&root.join(&safety).join("AddOns/Alpha/Alpha.toc")), "## Title: Alpha 2\n");
        assert!(verify(&root, &safety).unwrap().ok);
        assert_eq!(list(&root).backups.iter().find(|b| b.id == safety).unwrap().kind, "safety");
        // Only Alpha was in the safety copy.
        assert_eq!(list(&root).backups.iter().find(|b| b.id == safety).unwrap().folders, vec!["Alpha"]);

        // No staging folder left behind.
        assert!(!t.0.join("wow/Interface").join(STAGING).exists());
    }

    #[test]
    fn restore_can_recreate_a_deleted_folder_and_several_at_once() {
        let t = TempDir::new("bk-restore-deleted");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        fs::remove_dir_all(addons.join("Beta")).unwrap();
        fs::write(addons.join("Alpha/Alpha.toc"), "changed").unwrap();

        let rep = restore(&addons, &root, &id, &["Beta".into(), "Alpha".into(), "Beta".into(), "Empty".into()]).unwrap();
        assert_eq!(rep.restored, vec!["Beta", "Alpha", "Empty"]);
        assert_eq!(read(&addons.join("Beta/data/\u{e9}t\u{e9}.txt")), "unicode name");
        assert_eq!(read(&addons.join("Alpha/Alpha.toc")), "## Title: Alpha\n");
        assert!(addons.join("Empty").is_dir());
        // Beta didn't exist live, Alpha and Empty did: the safety copy holds just those two.
        let safety = rep.safety_id.unwrap();
        assert_eq!(list(&root).backups.iter().find(|b| b.id == safety).unwrap().folders, vec!["Alpha", "Empty"]);
    }

    #[test]
    fn restore_with_nothing_to_replace_makes_no_safety_copy() {
        let t = TempDir::new("bk-restore-none");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        fs::remove_dir_all(addons.join("Beta")).unwrap();
        let rep = restore(&addons, &root, &id, &["Beta".to_string()]).unwrap();
        assert_eq!(rep.safety_id, None);
        assert_eq!(list(&root).backups.len(), 1);
    }

    #[test]
    fn a_damaged_backup_is_refused_and_nothing_changes() {
        let t = TempDir::new("bk-restore-damaged");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        fs::write(root.join(&id).join("AddOns/Beta/Beta.toc"), "## Title: Corrupt\n").unwrap();
        fs::write(addons.join("Alpha/Alpha.toc"), "mine").unwrap();

        let e = restore(&addons, &root, &id, &["Alpha".to_string()]).unwrap_err();
        assert!(e.contains("failed its checksum check") && e.contains("Nothing was changed"), "{e}");
        assert_eq!(read(&addons.join("Alpha/Alpha.toc")), "mine");
        assert_eq!(list(&root).backups.len(), 1, "no safety copy was made");
    }

    #[test]
    fn a_backup_only_restores_into_the_folder_it_came_from() {
        let t = TempDir::new("bk-source");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        t.write("other/AddOns/Alpha/Alpha.toc", "## Title: other game\n");
        let other = t.0.join("other/AddOns");

        let e = restore(&other, &root, &id, &["Alpha".to_string()]).unwrap_err();
        assert!(e.contains("was taken from") && e.contains("Nothing was changed"), "{e}");
        assert_eq!(read(&other.join("Alpha/Alpha.toc")), "## Title: other game\n");
        assert_eq!(list(&root).backups.len(), 1, "no safety copy either");

        assert!(same_folder("D:\\WoW\\AddOns", "d:/wow/addons/"));
        assert!(!same_folder("D:\\WoW\\AddOns", "D:\\WoW2\\AddOns"));
        // Same folder written differently still works.
        assert!(restore(&addons, &root, &id, &["Alpha".to_string()]).is_ok());
    }

    #[test]
    fn bad_requests_are_refused() {
        let t = TempDir::new("bk-restore-bad");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        assert!(restore(&addons, &root, &id, &[]).is_err());
        assert!(restore(&addons, &root, &id, &["Nope".to_string()]).unwrap_err().contains("isn't in this backup"));
        assert!(restore(&addons, &root, &id, &["../Alpha".to_string()]).is_err());
        assert!(restore(&addons, &root, "../escape", &["Alpha".to_string()]).is_err());
        assert!(restore(&addons, &root, "missing-backup", &["Alpha".to_string()]).is_err());
    }

    #[test]
    fn a_failed_final_check_puts_everything_back() {
        let t = TempDir::new("bk-rollback");
        let (addons, root) = addons_fixture(&t);
        let id = create(&addons, &root).unwrap().id;
        fs::write(addons.join("Alpha/Alpha.toc"), "## Title: Alpha 2\n").unwrap();
        fs::write(addons.join("Beta/extra.lua"), "keep me").unwrap();

        // After both folders are swapped in, damage the second one, as a failing disk might.
        let beta_file = addons.join("Beta/Beta.toc");
        let e = restore_inner(&addons, &root, &id, &["Alpha".into(), "Beta".into()], &|| {
            fs::write(&beta_file, "## Title: damaged\n").unwrap();
        })
        .unwrap_err();
        assert!(e.contains("Everything was put back"), "{e}");

        // Both folders are exactly as they were before the restore attempt.
        assert_eq!(read(&addons.join("Alpha/Alpha.toc")), "## Title: Alpha 2\n");
        assert_eq!(read(&addons.join("Beta/extra.lua")), "keep me");
        assert_eq!(read(&addons.join("Beta/Beta.toc")), "## Title: Beta\n");
        assert!(!t.0.join("wow/Interface").join(STAGING).exists(), "staging cleaned up");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let t = TempDir::new("bk-links");
        let (addons, root) = addons_fixture(&t);
        t.write("outside/secret.txt", "private");
        std::os::unix::fs::symlink(t.0.join("outside"), addons.join("Alpha/link")).unwrap();
        std::os::unix::fs::symlink(t.0.join("outside"), addons.join("LinkedAddon")).unwrap();
        let info = create(&addons, &root).unwrap();
        assert!(!info.folders.contains(&"LinkedAddon".to_string()));
        assert_eq!(info.skipped, 2);
        assert!(!root.join(&info.id).join("AddOns/Alpha/link").exists());
        assert!(verify(&root, &info.id).unwrap().ok);
    }
}
