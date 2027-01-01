# Contributing to poe2-ledger

This document defines the **engineering standards, architectural boundaries, and programmatic gates** for every contributor — human or AI agent — working in `poe2-ledger`. Read [docs/CORE_OUTCOMES_AND_INVARIANTS.md](docs/CORE_OUTCOMES_AND_INVARIANTS.md) first; every engineering decision serves those outcomes in strict priority order.

---

## 1. Engineering Standards (Programmatically Enforced)

Ad-hoc patches bolted onto giant files cause hidden regressions. Every change MUST pass `tools/quality-gate.ps1` (which runs `python tools/check-structure.py` + strict workspace `clippy` + full tests), enforced both locally and in CI (`.github/workflows/rust.yml`).

### Hard Structural Budgets (`tools/check-structure.py` + `tools/structure-ratchet.json`)

| Rule | Standard for New / Refactored Code | Enforcement |
|---|---|---|
| **Production file length** | **`<= 800` non-test lines** *(target `250–600`, one clear responsibility)* | Hard CI fail on new files; legacy monoliths are ratcheted in `tools/structure-ratchet.json` and **may only shrink** |
| **Test file length** | **`<= 1,000` lines** *(split by domain topic under `tests/` or `<mod>/tests/`)* | Hard CI fail on new test files; legacy test dumps are ratcheted and **may only shrink** |
| **Production function length** | **`<= 120` lines** *(target `20–60`, single logical step)* | Hard CI fail on new functions; legacy long functions are ratcheted and **may only shrink** |
| **Parameter count** | **`<= 6` parameters** *(group related args into a typed `struct`)* | Zero new `#[allow(clippy::too_many_arguments)]` in production code (ratcheted) |
| **Warning suppressions** | **Zero silent `#[allow(...)]`** in production code | Any new production `#[allow(...)]` MUST carry an inline `// allow: <reason>` comment (ratcheted) |
| **Panics & debug macros** | **Zero** `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, `unimplemented!()`, `dbg!()` in production | Denied at workspace level in `Cargo.toml` (`[workspace.lints.clippy]`) |
| **Memory safety** | **`#![forbid(unsafe_code)]`** on every pure domain crate (`poe2-cv`, `poe2-craft-solver`, `poe2-craft-sim`, `poe2-merchant`) | Hard CI fail in `tools/check-structure.py` |
| **Zero hardcoding** | **Zero** hardcoded fallback currency prices (`price_div_or(`), slot/mod special-case lists, or guessed hit rates | Hard CI fail in `tools/quality-gate.ps1` + `tools/check-structure.py` |

**The Extract-Before-Extending Law:** If you need to add logic to a file listed in `tools/structure-ratchet.json` (e.g., `local_model.rs`, `eval.rs`, `pool_eval.rs`, `mdp_policy.rs`, `gpui_app.rs`, `craft_advisor/tests.rs`), **extract a clean cohesive submodule first** and run `python tools/check-structure.py --tighten` to lock in the smaller ratchet. Never grow a monolith.

---

## 2. Architectural Laws (Single Source of Truth)

Every recurring bug class in this repository has come from split pipelines or duplicated heuristics. Follow these four architectural contracts strictly:

1. **One Typed Item Transition Pipeline (No Split String Mutations):**
   - Any crafting transition (changing rarity, adding/removing/fracturing/desecrating mods, refreshing local Armour/Evasion/ES or Weapon DPS headers) MUST go through ONE single transition helper so rarity, explicit mods, and computed local headers can **never** drift out of sync (e.g., Normal→Magic Transmute must always recompute augmented local defences/DPS).
   - Never mutate raw clipboard text in one module and assume another module will remember to refresh headers.
2. **One Authoritative Valuation & Confidence Contract:**
   - Price estimation, comp-bracket dominance, socket-tier support (`0..=normal_max` vs `+1S` Exceptional), and confidence gating live in ONE place.
   - Downstream callers (`base_scanner`, `craft_advisor`, `mdp_policy`, `gpui_*`, `pcb`) MUST consume that verdict directly — never re-derive a parallel confidence score or introduce a discontinuous `Magic -> Rare` scaling cliff.
3. **One Unified Crafting Accounting Standard:**
   - Every crafting path (single-step, multi-step Bellman, cyclic SCC, or archetype MDP) MUST account honestly for **every** mod and currency cost required to reach its priced state. Never credit a 2–3 mod partial craft with the price of 5–6 mod finished Trade2 comps, and never allow a buyer-accessible risk-free one-way conversion to manufacture free arbitrage (`net <= 0`).
