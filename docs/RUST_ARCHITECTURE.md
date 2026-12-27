# poe2-ledger Architecture & Developer Onboarding Guide

Native Rust **8-crate** workspace powering the Path of Exile 2 crafting advisor (`poe2-crafting-bench.exe` / `pcb.exe`), live pricer, merchant workbench, stash wealth ledger, map profit tracker, and 100% passive DirectComposition/Direct2D HUD.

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
| `poe2-craft-solver` | `crates/poe2-craft-solver` | `#![forbid(unsafe_code)]` (`opt-level = 3`) | Zero-UI, zero-OS PoE2 1.0 crafting parser & rules engine: verbatim clipboard parser, `poe2db_1_0.json` & `base_items_1_0.json` loaders, orb/omen legality gates, the exact draw odds every engine shares (`draw.rs`), the one list of estimates (`estimates.rs`), `SolverPrices`, and Well of Souls / Reforging Bench OCR parser. |
| `poe2-craft-sim` | `crates/poe2-craft-sim` | Safe Rust (`opt-level = 3`) | Headless PoE2 1.0 crafting probability & simulation math: single-step odds/confidence intervals, `ilvl` sweetspot dilution sweeps, absorbing Markov chains `(I - Q)`, and Monte Carlo batch profit funnels. |
| `poe2-merchant` | `crates/poe2-merchant` | `#![forbid(unsafe_code)]` (`opt-level = 3`) | V3 Unified Live Pricer (`v3_pricer.rs`), Self-Learning Local Factor Model (`local_model.rs`), Concrete-Outcome Craft Advisor (`craft_advisor/`), 10-slot Declarative Recipe Scanner (`recipes.rs`), live Trade2 comps (`live_comps/`), item-text normalizer (`poe2price.rs`), and atomic sidecars (`RepriceSheet`, `CraftStashSheet`, `CraftPlaybook`, `CraftHistoryRecord`, Ange sales/history, trade logs). |
| `poe2-core` | `crates/poe2-core` | Safe Rust (`opt-level = 3`) | Platform-independent vision, stash + stack-digit OCR, Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets, `poe.ninja` + Trade2 (`securable`) clients, `Client.txt` tailer, `state.json` / `runs.jsonl` ledger, `reprice.rs`, `craft_stash.rs`, `pob2_bridge.rs`, and rare clipboard parser. |
| `poe2-win` | `crates/poe2-win` | Windows FFI (`windows 0.62`) | Native Win32/WinRT OS layer: game window discovery, GDI (`CreateDIBSection`) capture, DirectComposition + Direct2D/DirectWrite click-through HUD (visible to screenshot and recording tools; hidden with `WDA_EXCLUDEFROMCAPTURE` only while the app captures the screen itself), WinRT `Windows.Media.Ocr`, non-invasive key polling, Windows Credential Manager, and isolated PoE sign-in. |
| `poe2-ledger` | `crates/poe2-ledger` | Windows desktop binary | Standalone `poe2-crafting-bench.exe`: GGG-policy-compliant manual-trigger (`~`) click-through overlay, native GPUI (`gpui 0.2.2`) Companion UI, Win32 System Tray thread, loopback HTTP API (`127.0.0.1:47821`), and dedicated background workers. |
| `poe2-ledger-cli` | `crates/poe2-ledger-cli` | CLI binary | Scriptable `pcb.exe` over the exact same headless crates & on-disk files: `advise`, `price-item`, `unveil`, `brief`, `legal-moves`, `live-comps`, `model`, `recipes`, `craft-stash`, `merchant`, `sales`, `login`, `odds`, `sweetspot`, `markov`, `funnel`, `history`, `last`, `session`, `trades`, `market`, `regex`, `filter`, `mcp`, `skill`, `scan-stash`, `simulate-hud`, `prices`, `state`, `runs`. |

---

## 2. Submodule Maps (Modular Architecture)

### 2.1 `crates/poe2-craft-solver/src/` — Headless Parser & Crafting Rules Engine

