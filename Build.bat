@echo off
rem Builds AddonKeep and opens it. Double-click this file.
cd /d "%~dp0"
title AddonKeep - build
echo.
echo Building AddonKeep. The first build takes several minutes; later ones are quicker.
echo If AddonKeep is open, close it first, or Windows will not let the build replace it.
echo.
cargo build --release --locked -p addon-scanner-gui
if errorlevel 1 goto failed
echo.
echo Done. Opening AddonKeep...
start "" "%~dp0target\release\addon-scanner-gui.exe"
timeout /t 3 >nul
exit /b 0

:failed
echo.
echo The build did not finish. Scroll up to see why, and send me the last lines.
pause
exit /b 1
