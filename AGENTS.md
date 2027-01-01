# poe2-ledger Agent & Developer Guide

Pure-Rust Windows x64 Path of Exile 2 crafting advisor, merchant workbench, stash wealth ledger, map profit tracker, and 100% passive DirectComposition/Direct2D HUD (`poe2-crafting-bench.exe` + `pcb.exe`).

Read [docs/CORE_OUTCOMES_AND_INVARIANTS.md](docs/CORE_OUTCOMES_AND_INVARIANTS.md), [CONTRIBUTING.md](CONTRIBUTING.md), [docs/RUST_ARCHITECTURE.md](docs/RUST_ARCHITECTURE.md), and [docs/POE2_1_0_CRAFTING_MECHANICS.md](docs/POE2_1_0_CRAFTING_MECHANICS.md) for the canonical North Star outcomes, architecture, and verified PoE2 1.0 crafting laws.

## Core Outcomes (North Star — Strict Priority Order for All Work & Red Critics)

1. **Exact Game-Reality Simulation Fidelity (Prerequisite #1):** Accurately model how the game actually works — exact legal currency combinations and exact outcome probabilities derived directly from actual game rules and authoritative game data. Without accurate game simulation, profit calculations are meaningless.
2. **Liquidity-Calibrated Valuation & Arbitrary-Depth Multi-Step / Cyclic Craft Search:** Produce strong, liquidity-calibrated item valuations (reflecting real sell-through, not thin aspirational listings) and search across arbitrary crafting depths and loops (including locally unprofitable intermediate steps whose downstream continuations make the full sequence net-positive) to compute true optimal expected value. *(Risk/ROI floors like `50%` are user preferences on top, not the core objective.)*
3. **Snappy Real-Time Latency:** Target `< 100 ms` per item solve (`<= 200 ms` acceptable ceiling).
4. **Continuously Fresh & Historically Archived Data:** All underlying market, currency, and game data is regularly updated (never more than a few hours out of date) while preserving durable historical archives of both market data and personal history.
5. **At-a-Glance Explainability:** Every recommendation clearly surfaces the exact action, target, cost, hit/miss odds, expected value, and calibrated confidence score for instant live verification.

## Hard Invariants (Summary — See [docs/CORE_OUTCOMES_AND_INVARIANTS.md](docs/CORE_OUTCOMES_AND_INVARIANTS.md))

1. **Game-Rule & Authoritative-Data Grounding:** Every transition, legality constraint, and probability derives directly from game rules and authoritative data; valuations derive from real market and realized-sale data.
2. **Confidence Gating & Auto-Resolution:** Every estimate carries a calibrated confidence score; estimates below the configurable default confidence threshold error out explicitly and trigger automated resolution to gather missing data.
3. **Empirical Out-of-Sample Validation:** All valuation and modeling decisions rest on uncontaminated out-of-sample real market validation.
4. **Complete, Honest Search Accounting:** All reachable crafting paths and loops are evaluated on full probability-weighted, liquidity-calibrated market values with complete downside accounting.
5. **Graceful Degradation & Fail-Safe Continuity:** API throttles, network drops, or missing data degrade cleanly, flag staleness/low confidence explicitly, and recover automatically without disrupting gameplay.
6. **Automatic Patch & Regime Drift Detection:** Detect game-patch rule changes and market-regime shifts automatically, triggering authoritative game-data and market refreshes.
7. **Strict Terms-of-Service Compliance & Systemic Safety:** Strictly follow the game's Terms of Service with passive, rate-limit-compliant operation.
8. **Determinism & Repository Hygiene:** Reproducible outputs secured by regression tests, with public repositories kept free of personal or private data.

## Workspace Crates (8 Crates)

- `crates/poe2-cv` — Pure-Rust 2D image ops, connected components, `Complex<f32>` `rustfft` 2D NCC (`opt-level = 3`).
- `crates/poe2-core` — Stash/inventory vision, stack-digit OCR, tooltip cutout detection, poe.ninja + Trade2 pricing, `Client.txt` tailer, `craft_stash.rs`, `reprice.rs`, `rare.rs`, per-league `state.json` / `history.jsonl` / `runs.jsonl` (`opt-level = 3`).
- `crates/poe2-win` — Win32/WinRT integration (`windows 0.62`): DirectComposition/Direct2D HUD (`overlay/`: layout is pure and tested, only `painter.rs` calls Direct2D), `CreateDIBSection` capture, WinRT OCR, non-invasive key polling, Windows Credential Manager, and isolated PoE sign-in.
- `crates/poe2-craft-sim` — Headless PoE2 1.0 crafting probability & simulation math (`opt-level = 3`): single-step odds/CI, `ilvl` sweetspot dilution sweeps, absorbing Markov chains `(I - Q)`, and Monte Carlo batch profit funnels.
- `crates/poe2-craft-solver` — `#![forbid(unsafe_code)]` PoE2 1.0 crafting parser & rules engine (`opt-level = 3`): verbatim clipboard parser, `base_items_1_0.json` & `poe2db_1_0.json` loaders, orb/omen legality gates, `SolverPrices`, and Well of Souls / Reforging Bench OCR parser.
- `crates/poe2-merchant` — `#![forbid(unsafe_code)]` V3 Unified Live Pricer (`v3_pricer.rs`), Self-Learning Local Factor Model (`local_model.rs`), Concrete-Outcome Craft Advisor (`craft_advisor/`: data-driven `pool_eval.rs`, `moves/` (one file per kind of craft), `eval.rs`, `synth.rs`, `unveil.rs`), 10-slot Declarative Recipe Scanner (`recipes.rs`), item-text normalizer (`poe2price.rs`; the external `poe2price` program is no longer used), live Trade2 comps (`live_comps/`), and atomic sidecars (`RepriceSheet`, `CraftStashSheet`, `CraftPlaybook`, `CraftHistoryRecord`, Ange sales/history).
- `crates/poe2-ledger` — Standalone Windows desktop app (`poe2-crafting-bench.exe`): native GPUI (`gpui 0.2.2`) Companion UI (`gpui_app.rs`, `gpui_craft_lab.rs`, `gpui_merchant.rs`, `gpui_craft_stash.rs`, `gpui_playbook.rs`, `gpui_primitives.rs`, `gpui_market.rs`, `gpui_sim.rs`, `gpui_ange.rs`, `gpui_trades.rs`, `gpui_build.rs`, `gpui_filter_tab.rs`, `gpui_ledger.rs`, `gpui_maps.rs`, `gpui_charts.rs`, `theme_presets.rs`), dedicated Win32 System Tray thread, loopback HTTP API (`127.0.0.1:47821`), and passive HUD worker (`main.rs`).
- `crates/poe2-ledger-cli` — Scriptable CLI (`pcb.exe`): `advise`, `price-item`, `unveil`, `brief`, `legal-moves`, `live-comps`, `model`, `recipes`, `craft-stash`, `merchant`, `sales`, `login`, `odds`, `sweetspot`, `markov`, `funnel`, `history`, `last`, `session`, `trades`, `market`, `regex`, `filter`, `mcp`, `skill`, `scan-stash`, `simulate-hud`, `prices`, `state`, `runs`.

## Build, Lint, Test & Package (Windows MSVC)

Run sequentially inside a Visual Studio 2022 Build Tools environment (`vcvars64.bat` for `link.exe`):

```powershell
# 1. Full quality gate (strict clippy, release tests, zero-hardcoding, hygiene, docs)
powershell -ExecutionPolicy Bypass -File tools/quality-gate.ps1

# 2. Build GUI and CLI separately + run --selftest
powershell -ExecutionPolicy Bypass -File tools/quality-gate.ps1 -WithBuild -SkipTests

# 3. Package portable folder + zip + SHA256SUMS.txt + run --selftest
powershell -ExecutionPolicy Bypass -File tools/package-release.ps1 -SkipBuild
```

Note: `poe2-crafting-bench.exe` uses `windows_subsystem = "windows"`, so wait for `--selftest` using `Start-Process -Wait -PassThru -NoNewWindow` when timing or checking exit codes from PowerShell. When launching the desktop GUI to stay open after a command exits, **never** rely on bare `Start-Process` inside a short-lived shell (Windows Job Objects tear down child processes when the shell exits) and **avoid** `Win32_Process.Create` (which spawns with a hidden/blank `MainWindowTitle` window); instead launch interactively detached via `explorer.exe "<exe>"` and verify in a **separate** subsequent command that `Get-Process` shows BOTH `Responding -eq $true` AND a non-zero `MainWindowHandle` / non-empty `MainWindowTitle`.

## Fast Offline Verification Loop

Iterate offline on clean (no-overlay) 1440p screenshots before touching live desktop state:

```powershell
target\release\pcb.exe --data-dir data scan-stash path\to\stash.png
target\release\pcb.exe --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png
target\release\pcb.exe --data-dir data advise --file path\to\item.txt --no-live --no-log
```

## Non-Negotiable Rules & Invariants

1. **Passive, with one exception:** Never inject keystrokes or mouse clicks, and never read game memory. The exception is `F5`, which types `/hideout` in chat: one command per physical press, from `crates/poe2-win/src/chat.rs` only (guarded by `ggg_policy_one_chat_command_per_key_press`).
2. **Fix-on-Sight Bug Rule:** Whenever you discover ANY bug in the solver, valuator, parser, UI, CLI, or HUD — fix it immediately without waiting to be asked, add a regression test, verify zero warnings (`clippy`) and passing release tests, and report the fix.
3. **Every fix gets a regression test:** Add tests in `crates/poe2-core/tests/` (`domain_suite.rs`, `item_filter_suite.rs`, `stash_parity.rs`, `stack_digits_regression.rs`) or beside the code in the other crates. Changes to advice or to the overlay show up in the snapshot files; see "Snapshot Tests" in [CONTRIBUTING.md](CONTRIBUTING.md).
4. **Zero WebView2:** Keep the Companion UI 100% native GPUI (`gpui` must keep `features = ["windows-manifest"]` on Windows or launch fails with `0xC0000139`).
5. **Zero in-map captures:** When `engine.is_in_map()` is true and no HUD scene is active, skip all screen captures and only tail `Client.txt` (`INITIAL_TAIL_BYTES >= 2 MB`, seeding `state.current_zone` on load/attach).
6. **Preserve vision invariants:** `StackDigitReader` uses `Connectivity::Eight` + capline/baseline alignment + `s <= 1.0`; `find_tooltips_fast` crops BGR before grayscale and stays `<= 980×980`; `overlay/win.rs` ignores `SC_MINIMIZE` and uses HWND title `poe2-ledger-overlay`.
7. **Public repo hygiene & always keep `main` up to date:** Keep `README.md` free of changelog history (put history in `CHANGELOG.md`), never commit personal paths/LAN details or a local `data/market_comps.json`, never leave verified changes uncommitted or stranded on side branches across sessions (commit and merge into `main`), and never rewrite or force-push published release tags.
8. **Structural Discipline — Programmatically Enforced ([CONTRIBUTING.md](CONTRIBUTING.md), `tools/check-structure.py`):**
   - Production `.rs` files **`<= 800` non-test lines** (target `250–600`), test files **`<= 1,000` lines**, production functions **`<= 120` lines**, **`<= 6` parameters** (zero new `#[allow(clippy::too_many_arguments)]`), zero new undocumented `#[allow(...)]`, `#![forbid(unsafe_code)]` on all pure domain crates, strict cross-layer import boundaries.
   - **Extract-Before-Extending:** Legacy monoliths in `tools/structure-ratchet.json` (`local_model.rs`, `eval.rs`, `pool_eval.rs`, `mdp_policy.rs`, `gpui_app.rs`, `craft_advisor/tests.rs`) **may only shrink** — CI fails if any ratcheted file or long function grows by even 1 line. Extract a clean submodule per Section 4 of [CONTRIBUTING.md](CONTRIBUTING.md) and run `python tools/check-structure.py --tighten`.
9. **Zero Hardcoding — Pure Game Rules & Data-Driven Computation (Non-Negotiable):**
   - **NEVER** hardcode per-slot representative mod lists, preferred mod substrings, stat-threshold keeper lists, slot-specific Lord Omen special cases, or guessed hit-rate heuristics.
   - **ALWAYS** read the exact currency descriptions and authoritative game data (`poe2db_1_0.json`, `base_items_1_0.json`, client `.datc64`) before implementing any mechanic, and compute pools, family mutual exclusion, and exact probabilities directly from data + learned valuation models (e.g., Abyssal Lord Omens force all 3 Well of Souls options from the Lord's `N`-mod pool: `N == 3` -> `100%` all 3 shown; `N > 3` -> exact `C(N, 3)` without-replacement odds; `N < 3` -> all `N` Lord mods guaranteed + `3 - N` options drawn from the normal pool).
   - A number the game data does not contain goes in `poe2-craft-solver/src/estimates.rs`, once, with its source and confidence, and every result that uses it prints its label.
   - The **only** other permitted exception is an explicitly documented upstream game or data bug.
