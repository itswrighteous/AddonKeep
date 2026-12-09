# AddonKeep 1.0.10 (window version)

A window that lists the addons in your WoW AddOns folder by reading each addon's `.toc`
file. It shows name, version, author, folder and which `.toc` file was read.

**Scanning is read-only.** It never writes to, downloads into or changes your AddOns folder.
New in 0.4.0: **Backups**, which copies your addon folders (making a backup only reads them)
and can put them back. **Restore is the only thing in this app that changes your AddOns
folder**, and only the addon folders you pick.

It is built with Tauri: the window is the HTML page in `ui/index.html`, and the Rust code
does the scanning. The scanning logic is the same as the console version (0.2.0), plus the
Wago ID.

## Run it

1. Unzip it, then open Git Bash (right-click inside the folder, **Open Git Bash here**).
2. Go into the app folder and run it:

```
cd src-tauri
cargo run
```

**The first build is slow.** It compiles a few hundred libraries, probably several minutes
once. Later runs start in seconds. The window should open by itself. A console window stays
open behind it in this mode, which is normal for a test build.

On first launch it scans the built-in folder:

```
D:\BattleNet\World of Warcraft\_forever_\Interface\AddOns
```

Use **Browse...** to pick a different one. It is remembered.

### Open it without typing anything

Double-click **`Build.bat`** (next to `Cargo.toml`). It builds the program and opens it. The
first build takes several minutes; after that it is quicker. Close AddonKeep before
building again, or Windows won't let the build replace it.

The program it makes is `target\release\addon-scanner-gui.exe`, with no console window. You can
double-click it directly later, or make a shortcut to it (right-click, Show more options, Send
to, Desktop). It has the page and fonts built in, so it can be copied anywhere. It is a
snapshot of this version: a newer version needs another `Build.bat` run. Settings, backups and
remembered groups are stored per user, not in the exe, so a new version keeps them.

## Game profiles (new in 0.6.0)

The row of game buttons under the title picks which game you are looking at: **Retail**,
**Forever**, a **Classic** menu (Classic Era, Burning Crusade, Wrath of the Lich King,
Cataclysm, Mists of Pandaria) and **+** to add your own.

- Each profile has its own AddOns folder, flavor order, game version and "allow beta" switch
  (the last two are stored now and used once update checking arrives). Scanning and backups
  always use the selected profile.
- A profile with no folder yet shows "Choose the AddOns folder for ..."; use **Browse...**.
  The app never guesses a folder from where the game is installed. Only Forever starts with
  your old folder.
- **+** asks for the game type, a name and the AddOns folder. The flavor order is filled in
  for that type and stays editable. Extra profiles can be removed in Settings; the built-in
  ones cannot.
- Default flavor orders (from the TOC format on warcraft.wiki.gg): Retail `Standard, Mainline`;
  Forever `Forever, Camelot, Mainline`; Classic Era `Vanilla, Classic`; Burning Crusade
  `TBC, Classic`; Wrath `Wrath, Classic`; Cataclysm `Cata, Classic`; Mists `Mists, Classic`.
  Your saved Forever flavors are kept as they were; add `Mainline` yourself if you want it.
- A backup remembers which folder it came from and can only be restored into that same folder.

## CurseForge update checks (new in 0.10.0)

**Updates** now also checks addons whose source is CurseForge. No API key is used. The app reads
CurseForge's public file pages through a browser (Brave, then Edge, then Chrome, or the program
chosen in Settings > *Browser for CurseForge*) that it starts with its **own separate profile**
(`browser-profile` in the app's settings folder). Your everyday browser profile is never opened,
read or changed.

- The browser window is created out of sight and is never raised, focused or restored by the app.
  Only your own click on **Open browser** (the blue strip under the toolbar) brings it up, and
  **Continue in background** hides it again.
- If CurseForge shows a browser check, the strip says so and the app waits (up to 4 minutes). It
  never clicks, solves or works around the check. Click **Open browser**, finish it yourself, and
  the run carries on. Click **Updates** again to stop; it ends at once, even while waiting.
- Each page must show the project ID you expect, or the result is rejected. The game version
  (if you set one) and the flavor decide which file counts; a file for another game version or
  flavor is never offered in its place. Beta needs *Allow beta addon releases*; alpha is hidden.
- When a run ends (finished, stopped or failed) the browser is closed and its processes are
  counted and verified gone. A line in `curseforge-browser-report.txt` (settings folder) records
  every step. If anything stayed running, the page tells you.
- Results are remembered and reused for an hour, like GitHub's.

**First safe test:** run `cargo run --release -p addon-core --example cfcheck -- 324944 forever 1.15.1`
(any project ID). It reads one project without the window and prints what it found.

## Faster checks (0.24.2)

CurseForge pages are read about twice as fast (about 3 seconds per addon instead of about 7 on the test machine): the app now
looks at a loading page four times a second instead of once per 0.8 s, and waits half a second between page loads instead of
one second (each of the two pages still paces itself). Saved results are reused for **an hour** instead of 15 minutes, so
pressing Scan now again is nearly free; **More > Fresh check of all addons** ignores them. Automatic GitHub sources became
an opt-in setting because they switched addons whose CurseForge release you preferred.

## The last AddonKeep gaps (0.24.0)

- **Incomplete packages are refused.** If a ZIP lacks an installed folder of the same CurseForge project (for example
  `Addon` is in the ZIP but `Addon_Options` is not), it is refused with the folder names instead of leaving mixed versions. If a
  part was removed on purpose, uninstall that folder first. (Before, this was only a warning.)
- **Automatic GitHub sources (a setting, off by default since 0.24.2: "Use GitHub automatically when it is a clear match").** For a CurseForge addon you did not pin, the app looks in the community's public GitHub addon
  index (`raw.githubusercontent.com/layday/github-wow-addon-catalogue`, one CSV, kept for a day in `github-index.csv`) for a
  repository that lists the **same CurseForge project ID**, publishes `release.json`, is the only repository claiming that
  project and is not contradicted by the .toc. It is used only when its releases really fit your game; then the addon
  is checked and updated from GitHub with no browser (the Source column says "found automatically"). If GitHub can't be used,
  or stops working, CurseForge is used as before, and a failed try is not repeated for a day. About 8 repositories are asked
  per ten minutes to stay under GitHub's request limit, so many addons switch over time. Pin an addon with Change source
  (or "Update from CurseForge instead") to opt out; "Use the .toc source" goes back to automatic. What was found is kept in
  `discovered.json`.
- **Window watcher.** A look-only watcher counts any moment the app's own browser window shows on a display or takes the
  focus without your "Open browser" click, and tells you if it happened during a run. Measured here on real Brave, with a
  throw-away profile: 1 sighting in 112 starts (about the 1 in 35 AddonKeep recorded), never the focus. Run it yourself:
  `cargo run --release -p addon-core --example flashcheck -- 30`.

## Details window, hover summary, divider (0.23.3)

The Details strip under the list is gone, which gives the list the room. Everything it held now lives in one **Details window**:
what you can do with that addon right now (Check again, Update now, Download to staging, Install, Restore previous version, Change
source, Enable / Disable, Uninstall) followed by everything known about it (the old More info). Open it with **Enter**, a
**double-click**, **Ctrl+I** or right-click > Details…; it stays open and follows the row you select, and Escape or Close
puts it away. Right-click > **Update now…** is new. Rest the pointer on a row for 0.6 s for a **hover summary** (version and
update, source, author, folder, a downloaded file waiting). A thin line now separates the header rows from the list. The footer's right side shows what the app is doing ("Checking 4/12 · Reading CurseForge, page 3" with an Open browser link, "Installing…") and otherwise when it last checked. A browser check, Heads up notices, the update confirmation and Reload required appear as cards in the bottom-right corner above the footer instead of pushing the list around. Buttons, menus, windows and cards now have small hover, press and appear animations. With
several rows or a package selected, use the right-click menu (it has the same actions as before). Older sections below
that say "the Details strip" or "More info" mean the Details window.

## Two CurseForge pages at once (0.23.2)

CurseForge is now read through **two pages**: a second browser of its own, with its own profile folder
(`browser-profile-2` next to `browser-profile`, also removed by Reset app), so two addons are checked or downloaded at
the same time. Each page still keeps its polite pause between loads, so CurseForge sees about twice the requests it did.
It starts a second browser, which takes some memory, and a second page starts with no browser-check clearance of its own.
If the second page can't work (it won't start, or its browser check never passes), it is switched off for that run and its
addon goes back to the first page; nothing fails because of it. A browser check on either page shows in the browser strip.
The second page only starts when there are two or more CurseForge addons to do. Stop and the closing of both browsers
work as before (both are closed and verified at the end of a run).

