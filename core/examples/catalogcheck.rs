//! Real-site test of the CurseForge lookup in the public addon catalogue (1.0.6), read-only on the AddOns folder.
//!
//!   cargo run --release -p addon-core --example catalogcheck -- <AddOns folder> [game, default forever]
//!
//! Downloads the catalogue (about 4 MB, raw.githubusercontent.com) into a temp file and prints, for every addon folder
//! whose .toc names no CurseForge project, the project it would be set to or the candidates it would offer.
use addon_core::catalogue;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(addons) = args.first().map(std::path::PathBuf::from) else {
        eprintln!("Usage: catalogcheck <AddOns folder> [game]");
        std::process::exit(2);
    };
    let game = args.get(1).cloned().unwrap_or_else(|| "forever".into());
    let path = std::env::temp_dir().join(format!("catalogcheck-{}.json", std::process::id()));
    match catalogue::refresh(&addon_core::discovery::index_client(), &path) {
        Ok(_) => {}
        Err(e) => {
            eprintln!("could not load the catalogue: {e}");
            std::process::exit(1);
        }
    }
    let entries = catalogue::saved(&path);
    println!("catalogue: {} CurseForge projects", entries.len());
    let installed = catalogue::installed_folders(&addons);
    let mut names: Vec<String> = installed.iter().cloned().collect();
    names.sort();
    let real: Vec<String> = std::fs::read_dir(&addons).unwrap().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    for folder in real {
        let a = addon_core::scan::scan_one(&addons, &folder, &[]);
        if a.curse_id.is_some() || a.toc_file.is_none() {
            continue;
        }
        let c = catalogue::candidates(&entries, &folder, &installed, &game);
        match catalogue::clear(&c) {
            Some(m) => println!("{folder:<26} -> CurseForge {} ({})", m.id, m.name),
            None if c.is_empty() => println!("{folder:<26} -> not in the catalogue"),
            None => println!("{folder:<26} -> ask: {}", c.iter().map(|m| format!("{} ({})", m.id, m.name)).collect::<Vec<_>>().join(", ")),
        }
    }
    let _ = std::fs::remove_file(&path);
}
