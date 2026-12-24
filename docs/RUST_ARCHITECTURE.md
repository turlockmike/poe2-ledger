# poe2-ledger Architecture & Developer Onboarding Guide

Native Rust **8-crate** workspace powering the Path of Exile 2 crafting advisor (`poe2-crafting-bench.exe` / `pcb.exe`), Live Trade2 Slot Surface valuator, merchant workbench, stash wealth ledger, map profit tracker, and 100% passive DirectComposition/Direct2D HUD.

For verified PoE2 1.0 (*Conquerors of Wraeclast*) crafting laws, currency `min_ilvl`/`max_ilvl` gates, Forgemark/Bloodvial rules, and the mandatory 10-point theorycraft verification rubric, see [POE2_1_0_CRAFTING_MECHANICS.md](POE2_1_0_CRAFTING_MECHANICS.md).

---

## 1. Workspace Crate Map & Dependency DAG (8 Crates)

```text
          poe2-cv                poe2-craft-solver  (#![forbid(unsafe_code)])
            |                      /      |      \
            |                     v       |       v
            |           poe2-craft-sim    |   poe2-merchant (#![forbid(unsafe_code)])
            |                             |       |
            +--------------------+--------+-------+
                                 |        |
                                 v        v
                                  poe2-core
                                     |
                                     v
                                  poe2-win  (Win32/WinRT, DirectComposition/D2D)
                                 /        \
                                v          v
                        poe2-ledger     poe2-ledger-cli
                   (poe2-crafting-bench.exe)   (pcb.exe)
```

| Crate | Path | `unsafe` Policy | Responsibility |
|---|---|---|---|
| `poe2-cv` | `crates/poe2-cv` | Safe Rust (`opt-level = 3`) | 2D image ops, connected components, resize/filtering, and `rustfft` 2D FFT normalized cross-correlation. |
| `poe2-craft-solver` | `crates/poe2-craft-solver` | `#![forbid(unsafe_code)]` (`opt-level = 3`) | Zero-UI, zero-OS PoE2 1.0 crafting engine: verbatim clipboard parser, `Actual`/`Projected` feature extraction, orb legality & simulation, monotonic Histogram GBDT (`POE2TR02`) inference + trainer, Well of Souls / Reforging unveil ranker, Expectimax lookahead, and infinite-horizon MDP policy iteration. |
| `poe2-craft-sim` | `crates/poe2-craft-sim` | Safe Rust (`opt-level = 3`) | Headless PoE2 1.0 crafting probability & simulation math: single-step odds/confidence intervals, `ilvl` sweetspot dilution sweeps, absorbing Markov chains `(I - Q)`, and Monte Carlo batch profit funnels. |
| `poe2-merchant` | `crates/poe2-merchant` | `#![forbid(unsafe_code)]` | Shared filesystem data models & atomic sidecars (`RepriceSheet`, `CraftStashSheet`, `CraftPlaybook`, `CraftHistoryRecord`, Ange sales/history, trade logs, outcomes) plus the modular `live_surface/` Trade2 Slot Surface valuator covering **19** canonical PoE2 1.0 slots. |
| `poe2-core` | `crates/poe2-core` | Safe Rust (`opt-level = 3`) | Platform-independent vision, stash + stack-digit OCR, Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets, `poe.ninja` + Trade2 (`securable`) clients, `Client.txt` tailer, `state.json` / `runs.jsonl` ledger, `reprice.rs`, `craft_stash.rs`, `pob2_bridge.rs`, and rare clipboard parser. |
| `poe2-win` | `crates/poe2-win` | Windows FFI (`windows 0.62`) | Native Win32/WinRT OS layer: game window discovery, GDI (`CreateDIBSection`) capture, DirectComposition + Direct2D/DirectWrite click-through HUD (`WDA_EXCLUDEFROMCAPTURE`), WinRT `Windows.Media.Ocr`, non-invasive key polling, Windows Credential Manager, and isolated PoE sign-in. |
| `poe2-ledger` | `crates/poe2-ledger` | Windows desktop binary | Standalone `poe2-crafting-bench.exe`: GGG-policy-compliant manual-trigger (`~`) click-through overlay, native GPUI (`gpui 0.2.2`) Companion UI, Win32 System Tray thread, loopback HTTP API (`127.0.0.1:47821`), and dedicated background workers. |
| `poe2-ledger-cli` | `crates/poe2-ledger-cli` | CLI binary | Scriptable `pcb.exe` over the exact same headless crates & on-disk files: `advise`, `legal-moves`, `warm-surface`, `craft-solve`, `craft-stash`, `merchant`, `sales`, `login`, `odds`, `sweetspot`, `markov`, `funnel`, `featurize`, `train`, `scan-stash`, `simulate-hud`, `prices`, `state`, `runs`, `price-item`. |

