//! Real check of one WoWInterface addon (reads one small public answer; with --download also fetches the file into a
//! temporary staging folder and inspects it, nothing in any AddOns folder is touched).
//! Usage: cargo run --release -p addon-core --example wowicheck -- <WoWInterface ID> [installed version] [--download]
use addon_core::net::Client;
use addon_core::{update, wowi};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(id) = args.first() else { return println!("give a WoWInterface ID, like 5086") };
    let installed = args.get(1).filter(|a| !a.starts_with("--")).cloned();
    let now = addon_core::packages::now_unix();
    let entry = match wowi::check_id(&Client::wowi(), wowi::API_BASE, id, &[], now) {
        Ok(e) => e,
        Err(e) => return println!("Failed: {e}"),
    };
    let info = update::info(&entry, installed.as_deref(), false);
    println!("status: {}", info.status);
    if let Some(r) = &entry.release {
        println!("latest: {} ({})", r.tag, r.published_at.clone().unwrap_or_default());
        println!("file: {:?}", r.zips.first().map(|z| (&z.name, &z.url)));
        println!("page: {}", r.url);
        if args.iter().any(|a| a == "--download") {
            let dir = std::env::temp_dir().join(format!("wowicheck-{}", std::process::id()));
            let (zip_name, url) = r.zips.first().map(|z| (z.name.clone(), z.url.clone())).unwrap();
            let dest = dir.join(&zip_name);
            match Client::wowi_files().download(&url, &dest, addon_core::stage::MAX_ZIP_BYTES, std::time::Duration::from_secs(300)) {
                Ok(n) => println!("downloaded {n} bytes into {}", dest.display()),
                Err(e) => println!("download failed: {e}"),
            }
            let addons = dir.join("AddOns");
            let _ = std::fs::create_dir_all(&addons);
            match addon_core::stage::stage_from(&dest, &dir.join("staging"), &addons, &[], "test", now, &addon_core::stage::Origin { kind: "wowinterface", name: Some(zip_name), url: r.url.clone(), slug: id.clone(), expected: None, warning: None }) {
                Ok(s) => println!("staged {} verdict {} folders {:?}", s.id, s.inspection.verdict, s.inspection.folders.iter().map(|f| f.name.clone()).collect::<Vec<_>>()),
                Err(e) => println!("staging failed: {e}"),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    } else {
        println!("{}", entry.note.unwrap_or_default());
    }
}
