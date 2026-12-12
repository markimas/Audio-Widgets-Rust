@echo off
rem Builds all four programs and puts the .exe files in this folder.
cd /d "%~dp0"
rem Keep your Windows user folder (and so your user name) out of the .exe files:
rem Rust stores source paths for error messages, so map them to "~" instead.
set "RUSTFLAGS=--remap-path-prefix=%USERPROFILE%=~"
echo Building... (the first build downloads a few libraries and takes a minute or two)
cargo build --release
if errorlevel 1 (
    echo.
    echo The build failed. Copy the error text above and open an issue at
    echo https://github.com/markimas/Audio-Widgets-Rust/issues
    pause
    exit /b 1
)
copy /y "target\release\volume-widget.exe" . >nul
copy /y "target\release\ab-switcher.exe" . >nul
copy /y "target\release\mic-switcher.exe" . >nul
copy /y "target\release\desktop-icons.exe" . >nul
echo.
echo Done. volume-widget.exe, ab-switcher.exe, mic-switcher.exe and desktop-icons.exe are in this folder.
pause