4. **Data Before Code (No Heuristic Band-Aids for Missing Comps):**
   - Before adding *any* calibration or clamping rule in Rust, inspect the underlying market data per `(slot_key, socket_tier, rarity)` first.
   - If a socket tier or base tier lacks real floor comps (`< 20` prototypes), gate it honestly as `[LOW_CONF]` and fix the data collector (`poe2-market-db`) rather than stacking another compensation rule in `eval.rs`.
   - Any change affecting valuation or search MUST verify out-of-sample non-regression via `pcb model eval` (`VW-Clearing-MAE`, `>= 5d` Ange MdAPE, Walk-Forward MdAPE) before keeping.

---

## 3. Workspace Layout & Enforced Layering (8 Crates)

Cross-layer imports are enforced programmatically by `tools/check-structure.py`:

| Crate | Path | Responsibility | Enforced Boundary |
|---|---|---|---|
| `poe2-cv` | `crates/poe2-cv` | Pure-Rust image/CV primitives (`ImageBgr`, `ImageGray`, resize, connected components, direct + `rustfft` 2D NCC). | `#![forbid(unsafe_code)]`; zero `windows`/`gpui`/`ureq`/upper crates |
| `poe2-craft-solver` | `crates/poe2-craft-solver` | PoE2 1.0 crafting parser & rules engine: clipboard parser, `poe2db_1_0.json` & `base_items_1_0.json` loaders, orb/omen legality gates, `SolverPrices`, Well/Reforge OCR parser. | `#![forbid(unsafe_code)]`; zero `windows`/`gpui`/`ureq`/upper crates |
| `poe2-craft-sim` | `crates/poe2-craft-sim` | Headless crafting probability & simulation math: single-step odds/CI, ilvl sweetspot sweeps, absorbing Markov chains `(I - Q)`, Monte Carlo funnels. | `#![forbid(unsafe_code)]`; zero `windows`/`gpui`/`ureq`/upper crates |
| `poe2-merchant` | `crates/poe2-merchant` | V3 Unified Live Pricer (`v3_pricer.rs`), Self-Learning Local Factor Model (`local_model.rs`), Concrete-Outcome Craft Advisor (`craft_advisor/`), Normal Base Scanner (`base_scanner.rs`), Recipe Scanner (`recipes.rs`), live Trade2 comps (`live_comps/`), atomic sidecars. | `#![forbid(unsafe_code)]`; zero `windows`/`gpui`/`poe2_win` |
| `poe2-core` | `crates/poe2-core` | Stash/inventory vision (`stash.rs`, `stack_digits.rs`, `occluder.rs`), `OverlayEngine`, `PriceBook`/`NinjaClient`/`TradeClient`, `reprice.rs`, `craft_stash.rs`, `PlayerState`/`HudTheme`/`MapRunTracker`, `ClientLogTailer`. | Zero `gpui`/`poe2_win` |
| `poe2-win` | `crates/poe2-win` | Windows-only OS layer: `CompositionHud` DirectComposition/Direct2D overlay (`overlay/`), GDI capture (`capture.rs`), hotkeys (`input.rs`), `WinRtOcr` (`ocr.rs`), `/hideout` (`chat.rs`). | Layout pure & testable; only `painter.rs` calls Direct2D |
| `poe2-ledger` | `crates/poe2-ledger` | Thin native GPUI desktop shell (`poe2-crafting-bench.exe`), Win32 System Tray, single-instance mutex, background workers (`main.rs`). | Thin view ONLY: no `Draw` pool math or hand-built Trade2 URLs in `gpui_*.rs`; zero WebView2 |
| `poe2-ledger-cli` | `crates/poe2-ledger-cli` | Thin scriptable CLI (`pcb.exe`) over the exact same headless crates & on-disk files. | Thin adapter ONLY: zero `gpui`/`ureq` |

---

## 4. Target Module Decomposition Map (De-Monolithing Guide)

When touching any ratcheted monolith, extract code into these canonical submodules (each `<= 600` lines):

- **`crates/poe2-merchant/src/local_model/`** *(replacing 16k-line `local_model.rs`)*:
  - `mod.rs` (types & public API), `features.rs` (canonical feature & header extraction), `splines.rs` (additive curve fit & inference), `comp_bracket.rs` (kNN dominance bracket), `confidence.rs` (calibrated support & socket-tier gating), `archetypes.rs` (MDP archetype discovery), `seed.rs` (cache ingestion), `eval_cv.rs` (decontaminated walk-forward & chronological CV), `tests/` (split by concern).
- **`crates/poe2-merchant/src/craft_advisor/eval/`** *(replacing 4.4k-line `eval.rs`)*:
  - `mod.rs` (orchestrator), `anchor.rs` (ratio & Normal-base calibration), `no_arb.rs` (economic one-way conversion guards), `policy_graph.rs` (Bellman state expansion & batching), `scoring.rs` (outcome accounting, hurdles & ranking).
