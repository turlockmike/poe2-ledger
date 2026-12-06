@echo off
cd /d "%~dp0"
start "" "%~dp0target\release\poe2-hud.exe" --data-dir "%~dp0data" %*
