//! Runs the app's real update logic on a saved GitHub answer (no internet), for testing the page.
//!   updcli answer <releases.json> <repo> <installed or -> <beta true|false> <flavors>   (prints UpdateInfo JSON)
//!   updcli cache <cache file> <profile> <folder> <releases.json> <repo> <beta true|false> <flavors> <checked_at>
use addon_core::update::{self, Cache};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let flavors = |s: &str| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>();
    match a.first().map(|s| s.as_str()) {
        Some("answer") if a.len() == 6 => {
            let body = std::fs::read_to_string(&a[1]).unwrap();
            let c = update::from_json(&body, &a[2], a[4] == "true", &flavors(&a[5]), 1_000).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(1) });
            let inst = (a[3] != "-").then(|| a[3].as_str());
            println!("{}", serde_json::to_string(&update::info(&c, inst, a[4] == "true")).unwrap());
        }
        Some("cache") if a.len() == 9 => {
            let body = std::fs::read_to_string(&a[4]).unwrap();
            let c = update::from_json(&body, &a[5], a[6] == "true", &flavors(&a[7]), a[8].parse().unwrap()).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(1) });
            let path = std::path::Path::new(&a[1]);
            let mut cache = Cache::load(path);
            cache.profiles.entry(a[2].clone()).or_default().insert(a[3].clone(), c);
            cache.save(path).unwrap();
        }
        _ => { eprintln!("usage: updcli answer|cache ..."); std::process::exit(1) }
    }
}
