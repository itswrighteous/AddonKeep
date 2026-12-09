//! Enable / disable addons per character (new in 0.21.0).
//!
//! World of Warcraft keeps whether an addon is enabled **per character**, in
//! `WTF\Account\<ACCOUNT>\<Realm>\<Character>\AddOns.txt`, one line per addon folder: `Folder: enabled`
//! or `Folder: disabled`. This module reads those files and changes **only the state word of a line that
//! is already there**. Nothing else in WTF is read for this or ever written: no SavedVariables, no
//! Config.wtf, no new file, no new line. Every other byte of the file (names, order, other lines, line
//! endings, a byte-order mark) stays exactly as it was.
//!
//! A character whose `AddOns.txt` does not list an addon is left alone for that change and named, because
//! what the game does with an unlisted addon has not been verified.
//!
//! Each change is a small transaction: the exact bytes of every file are saved to a backup folder and
//! read back first, the journal (`states.json`) records what will be written, each new file is written
//! beside the old one and swapped in, then read back. If anything fails, every file already changed is
//! put back. A file someone else (the game) changed after it was read is never overwritten. An
//! interrupted change is put right at the next start, and **Undo last enable / disable** puts the files
//! back while they are still as the app left them.
//!
//! While WoW runs: allowed (your decision), but NOT verified. The game keeps its own copy of these settings
//! and may write it back when you log out or reload, which would undo the change. The page says so.

use crate::backup;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_JOURNAL: usize = 200;

/// One character folder under `WTF\Account`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Character {
    /// `Account/Realm/Character`, the way the page names it back.
    pub key: String,
    pub account: String,
    pub realm: String,
    pub name: String,
    /// The character has an `AddOns.txt`.
    pub has_file: bool,
}

/// `WTF\Account` next to an AddOns folder shaped `<game folder>\Interface\AddOns`.
pub fn account_dir(addons: &Path) -> Option<PathBuf> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
    if name(addons)? != "addons" {
        return None;
    }
    let interface = addons.parent()?;
    if name(interface)? != "interface" {
        return None;
    }
    let dir = interface.parent()?.join("WTF").join("Account");
    dir.is_dir().then_some(dir)
}

fn dirs(p: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort_by_key(|s| s.to_lowercase());
    out
}

/// Every character folder of every account (realm folders are the account's folders other than
/// `SavedVariables`).
pub fn characters(addons: &Path) -> Vec<Character> {
    let Some(acc) = account_dir(addons) else { return Vec::new() };
    let mut out = Vec::new();
    for a in dirs(&acc) {
        for r in dirs(&acc.join(&a)).into_iter().filter(|r| !r.eq_ignore_ascii_case("SavedVariables")) {
            for c in dirs(&acc.join(&a).join(&r)) {
                let has_file = acc.join(&a).join(&r).join(&c).join("AddOns.txt").is_file();
                out.push(Character { key: format!("{a}/{r}/{c}"), account: a.clone(), realm: r.clone(), name: c, has_file });
            }
        }
    }
    out
}

/// The `AddOns.txt` of a character key, only if the key is three plain names of an existing character.
fn file_of(addons: &Path, key: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = key.split('/').collect();
    if parts.len() != 3 || !parts.iter().all(|p| backup::valid_name(p) && !p.starts_with('.')) {
        return Err(format!("\"{key}\" is not a character of this game."));
    }
    let acc = account_dir(addons).ok_or("This game's folder has no WTF\\Account folder.")?;
    let dir = acc.join(parts[0]).join(parts[1]).join(parts[2]);
    let meta = fs::symlink_metadata(&dir).map_err(|_| format!("The character {} no longer exists.", parts[2]))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(format!("{} is not a normal character folder.", parts[2]));
    }
    Ok(dir.join("AddOns.txt"))
}

fn label(key: &str) -> String {
    let p: Vec<&str> = key.split('/').collect();
    if p.len() == 3 { format!("{} ({})", p[2], p[1]) } else { key.to_string() }
}

/// Every `name: state` line of an `AddOns.txt` (name as written, true = enabled). Other lines are skipped.
pub fn parse(text: &str) -> Vec<(String, bool)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start_matches('\u{feff}');
            let (name, state) = l.rsplit_once(':')?;
            let state = state.trim().to_ascii_lowercase();
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            match state.as_str() {
                "enabled" => Some((name.to_string(), true)),
                "disabled" => Some((name.to_string(), false)),
                _ => None,
            }
        })
        .collect()
}