---

## 2. Submodule Maps (Modular Architecture)

### 2.1 `crates/poe2-craft-solver/src/` — Headless Crafting Engine

```text
poe2-craft-solver/src/
├── lib.rs                 Public API facade, SolveReport orchestration, unified solve entrypoints
├── state.rs               Compact CraftState, ItemMeta, slot constants, FeaturizeMode (Actual/Projected),
│                          finishing costs, LeafValuator trait, and feature vector builders
├── poe2db.rs              PoE2 1.0 mod database loader (poe2db_1_0.json): families, tiers, weights,
│                          Essence / Desecrated / Bloodmark / Breach mod tables
├── base_items.rs          Canonical PoE2 base item metadata, armour/weapon base tiers, top-tier ratios
├── gbdt.rs                Strictly-monotonic Histogram GBDT (POE2TR02) inference & local kNN comp density
├── train.rs               Pure-Rust quantile GBDT trainer (q30 / q50 / q70) from Trade2 comp snapshots
├── unveil.rs              Well of Souls & Reforging Bench OCR line parser, choice ranker, and Echoes reroll EV
├── parser/
│   ├── mod.rs             Verbatim PoE2 Ctrl+C clipboard parser -> ParsedItem + state_from_parsed
│   ├── classify.rs        Slot resolution (resolve_slot_key), buyout parsing, mod/minion/flask scoring
│   ├── highlight.rs       VisualModSlot plan builder, target-slot highlighting, item crafting warnings
│   └── tests.rs           Parser, slot classification, and highlight regression tests
├── orbs/
│   ├── mod.rs             Orb & currency module facade and shared transition helpers
│   ├── legal.rs           PoE2 1.0 legality gates (min_ilvl, max_ilvl, crafted/fractured/desecrated caps,
│   │                      Forgemark/Bloodvial slot eligibility, Omen cross-side rules)
│   ├── apply.rs           Exact state transition kernels (Exalt, Annul, Chaos, Essences, Catalysts,
│   │                      Desecration, Forgemarks/Bloodvials, Void Flux, Breach, Fracturing Orb)
│   └── tests.rs           Orb legality & state-transition unit tests
└── solver/
    ├── mod.rs             Solver facade, Action / ActionOutcome / ModPools types, public re-exports
    ├── capabilities.rs    Per-slot crafting capabilities (SlotCapabilities), catalyst specs & tag weights
    ├── prices.rs          SolverPrices currency table, poe.ninja key normalization, finishing cost pricing
    ├── expectimax.rs      Depth-bounded Expectimax lookahead, alpha-beta/beam pruning, and MDP policy iteration
    ├── report.rs          RankedMove formatting, short action names, Pareto/risk rollout summaries
    └── tests.rs           Expectimax, MDP, capability, and regression test suite
```

### 2.2 `crates/poe2-merchant/src/` — Merchant Models & Live Trade2 Slot Surfaces