- **`crates/poe2-merchant/src/craft_advisor/pool_eval/`** *(replacing 4.6k-line `pool_eval.rs`)*:
  - `mod.rs`, `scoring.rs`, `buckets.rs`, `single_draw.rs`, `two_mod.rs`, `well.rs`.
- **`crates/poe2-merchant/src/craft_advisor/tests/`** *(replacing 19k-line `tests.rs`)*:
  - Split by domain concern: `legality.rs`, `no_arb.rs`, `forgemark_bloodvial.rs`, `well_echoes.rs`, `magic_normal.rs`, `mdp_targets.rs`, `policy_cycles.rs`, `snapshots.rs`.

---

## 5. Testing Standards & Regression Discipline

Every bug fix or feature change MUST add an automated test proving the invariant sticks:

- **Name tests after the domain invariant**, not opaque ticket numbers (prefer `unfractured_zero_downside_horror_capped_by_no_arbitrage` over `bug14_test`).
- **Co-locate unit tests** beside the focused module they test, or add focused integration tests under `crates/<crate>/tests/<topic>.rs` (`<= 1,000` lines per file):
  - **Stack-count OCR (`poe2-core`):** add cropped real slot PNG fixtures under `crates/poe2-core/tests/fixtures/stack-digits/` and assert exact counts in `crates/poe2-core/tests/stack_digits_regression.rs`.
  - **Domain & state logic (`poe2-core`):** `crates/poe2-core/tests/domain_suite.rs`.
  - **Item filter (`poe2-core`):** `crates/poe2-core/tests/item_filter_suite.rs`.
  - **Asset/template loading (`poe2-core`):** `crates/poe2-core/tests/stash_parity.rs` (optional full-tab parity via `POE2_STASH_SAMPLES_DIR`).
  - **Win32 overlay & hotkeys (`poe2-win`):** `overlay/win.rs` and `input.rs` unit tests.
  - **Companion API & GPUI UI (`poe2-ledger`):** `web.rs`, `gpui_app.rs`, `gpui_charts.rs`, `theme_presets.rs`.

### Snapshot Tests

Two text files record complete output, so a refactor can prove it changed nothing:

- `crates/poe2-merchant/src/craft_advisor/tests/move_snapshots.txt`: every field of every move the advisor generates for a set of items.
- `crates/poe2-win/src/overlay/tests/scene_snapshots.txt`: every drawing step of a set of overlay frames, with and without icons.

A pure refactor MUST leave both files untouched. When a change is meant to alter advice or layout, rewrite them, then read the diff before committing:

```powershell
$env:UPDATE_SNAPSHOTS = "1"; cargo test --release -p poe2-merchant -p poe2-win snapshot; Remove-Item Env:UPDATE_SNAPSHOTS
```

### Pre-Commit Quality Gate (Mandatory)

```powershell
# Runs structure gate, zero-hardcoding, hygiene, doc-drift, strict clippy, and full test suite
powershell -ExecutionPolicy Bypass -File tools/quality-gate.ps1

# After shrinking any legacy monolith, tighten the ratchet and commit the updated JSON:
python tools/check-structure.py --tighten
```

---

## 6. Rebuilding Item Filter Data & Fast Offline Verification

`data/items/filter-db.json` is generated from the same 1.0 mod database the advisor reads, plus `data/base_items_1_0.json`. Rebuild it after a game patch:

```powershell
python tools/build-filter-db.py --mods path\to\poe2db_1_0.json
```

Prefer iterating offline on clean (no-overlay) PNG screenshots before touching live desktop state:

```powershell
target\release\pcb.exe --data-dir data scan-stash path\to\clean_stash.png
target\release\pcb.exe --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png
```

---

## 7. Critical Technical Invariants

Do not regress these verified constraints:

1. **`StackDigitReader` (`crates/poe2-core/src/stack_digits.rs`):**
   - Must use **`Connectivity::Eight`** — PoE2's 1440p UI font uses 1px diagonal stroke joins in `3`, `5`, and `6` that shatter under 4-connectivity.
   - Must enforce **both top capline and bottom baseline** alignment (`same_top && same_bottom`) with `min_h = (13.0 * scale).max(10.0)` so bright item art above/below stack digits is rejected.
   - Scale must stay capped at **`s <= 1.0`** because 140×140 specialty slots still draw standard 1440p font size.
2. **Tooltip Cutout Mask (`crates/poe2-core/src/occluder.rs`):**
   - Header template filenames include `-header-` (`tooltip-header-*.png`); `stash_parity.rs` enforces `assert_eq!(occ.header_count(), 7)`.
   - Search boxes passed to `find_tooltips_fast` must stay **`<= 980×980`** (stays in single `512×512` FFT, ~8–12 ms vs ~330 ms). Always crop `bgr` before `cvt_bgr_to_gray`.
   - `find_tooltip_bottom` relies on PoE2's 2px dark-to-bright bottom border signature with a dark interior band above it.