```text
poe2-craft-solver/src/
├── lib.rs                 Public API facade & legal-moves report orchestration
├── state.rs               Compact CraftState, ItemMeta, slot constants, projected defences,
│                          and finishing cost helpers
├── poe2db.rs              PoE2 1.0 mod database loader (poe2db_1_0.json): families, tiers, weights,
│                          Essence / Desecrated / Lord / Bloodmark / Breach mod tables
├── base_items.rs          Canonical PoE2 base item metadata, armour/weapon base tiers, top-tier ratios
├── draw.rs                Exact draw odds shared by the simulator and the advisor: by weight without
│                          repeating a group, and the Well of Souls choices
├── estimates.rs           Every number or rule the game data lacks, with its source and confidence
├── golden_tests.rs        Replays the hand-checked odds in tests/golden/, as the simulator and advisor do
├── unveil.rs              Well of Souls & Reforging Bench positioned WinRT OCR line parser
├── parser/
│   ├── mod.rs             Verbatim PoE2 Ctrl+C / Ctrl+Alt+C clipboard parser -> ParsedItem + state_from_parsed
│   ├── classify.rs        Slot resolution (resolve_slot_key), buyout parsing, mod classification
│   ├── highlight.rs       VisualModSlot plan builder, target-slot highlighting, item crafting warnings
│   └── tests.rs           Parser, slot classification, and highlight regression tests
├── orbs/
│   ├── mod.rs             Orb & currency module facade, action decoder and move descriptions
│   ├── legal.rs           PoE2 1.0 legality gates (min_ilvl, max_ilvl, crafted/fractured/desecrated caps,
│   │                      Forgemark/Bloodvial slot eligibility, Omen cross-side rules)
│   ├── removal.rs         Which held mods an orb can remove (Annul, Whittling, Erasure, Omen of Light)
│   └── tests.rs           Orb legality unit tests
└── solver/
    ├── mod.rs             Solver facade & public re-exports
    ├── capabilities.rs    Per-slot crafting capabilities (SlotCapabilities), catalyst specs & tag weights
    ├── prices.rs          SolverPrices currency table, poe.ninja key normalization, finishing cost pricing
    └── report.rs          Deterministic legal-moves enumeration & blocked-move explanation engine
```

### 2.2 `crates/poe2-merchant/src/` — V3 Pricer, Local Factor Model, Craft Advisor & Merchant Sidecars

