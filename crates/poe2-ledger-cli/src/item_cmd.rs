//! Shared PoE2 item-text CLI helpers plus `pcb legal-moves`, `pcb live-comps`, and V3
//! `pcb price-item` (powered by `poe2_merchant::v3_pricer::price_item_v3`).

use anyhow::{Context, Result, bail};
use clap::Args;
use poe2_core::market::{NinjaClient, PriceBook, trade2_entry_to_item_text};
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{
    LegalMovesReport, Poe2Db, SolverPrices, compute_finishing_cost, compute_legal_moves,
    parse_poe2_item, state_from_parsed,
};
use poe2_merchant::{
    LiveCompsResult, V3PriceRequest, V3PriceSource, V3PriceVerdict, analyze_unique_rolls,
    fetch_live_comps_auto, fetch_unique_high_roll_comps, format_listable_price,
    live_comp_input_from_parsed, non_craftable_reason, price_item_v3,
};
use std::fmt::Write as _;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

pub const POE2DB_FILENAME: &str = "poe2db_1_0.json";

/// Resolved input source for raw PoE2 clipboard item text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemInputSource {
    File(PathBuf),
    Text(String),
    Stdin,
    Clipboard,
    Auto,
}

/// Read raw PoE2 item text from file, stdin, clipboard, or auto-detected source.
pub fn read_item_text(source: &ItemInputSource) -> Result<String> {
    let raw = match source {
        ItemInputSource::File(path) => std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read item file {}", path.display()))?,
        ItemInputSource::Text(text) => text.clone(),
        ItemInputSource::Stdin => read_stdin_text()?,
        ItemInputSource::Clipboard => read_clipboard_text()?,
        ItemInputSource::Auto => {
            if !std::io::stdin().is_terminal() {
                read_stdin_text()?
            } else {
                read_clipboard_text().context(
                    "No --file / --stdin given and stdin is a terminal; failed to read clipboard",
                )?
            }
        }
    };
    if raw.trim().is_empty() {
        bail!("Item text is empty (copy an item in PoE2 with Ctrl+C or pass --file / --stdin)");
    }
    Ok(raw)
}

fn read_stdin_text() -> Result<String> {
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .context("Failed to read item text from stdin")?;
    Ok(buf)
}

fn read_clipboard_text() -> Result<String> {
    let mut cb = arboard::Clipboard::new().context("Could not open OS clipboard")?;
    cb.get_text()
        .context("OS clipboard did not contain text (copy a PoE2 item with Ctrl+C first)")
}

/// Read a GGG Trade2 fetch JSON (`{ "item": ..., "listing": ... }`, `{ "result": [...] }`, or raw
/// `item`) from a file (or `-` for stdin) and convert via the canonical Rust serializer.
pub fn read_trade2_json_item_text(path: &Path) -> Result<String> {
    let raw = if path == Path::new("-") {
        read_stdin_text().context("Failed to read Trade2 JSON from stdin")?
    } else {
        std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read Trade2 JSON file {}", path.display()))?
    };
    let val: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse Trade2 JSON from {}", path.display()))?;
    trade2_entry_to_item_text(&val)
}

/// Locate a league-scoped data artifact (`poe2db_1_0.json`, etc.) in
/// `league_state_dir(&state_dir, &league)` first, falling back to `data_dir`.
pub fn resolve_data_artifact(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    filename: &str,
) -> Option<PathBuf> {
    let league_path = league_state_dir(state_dir, league).join(filename);
    if league_path.is_file() {
        return Some(league_path);
    }
    let data_path = data_dir.join(filename);
    if data_path.is_file() {
        return Some(data_path);
    }
    None
}

/// Load `poe2db_1_0.json` if available, falling back to [`Poe2Db::empty`]. For looking up prices only: advice made
/// without the data is wrong, so it uses [`load_poe2db_required`].
fn load_poe2db_optional(state_dir: &Path, data_dir: &Path, league: &str) -> Poe2Db {
    resolve_data_artifact(state_dir, data_dir, league, POE2DB_FILENAME)
        .and_then(|p| Poe2Db::load_from_file(&p).ok())
        .unwrap_or_else(Poe2Db::empty)
}

