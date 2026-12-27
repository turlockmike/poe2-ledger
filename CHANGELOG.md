# Changelog

All notable changes to **poe2-ledger** are documented here.

## Unreleased

- **Item prices come from the app's own model:** it learns from trade listings and your completed Ange sales on this PC, and now counts weapon DPS, spell skill levels and rarity. The separate `poe2price` program is no longer used. Item types it has not learned yet need live trade listings for a price, and so do uniques.
- **`F5` takes you to your hideout:** it types `/hideout` in chat, once per press, while PoE2 is focused. Switch it on or off under Settings → Active Features. If another overlay already uses `F5`, this one leaves the key alone.
- **Settings is a full page again:** the Settings button and `G` open it instead of a small popup, so every switch can be reached. Sign-in, the overlay switch and the version are at the top.
- **Ange sales no longer trip the trade site's one-hour lockout:** background refresh runs every 30 minutes instead of 15, and signing in uses one sales-history call instead of two.
- **No more sign-in windows over the game:** the browser never opens while the sales history is rate limited, and automatic sign-in waits an hour between attempts. The app and `pcb` say how long is left instead.
- **Switching league keeps the sales cooldown:** the trade site counts sales-history calls per account, so a cooldown met in one league now holds in all of them.
- **Crafting odds count a mod's groups on both sides:** a held or added mod such as "+Strength and Dexterity" now blocks both of its groups everywhere, in `pcb odds`, `pcb sweetspot`, the simulator tab and the craft advisor.
- **Missing crafting data is an error:** `pcb legal-moves`, `brief` and `unveil` now stop and say which file is missing, as `advise` already did. Before, they gave a short, wrong answer.
- **Well of Souls odds match what players counted:** from item level 65 one choice is always a Desecrated-only mod and each other choice is one 8% of the time. The simulator and the advisor now use the same rule; before, they disagreed.
- **Estimates are labelled:** odds that rest on something the game data does not say, such as hidden weights, now say so.
- **Forgemarks give one mod:** the advisor counted the best of three; it now counts one random mod, as player guides describe, and labels that as an estimate.
- **Whittling odds cover ties:** when several mods share the lowest level, the advisor averages over them, and the new mod can land on either open side.
- **Bones offer at most 3 choices:** `pcb odds --choices` above 3 is now refused for them.
- **Ancient bones need item level 40:** the craft simulator now refuses them on lower items instead of giving odds.
- **The item filter uses 1.0 data:** its bases and mod tiers still came from 0.5.5. Tiers and rolls now match the current patch, and the bases 1.0 added are known.
- **Item filter weapon rules match:** rules for daggers, claws, flails, talismans and traps now find their items.
- **The loop beside two Fractured mods names an essence that works:** the advisor picked the cheapest of ten Perfect Essences even if the item could not take it, and so counted too low a cost. It now picks the cheapest essence or Alloy that adds a mod to that side, and counts it only for the rounds that need it.
- **Unusual text no longer closes the app:** pasting text with accents as a share code, or copying some non-English items, could crash it.
- **Advice no longer changes order between runs:** equally good mods are always listed in the same order.

## 2.0.0-alpha.2 — 2026-12-24

- **PoE2 Crafting Bench:** the app is now `poe2-crafting-bench.exe` and the command line tool is `pcb.exe`. The release package and `run-ledger.cmd` use the new names; before, they still picked up an old `poe2-ledger.exe`.
- **PoE2 1.0.1 data and rules:** catalysts, Komaki on sceptres, Corrupted Blood immunity, Runeforged bases and tablets match the current patch.
- **`pcb advise` needs its mod database:** without a usable `poe2db_1_0.json` it now stops with an error instead of advising "STOP & LIST" at a value of 0.

- **GGG Developer Policy Compliance (Manual-Trigger Screen Reads & Zero-Capture Dismiss):**
  - Removed all continuous background screen-capture loops and the sub-rect stash watchdog; screen and clipboard reads now run strictly **once per manual key press** (guarded by `ggg_policy_manual_capture_only_invariant`).
  - Added configurable manual scan hotkey (default **`~`** / backtick, selectable in Settings among `~`, `F2`, `F3`, `F4`, `Alt+S`, `Alt+E`): one press captures a single frame and updates the stash price overlay, `state.json`/`history.jsonl`, inventory bag diff, and visible Waystone/Tablet tooltips in one pass.
  - Added zero-capture instant HUD dismissal on character movement (`W`/`A`/`S`/`D`, arrow keys, `Space`), left-clicks outside open stash/inventory panels (click-to-move, stash `X`, or tab switching), `Esc`, `Alt+F`, Alt-Tab, or `Client.txt` area transitions.
  - Trimmed `Alt+Shift+F` diagnostic snapshots to a single screen capture per press.