## Several things at once (0.23.1)

Scan now and Update all no longer go strictly one addon at a time. GitHub addons are checked and downloaded **4 at a time**;
CurseForge addons still go one page at a time through the app's own browser (opening several pages at once looks like a
bot to CurseForge and would risk the check being blocked) but run **alongside** the GitHub ones. Installs into the AddOns
folder always happen **one at a time**, each with its backup, while the next downloads are already coming in. One failure
still never stops the others, and the Scan button still stops the run. Saved check results are merged, so checks running
side by side never wipe out each other's results.

## About, Save report and packaging (0.23.0)

- **⋯ > About AddonKeep…** shows the version, what the program does and does not touch, and the folders it keeps its own
  data in (settings and journals, downloads, backups, the browser profile) with **Open settings folder**.
- **⋯ > Save report…** writes a plain-text list of the selected game's addons (version, latest known version, status, source, folder)
  to a file you choose. Nothing in your game folders is written.
- **Package.ps1** (run it with AddonKeep closed: `powershell -NoProfile -ExecutionPolicy Bypass -File Package.ps1`) builds the
  release program with `--locked` and puts it, README.txt, NOTICE.txt and SHA256SUMS.txt in `dist\AddonKeep-<version>\` plus a
  .zip of that folder. **NOTICE.txt** says this is a personal-use build: the Object Sans fonts and game icons are not cleared
  for giving to other people, and the dependency licences have not been audited.

## One button to refresh and check (0.22.2)

The separate **Updates** button is gone. **Scan now** re-reads the AddOns folder and then checks for updates (results younger
than 15 minutes are reused, so pressing it again is cheap; with internet access off in Settings it only scans). **Update all (N)**
is the one update action and appears only when something has an update. While a check or an update run is going, the Scan
button shows the progress ("Checking 3/12…", "Updating 2/5…") and **clicking it stops the run**. F5 and ⋯ > Scan now do the same.
Checking just one addon: right-click it > Check for updates; ignoring the saved results: ⋯ > Fresh check of all addons. Older
sections below that say "the Updates button" mean Scan now.

## A leaner header (0.22.1)

The header had about 17 controls across two rows and did not fit below full screen. Now: **row 1** is the app name, the game
buttons, Search, the ⋯ menu and Settings; **row 2** is one **folder chip** (the AddOns folder and the client version; click it
for Choose folder / Find installations / Open folder / Copy path), the Characters picker, and the three everyday actions
(Update all (N) when there is something to update, Updates, Scan now). Gone from the header: the **Browse**, **Backups** and **Install from ZIP** buttons (all three are in the ⋯
menu or the chip menu; dropping a ZIP on the window still works), the subtitle, the "AddOns folder" label and the "Flavor order" chip (it is in Settings).
Below 940 px the version tag hides, and below 900 px the title text and the last sentence of the footer hide.
All controls are 36 px high with 10 px gaps. Checked at 820 px (the minimum window width) and 1100 px (the default) on the mock page.

## Import from AddonKeep (new in 0.22.0)

**More > Import from AddonKeep…** reads AddonKeep's settings file (`%APPDATA%\WoWAddonManager\settings.json`) and shows a
preview. AddonKeep's file is **only read, never written, moved or deleted**; the app writes only its own files, and only
after you click **Import**.

- **Which installation:** the one in AddonKeep whose AddOns folder is this game's. If none matches (or this game has no folder
  yet) nothing is imported: nothing is matched by guessing.
- **Brought over (tick what you want):** the **sources you set yourself** (CurseForge project per addon folder, plus the page
  name AddonKeep saved with each, which saves the update check a page load); the **game version** and **beta releases**
  (only into a game where you have not set them); **Check for updates when the app starts**.
- **Never replaced:** a source you already set is kept (shown as "you already have exactly this" or "you already set …");
  only sources that are new can be ticked. A source of another kind than CurseForge is listed as not importable.
- **Not imported:** install history, ZIP origins, package records, providers, list widths: they describe how AddonKeep worked.

## Enable / disable addons per character (new in 0.21.0)

WoW keeps whether an addon is enabled **per character**, in `WTFAccount<account><realm><character>AddOns.txt`
(one line per addon folder: `Folder: enabled` or `Folder: disabled`).

- **Characters** (next to the search box): none, "All characters of <account>", or one character. Remembered per game.
  The list then says "· disabled", "· partly disabled" or "· state not known" beside a name; the details strip has a
  **Characters** line ("enabled for 5, disabled for 1, not listed for 1 of 7 characters") with **Enable…** / **Disable…**.
  Also on the right-click menu, for several selected rows, and for a whole package.
- **What is changed:** only the word `enabled` / `disabled` of a line that is already there. Every other byte of the
  file stays exactly as it was (names, order, other lines, Windows line endings). No new file, no new line, and nothing
  else in WTF (no SavedVariables, no Config.wtf) is ever read for this or written.
- **Dependencies:** disabling an addon also disables the installed addons that **require** it (their `.toc` lines
  `Dependencies` / `RequiredDeps`; optional ones don't count); enabling one also enables what it requires (and names
  what it requires but is not installed). The other folders of the same CurseForge project go with it. The
  confirmation names all of them and every character.
- **A character whose AddOns.txt does not list the addon is left alone** and named, because what the game does with an
  unlisted addon is not verified. (A character with no AddOns.txt yet can't be chosen.)
- **Safety:** the exact bytes of every file are backed up and read back first, the journal (`states.json`) records the
  change, each new file is written beside the old one and swapped in, then read back. If anything fails, every file already
  changed goes back. A file that something else (the game) changed after it was read is never overwritten. A change that
  stopped in the middle is put right at the next start. **More > Undo last enable / disable** puts the files back while they
  are still as the app left them.
- **While WoW runs: allowed, but NOT verified.** The game keeps its own copy and may write it back when you log out or
  /reload, which would undo the change. The confirmation and the Reload strip say so. `docs/TEST-0.21.0.txt` is a 10-minute
  in-game check; until then, the safe way is with the game closed.

## GitHub releases can be updated too (new in 0.20.0)

Addons whose source is GitHub now work like CurseForge ones: **Update now…**, **Download to staging**, **Install…**
and **Update all** (the count includes them). Plain https, no browser, no login.

- **Which file.** The release's own **`release.json`** (the addon packager writes one) says which ZIP is for which game.
  The app takes the file it lists for your **game version** (set it in Settings, three numbers like 1.60.1; "Use for…"
  in Find installations fills it from the client). A library-less ("nolib") build is never used; a game the file does not
  list means **nothing is downloaded**, with that sentence. If it names more than one file for your game, nothing is
  guessed. Checked against a real release (BigWigs v428.2): its release.json lists forever / interface 16001.
- **No release.json:** only a file the names settle is used, and the result carries a warning ("could not be checked
  that this file supports your game"), so **Update all leaves it for you**; you can still use **Install…** on it.
- **Safety.** Files come only from GitHub's own hosts (`github.com` and the file hosts it hands downloads to), over https,
  at most 3 redirects and only to those hosts, at most 200 MB, written under a temporary name and kept only if complete.
  Then the same inspection, backup, transaction and undo as every other install. The ZIP must contain the addon's folder
  (a warning otherwise), and a `.toc` naming another CurseForge project than the installed one is refused.
- **Update source.** An addon whose `.toc` names more than one source (for example GitHub and CurseForge) shows
  **Update from <the other> instead** in the details strip; **Use the .toc source** undoes your choice. Your choice is
  always honoured: there is no silent switch to the other source when one fails.
- **Not built:** AddonKeep's *discovery* of a GitHub repository for an addon from a public index (this app has no
  such index and only uses repositories the .toc names or you set); a per-package source choice (the choice is per addon folder).

## Install from ZIP (new in 0.19.0)

**Install from ZIP** (toolbar, or More) opens a file picker for one or several ZIPs; you can also **drop ZIP
files on the window** (a highlight says "Drop to inspect Name.zip", "Drop to inspect 3 files", why not, or
"Only .zip files can be installed"). Nothing in AddOns changes until you click Install.

1. **Inspect.** Each file is copied into the app's staging folder (your file is only read, never changed
   or deleted; the copy is checked against the original) and inspected exactly like a downloaded update:
   complete ZIP, no paths that leave their folder, no links, no encrypted entries, no program files, no
   ZIP bombs. The same file again is the same staged item.
2. **The plan**, one entry per file, folder by folder: **new install**, **update** (1.0 -> 2.0),
   **OLDER version** (a downgrade), **reinstall** (same version), or **version order unknown**. A ZIP from
   this PC has no verified online origin; the checks are about what the files say about themselves: a
   folder whose `.toc` names a different CurseForge project than the installed folder of that name is
   **refused**; installed folders of a project the ZIP carries part of but lacks are a warning (mixed versions).
3. **Points marked !** (a downgrade, a reinstall, an unknown version order) must be accepted with one
   tick before **Install** works. Refused files, a file given twice, and two files writing the same
   folder are marked "will not be installed" with the reason; nothing is chosen for you.
4. **Install** installs the ready files one after another, each as the usual transaction (backup first,
   journal, whole folders, checked afterwards, **Restore previous version** afterwards). One failing file
   does not stop the others; it is named with its error. Cancel or close leaves AddOns untouched and
   removes the staged copies. While the game runs, /reload applies (see below).

## Changing addons while WoW is running (new in 0.18.0)

Install, Update now / Update all, Install…, Restore previous version, Uninstall, Undo last uninstall and
Restore from a backup now work **while the game is running** (your decision; other managers do the same).
Then type **/reload** in the game.

- After a change, if a WoW program is running, a yellow **Reload required** strip names what changed
  ("Pretty 2.0.1 (updated); Alpha (removed)"). Later changes are added to it. It belongs to its own game
  (switching games shows that game's own), **Dismiss** clears it, and it goes by itself once no WoW
  program is running any more (checked every 15 seconds). The app can't see whether you reloaded, so it
  never says an addon is loaded.
- **What /reload picks up** was checked by hand on the Forever client 1.60.1 (in AddonKeep's tests): a new
  folder, replaced files and a removed folder each showed after /reload. Other clients and versions are
  not verified; if an added or removed addon does not show after /reload, restart the game.
- **Safety is unchanged.** Every change is still the same transaction (backup first, journal, whole folders,
  checked afterwards). A running game does not mean files are locked, but if Windows refuses to move a
  folder because something holds it open, the change stops and everything already moved goes back
  (tested with real Windows file locks). In Update all, that addon fails with its own error and the others
  carry on.
- Still decided by a running game: nothing. Enable / disable (0.21.0) is not built yet.

## Finding your installations, and the client's version (new in 0.17.0)

- **More > Find WoW installations…** (also a button when a game has no folder yet, or its folder can't be
  read) lists the WoW installations on this PC: from Windows' / Blizzard's installation records and a few
  usual places on each drive (`World of Warcraft`, `BattleNetWorld of Warcraft`, `Program Files`,
  `Program Files (x86)`, `Games`). Existence checks only: no drive is searched, nothing is written or run.
  Every `_something_` game folder in it is listed with its AddOns folder.
- **Nothing is used until you click it.** The app still never picks a folder by itself. **Use for …** saves that
  AddOns folder for a game and switches to it; if the game version is empty it is set to the client's
  version (three numbers, like 1.60.1), which the update checks judge releases against.
- **The edition is filled in only when the launcher names it for certain:** `.flavor.info` in the game folder
  holds the product, and only `wow` (Retail), `wow_classic_era` (Classic Era) and `wowf` (Forever) name an
  edition. A beta or PTR client, any other product, or a folder with no `.flavor.info` is **not guessed** (a
  `_classic_era_` folder name proves nothing): the button says "Use for <the game that is selected now>"
  and explains why. A BETA / PTR client is marked.
- **The client's version** (for example `1.60.1 · build 71037`) is shown next to the AddOns folder, read from
  `.build.info` (four-part version = version + build; a three-part one has no build). Not known -> hidden.
- **One AddOns folder belongs to one profile.** Saving a folder another profile already uses is refused
  (so sources, groups and results are never mixed up). An older settings file that already shares a folder
  does not block unrelated saves. Several installations of one game: add a custom profile (the **+** button).

## Uninstall, Undo uninstall, Delete and Clean up backups, Reset app (new in 0.16.0)

- **Uninstall…** (details strip, right-click, a package's right-click, or several selected rows). First a
  red confirmation strip says exactly what goes: every folder, the AddOns folder it is in, the other
  folders of the same CurseForge project (they go too), installed addons that **require** one of them
  (from their `.toc` `Dependencies` / `RequiredDeps` lines; optional ones don't count), and anything
  that cannot be removed (a link, a folder that is gone). Nothing happens until you click **Uninstall**.
- It is a transaction like an install: a verified **Before uninstall** backup first, then the journal,
  then each folder moved out whole; if one cannot be moved (Windows says it is in use) every folder
  already moved goes back. A crash in the middle is put right at the next start. WTF / SavedVariables
  are never touched. Allowed while WoW runs (0.18.0; then /reload).
- **More > Undo last uninstall…** puts the folders back from that backup (a folder of the same name that
  is there now is saved as a Safety copy first). The backup also shows in **Backups** and can be restored
  or deleted there.
- **Backups > Delete** (click twice) deletes one backup. **Backups > Clean up…** lists what can go,
  with sizes and the reason, and deletes it on one click: Safety copies, Before install / Before uninstall
  backups no longer needed for Restore previous version or Undo, and downloaded files that were installed
  or are older than 30 days. **Never offered:** your own backups (Back up now) and any backup an
  install or uninstall still needs to be undone or put right.
- **Settings > Start over > Reset app…** (click twice) erases this app's own settings, profiles, sources
  you set, cached results, install journal, downloaded files and its browser profile, then starts fresh.
  It removes those files **by name** only: backups and anything else in that folder are kept; addons,
  AddOns folders, WTF and your everyday browser are never touched. Refused while an install or uninstall
  needs putting right; the app's browser is closed (and verified) first.

## The list, rebuilt (new in 0.15.0)

- **Columns:** Addon, Version, Latest (the update status), Author, Folder, Source, and **Game version**
  (replacing "Read from", which is in the details). Game version is what the addon declares in its
  `## Interface` line: if the game version you set in Settings (three numbers, like 1.15.1) is among them
  it shows that version (with "+2" for the others); one number shows as "Interface 11508"; several, none
  yours, show "Multiple"; none shows "unknown". The numbers are never turned into a version by guessing.
