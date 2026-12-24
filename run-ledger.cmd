@echo off
setlocal
cd /d "%~dp0"
set "EXE=%~dp0target\release\poe2-crafting-bench.exe"
set "DATA=%~dp0data"
if not exist "%EXE%" (
    set "EXE=%~dp0dist\poe2-ledger\poe2-crafting-bench.exe"
    set "DATA=%~dp0dist\poe2-ledger\data"
)
if not exist "%EXE%" (
    echo [poe2-ledger] Executable not found at target\release or dist\poe2-ledger.
    echo Build with: cargo build --release -p poe2-ledger
    pause
    exit /b 1
)
set "POB_ARGS="
if defined POB2_EXE (
    if exist "%POB2_EXE%" set "POB_ARGS=--pob2-exe "%POB2_EXE%""
) else if exist "%~dp0..\pob2-core\target\release\pob2.exe" (
    set "POB_ARGS=--pob2-exe "%~dp0..\pob2-core\target\release\pob2.exe""
)
start "" "%EXE%" --data-dir "%DATA%" %POB_ARGS% %*