3. **DirectComposition Overlay (`crates/poe2-win/src/overlay/`):**
   - Layout modules only write drawing steps to a `Canvas`; `painter.rs` is the only file that calls Direct2D and `win.rs` the only one that owns the window.
   - Overlay HWND title is **`poe2-ledger-overlay`**.
   - `overlay_wndproc` must ignore `WM_SYSCOMMAND` `SC_MINIMIZE`, and `draw()` must call `ensure_not_minimized` (`ShowWindow(SW_SHOWNOACTIVATE)`) before `SetWindowPos`.
   - `painter.rs` recolours one brush and keeps a capped cache of sized fonts.
4. **`HudTheme` Backwards Compatibility (`crates/poe2-core/src/state.rs`):**
   - `HudTheme::default()` keeps `tiers: Vec::new()` so legacy 3-tier `settings.json` files preserve `lowColor`/`midColor`/`highColor` via `effective_tiers()`.
   - Whenever `tiers` is updated through `/api/theme`, `sync_legacy_fields()` keeps the 3 legacy fields aligned.
5. **Native GPUI Window & Tray (`crates/poe2-ledger/Cargo.toml`, `crates/poe2-ledger/src/gpui_app.rs`):**
   - `gpui` must keep `features = ["windows-manifest"]` (otherwise `0xC0000139` on Windows startup).
   - Keep `diag/` 1440p screenshots lazy-loaded only while `ActiveTab::Diag` is active and release them when switching away.
   - Closing the companion window hides it to the System Tray (`tray-icon` dedicated Win32 thread); zero WebView2 dependencies.
6. **GGG Developer Policy — Manual Capture Only (`crates/poe2-ledger/src/main.rs`, `crates/poe2-win/src/input.rs`, `crates/poe2-core/src/client_log.rs`):**
   - Screen and clipboard reads may **only** run once per physical manual key press (`ScanKey`, `Alt+Shift+F`, `F8`, `Ctrl+C`, `Ctrl+V`, `Alt+C`) — guarded by `ggg_policy_manual_capture_only_invariant`.
   - Keys may be sent to the game from **one** place, `crates/poe2-win/src/chat.rs`: `/hideout`, once per physical `F5` press — guarded by `ggg_policy_one_chat_command_per_key_press`.
   - Clearing the HUD uses zero-capture observers (`WASD`/arrows/`Space`, outside clicks, `Esc`, `Alt+F`, Alt-Tab, `Client.txt` area transitions).
   - `ClientLogTailer::INITIAL_TAIL_BYTES >= 2 MB`, and `OverlayEngine::load` / `attach` must seed `state.current_zone` from `client_log.current_area`.
7. **Catalog Art & Supported Panels (`data/`, `tools/optimize-assets.py`):**
   - Catalog icons under `data/catalog/images/` are `<= 84px` WebP with alpha; `stash_parity.rs` verifies every path in `catalog.json` exists on disk.
   - The **Ritual specialty stash tab** (`data/ui/stash-ritual.png`) is supported; there is intentionally no in-map Ritual Favours altar overlay.
8. **Release & Packaging (`Cargo.toml`, `tools/package-release.ps1`):**
   - Build `poe2-ledger` and `poe2-ledger-cli` in **separate** `cargo build --release -p ...` invocations so Cargo does not unify GUI image codecs into the CLI binary.
   - `tools/package-release.ps1 -SkipBuild` safely rotates a running `dist\poe2-ledger\poe2-crafting-bench.exe`, stages `data/`, runs `--selftest`, and writes `SHA256SUMS.txt`.
   - Never rewrite or force-push an already-pushed release tag; fix forward with a new patch version.
9. **Data Outlives Software — Filesystem-First Decoupling (All Crates):**
   - **Durable raw facts** (`state.json`, `runs.jsonl`, `craft_history.jsonl`, `trades.jsonl`, `market_favorites.json`, `craft_stash_config.json`, `reprice_done.json`, `craft_stash_done.json`) MUST be plain, self-describing, `schema_version`-tagged JSON/JSONL written atomically under `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\`.
   - **Ephemeral derived views & caches** (`reprice_sheet.json`, `craft_stash_sheet.json`, `base_craft_scan.json`, `local_factor_model.json`, `market_cache/*.json`) MUST live in separate files from durable user state so regenerating views or retraining models can never clobber user history.
   - **Forward-compatible schemas:** Always use `#[serde(default)]` on additive fields and bump `schema_version` only on breaking changes with clean migration tests.
