//! Everything the window needs that isn't drawing: reading .toc files, turning the results
//! into data the page can show, and remembering the user's settings.
//!
//! Scanning never writes anything. Backups (`backup`) only read the AddOns folder and write
//! into the backup folder. The one operation that changes the AddOns folder is restoring a
//! backup, and it only replaces the addon folders it is told to. The settings file lives in
//! the app's own config folder.

pub mod backup;
pub mod browser;
pub mod catalogue;
pub mod cdp;
pub mod cfsearch;
pub mod charstate;
pub mod cfcheck;
pub mod curseforge;
pub mod import;
pub mod install;
pub mod detect;
pub mod discovery;
pub mod dto;
pub mod net;
pub mod openpath;
pub mod packages;
pub mod procs;
pub mod reset;
pub mod scan;
pub mod settings;
pub mod source;
pub mod stage;
pub mod toc;
pub mod update;
pub mod winwatch;
pub mod wowi;

#[cfg(test)]
pub(crate) mod testutil {
    use std::fs;
    use std::path::PathBuf;

    /// A throwaway folder under the system temp directory, removed on drop.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!(
                "addon-core-test-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        pub fn write(&self, rel: &str, contents: &str) {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    /// Write a real ZIP containing the given entry names (a trailing "/" makes a folder entry).
    pub fn make_zip(path: &std::path::Path, entries: &[&str]) {
        use std::io::Write;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zw = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for e in entries {
            if e.ends_with('/') {
                zw.add_directory(*e, opts).unwrap();
            } else {
                zw.start_file(*e, opts).unwrap();
                zw.write_all(b"x").unwrap();
            }
        }
        zw.finish().unwrap();
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