- **Live `Ctrl+C` Upgrade Sim, Lightweight Build Tab & User-Configurable GGG OAuth 2.1 PKCE:**
  - Added warm `pob2 serve --stdio` JSON-RPC bridge (`pob2_bridge.rs`, `build_worker.rs`) with automatic `pob2.exe` discovery, local PoB2 `.xml`/`.build` auto-watch, share-code import, and 1-click **"Equip to Build"** (via `pob2` edit session + XML export).
  - Pressing `Ctrl+C` on gear in PoE2 performs 1 clipboard read after a 45 ms settle, compares across candidate slots (e.g. `Ring 1`/`Ring 2`), and renders a Direct2D Upgrade Card (`UPGRADE` / `SIDEGRADE` / `DOWNGRADE` / `EQUIPPED`, DPS %, EHP %, Life/ES deltas, Red Flags) right beside the cursor.
  - Added the **Build & Sim** GPUI tab showing character stats, equipped gear, last `Ctrl+C` sim result, and a lightweight GPU-accelerated passive tree preview (`render_passive_tree_canvas`).
  - Added standard GGG OAuth 2.1 PKCE (S256) character sync (`oauth.rs`) driven solely by a user-supplied OAuth `Client ID`, redirect port, and callback path in Settings (empty by default).
- **Native GPUI Companion App (`gpui 0.2.2`):** Replaced WebView2 (`tao` + `wry`) with a native Rust GPUI desktop UI and dedicated Win32 System Tray thread, eliminating all `msedgewebview2.exe` child processes and browser RAM/GPU overhead even while open on a second monitor.
- **Size & footprint overhaul (3.8× smaller release zip, 9.7× smaller catalog art, 5.6× less RAM):**
  - Removed the Ritual Favours altar recognizer (`recognizer.rs`), `recognition-model.*`, Ritual UI templates, and in-map screen captures (keeping the Ritual specialty stash tab and all Omen pricing intact), cutting headless RAM from `110.3 MB` → `30.7 MB` WS (`104.4 MB` → `22.7 MB` private) and live GPUI RAM from `181.1 MB` → `102.5 MB` WS (`-78.5 MB`).
  - Switched Cargo release profile to `-Os` + fat LTO + `codegen-units = 1` + `panic = "abort"` + symbol stripping while keeping `-O3` on `poe2-cv` and `poe2-core`, trimmed unused crate features (`arboard`, `gpui` non-Windows backends), shrank `StashTabReader` tile indices from `usize` → `u32`, and built `poe2-ledger` and `poe2-ledger-cli` separately in `tools/package-release.ps1` (`poe2-ledger.exe` `21.19 MB` → `11.30 MB`, `poe2-ledger-cli.exe` `12.34 MB` → `4.29 MB`, portable zip `60.12 MB` → `15.97 MB`).
  - Converted all 1,087 catalog icons to lossless-alpha WebP (`<= 84px`, `35.94 MB` → `3.71 MB`).
  - Lazy-loaded 1440p diagnostic PNGs only while the Diagnostics tab is active and released them on tab switch.
- **Vision, startup & live CPU speedups (18× faster inventory/bag scan, 0 ms steady hideout frame, zero in-map captures):**
  - Switched `correlate_2d_fft` to `Complex<f32>` with `thread_local!` cached `FftPlanner`, zero-row skipping, and 16×16 cache-blocked transpose; vectorized `match_template_bgr_masked` with flat offsets and precomputed dilated masks.
  - Parallelized `OverlayEngine::load`, `StashTabReader::load`, and `StashIdentifier` candidate scoring via `rayon`, split lightweight `12×12` thumbnails from a 256-entry art cache, and added half-res `InventoryPanel::locate` + pixel-hash frame caching (`simulate-hud` Frame 1 `1,623 ms` → `90–142 ms`, Frame 2 `555 ms` → `0 ms`).
  - Fixed mid-map launch zone detection by scanning up to 2 MB of trailing `Client.txt` and seeding `state.current_zone` on load/attach; combat maps perform zero screen captures and only tail `Client.txt`.
- **Map-mode CPU optimization:** Treated all non-haven combat zones as maps, skipped inventory FFT scanning in combat, and added a half-res top-band Ritual Favours probe before full-frame capture (~90% CPU reduction in maps).

## 2.0.0-alpha.1 — 2026-12-05

- **Standalone Rust 5-crate desktop app & passive HUD** (`poe2-cv`, `poe2-core`, `poe2-win`, `poe2-ledger`, `poe2-ledger-cli`).
- **DirectComposition + Direct2D/DirectWrite overlay:** zero-flicker click-through `#5 Dual-Corner` HUD (`WDA_EXCLUDEFROMCAPTURE`), pixel-exact Direct2D tooltip cutout mask (with `[ALT]`/`[CTRL]` hint pills), `SC_MINIMIZE`/iconic auto-recovery guard, and instant cached price startup (~1.5 s to Frame 1).
- **10 HUD color themes & dynamic price thresholds:** customize 1–10 tiers (label, Divine threshold, color, font/icon size) with live 6-slot simulator preview and instant auto-save.
- **Native WebView2 Companion Desktop App + System Tray:** Stash Value Over Time chart (`history.jsonl`), interactive Value Breakdown donut, Snapshot Details (`LIST`/collapsible `STASHES`, search, dynamic tier filters, per-item mute), Screenshots / Split Compare / Diag browser, Map Runs profit ledger (`runs.jsonl`), per-league state isolation, and live Settings tab.
- **Performance & accuracy:** `CreateDIBSection` direct-buffer capture, hover-only cutout fast path (~45 ms live hover), `512×512` FFT clamp + `rayon` parallel tooltip detection, `Connectivity::Eight` + capline/baseline stack-digit OCR (39/39 Currency & 19/19 Ritual slots verified), and offline `poe2-ledger-cli simulate-hud` tester.
