//! Real-site test of "Automatic" GitHub sources: reads the public GitHub addon index, picks addons it ties to a
//! CurseForge project, and runs the real check for a throw-away addon folder that states that project.
//!
//!   cargo run --release -p addon-core --example discovercheck -- [how-many-addons] [game-version]
//!
//! Contacts raw.githubusercontent.com (one CSV) and api.github.com (a few release lists). Writes only a temp
//! folder. Needs no login.

use addon_core::discovery::{self, Auto, Ctx};
use addon_core::net::Client;
use addon_core::source::{self, Overrides};
use addon_core::update::Cache;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let n: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(3);
    let gv = args.get(1).cloned().unwrap_or_else(|| "1.15.1".to_string());
    let work = std::env::temp_dir().join(format!("discovercheck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let index_path = work.join("github-index.csv");
    let now = addon_core::packages::now_unix();
    let rows = match discovery::load_index(&discovery::index_client(), &index_path, now) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("could not load the index: {e}");
            std::process::exit(1);
        }
    };
    let with_json = rows.iter().filter(|r| r.release_json).count();
    println!("index: {} rows with a CurseForge ID, {with_json} with release.json (saved to {})", rows.len(), index_path.display());
    // addons the index ties clearly to one repository
    let mut picks = Vec::new();
    for r in rows.iter().filter(|r| r.release_json) {
        if discovery::candidate(&rows, &r.curse, &[]).is_some() && !picks.iter().any(|p: &discovery::Row| p.curse == r.curse) {
            picks.push(r.clone());
        }
        if picks.len() >= n {
            break;
        }
    }
    let api = Client::github();
    let idx = discovery::index_client();
    let flavors: Vec<String> = Vec::new();
    for (i, p) in picks.iter().enumerate() {
        let addons: PathBuf = work.join(format!("AddOns{i}"));
        let folder = "TestAddon";
        std::fs::create_dir_all(addons.join(folder)).unwrap();
        std::fs::write(addons.join(folder).join("TestAddon.toc"), format!("## Interface: 11508\n## Title: Test\n## Version: 0.0.1\n## X-Curse-Project-ID: {}\n", p.curse)).unwrap();
        let store = work.join(format!("discovered{i}.json"));
        let ctx = Ctx { api: &api, api_base: source::GITHUB_API, index: &idx, addons: &addons, flavors: &flavors, profile: "forever", allow_beta: false, index_path: &index_path, store_path: &store, force: true, now };
        let mut cache = Cache::default();
        print!("CurseForge {} -> {}: ", p.curse, p.repo);
        match discovery::check_github_first(&ctx, &Overrides::default(), folder, &mut cache) {
            Auto::Github(info) => println!("GitHub used, status {}, latest {:?}", info.status, info.latest.as_ref().map(|l| l.tag.clone())),
            Auto::Normal { note } => println!("falls back to CurseForge ({})", note.unwrap_or_else(|| "no note".into())),
        }
        println!("    remembered: {}", std::fs::read_to_string(&store).unwrap_or_else(|_| "(nothing)".into()));
    }
    let _ = gv;
    let _ = std::fs::remove_dir_all(&work);
}
