# poe2-ledger

A fast, standalone **Path of Exile 2** stash wealth ledger, map profit tracker, and passive click-through price HUD for Windows — written in pure Rust with zero `.NET` or OpenCV C++ runtime dependencies.

> **100% Passive:** `poe2-ledger` only reads pixels from the game window and `Client.txt`. It never injects clicks, keystrokes, or game memory reads.

## Highlights

- **Zero-flicker DirectComposition / Direct2D HUD (`poe2-ledger.exe`):** Click-through overlay excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`) so it never interferes with its own vision pass.
- **Dual-corner slot pricing:** Draws total Divine value in the bottom-left corner and optional per-unit hints in the top-right corner, staying clear of PoE2's top-left stack counts and bottom-right tier badges.
- **Pixel-exact tooltip cutout mask:** Detects hovered tooltips (and adjacent `[ALT] Inspect` / `[CTRL] Quick Move` pills) and punches transparent cutouts in Direct2D so price labels tuck cleanly underneath tooltips.
- **10 HUD color themes + custom thresholds (1–10 tiers):** Choose from 10 built-in themes (*PoE2 Default*, *Loot Filter*, *Mirror Tier*, *High Contrast*, *Emerald & Gold*, *Clean Ice*, *Vaal Blood*, *Breach Violet*, *Solar Amber*, *Colorblind Safe*) or add, rename, recolor, resize (`8–24 px`), and delete thresholds live with a 6-slot interactive simulator.
- **Native Desktop Companion App (WebView2 + System Tray):**
  - **Stash Wealth Dashboard:** Stash Value Over Time spline chart (`history.jsonl`), interactive Value Breakdown donut, searchable Snapshot Details (`LIST` / collapsible `STASHES`, dynamic tier filters, per-item mute), and per-league state isolation (`%LOCALAPPDATA%\poe2-ledger\leagues\<league>\`).
  - **Map Runs Ledger:** Automatic `Client.txt` area timing, hideout pause/resume, inventory diffing, and staged Waystone/Tablet mod tracking (`runs.jsonl`).
  - **Screenshots & Diagnostics:** With-HUD / Clean-Game / draggable Split-Compare viewer and built-in `diag/` browser.
  - **Live Settings:** League switcher, EN/DE OCR language, scan cadence, feature toggles, and optional `Alt+C` rare Trade2 + PoB2 upgrade checks — all auto-saved live.
- **Low latency & instant startup:** Synchronous on-disk `poe.ninja` cache loads prices on Frame 1 (~1.5 s launch), backed by `CreateDIBSection` capture, hover-only cutout updates (~45 ms), sub-rect stash-close watchdog, and map-aware scan skipping.

## Supported Game Panels

- **Specialty Stash Tabs:** Orbs/Currency, Essence, Breach, Delirium, Expedition, Ritual, Abyss, Tablets, and all 5 Socketables sub-tabs
- **Endgame Panels:** Ritual Favours, Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets

## Quick Start

1. Download the latest `poe2-ledger-<version>-win-x64.zip` from [Releases](https://github.com/turlockmike/poe2-ledger/releases) (or build from source below).
2. Extract anywhere and run **`poe2-ledger.exe`**.
3. Open your stash or Ritual window in Path of Exile 2 — prices appear automatically and update your Companion Dashboard (`http://127.0.0.1:47821`). Closing the Companion window minimizes it to the System Tray while the passive HUD stays active.

### Hotkeys

| Hotkey | Action |
|---|---|
| `Alt+F` | Toggle in-game HUD overlay on / off |
| `Alt+Shift+F` | Save diagnostic snapshot (`latest.png`, `latest_hud.png`, `latest.json`) |
| `Alt+D` | Exact live Trade2 price check on a hovered Waystone or Tablet tooltip |
| `Alt+C` | Opt-in rare item Trade2 + PoB2 upgrade check (reads clipboard) |

## Offline CLI (`poe2-ledger-cli.exe`)

```powershell
# Inspect a 1440p stash screenshot offline (tab detection + all stack counts)
poe2-ledger-cli --data-dir data scan-stash path\to\stash.png

# Simulate OverlayEngine offline (~45 ms/frame) and write debug renders (labels + cutouts)
poe2-ledger-cli --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png

# Inspect cached poe.ninja prices, saved stash state, or map run ledger
poe2-ledger-cli prices --search "Divine"
poe2-ledger-cli state
poe2-ledger-cli runs
```

## Workspace Architecture

| Crate | Role |
|---|---|
| `poe2-cv` | Pure-Rust 2D image ops, connected components, and `rustfft` 2D normalized cross-correlation |
| `poe2-core` | Stash/panel vision, stack-digit OCR, tooltip occluder detection, pricing, state & map-run ledger |
| `poe2-win` | Win32/WinRT integration: DirectComposition/Direct2D HUD, `CreateDIBSection` capture, WinRT OCR, hotkeys |
| `poe2-ledger` | Standalone desktop app (WebView2 Companion UI, System Tray, loopback HTTP server, HUD worker) |
| `poe2-ledger-cli` | Offline analysis, HUD simulation, and ledger inspection CLI |

## Build, Test & Package (Windows x64)

### Prerequisites
- Windows 10/11 (64-bit) with English (US) Windows OCR installed
- Rust toolchain (`rustup`, stable MSVC target)
- Visual Studio 2022 Build Tools (Desktop development with C++ for `link.exe`)

### Build & Verify
```powershell
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo clippy --workspace --all-targets -- -D warnings'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --workspace --release'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo build --release -p poe2-ledger -p poe2-ledger-cli'
```

### Package Portable Release
```powershell
powershell -ExecutionPolicy Bypass -File tools/package-release.ps1
```
Produces `dist/poe2-ledger/`, `dist/poe2-ledger-<version>-win-x64.zip`, `dist/SHA256SUMS.txt`, and runs `poe2-ledger.exe --selftest`.

## Trust & Privacy

- **Zero input / zero injection:** Never sends keys or mouse clicks, never touches game memory.
- **Loopback-only local API:** Companion server binds `127.0.0.1` only with `Host` and `X-Poe2-Ledger: 1` CSRF checks on all `POST` endpoints.
- **Local storage:** All settings, per-league state, logs, and diagnostics stay under `%LOCALAPPDATA%\poe2-ledger\`.
- **Network calls:** HTTPS only to `poe.ninja` (prices & item icons), `web.poecdn.com` (item art), optional `www.pathofexile.com` (Trade2 lookups), and Gnejs / Google Sheets for Expedition rumour ratings.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the offline simulator workflow, regression-testing guidelines, and core engineering invariants.

## License

MIT — see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
