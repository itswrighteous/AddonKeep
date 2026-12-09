//! Saves or clears a source the same way the app does, minus the internet check. Used to test the page.
//!   sourcecli set <sources file> <profile> <folder> <kind> <value>   (prints the source as JSON, or the error)
//!   sourcecli clear <sources file> <profile> <folder>
use addon_core::source::{parse_input, Kind, Overrides};
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let fail = |m: &str| -> ! { eprintln!("{m}"); std::process::exit(1) };
    match a.first().map(|s| s.as_str()) {
        Some("set") if a.len() == 6 => {
            let kind = Kind::parse(&a[4]).unwrap_or_else(|| fail("Choose where the addon comes from."));
            let id = parse_input(kind, &a[5]).unwrap_or_else(|e| fail(&e));
            let path = Path::new(&a[1]);
            let (mut o, _) = Overrides::load(path);
            o.set(&a[2], &a[3], kind, id);
            o.save(path).unwrap_or_else(|e| fail(&e));
            let src = o.get(&a[2], &a[3]).unwrap();
            println!("{}", serde_json::json!({"source": src, "note": null}));
        }
        Some("clear") if a.len() == 4 => {
            let path = Path::new(&a[1]);
            let (mut o, _) = Overrides::load(path);
            o.clear(&a[2], &a[3]);
            o.save(path).unwrap_or_else(|e| fail(&e));
            println!("null");
        }
        _ => fail("usage: sourcecli set|clear ..."),
    }
}
