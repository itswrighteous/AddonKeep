//! Lists the browsers AddonKeep finds on this PC, in the order Automatic tries them (read-only).
//!
//!   cargo run --release -p addon-core --example browsercheck
fn main() {
    let list = addon_core::browser::installed_browsers();
    if list.is_empty() {
        println!("No browser found. {}", addon_core::browser::NO_BROWSER);
    }
    for b in &list {
        println!("{:<16} {}  {}", b.name, if b.usable { "usable " } else { "NOT usable" }, b.path);
    }
    println!("Automatic tries: {:?}", addon_core::browser::browsers_to_try("").iter().map(|(_, n)| n.clone()).collect::<Vec<_>>());
}
