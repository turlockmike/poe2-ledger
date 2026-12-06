# Changelog

All notable changes to **poe2-ledger** are documented here.

## Unreleased

- **Native GPUI Companion App (`gpui 0.2.2`):** Replaced WebView2 (`tao` + `wry`) with a native Rust GPUI desktop UI and dedicated Win32 System Tray thread, eliminating all `msedgewebview2.exe` child processes and browser RAM/GPU overhead even while open on a second monitor.
- **Map-mode CPU optimization:** Treated all non-haven combat zones as maps, skipped inventory FFT scanning in combat, and added a half-res top-band Ritual Favours probe before full-frame capture (~90% CPU reduction in maps).

## 2.0.0-alpha.1 — 2026-12-05

- **Standalone Rust 5-crate desktop app & passive HUD** (`poe2-cv`, `poe2-core`, `poe2-win`, `poe2-ledger`, `poe2-ledger-cli`).
- **DirectComposition + Direct2D/DirectWrite overlay:** zero-flicker click-through `#5 Dual-Corner` HUD (`WDA_EXCLUDEFROMCAPTURE`), pixel-exact Direct2D tooltip cutout mask (with `[ALT]`/`[CTRL]` hint pills), `SC_MINIMIZE`/iconic auto-recovery guard, and instant cached price startup (~1.5 s to Frame 1).
- **10 HUD color themes & dynamic price thresholds:** customize 1–10 tiers (label, Divine threshold, color, font/icon size) with live 6-slot simulator preview and instant auto-save.
- **Native WebView2 Companion Desktop App + System Tray:** Stash Value Over Time chart (`history.jsonl`), interactive Value Breakdown donut, Snapshot Details (`LIST`/collapsible `STASHES`, search, dynamic tier filters, per-item mute), Screenshots / Split Compare / Diag browser, Map Runs profit ledger (`runs.jsonl`), per-league state isolation, and live Settings tab.
- **Performance & accuracy:** `CreateDIBSection` direct-buffer capture, hover-only cutout fast path (~45 ms live hover), `512×512` FFT clamp + `rayon` parallel tooltip detection, `Connectivity::Eight` + capline/baseline stack-digit OCR (39/39 Currency & 19/19 Ritual slots verified), and offline `poe2-ledger-cli simulate-hud` tester.
