# poe2-ledger Agent & Developer Guide

Pure-Rust Windows x64 Path of Exile 2 crafting advisor, merchant workbench, stash wealth ledger, map profit tracker, and 100% passive DirectComposition/Direct2D HUD (`poe2-crafting-bench.exe` + `pcb.exe`).

Read [CONTRIBUTING.md](CONTRIBUTING.md), [docs/RUST_ARCHITECTURE.md](docs/RUST_ARCHITECTURE.md), and [docs/POE2_1_0_CRAFTING_MECHANICS.md](docs/POE2_1_0_CRAFTING_MECHANICS.md) for full invariants, architecture, and verified PoE2 1.0 crafting laws.

## Workspace Crates (8 Crates)

- `crates/poe2-cv` — Pure-Rust 2D image ops, connected components, `Complex<f32>` `rustfft` 2D NCC (`opt-level = 3`).
- `crates/poe2-core` — Stash/inventory vision, stack-digit OCR, tooltip cutout detection, poe.ninja + Trade2 pricing, `Client.txt` tailer, `craft_stash.rs`, `reprice.rs`, `rare.rs`, per-league `state.json` / `history.jsonl` / `runs.jsonl` (`opt-level = 3`).
- `crates/poe2-win` — Win32/WinRT integration (`windows 0.62`): DirectComposition/Direct2D HUD (`WDA_EXCLUDEFROMCAPTURE`), `CreateDIBSection` capture, WinRT OCR, non-invasive key polling, Windows Credential Manager, and isolated PoE sign-in.
- `crates/poe2-craft-sim` — Headless PoE2 1.0 crafting probability & simulation math (`opt-level = 3`): single-step odds/CI, `ilvl` sweetspot dilution sweeps, absorbing Markov chains `(I - Q)`, and Monte Carlo batch profit funnels.
- `crates/poe2-craft-solver` — Headless PoE2 1.0 crafting engine (`opt-level = 3`): item parser, feature extractor (`Actual`/`Projected`), strictly-monotonic Histogram GBDT (`POE2TR02`) inference & pure-Rust trainer, Expectimax, and infinite-horizon MDP policy iteration.
- `crates/poe2-merchant` — `#![forbid(unsafe_code)]` shared filesystem data models & atomic sidecars (`RepriceSheet`, `CraftStashSheet`, `CraftPlaybook`, `CraftHistoryRecord`, Ange sales/history) plus the 7-submodule `live_surface/` Live Trade2 Slot Surface engine (`mod.rs`, `parse.rs`, `queries.rs`, `rate_limit.rs`, `slot_eval.rs`, `types.rs`, `tests.rs`) covering 19 high-value PoE2 1.0 slots.
- `crates/poe2-ledger` — Standalone Windows desktop app (`poe2-crafting-bench.exe`): native GPUI (`gpui 0.2.2`) Companion UI (`gpui_app.rs`, `gpui_craft_lab.rs`, `gpui_merchant.rs`, `gpui_craft_stash.rs`, `gpui_playbook.rs`, `gpui_primitives.rs`, `gpui_market.rs`, `gpui_sim.rs`, `gpui_ange.rs`, `gpui_trades.rs`, `gpui_charts.rs`, `theme_presets.rs`), dedicated Win32 System Tray thread, loopback HTTP API (`127.0.0.1:47821`), and passive HUD worker (`main.rs`).
- `crates/poe2-ledger-cli` — Scriptable CLI (`pcb.exe`): `advise`, `legal-moves`, `warm-surface`, `craft-solve`, `craft-stash`, `merchant`, `sales`, `login`, `odds`, `sweetspot`, `markov`, `funnel`, `featurize`, `train`, `scan-stash`, `simulate-hud`, `prices`, `state`, `runs`, `price-item`.

## Build, Lint, Test & Package (Windows MSVC)

Run sequentially inside a Visual Studio 2022 Build Tools environment (`vcvars64.bat` for `link.exe`):

