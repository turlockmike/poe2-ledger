//! `craft-solve` subcommand: offline / clipboard / stdin PoE2 1.0 crafting solver powered by
//! `poe2-craft-solver` and cached `poe.ninja` league exchange rates.

use anyhow::{Context, Result, bail};
use poe2_core::market::{NinjaClient, PriceBook};
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{
    CraftSolverEngine, LegalMovesReport, ParsedItem, RankedMove, SolveReport, SolverPrices,
    VisualModSlot, is_attack_weapon_slot,
};
use poe2_merchant::{
    LiveCompQueryInput, LiveCompsResult, analyze_unique_rolls, fetch_live_comps,
    fetch_unique_high_roll_comps, format_listable_price, non_craftable_reason,
};
use std::fmt::Write as _;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

/// Resolved input source for `craft-solve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemInputSource {
    File(PathBuf),
    Text(String),
    Stdin,
    Clipboard,
    Auto,
}

/// Parameters for running `craft-solve`.
#[derive(Debug, Clone)]
pub struct CraftSolveArgs {
    pub input: ItemInputSource,
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub depth: u8,
    pub mdp: bool,
    pub json: bool,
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

/// Locate a league-scoped solver artifact (`eval_trees_1_0.bin` or `poe2db_1_0.json`) in
/// `league_state_dir(&state_dir, &league)` first, falling back to `data_dir`.
pub fn resolve_solver_artifact(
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

/// Build live dynamic [`SolverPrices`] from ALL entries in a `poe.ninja` [`PriceBook`].
pub fn solver_prices_from_book(book: &PriceBook) -> SolverPrices {
    poe2_core::craft_stash::solver_prices_from_book(book)
}

/// Execute `craft-solve` and return the formatted stdout string (JSON or terminal readout).
pub fn run_craft_solve(args: &CraftSolveArgs) -> Result<String> {
    let item_text = read_item_text(&args.input)?;
    if let Some(reason) = non_craftable_reason(&item_text) {
        bail!("{reason}");
    }

    let gbdt_path = resolve_solver_artifact(
        &args.state_dir,
        &args.data_dir,
        &args.league,
        "eval_trees_1_0.bin",
    );
    let poe2db_path = resolve_solver_artifact(
        &args.state_dir,
        &args.data_dir,
        &args.league,
        "poe2db_1_0.json",
    );

    let mut engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());

    // Apply live cached poe.ninja prices for all crafting currencies + Divine/Exalted rates
    // via SolverPrices::from_lookup (auto-refreshes exchange categories only when stale > 30m).
    let ninja = NinjaClient::new(args.state_dir.join("ninja"));
    let book = ninja.load_or_refresh_exchange(&args.league, 1800);
    engine.set_prices(solver_prices_from_book(&book));

    // P1-4: Load warm Live Trade2 Slot Surface when available (matching `pcb advise` & HUD/GPUI!)
    let league_dir = league_state_dir(&args.state_dir, &args.league);
    let report = if let Ok(parsed) = engine.parse_item(&item_text) {
        let (_, meta) = poe2_craft_solver::state_from_parsed(&parsed);
        let surf_path = poe2_merchant::live_surface_path(&league_dir, &parsed.slot_key);
        if let Some(surf) = poe2_merchant::live_surface::load_live_surface(&surf_path) {
            let valuator = poe2_merchant::live_surface::LiveSurfaceValuator::from_surface(surf);
            if valuator.covers_item(&meta) {
                engine
                    .solve_item_with_valuator_and_mdp(&item_text, args.depth, &valuator, args.mdp)
                    .map_err(|e| anyhow::anyhow!("Craft solver failed: {e}"))?
            } else {
                engine
                    .solve_item(&item_text, args.depth, args.mdp)
                    .map_err(|e| anyhow::anyhow!("Craft solver failed: {e}"))?
            }
        } else {
            engine
                .solve_item(&item_text, args.depth, args.mdp)
                .map_err(|e| anyhow::anyhow!("Craft solver failed: {e}"))?
        }
    } else {
        engine
            .solve_item(&item_text, args.depth, args.mdp)
            .map_err(|e| anyhow::anyhow!("Craft solver failed: {e}"))?
    };

    if args.json {
        format_solve_report_json(&report)
    } else {
        Ok(format_solve_report_terminal(&report, &args.league))
    }
}

/// Serialize `SolveReport` to pretty JSON for AI agents and scripts.
pub fn format_solve_report_json(report: &SolveReport) -> Result<String> {
    serde_json::to_string_pretty(report).context("Failed to serialize SolveReport to JSON")
}

/// Format a Divine amount cleanly: Chaos below `0.85d`, Divines at or above `0.85d`.
fn fmt_val(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd > 0.0 { cpd } else { 22.5 };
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

/// Format a signed Divine delta cleanly (`+1.45d`, `+12c`, `-3.5c`, `0c`).
fn fmt_signed(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd > 0.0 { cpd } else { 22.5 };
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

fn slot_status_tag(slot: &VisualModSlot) -> &'static str {
    if slot.empty {
        "OPEN"
    } else if slot.fractured {
        "LOCK"
    } else if slot.veiled {
        "VEIL"
    } else if slot.crafted {
        "CRFT"
    } else if slot.desecrated {
        "DSCR"
    } else if slot.keep {
        "KEEP"
    } else {
        "DEAD"
    }
}

fn format_mod_cell(slot: &VisualModSlot, top: Option<&RankedMove>) -> String {
    let tag = slot_status_tag(slot);
    let tier = if slot.tier.is_empty() {
        String::new()
    } else {
        format!(" {}", slot.tier)
    };
    let marker = match top {
        Some(mv) if poe2_craft_solver::slot_id_matches_target(&mv.target_slot_id, &slot.id) => {
            if mv.target_mode == "unveil" {
                " <- UNVEIL"
            } else if mv.target_mode == "add" {
                " <- CLICK (+FILL)"
            } else {
                " <- CLICK"
            }
        }
        _ => "",
    };
    format!(
        "{}{} [{}] {}{}{}",
        slot.side, slot.slot_num, tag, slot.text, tier, marker
    )
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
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

/// Build a [`LiveCompQueryInput`] from a parsed PoE2 item (projected Q20+Iron defences/DPS unless corrupted).
pub fn live_comp_input_from_parsed(parsed: &ParsedItem, league: &str) -> LiveCompQueryInput {
    poe2_merchant::live_comp_input_from_parsed(parsed, league)
}

/// Run `pcb live-comps` (15-min disk cache + durable `live_comps_ingested.jsonl` auto-ingest).
pub fn run_live_comps(args: &LiveCompsArgs) -> Result<String> {
    let raw = read_item_text(&args.input)?;
    let poe2db_path = resolve_solver_artifact(
        &args.state_dir,
        &args.data_dir,
        &args.league,
        "poe2db_1_0.json",
    );
    let engine = CraftSolverEngine::load_optional(None, poe2db_path.as_deref());
    let parsed = engine
        .parse_item(&raw)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;

    let ninja = NinjaClient::new(args.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&args.league);
    let prices = solver_prices_from_book(&book);

    let league_dir = league_state_dir(&args.state_dir, &args.league);
    if parsed.rarity.eq_ignore_ascii_case("Unique") {
        let session = poe2_win::credential::read_poe_session();
        let res = fetch_unique_high_roll_comps(
            &raw,
            &args.league,
            &league_dir,
            prices.cpd,
            prices.ex_per_div,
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
        out.push_str(&format_live_comps_terminal(&res, prices.cpd));
        return Ok(out);
    }

    let mut query_input = live_comp_input_from_parsed(&parsed, &args.league);
    if parsed.rarity.eq_ignore_ascii_case("Magic") {
        query_input.mods.push("Rarity: Magic".to_string());
    }
    let res = fetch_live_comps(
        &query_input,
        &league_dir,
        prices.cpd,
        prices.ex_per_div,
        args.no_cache,
    )?;

    if args.json {
        return serde_json::to_string_pretty(&res)
            .context("Failed to serialize LiveCompsResult as JSON");
    }
    Ok(format_live_comps_terminal(&res, prices.cpd))
}

/// Format [`LiveCompsResult`] as a crisp deterministic terminal summary.
pub fn format_live_comps_terminal(res: &LiveCompsResult, cpd: f64) -> String {
    let mut out = String::new();
    let cache_tag = if res.from_cache {
        "CACHED 0ms"
    } else {
        "LIVE"
    };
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

/// Execute `legal-moves` and return deterministic Stockfish legal-move listing (JSON or terminal).
pub fn run_legal_moves(args: &LegalMovesArgs) -> Result<String> {
    let item_text = read_item_text(&args.input)?;
    if let Some(reason) = non_craftable_reason(&item_text) {
        bail!("{reason}");
    }

    let gbdt_path = resolve_solver_artifact(
        &args.state_dir,
        &args.data_dir,
        &args.league,
        "eval_trees_1_0.bin",
    );
    let poe2db_path = resolve_solver_artifact(
        &args.state_dir,
        &args.data_dir,
        &args.league,
        "poe2db_1_0.json",
    );

    let mut engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());
    let ninja = NinjaClient::new(args.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&args.league);
    engine.set_prices(solver_prices_from_book(&book));

    let report = engine
        .list_legal_moves(&item_text)
        .map_err(|e| anyhow::anyhow!("legal-moves failed: {e}"))?;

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
    let list_str = if report.sell_as_is_ev_d * cpd >= 2.0 {
        format!("List {}", format_listable_price(report.sell_as_is_ev_d, cpd))
    } else {
        "Vendor (<2c)".to_string()
    };
    let knn_part = match report.knn_median_div {
        Some(med) => format!(" (kNN med {})", fmt_val(med, cpd)),
        None => String::new(),
    };
    let _ = writeln!(
        out,
        "As-Is:  EV {} ({}) | Finishing Cost: {} (1d = {:.1}c) | Comps: {} ({} local){}",
        fmt_val(report.sell_as_is_ev_d, cpd),
        list_str,
        fmt_val(report.finishing_cost.total_div, cpd),
        cpd,
        report.comp_confidence.as_str(),
        report.local_k_comps,
        knn_part,
    );

    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Legal Moves ({}):",
        report.legal_moves.len()
    );
    let _ = writeln!(
        out,
        "  {:<3} {:<34} {:<30} {:>8} {:>8} {:>9}  Outcome",
        "#", "Move", "Omen", "Cost", "1-St EV", "Net"
    );
    let _ = writeln!(
        out,
        "  {:-<3} {:-<34} {:-<30} {:-<8} {:-<8} {:-<9}  {:-<32}",
        "", "", "", "", "", "", ""
    );
    for (idx, mv) in report.legal_moves.iter().enumerate() {
        let _ = writeln!(
            out,
            "  {:<3} {:<34} {:<30} {:>8} {:>8} {:>9}  {}",
            idx + 1,
            truncate_chars(&mv.name, 34),
            truncate_chars(&mv.omen, 30),
            fmt_val(mv.step_cost_d, cpd),
            fmt_val(mv.ev_1step_d, cpd),
            fmt_signed(mv.net_gain_d, cpd),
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

/// Render a crisp terminal readout of a `SolveReport`:
/// - Header + Sell As-Is value
/// - Verdict (`#1 Vendor for Gold (<2c)` OR `#1 <short_name> | Click: <target_mod_text> | EV / Net / Cost`)
/// - 2-column Prefixes | Suffixes mod summary (marking `<- CLICK` on target)
/// - Top ranked alternatives `#1..#6`
/// - Price attribution drivers, warnings, and optional exact MDP `p10/p50/p90` risk summary.
pub fn format_solve_report_terminal(report: &SolveReport, league: &str) -> String {
    let mut out = String::new();
    let cpd = report.chaos_per_div;
    let top = report.ranked_lines.first();

    let _ = writeln!(out, "=== Craft Solve ({league}) ===");
    let _ = writeln!(
        out,
        "Item:   {} | Slot: {} | {}",
        report.item, report.slot_key, report.slots
    );
    let list_buyout = if report.current_value_d * cpd >= 2.0 {
        format!(" (List {})", format_listable_price(report.current_value_d, cpd))
    } else {
        String::new()
    };
    let mut stat_parts = vec![
        format!("Sell As-Is: {}{}", fmt_val(report.current_value_d, cpd), list_buyout),
        format!("q30 Floor: {}", fmt_val(report.current_floor_q30_d, cpd)),
        format!("1d = {:.1}c", cpd),
    ];
    if !is_attack_weapon_slot(report.slot_id) && report.projected_es_greater > 0 {
        stat_parts.push(format!(
            "Proj ES: {} (Perf {})",
            report.projected_es_greater, report.projected_es_perfect
        ));
    }
    if report.total_dps > 0.0 {
        stat_parts.push(format!("DPS: {:.0}", report.total_dps));
    }
    let _ = writeln!(out, "Value:  {}", stat_parts.join(" | "));
    let knn_str = match report.knn_median_div {
        Some(med) => format!(
            "{} ({} local, kNN med {})",
            report.comp_confidence.as_str(),
            report.local_k_comps,
            fmt_val(med, cpd)
        ),
        None => format!(
            "{} ({} local)",
            report.comp_confidence.as_str(),
            report.local_k_comps
        ),
    };
    let _ = writeln!(
        out,
        "Engine: {} | depth={} | {} states | {:.1}ms | Comps: {}",
        report.engine, report.depth, report.states_evaluated, report.elapsed_ms, knn_str
    );

    // Verdict banner
    let _ = writeln!(out);
    if report.vendor_for_gold {
        let val_c = report.current_value_d * if cpd > 0.0 { cpd } else { 22.5 };
        let _ = writeln!(
            out,
            "VERDICT: #1 Vendor for Gold (<2c) | Est. ~{val_c:.1}c (sell to NPC)"
        );
    } else if let Some(mv) = top {
        let click_part = if mv.target_mod_text.is_empty() {
            String::new()
        } else {
            format!(" | Click: {}", mv.target_mod_text)
        };
        let badge_part = if mv.badge.is_empty() {
            String::new()
        } else {
            format!(" [{}]", mv.badge)
        };
        let stop_buyout = if mv.kind == "STOP" && mv.ev_d * cpd >= 2.0 {
            format!(" (List {})", format_listable_price(mv.ev_d, cpd))
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "VERDICT: #1 {}{}{}{} | EV {} | Net {} | Cost {}",
            mv.short_name,
            stop_buyout,
            badge_part,
            click_part,
            fmt_val(mv.ev_d, cpd),
            fmt_signed(mv.gain_d, cpd),
            fmt_val(mv.cost_d, cpd),
        );
        if !mv.next_step_short.is_empty() {
            let _ = writeln!(out, "         Next step: -> {}", mv.next_step_short);
        }
    } else {
        let _ = writeln!(out, "VERDICT: No legal crafting moves found.");
    }

    // 2-column Prefixes | Suffixes mod summary
    let _ = writeln!(out);
    let col_w = 50usize;
    let p_hdr = if top.is_some_and(|m| m.target_slot_id == "RAND_P") {
        "PREFIXES (<- RANDOM PREFIX)"
    } else {
        "PREFIXES"
    };
    let s_hdr = if top.is_some_and(|m| m.target_slot_id == "RAND_S") {
        "SUFFIXES (<- RANDOM SUFFIX)"
    } else {
        "SUFFIXES"
    };
    let _ = writeln!(out, "{:<col_w$} | {}", p_hdr, s_hdr);
    let _ = writeln!(out, "{:-<col_w$}-+-{:-<col_w$}", "", "");

    let rows = report
        .visual_slots
        .prefixes
        .len()
        .max(report.visual_slots.suffixes.len());
    for i in 0..rows {
        let left = report
            .visual_slots
            .prefixes
            .get(i)
            .map(|s| truncate_chars(&format_mod_cell(s, top), col_w))
            .unwrap_or_default();
        let right = report
            .visual_slots
            .suffixes
            .get(i)
            .map(|s| truncate_chars(&format_mod_cell(s, top), col_w))
            .unwrap_or_default();
        let _ = writeln!(out, "{left:<col_w$} | {right}");
    }

    // Top ranked alternatives #1..#6
    if !report.ranked_lines.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Top Ranked Options (#1..#6):");
        let _ = writeln!(
            out,
            "  {:<3} {:<26} {:<10} {:>8} {:>9} {:>8}  Target",
            "#", "Action", "Badge", "EV", "Net", "Cost"
        );
        let _ = writeln!(out, "  {}", "-".repeat(92));
        for (idx, mv) in report.ranked_lines.iter().take(6).enumerate() {
            let rank = format!("#{}", idx + 1);
            let act = truncate_chars(&mv.short_name, 26);
            let badge = truncate_chars(&mv.badge, 10);
            let ev = fmt_val(mv.ev_d, cpd);
            let net = fmt_signed(mv.gain_d, cpd);
            let cost = fmt_val(mv.cost_d, cpd);
            let target = truncate_chars(&mv.target_mod_text, 34);
            let _ = writeln!(
                out,
                "  {rank:<3} {act:<26} {badge:<10} {ev:>8} {net:>9} {cost:>8}  {target}"
            );
        }
    }

    // Leave-one-out price attribution
    if !report.eval_attribution.is_empty() {
        let chips: Vec<String> = report
            .eval_attribution
            .iter()
            .take(5)
            .map(|a| format!("{} ({})", a.label, fmt_signed(a.delta_d, cpd)))
            .collect();
        let _ = writeln!(out);
        let _ = writeln!(out, "Price Drivers: {}", chips.join(", "));
    }

    // Warnings
    if !report.warnings.is_empty() {
        let _ = writeln!(out);
        for w in &report.warnings {
            let _ = writeln!(out, "WARN: {w}");
        }
    }

    // Optional infinite-horizon MDP + 3k risk rollouts
    if let Some(ref mdp) = report.mdp {
        let r = &mdp.rollout;
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "MDP (Infinite-Horizon, {} states, {} iters, {:.1}ms):",
            mdp.states_in_mdp, mdp.policy_iterations, mdp.elapsed_ms
        );
        let _ = writeln!(
            out,
            "  Optimal EV: {} | Floor q30: {} | Exp Spend: {} | Std: {}",
            fmt_val(mdp.optimal_ev_d, cpd),
            fmt_val(mdp.optimal_floor_ev_d, cpd),
            fmt_val(mdp.optimal_exp_spend_d, cpd),
            fmt_val(mdp.optimal_std_d, cpd),
        );
        let _ = writeln!(
            out,
            "  Risk (3k rollouts): p10 {} | p50 {} | p90 {} | Spend p50/p90 {}/{} | Exit p90 {} | >=30d {:.1}%",
            fmt_signed(r.p10_net_d, cpd),
            fmt_signed(r.p50_net_d, cpd),
            fmt_signed(r.p90_net_d, cpd),
            fmt_val(r.p50_spend_d, cpd),
            fmt_val(r.p90_spend_d, cpd),
            fmt_val(r.p90_exit_d, cpd),
            r.pct_hit_30d,
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::{MdpSummary, Poe2Db, RiskRollout, SolverPrices, VisualSlots};

    fn sample_report(vendor: bool, with_mdp: bool) -> SolveReport {
        let p_slots = vec![
            VisualModSlot {
                id: "P0".into(),
                side: "P".into(),
                slot_num: 1,
                empty: false,
                text: "35% Move Speed".into(),
                full_text: "35% increased Movement Speed".into(),
                tier: "T1".into(),
                ilvl: 82,
                val: 35,
                status: "fractured".into(),
                keep: true,
                fractured: true,
                crafted: false,
                desecrated: false,
                veiled: false,
            },
            VisualModSlot {
                id: "P1".into(),
                side: "P".into(),
                slot_num: 2,
                empty: false,
                text: "+48 Max ES".into(),
                full_text: "+48 to maximum Energy Shield".into(),
                tier: "T1".into(),
                ilvl: 60,
                val: 48,
                status: "keep".into(),
                keep: true,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            },
            VisualModSlot {
                id: "P2".into(),
                side: "P".into(),
                slot_num: 3,
                empty: false,
                text: "+18 Max Life".into(),
                full_text: "+18 to maximum Life".into(),
                tier: "T7".into(),
                ilvl: 12,
                val: 18,
                status: "dead".into(),
                keep: false,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            },
        ];
        let s_slots = vec![
            VisualModSlot {
                id: "S0".into(),
                side: "S".into(),
                slot_num: 1,
                empty: false,
                text: "+38% Fire Res".into(),
                full_text: "+38% to Fire Resistance".into(),
                tier: "T2".into(),
                ilvl: 50,
                val: 38,
                status: "keep".into(),
                keep: true,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            },
            VisualModSlot {
                id: "S1".into(),
                side: "S".into(),
                slot_num: 2,
                empty: true,
                text: "Open Slot".into(),
                full_text: String::new(),
                tier: String::new(),
                ilvl: 0,
                val: 0,
                status: "open".into(),
                keep: false,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            },
            VisualModSlot {
                id: "S2".into(),
                side: "S".into(),
                slot_num: 3,
                empty: true,
                text: "Open Slot".into(),
                full_text: String::new(),
                tier: String::new(),
                ilvl: 0,
                val: 0,
                status: "open".into(),
                keep: false,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            },
        ];

        let ranked_lines = if vendor {
            vec![RankedMove {
                action: "STOP".into(),
                kind: "STOP".into(),
                short_name: "Vendor for Gold".into(),
                badge: "< 2c".into(),
                cost_d: 0.0,
                ev_d: 0.05,
                floor_ev_d: Some(0.03),
                gain_d: 0.0,
                exp_total_spend_d: Some(0.0),
                std_d: Some(0.0),
                target_slot_id: String::new(),
                target_mod_text: "Worth ~1.1c — sell to NPC for Gold".into(),
                target_mode: "vendor".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }]
        } else {
            vec![
                RankedMove {
                    action: "Incurable Hide (P3)".into(),
                    kind: "HIDE_35".into(),
                    short_name: "Incurable Hide".into(),
                    badge: "VEIL".into(),
                    cost_d: 0.35,
                    ev_d: 18.40,
                    floor_ev_d: Some(14.10),
                    gain_d: 5.20,
                    exp_total_spend_d: Some(1.80),
                    std_d: Some(4.10),
                    target_slot_id: "P2".into(),
                    target_mod_text: "+18 Max Life (T7)".into(),
                    target_mode: "remove".into(),
                    next_step_short: "Unveil".into(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
                RankedMove {
                    action: "STOP".into(),
                    kind: "STOP".into(),
                    short_name: "Sell As-Is".into(),
                    badge: "DONE".into(),
                    cost_d: 0.0,
                    ev_d: 13.20,
                    floor_ev_d: Some(10.50),
                    gain_d: 0.0,
                    exp_total_spend_d: Some(0.0),
                    std_d: Some(0.0),
                    target_slot_id: String::new(),
                    target_mod_text: "Ready to list".into(),
                    target_mode: "none".into(),
                    next_step_short: String::new(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
            ]
        };

        SolveReport {
            engine: "Rust Expectimax + GBDT".into(),
            item: "Ghoul Road (Sekhema Sandals i82 | Q20% | S=2)".into(),
            item_name: "Ghoul Road".into(),
            base_type: "Sekhema Sandals".into(),
            item_class: "Boots".into(),
            rarity: "Rare".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: 0,
            ilvl: 82,
            quality: 20,
            sockets: 2,
            corrupted: false,
            lock_reason: None,
            slots: "P=3/3 (open=0) | S=1/3 (open=2)".into(),
            visual_slots: VisualSlots {
                prefixes: p_slots,
                suffixes: s_slots,
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 22.5,
            vendor_for_gold: vendor,
            projected_es_greater: 265,
            projected_es_perfect: 290,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: if vendor { 0.05 } else { 13.20 },
            current_floor_q30_d: if vendor { 0.03 } else { 10.50 },
            current_median_q50_d: if vendor { 0.05 } else { 13.20 },
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 14,
            knn_median_div: Some(12.50),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 412,
            elapsed_ms: 8.4,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines,
            mdp: if with_mdp {
                Some(MdpSummary {
                    engine: "Rust MDP".into(),
                    current_value_d: 13.20,
                    current_floor_q30_d: 10.50,
                    optimal_ev_d: 19.10,
                    optimal_floor_ev_d: 15.00,
                    optimal_exp_spend_d: 2.15,
                    optimal_std_d: 5.40,
                    states_in_mdp: 380,
                    policy_iterations: 4,
                    elapsed_ms: 14.2,
                    rollout: RiskRollout {
                        p10_net_d: 11.20,
                        p50_net_d: 18.60,
                        p90_net_d: 31.40,
                        p50_spend_d: 1.90,
                        p90_spend_d: 4.50,
                        p90_exit_d: 34.00,
                        pct_hit_30d: 18.5,
                    },
                    pareto_frontier: Vec::new(),
                    ranked_lines: Vec::new(),
                })
            } else {
                None
            },
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        }
    }

    #[test]
    fn terminal_format_marks_click_target_and_mdp_risk() {
        let rep = sample_report(false, true);
        let text = format_solve_report_terminal(&rep, "Conquerors of Wraeclast");
        assert!(text.contains("VERDICT: #1 Incurable Hide [VEIL] | Click: +18 Max Life (T7)"));
        assert!(text.contains("P3 [DEAD] +18 Max Life T7 <- CLICK"));
        assert!(text.contains("PREFIXES"));
        assert!(text.contains("SUFFIXES"));
        assert!(text.contains("Risk (3k rollouts): p10 +11.20d | p50 +18.60d | p90 +31.40d"));
    }

    #[test]
    fn terminal_format_shows_vendor_for_gold_verdict() {
        let rep = sample_report(true, false);
        let text = format_solve_report_terminal(&rep, "Conquerors of Wraeclast");
        assert!(text.contains("#1 Vendor for Gold (<2c)"));
    }

    #[test]
    fn json_format_roundtrips_solve_report() {
        let rep = sample_report(false, true);
        let raw = format_solve_report_json(&rep).expect("serialize SolveReport");
        let parsed: SolveReport = serde_json::from_str(&raw).expect("deserialize SolveReport");
        assert_eq!(parsed.slot_key, "Boots (INT)");
        assert_eq!(parsed.ranked_lines.len(), 2);
        assert!(parsed.mdp.is_some());
    }

    #[test]
    fn solver_prices_from_book_uses_live_lookup_and_clean_fallback() {
        let empty = PriceBook::new("Standard");
        let empty_pr = solver_prices_from_book(&empty);
        assert!((empty_pr.cpd - 22.5).abs() < 1e-9);
        assert_eq!(empty_pr.price_chaos("Omen of Whittling"), None);
        assert_eq!(empty_pr.live_count(), 0);

        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.chaos_per_div = 35.0;
        book.ex_per_div = 350.0;
        let mk = |chaos: f64, divine: f64| poe2_core::market::Price {
            divine,
            exalted: divine * 350.0,
            chaos,
            listings: None,
            category: "Currency".to_string(),
            ..Default::default()
        };
        book.by_name
            .insert("Omen of Whittling".into(), mk(88.0, 88.0 / 35.0));
        book.by_name
            .insert("Omen of Light".into(), mk(0.0, 6.0)); // divine fallback -> 210c
        book.by_name
            .insert("Preserved Rib".into(), mk(3.25, 3.25 / 35.0));
        book.by_name
            .insert("Sanguar Oil".into(), mk(2.5, 2.5 / 35.0));

        let pr = solver_prices_from_book(&book);
        assert!((pr.cpd - 35.0).abs() < 1e-9);
        assert!((pr.ex_per_div - 350.0).abs() < 1e-9);
        assert!((pr.price_chaos("Omen of Whittling").unwrap() - 88.0).abs() < 1e-9);
        assert!((pr.price_chaos("Omen of Light").unwrap() - 210.0).abs() < 1e-9);
        assert!((pr.price_chaos("Preserved Rib").unwrap() - 3.25).abs() < 1e-9);
        assert!((pr.price_chaos("Sanguar Oil").unwrap() - 2.5).abs() < 1e-9);
        assert_eq!(pr.price_chaos("Essence of Horror"), None);
        assert_eq!(pr.live_count(), 4);
    }

    #[test]
    fn engine_solves_sample_clipboard_item_without_disk_artifacts() {
        let item_txt = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Sekhema Sandals
--------
Energy Shield: 195 (augmented)
--------
Item Level: 82
--------
35% increased Movement Speed
+48 to maximum Energy Shield
+35% to Fire Resistance";
        let mut engine = CraftSolverEngine::from_parts(None, Poe2Db::empty(), SolverPrices::default());
        let rep = engine.solve_item(item_txt, 2, false).expect("solve item");
        let json = format_solve_report_json(&rep).expect("json");
        assert!(json.contains("\"slot_key\": \"Boots (INT)\""));
        let term = format_solve_report_terminal(&rep, "Conquerors of Wraeclast");
        assert!(term.contains("Sekhema Sandals"));
        assert!(term.contains("PREFIXES"));
    }

    #[test]
    fn format_mod_cell_highlights_both_rows_on_2x_forgemark_and_unveil_mode() {
        let rep = sample_report(false, false);
        let mut mv = rep.ranked_lines[0].clone();
        mv.target_slot_id = "P1+P2".into();
        mv.target_mode = "remove".into();
        let c0 = format_mod_cell(&rep.visual_slots.prefixes[0], Some(&mv));
        let c1 = format_mod_cell(&rep.visual_slots.prefixes[1], Some(&mv));
        let c2 = format_mod_cell(&rep.visual_slots.prefixes[2], Some(&mv));
        assert!(!c0.contains("<- CLICK"));
        assert!(c1.contains("<- CLICK"), "P2 (id=P1) must highlight: {c1}");
        assert!(c2.contains("<- CLICK"), "P3 (id=P2) must highlight: {c2}");

        mv.target_mode = "unveil".into();
        let u1 = format_mod_cell(&rep.visual_slots.prefixes[1], Some(&mv));
        assert!(u1.contains("<- UNVEIL"), "unveil mode must render <- UNVEIL: {u1}");
    }

    #[test]
    fn live_comps_terminal_prints_reliability_and_price_range() {
        let res = LiveCompsResult {
            schema_version: poe2_merchant::LIVE_COMPS_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Spear".into(),
            query_hash: "0123456789abcdef".into(),
            search_id: "abc".into(),
            trade_url: "https://www.pathofexile.com/trade2/search/poe2/Conquerors%20of%20Wraeclast/abc".into(),
            fetched_at_utc: "2026-12-26T00:00:00Z".into(),
            fetched_at_epoch_s: 1_798_243_200,
            from_cache: false,
            stale: false,
            elapsed_ms: 210.0,
            total_matches: 18,
            comp_count: 10,
            floor_div: Some(4.0),
            q25_div: Some(5.0),
            median_div: Some(7.0),
            q75_div: Some(9.0),
            median_age_hours: Some(12.0),
            reliability: poe2_merchant::PriceReliability::High,
            ingested_new: 4,
            filter_summary: vec!["weapon.spear".into()],
            listings: Vec::new(),
        };
        let txt = format_live_comps_terminal(&res, 25.0);
        assert!(txt.contains("Reliability: High"), "got:\n{txt}");
        assert!(txt.contains("Range 5.00d–9.00d"), "got:\n{txt}");
    }
}
