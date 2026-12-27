# Contributing to poe2-ledger

This guide documents the workspace architecture, testing workflow, and key invariants for anyone picking up development.

## Workspace Layout (8 Crates)

| Crate | Path | Responsibility |
|---|---|---|
| `poe2-cv` | `crates/poe2-cv` | Pure-Rust image/CV primitives (`ImageBgr`, `ImageGray`, resize, connected components, direct + `rustfft` 2D normalized cross-correlation). |
| `poe2-craft-solver` | `crates/poe2-craft-solver` | `#![forbid(unsafe_code)]` PoE2 1.0 crafting parser & rules engine: verbatim clipboard parser, `poe2db_1_0.json` & `base_items_1_0.json` loaders, orb/omen legality gates, `SolverPrices`, and Well of Souls / Reforging Bench OCR parser. |
| `poe2-craft-sim` | `crates/poe2-craft-sim` | Headless crafting math: single-step odds/CI, ilvl sweetspot dilution sweeps, absorbing Markov chains `(I - Q)`, and Monte Carlo batch profit funnels. |
| `poe2-merchant` | `crates/poe2-merchant` | `#![forbid(unsafe_code)]` V3 Unified Live Pricer (`v3_pricer.rs`), Self-Learning Local Factor Model (`local_model.rs`), Concrete-Outcome Craft Advisor (`craft_advisor/`), 10-slot Declarative Recipe Scanner (`recipes.rs`), live Trade2 comps (`live_comps/`), and atomic sidecars (`RepriceSheet`, `CraftStashSheet`, `CraftPlaybook`, `CraftHistoryRecord`). |
| `poe2-core` | `crates/poe2-core` | Recognition & headless domain logic: `StashTabReader` (`stash.rs`), `StackDigitReader` (`stack_digits.rs`), `OccluderDetector` (`occluder.rs`), `OverlayEngine` (`engine.rs`), `PriceBook` / `NinjaClient` / `TradeClient` (`market.rs`, `market_browser.rs`), `reprice.rs`, `craft_stash.rs`, `PlayerState` / `HudTheme` / `Settings` / `MapRunTracker` (`state.rs`), `ClientLogTailer` (`client_log.rs`). |
| `poe2-win` | `crates/poe2-win` | Windows-only OS layer: `CompositionHud` DirectComposition + Direct2D/DirectWrite overlay (`overlay/`), `GdiCapturer` (`CreateDIBSection`) and `WindowTracker` (`capture.rs`), `KeyEdgeTracker` & `RegisterHotKey` `F5`/`F6`/`F7`/`F8`/`F9` (`input.rs`), `WinRtOcr` (`ocr.rs`). |
| `poe2-ledger` | `crates/poe2-ledger` | Desktop app binary (`poe2-crafting-bench.exe`): thin native GPUI view (`gpui_app.rs`, `gpui_craft_lab.rs`, `gpui_merchant.rs`, `gpui_craft_stash.rs`, `gpui_playbook.rs`, `gpui_market.rs`, `gpui_sim.rs`, `gpui_ange.rs`, `gpui_trades.rs`, `gpui_build.rs`, `gpui_filter_tab.rs`, `gpui_ledger.rs`, `gpui_maps.rs`, `gpui_charts.rs`, `gpui_primitives.rs`, `theme_presets.rs`), Win32 System Tray (`tray-icon`), single-instance mutex, and background workers (`main.rs`). |
| `poe2-ledger-cli` | `crates/poe2-ledger-cli` | Scriptable CLI binary (`pcb.exe`) over the exact same headless crates & files: `advise`, `price-item`, `unveil`, `brief`, `legal-moves`, `live-comps`, `model`, `recipes`, `craft-stash`, `merchant`, `sales`, `login`, `market`, `prices`, `odds`, `sweetspot`, `markov`, `funnel`, `history`, `last`, `session`, `trades`, `regex`, `filter`, `mcp`, `skill`, `scan-stash`, `simulate-hud`, `state`, `runs`. |