/// Load `poe2db_1_0.json`, refusing to proceed if missing or unusable.
pub fn load_poe2db_required(state_dir: &Path, data_dir: &Path, league: &str) -> Result<Poe2Db> {
    let Some(path) = resolve_data_artifact(state_dir, data_dir, league, POE2DB_FILENAME) else {
        bail!(
            "{POE2DB_FILENAME} is missing.\nSearched:\n  1. {}\n  2. {}\nCopy {POE2DB_FILENAME} into the league or data directory and retry.",
            league_state_dir(state_dir, league)
                .join(POE2DB_FILENAME)
                .display(),
            data_dir.join(POE2DB_FILENAME).display(),
        );
    };
    let pdb = Poe2Db::load_from_file(&path)
        .map_err(|e| anyhow::anyhow!("Failed to load {}: {e}", path.display()))?;
    if pdb.is_empty() {
        bail!("{} contains no item slots.", path.display());
    }
    Ok(pdb)
}

/// Build live dynamic [`SolverPrices`] from all entries in a `poe.ninja` [`PriceBook`].
pub fn solver_prices_from_book(book: &PriceBook) -> SolverPrices {
    poe2_core::craft_stash::solver_prices_from_book(book)
}

/// Format a Divine amount cleanly: Chaos below `0.85d`, Divines at or above `0.85d`.
pub fn fmt_val(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    if div.abs() < 0.85 {
        let c = div * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else {
        format!("{div:.2}d")
    }
}

/// Format a signed Divine delta cleanly (`+1.45d`, `+12c`, `-3.5c`, `0.00d`).
pub fn fmt_signed(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    if div.abs() < 1e-4 {
        return "0.00d".to_string();
    }
    let sign = if div >= 0.0 { "+" } else { "-" };
    let abs_d = div.abs();
    if abs_d < 0.85 {
        let c = abs_d * eff_cpd;
        if c < 10.0 {
            format!("{sign}{c:.1}c")
        } else {
            format!("{sign}{c:.0}c")
        }
    } else {
        format!("{sign}{abs_d:.2}d")
    }
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
}

/// Human-readable label for a [`V3PriceSource`].
pub fn price_source_label(src: V3PriceSource) -> &'static str {
    match src {
        V3PriceSource::LiveCompsAndMl => "Live Trade2 + ML",
        V3PriceSource::LiveUnique => "Live Unique",
        V3PriceSource::PoeNinjaUnique => "poe.ninja Unique",
        V3PriceSource::LocalModel => "Local Model",
        V3PriceSource::MlPrior => "ML Prior",
        V3PriceSource::Vendor => "Vendor",
        V3PriceSource::Unavailable => "Unavailable",
    }
}

