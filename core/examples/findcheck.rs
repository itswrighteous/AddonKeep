//! Lists the World of Warcraft installations found on this PC and what the launcher says about each.
//!
//!   cargo run --release -p addon-core --example findcheck
//!
//! Read-only: folder existence checks and the two small launcher files (`.flavor.info`, `.build.info`).
//! Nothing is written, run or changed.

fn main() {
    let found = addon_core::detect::find_installations();
    if found.is_empty() {
        println!("No installation found in the registry or the usual places.");
        return;
    }
    for f in &found {
        let c = &f.client;
        println!("{}  [{}]", f.game_dir, f.source);
        println!(
            "    product {:?}  version {:?}  build {:?}  channel {:?}  edition {:?}",
            c.product.as_deref().unwrap_or("?"),
            c.version.as_deref().unwrap_or("?"),
            c.build.as_deref().unwrap_or("?"),
            c.channel,
            c.edition.as_deref().unwrap_or("not certain")
        );
        println!("    AddOns folder: {} ({})", f.addons, if f.addons_exists { "exists" } else { "does not exist yet" });
        if !c.note.is_empty() {
            println!("    note: {}", c.note);
        }
    }
}
