//! Read-only real check: which addons of an AddOns folder WoWInterface's list ties to their folder.
//! Usage: cargo run --release -p addon-core --example wowimatch -- <AddOns folder> [flavors]
use addon_core::net::Client;
use addon_core::wowi;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.first() else { return println!("give the AddOns folder") };
    let flavors: Vec<String> = args.get(1).map(|f| f.split(',').map(|s| s.to_string()).collect()).unwrap_or_default();
    let path = std::env::temp_dir().join(format!("wowimatch-{}.json", std::process::id()));
    let now = addon_core::packages::now_unix();
    let list = match wowi::List::ensure(&Client::wowi_list(), &path, now, true) {
        Ok(l) => l,
        Err(e) => return println!("list failed: {e}"),
    };
    println!("list: {} addons", list.entries.len());
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for f in names {
        let a = addon_core::scan::scan_one(std::path::Path::new(dir), &f, &flavors);
        let c = wowi::candidates(&list, &f, a.title.as_deref().unwrap_or(&f));
        let clear = wowi::clear_match(&c);
        println!("{f:32} candidates {:2}  clear: {}", c.len(), clear.map(|x| format!("{} {} ({})", x.id, x.name, x.version)).unwrap_or_else(|| "-".into()));
    }
    let _ = std::fs::remove_file(&path);
}
