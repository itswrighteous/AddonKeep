//! Prints a scan as the JSON the window receives. Used to test the page against real output.
//!
//!     cargo run -p addon-core --example dump -- <folder> [Forever,Camelot] [zip folder] [cache file] [sources file] [profile id] [updates file] [install journal]

use addon_core::{dto::{apply_overrides, run_scan_grouped}, settings::parse_flavors, source::Overrides};

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("usage: dump <folder> [flavors]");
    let flavors = parse_flavors(&args.next().unwrap_or_else(|| "Forever,Camelot".to_string()))
        .expect("bad flavor list");

    let zips = args.next().unwrap_or_default();
    let cache = args.next().unwrap_or_else(|| std::env::temp_dir().join("dump-packages.json").to_string_lossy().into_owned());

    let sources = args.next().unwrap_or_default();
    let profile = args.next().unwrap_or_else(|| "forever".to_string());

    let updates = args.next().unwrap_or_default();
    let journal = args.next().unwrap_or_default();
    let journal = (!journal.is_empty()).then(|| std::path::PathBuf::from(journal));

    match run_scan_grouped(&folder, &flavors, &zips, std::path::Path::new(&cache), journal.as_deref()) {
        Ok(mut report) => {
            if !sources.is_empty() {
                apply_overrides(&mut report, &Overrides::load(std::path::Path::new(&sources)).0, &profile);
            }
            if !updates.is_empty() {
                addon_core::dto::apply_updates(&mut report, &addon_core::update::Cache::load(std::path::Path::new(&updates)), &profile, &profile, "", false, &flavors);
            }
            println!("{}", serde_json::to_string(&report).unwrap())
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}
