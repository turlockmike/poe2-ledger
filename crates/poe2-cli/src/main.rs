//! `poe2-cli`: Offline PoE2 stash-screenshot analyzer, poe.ninja price fetcher, Trade2
//! `status: securable` price checker, and `runs.jsonl` session profit reporter.
//! Replaces the research/market CLI scripts formerly in `poe2-tools` and `poe2-stash-reader`.

use anyhow::Result;
use clap::{Parser, Subcommand};
use poe2_core::market::{NinjaClient, PriceBook, TradeClient};
use poe2_core::rare::{build_rare_trade_query, parse_clipboard_item};
use poe2_core::stash::StashTabReader;
use poe2_core::state::{MapRunRecord, PlayerState};
use poe2_cv::imread_bgr;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "poe2-cli", version, about = "PoE2 market, stash screenshot, and run-ledger CLI")]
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
    },
    /// Inspect `state.json` stash net worth summary.
    State {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Price an item from a clipboard text file via Trade2 (`status: securable`).
    PriceItem {
        text_file: PathBuf,
        #[arg(long)]
        league: Option<String>,
    },
}

fn default_state_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("poe2-hud")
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
        Cmd::Runs { file } => {
            let p = file.unwrap_or_else(|| state_dir.join("runs.jsonl"));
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
        Cmd::State { file } => {
            let p = file.unwrap_or_else(|| state_dir.join("state.json"));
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
    }
    Ok(())
}
