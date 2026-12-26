//! `pcb` (`poe2-ledger-cli`): PoE2 Crafting Bench V3 CLI — Concrete-Outcome V3 Craft Advisor,
//! Unified Live Trade2 + `poe2price -m` pricer, 10-slot live crafting recipe scanner,
//! 3-way Well of Souls unveil ranker, exact crafting odds / ilvl sweetspot / Markov / Monte Carlo
//! simulator, 12x12 & 24x24 merchant repricer + craft stash desk, poe.ninja price fetcher,
//! offline stash-screenshot analyzer, and run ledger.

mod advise;
mod brief;
mod craft_sim;
mod craft_stash;
mod crafting_truth;
mod filter_cmd;
mod history;
mod item_cmd;
mod market_cmd;
mod mcp_cmd;
mod merchant;
mod model_cmd;
mod recipes_cmd;
mod regex_cmd;
mod sales;
mod session;
mod skill_cmd;
mod trades;
mod unveil;

use advise::{AdviseArgs, run_advise};
use anyhow::Result;
use brief::{BriefArgs, run_brief};
use clap::{CommandFactory, Parser, Subcommand};
use craft_sim::{
    FunnelArgs, MarkovArgs, OddsArgs, SweetspotArgs, run_funnel, run_markov, run_odds,
    run_sweetspot,
};
use craft_stash::{CraftStashArgs, run_craft_stash};
use filter_cmd::{FilterArgs, run_filter};
use history::{HistoryArgs, LastArgs, run_history, run_last};
use item_cmd::{
    ItemInputSource, LegalMovesArgs, LiveCompsArgs, PriceItemArgs, run_legal_moves, run_live_comps,
    run_price_item,
};
use market_cmd::{MarketArgs, run_market};
use mcp_cmd::{McpArgs, McpContext, run_mcp};
use merchant::{MerchantArgs, run_merchant};
use model_cmd::{ModelArgs, ModelSubcommand, run_model};
use recipes_cmd::{RecipesArgs, run_recipes};
use regex_cmd::{RegexArgs, run_regex};
use sales::{LoginArgs, SalesArgs, run_login, run_sales};
use session::{SessionArgs, run_session};
use skill_cmd::render_skill_topic;
use trades::{TradesArgs, run_trades};
use unveil::{UnveilArgs, run_unveil};
use poe2_core::engine::{FrameOutcome, NoopOcr, OverlayEngine};
use poe2_core::item_filter::{
    FilterDb, ItemFilterConfig, diagnose_all_rules, parse_clipboard_for_filter,
};
use poe2_core::market::NinjaClient;
use poe2_core::models::PixelBox;
use poe2_core::stash::StashTabReader;
use poe2_core::state::{MapRunRecord, PlayerState, Settings, league_state_dir};
use poe2_cv::{ImageBgr, imread_bgr, imwrite_bgr_png};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "pcb",
    version,
    about = "PoE2 Crafting Bench CLI (craft solver, simulator, merchant repricer, stash ledger)"
)]
struct Cli {
    #[arg(long, default_value = "data")]
    data_dir: PathBuf,
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Print built-in portable PoE2 1.0.1 LLM grounding manual (`overview`, `crafting-laws`, `traps`, `advise`, `filter`, `mcp`) and exit with zero disk/network I/O.
    #[arg(long, value_name = "TOPIC", num_args = 0..=1, default_missing_value = "overview")]
    skill: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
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
        /// Optional path to export runs as a farming CSV.
        #[arg(long)]
        csv: Option<PathBuf>,
    },
    /// Inspect `state.json` stash net worth summary.
    State {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        league: Option<String>,
    },
    /// Price a PoE2 item via the V3 Unified Live Pricer (`poe2price -m` + gated Trade2 comps).
    PriceItem(PriceItemArgs),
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
        /// Run `process_manual_scan` (simulating a manual `~` keypress) instead of background `process_frame`.
        #[arg(long)]
        manual: bool,
    },
    /// Deterministically list EVERY legal PoE2 1.0 crafting move (Omen, poe2db pool/outcome, live cost) and blocked move reasons.
    LegalMoves {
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
        /// Emit full `poe2_craft_solver::LegalMovesReport` JSON to stdout for AI agents.
        #[arg(long)]
        json: bool,
    },
    /// Fetch disk-cached (15m TTL) live Trade2 comps for a PoE2 item with 2-step auto-relaxation.
    LiveComps {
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
        /// Emit full `poe2_merchant::LiveCompsResult` JSON to stdout.
        #[arg(long)]
        json: bool,
        /// Bypass the 15-minute disk cache and force a fresh Trade2 lookup.
        #[arg(long)]
        no_cache: bool,
    },
    /// Inspect Merchant Tab reprice map (12x12/24x24 ASCII grid + actionable cuts) and optional Craft Playbook.
    Merchant {
        /// Run a live Trade2 Merchant Tab (`status: securable`) scan + solver pass and save `reprice_sheet.json`.
        #[arg(long)]
        refresh: bool,
        /// Bypass `merchant_item_cache.json` and perform a full clean Trade2 re-fetch (with `--refresh`).
        #[arg(long)]
        force: bool,
        /// Re-evaluate cached Merchant items from `merchant_item_cache.json` without hitting Trade2.
        #[arg(long)]
        cached: bool,
        /// Override PoE2 Trade2 account name (e.g. `Account#1234`); defaults to `craft_stash_config.json`.
        #[arg(long)]
        account: Option<String>,
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Filter output to a single merchant tab name.
        #[arg(long)]
        tab: Option<String>,
        /// Include `morning_craft_playbook.json` GO/TRAP strategy summary.
        #[arg(long)]
        playbook: bool,
        /// Minimum net crafting profit in Divines for `CRAFT` recommendations (default: 0.0 = 1.5d merchant floor).
        #[arg(long = "min-net", value_name = "DIV", default_value_t = 0.0)]
        min_net: f64,
        /// Emit structured JSON to stdout for AI agents.
        #[arg(long)]
        json: bool,
    },
    /// Exact single-step PoE2 1.0 crafting odds, CI tries, mod blocking, and currency costs.
    Odds(OddsArgs),
    /// Sweep item levels to find the optimal crafting base ilvl and avoid dilution traps.
    Sweetspot(SweetspotArgs),
    /// Solve an absorbing Markov chain `(I - Q)` JSON file and stop-point counterfactuals.
    Markov(MarkovArgs),
    /// Run a deterministic Monte Carlo profit-craft batch funnel simulation and optional sensitivity sweep.
    Funnel(FunnelArgs),
    /// Inspect persisted Craft Lab solve history (`craft_history.jsonl`) for a league.
    History(HistoryArgs),
    /// Ultra-compact, low-token brief of the latest Ctrl+C item(s) solved by PoE2 Crafting Bench.
    Last(LastArgs),
    /// Inspect Craft Stash (Wisdom-priced tabs): 12x12/24x24 ASCII map (C/S/J) + ranked craft triage.
    CraftStash(CraftStashArgs),
    /// Inspect live PoE2 Market / Currency Exchange & Unique prices (ad-free poe.ninja browser).
    Market(MarketArgs),
    /// Inspect per-league Trade Tracker P&L (`trades.jsonl`), scan `Client.txt`, or export CSV.
    Trades(TradesArgs),
    /// Inspect live Ange Merchant completed sales (Today / 24h / By Slot / Recent Sales).
    Sales(SalesArgs),
    /// Sign in to PoE via an isolated browser popup and save verified `POESESSID` into Windows Credential Manager.
    Login(LoginArgs),
    /// Rank 2–3 Well of Souls unveil choices via normalized V3 `poe2price` batching + Echoes reroll hint.
    Unveil(UnveilArgs),
    /// Build a deterministic PoE2 1.0 Craft Brief (legal moves, cached Trade2 comps, poe2price, slot memory).
    Brief(BriefArgs),
    /// V3 Concrete-Outcome Crafting Advisor (Unified Live Trade2 + `poe2price -m` + curated legal moves).
    Advise(AdviseArgs),
    /// Inspect, validate, or live-scan the 10-slot PoE2 1.0 crafting recipe catalog (`craft_recipes.json`).
    Recipes(RecipesArgs),
    /// Ultra-compact (~15ms, zero network) session cockpit: Bankroll, Ange Sales, Craft Lab latency, & V3 cache health.
    Session(SessionArgs),
    /// Compile a 0-false-positive PoE2 Waystone / Tablet stash-search regex under a 50 or 250 char budget.
    Regex(RegexArgs),
    /// Audit, heal, or non-destructively live-price sync a PoE2 1.0.1 ground loot `.filter` file.
    Filter(FilterArgs),
    /// Run the native zero-dep JSON-RPC 2.0 MCP stdio server (or `--print-config` for Claude/Codex/Antigravity).
    Mcp(McpArgs),
    /// Manage, seed, inspect, and override the self-learning Local Factor Model (`local_factor_model.json`).
    Model(ModelArgs),
    /// Print built-in portable PoE2 1.0.1 LLM grounding manual (`overview`, `crafting-laws`, `traps`, `advise`, `filter`, `mcp`).
    Skill {
        /// Topic name (defaults to `overview`).
        #[arg(default_value = "overview")]
        topic: String,
    },
    /// Test item filter rules offline against a PoE2 clipboard text file (or built-in sample).
    TestFilter {
        /// Optional path to a `Ctrl+C` item text file (defaults to built-in ES Magic Helm sample).
        text_file: Option<PathBuf>,
        /// Optional path to an `item-filters.json` config (defaults to `%LOCALAPPDATA%\poe2-ledger\item-filters.json` or presets).
        #[arg(long)]
        filters: Option<PathBuf>,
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
    poe2_merchant::paths::resolve_app_data_root()
}