```text
poe2-merchant/src/
├── lib.rs                 Public facade & re-exports
├── paths.rs               Per-league %LOCALAPPDATA%\poe2-ledger\leagues\<slug>\ path resolvers
├── sheet.rs               RepriceSheet, atomic tmp->rename persistence, and reprice_done.json sidecars
├── craft_stash.rs         CraftStashSheet models, batch completion sidecars, and stash audit helpers
├── playbook.rs            CraftPlaybook strategy persistence & schema validation
├── history.rs             Durable append-only craft_history.jsonl ledger
├── ange.rs                Ange merchant sales history fetcher, caching, and P&L summarization
├── trades.rs              Client.txt trade history parser and trades.jsonl journal
├── outcomes.rs            Outcome branch builder (HIT/MISS variance & distribution cards)
├── brief.rs               Structured crafting & merchant brief formatters (shared by CLI + GPUI)
├── live_comps.rs          Targeted live Trade2 comparable fetcher & cache
├── poe2price.rs           Legacy comp/price bridge utilities
└── live_surface/          < 5 us outlier-resistant Trade2 Slot Surface valuator (19 PoE2 1.0 slots)
    ├── mod.rs             Surface persistence, 4h freshness/completeness checks, resumable 65s warming
    ├── queries.rs         Verified PoE2 1.0 Trade2 stat IDs, declarative query specs (<= 4 unauth filters),
    │                      active spec tag enumeration, and obsolete tag pruning
    ├── parse.rs           Trade2 listing parser normalizing listings to Q20 + sockets x Greater Iron Rune
    ├── rate_limit.rs      Cross-process lockfile (trade2_rate_limit.lock + .json) pacing & X-Rate-Limit parser
    ├── types.rs           Schema-versioned surface structs, listing age decay, and slot aliases
    ├── slot_eval/
    │   ├── mod.rs         LiveSurfaceValuator core, robust weighted quantiles, LeafValuator impl
    │   ├── spec.rs        Exhaustive SurfaceSlot enum (21 profiles) & central SurfaceSlotSpec table (zero _ => fallbacks)
    │   ├── empirical.rs   Zero-alloc 16D empirical multi-feature Ridge/kNN model & LOOCV benchmark harness
    │   ├── build.rs       Stratum index & empirical model construction from parsed Trade2 SurfaceListings
    │   ├── extract.rs     Fast CraftState -> ExtractedStateStats projection for < 5 us leaf lookups (no skill_cap clamp)
    │   ├── armour.rs      Armour & offhand evaluators (Boots, Gloves INT/STR/Hybrids, Helmet, Body, Focus)
    │   ├── jewellery.rs   Jewellery & jewel evaluators (Amulet, Ring, Belt, Sapphire/Ruby/Emerald Jewels)
    │   ├── weapons.rs     Weapon & quiver evaluators (Two-Hand Sword, Crossbow, Sceptre, Wand, Qstaff, Bow, Quiver)
    │   └── debug.rs       Diagnostic breakdown & stratum inspection helpers
    └── tests/
        ├── mod.rs         Shared test fixtures and synthetic surface builders
        ├── armour.rs      Armour & Focus valuation regression tests
        ├── jewellery.rs   Amulet, Ring, Belt & Jewel valuation regression tests
        ├── weapons.rs     Weapon, Sceptre & Quiver valuation regression tests
        └── surface_and_perf.rs  Parsing, pacing, tag pruning, and < 5 us latency benchmarks
```

**19 Canonical Live Surface Slots (`SUPPORTED_SURFACE_SLOTS`):**
`Boots (INT)`, `Gloves (INT)`, `Gloves (STR)`, `Gloves (STR/INT)`, `Gloves (DEX/INT)`, `Helmet (INT)`, `Focus`, `Body Armour (INT)`, `Amulet`, `Two-Hand Sword`, `Crossbow`, `Sceptre`, `Ring`, `Belt`, `Wand`, `Quarterstaff`, `Bow`, `Quiver`, `Sapphire Jewel`.

### 2.3 `crates/poe2-ledger/src/` — Desktop App, Passive HUD Worker & Native GPUI UI

```text
poe2-ledger/src/
├── main.rs                Crisp binary entrypoint (#![windows_subsystem = "windows"]): clap Args,
│                          --selftest, logging & asset/state dir resolution, startup league migration,
│                          AtomicFlagGuard, and desktop/server/worker startup wiring
├── hud_worker.rs          Dedicated passive DirectComposition HUD worker thread (poe2-crafting-bench-worker):
│                          Win32 window tracking, Client.txt tailing (zero screen capture), focus-gated
│                          hotkeys (~, F6, F7, F8, Ctrl+C, Alt+Shift+F, zero-capture dismiss),
│                          build/craft worker event draining, manual screen scans, and 500ms snapshot sync
├── worker_commands.rs     Companion UI / HTTP API / System Tray WebCmd dispatcher (drain_web_commands)
│                          and AsyncSyncTasks coordinator (poe.ninja price fetch, Ange sales sync, and
│                          single-flight trade2_sync_in_flight serialization across Merchant/Craft Stash/Surface Warm)
├── hud_cards.rs           Pure Direct2D HUD card builders (build_craft_solver_hud_card_with_meta,
│                          build_instant_price_card, capture_and_build_unveil_card, abbreviate_hud_mod_text),
│                          mtime-cached disk loaders (craft_prices, market_comps, eval_trees, poe2db),
│                          and reprice/Trade2 cooldown helpers + unit tests
├── desktop.rs             Single-instance Win32 mutex, dedicated System Tray thread (tray-icon),
│                          Win32 error dialog, and GPUI desktop loop lifecycle
├── web.rs                 Built-in loopback HTTP server (127.0.0.1:47821), CompanionSnapshot, WebCmd,
│                          and /api/* routes (data, settings, theme, toggle, screenshot, diag-files)
├── craft_lab_worker.rs    Dedicated Craft Lab solver worker thread (Expectimax/MDP + live surface cache)
├── build_worker.rs        Dedicated warm pob2.exe build & Ctrl+C item-upgrade comparison worker
├── theme_presets.rs       Built-in PoE2 dark-gold and high-contrast HUD/UI theme presets
└── gpui_*.rs              100% native GPUI (gpui 0.2.2) Companion UI views (zero WebView2):
                           gpui_app.rs (shell/router), gpui_craft_lab.rs, gpui_merchant.rs,
                           gpui_craft_stash.rs, gpui_playbook.rs, gpui_market.rs, gpui_sim.rs,
                           gpui_ange.rs, gpui_trades.rs, gpui_build.rs, gpui_ledger.rs,
                           gpui_maps.rs, gpui_charts.rs, gpui_primitives.rs
```

