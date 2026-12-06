# poe2-ledger

Standalone Windows desktop app, stash wealth ledger, and passive click-through price HUD for **Path of Exile 2**, built as a pure-Rust 5-crate workspace. Originally forked from [`saxe78/poe2pricer`](https://github.com/saxe78/poe2pricer) (MIT — upstream C# v1.5.1 is preserved on branch `upstream-csharp`).

`poe2-ledger` is **100% passive**: it reads pixels from the game window, prices recognized items using `poe.ninja`, and draws a transparent DirectComposition/Direct2D HUD over PoE2. It never injects clicks, keystrokes, or game memory reads.

## Features

### Passive In-Game HUD (`poe2-ledger.exe`)
- **Zero-flicker DirectComposition + Direct2D/DirectWrite overlay** (`WS_EX_TRANSPARENT`, `WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE` so it never feeds back into its own screen captures).
- **#5 Dual-Corner slot layout:**
  - Bottom-left: total stack value in Divines with scaled Divine Orb icon, staying clear of GGG's top-left stack count and bottom-right item tier badge.
  - Top-right: optional per-unit hint for multi-item stacks above your configured unit threshold.
  - Top-right stash header pill: current tab total and full stash total.
- **Pixel-exact Direct2D tooltip cutout mask:** detects hovered in-game tooltips (and adjacent `[ALT] Inspect` / `[CTRL] Quick Move` hint pills) and punches clean transparent cutouts so HUD prices tuck underneath tooltips instead of overlapping them.
- **10 built-in HUD color themes & dynamic thresholds (1–10 tiers):**
  - Presets: *PoE2 Default*, *Loot Filter (4-Tier)*, *Mirror Tier (5-Tier)*, *High Contrast*, *Emerald & Gold*, *Clean Ice*, *Vaal Blood*, *Breach Violet*, *Solar Amber*, and *Colorblind Safe (Okabe-Ito)*.
  - Add, rename, recolor, resize (`8–24 px`), or delete price thresholds live with instant Direct2D redraw.
- **Special stash tabs & game panels:** Orbs/Currency, Essence, Breach, Delirium, Expedition, Ritual, Abyss, Tablets, Socketables (all 5 sub-tabs), Ritual Favours, Expedition Remnants, Island Rumours, Waystones & Tablets, and `Client.txt` map-run tracking.
- **Fast startup & low latency:** loads the on-disk cached `poe.ninja` price book synchronously for Frame-1 prices (~1.5 s launch), uses `CreateDIBSection` direct-buffer capture, hover-only cutout fast path (~45 ms live hover), sub-rect stash-close watchdog, and map-aware scan skipping.

### Companion Desktop App (`http://127.0.0.1:47821`)
- Native **WebView2** desktop window with dark Windows titlebar and **System Tray** icon (falls back to default browser if WebView2 Runtime is unavailable).
- **Stash Dashboard:** Stash Value Over Time monotone spline chart (`history.jsonl`), interactive Value Breakdown donut, Snapshot Details (`LIST` / collapsible `STASHES`, search, value & dynamic tier filters, per-item mute), and per-league isolated state (`%LOCALAPPDATA%\poe2-ledger\leagues\<league>\`, with automatic one-time migration from `%LOCALAPPDATA%\poe2-hud\`).
- **HUD Colors & Thresholds:** live 6-slot interactive PoE2 Stash Slot Simulator, 10 one-click themes, dynamic `+ Add Threshold` / `×` delete controls, and live auto-save to `settings.json`.
- **Screenshots & Diagnostics:** With HUD / Clean Game / draggable Split Compare viewer, lightbox zoom, and read-only `diag/` folder browser (`Alt+Shift+F` in-game or Capture button).
- **Map Runs & Settings:** per-map profit/pace ledger (`runs.jsonl`), live league switcher, EN/DE OCR language, feature toggles, scan intervals, and optional `Alt+C` rare Trade2 + PoB2 upgrade check.

### Offline CLI (`poe2-ledger-cli.exe`)
- `poe2-ledger-cli scan-stash <png>` — locate stash tab and print every slot + stack count offline.
- `poe2-ledger-cli simulate-hud --league "<League>" --out-dir <dir> <png...>` — run `OverlayEngine` offline (~45 ms/frame) and render debug PNGs with green label boxes and cyan tooltip cutouts.
- `poe2-ledger-cli prices`, `state`, `runs`, `price-item` — inspect cached prices, saved stash state, and map run ledgers.

## Hotkeys
- `Alt+F` — toggle HUD overlay on/off
- `Alt+Shift+F` — save diagnostic capture (`latest.png`, `latest_hud.png`, `latest.json`) to `%LOCALAPPDATA%\poe2-ledger\diag\`
- `Alt+D` — exact live price check on hovered Waystone/Tablet tooltip
- `Alt+C` — opt-in rare item Trade2 + optional PoB2 upgrade check (reads clipboard)

## Build, Test & Package (Windows x64)

### Prerequisites
- Windows 10/11 (64-bit) with English (US) Windows OCR capability
- Rust toolchain (`rustup`, stable MSVC target)
- Visual Studio 2022 Build Tools (C++ workload for `link.exe`)

### Build & Run Tests
From a Visual Studio Developer Command Prompt (or wrapping with `vcvars64.bat`):

```powershell
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo clippy --workspace --all-targets -- -D warnings'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --workspace --release'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo build --release -p poe2-ledger -p poe2-ledger-cli'
```

### Package Portable Release
```powershell
powershell -ExecutionPolicy Bypass -File tools/package-release.ps1
```
Stages `dist/poe2-ledger/`, bundles `data/` + icons, runs `poe2-ledger.exe --selftest`, builds `dist/poe2-ledger-<version>-win-x64.zip`, and writes `SHA256SUMS.txt`.

## Trust & Privacy
- **No game input or injection:** never sends keys/clicks, never hooks or patches the game process.
- **Loopback-only companion server:** binds `127.0.0.1` with `Host` + `X-Poe2-Ledger: 1` CSRF protection on all `POST` endpoints.
- **Local storage:** all settings, per-league state, logs, and diagnostics stay under `%LOCALAPPDATA%\poe2-ledger\`.
- **Network calls:** HTTPS only to `poe.ninja` (prices & item icons), `web.poecdn.com` (item art), optional `www.pathofexile.com` (Trade2 lookups), and Gnejs/Google Sheets for Expedition rumour ratings.

## Contributing & Architecture
See [CONTRIBUTING.md](CONTRIBUTING.md) for the 5-crate workspace layout, offline simulator workflow, pixel-regression testing rules, and critical technical invariants.

## License & Acknowledgements
MIT License — see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Originally forked from [`saxe78/poe2pricer`](https://github.com/saxe78/poe2pricer) (MIT), with game templates, catalogs, and recognition foundations carried forward into the pure-Rust workspace.