/// Arguments for `pcb price-item` (V3 Unified Live Pricer).
#[derive(Args, Debug, Clone)]
pub struct PriceItemArgs {
    /// Optional positional path to a raw PoE2 clipboard item text file.
    pub text_file: Option<PathBuf>,
    /// Read raw PoE2 item text (`Ctrl+C` / `Ctrl+Alt+C`) from a file.
    #[arg(long, conflicts_with_all = ["trade2_json", "stdin", "clipboard"])]
    pub file: Option<PathBuf>,
    /// Read a GGG Trade2 fetch JSON from a file (or `-` for stdin).
    #[arg(long = "trade2-json", value_name = "FILE", conflicts_with_all = ["file", "stdin", "clipboard"])]
    pub trade2_json: Option<PathBuf>,
    /// Read raw PoE2 item text from stdin.
    #[arg(long, conflicts_with = "clipboard")]
    pub stdin: bool,
    /// Read raw PoE2 item text from the OS clipboard.
    #[arg(long)]
    pub clipboard: bool,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Offline ML-only pricing (disables live Trade2 comp fetches).
    #[arg(long)]
    pub no_live: bool,
    /// Bypass ephemeral disk caches (`poe2price_cache.json` and `live_comps_cache.json`).
    #[arg(long)]
    pub no_cache: bool,
    /// Emit structured `V3PriceVerdict` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Execute `pcb price-item` directly via `poe2_merchant::v3_pricer::price_item_v3`.
pub fn run_price_item(
    args: &PriceItemArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let item_text = if let Some(ref json_path) = args.trade2_json {
        read_trade2_json_item_text(json_path)?
    } else {
        let input = if let Some(path) = args.file.as_ref().or(args.text_file.as_ref()) {
            ItemInputSource::File(path.clone())
        } else if args.stdin {
            ItemInputSource::Stdin
        } else if args.clipboard {
            ItemInputSource::Clipboard
        } else {
            ItemInputSource::Auto
        };
        read_item_text(&input)?
    };
    run_price_item_text(&item_text, args, league, state_dir, data_dir)
}

/// Build a [`V3PriceRequest`] using the exact same `compute_finishing_cost(&meta, &prices)`
/// calculation as `advise_item_v3`, so `pcb price-item` and `pcb advise` never disagree on
/// finish cost or Fair price for unfinished armour/foci.
fn build_price_item_v3_request(
    item_text: &str,
    parsed: &poe2_craft_solver::ParsedItem,
    prices: &SolverPrices,
    args: &PriceItemArgs,
    league: &str,
    state_dir: &Path,
    session: Option<String>,
) -> V3PriceRequest {
    let (_, meta) = state_from_parsed(parsed);
    let fin = compute_finishing_cost(&meta, prices);
    let league_dir = league_state_dir(state_dir, league);
    let mut req = V3PriceRequest::new(
        item_text,
        league,
        league_dir,
        prices.effective_cpd(),
        prices.effective_epd(),
    );
    req.allow_live_comps = !args.no_live;
    req.no_cache = args.no_cache;
    req.poesessid = session;
    req.parsed = Some(parsed.clone());
    req.finishing_cost_div = Some(fin.total_div);
    req
}

/// Execute V3 unified pricing on an in-memory PoE2 clipboard text string (also used by `pcb mcp`).
pub fn run_price_item_text(
    item_text: &str,
    args: &PriceItemArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    if let Some(reason) = non_craftable_reason(item_text) {
        bail!("{reason} (use `pcb prices --search <name>` for currency/consumable rates)");
    }

    let pdb = load_poe2db_optional(state_dir, data_dir, league);
    let parsed = parse_poe2_item(item_text, &pdb)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;

    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = if args.no_live {
        ninja.load_cached_book(league)
    } else {
        ninja.load_or_refresh_exchange(league, 1800)
    };
    let prices = solver_prices_from_book(&book);
    let cpd = prices.effective_cpd();
    let session = if args.no_live {
        None
    } else {
        poe2_win::credential::read_poe_session()
    };

    let req = build_price_item_v3_request(item_text, &parsed, &prices, args, league, state_dir, session);

    let verdict = price_item_v3(&req)?;
    if args.json {
        return serde_json::to_string_pretty(&verdict)
            .context("Failed to serialize V3PriceVerdict to JSON");
    }

    let title = if parsed.name.trim().is_empty() {
        parsed.base_type.clone()
    } else {
        format!("{} ({})", parsed.name, parsed.base_type)
    };
    Ok(format_price_verdict_terminal(
        &title,
        &parsed.slot_key,
        parsed.ilvl,
        &verdict,
        league,
        cpd,
    ))
}

/// Format a [`V3PriceVerdict`] for terminal output (shared by `pcb price-item` and `pcb advise`).
pub fn format_price_block(verdict: &V3PriceVerdict, cpd: f64) -> String {
    let mut out = String::new();
    let fair_list = if verdict.fair_div * cpd >= 2.0 {
        format!(" (List {})", format_listable_price(verdict.fair_div, cpd))
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "UNIFIED PRICE: Fair {}{} | Fast {} | Source: {} | Reliability: {} | Conf {}% [{:.0}ms]",
        fmt_val(verdict.fair_div, cpd),
        fair_list,
        fmt_val(verdict.fast_div, cpd),
        price_source_label(verdict.source),
        verdict.reliability.as_str(),
        verdict.calibrated_confidence(),
        verdict.elapsed_ms,
    );

    if let Some(ref ml) = verdict.ml_estimate {
        let range_s = if ml.low_div > 0.0 && ml.high_div > 0.0 {
            format!(
                " ({}–{})",
                fmt_val(ml.low_div, cpd),
                fmt_val(ml.high_div, cpd)
            )
        } else {
            String::new()
        };
        let proj_s = match verdict.projected_ml_div {
            Some(p) if p > verdict.as_is_ml_div + 0.01 => {
                format!(
                    " | As-Is {} -> Proj {}",
                    fmt_val(verdict.as_is_ml_div, cpd),
                    fmt_val(p, cpd)
                )
            }
            _ => String::new(),
        };
        let _ = writeln!(
            out,
            "  ML Model:   {}{} | Conf {}%{}",
            fmt_val(ml.price_div, cpd),
            range_s,
            ml.confidence,
            proj_s,
        );
    }

    if let Some(ref note) = verdict.unfinished_finish_note {
        let _ = writeln!(out, "  Finish Tip: {note}");
    }

    if let Some(ref lnote) = verdict.liquidity_note {
        let _ = writeln!(out, "  Liquidity:  {lnote}");
    } else if verdict.liquidity_factor > 0.0 && verdict.liquidity_factor < 0.995 {
        let _ = writeln!(
            out,
            "  Liquidity:  x{:.2} clearing discount",
            verdict.liquidity_factor
        );
    }

    if let Some(ref cb) = verdict.comp_bracket {
        let fmt_range = |lo: Option<f64>, hi: Option<f64>| -> String {
            match (lo, hi) {
                (Some(a), Some(b)) if (b - a).abs() >= 0.01 => {
                    format!("{}–{}", fmt_val(a, cpd), fmt_val(b, cpd))
                }
                (Some(a), _) => fmt_val(a, cpd),
                _ => "—".to_string(),
            }
        };
        let mut segs: Vec<String> = Vec::new();
        if cb.n_floor > 0 {
            segs.push(format!(
                "Floor {} ({})",
                fmt_range(cb.floor_min_div, cb.floor_max_div),
                cb.n_floor
            ));
        }
        if cb.n_near > 0 {
            segs.push(format!(
                "Near {} ({})",
                fmt_range(cb.near_min_div, cb.near_max_div),
                cb.n_near
            ));
        }
        if cb.n_ceiling > 0 {
            segs.push(format!(
                "Ceil {} ({})",
                fmt_range(cb.ceiling_min_div, cb.ceiling_max_div),
                cb.n_ceiling
            ));
        }
        if !segs.is_empty() {
            let _ = writeln!(
                out,
                "  Bracket:    {} -> {}",
                segs.join(" · "),
                fmt_val(cb.bracket_div, cpd),
            );
        }
    }

    if let Some(ref dnote) = verdict.dominance_note {
        let _ = writeln!(out, "  Dominance:  {dnote}");
    }

    if let Some(ref lc) = verdict.live_comps {
        let floor_s = lc
            .floor_div
            .map(|v| fmt_val(v, cpd))
            .unwrap_or_else(|| "—".to_string());
        let q25_s = lc
            .q25_div
            .map(|v| fmt_val(v, cpd))
            .unwrap_or_else(|| "—".to_string());
        let med_s = lc
            .median_div
            .map(|v| fmt_val(v, cpd))
            .unwrap_or_else(|| "—".to_string());
        let cache_tag = if lc.from_cache { "cached" } else { "live" };
        let _ = writeln!(
            out,
            "  Live Comps: {} comps ({} matches, {}) | Floor {} | q25 {} | Med {}",
            lc.comp_count, lc.total_matches, cache_tag, floor_s, q25_s, med_s,
        );
        if !lc.trade_url.is_empty() {
            let _ = writeln!(out, "  Trade2 URL: {}", lc.trade_url);
        }
        for (i, l) in lc.listings.iter().take(5).enumerate() {
            let label = if l.name.is_empty() {
                l.base_type.clone()
            } else {
                format!("{} ({})", l.name, l.base_type)
            };
            let _ = writeln!(
                out,
                "    #{:<2} {:>7} (~{:>6}) | {:<28} | {}",
                i + 1,
                l.price_label,
                fmt_val(l.price_div, cpd),
                truncate_chars(&label, 28),
                l.key_stats,
            );
        }
    }

    out
}

fn format_price_verdict_terminal(
    title: &str,
    slot_key: &str,
    ilvl: u8,
    verdict: &V3PriceVerdict,
    league: &str,
    cpd: f64,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== V3 Unified Price ({league}) ===");
    let es_bit = match (verdict.observed_es, verdict.projected_es) {
        (Some(o), Some(p)) if p > o => format!(" | ES {o} -> {p} (Q20 + Greater Iron)"),
        (Some(o), _) if o > 0 => format!(" | ES {o}"),
        (_, Some(p)) if p > 0 => format!(" | Proj ES {p}"),
        _ => String::new(),
    };
    let _ = writeln!(out, "Item:  {title} | {slot_key} i{ilvl}{es_bit}");
    out.push_str(&format_price_block(verdict, cpd));
    out
}

/// Parameters for running `live-comps`.
#[derive(Debug, Clone)]
pub struct LiveCompsArgs {
    pub input: ItemInputSource,
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub json: bool,
    pub no_cache: bool,
}

/// Run `pcb live-comps` (15-min disk cache + 2-step auto-relaxation).
pub fn run_live_comps(args: &LiveCompsArgs) -> Result<String> {
    let raw = read_item_text(&args.input)?;
    let pdb = load_poe2db_optional(&args.state_dir, &args.data_dir, &args.league);
    let parsed = parse_poe2_item(&raw, &pdb)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;

    let ninja = NinjaClient::new(args.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&args.league);
    let prices = solver_prices_from_book(&book);

    let league_dir = league_state_dir(&args.state_dir, &args.league);
    let session = poe2_win::credential::read_poe_session();
    if parsed.rarity.eq_ignore_ascii_case("Unique") {
        let res = fetch_unique_high_roll_comps(
            &raw,
            &args.league,
            &league_dir,
            prices.effective_cpd(),
            prices.effective_epd(),
            args.no_cache,
            session.as_deref(),
        )?;
        if args.json {
            return serde_json::to_string_pretty(&res)
                .context("Failed to serialize LiveCompsResult as JSON");
        }
        let mut out = String::new();
        if let Some(roll) = analyze_unique_rolls(&raw) {
            let tag = if roll.is_high_roll {
                "HIGH-ROLL"
            } else {
                "STANDARD"
            };
            let _ = writeln!(
                out,
                "Unique Rolls: {} ({:.0}% avg / {:.0}% peak across {} range mod(s)) [{}]",
                roll.name, roll.roll_pct, roll.max_mod_pct, roll.range_mod_count, tag
            );
        }
        out.push_str(&format_live_comps_terminal(&res, prices.effective_cpd()));
        return Ok(out);
    }

    let mut query_input = live_comp_input_from_parsed(&parsed, &args.league);
    if parsed.rarity.eq_ignore_ascii_case("Magic") {
        query_input.mods.push("Rarity: Magic".to_string());
    }
    let res = fetch_live_comps_auto(
        &query_input,
        &league_dir,
        prices.effective_cpd(),
        prices.effective_epd(),
        args.no_cache,
        session.as_deref(),
    )?;

    if args.json {
        return serde_json::to_string_pretty(&res)
            .context("Failed to serialize LiveCompsResult as JSON");
    }
    Ok(format_live_comps_terminal(&res, prices.effective_cpd()))
}

/// Format [`LiveCompsResult`] as a crisp deterministic terminal summary.
pub fn format_live_comps_terminal(res: &LiveCompsResult, cpd: f64) -> String {
    let mut out = String::new();
    let cache_tag = if res.from_cache { "CACHED 0ms" } else { "LIVE" };
    let _ = writeln!(
        out,
        "=== Live Trade2 Comps ({}) [{} | {:.1}ms] ===",
        res.league, cache_tag, res.elapsed_ms
    );
    let _ = writeln!(
        out,
        "Slot:    {} | Query: {} | Filters: {}",
        res.slot_key,
        res.query_hash,
        if res.filter_summary.is_empty() {
            "(none)".to_string()
        } else {
            res.filter_summary.join(", ")
        }
    );
    let floor_str = res
        .floor_div
        .map(|v| fmt_val(v, cpd))
        .unwrap_or_else(|| "—".to_string());
    let med_str = res
        .median_div
        .map(|v| fmt_val(v, cpd))
        .unwrap_or_else(|| "—".to_string());
    let range_part = match (res.q25_div, res.q75_div) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi > 0.0 => {
            format!(" | Range {}–{}", fmt_val(lo, cpd), fmt_val(hi, cpd))
        }
        _ => {
            let mut ps: Vec<f64> = res
                .listings
                .iter()
                .map(|l| l.price_div)
                .filter(|p| p.is_finite() && *p > 0.0)
                .collect();
            ps.sort_by(f64::total_cmp);
            if let (Some(&lo), Some(&hi)) = (ps.first(), ps.last())
                && ps.len() >= 2
            {
                format!(" | Range {}–{}", fmt_val(lo, cpd), fmt_val(hi, cpd))
            } else {
                String::new()
            }
        }
    };
    let _ = writeln!(
        out,
        "Summary: {} comps fetched ({} total matches) | Floor {} | Median {}{} | Reliability: {} | Ingested +{}",
        res.comp_count,
        res.total_matches,
        floor_str,
        med_str,
        range_part,
        res.reliability.as_str(),
        res.ingested_new
    );
    if !res.trade_url.is_empty() {
        let _ = writeln!(out, "Trade2:  {}", res.trade_url);
    }
    if !res.listings.is_empty() {
        let _ = writeln!(out);
        for (i, l) in res.listings.iter().enumerate() {
            let label = if l.name.is_empty() {
                l.base_type.clone()
            } else {
                format!("{} ({})", l.name, l.base_type)
            };
            let _ = writeln!(
                out,
                "  #{:<2} {:>7} (~{:>6}) | {} | {}",
                i + 1,
                l.price_label,
                fmt_val(l.price_div, cpd),
                label,
                l.key_stats
            );
        }
    }
    out
}