---

## 3. Runtime Thread & Data-Flow Architecture

1. **Main UI Thread (`desktop.rs` + `gpui_app.rs`):** Runs the native GPUI window (`gpui 0.2.2`, zero Chromium/WebView2). Reads immutable snapshots from `Arc<Mutex<CompanionSnapshot>>` and sends user actions via `mpsc::Sender<WebCmd>`. Closing the window hides it to the tray at 0% UI CPU/GPU.
2. **Win32 System Tray Thread (`desktop.rs`):** Dedicated blocking Win32 message loop owning the `tray-icon` menu; dispatches `WebCmd::ToggleHud`, `WebCmd::RefreshPrices`, `WebCmd::Quit`, and window restore events.
3. **Loopback HTTP Thread (`web.rs`):** Serves `127.0.0.1:47821` (falling back to any free loopback port) using the exact same `CompanionSnapshot` and `WebCmd` channel. Mutating POST routes require the `X-Poe2-Ledger: 1` header.
4. **Passive HUD Worker Thread (`hud_worker.rs` + `worker_commands.rs`):**
   - **GGG Developer Policy Invariant (enforced by unit test `ggg_policy_manual_capture_only_invariant`):** Strictly **3** screen-capture call sites exist in the entire runtime (`~` manual scan, `Alt+Shift+F` diagnostic capture, and manual `Ctrl+C`/`F8` unveil modal center-crop `<= 960x960`). Zero background polling or watchdog captures.
   - **Zero In-Map Captures:** While `engine.is_in_map()` is true, only `Client.txt` is tailed every 500ms.
   - **Single-Flight Trade2 Gate:** `AsyncSyncTasks.trade2_sync_in_flight` plus cross-process `trade2_rate_limit.lock` serializes all Trade2 requests across Merchant Repricer, Craft Stash scans, and Live Surface warming so concurrent clicks never trigger HTTP 429 storms.
5. **Dedicated Solver Workers (`craft_lab_worker.rs`, `build_worker.rs`):** Isolate heavy Expectimax/MDP solves and opt-in `pob2.exe` item diffs off the HUD loop so the DirectComposition overlay remains responsive (with a 15s `PENDING_CRAFT_HUD_TIMEOUT_MS` budget for deep 2-open-affix Ring/Amulet solves).

---

## 4. "Where to Find Things" Quick-Lookup Table