## Testing Rule: Every Fix Gets a Regression Test

Every bug fix or feature change should add a test proving the behavior sticks:
- **Stack-count OCR (`poe2-core`):** add cropped real slot PNG fixtures under `crates/poe2-core/tests/fixtures/stack-digits/` and assert exact counts in `crates/poe2-core/tests/stack_digits_regression.rs`.
- **Domain & state logic (`poe2-core`):** add unit/integration tests in `crates/poe2-core/tests/domain_suite.rs` (repricing, map run tracking, `Client.txt` tailing, rate buckets, `HudTheme` dynamic tiers, legacy JSON migration).
- **Item filter (`poe2-core`):** `crates/poe2-core/tests/item_filter_suite.rs` checks rules against the shipped 1.0 `data/items/filter-db.json`.
- **Asset/template loading (`poe2-core`):** `crates/poe2-core/tests/stash_parity.rs` verifies all shipped `data/` assets (including all 7 tooltip headers and 13 stash tabs). Optional full-tab parity runs when `POE2_STASH_SAMPLES_DIR` is set.
- **Win32 overlay & hotkeys (`poe2-win`):** `overlay/win.rs` and `input.rs` unit tests verify minimize guards (`SC_MINIMIZE` / `IsIconic`) and hotkey rising edges (`Alt+Shift+F` never fires `Alt+F`).
- **Companion API & GPUI UI (`poe2-ledger`):** `web.rs`, `gpui_app.rs`, `gpui_charts.rs`, and `theme_presets.rs` tests verify loopback CSRF protection, `/api/theme` (1–10 tiers + legacy fallback), `/api/settings`, `/api/refresh-prices`, Fritsch-Carlson spline/donut chart geometry, and manifest invariants (`gpui` with zero WebView2 deps).

### Snapshot Tests

Two text files record complete output, so a refactor can prove it changed nothing:

- `crates/poe2-merchant/src/craft_advisor/tests/move_snapshots.txt`: every field of every move the advisor generates for a set of items.
- `crates/poe2-win/src/overlay/tests/scene_snapshots.txt`: every drawing step of a set of overlay frames, with and without icons.

A refactor must leave both files alone. When a change is meant to alter advice or layout, rewrite them, then read the diff before committing it:

```powershell
$env:UPDATE_SNAPSHOTS = "1"; cargo test --release -p poe2-merchant -p poe2-win snapshot; Remove-Item Env:UPDATE_SNAPSHOTS
```

## Rebuilding the Item Filter Data

`data/items/filter-db.json` is generated from the same 1.0 mod database the advisor reads, plus `data/base_items_1_0.json`. Rebuild it after a game patch:

```powershell
python tools/build-filter-db.py --mods path\to\poe2db_1_0.json
```

## Fast Offline Testing Loop (`simulate-hud` & `scan-stash`)

Prefer iterating offline on clean (no-overlay) PNG screenshots before running live desktop tests:

```powershell
# Verify stash tab detection and every slot's stack count (~25ms)
target\release\pcb.exe --data-dir data scan-stash path\to\clean_stash.png

# Simulate full OverlayEngine frame processing and save debug renders (~45ms/frame)
# Draws green label boxes and cyan tooltip/hint cutout boxes
target\release\pcb.exe --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png
```

## Critical Technical Invariants

Do not regress these verified constraints:

1. **`StackDigitReader` (`crates/poe2-core/src/stack_digits.rs`):**
   - Must use **`Connectivity::Eight`** — PoE2's 1440p UI font uses 1px diagonal stroke joins in `3`, `5`, and `6` that shatter into fragments under 4-connectivity.
   - Must enforce **both top capline and bottom baseline** alignment (`same_top && same_bottom`) with `min_h = (13.0 * scale).max(10.0)` so bright item art above/below stack digits (e.g. Orb of Annulment) is rejected.
   - Scale must be capped at **`s <= 1.0`** because 140×140 slots (Breach/Expedition/Tablets) still draw stack digits in the standard 1440p font size.