/// Parameters for running `legal-moves`.
#[derive(Debug, Clone)]
pub struct LegalMovesArgs {
    pub input: ItemInputSource,
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub json: bool,
}

/// Execute `legal-moves` deterministically using `poe2db_1_0.json` + live orb prices.
pub fn run_legal_moves(args: &LegalMovesArgs) -> Result<String> {
    let item_text = read_item_text(&args.input)?;
    if let Some(reason) = non_craftable_reason(&item_text) {
        bail!("{reason}");
    }

    let pdb = load_poe2db_required(&args.state_dir, &args.data_dir, &args.league)?;
    let ninja = NinjaClient::new(args.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&args.league);
    let prices = solver_prices_from_book(&book);

    let parsed = parse_poe2_item(&item_text, &pdb)
        .map_err(|e| anyhow::anyhow!("legal-moves parse failed: {e}"))?;
    let (root, meta) = state_from_parsed(&parsed);
    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let report = compute_legal_moves(&parsed, &root, &meta, &prices, &pools);

    if args.json {
        return serde_json::to_string_pretty(&report)
            .context("Failed to serialize LegalMovesReport to JSON");
    }
    Ok(format_legal_moves_terminal(&report, &args.league))
}

/// Format [`LegalMovesReport`] as a crisp deterministic terminal table.
pub fn format_legal_moves_terminal(report: &LegalMovesReport, league: &str) -> String {
    let mut out = String::new();
    let cpd = report.chaos_per_div.max(1.0);
    let title = if report.item_name.is_empty() {
        report.base_type.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };
    let _ = writeln!(out, "=== Legal Crafting Moves ({league}) ===");
    let _ = writeln!(
        out,
        "Item:   {} | {} | {} | i{} Q{}% S={} | P={}/{} S={}/{}",
        title,
        report.rarity,
        report.slot_key,
        report.ilvl,
        report.quality,
        report.sockets,
        report.prefixes,
        report.max_prefixes,
        report.suffixes,
        report.max_suffixes,
    );
    let _ = writeln!(
        out,
        "Flags:  crafted={} | fractured={} | desecrated={} | corrupted={}",
        report.has_crafted, report.has_fractured, report.has_desecrated, report.corrupted
    );
    let _ = writeln!(
        out,
        "Finish: {} (1d = {:.1}c)",
        fmt_val(report.finishing_cost.total_div, cpd),
        cpd,
    );

    let _ = writeln!(out);
    let _ = writeln!(out, "Legal Moves ({}):", report.legal_moves.len());
    let _ = writeln!(
        out,
        "  {:<3} {:<34} {:<30} {:>8}  Outcome",
        "#", "Move", "Omen", "Cost"
    );
    let _ = writeln!(
        out,
        "  {:-<3} {:-<34} {:-<30} {:-<8}  {:-<32}",
        "", "", "", "", ""
    );
    for (idx, mv) in report.legal_moves.iter().enumerate() {
        let _ = writeln!(
            out,
            "  {:<3} {:<34} {:<30} {:>8}  {}",
            idx + 1,
            truncate_chars(&mv.name, 34),
            truncate_chars(&mv.omen, 30),
            fmt_val(mv.step_cost_d, cpd),
            mv.outcome_summary,
        );
    }

    if !report.illegal_reasons.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Illegal / Blocked Move Categories:");
        for r in &report.illegal_reasons {
            let _ = writeln!(out, "  - {}: {}", r.category, r.reason);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::PriceReliability;

    #[test]
    fn format_price_block_renders_unified_price_ml_and_live_comps() {
        let verdict = V3PriceVerdict {
            fair_div: 12.5,
            fast_div: 10.2,
            as_is_ml_div: 9.0,
            projected_ml_div: Some(13.0),
            ml_estimate: Some(poe2_merchant::Poe2PriceEstimate {
                price_div: 12.8,
                low_div: 9.5,
                high_div: 16.0,
                confidence: 82,
                ..Default::default()
            }),
            live_comps: Some(LiveCompsResult {
                comp_count: 6,
                total_matches: 14,
                floor_div: Some(10.0),
                q25_div: Some(11.5),
                median_div: Some(13.5),
                reliability: PriceReliability::High,
                trade_url: "https://www.pathofexile.com/trade2/search/poe2/Test/abc".into(),
                ..Default::default()
            }),
            source: V3PriceSource::LiveCompsAndMl,
            reliability: PriceReliability::High,
            observed_es: Some(170),
            projected_es: Some(336),
            unfinished_finish_note: Some("Unfinished Q0 2S (170 -> 336 ES after Q20 + Iron)".into()),
            comp_bracket: Some(poe2_merchant::CompBracketSummary {
                bracket_div: 99.4,
                n_floor: 3,
                n_near: 3,
                n_ceiling: 2,
                n_unpaid_mod_ceiling: 0,
                n_non_rare_comps: 0,
                floor_min_div: Some(60.0),
                floor_max_div: Some(65.0),
                near_min_div: Some(55.0),
                near_max_div: Some(130.0),
                ceiling_min_div: Some(150.0),
                ceiling_max_div: Some(150.0),
                mean_dist: 0.42,
            }),
            dominance_note: Some("Live comps stronger than item -> discounted below ceiling".into()),
            elapsed_ms: 42,
            ..Default::default()
        };
        let out = format_price_block(&verdict, 25.0);
        assert!(out.contains("UNIFIED PRICE: Fair 12.50d"), "out={out}");
        assert!(out.contains("Fast 10.20d"), "out={out}");
        assert!(out.contains("Live Trade2 + ML"), "out={out}");
        assert!(out.contains("Conf 82%"), "out={out}");
        assert!(
            out.contains("Bracket:    Floor 60.00d–65.00d (3) · Near 55.00d–130.00d (3) · Ceil 150.00d (2) -> 99.40d"),
            "out={out}"
        );
        assert!(out.contains("Dominance:  Live comps stronger than item"), "out={out}");
        assert!(out.contains("Floor 10.00d | q25 11.50d | Med 13.50d"), "out={out}");
        assert!(out.contains("https://www.pathofexile.com/trade2/search/poe2/Test/abc"));
    }

    #[test]
    fn legal_moves_need_the_crafting_data() {
        let tmp = std::env::temp_dir().join(format!("pcb-legal-moves-v3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let sample = "\
Item Class: Boots
Rarity: Rare
Grim Tread
Sekhema Sandals
--------
Energy Shield: 190 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
35% increased Movement Speed
+45 to maximum Energy Shield
+25% to Fire Resistance";
        let args = LegalMovesArgs {
            input: ItemInputSource::Text(sample.into()),
            league: "Conquerors of Wraeclast".into(),
            state_dir: tmp.clone(),
            data_dir: PathBuf::from("data"),
            json: false,
        };
        // Without the data it listed 2 moves for this item instead of 26 and said nothing.
        let err = run_legal_moves(&args).expect_err("no crafting data").to_string();
        assert!(err.contains("poe2db_1_0.json is missing"), "err={err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn price_item_rejects_currency_and_non_craftable_items() {
        let tmp = std::env::temp_dir().join(format!("pcb-price-currency-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let args = PriceItemArgs {
            text_file: None,
            file: None,
            trade2_json: None,
            stdin: false,
            clipboard: false,
            league: None,
            no_live: true,
            no_cache: true,
            json: false,
        };

        let divine_orb = "\
Item Class: Stackable Currency
Rarity: Currency
Divine Orb
--------
Stack Size: 1/20
--------
Randomises the values of the random modifiers on an item";

        let err = run_price_item_text(
            divine_orb,
            &args,
            "Conquerors of Wraeclast",
            &tmp,
            Path::new("data"),
        )
        .expect_err("Currency item must be rejected by price-item");
        let msg = format!("{err}");
        assert!(
            msg.contains("Non-craftable") && msg.contains("Currency"),
            "unexpected error message: {msg}"
        );

        let rarity_only_currency = "Rarity: Currency\nDivine Orb";
        let err2 = run_price_item_text(
            rarity_only_currency,
            &args,
            "Conquerors of Wraeclast",
            &tmp,
            Path::new("data"),
        )
        .expect_err("Rarity: Currency without Item Class must be rejected");
        assert!(format!("{err2}").contains("Currency"), "err2={err2}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn price_item_request_sets_exact_finishing_cost_matching_craft_solver() {
        let tmp = std::env::temp_dir().join(format!("pcb-price-fin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let unfinished_focus = "\
Item Class: Foci
Rarity: Rare
Blight Focus
Sacred Focus
--------
Energy Shield: 240 (augmented)
--------
Item Level: 82
--------
+60 to maximum Energy Shield
+100% increased Energy Shield
+1 to Level of all Minion Skills";

        let pdb = Poe2Db::empty();
        let parsed = parse_poe2_item(unfinished_focus, &pdb).expect("parse focus");
        let (_, meta) = state_from_parsed(&parsed);

        let mut prices = SolverPrices::empty(25.0, 250.0);
        prices.insert("Arcanist's Etcher", 2.0);
        prices.insert("Artificer's Orb", 1.0);
        prices.insert("Greater Iron Rune", 3.0);

        let expected_fin = compute_finishing_cost(&meta, &prices);
        assert!(
            expected_fin.total_div > 0.0,
            "unfinished Q0 0S focus must have positive finishing cost"
        );

        let args = PriceItemArgs {
            text_file: None,
            file: None,
            trade2_json: None,
            stdin: false,
            clipboard: false,
            league: None,
            no_live: true,
            no_cache: true,
            json: false,
        };
        let req = build_price_item_v3_request(
            unfinished_focus,
            &parsed,
            &prices,
            &args,
            "Conquerors of Wraeclast",
            &tmp,
            None,
        );
        assert_eq!(req.finishing_cost_div, Some(expected_fin.total_div));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
