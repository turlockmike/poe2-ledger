<#
.SYNOPSIS
    Strict quality gate for poe2-ledger (lint, tests, zero-hardcoding, hygiene, docs, perf, selftest).
.DESCRIPTION
    Run from repo root before any commit or release. Fails fast on any violation:
      1. Strict workspace clippy (`-D warnings` + deny unwrap/expect/panic/todo/dbg/perf/suspicious)
      2. Full test suite, built with the quick `fast` profile from Cargo.toml (including offline performance & exact pool-math regressions)
      3. Zero-hardcoding guard (bans hardcoded fallback currency prices / price_div_or in production)
      4. Public-repo hygiene guard (bans personal paths, LAN IPs, cookies, or local cache files)
      5. Documentation drift guard (bans deleted V2 modules/subcommands from top-level docs)
      6. Optional release build & `--selftest` verification (pass -WithBuild or -WithSelftest)
#>
[CmdletBinding()]
param(
    [switch]$WithBuild,
    [switch]$WithSelftest,
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
# The linker that ships with Rust; much quicker than link.exe. Same setting as .github/workflows/rust.yml.
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "rust-lld"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot

function Write-Step([string]$Msg) {
    Write-Host ""
    Write-Host "==> $Msg" -ForegroundColor Cyan
}

function Invoke-VsDevCmd([string]$Cmd) {
    $vcvars = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
    if (-not (Test-Path $vcvars)) {
        throw "Visual Studio 2022 Build Tools vcvars64.bat not found at $vcvars"
    }
    & cmd.exe /c "`"$vcvars`" >nul && $Cmd"
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed with exit code $LASTEXITCODE : $Cmd"
    }
}

try {
    # 1. Structural & Architectural Gate (file/fn budgets, monolith ratchet, layer boundaries, unsafe forbid)
    Write-Step "1/7 Structural & Architectural Gate (tools/check-structure.py)"
    & python (Join-Path $RepoRoot "tools/check-structure.py")
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAIL: Structural quality gate failed (see CONTRIBUTING.md)." -ForegroundColor Red
        exit 1
    }

    # 2. Zero-Hardcoding Guard
    Write-Step "2/7 Zero-Hardcoding Guard (production Rust sources)"
    $prodFiles = Get-ChildItem -Path "crates" -Recurse -Filter "*.rs" |
        Where-Object { $_.FullName -notmatch "\\tests\\" -and $_.Name -ne "tests.rs" }
    $hardcodeHits = @()
    foreach ($f in $prodFiles) {
        $lines = Get-Content $f.FullName
        $inTestMod = $false
        for ($i = 0; $i -lt $lines.Count; $i++) {
            $ln = $lines[$i]
            if ($ln -match "^\s*#\[cfg\(test\)\]") { $inTestMod = $true }
            if ($inTestMod) { continue }
            if ($ln -match "\bprice_div_or\s*\(") {
                $hardcodeHits += "$($f.FullName):$($i + 1): $ln"
            }
        }
    }
    if ($hardcodeHits.Count -gt 0) {
        Write-Host "FAIL: Hardcoded fallback currency price helper found in production code:" -ForegroundColor Red
        $hardcodeHits | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
        exit 1
    }
    Write-Host "PASS: Zero hardcoded price_div_or() calls in production sources." -ForegroundColor Green

    # 3. Public-Repo Hygiene Guard
    Write-Step "3/7 Public-Repo Hygiene Guard (tracked files)"
    $tracked = & git ls-files
    $forbiddenPaths = @("data/eval_trees_1_0.bin", "data/market_comps.json")
    foreach ($fp in $forbiddenPaths) {
        if ($tracked -contains $fp) {
            Write-Host "FAIL: Forbidden local artifact tracked in git: $fp" -ForegroundColor Red
            exit 1
        }
    }
    $hygienePatterns = @(
        "C:\\Users\\micha",
        "192\.168\.1\.",
        "POESESSID=(?!0123456789abcdef)[0-9a-f]{24,}"
    )
    $hygieneHits = @()
    foreach ($rel in $tracked) {
        if ($rel -match "\.(png|webp|jpg|jpeg|ico|bin|ttf|otf|woff2?)$") { continue }
        if ($rel -eq "tools/quality-gate.ps1") { continue }
        $full = Join-Path $RepoRoot $rel
        if (-not (Test-Path $full)) { continue }
        foreach ($pat in $hygienePatterns) {
            $m = Select-String -Path $full -Pattern $pat -ErrorAction SilentlyContinue
            if ($m) {
                foreach ($hit in $m) {
                    $hygieneHits += "$rel`:$($hit.LineNumber): matched '$pat'"
                }
            }
        }
    }
    if ($hygieneHits.Count -gt 0) {
        Write-Host "FAIL: Public-repo hygiene violation in tracked files:" -ForegroundColor Red
        $hygieneHits | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
        exit 1
    }
    Write-Host "PASS: Public-repo hygiene clean across $($tracked.Count) tracked files." -ForegroundColor Green

    # 4. Documentation Drift & North Star Charter Guard
    Write-Step "4/7 Documentation Drift & North Star Charter Guard (README / AGENTS / CONTRIBUTING / CORE_OUTCOMES)"
    $charterPath = Join-Path $RepoRoot "docs/CORE_OUTCOMES_AND_INVARIANTS.md"
    if (-not (Test-Path $charterPath)) {
        Write-Host "FAIL: Missing canonical North Star charter: docs/CORE_OUTCOMES_AND_INVARIANTS.md" -ForegroundColor Red
        exit 1
    }
    if (-not (Select-String -Path (Join-Path $RepoRoot "AGENTS.md") -Pattern "CORE_OUTCOMES_AND_INVARIANTS\.md" -Quiet)) {
        Write-Host "FAIL: AGENTS.md must reference docs/CORE_OUTCOMES_AND_INVARIANTS.md" -ForegroundColor Red
        exit 1
    }
    $docFiles = @("README.md", "AGENTS.md", "CONTRIBUTING.md", "docs/RUST_ARCHITECTURE.md", "docs/CORE_OUTCOMES_AND_INVARIANTS.md")
    $stalePattern = "\b(gbdt\.rs|expectimax\.rs|live_surface/|warm-surface|craft-solve|POE2TR02)\b"
    $docHits = @()
    foreach ($df in $docFiles) {
        if (Test-Path $df) {
            $m = Select-String -Path $df -Pattern $stalePattern -ErrorAction SilentlyContinue
            if ($m) {
                foreach ($hit in $m) {
                    $docHits += "$df`:$($hit.LineNumber): $($hit.Line.Trim())"
                }
            }
        }
    }
    if ($docHits.Count -gt 0) {
        Write-Host "FAIL: Stale deleted V2 references found in docs:" -ForegroundColor Red
        $docHits | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
        exit 1
    }
    Write-Host "PASS: Top-level documentation matches V3 architecture." -ForegroundColor Green

    # 5. Strict Workspace Clippy
    Write-Step "5/7 Strict Workspace Clippy (--profile fast --workspace --all-targets -- -D warnings)"
    Invoke-VsDevCmd "cargo clippy --profile fast --locked --workspace --all-targets -- -D warnings"
    Write-Host "PASS: Zero clippy warnings across all 8 crates." -ForegroundColor Green

    # 6. Full Test Suite (includes perf + exact pool_eval + P0 regressions)
    if (-not $SkipTests) {
        Write-Step "6/7 Full Test Suite (cargo test --workspace --profile fast)"
        Invoke-VsDevCmd "cargo test --workspace --locked --profile fast"
        Write-Host "PASS: All unit & integration tests passed." -ForegroundColor Green
    } else {
        Write-Step "6/7 Test Suite SKIPPED (-SkipTests)"
    }

    # 7. Optional Separate Release Builds + Selftest
    if ($WithBuild) {
        # Shipped programs keep the default linker.
        Remove-Item Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER
        Write-Step "7/7 Release Builds (poe2-ledger & poe2-ledger-cli separately) + --selftest"
        Invoke-VsDevCmd "cargo build --release -p poe2-ledger"
        Invoke-VsDevCmd "cargo build --release -p poe2-ledger-cli"
        $WithSelftest = $true
    }
    if ($WithSelftest) {
        $exe = Join-Path $RepoRoot "target\release\poe2-crafting-bench.exe"
        if (-not (Test-Path $exe)) {
            throw "poe2-crafting-bench.exe not found at $exe (run with -WithBuild)"
        }
        $proc = Start-Process -FilePath $exe -ArgumentList "--selftest" -Wait -PassThru -NoNewWindow
        if ($proc.ExitCode -ne 0) {
            throw "poe2-crafting-bench.exe --selftest failed with exit code $($proc.ExitCode)"
        }
        Write-Host "PASS: poe2-crafting-bench.exe --selftest exited 0." -ForegroundColor Green
    } else {
        Write-Step "7/7 Selftest SKIPPED (pass -WithSelftest or -WithBuild to include)"
    }

    Write-Host ""
    Write-Host "ALL QUALITY GATES PASSED!" -ForegroundColor Green
}
finally {
    Pop-Location
}