- **Sorting:** click a heading: ascending, descending, then the folder order again. Versions sort as
  numbers (3.10 comes after 3.9). An addon with no value for the column always goes last. A package sorts
  at the place of its first folder.
- **Resizing:** drag the edge of a heading. The sort and the widths are remembered for each game, in this
  window's own storage. **More > Restore default columns and sorting** puts them back.
- **Selecting several:** Ctrl-click adds or removes a row, Shift-click selects a range, Shift+Arrow grows
  it, Ctrl+A selects every addon row, Escape clears (first it empties the search box if you are in it).
  With several selected the details strip offers **Check for updates**, **Update N…** (those with an
  update; the usual confirmation lists them), **Copy names** and **Clear selection**. Right-click inside
  the selection gives the same menu, headed "N selected"; right-click outside it selects just that row.
- **Details…** (Enter, double-click, right-click, Ctrl+I): one window, kept to the side so the list stays
  usable, with everything known about the addon: interface numbers and what they mean for your game, the
  .toc read and the ones not read, source and where it was found, IDs, update status, notes, the staged
  file and the last install. **Copy all** copies it as text.
- **Search:** nothing matching says "No matching addons" with a **Clear search** button.
- **Keys:** F5 scans, Ctrl+F jumps to the search box, Ctrl+I Details, Enter on a row opens it.
- A package row's cells now line up with the headings (they were shifted one column before).

