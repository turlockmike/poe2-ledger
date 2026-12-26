<#
.SYNOPSIS
    Strict quality gate for poe2-ledger (lint, release tests, zero-hardcoding, hygiene, docs, perf, selftest).
.DESCRIPTION
    Run from repo root before any commit or release. Fails fast on any violation:
      1. Strict workspace clippy (`-D warnings` + deny unwrap/expect/panic/todo/dbg/perf/suspicious)
      2. Full release test suite (including offline performance & exact pool-math regressions)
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
    # 1. Zero-Hardcoding Guard
    Write-Step "1/6 Zero-Hardcoding Guard (production Rust sources)"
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

    # 2. Public-Repo Hygiene Guard
    Write-Step "2/6 Public-Repo Hygiene Guard (tracked files)"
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

    # 3. Documentation Drift Guard (no deleted V2 modules/subcommands)
    Write-Step "3/6 Documentation Drift Guard (README / AGENTS / CONTRIBUTING / RUST_ARCHITECTURE)"
    $docFiles = @("README.md", "AGENTS.md", "CONTRIBUTING.md", "docs/RUST_ARCHITECTURE.md")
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

    # 4. Strict Workspace Clippy
    Write-Step "4/6 Strict Workspace Clippy (--workspace --all-targets -- -D warnings)"
    Invoke-VsDevCmd "cargo clippy --workspace --all-targets -- -D warnings"
    Write-Host "PASS: Zero clippy warnings across all 8 crates." -ForegroundColor Green

    # 5. Full Release Test Suite (includes perf + exact pool_eval + P0 regressions)
    if (-not $SkipTests) {
        Write-Step "5/6 Full Release Test Suite (cargo test --workspace --release)"
        Invoke-VsDevCmd "cargo test --workspace --release"
        Write-Host "PASS: All release unit & integration tests passed." -ForegroundColor Green
    } else {
        Write-Step "5/6 Release Test Suite SKIPPED (-SkipTests)"
    }

    # 6. Optional Separate Release Builds + Selftest
    if ($WithBuild) {
        Write-Step "6/6 Release Builds (poe2-ledger & poe2-ledger-cli separately) + --selftest"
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
        Write-Step "6/6 Selftest SKIPPED (pass -WithSelftest or -WithBuild to include)"
    }

    Write-Host ""
    Write-Host "ALL QUALITY GATES PASSED!" -ForegroundColor Green
}
finally {
    Pop-Location
}
