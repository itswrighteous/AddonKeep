# AddonKeep

A free Windows desktop app for managing World of Warcraft addons (Retail, Classic and Classic-era clients).

- Scans your AddOns folder and lists every addon with its version, author and source.
- Finds each addon's CurseForge or GitHub project, checks for updates and installs them.
- Every change is backed up first and can be undone; previous versions can be restored.
- Install from ZIP, uninstall with dependency checks, and enable or disable addons per character.

AddonKeep is a small, non-commercial project. It never hosts or re-uploads addon files: downloads come
straight from the addon's own page, and it always shows the author and links back to the project.

## Building

Needs Rust (stable) and Microsoft WebView2 (built into Windows 11).

```
cargo build --release --locked -p addon-scanner-gui
```

`Package.ps1` builds the release zip. Tests: `cargo test -p addon-core --locked`.

The UI uses the Object Sans font, which is not included in this repository. Without it the app falls back to
Segoe UI; to use it, place `ObjectSans-Regular.otf` and `ObjectSans-Heavy.otf` in `ui/fonts/`.

## Layout

- `core/` - all logic (scanning, sources, update checks, staging, install, backups, characters)
- `src-tauri/` - the Tauri 2 window and commands
- `ui/index.html` - the whole interface
- `docs/` - version history and test checklists

## Notes

World of Warcraft is a trademark of Blizzard Entertainment. AddonKeep is not made by or connected to Blizzard,
CurseForge or Overwolf. See NOTICE.txt for credits.
