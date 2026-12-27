# poe2-ledger

A fast, standalone **Path of Exile 2** stash wealth ledger, map profit tracker, and passive click-through price HUD for Windows, built in Rust.

> **GGG Developer Policy Compliant:** `poe2-ledger` performs **strictly 1 screen capture per manual key press** (default `~`, configurable) and **zero background screen or clipboard polling**. It never clicks or reads game memory, and the only keys it ever sends are `/hideout` in chat, once per press of `F5`. Local `Client.txt` log tailing tracks map timing and zone transitions.

## Highlights

- **Zero-flicker DirectComposition / Direct2D HUD (`poe2-crafting-bench.exe`):** Click-through overlay that hides itself for the moment the app reads the screen, so it never interferes with its own vision pass. Your own screenshots and recordings do show it.
- **Dual-corner slot pricing:** Draws total Divine value in the bottom-left corner and optional per-unit hints in the top-right corner, staying clear of PoE2's top-left stack counts and bottom-right tier badges.
- **On-demand single-key scan (`~`):** Press `~` (configurable: `~`, `F2`, `F3`, `F4`, `Alt+S`, `Alt+E`) while your stash or inventory is open to capture **1 frame** (~90–140 ms), draw slot prices + totals, and update your wealth ledger. Zero background screen captures when you aren't pressing the key.
- **Instant zero-capture auto-dismiss:** Moving your character (`WASD`, arrow keys, `Space`, or click-to-move outside the stash/inventory panels), pressing `Esc` or `Alt+F`, Alt-Tabbing away, or changing zones (`Client.txt`) clears the overlay immediately without touching the screen.
- **Tooltip cutout on scan:** Detects tooltips visible in the scanned frame (and adjacent `[ALT] Inspect` / `[CTRL] Quick Move` pills) and punches transparent cutouts in Direct2D.
- **10 HUD color themes + custom thresholds (1–10 tiers):** Choose from 10 built-in themes (*PoE2 Default*, *Loot Filter*, *Mirror Tier*, *High Contrast*, *Emerald & Gold*, *Clean Ice*, *Vaal Blood*, *Breach Violet*, *Solar Amber*, *Colorblind Safe*) or add, rename, recolor, resize (`8–24 px`), and delete thresholds live with a 6-slot interactive simulator.
- **Native GPU-Accelerated Companion App (GPUI + System Tray):**
  - **Stash Wealth Dashboard:** Stash Value Over Time chart (`history.jsonl`), interactive Value Breakdown by tab, Snapshot Details (`LIST` / grouped `STASHES`, dynamic tier filters, sorting, per-item mute), and per-league state isolation (`%LOCALAPPDATA%\poe2-ledger\leagues\<league>\`).
  - **Build & `Ctrl+C` Upgrade Sim (`pob2-core`):** Inspect your active PoE2 character's stats, equipped gear, and a lightweight GPU passive-tree preview; load local PoB2 `.xml` / `.build` files (auto-reloads on save), paste share codes, or connect your own registered GGG OAuth 2.1 `client_id` in Settings. Press **`Ctrl+C`** on any gear item in-game for 1 clipboard read → instant Direct2D **UPGRADE / SIDEGRADE / DOWNGRADE** card (DPS %, EHP %, Life/ES, Red Flags) + 1-click **"Equip to Build"**.
  - **Map Runs Ledger:** Automatic `Client.txt` area timing, hideout pause/resume, inventory diffing, and staged Waystone/Tablet mod tracking (`runs.jsonl`).
  - **Screenshots & Diagnostics:** With-HUD / Clean-Game native preview and live `diag/latest.json` frame metrics.
  - **Live Settings:** League switcher, configurable manual scan hotkey (`~` default), EN/DE OCR language, feature toggles, and optional `Alt+C` rare Trade2 + PoB2 upgrade checks — all auto-saved live.
- **Zero idle capture overhead & instant startup:** Synchronous on-disk `poe.ninja` cache loads prices on Frame 1 (~1.5 s launch), backed by `CreateDIBSection` capture and near-0% idle CPU.

## Supported Game Panels

- **Specialty Stash Tabs:** Orbs/Currency, Essence, Breach, Delirium, Expedition, Ritual, Abyss, Tablets, and all 5 Socketables sub-tabs
- **Endgame Panels:** Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets

## Quick Start

1. Download the latest `poe2-ledger-<version>-win-x64.zip` from [Releases](https://github.com/turlockmike/poe2-ledger/releases) (or build from source below).
2. Extract anywhere and run **`poe2-crafting-bench.exe`**.
3. Open your stash (or inventory) in Path of Exile 2 and press **`~`** (tilde/backtick, configurable in Settings) — prices appear immediately and update your Companion Dashboard (`http://127.0.0.1:47821`). Move your character, press `Esc`, or switch tabs/close stash to dismiss the overlay instantly. Closing the Companion window minimizes it to the System Tray.

### Hotkeys

| Hotkey | Action |
|---|---|
| `~` *(configurable)* | Manual screen scan — **1 capture** to price open stash tab, scan inventory bag, and update ledger |
| `F5` | Go to your hideout: types `/hideout` in chat, once per press (switch it off in Settings) |
| `Ctrl+C` | Instant `pob2-core` gear upgrade sim — **1 clipboard read** → Direct2D DPS/EHP/Red-Flag card near cursor |
| `Ctrl+V` | Equip copied PoE2 gear item straight into your active build (**1 clipboard read**; ignores chat/regex text) |
| `WASD` / `Space` / `Esc` / click-to-move | Instantly dismiss the HUD overlay (zero screen reads) |
| `Alt+F` | Enable / hide the in-game HUD overlay |
| `F6` | Cycle Merchant Tab Reprice Overlay across tabs from per-league `reprice_sheet.json` (zero captures) |
| `F7` | Cycle the Craft Stash Overlay across scanned tabs |
| `F8` | Read the Well of Souls or Expedition window once and show advice (**1 capture**) |
| `F9` | Fetch live Trade2 comparables for the item on the current card |
| `Alt+Shift+F` | Save a single-capture diagnostic snapshot (`latest.png`, `latest.json`) |
| `Alt+C` | Opt-in rare item Trade2 + PoB2 upgrade check (**1 clipboard read** per press) |

## Offline CLI (`pcb.exe`)

```powershell
# Inspect a 1440p stash screenshot offline (tab detection + all stack counts)
pcb --data-dir data scan-stash path\to\stash.png

# Simulate OverlayEngine offline (~45 ms/frame) and write debug renders (labels + cutouts)
pcb --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png

# Inspect cached poe.ninja prices, saved stash state, or map run ledger
pcb prices --search "Divine"
pcb state
pcb runs
```

## Zero-Hallucination LLM Grounding (`pcb mcp` + `pcb --skill`)

`pcb.exe` ships with a built-in, zero-dependency **PoE2 1.0.1 (*Conquerors of Wraeclast*)** grounding layer so external AI assistants (Claude Code, Codex, Cursor, Gemini CLI, ChatGPT, Antigravity) stay locked to verified PoE2 crafting laws instead of falling back on Path of Exile 1 mechanics:

```powershell
# Portable zero-I/O grounding manuals straight from the binary
pcb --skill                  # Overview + top PoE1->PoE2 traps + quickstart
pcb --skill crafting-laws    # Full verified PoE2 1.0.1 crafting law sheet
pcb --skill traps            # Complete PoE1/1.0.1 crafting trap & replacement table
pcb --skill advise           # Craft solver & simulator CLI workflows
pcb --skill filter           # 1.0.1 loot filter audit/heal/sync & 0-FP regex compiler
pcb --skill mcp              # Native MCP stdio server, resources, prompts & claim guard

# Native JSON-RPC 2.0 MCP stdio server (11 read-only tools, 2 resources, 2 prompts)
pcb mcp --print-config       # Ready-to-paste mcpServers JSON for your AI client
pcb mcp                      # Exposes pcb://crafting-laws, pcb://poe1-crafting-traps,
                             # poe2_craft_plan, poe2_verify_craft, & pcb_check_crafting_claim
```

## Workspace Architecture (8 Crates)

| Crate | Role |
|---|---|
| `poe2-cv` | Pure-Rust 2D image ops, connected components, and `rustfft` 2D normalized cross-correlation |
| `poe2-core` | Stash/panel vision, stack-digit OCR, tooltip occluder detection, pricing, repricing, craft-stash auditing, and state/map-run ledger |
| `poe2-win` | Win32/WinRT integration: DirectComposition/Direct2D HUD, `CreateDIBSection` capture, WinRT OCR, hotkeys, Windows Credential Manager, and isolated PoE sign-in |
| `poe2-craft-sim` | Headless PoE2 1.0 crafting probability & simulation math (single-step odds/CI, `ilvl` sweetspots, absorbing Markov chains, Monte Carlo funnels) |
| `poe2-craft-solver` | `#![forbid(unsafe_code)]` PoE2 1.0 item parser, `poe2db_1_0.json` / `base_items_1_0.json` loaders, orb legality gates, `SolverPrices`, and Well of Souls OCR parser |
| `poe2-merchant` | `#![forbid(unsafe_code)]` V3 Unified Live Pricer, Self-Learning Local Factor Model, data-driven Concrete-Outcome Craft Advisor (`craft_advisor/`), 10-slot Recipe Scanner, live Trade2 comps, and atomic sidecars |
| `poe2-ledger` | Standalone desktop app (`poe2-crafting-bench.exe`): native GPUI Companion UI (`gpui_playbook.rs`, `gpui_primitives.rs`, Craft Lab, Craft Stash, Merchant), System Tray, loopback HTTP API, HUD worker |
| `poe2-ledger-cli` | Scriptable CLI (`pcb.exe`) for V3 crafting advice, local model tuning, live comps, recipe scanning, legal-move inspection, stash/HUD simulation, and ledger inspection |

## Build, Test & Package (Windows x64)

### Prerequisites
- Windows 10/11 (64-bit) with English (US) Windows OCR installed
- Rust toolchain (`rustup`, stable MSVC target)
- Visual Studio 2022 Build Tools (Desktop development with C++ for `link.exe`)

### Build & Verify
```powershell
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo clippy --workspace --all-targets -- -D warnings'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --workspace --profile fast'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo build --release -p poe2-ledger && cargo build --release -p poe2-ledger-cli'
```

### Package Portable Release
```powershell
powershell -ExecutionPolicy Bypass -File tools/package-release.ps1
```
Produces `dist/poe2-ledger/`, `dist/poe2-ledger-<version>-win-x64.zip`, `dist/SHA256SUMS.txt`, and runs `poe2-crafting-bench.exe --selftest`.

## Trust, Policy Compliance & Privacy

- **GGG Developer Policy compliant:** At most 1 screen capture and 1 clipboard read per manual key press (`~` for screen scan, `F8` for the Well of Souls or Expedition window, `Alt+Shift+F` for diagnostic snapshot, `Ctrl+C`, `Ctrl+V` and `Alt+C` for the copied item) — zero background screen scraping, zero continuous OCR, and zero clipboard polling.
- **One chat command, nothing else:** `F5` types `/hideout` in chat, once per press; you can switch it off in Settings. No other keys, no mouse clicks, and it never touches game memory.
- **Loopback-only local API:** Companion server binds `127.0.0.1` only with `Host` and `X-Poe2-Ledger: 1` CSRF checks on all `POST` endpoints.
- **Local storage:** All settings, per-league state, logs, and diagnostics stay under `%LOCALAPPDATA%\poe2-ledger\`.
- **Network calls:** HTTPS only to `poe.ninja` (prices & item icons), `web.poecdn.com` (item art), optional `www.pathofexile.com` (Trade2 lookups), and Gnejs / Google Sheets for Expedition rumour ratings.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), [docs/RUST_ARCHITECTURE.md](docs/RUST_ARCHITECTURE.md), and [docs/POE2_1_0_CRAFTING_MECHANICS.md](docs/POE2_1_0_CRAFTING_MECHANICS.md) for architecture, PoE2 1.0 crafting rules, offline simulator workflow, and core engineering invariants.

## License

MIT — see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