fn print_output(out: &str) {
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(topic) = cli.skill {
        let out = render_skill_topic(&topic)?;
        print_output(&out);
        return Ok(());
    }
    let Some(cmd) = cli.cmd else {
        Cli::command().print_help()?;
        println!();
        std::process::exit(2);
    };
    if let Cmd::Skill { topic } = cmd {
        let out = render_skill_topic(&topic)?;
        print_output(&out);
        return Ok(());
    }
    let explicit_state_dir = cli.state_dir.clone();
    let state_dir = cli.state_dir.unwrap_or_else(default_state_dir);

    match cmd {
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
            let mut slots = reader.read(&bgr, &win);
            let cat_dir = cli.data_dir.join("catalog");
            if let Ok(catalog) = poe2_core::models::Catalog::load(cat_dir.join("catalog.json")) {
                let mut id = poe2_core::stash::StashIdentifier::new(&catalog, &cat_dir);
                let pool: Vec<String> = catalog
                    .items
                    .iter()
                    .filter(|i| i.kind == "currency")
                    .map(|i| i.name_en.clone())
                    .collect();
                for s in &mut slots {
                    if s.present && (s.name.is_none() || s.alternatives.is_some()) {
                        s.name = id.verify_or_identify(&bgr, &win.kind, s, &pool);
                    }
                }
            }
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
        Cmd::Runs { file, league, csv } => {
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
            if let Some(csv_out) = csv {
                poe2_core::state::export_runs_csv(&csv_out, &runs, 0.0)?;
                println!("Exported {} runs to {}", runs.len(), csv_out.display());
            }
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
        Cmd::PriceItem(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_price_item(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::SimulateHud {
            images,
            league,
            out_dir,
            manual,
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
                let outcome = if manual {
                    engine.process_manual_scan(&frame, screen, &ocr)
                } else {
                    engine.process_frame(&frame, screen, &ocr)
                };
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
        Cmd::Merchant {
            refresh,
            force,
            cached,
            account,
            league,
            tab,
            playbook,
            min_net,
            json,
        } => {
            let lg = resolve_league(league, &state_dir);
            let out = run_merchant(&MerchantArgs {
                league: lg,
                state_dir: explicit_state_dir,
                data_dir: cli.data_dir,
                refresh,
                force,
                cached,
                account,
                tab,
                playbook,
                min_net,
                json,
            })?;
            print_output(&out);
        }
        Cmd::Odds(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_odds(
                &args,
                &lg,
                explicit_state_dir.as_deref(),
                &state_dir,
                &cli.data_dir,
            )?;
            print_output(&out);
        }
        Cmd::Sweetspot(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_sweetspot(&args, &lg, explicit_state_dir.as_deref(), &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Markov(args) => {
            let out = run_markov(&args)?;
            print_output(&out);
        }
        Cmd::Funnel(args) => {
            let out = run_funnel(&args)?;
            print_output(&out);
        }
        Cmd::History(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_history(&args, &lg, explicit_state_dir.as_deref())?;
            print_output(&out);
        }
        Cmd::Last(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_last(&args, &lg, explicit_state_dir.as_deref())?;
            print_output(&out);
        }
        Cmd::CraftStash(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_craft_stash(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Market(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_market(&args, &lg, &state_dir)?;
            print_output(&out);
        }
        Cmd::Trades(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_trades(&args, &lg, explicit_state_dir.as_deref(), &state_dir)?;
            print_output(&out);
        }
        Cmd::Sales(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_sales(&args, &lg, explicit_state_dir.as_deref(), &state_dir)?;
            print_output(&out);
        }
        Cmd::Login(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_login(&args, &lg)?;
            print_output(&out);
        }
        Cmd::Unveil(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_unveil(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Brief(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_brief(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Advise(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_advise(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Recipes(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_recipes(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Session(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let out = run_session(&args, &lg, explicit_state_dir.as_deref(), &state_dir)?;
            print_output(&out);
        }
        Cmd::LegalMoves {
            file,
            stdin,
            clipboard,
            league,
            json,
        } => {
            let lg = resolve_league(league, &state_dir);
            let input = if let Some(p) = file {
                ItemInputSource::File(p)
            } else if stdin {
                ItemInputSource::Stdin
            } else if clipboard {
                ItemInputSource::Clipboard
            } else {
                ItemInputSource::Auto
            };
            let out = run_legal_moves(&LegalMovesArgs {
                input,
                league: lg,
                state_dir: state_dir.clone(),
                data_dir: cli.data_dir.clone(),
                json,
            })?;
            print_output(&out);
        }
        Cmd::LiveComps {
            file,
            stdin,
            clipboard,
            league,
            json,
            no_cache,
        } => {
            let lg = resolve_league(league, &state_dir);
            let input = if let Some(p) = file {
                ItemInputSource::File(p)
            } else if stdin {
                ItemInputSource::Stdin
            } else if clipboard {
                ItemInputSource::Clipboard
            } else {
                ItemInputSource::Auto
            };
            let out = run_live_comps(&LiveCompsArgs {
                input,
                league: lg,
                state_dir: state_dir.clone(),
                data_dir: cli.data_dir.clone(),
                json,
                no_cache,
            })?;
            print_output(&out);
        }
        Cmd::Regex(args) => {
            let out = run_regex(&args, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Filter(args) => {
            let lg = resolve_league(None, &state_dir);
            let out = run_filter(&args, &lg, &state_dir)?;
            print_output(&out);
        }
        Cmd::Mcp(args) => {
            let lg = resolve_league(args.league.clone(), &state_dir);
            let ctx = McpContext {
                default_league: lg,
                explicit_state_dir,
                state_dir,
                data_dir: cli.data_dir,
            };
            run_mcp(&args, &ctx)?;
        }
        Cmd::Model(args) => {
            let opt_league = match &args.action {
                ModelSubcommand::Status { league, .. }
                | ModelSubcommand::Seed { league, .. }
                | ModelSubcommand::Override { league, .. }
                | ModelSubcommand::Inspect { league, .. } => league.clone(),
            };
            let lg = resolve_league(opt_league, &state_dir);
            let out = run_model(&args, &lg, &state_dir, &cli.data_dir)?;
            print_output(&out);
        }
        Cmd::Skill { .. } => unreachable!("handled before state_dir initialization"),
        Cmd::TestFilter { text_file, filters } => {
            let db = FilterDb::load(cli.data_dir.join("items").join("filter-db.json"))?;
            let cfg_path = filters.unwrap_or_else(|| state_dir.join("item-filters.json"));
            let cfg = ItemFilterConfig::load_or_default(&cfg_path);
            let raw = match text_file {
                Some(p) => std::fs::read_to_string(p)?,
                None => poe2_core::item_filter::SAMPLE_ES_MAGIC_HELM.to_string(),
            };
            let Some(parsed) = parse_clipboard_for_filter(&raw, &db) else {
                anyhow::bail!("Could not parse item text");
            };
            println!(
                "Item: {:?} | Base: {} | Class: {} | Group: {} | ES={} AR={} EV={} Ward={}",
                parsed.rarity,
                parsed.base_name,
                parsed.item_class,
                parsed.mod_group,
                parsed.has_energy_shield,
                parsed.has_armour,
                parsed.has_evasion,
                parsed.has_ward
            );
            for m in &parsed.mods {
                println!(
                    "  [T{} {}] {:22} -> {}",
                    m.tier.map(|t| t.to_string()).unwrap_or_else(|| "?".into()),
                    m.side.as_deref().unwrap_or("-"),
                    m.affix_name.as_deref().unwrap_or("(unmatched)"),
                    m.raw_text
                );
            }
            println!("\nFilter Rule Evaluation ({} rules):", cfg.rules.len());
            for d in diagnose_all_rules(&parsed, &cfg) {
                println!(
                    "  [{}] {:38} | enabled={} | {} | chips={:?}",
                    if d.matched { "MATCH" } else { "NO   " },
                    d.rule_name,
                    d.enabled,
                    d.reasons.join("; "),
                    d.matched_mod_chips
                );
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
    use craft_sim::{GradeArg, MechanicArg, SideArg};

    #[test]
    fn parse_advise_v3_defaults_and_flags() {
        let cli = Cli::try_parse_from([
            "pcb",
            "--state-dir",
            "/tmp/state",
            "advise",
            "--file",
            "item.txt",
            "--league",
            "Conquerors of Wraeclast",
            "--no-live",
            "--no-cache",
            "--no-log",
            "--min-net",
            "1.5",
            "--json",
        ])
        .expect("parse pcb advise");

        assert_eq!(cli.state_dir, Some(PathBuf::from("/tmp/state")));
        match cli.cmd.expect("subcommand") {
            Cmd::Advise(args) => {
                assert_eq!(args.file, Some(PathBuf::from("item.txt")));
                assert!(!args.stdin);
                assert!(!args.clipboard);
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.no_live);
                assert!(args.no_cache);
                assert!(args.no_log);
                assert!((args.min_net - 1.5).abs() < 1e-9);
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_advise_rejects_conflicting_inputs() {
        let res = Cli::try_parse_from(["pcb", "advise", "--file", "a.txt", "--stdin"]);
        assert!(res.is_err());
    }

    #[test]
    fn parse_recipes_and_price_item_flags() {
        let rec = Cli::try_parse_from([
            "pcb",
            "recipes",
            "--slot",
            "boots",
            "--league",
            "Conquerors of Wraeclast",
            "--live",
            "--no-cache",
            "--json",
            "--validate",
        ])
        .expect("parse pcb recipes");
        match rec.cmd.expect("subcommand") {
            Cmd::Recipes(args) => {
                assert_eq!(args.slot.as_deref(), Some("boots"));
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.live);
                assert!(args.no_cache);
                assert!(args.json);
                assert!(args.validate);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let price = Cli::try_parse_from([
            "pcb",
            "price-item",
            "item.txt",
            "--no-live",
            "--no-cache",
            "--json",
        ])
        .expect("parse pcb price-item");
        match price.cmd.expect("subcommand") {
            Cmd::PriceItem(args) => {
                assert_eq!(args.text_file, Some(PathBuf::from("item.txt")));
                assert!(args.no_live);
                assert!(args.no_cache);
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_merchant_args() {
        let cli = Cli::try_parse_from([
            "pcb",
            "merchant",
            "--refresh",
            "--cached",
            "--account",
            "TestExile#1234",
            "--league",
            "Conquerors of Wraeclast",
            "--tab",
            "Boots",
            "--playbook",
            "--force",
            "--min-net",
            "1.5",
            "--json",
        ])
        .expect("parse merchant");
        match cli.cmd.expect("subcommand") {
            Cmd::Merchant {
                refresh,
                force,
                cached,
                account,
                league,
                tab,
                playbook,
                min_net,
                json,
            } => {
                assert!(refresh);
                assert!(force);
                assert!(cached);
                assert_eq!(account.as_deref(), Some("TestExile#1234"));
                assert_eq!(league.as_deref(), Some("Conquerors of Wraeclast"));
                assert_eq!(tab.as_deref(), Some("Boots"));
                assert!(playbook);
                assert!((min_net - 1.5).abs() < 1e-9);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_odds_args_all_flags() {
        let cli = Cli::try_parse_from([
            "pcb",
            "odds",
            "--slot",
            "Boots (INT)",
            "--target",
            "MovementVelocity",
            "--ilvl",
            "82",
            "--grade",
            "greater",
            "--mechanic",
            "exalt",
            "--side",
            "prefix",
            "--block",
            "IncreasedLife",
            "--block",
            "IncreasedMana",
            "--two-draw",
            "--cost-div",
            "0.25",
            "--league",
            "Conquerors of Wraeclast",
            "--poe2db",
            "poe2db_1_0.json",
            "--json",
        ])
        .expect("parse pcb odds");

        match cli.cmd.expect("subcommand") {
            Cmd::Odds(args) => {
                assert_eq!(args.slot, "Boots (INT)");
                assert_eq!(args.target, vec!["MovementVelocity"]);
                assert_eq!(args.ilvl, 82);
                assert_eq!(args.grade, Some(GradeArg::Greater));
                assert_eq!(args.mechanic, MechanicArg::Exalt);
                assert_eq!(args.side, SideArg::Prefix);
                assert_eq!(args.block, vec!["IncreasedLife", "IncreasedMana"]);
                assert!(args.two_draw);
                assert_eq!(args.cost_div, Some(0.25));
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert_eq!(args.poe2db, Some(PathBuf::from("poe2db_1_0.json")));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_odds_grade_and_mechanic_variants() {
        for (grade_str, expected_grade) in [
            ("normal", GradeArg::Normal),
            ("greater", GradeArg::Greater),
            ("perfect", GradeArg::Perfect),
            ("forgemark", GradeArg::Forgemark),
            ("ancient", GradeArg::Ancient),
        ] {
            let cli = Cli::try_parse_from([
                "pcb",
                "odds",
                "--slot",
                "Ring",
                "--target",
                "FireResistance",
                "--grade",
                grade_str,
            ])
            .expect("parse grade variant");
            match cli.cmd.expect("subcommand") {
                Cmd::Odds(a) => assert_eq!(a.grade, Some(expected_grade)),
                other => panic!("unexpected command: {other:?}"),
            }
        }

        for (mech_str, expected_mech) in [
            ("exalt", MechanicArg::Exalt),
            ("desecrate", MechanicArg::Desecrate),
            ("forgemark", MechanicArg::Forgemark),
            ("essence", MechanicArg::Essence),
            ("bloodvial", MechanicArg::Bloodvial),
        ] {
            let cli = Cli::try_parse_from([
                "pcb",
                "odds",
                "--slot",
                "Ring",
                "--target",
                "FireResistance",
                "--mechanic",
                mech_str,
            ])
            .expect("parse mechanic variant");
            match cli.cmd.expect("subcommand") {
                Cmd::Odds(a) => assert_eq!(a.mechanic, expected_mech),
                other => panic!("unexpected command: {other:?}"),
            }
        }
    }

    #[test]
    fn parse_sweetspot_args() {
        let cli = Cli::try_parse_from([
            "pcb",
            "sweetspot",
            "--slot",
            "Boots (INT)",
            "--target",
            "MovementVelocity",
            "--side",
            "prefix",
            "--max-ilvl",
            "82",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb sweetspot");
        match cli.cmd.expect("subcommand") {
            Cmd::Sweetspot(args) => {
                assert_eq!(args.slot, "Boots (INT)");
                assert_eq!(args.target, vec!["MovementVelocity"]);
                assert_eq!(args.side, SideArg::Prefix);
                assert_eq!(args.max_ilvl, 82);
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_markov_args() {
        let cli = Cli::try_parse_from([
            "pcb",
            "markov",
            "--file",
            "chain.json",
            "--stop-state",
            "MID",
            "--json",
        ])
        .expect("parse pcb markov");
        match cli.cmd.expect("subcommand") {
            Cmd::Markov(args) => {
                assert_eq!(args.file, PathBuf::from("chain.json"));
                assert_eq!(args.stop_state.as_deref(), Some("MID"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_funnel_args_defaults_and_flags() {
        let defaults = Cli::try_parse_from(["pcb", "funnel", "--file", "recipe.json"])
            .expect("parse pcb funnel defaults");
        match defaults.cmd.expect("subcommand") {
            Cmd::Funnel(args) => {
                assert_eq!(args.file, PathBuf::from("recipe.json"));
                assert_eq!(args.trials, 10_000);
                assert_eq!(args.batch, 20);
                assert_eq!(args.seed, 42);
                assert!(!args.sensitivity);
                assert!(!args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let custom = Cli::try_parse_from([
            "pcb",
            "funnel",
            "--file",
            "recipe.json",
            "--trials",
            "5000",
            "--batch",
            "15",
            "--seed",
            "99",
            "--sensitivity",
            "--json",
        ])
        .expect("parse pcb funnel custom");
        match custom.cmd.expect("subcommand") {
            Cmd::Funnel(args) => {
                assert_eq!(args.file, PathBuf::from("recipe.json"));
                assert_eq!(args.trials, 5_000);
                assert_eq!(args.batch, 15);
                assert_eq!(args.seed, 99);
                assert!(args.sensitivity);
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_history_args_defaults_and_flags() {
        let defaults = Cli::try_parse_from(["pcb", "history"]).expect("parse pcb history defaults");
        match defaults.cmd.expect("subcommand") {
            Cmd::History(args) => {
                assert_eq!(args.limit, 20);
                assert!(args.league.is_none());
                assert!(!args.json);
                assert!(!args.full);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let custom = Cli::try_parse_from([
            "pcb",
            "history",
            "--limit",
            "5",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
            "--full",
        ])
        .expect("parse pcb history custom");
        match custom.cmd.expect("subcommand") {
            Cmd::History(args) => {
                assert_eq!(args.limit, 5);
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
                assert!(args.full);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_craft_stash_args_flags() {
        let cli = Cli::try_parse_from([
            "pcb",
            "craft-stash",
            "--refresh",
            "--account",
            "TestExile#1234",
            "--currency",
            "wisdom",
            "--prices",
            "997,998,999",
            "--tab",
            "Wisdom1",
            "--filter",
            "craft",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb craft-stash");
        match cli.cmd.expect("subcommand") {
            Cmd::CraftStash(args) => {
                assert!(args.refresh);
                assert_eq!(args.account.as_deref(), Some("TestExile#1234"));
                assert_eq!(args.currency.as_deref(), Some("wisdom"));
                assert_eq!(args.prices.as_deref(), Some("997,998,999"));
                assert_eq!(args.tab.as_deref(), Some("Wisdom1"));
                assert_eq!(args.filter, craft_stash::CraftStashFilterArg::Craft);
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_market_args_defaults_and_flags() {
        let defaults = Cli::try_parse_from(["pcb", "market"]).expect("parse pcb market defaults");
        match defaults.cmd.expect("subcommand") {
            Cmd::Market(args) => {
                assert_eq!(args.category, "currency");
                assert!(args.search.is_none());
                assert_eq!(args.sort, market_cmd::MarketSortArg::Price);
                assert!(!args.asc);
                assert_eq!(args.top, 25);
                assert!(!args.refresh);
                assert!(!args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let custom = Cli::try_parse_from([
            "pcb",
            "market",
            "--category",
            "breach",
            "--search",
            "reaver",
            "--sort",
            "volume",
            "--top",
            "10",
            "--refresh",
            "--json",
            "--league",
            "Conquerors of Wraeclast",
        ])
        .expect("parse pcb market flags");
        match custom.cmd.expect("subcommand") {
            Cmd::Market(args) => {
                assert_eq!(args.category, "breach");
                assert_eq!(args.search.as_deref(), Some("reaver"));
                assert_eq!(args.sort, market_cmd::MarketSortArg::Volume);
                assert_eq!(args.top, 10);
                assert!(args.refresh);
                assert!(args.json);
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_trades_args_defaults_and_flags() {
        let def = Cli::try_parse_from(["pcb", "trades"]).expect("parse pcb trades defaults");
        match def.cmd.expect("subcommand") {
            Cmd::Trades(args) => {
                assert_eq!(args.window, trades::TradeWindowArg::Days30);
                assert_eq!(args.unit, trades::TradeUnitArg::Div);
                assert!(args.search.is_none());
                assert!(args.scan_log.is_none());
                assert!(args.export_csv.is_none());
                assert!(args.league.is_none());
                assert!(!args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let full = Cli::try_parse_from([
            "pcb",
            "trades",
            "--window",
            "7d",
            "--unit",
            "ex",
            "--search",
            "ring",
            "--scan-log",
            "Client.txt",
            "--export-csv",
            "out.csv",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb trades full");
        match full.cmd.expect("subcommand") {
            Cmd::Trades(args) => {
                assert_eq!(args.window, trades::TradeWindowArg::Days7);
                assert_eq!(args.unit, trades::TradeUnitArg::Ex);
                assert_eq!(args.search.as_deref(), Some("ring"));
                assert_eq!(args.scan_log, Some(PathBuf::from("Client.txt")));
                assert_eq!(args.export_csv, Some(PathBuf::from("out.csv")));
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_sales_and_login_flags() {
        let sales_def = Cli::try_parse_from(["pcb", "sales"]).expect("parse pcb sales defaults");
        match sales_def.cmd.expect("subcommand") {
            Cmd::Sales(args) => {
                assert!(!args.refresh);
                assert_eq!(args.limit, 25);
                assert!(args.league.is_none());
                assert!(!args.json);
                assert!(!args.no_auto_login);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let sales_full = Cli::try_parse_from([
            "pcb",
            "sales",
            "--refresh",
            "--limit",
            "10",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb sales full");
        match sales_full.cmd.expect("subcommand") {
            Cmd::Sales(args) => {
                assert!(args.refresh);
                assert_eq!(args.limit, 10);
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let login = Cli::try_parse_from([
            "pcb",
            "login",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb login");
        match login.cmd.expect("subcommand") {
            Cmd::Login(args) => {
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_session_defaults_and_flags() {
        let def = Cli::try_parse_from(["pcb", "session"]).expect("parse pcb session defaults");
        match def.cmd.expect("subcommand") {
            Cmd::Session(args) => {
                assert!(args.league.is_none());
                assert!(!args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let full = Cli::try_parse_from([
            "pcb",
            "session",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb session full");
        match full.cmd.expect("subcommand") {
            Cmd::Session(args) => {
                assert_eq!(args.league.as_deref(), Some("Conquerors of Wraeclast"));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_regex_flags_and_defaults() {
        let parsed = Cli::try_parse_from([
            "pcb",
            "regex",
            "--avoid",
            "penetrate,temporal",
            "--want",
            "rarity",
            "--min-tier",
            "15",
            "--min-rarity",
            "85",
            "--max-len",
            "250",
            "--round10",
            "--json",
        ])
        .expect("parse pcb regex");
        match parsed.cmd.expect("subcommand") {
            Cmd::Regex(args) => {
                assert_eq!(args.avoid, vec!["penetrate", "temporal"]);
                assert_eq!(args.want, vec!["rarity"]);
                assert_eq!(args.min_tier, Some(15));
                assert_eq!(args.min_rarity, Some(85));
                assert_eq!(args.max_len, 250);
                assert!(args.round10);
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_skill_flag_and_subcommand() {
        let default_flag = Cli::try_parse_from(["pcb", "--skill"]).expect("parse pcb --skill");
        assert_eq!(default_flag.skill.as_deref(), Some("overview"));
        assert!(default_flag.cmd.is_none());

        let topic_flag = Cli::try_parse_from(["pcb", "--skill", "crafting-laws"])
            .expect("parse pcb --skill crafting-laws");
        assert_eq!(topic_flag.skill.as_deref(), Some("crafting-laws"));
        assert!(topic_flag.cmd.is_none());

        let sub = Cli::try_parse_from(["pcb", "skill", "traps"]).expect("parse pcb skill traps");
        assert!(sub.skill.is_none());
        match sub.cmd.expect("subcommand") {
            Cmd::Skill { topic } => assert_eq!(topic, "traps"),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parse_model_subcommands_and_flags() {
        let st = Cli::try_parse_from([
            "pcb",
            "model",
            "status",
            "--league",
            "Conquerors of Wraeclast",
            "--json",
        ])
        .expect("parse pcb model status");
        match st.cmd.expect("subcommand") {
            Cmd::Model(args) => match args.action {
                ModelSubcommand::Status { league, json } => {
                    assert_eq!(league.as_deref(), Some("Conquerors of Wraeclast"));
                    assert!(json);
                }
                other => panic!("unexpected action: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }

        let seed = Cli::try_parse_from(["pcb", "model", "seed"]).expect("parse pcb model seed");
        assert!(matches!(
            seed.cmd,
            Some(Cmd::Model(ModelArgs {
                action: ModelSubcommand::Seed { .. }
            }))
        ));

        let ov = Cli::try_parse_from([
            "pcb",
            "model",
            "override",
            "--synergy",
            "--slot",
            "Focus",
            "--require",
            "minion skills,chaos resistance",
            "--base",
            "Sacred",
            "--mult",
            "1.5",
            "--note",
            "Sacred chase",
        ])
        .expect("parse pcb model override synergy");
        match ov.cmd.expect("subcommand") {
            Cmd::Model(args) => match args.action {
                ModelSubcommand::Override {
                    synergy,
                    slot,
                    require,
                    base,
                    mult,
                    note,
                    ..
                } => {
                    assert!(synergy);
                    assert_eq!(slot.as_deref(), Some("Focus"));
                    assert_eq!(require.as_deref(), Some("minion skills,chaos resistance"));
                    assert_eq!(base.as_deref(), Some("Sacred"));
                    assert_eq!(mult, Some(1.5));
                    assert_eq!(note.as_deref(), Some("Sacred chase"));
                }
                other => panic!("unexpected action: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }

        let insp = Cli::try_parse_from(["pcb", "model", "inspect", "--slot", "Focus"])
            .expect("parse pcb model inspect");
        match insp.cmd.expect("subcommand") {
            Cmd::Model(args) => match args.action {
                ModelSubcommand::Inspect { slot, .. } => assert_eq!(slot, "Focus"),
                other => panic!("unexpected action: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