## Safer downloads, Get addons, Fresh check, check on start (new in 0.14.0)

- **The page's own Download link.** The download no longer builds an address from the project and
  file numbers. The file's page is read, and only the Download link that page itself shows for that
  exact file is opened (and only if it points to CurseForge). No link on the page means nothing is
  downloaded, with a plain sentence. On the real site the link is `/wow/addons/<name>/download/<id>`,
  the same file as before (identical checksum).
- **Is it really that project's file?** A folder whose `.toc` names a *different* CurseForge project
  (`X-Curse-Project-ID`) makes the file refused, both when it is staged and again right before it is
  installed. Installed folders of the same project that the ZIP does not contain give a warning
  (they would stay at the old version next to the new ones); such a file is not installed by Update
  all, but you can still use **Install…** on it yourself. A `.toc` with no project ID is not held
  against the file: the page it came from was already checked.
- **More > Fresh check of all addons** ignores the saved results (the saved-result reuse, an hour).
- **More > Get addons (CurseForge)…** opens CurseForge's WoW addon list in your normal browser.
- **Settings > Check for updates when the app starts** (off by default): once per start, after the
  first scan, exactly what Scan now does. Nothing is downloaded or installed by it.

## Update now and Update all (new in 0.13.0)

For CurseForge addons whose **Latest** column says *Update*: **Update now…** in the details strip
updates the selected addon, and **Update all (N)** in the toolbar updates every one. Either shows
what will change ("Pretty 1.0.0 → 2.0.1, Gadget 3.1 → 3.2") and waits for your click.

It simply chains the earlier steps, one addon at a time, with nothing new underneath:
download to staging, inspect, back up, install (see the sections below). Differences:

- WoW is checked first; if it is running, nothing is downloaded.
- **Only a clean file is installed automatically** (inspection says "looks fine"). A file with
  warnings or a refusal is left in staging, named in the notice, and you can look at it and use
  **Install…** yourself if it has warnings.
- After each install the list is re-read, so an addon already brought up to date by an earlier one
  in the same run is skipped.
- If one addon fails (the folder is in use, a network problem) the others carry on; a browser
  problem, a browser check that never clears, or WoW starting stops the run. Click **Updates**
  (it shows "Updating 2/5…") to stop between addons.
- Every install has its own Before install backup and its own **Restore previous version**.
- GitHub addons are not updated this way yet (only checked); that needs a download path of its own.

## Install and Restore previous version (new in 0.12.0)

A staged file that was not refused gets an **Install…** button. It first shows exactly what will
happen ("Replaces "X" (backed up first) and adds "Y". Other folders are not touched."), and only
**Install now** does it. Since 0.18.0 the game may be running (then /reload).

