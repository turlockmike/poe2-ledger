@echo off
cd /d "%~dp0"
start "" "%~dp0target\release\poe2-ledger.exe" --data-dir "%~dp0data" %*
