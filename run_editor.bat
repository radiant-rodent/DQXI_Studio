@echo off
rem ---------------------------------------------------------------------------
rem  DQXI Level Editor - builds the Rust app if needed, then opens the editor.
rem  On a fresh clone the editor opens its setup wizard (game dump, data build);
rem  it runs on the Rust tools (dqxi.exe), no Python needed. See also: dqxi setup
rem ---------------------------------------------------------------------------
setlocal
cd /d "%~dp0"

set "EXE=%~dp0viewer_rs\target\release\viewer_rs.exe"
if exist "%EXE%" goto run

echo.
echo  DQXI Studio - first start
echo  =========================
echo  The editor is a Rust program and is compiled once on this PC.
echo.
where cargo >nul 2>nul
if errorlevel 1 goto no_rust
echo  Building the editor - this takes a few minutes the first time...
echo.
pushd "%~dp0viewer_rs"
cargo build --release --workspace
popd
if not exist "%EXE%" goto failed

:run
set "DQXI_START_SECTION=editor"
rem optional machine-local settings (project root, start map ...)
if exist "%~dp0run_editor.local.bat" call "%~dp0run_editor.local.bat"
echo Starting DQXI Level Editor. Close this window to stop it.
echo.
"%EXE%" %*
exit /b %errorlevel%

:no_rust
echo  The Rust toolchain is not installed (the "cargo" command was not found).
echo.
echo   1. Install it from https://rustup.rs  (rustup-init.exe, accept the defaults).
echo      If it asks for the Visual Studio C++ build tools, let it install them.
echo   2. Close this window and double-click run_editor.bat again.
echo.
choice /c YN /n /m " Open https://rustup.rs in your browser now? [Y/N] "
if not errorlevel 2 start "" "https://rustup.rs"
exit /b 1

:failed
echo.
echo  The build failed - see the messages above.
echo  Common causes: no internet on the first build (Rust downloads its
echo  libraries once), or the Visual Studio C++ build tools are missing
echo  (run rustup-init.exe again and let it install them).
pause
exit /b 1
