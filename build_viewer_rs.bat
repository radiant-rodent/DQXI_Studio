@echo off
rem  Rebuilds the Rust viewer (release). run_viewer_rs.bat only builds when the exe is missing.
setlocal
pushd "%~dp0viewer_rs"
cargo build --release --workspace
set "RC=%errorlevel%"
popd
if not "%RC%"=="0" (
  echo.
  echo Build FAILED - is the viewer still running, or the Rust toolchain missing?  https://rustup.rs
  pause
  exit /b %RC%
)
echo.
echo Build OK: viewer_rs\target\release\viewer_rs.exe and dqxi.exe
pause
