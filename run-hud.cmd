@echo off
cd /d "%~dp0"
"%~dp0target\release\poe2-hud.exe" --data-dir "%~dp0data" %*