| If you want to… | Start here | Key symbols / notes |
|---|---|---|
| Change a currency price key or finishing cost (e.g. `Greater Iron Rune`, `Omen of Light`, `Catalyst`) | `crates/poe2-craft-solver/src/solver/prices.rs` & `crates/poe2-craft-solver/src/state.rs` | `SolverPrices`, `normalize_price_key`, `compute_finishing_cost`, `iron_rune_pct_per_socket` |
| Add or tweak a PoE2 orb, Essence, Forgemark, or Bloodvial legality rule | `crates/poe2-craft-solver/src/orbs/legal.rs` & `crates/poe2-craft-solver/src/orbs/apply.rs` | Legality checks (`min_ilvl`, `max_ilvl`, slot gates, crafted/fractured caps) + state transition kernels |
| Adjust slot crafting capabilities or catalyst tag weights | `crates/poe2-craft-solver/src/solver/capabilities.rs` | `SlotCapabilities`, `CATALYST_SPECS`, `CAT_TAG_*` |
| Tune Expectimax search depth, beam width, or MDP policy iteration | `crates/poe2-craft-solver/src/solver/expectimax.rs` | `run_expectimax_with_valuator`, `run_mdp`, `recommended_search_depth` |
| Fix clipboard item parsing, slot mapping, or visual target-slot highlights | `crates/poe2-craft-solver/src/parser/{mod.rs, classify.rs, highlight.rs}` | `parse_poe2_item`, `resolve_slot_key`, `build_visual_plan`, `build_item_warnings` |
| Add a new Trade2 Live Surface stratum or stat ID | `crates/poe2-merchant/src/live_surface/queries.rs` & `parse.rs` | `SUPPORTED_SURFACE_SLOTS`, `STAT_*`, query builders (`<= 4` unauth stat filters), `SurfaceListing` |
| Change how a slot prices items on the Live Surface | `crates/poe2-merchant/src/live_surface/slot_eval/{armour.rs, jewellery.rs, weapons.rs}` | `LiveSurfaceValuator`, `build.rs`, `extract.rs`, `robust_weighted_quantiles_cfg` |
| Debug Trade2 rate limiting / 429 cooldown notices | `crates/poe2-merchant/src/live_surface/rate_limit.rs` & `crates/poe2-ledger/src/hud_cards.rs` | Cross-process lockfile pacing + `format_trade2_sync_status_error` |
| Debug a `Ctrl+C` Direct2D HUD card (move text, HIT/MISS odds, runner-ups, icon stack) | `crates/poe2-ledger/src/hud_cards.rs` & `crates/poe2-win/src/overlay.rs` | `build_craft_solver_hud_card_with_meta`, `abbreviate_hud_mod_text`, `build_hit_miss_line_and_variance` |
| Debug `Ctrl+C` clipboard timing, `~` manual scan, `F6`/`F7`/`F8` hotkeys, or `Client.txt` zone tracking | `crates/poe2-ledger/src/hud_worker.rs` & `crates/poe2-win/src/input.rs` | `run_hud_worker`, `PENDING_CRAFT_HUD_TIMEOUT_MS`, `KeyEdgeTracker` |
| Debug Well of Souls / Reforging Bench unveil OCR & Echoes reroll EV | `crates/poe2-craft-solver/src/unveil.rs` & `crates/poe2-ledger/src/hud_cards.rs` | `parse_well_of_souls_ocr_positioned`, `rank_unveil_choices_with_valuator`, `capture_and_build_unveil_card` |
| Add a new Companion UI button/action (`WebCmd`) or background sync job | `crates/poe2-ledger/src/web.rs` & `crates/poe2-ledger/src/worker_commands.rs` | `WebCmd`, `CompanionSnapshot`, `drain_web_commands`, `AsyncSyncTasks` |
| Edit a Companion UI tab (Craft Lab, Merchant, Craft Stash, Market, Sim, Ange, Trades, Maps) | `crates/poe2-ledger/src/gpui_*.rs` | Native GPUI views wired from `gpui_app.rs` |
| Add or update a `pcb.exe` CLI subcommand | `crates/poe2-ledger-cli/src/main.rs` + subcommand modules | `advise.rs`, `craft_solve.rs`, `craft_stash.rs`, `merchant.rs`, `craft_sim.rs`, etc. |
| Fix stash icon matching or stack-digit OCR | `crates/poe2-core/src/{stash.rs, stack_digits.rs, occluder.rs}` | `StackDigitReader` (`Connectivity::Eight`), `find_tooltips_fast` (`<= 980x980`) |

---

## 5. 5-Step Recipe: Adding a New Slot or PoE2 Patch Mechanic

Use this exact 5-step vertical slice whenever PoE2 introduces a new crafting mechanic (for example, **1.0.1 unlocking `Bloodvial of Eldra` on Focus / Shield / Buckler**, or **Breach Catalyst `+3 -> +4` Skill Amulets**):

### Step 1 — Mod Data & Item State (`crates/poe2-craft-solver/src/{poe2db.rs, state.rs, parser/}`)
1. Refresh or verify the slot/mod entries in `poe2db_1_0.json` so `poe2db.rs` loads the exact mod family, `ilvl` gates, tags, and weights (e.g. `BloodmarkMod` entries on `Focus`, or `BreachMod` / Catalyst quality scaling on `Amulet`).
2. Update `state.rs` if the mechanic introduces a new projected stat, quality cap, or feature dimension (for example, `Amulet` quality `0% -> 40%` Breach Catalyst breakpoint scaling `+3` skills to `+4` when `Essence of the Breach` stamps `{ Fractured, Crafted } +20% to Maximum Quality`).
3. Update `parser/classify.rs` and `parser/mod.rs` so verbatim PoE2 `Ctrl+C` item text parses the new mod/tag/quality cleanly into `CraftState` and `ItemMeta`, and add a parser unit test in `parser/tests.rs`.

