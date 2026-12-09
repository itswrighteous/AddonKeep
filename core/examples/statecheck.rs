//! A safe test of Enable / disable with the format of your real character files, without changing them.
//!
//!   cargo run --release -p addon-core --example statecheck -- <AddOns folder> [addon folder]
//!
//! Copies ONLY the `.toc` files of your AddOns folder and the characters' `AddOns.txt` files into a
//! throwaway folder (in the temp directory), then in that copy disables one addon for every character,
//! checks that exactly that one word changed in each file and every other byte is the same, undoes it and
//! checks the files are byte-for-byte as before. Your real files are only read. Account and character
//! names are not printed.

use addon_core::charstate::{self, StateJournal};
use std::fs;
use std::path::{Path, PathBuf};

fn copy_tocs(from: &Path, to: &Path) -> usize {
    let mut n = 0;
    for e in fs::read_dir(from).unwrap().flatten() {
        if !e.path().is_dir() {
            continue;
        }
        let dst = to.join(e.file_name());
        fs::create_dir_all(&dst).unwrap();
        for f in fs::read_dir(e.path()).unwrap().flatten() {
            if f.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".toc") {
                fs::copy(f.path(), dst.join(f.file_name())).unwrap();
            }
        }
        n += 1;
    }
    n
}

fn main() {
    let Some(real) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("Usage: statecheck <AddOns folder> [addon folder]");
        std::process::exit(2);
    };
    let chosen = std::env::args().nth(2);
    let real_chars = charstate::characters(&real);
    println!("Characters: {} ({} with an AddOns.txt)", real_chars.len(), real_chars.iter().filter(|c| c.has_file).count());
    let world = std::env::temp_dir().join(format!("statecheck-{}", std::process::id()));
    let _ = fs::remove_dir_all(&world);
    let addons = world.join("WoW/_forever_/Interface/AddOns");
    fs::create_dir_all(&addons).unwrap();
    println!("Copied the .toc files of {} addon folders (nothing else).", copy_tocs(&real, &addons));
    let real_acc = charstate::account_dir(&real).expect("no WTF\\Account next to that AddOns folder");
    let acc = world.join("WoW/_forever_/WTF/Account");
    let mut keys = Vec::new();
    for c in real_chars.iter().filter(|c| c.has_file) {
        let src = real_acc.join(&c.account).join(&c.realm).join(&c.name).join("AddOns.txt");
        let dst = acc.join(&c.account).join(&c.realm).join(&c.name).join("AddOns.txt");
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::copy(&src, &dst).unwrap();
        keys.push(c.key.clone());
    }
    let before: Vec<Vec<u8>> = keys.iter().map(|k| fs::read(acc.join(k).join("AddOns.txt")).unwrap()).collect();
    // an addon every character lists as enabled (or the one given)
    let states = charstate::states(&addons, &keys).unwrap();
    let target = chosen.or_else(|| states.iter().filter(|s| s.enabled > 0).max_by_key(|s| s.enabled).map(|s| s.folder.clone())).expect("no addon is enabled for any character");
    let st = states.iter().find(|s| s.folder == target).unwrap();
    println!("{target}: enabled for {}, disabled for {}, not listed for {} character(s).", st.enabled, st.disabled, st.unlisted);
    let plan = charstate::plan(&addons, &[], &keys, std::slice::from_ref(&target), false).unwrap();
    println!("Disable {target}: the plan sets {} folder(s) ({} added: dependents / same project), {} character(s) left alone.", plan.folders.len(), plan.added.len(), plan.characters.iter().filter(|c| c.refused.is_some()).count());
    let (backups, journal) = (world.join("backups"), world.join("config/states.json"));
    let r = charstate::apply(&addons, &[], &keys, std::slice::from_ref(&target), false, &backups, &journal, 1).unwrap();
    println!("Changed {} line(s) in {} file(s).", r.lines, r.files);
    for (k, old) in keys.iter().zip(&before) {
        let new = fs::read(acc.join(k).join("AddOns.txt")).unwrap();
        let (o, n) = (String::from_utf8_lossy(old), String::from_utf8_lossy(&new));
        let (ol, nl): (Vec<&str>, Vec<&str>) = (o.split_inclusive('\n').collect(), n.split_inclusive('\n').collect());
        assert_eq!(ol.len(), nl.len(), "same number of lines");
        for (a, b) in ol.iter().zip(&nl) {
            if a != b {
                let name = a.split(':').next().unwrap_or("").trim();
                assert!(plan.folders.iter().any(|f| f.eq_ignore_ascii_case(name)), "only planned lines change");
                assert_eq!(a.replace("enabled", "disabled"), **b, "only the word changed");
            }
        }
    }
    println!("Checked: in every file only the planned lines changed, and in them only the word enabled -> disabled.");
    let id = StateJournal::load(&journal).unwrap().last_done(&addons).unwrap().id.clone();
    println!("Undo: {}", charstate::undo(&journal, &addons, &id).unwrap());
    for (k, old) in keys.iter().zip(&before) {
        assert_eq!(&fs::read(acc.join(k).join("AddOns.txt")).unwrap(), old, "byte-for-byte as before");
    }
    println!("OK: every copied AddOns.txt is byte-for-byte as before. Your real files were only read.");
    let _ = fs::remove_dir_all(&world);
}