```powershell
# 1. Lint (must be zero warnings)
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo clippy --workspace --all-targets -- -D warnings'

# 2. Full release test suite
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --workspace --release'

# 3. Build GUI and CLI separately (avoids Cargo unifying GUI image features into the CLI)
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo build --release -p poe2-ledger'
cmd.exe /c '"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo build --release -p poe2-ledger-cli'

# 4. Package portable folder + zip + SHA256SUMS.txt + run --selftest
powershell -ExecutionPolicy Bypass -File tools/package-release.ps1 -SkipBuild
```

Note: `poe2-crafting-bench.exe` uses `windows_subsystem = "windows"`, so wait for `--selftest` using `Start-Process -Wait -PassThru -NoNewWindow` when timing or checking exit codes from PowerShell. When launching the desktop GUI to stay open after a command exits, **never** rely on bare `Start-Process` inside a short-lived shell (Windows Job Objects tear down child processes when the shell exits) and **avoid** `Win32_Process.Create` (which spawns with a hidden/blank `MainWindowTitle` window); instead launch interactively detached via `explorer.exe "<exe>"` and verify in a **separate** subsequent command that `Get-Process` shows BOTH `Responding -eq $true` AND a non-zero `MainWindowHandle` / non-empty `MainWindowTitle`.

## Fast Offline Verification Loop

Iterate offline on clean (no-overlay) 1440p screenshots before touching live desktop state:

```powershell
target\release\pcb.exe --data-dir data scan-stash path\to\stash.png
target\release\pcb.exe --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png
target\release\pcb.exe --data-dir data advise --file path\to\item.txt --no-warm --no-log
```

## Non-Negotiable Rules & Invariants

1. **100% passive:** Never inject keystrokes, mouse clicks, or game memory reads.
2. **Fix-on-Sight Bug Rule:** Whenever you discover ANY bug in the solver, valuator, parser, UI, CLI, or live surface — fix it immediately without waiting to be asked, add a regression test, verify zero warnings (`clippy`) and passing release tests, and report the fix.
3. **Every fix gets a regression test:** Add tests in `crates/poe2-core/tests/` (`domain_suite.rs`, `stash_parity.rs`, `stack_digits_regression.rs`), `crates/poe2-win`, or `crates/poe2-ledger`.
4. **Zero WebView2:** Keep the Companion UI 100% native GPUI (`gpui` must keep `features = ["windows-manifest"]` on Windows or launch fails with `0xC0000139`).
5. **Zero in-map captures:** When `engine.is_in_map()` is true and no HUD scene is active, skip all screen captures and only tail `Client.txt` (`INITIAL_TAIL_BYTES >= 2 MB`, seeding `state.current_zone` on load/attach).
6. **Preserve vision invariants:** `StackDigitReader` uses `Connectivity::Eight` + capline/baseline alignment + `s <= 1.0`; `find_tooltips_fast` crops BGR before grayscale and stays `<= 980×980`; `overlay.rs` ignores `SC_MINIMIZE` and uses HWND title `poe2-ledger-overlay`.
7. **Public repo hygiene & always keep `main` up to date:** Keep `README.md` free of changelog history (put history in `CHANGELOG.md`), never commit personal paths/LAN details or local `data/eval_trees_1_0.bin` / `data/market_comps.json`, never leave verified changes uncommitted or stranded on side branches across sessions (commit and merge into `main`), and never rewrite or force-push published release tags.
8. **Zero Hardcoding — Pure Game Rules & Data-Driven Computation (Non-Negotiable):**
   - **NEVER** hardcode per-slot representative mod lists, preferred mod substrings, stat-threshold keeper lists, slot-specific Lord Omen special cases, or guessed hit-rate heuristics.
   - **ALWAYS** read the exact currency descriptions and authoritative game data (`poe2db_1_0.json`, `base_items_1_0.json`, client `.datc64`) before implementing any mechanic, and compute pools, family mutual exclusion, and exact probabilities directly from data + learned valuation models (e.g., Abyssal Lord Omens force all 3 Well of Souls options from the Lord's `N`-mod pool: `N == 3` -> `100%` all 3 shown; `N > 3` -> exact `C(N, 3)` without-replacement odds; `N < 3` -> all `N` Lord mods guaranteed + `3 - N` options drawn from the normal pool).
   - The **only** permitted exception is an explicitly documented upstream game or data bug.