### Step 2 — Legality Gates & Transition Kernels (`crates/poe2-craft-solver/src/orbs/` & `solver/`)
1. Update `orbs/legal.rs` with the exact PoE2 1.0/1.0.1 eligibility constraints (e.g. enabling `Bloodvial of Eldra` on `SLOT_FOCUS` at `ilvl >= 65` while still rejecting Belts; enforcing that `Essence of the Breach` fractures itself and blocks subsequent Forgemarks/Bloodvials).
2. Implement or update the state transition in `orbs/apply.rs` and enable the move in `solver/capabilities.rs` (plus currency pricing in `solver/prices.rs` if a new currency/essence was added).
3. Add deterministic unit tests in `orbs/tests.rs` and `solver/tests.rs` verifying both legal execution and every illegal trap case.

### Step 3 — Live Trade2 Slot Surface (`crates/poe2-merchant/src/live_surface/`)
1. Add verified Trade2 stat IDs and declarative query strata (`<= 4` unauthenticated stat filters per query!) in `queries.rs`, keeping `active_spec_tags` synchronized so obsolete strata auto-prune.
2. Parse any newly surfaced mod/quality fields in `parse.rs` (`SurfaceListing`) and project them in `slot_eval/extract.rs`.
3. Update stratum construction (`slot_eval/build.rs`) and slot scoring (`slot_eval/{armour.rs, jewellery.rs, weapons.rs}` — e.g. `Focus` Eldra suffix bonus in `armour.rs`, or `+4` Breach Amulet stratum in `jewellery.rs`), then add offline regression tests in `live_surface/tests/{armour.rs, jewellery.rs, weapons.rs}`.

### Step 4 — HUD Card, Worker & CLI Wiring (`crates/poe2-ledger/` & `crates/poe2-ledger-cli/`)
1. Check `crates/poe2-ledger/src/hud_cards.rs` (`build_craft_solver_hud_card_with_meta`, `abbreviate_hud_mod_text`) and `crates/poe2-core/src/icons.rs` (`resolve_move_icon_stack`) so the new move renders with accurate icon badges, sublines, and non-ambiguous 28-char mod abbreviations on the Direct2D HUD.
2. Verify `pcb.exe advise` / `pcb.exe legal-moves` / `pcb.exe warm-surface` in `crates/poe2-ledger-cli/` surface the new move and slot cleanly (usually automatic via shared `poe2-craft-solver` and `poe2-merchant` types).

### Step 5 — Full Verification Gate
Run the workspace lint, release test suite, and `--selftest` inside Visual Studio Build Tools (`vcvars64.bat`):
```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --release
cargo build --release -p poe2-ledger
cargo build --release -p poe2-ledger-cli
```
Verify `poe2-crafting-bench.exe --selftest` passes and that `ggg_policy_manual_capture_only_invariant` still reports strictly 3 manual capture sites.

---

## 6. Local State Contract (`%LOCALAPPDATA%\poe2-ledger\`)

Durable user/event data and ephemeral derived caches live in separate files under `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\` using atomic `tmp -> rename` writes:

- `state.json` — Atomic latest stash/inventory snapshot (`schema_version`, `source: "screen_capture"`, `league`, `current_zone`, `stash`, `stash_total_div`, `inventory`, `ange`).
- `runs.jsonl` — Append-only per-map profit ledger (`area`, `duration_s`, `active_s`, `waystone`, `tablets`, `loot_delta`, `gross_div`, `cost_div`, `net_div`, `div_per_hr`).
- `craft_history.jsonl` / `trades.jsonl` — Durable append-only crafting and trade journals.
- `reprice_done.json` / `craft_stash_done.json` — Durable user completion sidecars decoupled from ephemeral `reprice_sheet.json` / `craft_stash_sheet.json` derived views.
- `trade2_rate_limit.lock` / `trade2_rate_limit.json` — Cross-process GGG Trade2 rate-limit pacing state.
- `live_surface_<slot>.json` / `eval_trees_1_0.bin` / `market_comps.json` — Local per-league valuator artifacts (excluded from git; never committed to `data/`).
