//! Inspects a staged CurseForge ZIP again with the current rules, against a real AddOns folder (read-only).
//!   cargo run --release -p addon-core --example inspectcheck -- <package.zip> <AddOns folder> <addon folder> <project id>
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("Usage: inspectcheck <zip> <AddOns> <folder> <project id>");
        std::process::exit(2);
    }
    let addons = std::path::Path::new(&a[1]);
    let installed: Vec<String> = std::fs::read_dir(addons).unwrap().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let i = addon_core::stage::inspect_for_project(std::path::Path::new(&a[0]), addons, &[], &installed, Some(&a[2]), &a[3]);
    println!("verdict {} | blockers {:?} | warnings {:?}", i.verdict, i.blockers, i.warnings);
}
