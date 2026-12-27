@echo off
rem ぎじログを作って起動します。最初の1回だけ、数分かかります。
cd /d "%~dp0app"
if not exist node_modules call npm ci
if errorlevel 1 goto failed
echo アプリを用意しています。このまま待ってください。
call npm run build:exe
if errorlevel 1 goto failed
start "" "src-tauri\target\release\gijilog.exe"
exit /b 0

:failed
echo.
echo 用意できませんでした。上に出ている文を写して、相談してください。
pause
exit /b 1
