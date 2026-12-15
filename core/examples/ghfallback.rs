//! Real-data test of the GitHub fallback (1.0.14), read-only: for each addon folder whose .toc names a CurseForge
//! project, asks `discovery::github_fallback` what GitHub would give if CurseForge were blocked.
//!
//!   cargo run --release -p addon-core --example ghfallback -- <AddOns folder> <github-index.csv copy> [flavor,flavor]
//!
//! Reads the AddOns folder and a COPY of the saved index; contacts api.github.com for the few addons the index ties
//! to one repository (at most 8 per ten minutes). Writes and downloads nothing.

use addon_core::discovery::{self, Ctx};
use addon_core::net::Client;
use addon_core::source;
use addon_core::update::Cache;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: ghfallback <AddOns folder> <index csv copy> [flavors]");
        std::process::exit(2);
    }
    let addons = PathBuf::from(&args[0]);
    let index_path = PathBuf::from(&args[1]);
    let flavors: Vec<String> = args.get(2).map(|f| f.split(',').map(str::to_string).collect()).unwrap_or_default();
    let now = addon_core::packages::now_unix();
    let api = Client::github();
    let idx = discovery::index_client();
    let store = std::env::temp_dir().join("ghfallback-unused.json");
    let ctx = Ctx { api: &api, api_base: source::GITHUB_API, index: &idx, addons: &addons, flavors: &flavors, profile: "forever", allow_beta: false, index_path: &index_path, store_path: &store, force: true, now };
    let mut cache = Cache::default();
    let mut names: Vec<String> = std::fs::read_dir(&addons).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect();
    names.sort();
    for folder in names {
        let scanned = addon_core::scan::scan_one(&addons, &folder, &flavors);
        let Some(curse) = scanned.curse_id.clone() else { continue };
        match discovery::github_fallback(&ctx, &curse, &folder, &mut cache) {
            Some((repo, info)) => println!("{folder} (CurseForge {curse}): GitHub {repo}, status {}, latest {:?}", info.status, info.latest.as_ref().map(|l| l.tag.clone())),
            None => println!("{folder} (CurseForge {curse}): no GitHub fallback"),
        }
    }
}
