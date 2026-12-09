//! Reads Settings as JSON on stdin and prints them after the app's own checks, or the error
//! sentence (exit code 1). Used to test the page against the real validation.

use addon_core::settings::{normalize, Settings};
use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let parsed: Settings = match serde_json::from_str(&input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("bad settings JSON: {e}");
            std::process::exit(1);
        }
    };
    let loaded = std::env::args().any(|a| a == "--loaded");
    match normalize(parsed) {
        Ok(clean) if loaded => println!(
            "{}",
            serde_json::json!({ "settings": clean, "warning": null, "games": addon_core::settings::catalog() })
        ),
        Ok(clean) => println!("{}", serde_json::to_string(&clean).unwrap()),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}
