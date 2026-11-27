@echo off
rem Double-click to publish Capturo on GitHub (public repository + release with the installer).
chcp 65001 >nul
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0publish-github.ps1"
echo.
pause
