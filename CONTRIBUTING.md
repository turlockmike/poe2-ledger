# Contributing to poe2-ledger

This guide documents the workspace architecture, testing workflow, and key invariants for anyone picking up development.

## Workspace Layout (5 Crates)

| Crate | Path | Responsibility |
|---|---|---|
| `poe2-cv` | `crates/poe2-cv` | Pure-Rust image/CV primitives (`ImageBgr`, `ImageGray`, resize, connected components, direct + `rustfft` 2D normalized cross-correlation). |
| `poe2-core` | `crates/poe2-core` | Recognition & domain logic: `StashTabReader` (`stash.rs`), `StackDigitReader` (`stack_digits.rs`), `OccluderDetector` (`occluder.rs`), `OverlayEngine` (`engine.rs`), `PriceBook` / `NinjaClient` (`market.rs`), `PlayerState` / `HudTheme` / `Settings` / `MapRunTracker` (`state.rs`), `ClientLogTailer` (`client_log.rs`). |
| `poe2-win` | `crates/poe2-win` | Windows-only OS layer: `CompositionHud` DirectComposition + Direct2D/DirectWrite overlay (`overlay.rs`), `GdiCapturer` (`CreateDIBSection`, `capture.rs`), `WindowTracker` (`window.rs`), `KeyEdgeTracker` & `InputActivityTracker` (`input.rs`), `WinRtOcr` (`ocr.rs`). |
| `poe2-ledger` | `crates/poe2-ledger` | Desktop app binary: WebView2 (`tao` + `wry`) companion window, System Tray (`tray-icon`), single-instance mutex, background scan worker (`main.rs`), embedded HTTP server (`web.rs`), and self-contained offline dashboard (`ui/index.html`). |
| `poe2-ledger-cli` | `crates/poe2-ledger-cli` | Offline developer & inspection CLI (`scan-stash`, `simulate-hud`, `prices`, `state`, `runs`, `price-item`). |

## Testing Rule: Every Fix Gets a Regression Test

Every bug fix or feature change should add a test proving the behavior sticks:
- **Stack-count OCR (`poe2-core`):** add cropped real slot PNG fixtures under `crates/poe2-core/tests/fixtures/stack-digits/` and assert exact counts in `crates/poe2-core/tests/stack_digits_regression.rs`.
- **Domain & state logic (`poe2-core`):** add unit/integration tests in `crates/poe2-core/tests/domain_suite.rs` (repricing, map run tracking, `Client.txt` tailing, rate buckets, `HudTheme` dynamic tiers, legacy JSON migration).
- **Asset/template loading (`poe2-core`):** `crates/poe2-core/tests/stash_parity.rs` verifies all shipped `data/` assets (including all 7 tooltip headers and 13 stash tabs). Optional full-tab parity runs when `POE2_STASH_SAMPLES_DIR` is set.
- **Win32 overlay & hotkeys (`poe2-win`):** `overlay.rs` and `input.rs` unit tests verify minimize guards (`SC_MINIMIZE` / `IsIconic`) and hotkey rising edges (`Alt+Shift+F` never fires `Alt+F`).
- **Companion API & UI (`poe2-ledger`):** `web.rs` tests spin up the loopback server on port `0` and verify CSRF protection, `/api/theme` (1–10 tiers + legacy fallback), `/api/settings`, `/api/refresh-prices`, and embedded UI assertions. Also run `node --check` on the `<script>` block of `crates/poe2-ledger/ui/index.html` after UI edits.

## Fast Offline Testing Loop (`simulate-hud` & `scan-stash`)

Prefer iterating offline on clean (no-overlay) PNG screenshots before running live desktop tests:

```powershell
# Verify stash tab detection and every slot's stack count (~25ms)
target\release\poe2-ledger-cli.exe --data-dir data scan-stash path\to\clean_stash.png

# Simulate full OverlayEngine frame processing and save debug renders (~45ms/frame)
# Draws green label boxes and cyan tooltip/hint cutout boxes
target\release\poe2-ledger-cli.exe --data-dir data simulate-hud --league "Standard" --out-dir sim_out frame1.png frame2.png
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
3. **DirectComposition Overlay (`crates/poe2-win/src/overlay.rs`):**
   - Overlay HWND title is **`poe2-ledger-overlay`** (distinct from the companion window title so external window tools never minimize the overlay by mistake).
   - `overlay_wndproc` must ignore `WM_SYSCOMMAND` `SC_MINIMIZE`, and `draw()` must call `ensure_not_minimized` (`ShowWindow(SW_SHOWNOACTIVATE)`) before `SetWindowPos` so `Win+D` / Show Desktop can never leave the HUD stuck iconic.
   - Dynamic tiers reuse a single `dynamic_brush` and a capped `fmt_cache` (`HashMap<(u32, bool), IDWriteTextFormat>`) — zero per-frame COM allocations.
4. **`HudTheme` Backwards Compatibility (`crates/poe2-core/src/state.rs`):**
   - `HudTheme::default()` keeps `tiers: Vec::new()` so deserializing legacy 3-tier `settings.json` files without `"tiers"` preserves the user's `lowColor`/`midColor`/`highColor` via `effective_tiers()`.
   - Whenever `tiers` is updated through `/api/theme`, `sync_legacy_fields()` keeps the 3 legacy fields aligned.
5. **Release & Packaging (`tools/package-release.ps1`):**
   - Always run `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace --release` before packaging.
   - `tools/package-release.ps1 -SkipBuild` safely rotates a running `dist\poe2-ledger\poe2-ledger.exe` before copying the new binary and runs `poe2-ledger.exe --selftest`.
   - Never rewrite or force-push an already-pushed release tag; fix forward with a new patch version.