```text
poe2-merchant/src/
├── lib.rs                 Public facade & re-exports
├── paths.rs               Per-league %LOCALAPPDATA%\poe2-ledger\leagues\<slug>\ path resolvers
├── rate_limit.rs          Cross-process lockfile (trade2_rate_limit.lock + .json) pacing & X-Rate-Limit parser
├── v3_pricer.rs           Stage A/B Unified Live Pricer (Local Factor Model -> gated live comps)
├── local_model.rs         Self-learning per-slot Local Factor Model + hand-tunable model_overrides.json
├── poe2price.rs           Normalized Ctrl+Alt+C + Q20/Iron projection (pure text, no external program)
├── unique_rolls.rs        Unique explicit roll-percentile analyzer & high-roll Trade2 comp gating
├── recipes.rs             10-slot Declarative Recipe Scanner (craft_recipes.json) & PoE2 1.0 legality validator
├── craft_advisor/
│   ├── mod.rs             V3 Concrete-Outcome Craft Advisor facade (advise_item_v3 & progressive preview)
│   ├── pool_eval.rs       Pure data-driven 1-draw, k-draw, and Abyssal Lord N-mod pool probability engine
│   ├── moves/             Data-driven candidate move generator, one file per kind of craft
│   │   ├── mod.rs         generate_candidate_moves: gathers what every craft needs, then calls each in order
│   │   ├── rules.rs       What the game lets an item take, and which currency fits its slot
│   │   ├── prices.rs      Live currency prices; a move whose currency has no price is skipped
│   │   ├── factors.rs     What a mod multiplies the item's price by
│   │   ├── finish.rs      Sell, reveal a hidden mod, or finish with quality and runes
│   │   ├── open_slot.rs   Bones and Greater Exalted Orbs
│   │   ├── chaos.rs       Omen of Whittling + Greater Chaos Orb
│   │   ├── flux.rs        Void Flux
│   │   ├── essences.rs    Essence of the Breach and Essence of Horror
│   │   ├── forgemark.rs   One or two Forgemarks
│   │   └── cycle.rs       The Perfect Essence and bone loop beside Fractured mods
│   ├── eval.rs            Deduplicated Stage C outcome pricer, ratio anchoring, downside hurdle, & rerank_advisor_moves
│   ├── synth.rs           Canonical PoE2 Ctrl+C item text synthesizer (exact integer Catalyst & Q20/Iron projection)
│   ├── unveil.rs          2–3 choice Well of Souls unveil ranker & Echoes reroll guidance
│   ├── golden_tests.rs    Replays the solver's hand-checked odds through the advisor
│   ├── tests.rs           Advisor, pool math, P0/P1, and offline latency regression suite
│   └── tests/             move_snapshots: everything the move generator says about a set of items
├── live_comps/            2-step auto-relaxing live Trade2 comparable fetcher, disk cache & JSONL ingest
├── sheet.rs               RepriceSheet, atomic fsync+rename persistence, and reprice_done.json sidecars
├── craft_stash.rs         CraftStashSheet models, batch completion sidecars, and stash audit helpers
├── playbook.rs            CraftPlaybook strategy persistence & schema validation
├── history.rs             Durable append-only craft_history.jsonl ledger
├── ange.rs                Ange merchant sales history fetcher, caching, and P&L summarization
├── trades.rs              Client.txt trade history parser and trades.jsonl journal
├── outcomes.rs            Outcome branch builder (HIT/MISS variance & distribution cards)
└── brief/                 Structured crafting & merchant brief formatters (shared by CLI + GPUI)
```

### 2.3 `crates/poe2-ledger/src/` — Desktop App, Passive HUD Worker & Native GPUI UI

```text
poe2-ledger/src/
├── main.rs                Crisp binary entrypoint (#![windows_subsystem = "windows"]): clap Args,
│                          --selftest, logging & asset/state dir resolution, startup league migration,
│                          AtomicFlagGuard, and desktop/server/worker startup wiring
├── hud_worker.rs          run_hud_worker: the loop of the passive DirectComposition HUD worker thread
│   │                      (poe2-crafting-bench-worker); calls one HudWorker method per phase, in order
│   ├── state.rs           HudWorker state struct, its startup (threads, channels) and shutdown (field) order
│   ├── decide.rs          Pure decisions: hotkey focus gates (route_hotkey), scenes, clipboard wait, tick sleep
│   ├── surface.rs         HudSlot: creates, draws and drops the overlay window, with a fake for tests
│   ├── sync.rs            Leagues, prices, WebCmd drain, window tracking, Client.txt tail, HUD clear, 500ms snapshot
│   ├── hotkeys.rs         Hotkey actions: F9 live comps, toggle, rare check, Ctrl+V equip
│   ├── overlays.rs        F6 reprice and F7 craft stash overlays
│   ├── item_copy.rs       Ctrl+C: loading card, Unique price card, auto-unveil, PoB2 comparison
│   ├── worker_events.rs   Results from the build, Craft Lab and Unique comps threads
│   ├── scans.rs           Manual screen reads: ~ scan, F8 unveil/Expedition, diagnostics capture
│   └── tests.rs           Phase tests on a fake overlay (no clipboard, screen, game window or network)
├── worker_commands.rs     Companion UI / HTTP API / System Tray WebCmd dispatcher (drain_web_commands)
│   │                      and AsyncSyncTasks coordinator (poe.ninja price fetch and the single-flight
│   │                      trade2_sync_in_flight serialization across Merchant sheet/live tabs/Craft Stash)
│   ├── ange.rs            Ange sign-in, sign-out and sales sync
│   ├── trade_jobs.rs      Trade2 jobs: recipes, merchant sheet, live tabs, craft stash scan
│   └── trades_scan.rs     Client.txt trade scan
├── hud_cards.rs           Fills the HUD cards the overlay draws (build_v3_advisor_hud_card,
│                          build_instant_price_card, capture_and_build_unveil_card, abbreviate_hud_mod_text),
│                          mtime-cached disk loaders (craft_prices, market_comps, poe2db),
│                          and reprice/Trade2 cooldown helpers + unit tests
├── desktop.rs             Single-instance Win32 mutex, dedicated System Tray thread (tray-icon),
│                          Win32 error dialog, and GPUI desktop loop lifecycle
├── web.rs                 Built-in loopback HTTP server (127.0.0.1:47821), CompanionSnapshot, WebCmd,
│                          and /api/* routes (data, settings, theme, toggle, screenshot, diag-files)
├── craft_lab_worker.rs    Dedicated V3 Craft Lab advisor worker thread (progressive Stage A preview + Stage B/C)
├── build_worker.rs        Dedicated warm pob2.exe build & Ctrl+C item-upgrade comparison worker
├── theme_presets.rs       Built-in PoE2 dark-gold and high-contrast HUD/UI theme presets
└── gpui_*.rs              100% native GPUI (gpui 0.2.2) Companion UI views (zero WebView2):
                           gpui_app.rs (shell/router), gpui_craft_lab.rs, gpui_merchant.rs,
                           gpui_craft_stash.rs, gpui_playbook.rs, gpui_market.rs, gpui_sim.rs,
                           gpui_ange.rs, gpui_trades.rs, gpui_build.rs, gpui_filter_tab.rs,
                           gpui_ledger.rs, gpui_maps.rs, gpui_charts.rs, gpui_primitives.rs
```

