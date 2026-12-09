> **Status (0.24.0):** everything in the table below has since been built, except the choices recorded as design decisions (Update all continues past failures; undo exists). The last gaps (incomplete-package refusal, automatic GitHub sources from the public index, source fallback, the window-flash watcher) went into 0.24.0. The table is kept as the original comparison.

# AddonKeep 1.0 vs this app (0.13.0): what is missing, for choosing what goes into 1.0

Source: AddonKeep's `README.md` (read: its overview, "The window", Install from ZIP, Uninstall, several ZIPs,
Enable/disable, list preferences, setup, game policy, Update all, Reset, GitHub sources) and its `CLAUDE.md`
(first 220 lines). NOT read: the rest of the README (per-version history, appearance, tests), the
`TEST-*.txt` checklists, `experiments\forever-client-probe\RESULTS-wowf.txt`, its settings file. Nothing of
AddonKeep was run or changed. Its data lives in `%APPDATA%\WoWAddonManager`; this app uses its own folder.

## A. Things AddonKeep does that this app does not (yet)

| # | AddonKeep feature | This app today | Size |
|---|---|---|---|
| 1 | **Install from ZIP** (file picker or drag-and-drop): inspect, plan (new / update / downgrade / reinstall / uncertain points), install. Several ZIPs queued as one plan. | Only ZIPs it downloaded itself can be installed. | Medium (inspect + install exist; needs picker, plan UI, drop) |
| 2 | **Uninstall** one addon, a whole package, or several (confirmation lists every folder; WTF/SavedVariables stay; transaction with backup) | None | Medium (reuses the install transaction) |
| 3 | **Multi-select** (Ctrl/Shift-click) with right-click: Check / Update / Uninstall for the selection | One row at a time; Update all is the only bulk | Medium (UI) |
| 4 | **Enable / disable per character** by editing only the state word in `WTF\Account\..\AddOns.txt`, with dependency handling, backups, journal | None | Large; writes WTF (its own rules had to be loosened for exactly this file) |
| 5 | **Install/update while WoW runs**, only for a verified client (reads `.build.info`, product + exact version), then a quiet "Reload required: type /reload" notice | Refuses whenever WoW is running | Medium; needs client-version reading; AddonKeep verified Forever 1.60.1 by hand |
| 6 | **GitHub releases as a source** with downloads (needs `release.json` naming your game; only the full-package ZIP) + source discovery + per-package **Update source** choice (Automatic / CurseForge only / GitHub only) | GitHub is checked only; GitHub addons cannot be updated | Medium-large |
| 7 | **Identity checks on a download**: the ZIP's `.toc` must name the project ID; every installed folder of a package must be in the ZIP ("incomplete package" = STOP); look-alike folders prove nothing | Only warns if the addon's own folder is missing; no project-ID check against the ZIP's `.toc` | Small-medium |
| 8 | **First-launch setup / game detection**: finds installs from Windows + Battle.net records and usual places (existence checks only), reads edition and client version from `.flavor.info` / `.build.info`, shows client version in the header; several installations per game; Locate installation | Manual Browse per game profile; no client version | Medium |
| 9 | **Columns**: Status, Game Version (interface per addon), Update Source; sort by any column; resized widths and sort remembered per installation; "No matching addons" + Clear search | Fixed columns, no sorting, no remembered widths | Small-medium |
| 10 | **More info window** with evidence per row, hover summary, Copy all, release page | Details strip only | Small |
| 11 | **Recover interrupted install** notice/menu; Clean up old backups and downloads (only of finished operations); Folders menu (backups, staging, reports); Save full report | Recovery is automatic at start; backups kept forever, never cleaned; staging only openable | Small |
| 12 | **Check for updates at startup** (setting, once per start) and "Fresh check of all addons (ignore saved results)" | Manual only (15-minute cache) | Small |
| 13 | **Reset app** (erases only its own data folder, refuses while busy), About | None | Small |
| 14 | **Get addons** button (opens CurseForge) | None | Tiny |
| 15 | **Update all stops at the first failure and installs nothing** until every package is prepared | Each addon is independent; failures do not stop the others | A design choice, see C |
| 16 | **Integrated title bar**, keyboard shortcuts (F5, Ctrl+F, Menu key), Escape behaviour | Standard title bar; fewer shortcuts | Small-medium |
| 17 | **Several-installs-at-once safety**: "queue, check everything, one plan, ask once" | Update all has one confirm, per-addon installs | see C |
| 18 | Packaging as one `.exe` with licences notice | `Build.bat` builds the exe; no notice file | Small |

## B. Things this app has that AddonKeep deliberately does not
- **Restore previous version** (AddonKeep removed undo on purpose in 0.8.6: "do not reintroduce unasked").
  This app has it because the 0.12.0 roadmap asked for it; backups are kept (AddonKeep deletes its
  temporary backups after a verified success).
- **Download to staging as its own, visible step** with a stored inspection verdict.

## C. Differences worth your decision
1. **How CurseForge's download is started.** AddonKeep's rule: "Only the page's own Download control is
   pressed; no made-up download addresses." This app (0.11.0) *builds* `/wow/addons/<slug>/download/<id>`
   from the project page name and file ID and navigates to it. It worked on the real site (one real
   download), and the address is the same one the site's own button uses, but it is not reading the button.
   Reading the Download link from the file's page (and checking it has that shape) would match
   AddonKeep's stricter rule. Recommended small fix.
2. **Update all**: AddonKeep prepares everything first and installs nothing if any package fails; this app
   installs each clean file as it goes and skips the rest of the problem ones. Which do you want?
3. **WoW running**: this app refuses (safest); AddonKeep allows it for one verified client. Allowing it
   needs the client-version check (#5) and your in-game `/reload` verification.
4. **Flash of the browser window**: AddonKeep's notes record the off-screen window flashing ~0.05 s in 1 of
   ~35 starts and has a window watcher to detect it. This app has no such check; the rule "never raised or
   focused" is therefore only assumed from design, not measured, on real starts.
5. **Importing your AddonKeep data** (sources you set, groups, installations) was not built. It would read
   `%APPDATA%\WoWAddonManager\settings.json`; I have not looked at that file.

## D. A suggested order, if you want one (you decide)
1. Small and safe first: the Download-control fix (C1), columns/sort/search polish (#9), Folders/cleanup of
   backups (#11), startup check (#12), Get addons (#14).
2. Daily-use gaps: Install from ZIP (#1), Uninstall (#2), multi-select (#3), project-ID/package checks (#7).
3. Larger: GitHub updates (#6), client detection (#8) then install-while-running (#5), enable/disable (#4).
