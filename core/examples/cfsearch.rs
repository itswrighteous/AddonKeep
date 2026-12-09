//! Real-site test of "find the CurseForge project by name" (1.0.7): for every addon folder in an AddOns folder whose .toc
//! names no CurseForge project, searches CurseForge (the app's way: its own hidden browser) and prints what it would use.
//! Read-only on the AddOns folder; the browser uses a temp profile.
//!
//!   cargo run --release -p addon-core --example cfsearch -- <AddOns folder> [only these folders...]
use addon_core::cfcheck::{Config, Session, Shared};
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(addons) = args.first().map(std::path::PathBuf::from) else {
        eprintln!("Usage: cfsearch <AddOns folder> [folders...]");
        std::process::exit(2);
    };
    let only: Vec<String> = args[1..].to_vec();
    let profile = std::env::temp_dir().join(format!("cfsearch-profile-{}", std::process::id()));
    let mut s = Session::new(Config::new(profile.clone(), String::new()), Arc::new(Shared::default()));
    let mut folders: Vec<String> = std::fs::read_dir(&addons).unwrap().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    folders.sort();
    for f in folders {
        if !only.is_empty() && !only.contains(&f) {
            continue;
        }
        let a = addon_core::scan::scan_one(&addons, &f, &[]);
        if a.curse_id.is_some() || a.toc_file.is_none() {
            continue;
        }
        let title = a.title.clone().unwrap_or_else(|| f.clone());
        match addon_core::cfsearch::find_project_as(&mut s, addon_core::curseforge::SITE, &title, a.author.as_deref(), Some(&f)) {
            Ok(Some((id, name))) => println!("{f:<26} \"{title}\" by {:?} -> CurseForge {id} ({name})", a.author),
            Ok(None) => {
                println!("{f:<26} \"{title}\" by {:?} -> no clear match", a.author);
                if std::env::var("CFDEBUG").is_ok() {
                    for hh in addon_core::cfsearch::search(&mut s, addon_core::curseforge::SITE, &title).unwrap_or_default().iter().take(5) {
                        println!("      result: {:?} by {:?} ({})", hh.name, hh.author, hh.slug);
                    }
                }
            }
            Err(e) => println!("{f:<26} error {e:?}"),
        }
    }
    s.close();
    let _ = std::fs::remove_dir_all(&profile);
}