### 2.4 `crates/poe2-win/src/` — Windows Layer & Overlay

Drawing a frame has two halves. The layout modules turn a `HudScene` into a list of `DrawOp`s without touching Windows, and `painter.rs` plays that list back with Direct2D. Tests compare the list.

```text
poe2-win/src/
├── lib.rs                 Public modules
├── capture.rs             GdiCapturer (CreateDIBSection) and WindowTracker (finds the game window)
├── input.rs               KeyEdgeTracker, KeyPollSnapshot -> HotkeyAction, ScanKey
├── ocr.rs                 WinRtOcr
├── credential.rs          Windows Credential Manager storage
├── poe_login.rs           Isolated browser sign-in
├── gpu.rs                 Gives video memory back after the companion window hides
├── overlay.rs             Module list and public names
└── overlay/
    ├── win.rs             CompositionHud: the click-through window, its DirectComposition surface, minimize guard
    ├── painter.rs         DrawOp -> Direct2D/DirectWrite calls, icon bitmaps, brush and font caches
    ├── canvas.rs          Canvas, DrawOp and the basic shapes, colours and fonts layout can ask for
    ├── fonts.rs           Size, weight and alignment of every font
    ├── scene.rs           Whole frame in paint order: price labels, summary, cutouts, cards, filter badges
    ├── craft_card.rs      Craft card: CraftCard::plan decides the size, then one method per section
    ├── craft_geometry.rs  Craft card positions that depend on how much there is to show
    ├── craft_text.rs      Craft card wording and colours
    ├── upgrade_card.rs    Upgrade and price card
    ├── unveil_card.rs     Well of Souls card
    ├── expedition_card.rs Expedition reward prices
    └── tests/             scenes.rs (sample frames) and scene_snapshots (their drawing steps)
```

---

## 3. Runtime Thread & Data-Flow Architecture

