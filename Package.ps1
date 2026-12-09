# Builds the release program and puts it in a clean folder you can copy anywhere.
#   powershell -NoProfile -ExecutionPolicy Bypass -File Package.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File Package.ps1 -Deploy          (also installs it, see below)
#   powershell -NoProfile -ExecutionPolicy Bypass -File Package.ps1 -Deploy -Target D:\Apps\AddonKeep
#
# Output: dist\AddonKeep-<version>\   (AddonKeep.exe, README.txt, NOTICE.txt, SHA256SUMS.txt) and a .zip of it.
#         The three newest builds are kept in dist\, older ones are removed.
#
# -Deploy: after the build, closes AddonKeep if it is running FROM THE FOLDERS THIS SCRIPT KNOWS (the target folder and
#          this project's own builds; any other program, including the old AddonKeep, is never touched), keeps the exe
#          it replaces in <Target>\previous\ (the last 3), copies the new one in and starts it.
#          Your data (%APPDATA%\local.addon-scanner) is never touched. Rolling back = copy a file from previous\ over
#          AddonKeep.exe (with AddonKeep closed).
# Without -Deploy, close AddonKeep first or Windows will not let the build replace the .exe.

param(
    [switch]$Deploy,
    [string]$Target = 'C:\Tools\AddonKeep'
)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

$buildExe = Join-Path $PSScriptRoot 'target\release\addon-scanner-gui.exe'
$deployExe = Join-Path $Target 'AddonKeep.exe'

# Running copies of THIS app, found by the file they were started from (never by name alone).
function Get-OurProcesses {
    $dist = Join-Path $PSScriptRoot 'dist'
    Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $p = $null
        try { $p = $_.Path } catch { }
        $p -and ($p -ieq $buildExe -or $p -ieq $deployExe -or $p.StartsWith($dist + '\', [System.StringComparison]::OrdinalIgnoreCase))
    }
}

function Stop-Ours {
    $procs = @(Get-OurProcesses)
    foreach ($p in $procs) { try { [void]$p.CloseMainWindow() } catch { } }
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline -and @(Get-OurProcesses).Count -gt 0) { Start-Sleep -Milliseconds 300 }
    foreach ($p in @(Get-OurProcesses)) { Stop-Process -Id $p.Id -Force }
    Start-Sleep -Seconds 1
}

if ($Deploy) {
    Stop-Ours
} elseif (@(Get-OurProcesses).Count -gt 0) {
    throw 'AddonKeep is running. Close it first (or use -Deploy), then run this again.'
}

$version = (Select-String -Path 'core\Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "Building AddonKeep $version (release, --locked)..."
cargo build --release --locked -p addon-scanner-gui
if ($LASTEXITCODE -ne 0) { throw 'The build did not finish.' }
if (-not (Test-Path $buildExe)) { throw "Missing $buildExe" }

$name = "AddonKeep-$version"
$out = Join-Path $PSScriptRoot "dist\$name"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force -Path $out | Out-Null
Copy-Item $buildExe (Join-Path $out 'AddonKeep.exe')
Copy-Item 'NOTICE.txt' (Join-Path $out 'NOTICE.txt')

@"
AddonKeep $version - Windows, 64-bit
==================================================

Lists the addons in your World of Warcraft Interface\AddOns folder and updates, installs, uninstalls,
enables and disables them, with a backup first.

Run
  Double-click AddonKeep.exe. Nothing is installed. It needs WebView2 (Windows 11 has it; on Windows 10
  install the "Evergreen WebView2 Runtime" from Microsoft if the window does not open).
  Keep it anywhere you like, not inside the World of Warcraft folder. The page and fonts are built in.

Your data
  Settings, the install journal, downloaded files (staging), backups and the app's own browser profiles live
  in your user profile (see the ... menu > About AddonKeep for the exact folders). Nothing is written next to the .exe.
  Reset app (Settings > Start over) erases only the app's own settings, never backups, addons or WTF.

Updating
  Close AddonKeep, replace AddonKeep.exe with the new one. Your settings are kept. (The previous\ folder, when there
  is one, holds the last few versions to go back to.)

Removing
  Delete AddonKeep.exe. Your data stays until you use Reset app or delete the folders yourself.

First start
  The program is not code-signed, so Windows may say "Windows protected your PC" the first time.
  Click "More info", then "Run anyway". Then choose your game's AddOns folder (the folder box at the top, or
  ... > Find WoW installations).

See NOTICE.txt for credits.
"@ | Set-Content -Encoding UTF8 (Join-Path $out 'README.txt')

Push-Location $out
Get-ChildItem -File | Where-Object { $_.Name -ne 'SHA256SUMS.txt' } | ForEach-Object { "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name } | Set-Content -Encoding ASCII 'SHA256SUMS.txt'
Pop-Location

$zip = Join-Path $PSScriptRoot "dist\$name-win64.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $out -DestinationPath $zip

# keep the three newest builds in dist\
$old = Get-ChildItem (Join-Path $PSScriptRoot 'dist') -Directory | Where-Object { $_.Name -like 'Addon*-*' } | Sort-Object LastWriteTime -Descending | Select-Object -Skip 3
foreach ($d in $old) {
    Remove-Item -Recurse -Force $d.FullName
    $z = $d.FullName + '-win64.zip'
    if (Test-Path $z) { Remove-Item -Force $z }
}

Write-Host ''
Write-Host "Done: $out"
Get-Content (Join-Path $out 'SHA256SUMS.txt')
Write-Host "Zip:  $zip"

if ($Deploy) {
    New-Item -ItemType Directory -Force -Path $Target | Out-Null
    if (Test-Path $deployExe) {
        $prev = Join-Path $Target 'previous'
        New-Item -ItemType Directory -Force -Path $prev | Out-Null
        $was = (Get-Item $deployExe).VersionInfo.ProductVersion
        if (-not $was) { $was = 'unknown' }
        Move-Item -LiteralPath $deployExe (Join-Path $prev ("AddonKeep-{0}-{1}.exe" -f $was, (Get-Date -Format 'yyyyMMdd-HHmmss')))
        Get-ChildItem $prev -File -Filter 'AddonKeep-*.exe' | Sort-Object LastWriteTime -Descending | Select-Object -Skip 3 | Remove-Item -Force
    }
    foreach ($f in 'AddonKeep.exe', 'README.txt', 'NOTICE.txt', 'SHA256SUMS.txt') { Copy-Item (Join-Path $out $f) (Join-Path $Target $f) -Force }
    Write-Host "Deployed to $Target"
    Start-Process -FilePath $deployExe
}
