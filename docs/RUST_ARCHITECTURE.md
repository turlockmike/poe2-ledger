# poe2-ledger (Pure Rust 2.0 Architecture)

Originally forked from `saxe78/poe2pricer` (MIT), migrated to a pure-Rust, zero-.NET, zero-OpenCV-DLL workspace with unified PoE2 stash ledger, map tracker, and passive HUD tooling.

## Crates

| Crate | Purpose |
|---|---|
| `poe2-cv` | Pure-Rust 2D computer vision (~20 OpenCV-parity ops + `rustfft` 2D FFT template matching) |
| `poe2-core` | Platform-independent vision, stash + stack-count OCR, Ritual Favours, Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets, poe.ninja + Trade2 (`securable`) clients, `Client.txt` tailer, `state.json` / `runs.jsonl` ledger, rare clipboard parser + `pob2-core` upgrade delta bridge |
| `poe2-win` | Native Win32/WinRT layer (`windows 0.62`): game window discovery, GDI/WGC capture, DirectComposition + Direct2D/DirectWrite click-through HUD (`WDA_EXCLUDEFROMCAPTURE`), WinRT `Windows.Media.Ocr`, non-invasive key polling |
| `poe2-ledger` | Main 100% passive, zero-input click-through overlay + native WebView2 Companion desktop app |
| `poe2-ledger-cli` | Offline market, stash-screenshot scanner, HUD simulator, Trade2 item pricer, and `runs.jsonl` profit reporter |

## Interim Local State Contract (`%LOCALAPPDATA%\poe2-ledger\`)

- `state.json`: atomic latest snapshot (`schema_version`, `source: "screen_capture"`, `league`, `current_zone`, `stash`, `stash_total_div`, `inventory`, `ange`). Designed so a future official GGG API poller can replace the screen-capture producer without changing downstream tools.
- `runs.jsonl`: append-only per-map profit ledger (`area`, `duration_s`, `active_s`, `waystone`, `tablets`, `loot_delta`, `gross_div`, `cost_div`, `net_div`, `div_per_hr`).