1. **Main UI Thread (`desktop.rs` + `gpui_app.rs`):** Runs the native GPUI window (`gpui 0.2.2`, zero Chromium/WebView2). Reads immutable snapshots from `Arc<Mutex<CompanionSnapshot>>` and sends user actions via `mpsc::Sender<WebCmd>`. Closing the window hides it to the tray at 0% UI CPU/GPU.
2. **Win32 System Tray Thread (`desktop.rs`):** Dedicated blocking Win32 message loop owning the `tray-icon` menu; dispatches `WebCmd::ToggleHud`, `WebCmd::RefreshPrices`, `WebCmd::Quit`, and window restore events.
3. **Loopback HTTP Thread (`web.rs`):** Serves `127.0.0.1:47821` (falling back to any free loopback port) using the exact same `CompanionSnapshot` and `WebCmd` channel. Mutating POST routes require the `X-Poe2-Ledger: 1` header.
4. **Passive HUD Worker Thread (`hud_worker.rs` + `hud_worker/` + `worker_commands.rs`):**
   - **GGG Developer Policy Invariant (enforced by unit test `ggg_policy_manual_capture_only_invariant`):** Strictly **3** screen-capture call sites exist in the entire runtime (`~` manual scan, `Alt+Shift+F` diagnostic capture, and manual `Ctrl+C`/`F8` unveil modal center-crop `<= 960x960`). Zero background polling or watchdog captures.
   - **One chat command per key press (`ggg_policy_one_chat_command_per_key_press`):** `F5` types `/hideout` through `poe2-win/src/chat.rs`, the only code that sends keys to the game.
   - **Zero In-Map Captures:** While `engine.is_in_map()` is true, only `Client.txt` is tailed every 500ms.
   - **Single-Flight Trade2 Gate:** `AsyncSyncTasks.trade2_sync_in_flight` plus cross-process `trade2_rate_limit.lock` serializes all Trade2 requests across the merchant sheet, live tabs and Craft Stash scans, and between processes, so concurrent clicks never trigger HTTP 429 storms.
5. **Dedicated Advisor Workers (`craft_lab_worker.rs`, `build_worker.rs`):** Isolate V3 pricing/outcome evaluation and opt-in `pob2.exe` item diffs off the HUD loop so the DirectComposition overlay renders progressive Stage A previews immediately and stays responsive.

---

## 4. "Where to Find Things" Quick-Lookup Table