/// The text with the state word of every listed line in `folders` (compared ignoring case) set to
/// `enable`, and nothing else changed. Returns (new text, lines changed, folders the file does not list).
pub fn set_states(text: &str, folders: &[String], enable: bool) -> (String, usize, Vec<String>) {
    let wanted: BTreeSet<String> = folders.iter().map(|f| f.to_lowercase()).collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = String::with_capacity(text.len());
    let mut changed = 0;
    for piece in text.split_inclusive('\n') {
        let body_len = piece.trim_end_matches(['\r', '\n']).len();
        let (body, ending) = piece.split_at(body_len);
        let clean = body.trim_start_matches('\u{feff}');
        let mut line = body.to_string();
        if let Some((name, state)) = clean.rsplit_once(':') {
            let word = state.trim();
            let lower = word.to_ascii_lowercase();
            let key = name.trim().to_lowercase();
            if (lower == "enabled" || lower == "disabled") && wanted.contains(&key) {
                seen.insert(key);
                let is_on = lower == "enabled";
                if is_on != enable {
                    // replace only the word itself, keeping everything around it
                    let at = body.rfind(word).unwrap_or(body.len());
                    line = format!("{}{}{}", &body[..at], if enable { "enabled" } else { "disabled" }, &body[at + word.len()..]);
                    changed += 1;
                }
            }
        }
        out.push_str(&line);
        out.push_str(ending);
    }
    let missing = folders.iter().filter(|f| !seen.contains(&f.to_lowercase())).cloned().collect();
    (out, changed, missing)
}

/// How one installed addon stands for the chosen characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddonState {
    pub folder: String,
    pub enabled: usize,
    pub disabled: usize,
    /// Characters whose file does not list it (or that have no file).
    pub unlisted: usize,
    /// (1.0.8) The names of the characters it is disabled for, for the hover summary.
    #[serde(default)]
    pub disabled_for: Vec<String>,
}

pub fn states(addons: &Path, keys: &[String]) -> Result<Vec<AddonState>, String> {
    let mut lists = Vec::new();
    for k in keys {
        let f = file_of(addons, k)?;
        lists.push(fs::read_to_string(&f).map(|t| parse(&t)).unwrap_or_default());
    }
    let folders = dirs(addons);
    Ok(folders
        .into_iter()
        .map(|folder| {
            let mut s = AddonState { folder: folder.clone(), enabled: 0, disabled: 0, unlisted: 0, disabled_for: Vec::new() };
            for (k, l) in keys.iter().zip(&lists) {
                match l.iter().find(|(n, _)| n.eq_ignore_ascii_case(&folder)) {
                    Some((_, true)) => s.enabled += 1,
                    Some((_, false)) => {
                        s.disabled += 1;
                        s.disabled_for.push(k.rsplit('/').next().unwrap_or(k).to_string());
                    }
                    None => s.unlisted += 1,
                }
            }
            s
        })
        .collect())
}

// ---------- the plan ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CharPlan {
    pub key: String,
    pub label: String,
    /// Lines that would change.
    pub changes: usize,
    /// Why this character is left alone, if it is.
    pub refused: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatePlan {
    pub enable: bool,
    /// Every folder whose line is set (the chosen ones and those added below).
    pub folders: Vec<String>,
    /// Added: the other folders of the same CurseForge project; for disabling, installed addons that
    /// require a disabled one; for enabling, installed addons a chosen one requires.
    pub added: Vec<String>,
    /// Required by a chosen addon but not installed (enabling can't help those).
    pub missing_required: Vec<String>,
    pub characters: Vec<CharPlan>,
}