1. The staged ZIP must still match the checksum taken when it was downloaded, and it is
   inspected again; a refused or changed file is never installed.
2. It is unpacked into a work folder next to AddOns (`.addon-scanner-install`), with every path
   checked again and every byte counted. Loose files outside a folder are ignored.
3. The folders it replaces are backed up first. That backup shows in **Backups** as
   **Before install** and is verified like any other.
4. The journal (`installs.json` in the settings folder) records what is about to happen.
5. Each folder is swapped in whole. If any step fails, every folder already swapped is put back.
6. What is now live is checked against the checksums taken while unpacking.

If the app is closed or crashes in the middle, the next start puts the previous folders back and
says so. Only folders that are in the ZIP are ever touched; an old folder the new version no longer
has stays where it is.

**Restore previous version…** (on the addon's **Installed** line) undoes the newest install of that
addon: the replaced folders come back from the Before install backup (what is there now is saved as
a Safety copy first), and folders the install added are removed only if they are unchanged since (and
are backed up first too). If a later install changed the same folders, undo that one first.

## Download to staging (new in 0.11.0)

When the details strip shows a CurseForge update, **Download to staging** fetches that release's
ZIP and inspects it. **Nothing is installed**: the ZIP is not unpacked and your AddOns folder is
only read (to see which folders you already have). Installing comes in 0.12.0.

- **Where.** `staging` in the app's own data folder, one folder per file
  (`curseforge-<project>-<file>`) holding `package.zip` and a small note (`staged.json`). **Open
  staging folder** shows it; **Discard** removes that one file. Nothing is deleted automatically.
- **How.** The same separate browser profile as the update checks. The file's own page must show
  the project ID and file ID you expect before its Download address is opened. The browser may only
  fetch from CurseForge's own file hosts (`curseforge.com`, `forgecdn.net`) over https, up to 200 MB.
  A different host, a bigger file, or a Download button that starts nothing stops with a plain
  sentence. The browser names the downloaded file itself; no name from the web is used. If a
  browser check appears, the same rules as for update checks apply (nothing is clicked for you).
- **Inspecting** reads the ZIP's list and the small `.toc` files in it. It **refuses** (the file
  is kept so you can see why, but it will never be installed): paths that leave their folder
  (`..`, absolute, drive letters, backslashes), Windows device names, links, password-protected
  entries, names that differ only by upper/lower case, program files (`.exe`, `.dll`, scripts and
  the like) and absurd sizes. **Warnings** (still allowed): a folder with no `.toc`, loose files
  outside any folder, an archive inside the archive, or no folder with the name you have installed.
  The details show each folder with the title, version and Interface from its `.toc`.
- A file already staged is inspected again instead of being downloaded a second time.

## GitHub update checks (new in 0.9.0)

The **Updates** button (next to Scan now) asks GitHub about every addon whose source is GitHub,
one after another, with a live "Checking 3/12" count; click it again to stop. The new **Latest**
column shows the result: *Update · v13.0.0*, *Up to date*, *Ahead* (yours is newer than the
latest release), *Differs* (the two can't be compared as version numbers), *No release*, or
*not checked*. Addons from WoWInterface and Wago show a dash until their checks arrive. Nothing is downloaded or changed; this only reads GitHub's release list.

The rules:
- **Channel.** Stable releases only, unless **Allow beta addon releases** is on for that game in
  Settings. A release counts as beta when GitHub marks it pre-release or its tag/name has
  "alpha" or "beta" in it. Drafts are never shown. Only the newest release in your channel is looked at.
- **Comparing.** Dotted numbers compare as numbers (`v1.2.10` is newer than `1.2.9`; a game name
  on the end like `12.9.0-Forever` is ignored). Anything else that differs, such as commit hashes
  or `1.0.0-beta` against `1.0.0`, is shown as *Differs*, never guessed as newer.
- **Which file.** The details strip names the ZIP that looks right from its file name and your
  flavor order, or says it can't tell. The real answer comes from the ZIP's own .toc when
  downloading arrives, so treat this as a hint.
- **Remembered.** Each result is saved with its time (`updates.json` in the app's settings
  folder) and shown after a rescan or restart. A result younger than an hour is reused
  instead of asking GitHub again; **Check again** (details) or right-click > **Check for
  updates** always asks. Changing the addon's source, the beta switch or the flavor order
  makes an older result stop applying.
- **Limits.** If GitHub's request limit (60 an hour without a login) is used up, the app says
  how many minutes until it resets and stops. If you're offline it stops at the first failure
  instead of waiting for each addon. **Release page** opens the release in your browser.

## Sources and the first online feature (new in 0.8.0)

Each addon now has a **Source** column: where it comes from, read from its `.toc` file.
It looks at `X-Curse-Project-ID`, `X-WoWI-ID`, `X-Wago-ID`, and at GitHub addresses in
`X-Github`, `X-Source`, `X-Repository`, `X-Repo`, `X-Website` and `X-Homepage` (only when the
address really is a github.com repository). If several are found, the order is CurseForge,
GitHub, WoWInterface, Wago (most addons are on CurseForge). Each source has its own badge
colour: CurseForge orange, GitHub purple, WoWInterface teal, Wago pink; the name is always
written on the badge, and a yellow dot means you set it yourself. Nothing is guessed from the folder name; no source shows
`unknown`.

- The details strip shows the source, **Open page** (your default browser) and **Change...**.
  Right-click an addon for **Open ... page** and **Change source...** too.
- **Change source** lets you set GitHub (`owner/repo` or the address), CurseForge (project ID),
  WoWInterface (ID or address) or Wago (ID). Your choice is marked with a yellow dot, is kept
  per game, and can be removed with **Use the .toc source**. It is stored in `sources.json` in
  the app's settings folder, never in your AddOns folder.
- **Going online.** Scanning never goes online and nothing goes online by itself. The only online
  action so far: saving a GitHub source asks `api.github.com` whether that repository exists.
  "No such repository" stops the save. If you're offline, it saves anyway and says it couldn't
  check. The network code can only contact the GitHub hosts over https, follows at most 3
  redirects (only to those hosts), has a 12-second limit and a 2 MB size limit. **Settings >
  Allow going online when I ask** turns it off (the save then skips the check).
- Only the four page types above can be opened from the app, built from the saved ID, never from
  arbitrary text.

## More menu and right-click menu (new in 0.7.0)

- The **... button** next to Settings opens the More menu: Scan now, Open AddOns folder, Copy
  list of addons (one "name version" per line), Backups, Settings, and the app version.
- **Right-click a row** (or press the Menu key / Shift+F10 on it): for an addon, Copy name,
  Copy version, Copy folder name, Open this folder, Show details; for a package, Open or
  Close package, Copy package name, Copy its folder names.
- **Open folder** only ever shows the selected game's AddOns folder or an addon folder directly
  inside it, in Explorer. Nothing is changed.
- Light mode has been dropped from the plans.

## Using it

- **Scan now** reads the folder again.
- **Search** filters by addon name or folder name.
- **Click a row** (or use the Up and Down arrow keys) to open the details strip: the
  `.toc` file that was read, Interface numbers, CurseForge, WoWInterface and Wago IDs.
  **Show** lists the `.toc` files that were present but not read.
- **Settings (gear)** sets the flavor order. For each addon, the first flavor that has a
  `.toc` file is read (`Name_Flavor.toc` or `Name-Flavor.toc`), then the plain `Name.toc`.
  The default is `Forever, Camelot`. This is a setting; the folder name is never used to
  guess the game.
- Hover cut-off text (long authors, folders, paths) or the gear for about 0.6 s to see a tooltip.
- Anything missing shows as `unknown`. Nothing is guessed.

### Packages (grouping folders that belong together)

Some addons install several folders (Questie, QuestieDB, QuestieTrace). To group them, set
**Addon ZIPs folder** in Settings to a folder holding the ZIPs you installed from. On every
scan the app reads each ZIP's list of top-level folders (only the list: it never unpacks,
installs or changes anything) and groups the installed folders that a ZIP lists together.
Addons the app installed or updated itself group without this setting: its install journal
(`installs.json`) lists every folder each ZIP held.