| If you want to… | Start here | Key symbols / notes |
|---|---|---|
| Change a currency price key or finishing cost (e.g. `Greater Iron Rune`, `Omen of Light`, `Catalyst`) | `crates/poe2-craft-solver/src/solver/prices.rs` & `crates/poe2-craft-solver/src/state.rs` | `SolverPrices`, `normalize_price_key`, `compute_finishing_cost`, `iron_rune_pct_per_socket` |
| Add or tweak a PoE2 orb, Essence, Forgemark, or Bloodvial legality rule | `crates/poe2-craft-solver/src/orbs/legal.rs` | Legality checks (`min_ilvl`, `max_ilvl`, slot gates, crafted/fractured caps) |
| Change how a mod is drawn, or a number the game data lacks | `crates/poe2-craft-solver/src/draw.rs` & `crates/poe2-craft-solver/src/estimates.rs` | `Draw`, `shares_group`, `Estimate`. `poe2-craft-sim` and `poe2-merchant` replay the golden cases in `crates/poe2-craft-solver/tests/golden/` |
| Adjust slot crafting capabilities or catalyst tag weights | `crates/poe2-craft-solver/src/solver/capabilities.rs` | `SlotCapabilities`, `CATALYST_SPECS`, `CAT_TAG_*` |
| Tune V3 candidate move generation, pool math, or outcome EV hurdles | `crates/poe2-merchant/src/craft_advisor/{pool_eval.rs, moves/, eval.rs}` | `evaluate_normal_pool_move`, `evaluate_lord_pool_move`, `generate_candidate_moves`, `rerank_advisor_moves` |
| Fix clipboard item parsing, slot mapping, or visual target-slot highlights | `crates/poe2-craft-solver/src/parser/{mod.rs, classify.rs, highlight.rs}` | `parse_poe2_item`, `resolve_slot_key`, `build_visual_plan`, `build_item_warnings` |
| Tune V3 Unified Live Pricer, Local Factor Model, or Trade2 live comp queries | `crates/poe2-merchant/src/{v3_pricer.rs, local_model.rs, live_comps/}` | `price_item_v3`, `LocalFactorModel`, `fetch_live_comps_auto`, `build_live_comp_search_query` |
| Debug Trade2 rate limiting / 429 cooldown notices | `crates/poe2-merchant/src/rate_limit.rs` & `crates/poe2-ledger/src/hud_cards.rs` | Cross-process lockfile pacing + `format_trade2_sync_status_error` |
| Debug a `Ctrl+C` Direct2D HUD card (move text, HIT/MISS odds, runner-ups, icon stack) | `crates/poe2-ledger/src/hud_cards.rs` (content) & `crates/poe2-win/src/overlay/{craft_card.rs, craft_text.rs}` (layout and wording) | `build_v3_advisor_hud_card`, `abbreviate_hud_mod_text`, `CraftCard`. After an intended layout change, rewrite `scene_snapshots.txt` as CONTRIBUTING describes |
| Change how any overlay element looks | `crates/poe2-win/src/overlay/scene.rs` and the card's own file | `Canvas`, `DrawOp`; only `painter.rs` calls Direct2D |
| Update the item filter's bases and mod tiers | `tools/build-filter-db.py` | Writes `data/items/filter-db.json` from `poe2db_1_0.json`; read by `crates/poe2-core/src/item_filter.rs` |
| Debug `Ctrl+C` clipboard timing, `~` manual scan, `F6`/`F7`/`F8` hotkeys, or `Client.txt` zone tracking | `crates/poe2-ledger/src/hud_worker/{decide.rs, hotkeys.rs, item_copy.rs, overlays.rs, scans.rs, sync.rs}` & `crates/poe2-win/src/input.rs` | `route_hotkey`, `HudWorker`, `PENDING_CRAFT_HUD_TIMEOUT_MS` (in `hud_worker.rs`), `KeyEdgeTracker` |
| Debug Well of Souls / Reforging Bench unveil OCR & Echoes reroll EV | `crates/poe2-craft-solver/src/unveil.rs`, `crates/poe2-merchant/src/craft_advisor/unveil.rs` & `crates/poe2-ledger/src/hud_cards.rs` | `parse_well_of_souls_ocr_positioned`, `evaluate_well_unveil_options_v3`, `capture_and_build_unveil_card` |
| Add a new Companion UI button/action (`WebCmd`) or background sync job | `crates/poe2-ledger/src/web.rs` & `crates/poe2-ledger/src/worker_commands.rs` | `WebCmd`, `CompanionSnapshot`, `WebCmdCtx::handle`, `AsyncSyncTasks` |
| Edit a Companion UI tab (Craft Lab, Merchant, Craft Stash, Market, Sim, Ange, Trades, Maps) | `crates/poe2-ledger/src/gpui_*.rs` | Native GPUI views wired from `gpui_app.rs` |
| Add or update a `pcb.exe` CLI subcommand | `crates/poe2-ledger-cli/src/main.rs` + subcommand modules | `advise.rs`, `item_cmd.rs`, `craft_stash.rs`, `merchant.rs`, `craft_sim.rs`, etc. |
| Fix stash icon matching or stack-digit OCR | `crates/poe2-core/src/{stash.rs, stack_digits.rs, occluder.rs}` | `StackDigitReader` (`Connectivity::Eight`), `find_tooltips_fast` (`<= 980x980`) |

---

## 5. 5-Step Recipe: Adding a New Slot or PoE2 Patch Mechanic

Use this exact 5-step vertical slice whenever PoE2 introduces a new crafting mechanic (for example, **1.0.1 unlocking `Bloodvial of Eldra` on Focus / Shield / Buckler**, or **Breach Catalyst `+3 -> +4` Skill Amulets**):

### Step 1 — Mod Data & Item State (`crates/poe2-craft-solver/src/{poe2db.rs, state.rs, parser/}`)
1. Refresh or verify the slot/mod entries in `poe2db_1_0.json` so `poe2db.rs` loads the exact mod family, `ilvl` gates, tags, and weights (e.g. `BloodmarkMod` entries on `Focus`, or `BreachMod` / Catalyst quality scaling on `Amulet`).
2. Update `state.rs` if the mechanic introduces a new projected stat, quality cap, or feature dimension (for example, `Amulet` quality `0% -> 40%` Breach Catalyst breakpoint scaling `+3` skills to `+4` when `Essence of the Breach` stamps `{ Fractured, Crafted } +20% to Maximum Quality`).
3. Update `parser/classify.rs` and `parser/mod.rs` so verbatim PoE2 `Ctrl+C` item text parses the new mod/tag/quality cleanly into `CraftState` and `ItemMeta`, and add a parser unit test in `parser/tests.rs`.