/// Works out what enabling / disabling `wanted` for the characters `keys` would change. Nothing is written.
pub fn plan(addons: &Path, flavors: &[String], keys: &[String], wanted: &[String], enable: bool) -> Result<StatePlan, String> {
    if keys.is_empty() {
        return Err("Choose the characters first (the Characters list next to the search box).".into());
    }
    if wanted.is_empty() {
        return Err("Choose at least one addon.".into());
    }
    let installed = dirs(addons);
    let real = |n: &str| installed.iter().find(|i| i.eq_ignore_ascii_case(n)).cloned();
    let mut folders: Vec<String> = Vec::new();
    for w in wanted {
        match real(w) {
            Some(n) if !folders.contains(&n) => folders.push(n),
            Some(_) => {}
            None => return Err(format!("\"{w}\" is not in the AddOns folder.")),
        }
    }
    let chosen = folders.clone();
    let mut missing_required: Vec<String> = Vec::new();
    // grow the set until nothing more is added
    loop {
        let before = folders.len();
        for f in folders.clone() {
            if let Some(id) = crate::scan::scan_one(addons, &f, flavors).curse_id {
                for s in crate::stage::installed_of_project(addons, flavors, &id) {
                    if !folders.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                        folders.push(s);
                    }
                }
            }
            if enable {
                for need in crate::install::required_by(addons, &f, flavors) {
                    match real(&need) {
                        Some(n) if !folders.iter().any(|x| x.eq_ignore_ascii_case(&n)) => folders.push(n),
                        Some(_) => {}
                        None => {
                            if !missing_required.iter().any(|m| m.eq_ignore_ascii_case(&need)) {
                                missing_required.push(need);
                            }
                        }
                    }
                }
            }
        }
        if !enable {
            for other in &installed {
                if folders.iter().any(|x| x.eq_ignore_ascii_case(other)) {
                    continue;
                }
                let needs = crate::install::required_by(addons, other, flavors);
                if needs.iter().any(|n| folders.iter().any(|x| x.eq_ignore_ascii_case(n))) {
                    folders.push(other.clone());
                }
            }
        }
        if folders.len() == before {
            break;
        }
    }
    let added = folders.iter().filter(|f| !chosen.contains(f)).cloned().collect();
    let mut characters = Vec::new();
    for k in keys {
        let mut cp = CharPlan { key: k.clone(), label: label(k), changes: 0, refused: None };
        match file_of(addons, k) {
            Err(e) => cp.refused = Some(e),
            Ok(f) => match fs::read_to_string(&f) {
                Err(_) => cp.refused = Some("has no AddOns.txt (the game writes it the first time the character logs in)".into()),
                Ok(t) => {
                    let (_, n, missing) = set_states(&t, &folders, enable);
                    if !missing.is_empty() {
                        cp.refused = Some(format!("its AddOns.txt does not list {}; what the game does with an unlisted addon is not verified, so this character is left alone", missing.join(", ")));
                    } else {
                        cp.changes = n;
                    }
                }
            },
        }
        characters.push(cp);
    }
    Ok(StatePlan { enable, folders, added, missing_required, characters })
}

// ---------- writing, with a journal ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub backup: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StateEntry {
    pub id: String,
    pub at: u64,
    /// "writing" (not finished), "done", "failed", "recovered", "undone".
    pub status: String,
    pub addons: String,
    pub enable: bool,
    pub folders: Vec<String>,
    pub characters: Vec<String>,
    pub files: Vec<FileChange>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StateJournal {
    pub entries: Vec<StateEntry>,
}

