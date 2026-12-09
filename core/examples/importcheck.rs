//! Shows what importing your AddonKeep data would bring over, without importing anything.
//!
//!   cargo run --release -p addon-core --example importcheck
//!
//! Reads AddonKeep's settings file (never writes it) and prints the plan against this app's default
//! settings. Nothing in this app is changed either.

use addon_core::import;
use addon_core::settings::Settings;
use addon_core::source::Overrides;
use addon_core::update::Cache;

fn main() {
    let Some(path) = import::default_path() else {
        println!("AddonKeep's data folder was not found under %APPDATA%.");
        return;
    };
    let p = import::plan(&path, &Settings::default(), "forever", &Overrides::default(), &Cache::default());
    println!("found: {}  installation: {:?}  {}", p.found, p.installation, p.note);
    for s in &p.sources {
        println!("  source {:<26} {} {:<10} {:<12} {}", s.folder, s.kind, s.id, s.status, s.note);
    }
    for c in &p.settings {
        println!("  setting {:<40} theirs {:<8} ours {:<8} apply {}  {}", c.label, c.theirs, c.ours, c.apply, c.note);
    }
    for i in &p.ignored {
        println!("  not imported: {i}");
    }
}
