//! `poe2-ledger-cli`: Offline PoE2 stash-screenshot analyzer, HUD simulator, poe.ninja price
//! fetcher, Trade2 `status: securable` price checker, `runs.jsonl` session profit reporter,
//! `craft-solve` Expectimax/MDP crafting solver, and `merchant` 12x12 reprice + playbook desk.

mod craft_solve;
mod merchant;

use anyhow::Result;
use clap::{Parser, Subcommand};
use craft_solve::{CraftSolveArgs, ItemInputSource, run_craft_solve};
use merchant::{MerchantArgs, run_merchant};
use poe2_core::engine::{FrameOutcome, NoopOcr, OverlayEngine};
use poe2_core::market::{NinjaClient, PriceBook, TradeClient};
use poe2_core::models::PixelBox;
use poe2_core::rare::{build_rare_trade_query, parse_clipboard_item};
use poe2_core::stash::StashTabReader;
use poe2_core::state::{MapRunRecord, PlayerState, Settings, league_state_dir, migrate_legacy_app_dir};
use poe2_cv::{ImageBgr, imread_bgr, imwrite_bgr_png};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(name = "poe2-ledger-cli", version, about = "PoE2 market, stash screenshot, and run-ledger CLI")]
struct Cli {
    #[arg(long, default_value = "data")]
    data_dir: PathBuf,
    #[arg(long)]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Fetch poe.ninja prices for a league and print currency exchange rates + top items.
    Prices {
        #[arg(long)]
        league: Option<String>,
        #[arg(long)]
        search: Option<String>,
        #[arg(long)]
        refresh: bool,
    },
    /// Scan a 1440p PoE2 stash screenshot offline and print tab kind, items, and stack counts.
    ScanStash {
        image: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Summarize `runs.jsonl` per-map profit (grouped by map and Waystone mods).
    Runs {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        league: Option<String>,
    },
    /// Inspect `state.json` stash net worth summary.
    State {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        league: Option<String>,
    },
    /// Price an item from a clipboard text file via Trade2 (`status: securable`).
    PriceItem {
        text_file: PathBuf,
        #[arg(long)]
        league: Option<String>,
    },
    /// Simulate `OverlayEngine::process_frame` offline across a sequence of clean PNG screenshots,
    /// reporting exact ms, label counts, and tooltip cutouts, and optionally saving debug PNGs.
    SimulateHud {
        /// Ordered sequence of clean game screenshots (e.g. clean.png hover1.png hover2.png).
        #[arg(required = true)]
        images: Vec<PathBuf>,
        /// League name for cached poe.ninja prices (default: settings.json or Conquerors of Wraeclast).
        #[arg(long)]
        league: Option<String>,
        /// Optional directory to write rendered debug overlay PNGs (label boxes + cyan cutouts).
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Solve optimal PoE2 1.0 crafting moves for an item via `poe2-craft-solver` (GBDT + Expectimax + optional MDP).
    CraftSolve {
        /// Read raw PoE2 item text (`Ctrl+C` / `Ctrl+Alt+C`) from a file.
        #[arg(long, conflicts_with_all = ["stdin", "clipboard"])]
        file: Option<PathBuf>,
        /// Read raw PoE2 item text from stdin.
        #[arg(long, conflicts_with = "clipboard")]
        stdin: bool,
        /// Read raw PoE2 item text from the OS clipboard.
        #[arg(long)]
        clipboard: bool,
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Expectimax search depth (default: 3).
        #[arg(long, default_value_t = 3)]
        depth: u8,
        /// Include exact infinite-horizon MDP policy iteration + 3k Monte Carlo risk rollouts.
        #[arg(long)]
        mdp: bool,
        /// Emit full `poe2_craft_solver::SolveReport` JSON to stdout for AI agents.
        #[arg(long)]
        json: bool,
    },
    /// Inspect Merchant Tab reprice map (12x12 ASCII grid + actionable cuts) and optional Craft Playbook.
    Merchant {
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Filter output to a single merchant tab name.
        #[arg(long)]
        tab: Option<String>,
        /// Include `morning_craft_playbook.json` GO/TRAP strategy summary.
        #[arg(long)]
        playbook: bool,
        /// Emit structured JSON to stdout for AI agents.
        #[arg(long)]
        json: bool,
    },
}

fn resolve_league(league: Option<String>, state_dir: &Path) -> String {
    league
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            Settings::load_with_backup(&state_dir.join("settings.json"))
                .league
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Conquerors of Wraeclast".into())
        })
}