### Step 2 — Legality Gates & Odds (`crates/poe2-craft-solver/src/`)
1. Update `orbs/legal.rs` with the exact PoE2 1.0/1.0.1 eligibility constraints (e.g. enabling `Bloodvial of Eldra` on `SLOT_FOCUS` at `ilvl >= 65` while still rejecting Belts; enforcing that `Essence of the Breach` fractures itself and blocks subsequent Forgemarks/Bloodvials).
2. Work out new odds with `draw.rs`, put any number the game data lacks in `estimates.rs`, and enable the move in `solver/capabilities.rs` (plus currency pricing in `solver/prices.rs` if a new currency/essence was added).
3. Add deterministic unit tests in `orbs/tests.rs` verifying the legal move and every illegal trap case.

### Step 3 — V3 Pricer, Data-Driven Pool & Live Comps (`crates/poe2-merchant/src/`)
1. Verify `poe2-merchant/src/craft_advisor/pool_eval.rs` and `moves/` derive the new mechanic's mod pool, exclusions, and exact draw probabilities purely from `poe2db_1_0.json` + live `SolverPrices` (zero hardcoded mod tables or fallback prices).
2. Add any new Trade2 stat IDs or query filters (`<= 4` unauthenticated stat filters) in `live_comps/query.rs` and add unit tests in `craft_advisor/tests.rs` & `live_comps/tests.rs`.

### Step 4 — HUD Card, Worker & CLI Wiring (`crates/poe2-ledger/` & `crates/poe2-ledger-cli/`)
1. Check `crates/poe2-ledger/src/hud_cards.rs` (`build_v3_advisor_hud_card`, `abbreviate_hud_mod_text`) and `crates/poe2-core/src/icons.rs` (`resolve_move_icon_stack`) so the new move renders with accurate icon badges and sublines on the Direct2D HUD.
2. Verify `pcb.exe advise` / `pcb.exe legal-moves` / `pcb.exe live-comps` in `crates/poe2-ledger-cli/` surface the new move and slot cleanly (usually automatic via shared `poe2-craft-solver` and `poe2-merchant` types).

### Step 5 — Full Verification Gate
Run the strict quality gate (clippy `-D warnings` + zero production unwraps, full release test suite, zero-hardcoding guard, hygiene guard, doc-drift guard, release builds, and `--selftest`):
```powershell
powershell -ExecutionPolicy Bypass -File tools/quality-gate.ps1 -WithBuild
```

---

## 6. Local State Contract (`%LOCALAPPDATA%\poe2-ledger\`)

Durable user/event data and ephemeral derived caches live in separate files under `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\` using atomic `tmp -> rename` writes:

- `state.json` — Atomic latest stash/inventory snapshot (`schema_version`, `source: "screen_capture"`, `league`, `current_zone`, `stash`, `stash_total_div`, `inventory`, `ange`).
- `runs.jsonl` — Append-only per-map profit ledger (`area`, `duration_s`, `active_s`, `waystone`, `tablets`, `loot_delta`, `gross_div`, `cost_div`, `net_div`, `div_per_hr`).
- `craft_history.jsonl` / `trades.jsonl` — Durable append-only crafting and trade journals.
- `reprice_done.json` / `craft_stash_done.json` — Durable user completion sidecars decoupled from ephemeral `reprice_sheet.json` / `craft_stash_sheet.json` derived views.
- `trade2_rate_limit.lock` / `trade2_rate_limit.json` — Cross-process GGG Trade2 rate-limit pacing state.
- `local_factor_model.json` / `model_overrides.json` / `model_observations.jsonl` / `live_comps_cache.json` — Local per-league V3 pricing & self-learning model files (excluded from git; never committed to `data/`).
