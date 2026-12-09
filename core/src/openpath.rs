//! Works out which folder "Open in Explorer" may show. Only the AddOns folder itself or one of
//! the addon folders directly inside it can be opened, never anything else.

use std::path::{Path, PathBuf};

pub fn resolve(addons: &Path, name: Option<&str>) -> Result<PathBuf, String> {
    if !addons.is_dir() {
        return Err("The AddOns folder doesn't exist.".to_string());
    }
    let name = match name {
        None => return Ok(addons.to_path_buf()),
        Some(n) if n.is_empty() => return Ok(addons.to_path_buf()),
        Some(n) => n,
    };
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("That isn't an addon folder name.".to_string());
    }
    let target = addons.join(name);
    if !target.is_dir() {
        return Err(format!("The folder \"{name}\" is no longer in the AddOns folder."));
    }
    let (real_root, real_target) = match (addons.canonicalize(), target.canonicalize()) {
        (Ok(a), Ok(b)) => (a, b),
        _ => return Err("Couldn't read that folder.".to_string()),
    };
    if !real_target.starts_with(&real_root) {
        return Err("That folder points outside the AddOns folder, so it won't be opened.".to_string());
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn opens_the_addons_folder_or_a_folder_inside_it() {
        let t = TempDir::new("openpath");
        std::fs::create_dir_all(t.0.as_path().join("Pawn")).unwrap();
        assert_eq!(resolve(t.0.as_path(), None).unwrap(), t.0.as_path());
        assert_eq!(resolve(t.0.as_path(), Some("")).unwrap(), t.0.as_path());
        assert_eq!(resolve(t.0.as_path(), Some("Pawn")).unwrap(), t.0.as_path().join("Pawn"));
    }

    #[test]
    fn refuses_anything_else() {
        let t = TempDir::new("openpath2");
        std::fs::create_dir_all(t.0.as_path().join("Pawn")).unwrap();
        std::fs::write(t.0.as_path().join("file.txt"), "x").unwrap();
        for bad in ["..", ".", "../x", "Pawn/Sub", "Pawn\\Sub", "C:\\Windows"] {
            assert!(resolve(t.0.as_path(), Some(bad)).is_err(), "{bad}");
        }
        assert!(resolve(t.0.as_path(), Some("Gone")).is_err());
        assert!(resolve(t.0.as_path(), Some("file.txt")).is_err());
        assert!(resolve(&t.0.as_path().join("nope"), None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_link_that_leaves_the_addons_folder() {
        let t = TempDir::new("openpath3");
        let outside = TempDir::new("openpath3-out");
        std::os::unix::fs::symlink(outside.0.as_path(), t.0.as_path().join("Sneaky")).unwrap();
        assert!(resolve(t.0.as_path(), Some("Sneaky")).is_err());
    }
}