2. **Tooltip Cutout Mask (`crates/poe2-core/src/occluder.rs`):**
   - Header template filenames include `-header-` (`tooltip-header-*.png`); `stash_parity.rs` enforces `assert_eq!(occ.header_count(), 7)`.
   - Search boxes passed to `find_tooltips_fast` must stay **`<= 980×980`** so the half-resolution search stays inside a single `512×512` FFT instead of spilling into `1024×1024` (~8–12 ms vs ~330 ms). Always crop `bgr` before `cvt_bgr_to_gray`.
   - `find_tooltip_bottom` relies on PoE2's 2px dark-to-bright bottom border signature with a dark interior band above it (verified `+0 px` error on 1440p tooltips).
3. **DirectComposition Overlay (`crates/poe2-win/src/overlay/`):**
   - Layout modules only write drawing steps to a `Canvas`; `painter.rs` is the only file that calls Direct2D and `win.rs` the only one that owns the window. Keep it that way, so layout stays testable without a screen.
   - Overlay HWND title is **`poe2-ledger-overlay`** (distinct from the companion window title so external window tools never minimize the overlay by mistake).
   - `overlay_wndproc` must ignore `WM_SYSCOMMAND` `SC_MINIMIZE`, and `draw()` must call `ensure_not_minimized` (`ShowWindow(SW_SHOWNOACTIVATE)`) before `SetWindowPos` so `Win+D` / Show Desktop can never leave the HUD stuck iconic.
   - `painter.rs` recolours one brush and keeps a capped cache of sized fonts, so drawing a frame creates no new brushes or text formats once warm.
4. **`HudTheme` Backwards Compatibility (`crates/poe2-core/src/state.rs`):**
   - `HudTheme::default()` keeps `tiers: Vec::new()` so deserializing legacy 3-tier `settings.json` files without `"tiers"` preserves the user's `lowColor`/`midColor`/`highColor` via `effective_tiers()`.
   - Whenever `tiers` is updated through `/api/theme`, `sync_legacy_fields()` keeps the 3 legacy fields aligned.
5. **Native GPUI Window & Tray (`crates/poe2-ledger/Cargo.toml`, `crates/poe2-ledger/src/gpui_app.rs`):**
   - `gpui` must keep `features = ["windows-manifest"]` (dropping the ComCtl32 v6 manifest causes `0xC0000139 STATUS_ENTRYPOINT_NOT_FOUND` on Windows startup).
   - Keep `diag/` 1440p screenshots lazy-loaded only while `ActiveTab::Diag` is active and release them when switching away so full-screen textures don't stay resident.
   - Closing the companion window hides it to the System Tray (`tray-icon` dedicated Win32 thread) rather than quitting; `poe2-ledger` has zero `msedgewebview2.exe` / WebView2 dependencies.
6. **GGG Developer Policy — Manual Capture Only (`crates/poe2-ledger/src/main.rs`, `crates/poe2-win/src/input.rs`, `crates/poe2-core/src/client_log.rs`):**
   - Screen and clipboard reads may **only** run once per physical manual key press (`ScanKey`, default `~`, for `process_manual_scan`; `Alt+Shift+F` for single-capture diagnostics; `F8` for the Well of Souls or Expedition window; `Ctrl+C` for the copied item, plus one capture if it has an unrevealed mod; `Ctrl+V` and `Alt+C` for the clipboard). Never add timer loops, hover loops, or background watchdog screen captures — guarded by `ggg_policy_manual_capture_only_invariant` in `main.rs`.
   - Keys may be sent to the game from **one** place, `crates/poe2-win/src/chat.rs`: `/hideout`, once per physical `F5` press — guarded by `ggg_policy_one_chat_command_per_key_press` in `main.rs`. `F5` has no polling fallback, so another overlay that owns the key never causes a second command.
   - Clearing the HUD uses zero-capture observers: `WASD`/arrow keys/`Space`, left-clicks outside `point_in_active_panels`, `Esc`, `Alt+F`, Alt-Tab (`!visible_unobstructed`), and `Client.txt` area transitions.
   - `ClientLogTailer::INITIAL_TAIL_BYTES` must stay large enough (`>= 2 MB`) to find the last `Generating level` line on mid-map launch, and `OverlayEngine::load` / `attach` must seed `state.current_zone` from `client_log.current_area`.
