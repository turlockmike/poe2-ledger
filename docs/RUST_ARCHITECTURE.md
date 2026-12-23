# poe2-ledger Architecture

Native Rust **8-crate** workspace powering the Path of Exile 2 crafting advisor (`poe2-crafting-bench.exe` / `pcb.exe`), Live Trade2 Slot Surface valuator, merchant workbench, stash wealth ledger, map profit tracker, and 100% passive DirectComposition/Direct2D HUD.

For verified PoE2 1.0 (*Conquerors of Wraeclast*) crafting laws, currency `min_ilvl`/`max_ilvl` gates, Forgemark/Bloodvial rules, and the mandatory 10-point theorycraft verification rubric, see [POE2_1_0_CRAFTING_MECHANICS.md](POE2_1_0_CRAFTING_MECHANICS.md).

## Workspace Crates (8 Crates)

| Crate | Path | Purpose |
|---|---|---|
| `poe2-cv` | `crates/poe2-cv` | Pure-Rust 2D image processing, connected components, and `rustfft` 2D FFT normalized cross-correlation (`opt-level = 3`). |
| `poe2-core` | `crates/poe2-core` | Platform-independent vision, stash + stack-digit OCR, Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets, `poe.ninja` + Trade2 (`securable`) clients, `Client.txt` tailer, `state.json` / `runs.jsonl` ledger, `reprice.rs`, `craft_stash.rs`, and rare clipboard parser (`opt-level = 3`). |
| `poe2-win` | `crates/poe2-win` | Native Win32/WinRT OS layer (`windows 0.62`): game window discovery, GDI (`CreateDIBSection`) capture, DirectComposition + Direct2D/DirectWrite click-through HUD (`WDA_EXCLUDEFROMCAPTURE`), WinRT `Windows.Media.Ocr`, non-invasive key polling, Windows Credential Manager, and isolated PoE sign-in. |
| `poe2-craft-sim` | `crates/poe2-craft-sim` | Headless PoE2 1.0 crafting probability & simulation math (`opt-level = 3`): single-step odds/confidence intervals, `ilvl` sweetspot dilution sweeps, absorbing Markov chains `(I - Q)`, and Monte Carlo batch profit funnels. |
| `poe2-craft-solver` | `crates/poe2-craft-solver` | Headless PoE2 1.0 crafting solver (`opt-level = 3`): verbatim clipboard item parser, `Actual`/`Projected` feature extractor, strictly-monotonic Histogram GBDT (`POE2TR02`) inference & pure-Rust trainer, Expectimax lookahead, and infinite-horizon MDP policy iteration. |
| `poe2-merchant` | `crates/poe2-merchant` | `#![forbid(unsafe_code)]` shared filesystem data models & atomic sidecars (`RepriceSheet`, `CraftStashSheet`, `CraftPlaybook`, `CraftHistoryRecord`, Ange sales/history) plus the 7-submodule `live_surface/` Live Trade2 Slot Surface engine (`mod.rs`, `parse.rs`, `queries.rs`, `rate_limit.rs`, `slot_eval.rs`, `types.rs`, `tests.rs`) covering 19 high-value PoE2 1.0 slots. |
| `poe2-ledger` | `crates/poe2-ledger` | Standalone Windows desktop binary (`poe2-crafting-bench.exe`): GGG-policy-compliant manual-trigger (`~`) click-through overlay + native GPUI (`gpui 0.2.2`) Companion UI (`gpui_app.rs`, `gpui_craft_lab.rs`, `gpui_merchant.rs`, `gpui_craft_stash.rs`, `gpui_playbook.rs`, `gpui_primitives.rs`, `gpui_market.rs`, `gpui_sim.rs`, `gpui_ange.rs`, `gpui_trades.rs`, `gpui_charts.rs`, `theme_presets.rs`), System Tray, loopback HTTP API (`127.0.0.1:47821`), and background workers. |
| `poe2-ledger-cli` | `crates/poe2-ledger-cli` | Scriptable CLI binary (`pcb.exe`) over the exact same headless crates & on-disk files: `advise`, `legal-moves`, `warm-surface`, `craft-solve`, `craft-stash`, `merchant`, `sales`, `login`, `odds`, `sweetspot`, `markov`, `funnel`, `featurize`, `train`, `scan-stash`, `simulate-hud`, `prices`, `state`, `runs`, `price-item`. |

## Live Trade2 Slot Surface Engine (`crates/poe2-merchant/src/live_surface/`)

The `live_surface/` engine implements `< 5 us` outlier-resistant Trade2 comp valuation (`LeafValuator`) across **19 canonical PoE2 1.0 slots** (`Boots (INT)`, `Gloves (INT/STR/STR+INT/DEX+INT)`, `Helmet (INT)`, `Focus`, `Body Armour (INT)`, `Amulet`, `Two-Hand Sword`, `Crossbow`, `Sceptre`, `Ring`, `Belt`, `Wand`, `Quarterstaff`, `Bow`, `Quiver`, `Sapphire Jewel`):

- `mod.rs` — Surface persistence, 4h freshness/completeness checks, resumable 65s warming, and top-level entrypoints.
- `queries.rs` — Verified PoE2 1.0 Trade2 stat IDs, declarative query specs (`<= 4` unauth stat filters), active spec tag enumeration, and obsolete tag pruning.
- `parse.rs` — Trade2 listing parser normalizing listings to `Q20 + sockets x Greater Iron Rune` projected ES/AR/DPS.
- `rate_limit.rs` — Cross-process lockfile (`trade2_rate_limit.lock` + `trade2_rate_limit.json`) pacing and `X-Rate-Limit-*` header parser.
- `slot_eval.rs` — `LiveSurfaceValuator` stratified quantile matching and `LeafValuator` implementation.
- `types.rs` — Schema-versioned surface types, listing age decay, and slot constants.
- `tests.rs` — Offline unit & regression test suite for surface parsing, pacing, pruning, and slot valuation.

## Local State Contract (`%LOCALAPPDATA%\poe2-ledger\`)

Durable user/event data and ephemeral derived caches live in separate files under `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\` using atomic `tmp -> rename` writes:

- `state.json` — Atomic latest stash/inventory snapshot (`schema_version`, `source: "screen_capture"`, `league`, `current_zone`, `stash`, `stash_total_div`, `inventory`, `ange`).
- `runs.jsonl` — Append-only per-map profit ledger (`area`, `duration_s`, `active_s`, `waystone`, `tablets`, `loot_delta`, `gross_div`, `cost_div`, `net_div`, `div_per_hr`).
- `craft_history.jsonl` / `trades.jsonl` — Durable append-only crafting and trade journals.
- `reprice_done.json` / `craft_stash_done.json` — Durable user completion sidecars decoupled from ephemeral `reprice_sheet.json` / `craft_stash_sheet.json` derived views.
- `live_surface_<slot>.json` / `eval_trees_1_0.bin` / `market_comps.json` — Local per-league valuator artifacts (excluded from git; never committed to `data/`).
