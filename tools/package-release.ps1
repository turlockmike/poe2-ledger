<#
.SYNOPSIS
    Stages a standalone, distributable Windows portable folder and .zip archive
    for poe2-ledger (poe2-ledger.exe + poe2-ledger-cli.exe + data/ + docs + SHA256SUMS.txt).
#>
param(
    [string]$OutDir = "dist",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
Push-Location $RepoRoot
try {
    $cargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($cargoToml -match 'version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine workspace version from Cargo.toml"
    }

    if (-not $SkipBuild) {
        Write-Host "Building release binaries (poe2-ledger, poe2-ledger-cli separately to avoid feature unification bloat)..."
        cargo build --release -p poe2-ledger
        if ($LASTEXITCODE -ne 0) { throw "cargo build poe2-ledger failed with exit code $LASTEXITCODE" }
        cargo build --release -p poe2-ledger-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build poe2-ledger-cli failed with exit code $LASTEXITCODE" }
    }

    $hudExe = Join-Path $RepoRoot "target\release\poe2-ledger.exe"
    $cliExe = Join-Path $RepoRoot "target\release\poe2-ledger-cli.exe"
    if (-not (Test-Path $hudExe)) { throw "Missing $hudExe" }
    if (-not (Test-Path $cliExe)) { throw "Missing $cliExe" }

    $DistRoot  = Join-Path $RepoRoot $OutDir
    $StageRoot = Join-Path $DistRoot "_stage"
    $StageDir  = Join-Path $StageRoot "poe2-ledger"
    $LiveDir   = Join-Path $DistRoot "poe2-ledger"
    $ZipPath   = Join-Path $DistRoot "poe2-ledger-$Version-win-x64.zip"

    if (Test-Path $StageRoot) { Remove-Item $StageRoot -Recurse -Force }
    if (Test-Path $ZipPath)   { Remove-Item $ZipPath -Force }
    New-Item -ItemType Directory -Path $StageDir -Force | Out-Null

    Copy-Item $hudExe (Join-Path $StageDir "poe2-ledger.exe")
    Copy-Item $cliExe (Join-Path $StageDir "poe2-ledger-cli.exe")
    Copy-Item (Join-Path $RepoRoot "data") (Join-Path $StageDir "data") -Recurse
    # Strip unused doc screenshots and redundant JSON model when compact binary .bin is present
    $stageGuide = Join-Path $StageDir "data\guide"
    if (Test-Path $stageGuide) { Remove-Item $stageGuide -Recurse -Force }
    if ((Test-Path (Join-Path $StageDir "data\catalog\recognition-model.bin")) -and (Test-Path (Join-Path $StageDir "data\catalog\recognition-model.json"))) {
        Remove-Item (Join-Path $StageDir "data\catalog\recognition-model.json") -Force
    }
    foreach ($doc in @("LICENSE", "README.md")) {
        $p = Join-Path $RepoRoot $doc
        if (Test-Path $p) { Copy-Item $p (Join-Path $StageDir $doc) }
    }

    Write-Host "Running packaged self-test..."
    $tmpState = Join-Path $DistRoot "_selftest_state"
    if (Test-Path $tmpState) { Remove-Item $tmpState -Recurse -Force }
    $proc = Start-Process -FilePath (Join-Path $StageDir "poe2-ledger.exe") `
        -ArgumentList "--selftest", "--state-dir", $tmpState `
        -Wait -PassThru -NoNewWindow
    Remove-Item $tmpState -Recurse -Force -ErrorAction SilentlyContinue
    if ($proc.ExitCode -ne 0) {
        throw "Packaged poe2-ledger.exe --selftest failed with exit code $($proc.ExitCode)"
    }

    Write-Host "Creating $ZipPath..."
    Compress-Archive -Path $StageDir -DestinationPath $ZipPath -CompressionLevel Optimal

    # Also refresh dist/poe2-ledger/ in place (rotating any running poe2-ledger.exe safely on Windows)
    New-Item -ItemType Directory -Path $LiveDir -Force | Out-Null
    Get-ChildItem (Join-Path $LiveDir "poe2-ledger.old-*.exe") -ErrorAction SilentlyContinue |
        ForEach-Object { Remove-Item $_.FullName -ErrorAction SilentlyContinue }
    $liveHud = Join-Path $LiveDir "poe2-ledger.exe"
    if (Test-Path $liveHud) {
        try {
            Remove-Item $liveHud -Force -ErrorAction Stop
        } catch {
            $stamp = Get-Date -Format "yyyyMMddHHmmss"
            Rename-Item -Path $liveHud -NewName "poe2-ledger.old-$stamp.exe" -Force
        }
    }
    Copy-Item $hudExe $liveHud -Force
    Copy-Item $cliExe (Join-Path $LiveDir "poe2-ledger-cli.exe") -Force
    $liveData = Join-Path $LiveDir "data"
    if (Test-Path $liveData) { Remove-Item $liveData -Recurse -Force }
    Copy-Item (Join-Path $StageDir "data") $liveData -Recurse
    foreach ($doc in @("LICENSE", "README.md")) {
        $p = Join-Path $RepoRoot $doc
        if (Test-Path $p) { Copy-Item $p (Join-Path $LiveDir $doc) -Force }
    }
    Remove-Item $StageRoot -Recurse -Force -ErrorAction SilentlyContinue

    $hash = (Get-FileHash $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumLine = "$hash  $(Split-Path $ZipPath -Leaf)`n"
    [IO.File]::WriteAllText((Join-Path $DistRoot "SHA256SUMS.txt"), $sumLine)

    $zipMb = [Math]::Round((Get-Item $ZipPath).Length / 1MB, 2)
    Write-Host "Packaged successfully:"
    Write-Host "  Folder: $LiveDir"
    Write-Host "  Zip:    $ZipPath ($zipMb MB)"
    Write-Host "  SHA256: $hash"
}
finally {
    Pop-Location
}
