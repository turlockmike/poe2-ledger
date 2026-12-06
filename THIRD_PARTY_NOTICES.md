# Third-Party Notices

This file lists third-party data, fonts, and open-source components shipped with **poe2-ledger**.

## Game Data & External Services

- **Path of Exile 2 interface cutouts, icons, and mod tables (`data/`):** Material of Grinding Gear Games, captured or derived from game screens, `poe.ninja`, `web.poecdn.com`, and `poe2db.tw`. `poe2-ledger` is an unofficial community tool and is not affiliated with or endorsed by Grinding Gear Games.
- **Market prices (`poe.ninja`):** Fetched at runtime via HTTPS and cached locally under `%LOCALAPPDATA%\poe2-ledger\ninja\`.
- **Expedition rumour community ratings:** Fetched at runtime from Gnejs PoE Tools and the community cheatsheet.

## Shipped Font: Caveat Bold (`data/fonts/Caveat-Bold.ttf`)

Used to render German Expedition rumour reference lines for template matching.
Licensed under the SIL Open Font License 1.1 (https://github.com/googlefonts/caveat).

## Recognition Model (`data/catalog/recognition-model.json`)

Appearance prototypes originally derived from MIT-licensed PoE2 Ritual item recognition data (`Copyright (c) 2026 Dev-Jahn`, MIT License).

## Rust Crate Dependencies

`poe2-ledger` is compiled statically from open-source Rust crates pinned in `Cargo.lock` (all MIT / Apache-2.0 / BSD-compatible), including `windows`, `tao`, `wry`, `tray-icon`, `image`, `rustfft`, `rayon`, `serde`, `serde_json`, `ureq`, `clap`, `chrono`, `tracing`, `ttf-parser`, `arboard`, and `anyhow`.
