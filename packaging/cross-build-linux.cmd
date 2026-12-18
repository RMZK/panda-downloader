@echo off
rem Build the Linux program from Windows with zig + cargo-zigbuild.
rem   zig:            winget install zig.zig
rem   cargo-zigbuild: https://github.com/rust-cross/cargo-zigbuild/releases
rem   rust target:    rustup target add x86_64-unknown-linux-gnu
rem Override the tool locations with ZIG and ZIGBUILD if they live elsewhere.
rem The result targets glibc 2.28+ (Debian 10, Ubuntu 20.04, Fedora 29 and newer).
setlocal
cd /d "%~dp0.."
if "%ZIG%"=="" set "ZIG=%LOCALAPPDATA%\Microsoft\WinGet\Packages\zig.zig_Microsoft.Winget.Source_8wekyb3d8bbwe\zig-x86_64-windows-0.17.1\zig.exe"
if "%ZIGBUILD%"=="" set "ZIGBUILD=%TEMP%\zigbuild-dl\x\cargo-zigbuild.exe"
if not exist "%ZIG%" (echo zig not found: %ZIG% & exit /b 1)
if not exist "%ZIGBUILD%" (echo cargo-zigbuild not found: %ZIGBUILD% & exit /b 1)
set "CARGO_ZIGBUILD_ZIG_PATH=%ZIG%"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
"%ZIGBUILD%" zigbuild --release --bin panda-downloader --target x86_64-unknown-linux-gnu.2.28
if errorlevel 1 exit /b 1
echo Linux binary: target\x86_64-unknown-linux-gnu\release\panda-downloader
endlocal