impl StateJournal {
    pub fn load(path: &Path) -> Result<StateJournal, String> {
        match fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| format!("The enable / disable journal ({}) can't be read ({e}). Nothing was changed.", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(StateJournal::default()),
            Err(e) => Err(format!("The enable / disable journal can't be read ({e}). Nothing was changed.")),
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut copy = self.clone();
        let extra = copy.entries.len().saturating_sub(MAX_JOURNAL);
        let mut dropped = 0;
        copy.entries.retain(|e| {
            if dropped < extra && e.status != "writing" {
                dropped += 1;
                false
            } else {
                true
            }
        });
        if let Some(d) = path.parent() {
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(&copy).map_err(|e| e.to_string())?).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("Couldn't save the enable / disable journal ({e})"))
    }
    fn put(&mut self, e: &StateEntry) {
        match self.entries.iter_mut().find(|x| x.id == e.id) {
            Some(x) => *x = e.clone(),
            None => self.entries.push(e.clone()),
        }
    }
    /// The newest change in this AddOns folder that can still be undone.
    pub fn last_done(&self, addons: &Path) -> Option<&StateEntry> {
        self.entries.iter().rev().find(|e| e.status == "done" && backup::same_folder(&e.addons, &addons.to_string_lossy()))
    }
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes `bytes` beside `path` and swaps it in, then reads it back.
fn swap_in(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("txt.addon-scanner.tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("couldn't write beside {} ({e})", path.display()))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("couldn't replace {} ({e})", path.display()));
    }
    match fs::read(path) {
        Ok(b) if b == bytes => Ok(()),
        _ => Err(format!("{} did not read back as written", path.display())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StateReport {
    pub id: String,
    pub files: usize,
    pub lines: usize,
    /// Characters left alone, with the reason.
    pub refused: Vec<String>,
    pub note: Option<String>,
}

/// Applies a plan: only characters the plan does not refuse, only lines it names. See the module notes.
#[allow(clippy::too_many_arguments)]
pub fn apply(addons: &Path, flavors: &[String], keys: &[String], wanted: &[String], enable: bool, backups: &Path, journal: &Path, now: u64) -> Result<StateReport, String> {
    apply_inner(addons, flavors, keys, wanted, enable, backups, journal, now, &|_| Ok(()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_inner(addons: &Path, flavors: &[String], keys: &[String], wanted: &[String], enable: bool, backups: &Path, journal: &Path, now: u64, hook: &dyn Fn(usize) -> Result<(), String>) -> Result<StateReport, String> {
    recover(journal)?;
    let p = plan(addons, flavors, keys, wanted, enable)?;
    let mut j = StateJournal::load(journal)?;
    let id = {
        let base = format!("state-{}", backup::stamp(now));
        let mut id = base.clone();
        let mut n = 2;
        while j.entries.iter().any(|e| e.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    };
    let dir = backups.join(&id);
    let mut refused: Vec<String> = p.characters.iter().filter_map(|c| c.refused.as_ref().map(|r| format!("{}: {r}", c.label))).collect();
    // read, compute, and back up every file first
    let mut writes: Vec<(PathBuf, Vec<u8>, Vec<u8>, String)> = Vec::new();
    for c in p.characters.iter().filter(|c| c.refused.is_none() && c.changes > 0) {
        let path = file_of(addons, &c.key)?;
        let old = fs::read(&path).map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
        let text = String::from_utf8(old.clone()).map_err(|_| format!("{}: AddOns.txt is not plain text, so it is left alone.", c.label))?;
        let (new, n, missing) = set_states(&text, &p.folders, enable);
        if !missing.is_empty() || n == 0 {
            continue; // changed since the plan: nothing to do for this one
        }
        writes.push((path, old, new.into_bytes(), c.label.clone()));
    }
    if writes.is_empty() {
        return Ok(StateReport { id, files: 0, lines: 0, refused, note: Some("Nothing needed changing.".into()) });
    }
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the backup folder ({e})"))?;
    let mut entry = StateEntry { id: id.clone(), at: now, status: "writing".into(), addons: addons.to_string_lossy().into_owned(), enable, folders: p.folders.clone(), characters: keys.to_vec(), files: Vec::new(), note: None };
    for (i, (path, old, new, _)) in writes.iter().enumerate() {
        let b = dir.join(format!("{i}.txt"));
        fs::write(&b, old).map_err(|e| format!("couldn't back up {} ({e}). Nothing was changed.", path.display()))?;
        if fs::read(&b).ok().as_deref() != Some(old.as_slice()) {
            return Err(format!("The backup of {} didn't read back. Nothing was changed.", path.display()));
        }
        entry.files.push(FileChange { path: path.to_string_lossy().into_owned(), backup: b.to_string_lossy().into_owned(), before: sha(old), after: sha(new) });
    }
    j.put(&entry);
    j.save(journal)?;
    // write, one file after the other; any failure puts back every file already changed
    let mut done: Vec<usize> = Vec::new();
    let mut lines = 0;
    for (i, (path, old, new, label)) in writes.iter().enumerate() {
        let step = (|| -> Result<(), String> {
            let now_bytes = fs::read(path).map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
            if now_bytes != *old {
                return Err(format!("{label}: AddOns.txt was changed by something else (the game?) after it was read, so it was not overwritten."));
            }
            swap_in(path, new)?;
            done.push(i);
            hook(i)
        })();
        if let Err(e) = step {
            let mut back_ok = true;
            for &d in done.iter().rev() {
                if swap_in(&writes[d].0, &writes[d].1).is_err() {
                    back_ok = false;
                }
            }
            entry.status = if back_ok { "failed".into() } else { "writing".into() };
            entry.note = Some(e.clone());
            j.put(&entry);
            let _ = j.save(journal);
            return Err(if back_ok { format!("{e} Every file changed so far was put back.") } else { format!("{e} Not every file could be put back; the backups are in {}. The app tries again at its next start.", dir.display()) });
        }
        lines += set_states(&String::from_utf8_lossy(old), &p.folders, enable).1;
    }
    entry.status = "done".into();
    j.put(&entry);
    let note = j.save(journal).err().map(|e| format!("Changed, but the journal couldn't be saved ({e}), so Undo won't be offered."));
    refused.sort();
    Ok(StateReport { id, files: writes.len(), lines, refused, note })
}

/// Puts files back after a change that stopped in the middle (only files that are exactly as the app
/// left them; anything changed since is reported and left alone).
pub fn recover(journal: &Path) -> Result<Option<String>, String> {
    let mut j = StateJournal::load(journal)?;
    let pending: Vec<StateEntry> = j.entries.iter().filter(|e| e.status == "writing").cloned().collect();
    if pending.is_empty() {
        return Ok(None);
    }
    let mut said = Vec::new();
    for mut e in pending {
        let (put_back, left) = restore(&e);
        e.status = "recovered".into();
        e.note = Some(format!("Stopped in the middle; {put_back} file(s) put back{}.", if left.is_empty() { String::new() } else { format!(", left alone (changed since): {}", left.join(", ")) }));
        said.push(format!("An enable / disable stopped in the middle last time; the character files were put back{}.", if left.is_empty() { String::new() } else { " where nothing else had changed them".into() }));
        j.put(&e);
    }
    j.save(journal)?;
    Ok(Some(said.join(" ")))
}

/// (files put back, files left alone because they changed since).
fn restore(e: &StateEntry) -> (usize, Vec<String>) {
    let (mut n, mut left) = (0, Vec::new());
    for f in &e.files {
        let path = PathBuf::from(&f.path);
        let Ok(cur) = fs::read(&path) else { continue };
        let s = sha(&cur);
        if s == f.before {
            continue;
        }
        if s == f.after {
            match fs::read(&f.backup) {
                Ok(b) if sha(&b) == f.before && swap_in(&path, &b).is_ok() => n += 1,
                _ => left.push(f.path.clone()),
            }
        } else {
            left.push(f.path.clone());
        }
    }
    (n, left)
}

/// **Undo last enable / disable** for entry `id`.
pub fn undo(journal: &Path, addons: &Path, id: &str) -> Result<String, String> {
    let mut j = StateJournal::load(journal)?;
    let pos = j.entries.iter().position(|e| e.id == id).ok_or("That change is not in the journal.")?;
    let mut e = j.entries[pos].clone();
    if e.status != "done" || !backup::same_folder(&e.addons, &addons.to_string_lossy()) {
        return Err("Only the last finished enable / disable of this game can be undone.".into());
    }
    let (n, left) = restore(&e);
    e.status = "undone".into();
    j.entries[pos] = e;
    j.save(journal)?;
    Ok(if left.is_empty() { format!("Put back {n} character file(s).") } else { format!("Put back {n} character file(s); {} changed since and were left alone.", left.len()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    struct G {
        t: TempDir,
        addons: PathBuf,
    }
    impl G {
        fn new(name: &str) -> G {
            let t = TempDir::new(name);
            let addons = t.0.join("WoW/_forever_/Interface/AddOns");
            fs::create_dir_all(&addons).unwrap();
            G { t, addons }
        }
        fn addon(&self, name: &str, toc: &str) {
            fs::create_dir_all(self.addons.join(name)).unwrap();
            fs::write(self.addons.join(name).join(format!("{name}.toc")), toc).unwrap();
        }
        fn char_file(&self, key: &str, text: &str) -> PathBuf {
            let p = self.t.0.join("WoW/_forever_/WTF/Account").join(key).join("AddOns.txt");
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, text).unwrap();
            p
        }
        fn paths(&self) -> (PathBuf, PathBuf) {
            (self.t.0.join("backups"), self.t.0.join("config/states.json"))
        }
    }
    const FL: &[String] = &[];

    #[test]
    fn only_the_state_word_changes_and_every_other_byte_stays() {
        let t = "\u{feff}Pretty: enabled\r\nGadget: disabled\r\nOther : enabled  \r\nNoState\r\nlast: enabled";
        let (out, n, missing) = set_states(t, &["pretty".into(), "LAST".into(), "Gone".into()], false);
        assert_eq!(out, "\u{feff}Pretty: disabled\r\nGadget: disabled\r\nOther : enabled  \r\nNoState\r\nlast: disabled");
        assert_eq!((n, missing), (2, vec!["Gone".to_string()]));
        let (same, n2, _) = set_states(t, &["Gadget".into()], false);
        assert_eq!((same.as_str(), n2), (t, 0), "already disabled: nothing changes");
        assert_eq!(parse(t), vec![("Pretty".into(), true), ("Gadget".into(), false), ("Other".into(), true), ("last".into(), true)]);
    }

    #[test]
    fn characters_are_found_and_states_counted() {
        let g = G::new("cs-chars");
        g.addon("Pretty", "## Version: 1\n");
        g.addon("Gadget", "## Version: 1\n");
        g.char_file("ACC1/Realm/Alice", "Pretty: enabled\r\nGadget: disabled\r\n");
        g.char_file("ACC1/Realm/Bob", "Pretty: disabled\r\n");
        fs::create_dir_all(g.t.0.join("WoW/_forever_/WTF/Account/ACC1/SavedVariables")).unwrap();
        fs::create_dir_all(g.t.0.join("WoW/_forever_/WTF/Account/ACC1/Realm/NewChar")).unwrap();
        let cs = characters(&g.addons);
        let keys: Vec<&str> = cs.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, vec!["ACC1/Realm/Alice", "ACC1/Realm/Bob", "ACC1/Realm/NewChar"]);
        assert!(!cs[2].has_file);
        let st = states(&g.addons, &["ACC1/Realm/Alice".into(), "ACC1/Realm/Bob".into()]).unwrap();
        let by = |f: &str| st.iter().find(|s| s.folder == f).unwrap().clone();
        assert_eq!((by("Pretty").enabled, by("Pretty").disabled, by("Pretty").unlisted), (1, 1, 0));
        assert_eq!((by("Gadget").enabled, by("Gadget").disabled, by("Gadget").unlisted), (0, 1, 1));
        assert!(states(&g.addons, &["../x/y".into()]).is_err());
        assert!(states(&g.addons, &["ACC1/Realm/Nobody".into()]).is_err());
        assert!(account_dir(&g.t.0.join("Elsewhere/AddOns")).is_none());
    }

    #[test]
    fn the_plan_follows_dependencies_and_projects_and_refuses_unlisted_characters() {
        let g = G::new("cs-plan");
        g.addon("Lib", "## Version: 1\n");
        g.addon("Core", "## X-Curse-Project-ID: 5\n## RequiredDeps: Lib, Missing\n");
        g.addon("Core_Options", "## X-Curse-Project-ID: 5\n");
        g.addon("UsesCore", "## Dependencies: Core\n");
        g.addon("Free", "## OptionalDeps: Core\n");
        let all = "Lib: enabled\r\nCore: enabled\r\nCore_Options: enabled\r\nUsesCore: enabled\r\nFree: enabled\r\n";
        g.char_file("A/R/One", all);
        g.char_file("A/R/Two", "Core: enabled\r\n");
        let keys = vec!["A/R/One".to_string(), "A/R/Two".to_string()];
        let off = plan(&g.addons, FL, &keys, &["Core".into()], false).unwrap();
        assert_eq!(off.folders, vec!["Core".to_string(), "Core_Options".to_string(), "UsesCore".to_string()]);
        assert_eq!(off.characters[0].changes, 3);
        assert!(off.characters[1].refused.as_ref().unwrap().contains("does not list Core_Options, UsesCore"));
        let on = plan(&g.addons, FL, &keys, &["UsesCore".into()], true).unwrap();
        assert!(on.folders.contains(&"Core".to_string()) && on.folders.contains(&"Lib".to_string()), "{:?}", on.folders);
        assert_eq!(on.missing_required, vec!["Missing".to_string()]);
        assert!(plan(&g.addons, FL, &[], &["Core".into()], false).is_err());
        assert!(plan(&g.addons, FL, &keys, &["Nope".into()], false).is_err());
    }

    #[test]
    fn apply_backs_up_writes_and_undo_puts_back_and_a_failure_puts_everything_back() {
        let g = G::new("cs-apply");
        g.addon("Pretty", "## Version: 1\n");
        g.addon("Other", "## Version: 1\n");
        let a = g.char_file("A/R/One", "Pretty: enabled\r\nOther: enabled\r\n");
        let b = g.char_file("A/R/Two", "Other: disabled\r\nPretty: enabled\r\n");
        let c = g.char_file("A/R/Three", "Other: enabled\r\n");
        let keys = vec!["A/R/One".to_string(), "A/R/Two".to_string(), "A/R/Three".to_string()];
        let (bk, jp) = g.paths();
        let r = apply(&g.addons, FL, &keys, &["Pretty".into()], false, &bk, &jp, 100).unwrap();
        assert_eq!((r.files, r.lines), (2, 2));
        assert_eq!(r.refused.len(), 1, "Three does not list Pretty");
        assert_eq!(fs::read_to_string(&a).unwrap(), "Pretty: disabled\r\nOther: enabled\r\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "Other: disabled\r\nPretty: disabled\r\n");
        assert_eq!(fs::read_to_string(&c).unwrap(), "Other: enabled\r\n", "never touched");
        let j = StateJournal::load(&jp).unwrap();
        let id = j.last_done(&g.addons).unwrap().id.clone();
        assert_eq!(undo(&jp, &g.addons, &id).unwrap(), "Put back 2 character file(s).");
        assert_eq!(fs::read_to_string(&a).unwrap(), "Pretty: enabled\r\nOther: enabled\r\n");
        assert!(undo(&jp, &g.addons, &id).is_err());
        // the second file fails: the first is put back
        let e = apply_inner(&g.addons, FL, &keys, &["Pretty".into()], false, &bk, &jp, 200, &|i| if i == 1 { Err("Simulated failure.".into()) } else { Ok(()) }).unwrap_err();
        assert!(e.contains("put back"), "{e}");
        assert_eq!(fs::read_to_string(&a).unwrap(), "Pretty: enabled\r\nOther: enabled\r\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "Other: disabled\r\nPretty: enabled\r\n");
    }

    #[test]
    fn a_file_the_game_changed_is_never_overwritten_and_a_crash_is_put_right() {
        let g = G::new("cs-crash");
        g.addon("Pretty", "## Version: 1\n");
        let a = g.char_file("A/R/One", "Pretty: enabled\r\n");
        let b = g.char_file("A/R/Two", "Pretty: enabled\r\n");
        let keys = vec!["A/R/One".to_string(), "A/R/Two".to_string()];
        let (bk, jp) = g.paths();
        // the game rewrites file Two between reading and writing
        let e = apply_inner(&g.addons, FL, &keys, &["Pretty".into()], false, &bk, &jp, 1, &|i| {
            if i == 0 {
                fs::write(g.t.0.join("WoW/_forever_/WTF/Account/A/R/Two/AddOns.txt"), "Pretty: enabled\r\nNew: enabled\r\n").unwrap();
            }
            Ok(())
        })
        .unwrap_err();
        assert!(e.contains("changed by something else"), "{e}");
        assert_eq!(fs::read_to_string(&a).unwrap(), "Pretty: enabled\r\n", "One was put back");
        assert_eq!(fs::read_to_string(&b).unwrap(), "Pretty: enabled\r\nNew: enabled\r\n", "the game's version is kept");
        // a crash after the first file: the next start puts it back
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = apply_inner(&g.addons, FL, &keys, &["Pretty".into()], false, &bk, &jp, 2, &|i| if i == 0 { panic!("power cut") } else { Ok(()) });
        }));
        assert!(r.is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "Pretty: disabled\r\n");
        assert!(recover(&jp).unwrap().unwrap().contains("put back"));
        assert_eq!(fs::read_to_string(&a).unwrap(), "Pretty: enabled\r\n");
        assert_eq!(recover(&jp).unwrap(), None);
    }
}