- A group is one row, `Name (3)`, that opens to show its folders. Click it, or use Right /
  Left / Enter on the keyboard. The version shows when every folder has the same one,
  otherwise **Mixed versions**; the author likewise (**Several authors**).
- Membership comes only from the ZIP. Folder names, prefixes and dependencies are never used
  to guess. A similar-looking folder that no ZIP lists stays on its own row.
- Two ZIPs of the same addon (for example two versions) count as one package when one's folder
  list is contained in the other's.
- A folder listed by two different packages (a shared library) can't be assigned to either, so
  it stays on its own row and the app says so. The exception is a ZIP that is gone or an older
  install: the ZIP still in the folder, or the newer install, takes the folders they share (a
  module that was renamed or dropped since doesn't ungroup the addon).
- Only ZIPs directly in that folder are read, not subfolders. ZIPs that can't be read are
  named in the notice; the others still work.
- What was learned is remembered in `packages.json` in the app's config folder, so a group
  stays after its ZIP is deleted or moved out of the folder (for example after you clear
  Downloads), as long as one scan read the ZIP while it was there. A ZIP that is still there is
  read again on every scan. If the whole folder is missing, the notice says remembered groups
  are used.
- Leave the setting empty and only the app's own installs are grouped.
- The package row only reflects what is in the ZIPs. If an addon's ZIP lists just one folder
  (even though you have several folders that go with it), nothing is grouped.

### Backups

- **Backups** opens the backup panel. **Back up now** copies every addon folder into a new
  folder, `backup-YYYYMMDD-HHMMSS` (the time in the name is UTC; the list shows your local
  time). Each is a plain folder you can open: `manifest.json` plus an `AddOns` folder of exact
  copies. The manifest has a SHA-256 checksum for every file. The copy is read back and checked
  before it appears in the list.
- **Verify** re-reads every file in a backup and compares it with its checksums: it finds
  changed, missing and unexpected files.
- **Restore...** lets you tick which addon folders to put back. Before anything changes:
  the backup is verified (a damaged backup is refused), and the current versions of the
  folders being replaced are saved as a **Safety copy** (it shows in the list, so a restore
  can itself be undone). Each folder is then swapped in whole and re-checked, and if any step
  fails everything is put back. Folders you don't tick, and folders that aren't in the backup,
  are never touched. A restored folder becomes exactly the backed-up copy, so files added to
  it since are removed from that folder (they are in the Safety copy). Since 0.18.0 restoring
  works while WoW runs (then /reload); a folder the game holds open stops it with everything put back.
- Symbolic links are never followed or copied; they are listed as skipped.
- Backups go in the **Backup folder** from Settings, or the app's own data folder if that is
  blank. It can't be inside your AddOns folder. Putting it on another drive is better. Backups
  are never deleted by the app on its own: only **Delete** or **Clean up…** (0.16.0) remove one, after
  you confirm.
- Only the AddOns folder is backed up, not `WTF` (your settings and saved variables).

## Needs on your PC

- Rust (you have it) and the C++ build tools Rust already needed.
- **WebView2**, which Tauri uses to show the window. Windows 11 includes it.

## Tested so far

Tested on Linux, not on Windows:

- The Rust code: automated tests, including 13 for profile settings, 13 for grouping from ZIPs and 16 for backups.
  The backup tests cover: checksums (against the known
  SHA-256 of "abc"), verify catching changed / missing / extra files (including a same-size
  change), restore putting back exactly the backed-up state, the safety copy, refusing damaged
  backups and bad requests, folders never named staying untouched, and the put-everything-back
  path after a failed final check.
- The page: the scanner checks, the animation and tooltip checks, 37 checks of the Backups
  panel running against the real Rust backup code, 42 checks of package grouping running
  against real ZIP files and the real Rust grouping code, 24 checks of the game profiles
  (selector, Classic menu, adding a profile, the no-folder state, restart), and 26 checks of
  the More and right-click menus (copying, keyboard, staying on screen), and 31 checks of sources (the column, details, Change
  source, saving, resetting, the internet switch) against the real Rust code, and 34 checks of the update checks (statuses, details, cancel, offline,
  rate limit, internet off) using the real Rust update logic on saved GitHub answers.

Tested on Windows 11 with Brave (0.11.0): the release build; `cfcheck` against the real CurseForge
(read, off-screen window, all processes verified gone); all unit tests; the browser tests against
the fake site in both headless and off-screen modes, including the downloads (refused host, wrong
project, too big, nothing starts, staging twice). The staging page was looked at with made-up data.

One real download was made on Windows: "What's Training?" 11.4.9 from CurseForge (381 KB,
`cargo run --release -p addon-core --example stagecheck -- 324944 forever 1.15.1`, which uses a
throwaway AddOns folder and writes `stagecheck-staging`, `stagecheck-report.txt`). It downloaded,
the `.toc` was read (version 11.4.9), and the browser was closed and verified. That test found
a real bug (compressed ZIPs were not readable), fixed in this version.

0.22.0 on Windows: unit tests (only importable things planned, existing choices kept, nothing matched by guessing, a bad or
missing file imports nothing, apply writes only this app's data and only what was ticked, AddonKeep's file unchanged
byte for byte). `cargo run --release -p addon-core --example importcheck` against YOUR real AddonKeep file (read-only,
nothing written): installation matched, 4 CurseForge sources (all new), game version 1.60.1, check-on-start; the rest listed
as not imported. The panel was checked on the mock page. NOT done: a real import into your real app data.

0.21.0 on Windows: unit tests (only the word changes, characters and counts, dependencies / same project / unlisted
characters, backup + write + undo, a failure puts every file back, a file the game changed is never overwritten, a crash is
put right). With the format of YOUR real files, without changing them
(`cargo run --release -p addon-core --example statecheck -- "<your AddOns folder>"`, copies only the .toc files and the
AddOns.txt files into a throwaway folder): 7 characters, Leatrix_Plus disabled for the 5 that listed it as enabled, 1 left
alone (not listed), only that word changed in each file, undone byte for byte; your real AddOns.txt files had identical
checksums before and after. The page was checked on the mock page. NOT checked: the game reading a changed file (closed or
running) - see docs/TEST-0.21.0.txt.

0.20.0 on Windows: unit tests with a local server standing in for GitHub: a release found, `release.json` chosen by
interface (never nolib, nothing when the game is not listed, an error when two files match), a download through a
redirect, the file staged and inspected, a release without release.json (warning), a file on another host refused with
nothing kept; download tests (whole or not at all, too big declared and undeclared, redirect to another host blocked,
http and unknown hosts blocked). Against the REAL GitHub (read-only, one public API request, via
`cargo run --release -p addon-core --example ghcheck -- BigWigsMods/BigWigs 1.60.1`): the release, its ZIP address and
its release.json were read; the real release.json is kept as a test fixture. Then the whole update for real, in a
throwaway AddOns folder (`... --example ghcheck -- BigWigsMods/BigWigs 1.60.1 --download BigWigs`): release.json chose
BigWigs-v428.2.zip for interface 16001, it was downloaded from github.com through GitHub's file host (4.7 MB, 1.0 s),
inspected (12 folders, 413 files, ok), installed over a fake old BigWigs in 0.8 s (1 replaced, 11 added) and undone
byte for byte. The page was checked on the mock page only; NOT checked: the real window.

0.19.0 on Windows: unit tests for staging a local ZIP (original untouched, same file reused, plan kinds, downgrade /
reinstall / unknown, identity conflict refused, non-zip / folder / missing / fake zip) and install + undo. The REAL
downloaded ZIP (What's Training? 11.4.9, 149 files, Deflate-compressed) was installed as a local file into a throwaway
folder and undone byte for byte (`cargo run --release -p addon-core --example zipcheck -- <zip>`). The picker button,
the plan window, the tick, the queue and the drop highlight were checked on the mock page (the drop events were
fired by hand). NOT checked: the real file picker, a real drag from Explorer onto the real window (Tauri's own
drag-drop events), a ZIP with several unrelated addons.

0.18.0: the refusals in the app's commands were removed and the Reload required strip added. Checked on the mock page
with a "running" game: Update all of three addons and an uninstall each landed in the strip, the confirmations say
"If WoW is running, type /reload afterwards", and the strip cleared itself after the game was reported closed. The
behaviour when Windows refuses a folder the game holds open is the 0.16.0 file-lock test (still passing). NOT
checked: a real running WoW client with this app (in-game /reload is your test).

0.17.0 on Windows: unit tests for the launcher files (product, version/build, beta/PTR, "never guess"), a made-up WoW
folder with four game folders, the shape check for an AddOns folder, and the one-folder-one-profile rule.
`cargo run --release -p addon-core --example findcheck` was run for real on this PC (read-only): it found
D:BattleNetWorld of Warcraft with `_forever_` (product wowf, 1.60.1, build 71037 -> Forever) and a
`_classic_beta_` folder with no readable .flavor.info (edition not certain). The registry route found
nothing here (the usual-places route found both). The panel and the header tag were checked on the mock page.
NOT checked: the real window; a Retail / Classic install; the registry route on a PC that has the records.

0.16.0 on Windows: unit tests for the uninstall plan (same-project folders, dependents, refusals), uninstall
+ undo byte for byte, a failure and a crash in the middle (everything put back), Clean up (only what is
offered, never your own backups or ones still needed), Delete (only real backups), Reset (only the app's
own files, backups kept, refused while something is unfinished), and **real Windows file locks**: a file
held open with no sharing makes the backup step refuse before anything moves; a file held open for reading
(as a running game does) makes Windows refuse the folder move, and the uninstall / install puts everything
back and works once the file is let go. The screens were checked on the mock page. NOT checked: the real
window, your real AddOns folder.

0.15.0: a page-only change (no Rust code). Checked with made-up data on a mock page, in screenshots: new columns,
sorting both ways, Shift-click ranges, the right-click menu for several rows, More info, the empty search, and
resizing (stored and re-applied). NOT checked: in the real window, with your real list, with real mouse
wheel and drag on your display scaling, or Ctrl+Click while Brave's window is up.

0.14.0 on Windows: the real "What's Training?" file was downloaded again through the page's own link (checksum
identical to the first time); unit tests for the link choice, the project checks and the new settings; browser
tests for a page with no Download link. The menu entries and the setting were looked at with made-up data, not in
the real window; Get addons has not been clicked here.

Install (0.12.0) on Windows: the real "What's Training?" ZIP was installed into a throwaway AddOns
folder on NTFS and undone, and the folder came back byte-for-byte
(`cargo run --release -p addon-core --example installcheck -- stagecheck-staging curseforge-324944-9700946`).
The unit tests cover a failure at each step, a crash in the middle followed by recovery, refused,
changed and wrong-game files, a leftover work folder, and undo rules. The Install / Restore
previous version buttons were looked at with made-up data, not in the real window.

Not tested yet (0.12.0): installing into your real AddOns folder; Windows file locks from a
running WoW or antivirus during the swap (they should fail cleanly and put everything back, as
the simulated failures do).

Not tested yet, because I can't run Windows here (0.11.0 additions): downloads of other addons
(big ones, ones behind a browser check); the staging section inside the real window.

Not tested yet, because I can't run Windows here:

- Backup, verify and restore on your real AddOns folder (Windows paths such as `D:\...`,
  Windows file locking, antivirus scanning new files, how long it takes on a big folder).
- The check that WoW is running (it asks Windows with `tasklist`).
- Folder swapping while a program holds files open: it should fail cleanly and put everything
  back, but that is only tested here by simulating a failed check, not by real file locks.
- Grouping with your real ZIPs and AddOns folder (what your ZIPs actually list decides the
  result), and the Browse dialog for the ZIP folder.
- The real GitHub update check on your PC, including its one-hour reuse, the rate-limit message
  (GitHub's real limit headers were only tested against a local test server), and how long a full
  check of your addons takes.
- Everything online: the real GitHub check (this workspace can't reach GitHub, so it was only
  tested against a local test server), including how it behaves with your internet and any
  firewall; opening source pages in your browser; whether the CurseForge, WoWInterface and Wago
  address formats open the right page (the Wago one is the least certain).
- Open folder in Explorer, and Copy to the clipboard, inside the real Windows window.
- Game profiles on Windows: the Browse dialog for a profile folder, and migrating your old
  saved settings into the Forever profile.
- The Browse dialog and saved settings across restarts, the look on your display scaling.

## Font

The whole window (including versions, folders and the path) uses Object Sans (Regular and Heavy), bundled in `ui/fonts/`. The font files are
copyrighted by their author ("All rights reserved"); they are included for your personal use
only. Check the license before sharing the app with anyone else.

## Folders

- `core/`: the scanning and settings code (plain Rust, with the tests)
- `src-tauri/`: the Tauri program and window settings
- `ui/index.html`: the window itself (HTML, CSS and a little JavaScript)

## 1.0.0: the program, its folder and how fixes are shipped

The program is **AddonKeep.exe**. The real copy lives in **C:\Tools\AddonKeep** (the exe, README.txt, NOTICE.txt, SHA256SUMS.txt
and a `previous` folder with the last three exes). Its data stays in `%APPDATA%\local.addon-scanner` (an internal name kept on
purpose, so settings, sources, the install journal and backups never move). To ship a fix: change the code, test, then run

    powershell -NoProfile -ExecutionPolicy Bypass -File Package.ps1 -Deploy

which builds with `--locked`, closes AddonKeep if it runs from this project's or the deploy folder (never any other program,
including the old Python AddonKeep), moves the exe it replaces into `previous\`, copies the new one in and starts it. Rolling
back is copying a file from `previous\` over AddonKeep.exe with AddonKeep closed. The page is built into the exe, so every fix is a
rebuild (about 1.5 minutes). `dist\` keeps the three newest builds. The checklist that was done for 1.0 is `docs\TEST-1.0.txt`.

## Small fixes (0.24.3)

**Enter** now opens Details for the selected row wherever the focus is (before it only worked while the list itself had the
focus, which it loses whenever the list is redrawn). **Update all** stays in the header when nothing needs updating, faded and
disabled, so the row doesn't change shape.

## No "are you sure" (1.0.1)

What you click happens at once: **Update now**, **Update all**, **Install** (a clean downloaded file), **Restore previous version**,
**Enable / Disable**, **Undo** and a plain **Uninstall** no longer show a confirmation first. They are still safe: every change is
backed up first and has an Undo (Restore previous version, More > Undo last uninstall, More > Undo last enable / disable).
Still asked: an uninstall that would remove more than you picked (the rest of a package) or leave other addons without a
dependency, installing a file that has warnings, Reset app, and deleting backups, because those can't be taken back.

## If a browser won't start (1.0.2)

When the browser for CurseForge won't start, the app now tries the next one it finds (the one you chose in Settings first,
then Brave, Edge and Chrome) instead of failing. Only if none starts does it stop, and then only the CurseForge part: GitHub
addons are still checked and updated, and the message names every browser it tried and what to do (pick another browser in
Settings > Browser for CurseForge, or install Brave or Chrome; on a work or school PC a policy may block the connection).
Tested here with a fake browser that exits at once: it was skipped and Brave was used.

## Choosing the browser (1.0.3)

Settings > **Browser for CurseForge** is now a list of the browsers found on this PC: **Automatic** (the default), then each
one found (Brave, Chrome, Vivaldi, Opera, Opera GX, Edge), and **Other…** for any other Chromium-based browser's program file.
Automatic now tries Edge last, because Edge comes with Windows and is often never used. Firefox is shown but can't be picked:
AddonKeep controls the browser in a way only Chromium-based browsers support. When no usable browser is found, or only the
built-in Edge and it won't start, the message says plainly to install Chrome or Brave (it runs hidden with its own profile;
you don't have to use it yourself). Opera, Opera GX and Vivaldi are found and offered but were not tested here.

## Finding CurseForge projects automatically (1.0.6)

Many addons don't name their CurseForge project in their .toc, so they used to show "unknown" until you set the source by
hand. AddonKeep now looks them up in the community's public addon catalogue (one file from raw.githubusercontent.com,
fetched at most once a day when you press Scan now with internet access allowed; scanning itself stays offline). When exactly
one CurseForge project for your game installs that folder, or exactly one whose folders are all installed here, it is used
automatically and the Source column says "found automatically". When several projects could be it, nothing is guessed:
Change source lists them and one click picks it. A source you set yourself always wins, and every download is still checked.
Checked on a real AddOns folder: 11 of 14 addons without a CurseForge ID were found, all matching what had been set by hand.

## The last unknown sources, and changing many at once (1.0.7)

- **Search on CurseForge by name.** An addon whose .toc names no CurseForge project and that the catalogue doesn't list
  (or lists more than once) is looked up on CurseForge's own search page during Scan now, in the app's hidden browser.
  A result is used only when its name is the addon's own name (CurseForge often adds "Forever"; a part in brackets is
  ignored) and it is by the addon's author, and only one result is like that. Each addon is searched once; a miss is tried
  again after a week. Right-click > **Find on CurseForge** searches again on request. When the catalogue lists several
  projects for a folder, the one named like the addon is now chosen.
- **Change many sources at once.** Select several rows (Ctrl/Shift-click, or Ctrl+A for all), right-click:
  **Use CurseForge for these**, **Use GitHub for these**, **Find on CurseForge** and **Back to default for these**.
- **The "browser window was visible" notice** now needs a real piece of the window (at least 120 x 120 px) on a monitor.
  The one you saw was a 30 px strip at the edge of your top monitor for a split second when the browser started, which
  Chromium does for windows placed off-screen before the app moves them away.

## Enabled / disabled, quietly (1.0.8)

The yellow "partly disabled" / red "disabled" words after addon names are gone. A small grey dot shows it instead: half
filled when the addon is disabled for some of the characters chosen in the character picker, hollow (and the name greyed)
when it is disabled for all of them. Rest the pointer on the row to see who: the hover summary says "Disabled for: Alice,
Bob". Details > Characters names them too.

## Packages that carry a small addon of another project (1.0.9)

Some packages include a little extra addon that belongs to another CurseForge project; Dominos, for example, ships
Masque_Dominos, a skin for Masque whose .toc names Masque's project. Such a file used to be refused ("Folder ... says it
belongs to CurseForge project ..."). It is now accepted when the file is clearly the addon's own package and that extra
folder would not replace an installed addon of a different project. A file whose folders all belong to another project is
still refused.

## No more flashing after updates (1.0.10)

After an update, install, uninstall, undo, restore or source change, the list now refreshes in place. Before, every one
of those ran a full scan: a "Scanning folders" line pushed the list down, the rows faded in again, and the character
picker and client tag were rebuilt, which looked like the whole list flashing and reloading. Now only the rows that changed
are updated, the list stays where it is, and the scroll position is kept. Pressing Scan now, or changing the folder, the game
or the settings, still does the full visible scan.
