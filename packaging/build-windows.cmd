@echo off
rem Portable Windows build: one .exe (with the panda icon), no installer, no extra DLLs.
rem Settings, the task list and downloads stay next to the .exe
rem (hitomi_data\ and hitomi_downloaded\) whenever that folder is writable.
setlocal
cd /d "%~dp0.."
cargo build --release --bin panda-downloader
if errorlevel 1 exit /b 1
if not exist dist\windows mkdir dist\windows
copy /y target\release\panda-downloader.exe dist\windows\PandaDownloader.exe >nul
if errorlevel 1 exit /b 1
echo Portable app: dist\windows\PandaDownloader.exe
endlocal
