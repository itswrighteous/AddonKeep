//! Test helper: runs the real backup code from the command line and prints JSON.
//!   backupcli create  <addons> <root>
//!   backupcli list    <root>
//!   backupcli verify  <root> <id>
//!   backupcli restore <addons> <root> <id> <folder,folder,...>
use addon_core::backup;
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let out = match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["create", addons, root] => backup::create(Path::new(addons), Path::new(root)).map(|v| serde_json::to_string(&v).unwrap()),
        ["list", root] => Ok(serde_json::to_string(&backup::list(Path::new(root))).unwrap()),
        ["verify", root, id] => backup::verify(Path::new(root), id).map(|v| serde_json::to_string(&v).unwrap()),
        ["restore", addons, root, id, folders] => {
            let folders: Vec<String> = folders.split(',').map(String::from).collect();
            backup::restore(Path::new(addons), Path::new(root), id, &folders).map(|v| serde_json::to_string(&v).unwrap())
        }
        _ => Err("usage: see the top of this file".to_string()),
    };
    match out {
        Ok(json) => println!("{json}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