7. **Catalog Art & Supported Panels (`data/`, `tools/optimize-assets.py`):**
   - Catalog icons under `data/catalog/images/` are `<= 84px` WebP with alpha (converted via `tools/optimize-assets.py`); `stash_parity.rs` verifies every path in `catalog.json` exists on disk.
   - The **Ritual specialty stash tab** (`data/ui/stash-ritual.png`) is supported; there is intentionally no in-map Ritual Favours altar overlay.
8. **Release & Packaging (`Cargo.toml`, `tools/package-release.ps1`):**
   - Always run `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace --profile fast` before packaging. `fast` (in `Cargo.toml`) is only for checks: it rebuilds what changed and skips link-time optimization.
   - Build `poe2-ledger` and `poe2-ledger-cli` in **separate** `cargo build --release -p ...` invocations so Cargo does not unify GUI image codecs into the CLI binary.
   - Workspace release uses `opt-level = "s"`, `lto = "thin"`, `codegen-units = 16`, `panic = "abort"`, `strip = "symbols"`, with `poe2-cv`, `poe2-core`, `poe2-craft-solver`, `poe2-craft-sim` and `poe2-merchant` pinned to `opt-level = 3` for speed.
   - `tools/package-release.ps1 -SkipBuild` safely rotates a running `dist\poe2-ledger\poe2-crafting-bench.exe`, stages `data/` (excluding `data/guide/`), runs `poe2-crafting-bench.exe --selftest`, and writes `SHA256SUMS.txt`.
   - Never rewrite or force-push an already-pushed release tag; fix forward with a new patch version.
9. **Data Outlives Software — Filesystem-First Decoupling (All Crates):**
   - **Software is ephemeral; files and data last longer.** Every persistent artifact must stay decoupled from any specific UI, binary, or internal struct layout so another program (`jq`, DuckDB, Python, or a future rewrite) can read it years later without this codebase.
   - **Durable raw facts vs. ephemeral derived views:**
     - **Durable user & event data** (`state.json`, `runs.jsonl`, `craft_history.jsonl`, `trades.jsonl`, `market_favorites.json`, `craft_stash_config.json`, `reprice_done.json`, `craft_stash_done.json`) MUST be stored as plain, human-readable, self-describing, `schema_version`-tagged JSON or append-only JSONL under `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\` using atomic `tmp -> rename` writes. Preserve raw source facts (e.g., raw log lines, item text, timestamps, exchange rates at event time), never only lossy UI state.
     - **Ephemeral derived views & compiled caches** (`reprice_sheet.json`, `craft_stash_sheet.json`, `market_cache/*.json`, `*_item_cache.json`) MUST live in separate files from durable user state/sidecars so regenerating a view, retraining a model, or replacing the UI can never clobber user history, settings, or `done_ids`.
   - **Headless core, thin frontends:** Domain logic, parsers, solvers, and file I/O belong strictly in headless library crates (`poe2-craft-solver`, `poe2-craft-sim`, `poe2-merchant`, `poe2-core`, `poe2-cv`) with zero UI/OS coupling. Both `poe2-crafting-bench.exe` (GPUI + Direct2D) and `pcb.exe` (CLI with `--json` / JSONL streams) must remain thin, interchangeable views over those libraries and on-disk files.
   - **Forward-compatible schemas:** Always use `#[serde(default)]` on additive fields, preserve unknown fields where appropriate, and bump `schema_version` only on breaking changes with clean legacy migration tests.