fn default_state_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let target = base.join("poe2-ledger");
    let _ = migrate_legacy_app_dir(&base.join("poe2-hud"), &target);
    target
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let state_dir = cli.state_dir.unwrap_or_else(default_state_dir);

    match cli.cmd {
        Cmd::Prices {
            league,
            search,
            refresh,
        } => {
            let ninja = NinjaClient::new(state_dir.join("ninja"));
            let lg = match league {
                Some(l) => l,
                None => ninja.default_league()?,
            };
            let book = ninja.fetch_book(&lg, refresh)?;
            println!(
                "League: {} | {} items | 1 div = {:.1} ex / {:.1} chaos",
                book.league,
                book.by_name.len(),
                book.ex_per_div,
                book.chaos_per_div
            );
            let mut entries: Vec<_> = book.by_name.iter().collect();
            if let Some(q) = search {
                let ql = q.to_ascii_lowercase();
                entries.retain(|(n, _)| n.to_ascii_lowercase().contains(&ql));
            }
            entries.sort_by(|a, b| b.1.divine.total_cmp(&a.1.divine));
            for (name, p) in entries.into_iter().take(25) {
                println!("  {:42} {:>10}  [{}]", name, p.format_in("div"), p.category);
            }
        }
        Cmd::ScanStash { image, json } => {
            let reader = StashTabReader::load(cli.data_dir.join("ui"))?;
            let bgr = imread_bgr(&image)?;
            let Some(win) = reader.locate(&bgr) else {
                anyhow::bail!("No special stash tab detected in {:?}", image);
            };
            let slots = reader.read(&bgr, &win);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "window": win,
                        "present_slots": slots.iter().filter(|s| s.present).collect::<Vec<_>>()
                    }))?
                );
            } else {
                println!(
                    "Tab: {} ({:?}, score={:.3})",
                    win.kind, win.mode, win.anchor_score
                );
                for s in slots.iter().filter(|s| s.present) {
                    println!(
                        "  [{:02}] {:36} x{}",
                        s.index,
                        s.name.as_deref().unwrap_or("<unnamed>"),
                        s.stack_count.unwrap_or(1)
                    );
                }
            }
        }
        Cmd::Runs { file, league } => {
            let p = file.unwrap_or_else(|| {
                let lg = league.unwrap_or_else(|| {
                    Settings::load_with_backup(&state_dir.join("settings.json"))
                        .league
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Conquerors of Wraeclast".into())
                });
                let lp = league_state_dir(&state_dir, &lg).join("runs.jsonl");
                if lp.is_file() { lp } else { state_dir.join("runs.jsonl") }
            });
            let raw = std::fs::read_to_string(&p)?;
            let runs: Vec<MapRunRecord> = raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
            let total_net: f64 = runs.iter().map(|r| r.net_div).sum();
            let total_s: f64 = runs.iter().map(|r| r.active_s).sum();
            let div_hr = if total_s > 0.0 {
                total_net / (total_s / 3600.0)
            } else {
                0.0
            };
            println!(
                "Runs: {} | Total Net: {:+.2} div | Active Time: {:.1} min | Pace: {:.2} div/hr",
                runs.len(),
                total_net,
                total_s / 60.0,
                div_hr
            );
            for r in runs.iter().rev().take(15) {
                let ws_str = r
                    .waystone
                    .as_ref()
                    .map(|w| format!("T{} ({}m)", w.tier.unwrap_or(0), w.mods.len()))
                    .unwrap_or_else(|| "-".into());
                println!(
                    "  {:20} {:>8} {:>6.0}s  gross={:6.2}  cost={:5.2}  net={:+6.2} div",
                    r.area, ws_str, r.active_s, r.gross_div, r.cost_div, r.net_div
                );
            }
        }
        Cmd::State { file, league } => {
            let p = file.unwrap_or_else(|| {
                let lg = league.unwrap_or_else(|| {
                    Settings::load_with_backup(&state_dir.join("settings.json"))
                        .league
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Conquerors of Wraeclast".into())
                });
                let lp = league_state_dir(&state_dir, &lg).join("state.json");
                if lp.is_file() { lp } else { state_dir.join("state.json") }
            });
            let st = PlayerState::load_or_default(&p);
            println!(
                "League: {} | Source: {} | Zone: {} | Stash Total: {:.2} div | Inventory: {:.2} div",
                st.league,
                st.source,
                st.current_zone.as_deref().unwrap_or("-"),
                st.stash_total_div,
                st.inventory_total_div
            );
            let mut tabs: Vec<_> = st.stash.values().collect();
            tabs.sort_by(|a, b| b.total_div.total_cmp(&a.total_div));
            for t in tabs {
                println!(
                    "  {:24} {:>8.2} div ({} items)",
                    t.kind,
                    t.total_div,
                    t.items.len()
                );
            }
        }
        Cmd::PriceItem { text_file, league } => {
            let raw = std::fs::read_to_string(&text_file)?;
            let item = parse_clipboard_item(&raw)
                .ok_or_else(|| anyhow::anyhow!("Could not parse PoE2 item text"))?;
            let ninja = NinjaClient::new(state_dir.join("ninja"));
            let lg = match league {
                Some(l) => l,
                None => ninja.default_league()?,
            };
            let book: PriceBook = ninja.fetch_book(&lg, false)?;
            let q = build_rare_trade_query(&item, 10, false);
            let trade = TradeClient::new();
            match trade.query_price(&lg, &q, &book)? {
                Some(quote) => println!(
                    "{} ({}) -> {:.2} div ({} securable listings)",
                    item.name, item.base_type, quote.divine, quote.total_listings
                ),
                None => println!("No securable listings found for {}", item.base_type),
            }
        }
        Cmd::SimulateHud {
            images,
            league,
            out_dir,
        } => {
            let mut settings = Settings::load_with_backup(&state_dir.join("settings.json"));
            if let Some(lg) = league {
                settings.league = Some(lg);
            }
            let lg = settings
                .league
                .clone()
                .unwrap_or_else(|| "Standard".to_string());
            let tmp_state = std::env::temp_dir().join(format!("poe2-sim-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp_state);
            std::fs::create_dir_all(&tmp_state)?;

            let mut engine = OverlayEngine::load(&cli.data_dir, &tmp_state, settings, None)?;
            let ninja = NinjaClient::new(state_dir.join("ninja"));
            let book = ninja.load_cached_book(&lg);
            println!(
                "Loaded cached PriceBook for '{}': {} items (1d = {:.1} ex)",
                lg,
                book.by_name.len(),
                book.ex_per_div
            );
            engine.apply_price_book(book);

            if let Some(ref od) = out_dir {
                std::fs::create_dir_all(od)?;
            }

            let ocr = NoopOcr;
            for (idx, img_path) in images.iter().enumerate() {
                let frame = imread_bgr(img_path)?;
                let screen = PixelBox::new(0, 0, frame.width as i32, frame.height as i32);
                let t0 = Instant::now();
                let outcome = engine.process_frame(&frame, screen, &ocr);
                let ms = t0.elapsed().as_millis();
                let name = img_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("frame");
                match outcome {
                    FrameOutcome::Draw(scene) => {
                        println!(
                            "[{idx}] {name}: DRAW {ms}ms | labels={} | cutouts={} | summary={:?}",
                            scene.labels.len(),
                            scene.cutouts.len(),
                            scene.summary_lines
                        );
                        for (ci, c) in scene.cutouts.iter().enumerate() {
                            println!(
                                "      cutout[{ci}]: x={} y={} w={} h={} (bottom={})",
                                c.x,
                                c.y,
                                c.width,
                                c.height,
                                c.y + c.height
                            );
                        }
                        if let Some(ref od) = out_dir {
                            let mut vis = frame.clone();
                            let s = scene.scale;
                            let cl = scene.crop_left;
                            for lbl in &scene.labels {
                                let bx = (lbl.bounds.x as f64 * s).round() as i32 + cl;
                                let by = (lbl.bounds.y as f64 * s).round() as i32;
                                let bw = (lbl.bounds.width as f64 * s).round() as i32;
                                let bh = (lbl.bounds.height as f64 * s).round() as i32;
                                // Green highlight along bottom-left label area
                                draw_rect_outline(
                                    &mut vis,
                                    bx + 2,
                                    by + bh - 20,
                                    (bw - 4).max(4),
                                    18,
                                    [80, 240, 80],
                                    2,
                                );
                            }
                            for c in &scene.cutouts {
                                let cx = (c.x as f64 * s).round() as i32 + cl;
                                let cy = (c.y as f64 * s).round() as i32;
                                let cw = (c.width as f64 * s).round() as i32;
                                let ch = (c.height as f64 * s).round() as i32;
                                // Bright cyan border showing exact Direct2D cutout boundary
                                draw_rect_outline(&mut vis, cx, cy, cw, ch, [255, 255, 0], 2);
                            }
                            let out_path = od.join(format!("sim_{idx}_{name}"));
                            imwrite_bgr_png(&out_path, &vis)?;
                        }
                    }
                    FrameOutcome::Clear => println!("[{idx}] {name}: CLEAR {ms}ms"),
                    FrameOutcome::Unchanged => println!("[{idx}] {name}: UNCHANGED {ms}ms"),
                }
            }
            let _ = std::fs::remove_dir_all(&tmp_state);
        }
        Cmd::CraftSolve {
            file,
            stdin,
            clipboard,
            league,
            depth,
            mdp,
            json,
        } => {
            let input = if let Some(path) = file {
                ItemInputSource::File(path)
            } else if stdin {
                ItemInputSource::Stdin
            } else if clipboard {
                ItemInputSource::Clipboard
            } else {
                ItemInputSource::Auto
            };
            let lg = resolve_league(league, &state_dir);
            let out = run_craft_solve(&CraftSolveArgs {
                input,
                league: lg,
                state_dir,
                data_dir: cli.data_dir,
                depth,
                mdp,
                json,
            })?;
            print!("{out}");
            if !out.ends_with('\n') {
                println!();
            }
        }
        Cmd::Merchant {
            league,
            tab,
            playbook,
            json,
        } => {
            let lg = resolve_league(league, &state_dir);
            let out = run_merchant(&MerchantArgs {
                league: lg,
                state_dir,
                data_dir: cli.data_dir,
                tab,
                playbook,
                json,
            })?;
            print!("{out}");
            if !out.ends_with('\n') {
                println!();
            }
        }
    }
    Ok(())
}

