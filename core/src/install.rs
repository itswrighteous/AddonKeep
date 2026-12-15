//! Installing a staged download into the AddOns folder (new in 0.12.0), and undoing it.
//!
//! This is the second place the app changes the AddOns folder (the first is restoring a backup),
//! and it follows the same rules:
//! 1. The staged ZIP must still match the checksum taken when it was downloaded, and inspecting it
//!    again must not refuse it.
//! 2. It is unpacked into a work folder next to AddOns (same drive), with every path checked again
//!    and every byte counted; nothing is written anywhere else.
//! 3. The addon folders it will replace are backed up first ("Before install" backup, verified).
//! 4. The journal (`installs.json`) records what is about to happen before anything moves.
//! 5. Each folder is swapped in whole; if any step fails, every folder already swapped is put back.
//! 6. What is now live is checked against the checksums taken while unpacking.
//! If the app stops in the middle (crash, power cut), `recover` puts the old folders back the next
//! time it runs. Only folders that are in the ZIP are ever touched; loose files are ignored.
//!
//! Undo ("Restore previous version") puts the replaced folders back from that backup (with its own
//! safety copy), and removes folders the install added only if they are unchanged since (after
//! backing them up too).

use crate::backup::{self, FileEntry};
use crate::stage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The work folder next to AddOns while an install runs.
pub const WORK: &str = ".addon-scanner-install";
const MAX_JOURNAL: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct JournalEntry {
    pub id: String,
    /// "install" (also when empty: entries from 0.12.0-0.15.0) or "uninstall".
    #[serde(default)]
    pub kind: String,
    pub started: u64,
    pub finished: Option<u64>,
    /// "preparing", "swapping" (both mean: not finished), "installed", "failed", "recovered", "undone".
    pub status: String,
    pub profile: String,
    /// The AddOns folder it went into.
    pub addons: String,
    /// The addon folder the download was fetched for.
    pub addon_folder: String,
    pub staged_id: String,
    pub file_name: String,
    pub url: String,
    pub version_before: Option<String>,
    pub version_after: Option<String>,
    /// Every folder from the ZIP, as the ZIP names them.
    pub folders: Vec<String>,
    /// Folders that existed and were replaced, as they were named on disk (they are in the backup).
    pub replaced: Vec<String>,
    /// Folders that did not exist before.
    pub added: Vec<String>,
    pub backup_id: Option<String>,
    pub work_dir: String,
    /// What was written into the added folders, so an undo can tell whether they changed since.
    #[serde(default)]
    pub added_files: BTreeMap<String, Vec<FileEntry>>,
    #[serde(default)]
    pub ignored: Vec<String>,
    pub note: Option<String>,
}

impl JournalEntry {
    fn unfinished(&self) -> bool {
        self.status == "preparing" || self.status == "swapping"
    }
}

/// Every install, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Journal {
    pub entries: Vec<JournalEntry>,
}

impl Journal {
    /// A missing journal is empty. An unreadable one is an error: it may hold an unfinished
    /// install, so nothing new may start until it is looked at.
    pub fn load(path: &Path) -> Result<Journal, String> {
        match fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| format!("The install journal ({}) can't be read ({e}). Nothing was changed. Move that file away to continue.", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Journal::default()),
            Err(e) => Err(format!("The install journal ({}) can't be read ({e}). Nothing was changed.", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut copy = self.clone();
        let extra = copy.entries.len().saturating_sub(MAX_JOURNAL);
        // never drop an unfinished entry
        let mut dropped = 0;
        copy.entries.retain(|e| {
            if dropped < extra && !e.unfinished() {
                dropped += 1;
                false
            } else {
                true
            }
        });
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {} ({e})", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&copy).map_err(|e| e.to_string())?;
        fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("Couldn't save the install journal ({e})"))
    }

    fn put(&mut self, entry: &JournalEntry) {
        match self.entries.iter_mut().find(|e| e.id == entry.id) {
            Some(e) => *e = entry.clone(),
            None => self.entries.push(entry.clone()),
        }
    }

    /// The last install of `addon_folder` in this game that is still in place, if any.
    pub fn current_for(&self, profile: &str, addon_folder: &str) -> Option<&JournalEntry> {
        self.entries.iter().rev().find(|e| e.profile == profile && e.status == "installed" && (e.addon_folder == addon_folder || e.folders.iter().any(|f| f.eq_ignore_ascii_case(addon_folder))))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallReport {
    pub journal_id: String,
    pub installed: Vec<String>,
    pub replaced: Vec<String>,
    pub added: Vec<String>,
    pub backup_id: Option<String>,
    pub version_before: Option<String>,
    pub version_after: Option<String>,
    pub files: usize,
    pub ignored: Vec<String>,
    pub warnings: Vec<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UndoReport {
    pub restored: Vec<String>,
    pub removed: Vec<String>,
    /// Added folders that changed since the install and were therefore left in place.
    pub kept: Vec<String>,
    pub safety_ids: Vec<String>,
    pub note: Option<String>,
}

fn stamp_id(now: u64, journal: &Journal) -> String {
    let base = format!("install-{}", backup::stamp(now));
    let mut id = base.clone();
    let mut n = 2;
    while journal.entries.iter().any(|e| e.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// The name of a folder directly inside `addons` that matches `name` ignoring case (Windows sees
/// them as the same folder), and whether it is a real folder rather than a link.
fn on_disk(addons: &Path, name: &str) -> Result<Option<(String, bool)>, String> {
    for entry in fs::read_dir(addons).map_err(|e| format!("{}: {e}", addons.display()))?.flatten() {
        let n = entry.file_name().to_string_lossy().into_owned();
        if n.eq_ignore_ascii_case(name) {
            let real = entry.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false);
            return Ok(Some((n, real)));
        }
    }
    Ok(None)
}

// ---------- unpacking ----------

pub(crate) struct Unpacked {
    pub folders: Vec<String>,
    pub files: BTreeMap<String, Vec<FileEntry>>,
    pub ignored: Vec<String>,
}

/// Unpacks the folders of `zip_path` into `dest` (which must not exist yet). Every name is checked
/// again, links / encrypted entries / program files are refused, and the bytes really written are
/// counted against what the ZIP says and against the total limit.
pub(crate) fn unpack(zip_path: &Path, dest: &Path) -> Result<Unpacked, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("Couldn't open the staged file ({e})"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("The staged file is not a readable ZIP ({e})"))?;
    fs::create_dir_all(dest).map_err(|e| format!("Couldn't create {} ({e})", dest.display()))?;
    let mut out = Unpacked { folders: Vec::new(), files: BTreeMap::new(), ignored: Vec::new() };
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("Entry {} of the ZIP can't be read ({e})", i + 1))?;
        let name = entry.name().to_string();
        if let Some(why) = stage::unsafe_name(&name) {
            return Err(format!("Refused: {why}."));
        }
        if entry.encrypted() || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(format!("Refused: \"{name}\" is a link or password-protected."));
        }
        let trimmed = name.trim_end_matches('/');
        let parts: Vec<&str> = trimmed.split('/').collect();
        if parts.contains(&".") {
            return Err(format!("Refused: \"{name}\" has a \".\" folder name."));
        }
        let top = parts[0].to_string();
        if parts.len() == 1 && !entry.is_dir() {
            out.ignored.push(top);
            continue;
        }
        if !out.folders.contains(&top) {
            if out.folders.iter().any(|f| f.eq_ignore_ascii_case(&top)) {
                return Err(format!("Refused: two folders named \"{top}\" that differ only by upper/lower case."));
            }
            out.folders.push(top.clone());
            fs::create_dir_all(dest.join(&top)).map_err(|e| format!("Couldn't create {top} ({e})"))?;
        }
        let mut path = dest.to_path_buf();
        for p in &parts {
            path.push(p);
        }
        if entry.is_dir() {
            fs::create_dir_all(&path).map_err(|e| format!("Couldn't create {trimmed} ({e})"))?;
            continue;
        }
        if stage::PROGRAM_EXTENSIONS.contains(&stage::extension(&name).as_str()) {
            return Err(format!("Refused: \"{name}\" is a program file."));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Couldn't create the folder for {trimmed} ({e})"))?;
        }
        let declared = entry.size();
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| format!("Couldn't write {trimmed} ({e})"))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut written = 0u64;
        let mut limited = (&mut entry).take(declared + 1);
        loop {
            let n = limited.read(&mut buf).map_err(|e| format!("Couldn't unpack {trimmed} ({e})"))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            total += n as u64;
            if written > declared || total > stage::MAX_TOTAL_BYTES {
                return Err(format!("Refused: \"{trimmed}\" holds more data than the ZIP says (or the total is too big)."));
            }
            hasher.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(|e| format!("Couldn't write {trimmed} ({e})"))?;
        }
        if written != declared {
            return Err(format!("\"{trimmed}\" is shorter than the ZIP says; the file may be damaged."));
        }
        f.sync_all().map_err(|e| format!("Couldn't write {trimmed} ({e})"))?;
        let rel = parts[1..].join("/");
        out.files.entry(top).or_default().push(FileEntry { path: rel, size: written, sha256: hasher.finalize().iter().map(|b| format!("{b:02x}")).collect() });
    }
    if out.folders.is_empty() {
        return Err("The ZIP contains no addon folder.".into());
    }
    Ok(out)
}

