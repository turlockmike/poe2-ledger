# poe2-ledger Architecture

Native Rust 5-crate workspace powering the PoE2 stash ledger, map profit tracker, and passive DirectComposition/Direct2D HUD.

## Crates

| Crate | Purpose |
|---|---|
| `poe2-cv` | 2D image processing, connected components, and `rustfft` 2D FFT template matching |
| `poe2-core` | Platform-independent vision, stash + stack-count OCR, Expedition Remnants & Rune Chain, Island Rumours, Waystones & Tablets, poe.ninja + Trade2 (`securable`) clients, `Client.txt` tailer, `state.json` / `runs.jsonl` ledger, rare clipboard parser + `pob2-core` upgrade delta bridge |
| `poe2-win` | Native Win32/WinRT layer (`windows 0.62`): game window discovery, GDI/WGC capture, DirectComposition + Direct2D/DirectWrite click-through HUD (`WDA_EXCLUDEFROMCAPTURE`), WinRT `Windows.Media.Ocr`, non-invasive key polling |
| `poe2-ledger` | Main GGG-policy-compliant, manual-trigger (`~`) click-through overlay + native GPUI Companion desktop app (strictly 1 capture per key press, zero background polling, zero-capture movement/Esc/click-outside dismiss) |
| `poe2-ledger-cli` | Offline market, stash-screenshot scanner, HUD simulator, Trade2 item pricer, and `runs.jsonl` profit reporter |

## Interim Local State Contract (`%LOCALAPPDATA%\poe2-ledger\`)

- `state.json`: atomic latest snapshot (`schema_version`, `source: "screen_capture"`, `league`, `current_zone`, `stash`, `stash_total_div`, `inventory`, `ange`). Designed so a future official GGG API poller can replace the screen-capture producer without changing downstream tools.
- `runs.jsonl`: append-only per-map profit ledger (`area`, `duration_s`, `active_s`, `waystone`, `tablets`, `loot_delta`, `gross_div`, `cost_div`, `net_div`, `div_per_hr`).