fn draw_rect_outline(
    img: &mut ImageBgr,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    bgr: [u8; 3],
    thick: i32,
) {
    let iw = img.width as i32;
    let ih = img.height as i32;
    let x1 = x0 + w - 1;
    let y1 = y0 + h - 1;
    for t in 0..thick {
        for x in (x0.max(0))..=(x1.min(iw - 1)) {
            for y in [y0 + t, y1 - t] {
                if y >= 0 && y < ih {
                    img.set(x as usize, y as usize, bgr);
                }
            }
        }
        for y in (y0.max(0))..=(y1.min(ih - 1)) {
            for x in [x0 + t, x1 - t] {
                if x >= 0 && x < iw {
                    img.set(x as usize, y as usize, bgr);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_craft_solve_defaults_and_flags() {
        let cli = Cli::try_parse_from([
            "poe2-ledger-cli",
            "--state-dir",
            "/tmp/state",
            "craft-solve",
            "--file",
            "item.txt",
            "--league",
            "Conquerors of Wraeclast",
            "--depth",
            "2",
            "--mdp",
            "--json",
        ])
        .expect("parse craft-solve");

        assert_eq!(cli.state_dir, Some(PathBuf::from("/tmp/state")));
        match cli.cmd {
            Cmd::CraftSolve {
                file,
                stdin,
                clipboard,
                league,
                depth,
                mdp,
                json,
            } => {
                assert_eq!(file, Some(PathBuf::from("item.txt")));
                assert!(!stdin);
                assert!(!clipboard);
                assert_eq!(league.as_deref(), Some("Conquerors of Wraeclast"));
                assert_eq!(depth, 2);
                assert!(mdp);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_craft_solve_default_depth_and_clipboard() {
        let cli = Cli::try_parse_from(["poe2-ledger-cli", "craft-solve", "--clipboard"])
            .expect("parse craft-solve --clipboard");
        match cli.cmd {
            Cmd::CraftSolve {
                file,
                stdin,
                clipboard,
                depth,
                mdp,
                json,
                ..
            } => {
                assert!(file.is_none());
                assert!(!stdin);
                assert!(clipboard);
                assert_eq!(depth, 3);
                assert!(!mdp);
                assert!(!json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_craft_solve_rejects_conflicting_inputs() {
        let res = Cli::try_parse_from([
            "poe2-ledger-cli",
            "craft-solve",
            "--file",
            "a.txt",
            "--stdin",
        ]);
        assert!(res.is_err());
    }

    #[test]
    fn parse_merchant_args() {
        let cli = Cli::try_parse_from([
            "poe2-ledger-cli",
            "merchant",
            "--league",
            "Conquerors of Wraeclast",
            "--tab",
            "Boots",
            "--playbook",
            "--json",
        ])
        .expect("parse merchant");
        match cli.cmd {
            Cmd::Merchant {
                league,
                tab,
                playbook,
                json,
            } => {
                assert_eq!(league.as_deref(), Some("Conquerors of Wraeclast"));
                assert_eq!(tab.as_deref(), Some("Boots"));
                assert!(playbook);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