fn matches(dir: &Path, files: &[FileEntry]) -> Result<bool, String> {
    let (on_disk, links) = backup::walk(dir)?;
    if !links.is_empty() || on_disk.len() != files.len() {
        return Ok(false);
    }
    for f in files {
        match backup::hash_file(&backup::join_rel(dir, &f.path)) {
            Ok((s, h)) if s == f.size && h == f.sha256 => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

// ---------- installing ----------

/// Where the work happens and where things are recorded.
pub struct Places<'a> {
    pub addons: &'a Path,
    pub backups: &'a Path,
    pub staging: &'a Path,
    pub journal: &'a Path,
}

/// Installs staged file `staged_id` into the AddOns folder of game `profile` (see the module notes).
pub fn install(at: &Places, profile: &str, flavors: &[String], staged_id: &str, now: u64) -> Result<InstallReport, String> {
    install_inner(at, profile, flavors, staged_id, now, &|_| Ok(()))
}

/// `hook(step)` runs at "swapped" (after each folder) and "final" (before the last check). It does
/// nothing in the app; tests use it to make a step fail, or to stop in the middle.
pub(crate) fn install_inner(at: &Places, profile: &str, flavors: &[String], staged_id: &str, now: u64, hook: &dyn Fn(&str) -> Result<(), String>) -> Result<InstallReport, String> {
    let addons = at.addons;
    if !addons.is_dir() {
        return Err(format!("The AddOns folder doesn't exist: {}", addons.display()));
    }
    let staged = stage::read_manifest(at.staging, staged_id)?;
    if staged.profile != profile {
        return Err("This file was downloaded for another game. Switch to that game, or download it again here. Nothing was changed.".into());
    }
    let zip = stage::dir_of(at.staging, staged_id)?.join(stage::ZIP_NAME);
    if stage::sha256_file(&zip).map_err(|e| format!("The staged file can't be read ({e}). Nothing was changed."))? != staged.sha256 {
        return Err("The staged file changed since it was downloaded, so it won't be installed. Discard it and download it again. Nothing was changed.".into());
    }
    let present: Vec<String> = fs::read_dir(addons).map(|d| d.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let inspection = if stage::is_local(staged_id) { stage::inspect_local(&zip, addons, flavors, &present) } else if stage::is_github(staged_id) || stage::is_wowi(staged_id) { stage::inspect_local_for(&zip, addons, flavors, &present, Some(&staged.addon_folder)) } else { stage::inspect_for_project(&zip, addons, flavors, &present, Some(&staged.addon_folder), &staged.project_id) };
    if inspection.verdict == "blocked" {
        return Err(format!("This file is refused: {} Nothing was changed.", inspection.blockers.join(" ")));
    }

    recover(at.journal)?; // an earlier install that stopped in the middle is put right first
    let mut journal = Journal::load(at.journal)?;
    let parent = addons.parent().ok_or("The AddOns folder has no parent folder.")?;
    let work = parent.join(WORK);
    if work.exists() {
        return Err(format!("A work folder from an earlier install is still there ({}). It may hold addon folders; look inside, then delete it. Nothing was changed.", work.display()));
    }
    let version_before = crate::scan::scan_one(addons, &staged.addon_folder, flavors).version;
    let mut entry = JournalEntry {
        id: stamp_id(now, &journal),
        started: now,
        status: "preparing".into(),
        profile: profile.to_string(),
        addons: addons.to_string_lossy().into_owned(),
        addon_folder: staged.addon_folder.clone(),
        staged_id: staged_id.to_string(),
        file_name: staged.file_name.clone(),
        url: staged.url.clone(),
        version_before: version_before.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        ..Default::default()
    };
    journal.put(&entry);
    journal.save(at.journal)?;

    let fail = |journal: &mut Journal, entry: &mut JournalEntry, msg: String, keep_work: bool| -> String {
        if !keep_work {
            let _ = fs::remove_dir_all(&work);
        }
        entry.status = "failed".into();
        entry.finished = Some(now);
        entry.note = Some(msg.clone());
        journal.put(entry);
        let _ = journal.save(at.journal);
        msg
    };

    // 2. unpack
    let new_dir = work.join("new");
    let old_dir = work.join("old");
    let unpacked = match unpack(&zip, &new_dir).and_then(|u| fs::create_dir_all(&old_dir).map(|_| u).map_err(|e| e.to_string())) {
        Ok(u) => u,
        Err(e) => return Err(fail(&mut journal, &mut entry, format!("{e} Nothing was changed."), false)),
    };
    entry.folders = unpacked.folders.clone();
    entry.ignored = unpacked.ignored.clone();
    entry.version_after = crate::scan::scan_one(&new_dir, &staged.addon_folder, flavors).version.or_else(|| {
        inspection.folders.iter().find(|f| f.name.eq_ignore_ascii_case(&staged.addon_folder)).and_then(|f| f.version.clone())
    });

    // 3. what will be replaced, and its backup
    let mut pairs: Vec<(String, Option<String>)> = Vec::new(); // (name in the ZIP, name on disk now)
    for f in &unpacked.folders {
        match on_disk(addons, f) {
            Ok(Some((_, false))) => return Err(fail(&mut journal, &mut entry, format!("\"{f}\" in the AddOns folder is a link or a file, not a normal folder, so it won't be replaced. Nothing was changed."), false)),
            Ok(Some((n, true))) => pairs.push((f.clone(), Some(n))),
            Ok(None) => pairs.push((f.clone(), None)),
            Err(e) => return Err(fail(&mut journal, &mut entry, e, false)),
        }
    }
    entry.replaced = pairs.iter().filter_map(|(_, d)| d.clone()).collect();
    entry.added = pairs.iter().filter(|(_, d)| d.is_none()).map(|(f, _)| f.clone()).collect();
    entry.added_files = entry.added.iter().map(|f| (f.clone(), unpacked.files.get(f).cloned().unwrap_or_default())).collect();
    if !entry.replaced.is_empty() {
        match backup::create_some(addons, at.backups, &entry.replaced, "pre-install") {
            Ok(Some(info)) if entry.replaced.iter().all(|r| info.folders.contains(r)) => entry.backup_id = Some(info.id),
            Ok(_) => return Err(fail(&mut journal, &mut entry, "The backup of the folders being replaced came out incomplete, so nothing was changed.".into(), false)),
            Err(e) => return Err(fail(&mut journal, &mut entry, format!("Couldn't back up the folders being replaced, so nothing was changed. {e}"), false)),
        }
    }

    // 4. record, then 5. swap
    entry.status = "swapping".into();
    journal.put(&entry);
    if let Err(e) = journal.save(at.journal) {
        return Err(fail(&mut journal, &mut entry, format!("{e}. Nothing was changed."), false));
    }
    let mut done: Vec<(String, Option<String>)> = Vec::new();
    // Puts back every folder already swapped. True when all of them went back.
    let rollback = |done: &[(String, Option<String>)]| -> bool {
        let mut ok = true;
        for (name, old) in done.iter().rev() {
            let live = addons.join(name);
            if fs::remove_dir_all(&live).is_err() && live.exists() {
                ok = false;
                continue;
            }
            if let Some(old) = old {
                if fs::rename(old_dir.join(old), addons.join(old)).is_err() {
                    ok = false;
                }
            }
        }
        ok
    };
    let backed = |e: &JournalEntry| e.backup_id.as_ref().map(|b| format!(" The backup \"{b}\" has the previous version.")).unwrap_or_default();
    for (name, old) in &pairs {
        if let Some(old) = old {
            if let Err(e) = fs::rename(addons.join(old), old_dir.join(old)) {
                let back = rollback(&done);
                let msg = if back { format!("Couldn't replace {old}: {e}. Is WoW (or another program) using it? Everything was put back as it was.") } else { format!("Couldn't replace {old} ({e}) and not everything could be put back. The previous folders are in {}.{}", old_dir.display(), backed(&entry)) };
                return Err(fail(&mut journal, &mut entry, msg, !back));
            }
        }
        if let Err(e) = fs::rename(new_dir.join(name), addons.join(name)) {
            let mut back = old.as_ref().map(|o| fs::rename(old_dir.join(o), addons.join(o)).is_ok()).unwrap_or(true);
            back &= rollback(&done);
            let msg = if back { format!("Couldn't put {name} in place: {e}. Everything was put back as it was.") } else { format!("Couldn't put {name} in place ({e}) and not everything could be put back. The previous folders are in {}.{}", old_dir.display(), backed(&entry)) };
            return Err(fail(&mut journal, &mut entry, msg, !back));
        }
        done.push((name.clone(), old.clone()));
        if let Err(e) = hook("swapped") {
            let back = rollback(&done);
            return Err(fail(&mut journal, &mut entry, format!("{e} Everything was put back as it was."), !back));
        }
    }

    // 6. check what is live now
    let checked = hook("final").and_then(|_| {
        for (name, _) in &pairs {
            let files = unpacked.files.get(name).cloned().unwrap_or_default();
            if !matches(&addons.join(name), &files)? {
                return Err(format!("After installing, {name} didn't match what was unpacked."));
            }
        }
        Ok(())
    });
    if let Err(e) = checked {
        let back = rollback(&done);
        let msg = if back { format!("{e} Everything was put back as it was.") } else { format!("{e} Not everything could be put back; the previous folders are in {}.{}", old_dir.display(), backed(&entry)) };
        return Err(fail(&mut journal, &mut entry, msg, !back));
    }

    entry.status = "installed".into();
    entry.finished = Some(now);
    journal.put(&entry);
    let mut notes = Vec::new();
    if let Err(e) = journal.save(at.journal) {
        notes.push(format!("Installed, but the journal couldn't be saved ({e}), so Restore previous version won't be offered. The backup is in the Backups list."));
    }
    if let Err(e) = fs::remove_dir_all(&work) {
        notes.push(format!("The temporary folder {} couldn't be removed ({e}). It is safe to delete.", work.display()));
    }
    Ok(InstallReport {
        journal_id: entry.id.clone(),
        installed: entry.folders.clone(),
        replaced: entry.replaced.clone(),
        added: entry.added.clone(),
        backup_id: entry.backup_id.clone(),
        version_before,
        version_after: entry.version_after.clone(),
        files: unpacked.files.values().map(|v| v.len()).sum(),
        ignored: entry.ignored.clone(),
        warnings: inspection.warnings,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
    })
}

// ---------- after a crash ----------

/// Puts right an install that stopped in the middle (the app was closed or crashed): the previous
/// folders are moved back from the work folder. Returns what was done, in words, or None when
/// nothing needed doing. Runs before every install, and the app runs it when it starts.
pub fn recover(journal_path: &Path) -> Result<Option<String>, String> {
    let mut journal = Journal::load(journal_path)?;
    let pending: Vec<JournalEntry> = journal.entries.iter().filter(|e| e.unfinished()).cloned().collect();
    if pending.is_empty() {
        return Ok(None);
    }
    let mut said = Vec::new();
    for mut e in pending {
        let addons = PathBuf::from(&e.addons);
        let work = PathBuf::from(&e.work_dir);
        let (new_dir, old_dir) = (work.join("new"), work.join("old"));
        let mut ok = true;
        if e.status == "swapping" {
            for name in &e.folders {
                let old = e.replaced.iter().find(|r| r.eq_ignore_ascii_case(name)).cloned();
                match old {
                    Some(old) => {
                        let saved = old_dir.join(&old);
                        if saved.is_dir() {
                            // the previous version is in the work folder: whatever is live now is the new one
                            if let Ok(Some((live, _))) = on_disk(&addons, name) {
                                if fs::remove_dir_all(addons.join(&live)).is_err() {
                                    ok = false;
                                    continue;
                                }
                            }
                            if fs::rename(&saved, addons.join(&old)).is_err() {
                                ok = false;
                            }
                        }
                    }
                    None => {
                        // added by the install: remove it only if it had already been moved in
                        if !new_dir.join(name).exists() {
                            if let Ok(Some((live, true))) = on_disk(&addons, name) {
                                if fs::remove_dir_all(addons.join(&live)).is_err() {
                                    ok = false;
                                }
                            }
                        }
                    }
                }
            }
        }
        if ok {
            let _ = fs::remove_dir_all(&work);
            let what = if e.kind == "uninstall" { "uninstall" } else { "install" };
            e.note = Some(if e.status == "swapping" { format!("The {what} stopped in the middle; the previous folders were put back.") } else { format!("The {what} stopped before anything was changed.") });
            e.status = "recovered".into();
            said.push(if what == "uninstall" { format!("An uninstall of {} stopped in the middle last time; the folders were put back. Nothing else was changed.", e.addon_folder) } else { format!("An install of {} stopped in the middle last time; the previous version was put back. Nothing else was changed.", e.addon_folder) });
        } else {
            e.status = "failed".into();
            e.note = Some(format!("Stopped in the middle and could not be fully put back. The previous folders are in {}.", old_dir.display()));
            said.push(format!("An {} of {} stopped in the middle last time and could not be fully put back. The previous folders are in {}{}.", if e.kind == "uninstall" { "uninstall" } else { "install" }, e.addon_folder, old_dir.display(), e.backup_id.as_ref().map(|b| format!("; the backup \"{b}\" also has them")).unwrap_or_default()));
        }
        e.finished = e.finished.or(Some(backup::now_unix()));
        journal.put(&e);
    }
    journal.save(journal_path)?;
    Ok(Some(said.join(" ")))
}

// ---------- undo ----------

/// "Restore previous version" for install `id`: the replaced folders come back from the backup made
/// before it (via the normal restore, which keeps a safety copy of what it replaces), and folders
/// the install added are removed if they are unchanged since (they are backed up first). Only the
/// newest install of those folders can be undone.
pub fn undo(at: &Places, profile: &str, id: &str, now: u64) -> Result<UndoReport, String> {
    let mut journal = Journal::load(at.journal)?;
    let pos = journal.entries.iter().position(|e| e.id == id).ok_or("That install is not in the journal.")?;
    let mut e = journal.entries[pos].clone();
    if e.status != "installed" && e.status != "uninstalled" {
        return Err(if e.kind == "uninstall" { "Only a finished uninstall can be undone." } else { "Only a finished install can be undone." }.into());
    }
    if e.profile != profile || !backup::same_folder(&e.addons, &at.addons.to_string_lossy()) {
        return Err("That install was into another game's AddOns folder. Switch to that game first. Nothing was changed.".into());
    }
    let shares = |a: &JournalEntry| a.folders.iter().any(|f| e.folders.iter().any(|g| g.eq_ignore_ascii_case(f)));
    if journal.entries[pos + 1..].iter().any(|later| later.status == "installed" && shares(later)) {
        return Err("A later install changed some of the same folders. Restore that one first. Nothing was changed.".into());
    }
    let mut report = UndoReport { restored: Vec::new(), removed: Vec::new(), kept: Vec::new(), safety_ids: Vec::new(), note: None };
    // which added folders are still exactly as installed
    let mut removable = Vec::new();
    for name in &e.added {
        let live = at.addons.join(name);
        if !live.exists() {
            continue;
        }
        let files = e.added_files.get(name).cloned().unwrap_or_default();
        if matches(&live, &files)? {
            removable.push(name.clone());
        } else {
            report.kept.push(name.clone());
        }
    }
    if !e.replaced.is_empty() {
        let b = e.backup_id.clone().ok_or("This install has no backup to restore from.")?;
        let r = backup::restore(at.addons, at.backups, &b, &e.replaced)?;
        report.restored = r.restored;
        report.safety_ids.extend(r.safety_id);
        report.note = r.cleanup_note;
    }
    if !removable.is_empty() {
        match backup::create_some(at.addons, at.backups, &removable, "safety") {
            Ok(Some(info)) => {
                report.safety_ids.push(info.id);
                for name in &removable {
                    match fs::remove_dir_all(at.addons.join(name)) {
                        Ok(()) => report.removed.push(name.clone()),
                        Err(err) => report.note = Some(format!("{} couldn't be removed ({err}); it is still in the AddOns folder.", name)),
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                report.kept.extend(removable.iter().cloned());
                report.note = Some(format!("The folders the install added were left in place, because they couldn't be backed up first ({err})."));
            }
        }
    }
    e.status = "undone".into();
    e.note = Some(format!("Undone at {}.", backup::stamp(now)));
    journal.entries[pos] = e;
    journal.save(at.journal)?;
    Ok(report)
}

// ---------- the plan for a ZIP from this PC (0.19.0) ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanFolder {
    pub name: String,
    /// The folder as named on disk now, when one is installed.
    pub installed_name: Option<String>,
    pub installed_version: Option<String>,
    pub zip_version: Option<String>,
    /// "new", "update", "downgrade", "reinstall", "different" (versions can't be compared as numbers)
    /// or "unknown" (one of them states no version).
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZipPlan {
    pub staged: stage::Staged,
    pub folders: Vec<PlanFolder>,
    /// Points the user has to accept in words before this file may be installed.
    pub needs_ok: Vec<String>,
    /// False when the inspection refused the file.
    pub can_install: bool,
}

/// What installing a staged ZIP from this PC would do, folder by folder. Nothing is changed.
pub fn plan_zip(staged: &stage::Staged, addons: &Path, flavors: &[String]) -> ZipPlan {
    let mut folders = Vec::new();
    let mut needs_ok = Vec::new();
    for f in &staged.inspection.folders {
        let on = on_disk(addons, &f.name).ok().flatten().filter(|(_, real)| *real).map(|(n, _)| n);
        let have = on.as_ref().and_then(|n| crate::scan::scan_one(addons, n, flavors).version);
        let kind = match (&on, &have, &f.version) {
            (None, _, _) => "new",
            (Some(_), Some(i), Some(z)) => match crate::update::compare(i, z) {
                crate::update::Cmp::Newer => "update",
                crate::update::Cmp::Older => "downgrade",
                crate::update::Cmp::Same => "reinstall",
                crate::update::Cmp::Different => "different",
            },
            _ => "unknown",
        };
        let (h, z) = (have.clone().unwrap_or_default(), f.version.clone().unwrap_or_default());
        match kind {
            "downgrade" => needs_ok.push(format!("{} goes from {h} to {z}: an OLDER version.", f.name)),
            "reinstall" => needs_ok.push(format!("{} is already at {h}; this replaces its files with the ones in this ZIP.", f.name)),
            "different" => needs_ok.push(format!("{}: {h} and {z} can't be compared as version numbers, so it is not known which is newer.", f.name)),
            "unknown" => needs_ok.push(format!("{}: the installed version or the ZIP's version is not stated, so it is not known whether this is newer.", f.name)),
            _ => {}
        }
        folders.push(PlanFolder { name: f.name.clone(), installed_name: on, installed_version: have, zip_version: f.version.clone(), kind: kind.into() });
    }
    ZipPlan { staged: staged.clone(), folders, needs_ok, can_install: staged.inspection.verdict != "blocked" }
}

// ---------- uninstall (0.16.0) ----------

/// What an uninstall would remove, worked out before anything is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UninstallPlan {
    /// Every folder that would go, as named on disk.
    pub folders: Vec<String>,
    /// Folders added because their own .toc names the same CurseForge project as a chosen one.
    pub same_project: Vec<String>,
    /// "X requires Y": other installed addons whose .toc lists a removed folder as required.
    pub dependents: Vec<String>,
    /// Chosen names that cannot be removed (gone, a link, not a plain folder), with the reason.
    pub refused: Vec<String>,
}

/// The folders another addon's .toc says it requires (`## Dependencies`, `## RequiredDeps`, `## Dep...`).
pub(crate) fn required_by(addons: &Path, folder: &str, flavors: &[String]) -> Vec<String> {
    let a = crate::scan::scan_one(addons, folder, flavors);
    let Some(file) = a.toc_file else { return Vec::new() };
    let Ok(text) = fs::read_to_string(addons.join(folder).join(file)) else { return Vec::new() };
    let toc = crate::toc::Toc::parse(&text);
    toc.entries
        .iter()
        .filter(|e| {
            let k = e.key.to_ascii_lowercase();
            k == "requireddeps" || k.starts_with("dep")
        })
        .flat_map(|e| e.value.split(',').map(|s| s.trim().to_string()).collect::<Vec<_>>())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn plan_uninstall(addons: &Path, flavors: &[String], wanted: &[String]) -> Result<UninstallPlan, String> {
    if !addons.is_dir() {
        return Err(format!("The AddOns folder doesn't exist: {}", addons.display()));
    }
    if wanted.is_empty() {
        return Err("Choose at least one addon to uninstall.".into());
    }
    let mut plan = UninstallPlan { folders: Vec::new(), same_project: Vec::new(), dependents: Vec::new(), refused: Vec::new() };
    let has = |list: &[String], n: &str| list.iter().any(|x| x.eq_ignore_ascii_case(n));
    for w in wanted {
        if !backup::valid_name(w) {
            plan.refused.push(format!("\"{w}\" is not an addon folder name"));
            continue;
        }
        match on_disk(addons, w)? {
            Some((n, true)) => {
                if !has(&plan.folders, &n) {
                    plan.folders.push(n);
                }
            }
            Some((n, false)) => plan.refused.push(format!("\"{n}\" is a link or a file, not a normal addon folder, so it is never removed")),
            None => plan.refused.push(format!("\"{w}\" is no longer in the AddOns folder")),
        }
    }
    // the other folders of the same CurseForge project go with it
    for f in plan.folders.clone() {
        if let Some(id) = crate::scan::scan_one(addons, &f, flavors).curse_id {
            for s in stage::installed_of_project(addons, flavors, &id) {
                if !has(&plan.folders, &s) && matches!(on_disk(addons, &s)?, Some((_, true))) {
                    plan.folders.push(s.clone());
                    plan.same_project.push(s);
                }
            }
        }
    }
    // who would be left needing a removed folder
    for e in fs::read_dir(addons).map_err(|e| format!("{}: {e}", addons.display()))?.flatten() {
        let other = e.file_name().to_string_lossy().into_owned();
        if !e.path().is_dir() || has(&plan.folders, &other) {
            continue;
        }
        for need in required_by(addons, &other, flavors) {
            if has(&plan.folders, &need) {
                plan.dependents.push(format!("{other} requires {need}"));
            }
        }
    }
    plan.dependents.sort();
    Ok(plan)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UninstallReport {
    pub journal_id: String,
    pub removed: Vec<String>,
    pub backup_id: Option<String>,
    pub note: Option<String>,
}

/// Removes exactly the named addon folders (each must be a real folder directly in AddOns), as one
/// transaction: a verified "Before uninstall" backup first, then the journal, then each folder moved
/// whole into the work folder; any failure puts every folder back. Only after all are gone is the
/// work folder deleted (the backup keeps them, and **Undo last uninstall** brings them back).
/// WTF / SavedVariables are never touched.
pub fn uninstall(at: &Places, profile: &str, folders: &[String], now: u64) -> Result<UninstallReport, String> {
    uninstall_inner(at, profile, folders, now, &|_| Ok(()))
}

pub(crate) fn uninstall_inner(at: &Places, profile: &str, folders: &[String], now: u64, hook: &dyn Fn(&str) -> Result<(), String>) -> Result<UninstallReport, String> {
    let addons = at.addons;
    if !addons.is_dir() {
        return Err(format!("The AddOns folder doesn't exist: {}", addons.display()));
    }
    if folders.is_empty() {
        return Err("Choose at least one addon to uninstall.".into());
    }
    let mut names: Vec<String> = Vec::new();
    for f in folders {
        if !backup::valid_name(f) {
            return Err(format!("\"{f}\" is not an addon folder name. Nothing was changed."));
        }
        match on_disk(addons, f)? {
            Some((n, true)) => {
                if !names.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                    names.push(n);
                }
            }
            Some((n, false)) => return Err(format!("\"{n}\" is a link or a file, not a normal addon folder. Nothing was changed.")),
            None => return Err(format!("\"{f}\" is no longer in the AddOns folder. Nothing was changed.")),
        }
    }
    recover(at.journal)?;
    let mut journal = Journal::load(at.journal)?;
    let parent = addons.parent().ok_or("The AddOns folder has no parent folder.")?;
    let work = parent.join(WORK);
    if work.exists() {
        return Err(format!("A work folder from an earlier install is still there ({}). It may hold addon folders; look inside, then delete it. Nothing was changed.", work.display()));
    }
    let mut entry = JournalEntry {
        id: stamp_id(now, &journal).replacen("install-", "uninstall-", 1),
        kind: "uninstall".into(),
        started: now,
        status: "preparing".into(),
        profile: profile.to_string(),
        addons: addons.to_string_lossy().into_owned(),
        addon_folder: names[0].clone(),
        file_name: if names.len() == 1 { names[0].clone() } else { format!("{} folders", names.len()) },
        folders: names.clone(),
        replaced: names.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        ..Default::default()
    };
    journal.put(&entry);
    journal.save(at.journal)?;
    let fail = |journal: &mut Journal, entry: &mut JournalEntry, msg: String, keep_work: bool| -> String {
        if !keep_work {
            let _ = fs::remove_dir_all(&work);
        }
        entry.status = "failed".into();
        entry.finished = Some(now);
        entry.note = Some(msg.clone());
        journal.put(entry);
        let _ = journal.save(at.journal);
        msg
    };

    match backup::create_some(addons, at.backups, &names, "pre-uninstall") {
        Ok(Some(info)) if names.iter().all(|n| info.folders.contains(n)) => entry.backup_id = Some(info.id),
        Ok(_) => return Err(fail(&mut journal, &mut entry, "The backup of the folders came out incomplete, so nothing was removed.".into(), false)),
        Err(e) => return Err(fail(&mut journal, &mut entry, format!("Couldn't back up the folders first, so nothing was removed. {e}"), false)),
    }
    let old_dir = work.join("old");
    if let Err(e) = fs::create_dir_all(&old_dir) {
        return Err(fail(&mut journal, &mut entry, format!("Couldn't create the work folder ({e}). Nothing was removed."), false));
    }
    entry.status = "swapping".into();
    journal.put(&entry);
    if let Err(e) = journal.save(at.journal) {
        return Err(fail(&mut journal, &mut entry, format!("{e}. Nothing was removed."), false));
    }
    let mut done: Vec<String> = Vec::new();
    let put_back = |done: &[String]| -> bool { done.iter().rev().all(|n| fs::rename(old_dir.join(n), addons.join(n)).is_ok()) };
    for n in &names {
        let step = fs::rename(addons.join(n), old_dir.join(n)).map_err(|e| format!("Couldn't remove {n}: {e}. Is WoW (or another program) using it?")).and_then(|_| {
            done.push(n.clone());
            hook("moved")
        });
        if let Err(e) = step {
            let back = put_back(&done);
            let msg = if back { format!("{e} Everything was put back as it was.") } else { format!("{e} Not everything could be put back; the folders are in {} and in the backup.", old_dir.display()) };
            return Err(fail(&mut journal, &mut entry, msg, !back));
        }
    }
    let still: Vec<&String> = names.iter().filter(|n| addons.join(n).exists()).collect();
    if let Err(e) = hook("final").and_then(|_| if still.is_empty() { Ok(()) } else { Err(format!("{} is still there after removing it.", still[0])) }) {
        let back = put_back(&done);
        return Err(fail(&mut journal, &mut entry, format!("{e} {}", if back { "Everything was put back as it was." } else { "Not everything could be put back; see the backup." }), !back));
    }
    entry.status = "uninstalled".into();
    entry.finished = Some(now);
    journal.put(&entry);
    let mut notes = Vec::new();
    if let Err(e) = journal.save(at.journal) {
        notes.push(format!("Removed, but the journal couldn't be saved ({e}); the folders are in the backup \"{}\".", entry.backup_id.clone().unwrap_or_default()));
    }
    if let Err(e) = fs::remove_dir_all(&work) {
        notes.push(format!("The temporary folder {} couldn't be removed ({e}). It only holds copies that are also in the backup; it is safe to delete.", work.display()));
    }
    Ok(UninstallReport { journal_id: entry.id.clone(), removed: names, backup_id: entry.backup_id.clone(), note: (!notes.is_empty()).then(|| notes.join(" ")) })
}

impl Journal {
    /// The newest uninstall in this game that can still be undone.
    pub fn last_uninstall(&self, profile: &str) -> Option<&JournalEntry> {
        self.entries.iter().rev().find(|e| e.profile == profile && e.kind == "uninstall" && e.status == "uninstalled")
    }
}

// ---------- cleaning up (0.16.0) ----------

/// One thing **Clean up** offers to delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupItem {
    /// "backup" or "staged".
    pub kind: String,
    pub id: String,
    pub bytes: u64,
    pub created: u64,
    pub why: String,
}

/// What can go without losing anything still needed. Never offered: your own backups ("Back up
/// now"), a backup an install / uninstall still needs for **Restore previous version** / **Undo**, or one
/// of an operation that failed or did not finish (it may be needed to put things right).
pub fn cleanup_plan(backups: &Path, staging: &Path, journal: &Journal, now: u64) -> Vec<CleanupItem> {
    let needed: Vec<&str> = journal
        .entries
        .iter()
        .filter(|e| matches!(e.status.as_str(), "installed" | "uninstalled" | "failed" | "preparing" | "swapping"))
        .filter_map(|e| e.backup_id.as_deref())
        .collect();
    let mut out = Vec::new();
    for b in backup::list(backups).backups {
        if b.kind == "manual" || needed.contains(&b.id.as_str()) {
            continue;
        }
        let why = match b.kind.as_str() {
            "safety" => "Safety copy made before a restore",
            "pre-install" => "Before install; that install was undone or replaced, so it is no longer needed for Restore previous version",
            "pre-uninstall" => "Before uninstall; that uninstall was already undone",
            _ => continue,
        };
        out.push(CleanupItem { kind: "backup".into(), id: b.id, bytes: b.bytes, created: b.created_unix, why: why.into() });
    }
    for s in stage::list(staging) {
        let installed = journal.entries.iter().any(|e| e.staged_id == s.id && e.status != "preparing" && e.status != "swapping" && e.status != "failed");
        let old = now.saturating_sub(s.staged_at) > 30 * 24 * 3600;
        if installed || old {
            out.push(CleanupItem { kind: "staged".into(), id: s.id.clone(), bytes: s.size, created: s.staged_at, why: if installed { "Downloaded file that was already installed".into() } else { "Downloaded file older than 30 days, never installed".into() } });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupReport {
    pub deleted: usize,
    pub bytes: u64,
    pub failed: Vec<String>,
}

/// Deletes the chosen items, each only if the plan (worked out again now) still offers it.
pub fn cleanup_run(backups: &Path, staging: &Path, journal_path: &Path, chosen: &[String], now: u64) -> Result<CleanupReport, String> {
    let journal = Journal::load(journal_path)?;
    if journal.entries.iter().any(|e| e.unfinished()) {
        return Err("An install or uninstall did not finish; it must be put right first (restart the app). Nothing was deleted.".into());
    }
    let plan = cleanup_plan(backups, staging, &journal, now);
    let mut r = CleanupReport { deleted: 0, bytes: 0, failed: Vec::new() };
    for key in chosen {
        let Some(item) = plan.iter().find(|i| format!("{}:{}", i.kind, i.id) == *key) else {
            r.failed.push(format!("{key}: no longer offered, so it was kept"));
            continue;
        };
        let res = if item.kind == "backup" { backup::delete(backups, &item.id) } else { stage::discard(staging, &item.id) };
        match res {
            Ok(()) => {
                r.deleted += 1;
                r.bytes += item.bytes;
            }
            Err(e) => r.failed.push(format!("{}: {e}", item.id)),
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Inspection, Staged};
    use crate::testutil::TempDir;

    struct World {
        _t: TempDir,
        addons: PathBuf,
        backups: PathBuf,
        staging: PathBuf,
        journal: PathBuf,
    }

    impl World {
        fn new(name: &str) -> World {
            let t = TempDir::new(name);
            let w = World { addons: t.0.join("game/AddOns"), backups: t.0.join("backups"), staging: t.0.join("staging"), journal: t.0.join("config/installs.json"), _t: t };
            fs::create_dir_all(&w.addons).unwrap();
            w
        }
        fn at(&self) -> Places<'_> {
            Places { addons: &self.addons, backups: &self.backups, staging: &self.staging, journal: &self.journal }
        }
        fn put(&self, rel: &str, text: &str) {
            let p = self.addons.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        fn read(&self, rel: &str) -> Option<String> {
            fs::read_to_string(self.addons.join(rel)).ok()
        }
        /// Stages a ZIP of `entries` for addon folder `folder`, as a download would.
        fn stage(&self, file_id: &str, folder: &str, entries: &[(&str, &str)]) -> String {
            let id = format!("curseforge-1-{file_id}");
            let dir = self.staging.join(&id);
            fs::create_dir_all(&dir).unwrap();
            let zip = dir.join(stage::ZIP_NAME);
            let mut zw = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (n, data) in entries {
                zw.start_file(*n, opts).unwrap();
                zw.write_all(data.as_bytes()).unwrap();
            }
            zw.finish().unwrap();
            let s = Staged { id: id.clone(), profile: "forever".into(), addon_folder: folder.into(), project_id: "1".into(), slug: "x".into(), file_id: file_id.into(), file_name: format!("X {file_id}"), url: String::new(), sha256: stage::sha256_file(&zip).unwrap(), size: 0, staged_at: 1, installed_version: None, inspection: Inspection::default() };
            stage::write_manifest(&self.staging, &s).unwrap();
            id
        }
    }

    const FL: &[String] = &[];

    #[test]
    fn installs_replacing_and_adding_folders_with_a_backup_and_undo_puts_it_all_back() {
        let w = World::new("inst-basic");
        w.put("Pretty/Pretty.toc", "## Version: 1.0\n");
        w.put("Pretty/old.lua", "old");
        w.put("Untouched/Untouched.toc", "## Version: 9\n");
        let id = w.stage("50", "Pretty", &[("Pretty/Pretty.toc", "## Version: 2.0\n"), ("Pretty/new.lua", "new"), ("PrettyOptions/PrettyOptions.toc", "## Version: 2.0\n"), ("README.txt", "hi")]);
        let r = install(&w.at(), "forever", FL, &id, 1000).unwrap();
        assert_eq!((r.version_before.as_deref(), r.version_after.as_deref()), (Some("1.0"), Some("2.0")));
        assert_eq!((r.replaced.clone(), r.added.clone(), r.ignored.clone()), (vec!["Pretty".to_string()], vec!["PrettyOptions".to_string()], vec!["README.txt".to_string()]));
        assert_eq!(w.read("Pretty/new.lua").as_deref(), Some("new"));
        assert!(w.read("Pretty/old.lua").is_none(), "the folder is replaced whole");
        assert!(w.addons.join("PrettyOptions/PrettyOptions.toc").is_file());
        assert!(!w.addons.join("README.txt").exists(), "loose files are never installed");
        assert_eq!(w.read("Untouched/Untouched.toc").as_deref(), Some("## Version: 9\n"));
        assert!(!w.addons.parent().unwrap().join(WORK).exists());
        // the backup holds the previous version, and the journal says installed
        let b = r.backup_id.clone().unwrap();
        assert!(b.starts_with("preinstall-"));
        assert!(backup::verify(&w.backups, &b).unwrap().ok);
        let j = Journal::load(&w.journal).unwrap();
        assert_eq!(j.entries.len(), 1);
        assert_eq!(j.current_for("forever", "Pretty").unwrap().status, "installed");

        let u = undo(&w.at(), "forever", &r.journal_id, 2000).unwrap();
        assert_eq!((u.restored.clone(), u.removed.clone()), (vec!["Pretty".to_string()], vec!["PrettyOptions".to_string()]));
        assert_eq!(w.read("Pretty/old.lua").as_deref(), Some("old"));
        assert_eq!(w.read("Pretty/Pretty.toc").as_deref(), Some("## Version: 1.0\n"));
        assert!(!w.addons.join("Pretty/new.lua").exists());
        assert!(!w.addons.join("PrettyOptions").exists());
        assert_eq!(w.read("Untouched/Untouched.toc").as_deref(), Some("## Version: 9\n"));
        assert_eq!(u.safety_ids.len(), 2, "both the replaced 2.0 and the removed folder were backed up first");
        assert!(Journal::load(&w.journal).unwrap().current_for("forever", "Pretty").is_none());
        assert!(undo(&w.at(), "forever", &r.journal_id, 3000).is_err(), "only once");
    }

    #[test]
    fn a_zip_that_names_another_project_is_never_installed_even_if_it_was_staged() {
        let w = World::new("inst-project");
        w.put("A/A.toc", "## Version: 1\n## X-Curse-Project-ID: 1\n");
        // staged for project 1, but the files inside say project 2
        let id = w.stage("58", "A", &[("A/A.toc", "## Version: 2\n## X-Curse-Project-ID: 2\n")]);
        let e = install(&w.at(), "forever", FL, &id, 1).unwrap_err();
        assert!(e.contains("refused") && e.contains("project 2, not 1"), "{e}");
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n## X-Curse-Project-ID: 1\n"));
        // an incomplete package (another installed folder of the project is not in the ZIP) is refused, nothing changes
        w.put("A_Options/A_Options.toc", "## X-Curse-Project-ID: 1\n");
        let part = w.stage("59", "A", &[("A/A.toc", "## Version: 3\n## X-Curse-Project-ID: 1\n")]);
        let e = install(&w.at(), "forever", FL, &part, 2).unwrap_err();
        assert!(e.contains("Incomplete package") && e.contains("A_Options"), "{e}");
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n## X-Curse-Project-ID: 1\n"));
        assert!(w.addons.join("A_Options/A_Options.toc").is_file());
        // a complete package installs
        let whole = w.stage("60", "A", &[("A/A.toc", "## Version: 3\n## X-Curse-Project-ID: 1\n"), ("A_Options/A_Options.toc", "## X-Curse-Project-ID: 1\n")]);
        install(&w.at(), "forever", FL, &whole, 3).unwrap();
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 3\n## X-Curse-Project-ID: 1\n"));
    }

    #[test]
    fn a_failure_in_the_middle_puts_everything_back() {
        for step in ["swapped", "final"] {
            let w = World::new(&format!("inst-fail-{step}"));
            w.put("A/A.toc", "## Version: 1\n");
            w.put("B/B.toc", "## Version: 1\n");
            let id = w.stage("51", "A", &[("A/A.toc", "## Version: 2\n"), ("B/B.toc", "## Version: 2\n"), ("C/C.toc", "## Version: 2\n")]);
            let calls = std::cell::Cell::new(0);
            let e = install_inner(&w.at(), "forever", FL, &id, 1, &|s| {
                calls.set(calls.get() + 1);
                if s == step && calls.get() >= 2 { Err("Simulated failure.".into()) } else { Ok(()) }
            })
            .unwrap_err();
            assert!(e.contains("put back as it was"), "{e}");
            assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n"), "{step}");
            assert_eq!(w.read("B/B.toc").as_deref(), Some("## Version: 1\n"), "{step}");
            assert!(!w.addons.join("C").exists(), "{step}");
            assert!(!w.addons.parent().unwrap().join(WORK).exists());
            assert_eq!(Journal::load(&w.journal).unwrap().entries[0].status, "failed");
        }
    }

    #[test]
    fn a_crash_in_the_middle_is_put_right_by_recover() {
        let w = World::new("inst-crash");
        w.put("A/A.toc", "## Version: 1\n");
        let id = w.stage("52", "A", &[("A/A.toc", "## Version: 2\n"), ("New/New.toc", "x")]);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let calls = std::cell::Cell::new(0);
            let _ = install_inner(&w.at(), "forever", FL, &id, 1, &|_| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 { panic!("power cut") } else { Ok(()) }
            });
        }));
        assert!(r.is_err());
        // the app stopped: the new A and New are live, the old A sits in the work folder
        assert_eq!(Journal::load(&w.journal).unwrap().entries[0].status, "swapping");
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 2\n"));
        let said = recover(&w.journal).unwrap().unwrap();
        assert!(said.contains("previous version was put back"), "{said}");
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n"));
        assert!(!w.addons.join("New").exists());
        assert!(!w.addons.parent().unwrap().join(WORK).exists());
        let after = Journal::load(&w.journal).unwrap().entries[0].clone();
        assert_eq!(after.status, "recovered");
        assert!(after.note.unwrap().contains("previous folders were put back"));
        assert_eq!(recover(&w.journal).unwrap(), None, "nothing left to do");
        // and a normal install works afterwards
        assert!(install(&w.at(), "forever", FL, &id, 2).is_ok());
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 2\n"));
    }

    #[test]
    fn refused_tampered_and_wrong_game_files_change_nothing() {
        let w = World::new("inst-refuse");
        w.put("A/A.toc", "## Version: 1\n");
        let bad = w.stage("53", "A", &[("A/A.toc", "x"), ("A/run.exe", "MZ")]);
        assert!(install(&w.at(), "forever", FL, &bad, 1).unwrap_err().contains("refused"));
        let ok = w.stage("54", "A", &[("A/A.toc", "## Version: 2\n")]);
        assert!(install(&w.at(), "retail", FL, &ok, 1).unwrap_err().contains("another game"));
        // the ZIP is changed after the download
        let zip = w.staging.join(&ok).join(stage::ZIP_NAME);
        let mut bytes = fs::read(&zip).unwrap();
        bytes.push(0);
        fs::write(&zip, bytes).unwrap();
        assert!(install(&w.at(), "forever", FL, &ok, 1).unwrap_err().contains("changed since it was downloaded"));
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n"));
        assert!(!w.backups.exists() || fs::read_dir(&w.backups).unwrap().count() == 0, "no backup was even needed");
        // a leftover work folder (maybe holding addon folders) is never deleted for you
        fs::create_dir_all(w.addons.parent().unwrap().join(WORK).join("old/A")).unwrap();
        let ok2 = w.stage("55", "A", &[("A/A.toc", "## Version: 2\n")]);
        assert!(install(&w.at(), "forever", FL, &ok2, 1).unwrap_err().contains("work folder"));
        assert!(w.addons.parent().unwrap().join(WORK).join("old/A").exists());
    }

    #[test]
    fn undo_keeps_added_folders_you_changed_and_only_the_newest_install_can_be_undone() {
        let w = World::new("inst-undo");
        w.put("A/A.toc", "## Version: 1\n");
        let one = w.stage("56", "A", &[("A/A.toc", "## Version: 2\n"), ("Extra/Extra.toc", "x")]);
        let r1 = install(&w.at(), "forever", FL, &one, 1).unwrap();
        let two = w.stage("57", "A", &[("A/A.toc", "## Version: 3\n")]);
        let r2 = install(&w.at(), "forever", FL, &two, 2).unwrap();
        assert!(undo(&w.at(), "forever", &r1.journal_id, 3).unwrap_err().contains("later install"));
        assert!(undo(&w.at(), "retail", &r2.journal_id, 3).unwrap_err().contains("another game"));
        undo(&w.at(), "forever", &r2.journal_id, 3).unwrap();
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 2\n"));
        w.put("Extra/mine.txt", "my notes");
        let u = undo(&w.at(), "forever", &r1.journal_id, 4).unwrap();
        assert_eq!(u.kept, vec!["Extra".to_string()]);
        assert_eq!(w.read("Extra/mine.txt").as_deref(), Some("my notes"));
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n"));
    }

    #[test]
    fn the_plan_adds_same_project_folders_names_dependents_and_refuses_what_it_cannot_remove() {
        let w = World::new("un-plan");
        w.put("Pack/Pack.toc", "## X-Curse-Project-ID: 7\n");
        w.put("Pack_Options/Pack_Options.toc", "## X-Curse-Project-ID: 7\n");
        w.put("NeedsPack/NeedsPack.toc", "## Dependencies: Pack, Other\n");
        w.put("AlsoNeeds/AlsoNeeds.toc", "## RequiredDeps: pack_options\n## OptionalDeps: Pack\n");
        w.put("Free/Free.toc", "## OptionalDeps: Pack\n");
        let p = plan_uninstall(&w.addons, FL, &["Pack".into(), "Gone".into(), "..".into()]).unwrap();
        assert_eq!(p.folders, vec!["Pack".to_string(), "Pack_Options".to_string()]);
        assert_eq!(p.same_project, vec!["Pack_Options".to_string()]);
        assert_eq!(p.dependents, vec!["AlsoNeeds requires pack_options".to_string(), "NeedsPack requires Pack".to_string()]);
        assert_eq!(p.refused.len(), 2, "{:?}", p.refused);
        assert!(plan_uninstall(&w.addons, FL, &[]).is_err());
    }

    #[test]
    fn uninstall_removes_exactly_the_folders_with_a_backup_and_undo_brings_them_back_byte_for_byte() {
        let w = World::new("un-basic");
        w.put("A/A.toc", "## Version: 1\n");
        w.put("A/sub/data.lua", "data");
        w.put("B/B.toc", "## Version: 2\n");
        w.put("Keep/Keep.toc", "## Version: 9\n");
        let r = uninstall(&w.at(), "forever", &["A".into(), "b".into()], 10).unwrap();
        assert_eq!(r.removed, vec!["A".to_string(), "B".to_string()], "named as on disk");
        assert!(!w.addons.join("A").exists() && !w.addons.join("B").exists());
        assert_eq!(w.read("Keep/Keep.toc").as_deref(), Some("## Version: 9\n"));
        assert!(!w.addons.parent().unwrap().join(WORK).exists());
        let b = r.backup_id.clone().unwrap();
        assert!(b.starts_with("preuninstall-"));
        assert!(backup::verify(&w.backups, &b).unwrap().ok);
        let j = Journal::load(&w.journal).unwrap();
        assert_eq!((j.entries[0].kind.as_str(), j.entries[0].status.as_str()), ("uninstall", "uninstalled"));
        assert_eq!(j.last_uninstall("forever").unwrap().id, r.journal_id);
        assert!(j.last_uninstall("retail").is_none());
        // nothing installed counts as "Installed" for the details strip
        assert!(j.current_for("forever", "A").is_none());

        let u = undo(&w.at(), "forever", &r.journal_id, 20).unwrap();
        assert_eq!(u.restored, vec!["A".to_string(), "B".to_string()]);
        assert_eq!(w.read("A/sub/data.lua").as_deref(), Some("data"));
        assert_eq!(w.read("B/B.toc").as_deref(), Some("## Version: 2\n"));
        assert!(Journal::load(&w.journal).unwrap().last_uninstall("forever").is_none());
        // refusals change nothing
        assert!(uninstall(&w.at(), "forever", &["Nope".into()], 30).unwrap_err().contains("no longer"));
        assert!(uninstall(&w.at(), "forever", &["../x".into()], 30).is_err());
        assert!(uninstall(&w.at(), "forever", &[], 30).is_err());
        assert!(w.addons.join("A").exists());
    }

    #[test]
    fn a_failure_or_a_crash_while_removing_puts_every_folder_back() {
        let w = World::new("un-fail");
        for n in ["A", "B", "C"] {
            w.put(&format!("{n}/{n}.toc"), n);
        }
        let calls = std::cell::Cell::new(0);
        let e = uninstall_inner(&w.at(), "forever", &["A".into(), "B".into(), "C".into()], 1, &|s| {
            calls.set(calls.get() + 1);
            if s == "moved" && calls.get() == 2 { Err("Simulated failure.".into()) } else { Ok(()) }
        })
        .unwrap_err();
        assert!(e.contains("put back as it was"), "{e}");
        for n in ["A", "B", "C"] {
            assert_eq!(w.read(&format!("{n}/{n}.toc")).as_deref(), Some(n));
        }
        assert_eq!(Journal::load(&w.journal).unwrap().entries[0].status, "failed");

        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let calls = std::cell::Cell::new(0);
            let _ = uninstall_inner(&w.at(), "forever", &["A".into(), "B".into()], 2, &|_| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 { panic!("power cut") } else { Ok(()) }
            });
        }));
        assert!(r.is_err());
        assert!(!w.addons.join("A").exists(), "stopped in the middle: A was already moved out");
        let said = recover(&w.journal).unwrap().unwrap();
        assert!(said.contains("uninstall") && said.contains("put back"), "{said}");
        for n in ["A", "B", "C"] {
            assert_eq!(w.read(&format!("{n}/{n}.toc")).as_deref(), Some(n));
        }
        assert!(!w.addons.parent().unwrap().join(WORK).exists());
    }

    #[test]
    fn cleanup_offers_only_what_is_no_longer_needed_and_deletes_only_what_it_offered() {
        let w = World::new("cleanup");
        w.put("A/A.toc", "## Version: 1\n");
        backup::create(&w.addons, &w.backups).unwrap(); // your own backup: never offered
        let one = w.stage("70", "A", &[("A/A.toc", "## Version: 2\n")]);
        let r1 = install(&w.at(), "forever", FL, &one, 100).unwrap();
        let j = Journal::load(&w.journal).unwrap();
        let plan = cleanup_plan(&w.backups, &w.staging, &j, 100);
        // the install's backup is still needed for Restore previous version; its staged file is done
        assert!(!plan.iter().any(|i| Some(&i.id) == r1.backup_id.as_ref()), "{plan:?}");
        assert!(plan.iter().any(|i| i.kind == "staged" && i.id == one));
        assert!(plan.iter().all(|i| i.kind != "backup" || !i.id.starts_with("backup-")));
        // after Restore previous version the install's backup (and the safety copy) may go
        undo(&w.at(), "forever", &r1.journal_id, 200).unwrap();
        let j = Journal::load(&w.journal).unwrap();
        let plan = cleanup_plan(&w.backups, &w.staging, &j, 200);
        let pre = r1.backup_id.clone().unwrap();
        assert!(plan.iter().any(|i| i.id == pre));
        let keys: Vec<String> = plan.iter().map(|i| format!("{}:{}", i.kind, i.id)).chain(["backup:backup-not-offered".to_string()]).collect();
        let rep = cleanup_run(&w.backups, &w.staging, &w.journal, &keys, 200).unwrap();
        assert_eq!(rep.deleted, plan.len());
        assert_eq!(rep.failed.len(), 1, "a key that is not offered is never deleted");
        assert!(backup::list(&w.backups).backups.iter().all(|b| b.kind == "manual"), "only your own backup is left");
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 1\n"), "addons are never touched by cleanup");
    }

    #[test]
    fn deleting_a_backup_only_deletes_a_real_backup() {
        let w = World::new("bk-delete");
        w.put("A/A.toc", "x");
        let b = backup::create(&w.addons, &w.backups).unwrap();
        fs::create_dir_all(w.backups.join("not-a-backup")).unwrap();
        fs::write(w.backups.join("not-a-backup/keep.txt"), "mine").unwrap();
        assert!(backup::delete(&w.backups, "not-a-backup").is_err());
        assert!(backup::delete(&w.backups, "..").is_err());
        assert!(w.backups.join("not-a-backup/keep.txt").exists());
        backup::delete(&w.backups, &b.id).unwrap();
        assert!(!w.backups.join(&b.id).exists());
        assert!(backup::delete(&w.backups, &b.id).unwrap_err().contains("already gone"));
    }

    /// A file held open without sharing (as a running game or a virus scanner may) makes Windows refuse
    /// to move its folder: the uninstall / install must stop with everything as it was, and work once
    /// the file is let go.
    #[cfg(windows)]
    #[test]
    fn a_folder_in_use_makes_windows_refuse_and_nothing_changes() {
        use std::os::windows::fs::OpenOptionsExt;
        let w = World::new("win-lock");
        w.put("A/A.toc", "## Version: 1\n");
        w.put("A/held.lua", "held");
        w.put("B/B.toc", "## Version: 1\n");
        // fully locked (no sharing at all): even reading fails, so the backup refuses before anything moves
        let full = fs::OpenOptions::new().read(true).share_mode(0).open(w.addons.join("A/held.lua")).unwrap();
        let e0 = uninstall(&w.at(), "forever", &["B".into(), "A".into()], 1).unwrap_err();
        assert!(e0.contains("nothing was removed"), "{e0}");
        assert!(w.addons.join("B/B.toc").exists() && w.addons.join("A/A.toc").exists());
        drop(full);
        // open for reading with read sharing (how a running game typically holds a file): the backup
        // works, Windows refuses to move the folder, and everything already moved goes back
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(w.addons.join("A/held.lua")).unwrap();
        let e = uninstall(&w.at(), "forever", &["B".into(), "A".into()], 1).unwrap_err();
        assert!(e.contains("put back as it was"), "{e}");
        assert_eq!(w.read("B/B.toc").as_deref(), Some("## Version: 1\n"), "B was put back");
        assert!(w.addons.join("A/A.toc").exists());
        // an install over the locked folder fails the same clean way
        let id = w.stage("90", "A", &[("A/A.toc", "## Version: 2\n")]);
        let e2 = install(&w.at(), "forever", FL, &id, 2).unwrap_err();
        assert!(e2.contains("put back as it was"), "{e2}");
        assert!(!w.addons.parent().unwrap().join(WORK).exists());
        drop(lock);
        assert_eq!(w.read("A/held.lua").as_deref(), Some("held"));
        // once the file is let go both work
        install(&w.at(), "forever", FL, &id, 3).unwrap();
        assert_eq!(w.read("A/A.toc").as_deref(), Some("## Version: 2\n"));
        uninstall(&w.at(), "forever", &["A".into()], 4).unwrap();
        assert!(!w.addons.join("A").exists());
    }

    fn zip_on_disk(w: &World, name: &str, entries: &[(&str, &str)]) -> PathBuf {
        let p = w._t.0.join("downloads").join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut zw = zip::ZipWriter::new(fs::File::create(&p).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (n, data) in entries {
            zw.start_file(*n, opts).unwrap();
            zw.write_all(data.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
        p
    }

    #[test]
    fn a_zip_from_this_pc_is_staged_planned_installed_and_undone_without_touching_the_original() {
        let w = World::new("zip-local");
        w.put("Pretty/Pretty.toc", "## Version: 1.0\n## X-Curse-Project-ID: 7\n");
        w.put("Pretty/old.lua", "old");
        let z = zip_on_disk(&w, "Pretty-2.0.zip", &[("Pretty/Pretty.toc", "## Version: 2.0\n## X-Curse-Project-ID: 7\n"), ("Pretty/new.lua", "new"), ("PrettyOptions/PrettyOptions.toc", "## Version: 2.0\n")]);
        let before = fs::read(&z).unwrap();
        let s = stage::stage_local(&z, &w.staging, &w.addons, FL, "forever", 5).unwrap();
        assert!(stage::is_local(&s.id), "{}", s.id);
        assert_eq!((s.file_name.as_str(), s.addon_folder.as_str(), s.inspection.verdict.as_str()), ("Pretty-2.0.zip", "Pretty", "ok"));
        let plan = plan_zip(&s, &w.addons, FL);
        let kinds: Vec<(&str, &str)> = plan.folders.iter().map(|f| (f.name.as_str(), f.kind.as_str())).collect();
        assert_eq!(kinds, vec![("Pretty", "update"), ("PrettyOptions", "new")]);
        assert!(plan.needs_ok.is_empty() && plan.can_install);
        // the same file again is the same staged item
        assert_eq!(stage::stage_local(&z, &w.staging, &w.addons, FL, "forever", 6).unwrap().id, s.id);
        assert_eq!(stage::list(&w.staging).len(), 1);
        let r = install(&w.at(), "forever", FL, &s.id, 10).unwrap();
        assert_eq!((r.replaced.clone(), r.added.clone()), (vec!["Pretty".to_string()], vec!["PrettyOptions".to_string()]));
        assert_eq!(w.read("Pretty/new.lua").as_deref(), Some("new"));
        assert_eq!(fs::read(&z).unwrap(), before, "the user's own file is never changed");
        undo(&w.at(), "forever", &r.journal_id, 20).unwrap();
        assert_eq!(w.read("Pretty/old.lua").as_deref(), Some("old"));
        assert!(!w.addons.join("PrettyOptions").exists());
        assert!(z.is_file(), "and never deleted");
    }

    #[test]
    fn the_plan_names_downgrades_reinstalls_and_unknown_orders_and_identity_conflicts_are_refused() {
        let w = World::new("zip-plan");
        w.put("Down/Down.toc", "## Version: 3.0\n");
        w.put("Same/Same.toc", "## Version: 1.0\n");
        w.put("NoVer/NoVer.toc", "## Title: x\n");
        w.put("Other/Other.toc", "## Version: 1\n## X-Curse-Project-ID: 5\n");
        let z = zip_on_disk(&w, "mixed.zip", &[("Down/Down.toc", "## Version: 2.0\n"), ("Same/Same.toc", "## Version: 1.0\n"), ("NoVer/NoVer.toc", "## Version: 9\n"), ("Fresh/Fresh.toc", "## Version: 1\n")]);
        let s = stage::stage_local(&z, &w.staging, &w.addons, FL, "forever", 1).unwrap();
        let p = plan_zip(&s, &w.addons, FL);
        let by = |n: &str| p.folders.iter().find(|f| f.name == n).unwrap().kind.clone();
        assert_eq!((by("Down").as_str(), by("Same").as_str(), by("NoVer").as_str(), by("Fresh").as_str()), ("downgrade", "reinstall", "unknown", "new"));
        assert_eq!(p.needs_ok.len(), 3, "{:?}", p.needs_ok);
        assert!(p.can_install);
        // a ZIP whose folder says it is another project than the installed folder of that name
        let bad = zip_on_disk(&w, "swap.zip", &[("Other/Other.toc", "## Version: 2\n## X-Curse-Project-ID: 6\n")]);
        let sb = stage::stage_local(&bad, &w.staging, &w.addons, FL, "forever", 2).unwrap();
        assert_eq!(sb.inspection.verdict, "blocked");
        assert!(install(&w.at(), "forever", FL, &sb.id, 3).unwrap_err().contains("refused"));
        assert_eq!(w.read("Other/Other.toc").as_deref(), Some("## Version: 1\n## X-Curse-Project-ID: 5\n"));
        // not a zip, not a file, missing, and something that only pretends to be a zip
        let rar = w._t.0.join("downloads/x.rar");
        fs::write(&rar, "Rar!").unwrap();
        assert!(stage::stage_local(&rar, &w.staging, &w.addons, FL, "forever", 1).unwrap_err().contains("not a .zip"));
        assert!(stage::stage_local(&w._t.0.join("downloads"), &w.staging, &w.addons, FL, "forever", 1).is_err());
        assert!(stage::stage_local(&w._t.0.join("nothing.zip"), &w.staging, &w.addons, FL, "forever", 1).is_err());
        let fake = w._t.0.join("downloads/page.zip");
        fs::write(&fake, "<html>").unwrap();
        assert_eq!(stage::stage_local(&fake, &w.staging, &w.addons, FL, "forever", 1).unwrap().inspection.verdict, "blocked");
    }

    #[test]
    fn a_github_staged_file_installs_like_any_other_and_its_origin_is_kept() {
        let w = World::new("gh-install");
        w.put("Bee/Bee.toc", "## Version: 1.5
## X-Github: a/b
");
        let z = zip_on_disk(&w, "Bee-v2.zip", &[("Bee/Bee.toc", "## Version: 2.0.0
"), ("Bee/new.lua", "n")]);
        let origin = stage::Origin { kind: "github", name: Some("a/b v2.0.0".into()), url: "https://github.com/a/b/releases/tag/v2.0.0".into(), slug: "a/b".into(), expected: Some("Bee".into()), warning: None };
        let s = stage::stage_from(&z, &w.staging, &w.addons, FL, "forever", 1, &origin).unwrap();
        assert!(stage::is_github(&s.id) && !stage::is_local(&s.id));
        assert_eq!((s.file_name.as_str(), s.slug.as_str(), s.addon_folder.as_str(), s.inspection.verdict.as_str()), ("a/b v2.0.0", "a/b", "Bee", "ok"));
        let r = install(&w.at(), "forever", FL, &s.id, 2).unwrap();
        assert_eq!((r.version_before.as_deref(), r.version_after.as_deref()), (Some("1.5"), Some("2.0.0")));
        assert_eq!(w.read("Bee/new.lua").as_deref(), Some("n"));
        let j = Journal::load(&w.journal).unwrap();
        assert_eq!((j.entries[0].file_name.as_str(), j.entries[0].url.as_str()), ("a/b v2.0.0", "https://github.com/a/b/releases/tag/v2.0.0"));
        // the folder the update is for must be in the file
        let other = zip_on_disk(&w, "Other.zip", &[("Other/Other.toc", "## Version: 1
")]);
        let so = stage::stage_from(&other, &w.staging, &w.addons, FL, "forever", 3, &origin).unwrap();
        assert_eq!(so.inspection.verdict, "warnings");
        assert!(so.inspection.warnings.iter().any(|x| x.contains("no folder named \"Bee\"")), "{:?}", so.inspection.warnings);
    }

    #[test]
    fn unpacking_counts_real_bytes_and_rechecks_names() {
        let t = TempDir::new("inst-unpack");
        let z = t.0.join("a.zip");
        let mut zw = zip::ZipWriter::new(fs::File::create(&z).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("A/A.toc", opts).unwrap();
        zw.write_all(b"## Title: A\n").unwrap();
        zw.add_directory("A/Empty/", opts).unwrap();
        zw.finish().unwrap();
        let u = unpack(&z, &t.0.join("out")).unwrap();
        assert_eq!(u.folders, vec!["A".to_string()]);
        assert!(t.0.join("out/A/Empty").is_dir());
        assert_eq!(u.files["A"][0].size, 12);
        // the destination must be fresh: an existing file is never overwritten
        assert!(unpack(&z, &t.0.join("out")).is_err());
    }
}
