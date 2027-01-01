//! `pcb advise`: V3 Concrete-Outcome Crafting Advisor powered by
//! `poe2_merchant::craft_advisor::advise_item_v3` (Unified Live Trade2 + `poe2price -m` pricer +
//! curated PoE2 1.0 legal move synthesis + batch concrete-outcome valuation).

use crate::item_cmd::{
    ItemInputSource, fmt_signed, fmt_val, format_price_block, load_poe2db_required,
    read_item_text, read_trade2_json_item_text, solver_prices_from_book, truncate_chars,
};
use anyhow::{Context, Result};
use chrono::Utc;
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{buyout_note_to_div, format_buyout_compact, parse_buyout_note};
use poe2_merchant::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftAdvisorReport, CraftAdvisorRequest, CraftHistoryAlt,
    CraftHistoryRecord, DEFAULT_MIN_CONFIDENCE, V3PriceSource, advise_item_v3,
    append_history_record, craft_history_path, hash_item_text, non_craftable_reason,
};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Arguments for `pcb advise`.
#[derive(Args, Debug, Clone)]
pub struct AdviseArgs {
    /// Read raw PoE2 item text (`Ctrl+C` / `Ctrl+Alt+C`) from a file.
    #[arg(long, conflicts_with_all = ["trade2_json", "stdin", "clipboard"])]
    pub file: Option<PathBuf>,
    /// Read a GGG Trade2 fetch JSON (`{ "item": ..., "listing": ... }`, `{ "result": [...] }`, or raw `item`) from a file (or `-` for stdin).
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
    /// Offline ML-only mode (`allow_live_comps: false`, skips live Trade2 comp fetches).
    #[arg(long)]
    pub no_live: bool,
    /// Bypass ephemeral disk caches (`poe2price_cache.json` and `live_comps_cache.json`).
    #[arg(long)]
    pub no_cache: bool,
    /// Skip appending this solve to `craft_history.jsonl`.
    #[arg(long)]
    pub no_log: bool,
    /// Minimum net crafting profit in Divines; crafts below this promote `Sell As-Is` to #1 (default: 0.0).
    #[arg(long = "min-net", value_name = "DIV", default_value_t = 0.0)]
    pub min_net: f64,
    /// Minimum calibrated confidence score (0..=100) required before returning craft advice;
    /// items below this fail explicitly (`LOW_CONF`) and trigger auto-resolution (0 disables gating).
    #[arg(
        long = "min-confidence",
        value_name = "0..100",
        default_value_t = DEFAULT_MIN_CONFIDENCE,
        value_parser = clap::value_parser!(u8).range(..=100)
    )]
    pub min_confidence: u8,
    /// Emit structured `CraftAdvisorReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Execute `pcb advise` from CLI arguments.
pub fn run_advise(
    args: &AdviseArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let item_text = if let Some(ref json_path) = args.trade2_json {
        read_trade2_json_item_text(json_path)?
    } else {
        let input = if let Some(ref path) = args.file {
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
    run_advise_item_text(&item_text, args, league, state_dir, data_dir)
}

/// Execute V3 `pcb advise` directly on an in-memory PoE2 item text string (also used by `pcb mcp`).
pub fn run_advise_item_text(
    item_text: &str,
    args: &AdviseArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    if let Some(reason) = non_craftable_reason(item_text) {
        anyhow::bail!("{reason}");
    }

    let pdb = load_poe2db_required(state_dir, data_dir, league)?;
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = if args.no_live {
        ninja.load_cached_book(league)
    } else {
        ninja.load_or_refresh_exchange(league, 1800)
    };
    let prices = solver_prices_from_book(&book);
    let cpd = prices.effective_cpd();
    let epd = prices.effective_epd();
    let league_dir = league_state_dir(state_dir, league);
    let session = if args.no_live {
        None
    } else {
        poe2_win::credential::read_poe_session()
    };

    let req = CraftAdvisorRequest {
        item_text,
        league,
        league_dir: &league_dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: !args.no_live,
        no_cache: args.no_cache,
        min_craft_net_div: args.min_net.max(0.0),
        min_confidence: args.min_confidence,
        allow_auto_resolve_queue: !args.no_log,
        poesessid: session.as_deref(),
        bin_override: None,
    };

    let report = advise_item_v3(&req)?;

    if !args.no_log {
        let hist_path = craft_history_path(&league_dir);
        let rec = build_history_record(&report, item_text, league, cpd, epd);
        let _ = append_history_record(&hist_path, &rec);
    }

    if args.json {
        return serde_json::to_string_pretty(&report)
            .context("Failed to serialize CraftAdvisorReport to JSON");
    }

    Ok(format_advise_report_terminal(&report, league, cpd))
}

fn build_history_record(
    report: &CraftAdvisorReport,
    item_text: &str,
    league: &str,
    cpd: f64,
    epd: f64,
) -> CraftHistoryRecord {
    let buyout = parse_buyout_note(item_text);
    let listed_ask_div = buyout
        .as_ref()
        .and_then(|(amt, cur)| buyout_note_to_div(*amt, cur, cpd, epd))
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| (d * 10_000.0).round() * 0.0001);
    let listed_ask_label = buyout.as_ref().zip(listed_ask_div).map(|((amt, cur), d)| {
        format_buyout_compact(*amt, cur, d)
    });

    let click_target = match (
        report.verdict.target_slot.trim(),
        report.verdict.target_mod.trim(),
    ) {
        ("", "") => String::new(),
        (s, "") => s.to_string(),
        ("", m) => m.to_string(),
        (s, m) => format!("{s}: {m}"),
    };
    let alts: Vec<CraftHistoryAlt> = report
        .alternatives
        .iter()
        .take(6)
        .map(|a| CraftHistoryAlt {
            action: a.action_label.clone(),
            short_action: a.short_name.clone(),
            ev_div: a.ev_div,
            net_div: a.net_div,
            cost_div: a.cost_div,
            p_hit: a.hit_prob,
            badge: a.badge.clone(),
        })
        .collect();
    let (live_comps_count, live_comps_median_div) = report
        .pricing
        .live_comps
        .as_ref()
        .map(|lc| (lc.comp_count, lc.median_div))
        .unwrap_or((0, None));
    let has_horror = item_text
        .to_ascii_lowercase()
        .contains("effect of socketed augment");

    CraftHistoryRecord {
        schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
        timestamp_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        league: league.to_string(),
        hash: hash_item_text(item_text),
        item_name: report.item_name.clone(),
        base_type: report.base_type.clone(),
        slot_key: report.slot_key.clone(),
        ilvl: report.ilvl,
        rarity: report.rarity.clone(),
        sell_div: report.pricing.fair_div,
        top_action: report.verdict.action_label.clone(),
        top_short_action: report.verdict.short_name.clone(),
        top_badge: report.verdict.badge.clone(),
        top_ev_div: report.verdict.ev_div,
        top_net_div: report.verdict.net_div,
        top_cost_div: report.verdict.cost_div,
        click_target,
        vendor_for_gold: report.pricing.source == V3PriceSource::Vendor
            || report.verdict.badge.eq_ignore_ascii_case("VENDOR"),
        source: "pcb_advise".to_string(),
        engine: "V3Advisor".to_string(),
        depth: report.depth.max(1),
        elapsed_ms: report.elapsed_ms as f64,
        surface_age_secs: None,
        surface_listings: 0,
        observed_es: (report.observed_es > 0).then_some(report.observed_es as f64),
        projected_es: (report.projected_es > 0).then_some(report.projected_es as f64),
        projected_es_with_horror: None,
        sockets: report.sockets,
        n_prefixes: report.prefixes,
        n_suffixes: report.suffixes,
        is_fractured: report.is_fractured,
        is_desecrated: report.is_desecrated,
        has_horror,
        is_corrupted: report.is_corrupted,
        plan_steps: report.verdict.plan_steps.clone(),
        alternatives: alts,
        live_comps_count,
        live_comps_median_div,
        warnings: report.warnings.clone(),
        listed_ask_div,
        listed_ask_label,
        raw_text: item_text.to_string(),
    }
}

/// Render a clean human-readable V3 [`CraftAdvisorReport`] to terminal text.
pub fn format_advise_report_terminal(
    report: &CraftAdvisorReport,
    league: &str,
    cpd: f64,
) -> String {
    let mut out = String::new();
    let title = if report.item_name.is_empty() || report.item_name == report.base_type {
        report.base_type.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };

    let _ = writeln!(
        out,
        "=== V3 Craft Advisor ({league}) [{}ms] ===",
        report.elapsed_ms
    );
    let _ = writeln!(
        out,
        "Item:   {} | {} | {} | i{} Q{}% {}S | P={}/{} S={}/{}",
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

    let mut flags: Vec<&str> = Vec::new();
    if report.is_crafted {
        flags.push("Crafted");
    }
    if report.is_fractured {
        flags.push("Fractured");
    }
    if report.is_desecrated {
        flags.push("Desecrated");
    }
    if report.is_corrupted {
        flags.push("Corrupted");
    }
    let flags_s = if flags.is_empty() {
        "Clean".to_string()
    } else {
        flags.join(", ")
    };

    let es_s = if report.projected_es > 0 || report.observed_es > 0 {
        if !report.is_corrupted && report.projected_es > report.observed_es && report.observed_es > 0
        {
            format!(
                " | ES {} -> {} (Q20 + Greater Iron)",
                report.observed_es, report.projected_es
            )
        } else if report.projected_es > 0 {
            format!(" | ES {}", report.projected_es)
        } else {
            format!(" | ES {}", report.observed_es)
        }
    } else {
        String::new()
    };
    let _ = writeln!(out, "Flags:  {flags_s}{es_s}");
    let _ = writeln!(out);

    // Unified Price section
    out.push_str(&format_price_block(&report.pricing, cpd));
    if report.confidence_gated {
        let queue_note = if report.auto_resolve_queued {
            " | Auto-resolve queued"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "  CONFIDENCE GATE: {}% (BLOCKED{queue_note}) — {}",
            report.confidence_score,
            report
                .confidence_error
                .as_deref()
                .unwrap_or("below minimum confidence threshold"),
        );
    }
    let _ = writeln!(out);

    // Verdict section (#1 move + transparent_summary + concrete outcomes)
    let v = &report.verdict;
    let target_bit = match (v.target_slot.trim(), v.target_mod.trim()) {
        ("", "") => String::new(),
        (s, "") => format!(" | Target: {s}"),
        ("", m) => format!(" | Target: {m}"),
        (s, m) => format!(" | Target: {s} ({m})"),
    };
    let _ = writeln!(
        out,
        "VERDICT: #1 {} [{}]{} | Cost {} | EV {} | Net {}",
        v.short_name,
        v.badge,
        target_bit,
        fmt_val(v.cost_div, cpd),
        fmt_val(v.ev_div, cpd),
        fmt_signed(v.net_div, cpd),
    );
    if !v.transparent_summary.trim().is_empty() {
        let _ = writeln!(out, "  Summary: {}", v.transparent_summary);
    }
    if !v.plan_steps.is_empty() {
        let _ = writeln!(out, "  Steps:   {}", v.plan_steps.join(" -> "));
    }
    if !v.outcomes.is_empty() {
        let _ = writeln!(out, "  OUTCOMES:");
        for o in &v.outcomes {
            let hit_tag = if o.is_hit { "HIT " } else { "MISS" };
            let _ = writeln!(
                out,
                "    {:>5.1}% [{hit_tag}] {:<36} -> {}",
                o.prob * 100.0,
                truncate_chars(&o.label, 36),
                fmt_val(o.value_div, cpd),
            );
        }
    }

    // Alternatives #2..#6
    if report.alternatives.len() > 1 {
        let _ = writeln!(out);
        let _ = writeln!(out, "Alternatives (#2..#6):");
        let _ = writeln!(
            out,
            "  {:<3} {:<24} {:<8} {:>8} {:>8} {:>9}  Summary",
            "#", "Move", "Badge", "Cost", "EV", "Net"
        );
        let _ = writeln!(out, "  {}", "-".repeat(94));
        for (idx, alt) in report.alternatives.iter().enumerate().skip(1).take(5) {
            let _ = writeln!(
                out,
                "  #{:<2} {:<24} {:<8} {:>8} {:>8} {:>9}  {}",
                idx + 1,
                truncate_chars(&alt.short_name, 24),
                truncate_chars(&alt.badge, 8),
                fmt_val(alt.cost_div, cpd),
                fmt_val(alt.ev_div, cpd),
                fmt_signed(alt.net_div, cpd),
                truncate_chars(&alt.transparent_summary, 42),
            );
        }
    }

    if !report.warnings.is_empty() {
        let _ = writeln!(out);
        for w in &report.warnings {
            let _ = writeln!(out, "WARN: {w}");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::{
        AdvisorMove, LiveCompListing, LiveCompsResult, OutcomeDetail, Poe2PriceEstimate,
        PriceReliability, V3PriceVerdict,
    };

    #[test]
    fn format_advise_report_renders_unified_price_verdict_outcomes_and_alternatives() {
        let report = CraftAdvisorReport {
            item_name: "Phoenix Clutches".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 0,
            sockets: 2,
            prefixes: 2,
            suffixes: 3,
            max_prefixes: 3,
            max_suffixes: 3,
            is_crafted: false,
            is_fractured: false,
            is_desecrated: false,
            is_corrupted: false,
            observed_es: 170,
            projected_es: 336,
            pricing: V3PriceVerdict {
                fair_div: 6.5,
                fast_div: 5.5,
                as_is_ml_div: 4.0,
                projected_ml_div: Some(6.8),
                ml_estimate: Some(Poe2PriceEstimate {
                    price_div: 6.6,
                    low_div: 5.0,
                    high_div: 8.5,
                    confidence: 78,
                    ..Default::default()
                }),
                live_comps: Some(LiveCompsResult {
                    comp_count: 5,
                    total_matches: 12,
                    floor_div: Some(5.2),
                    q25_div: Some(6.0),
                    median_div: Some(7.2),
                    reliability: PriceReliability::High,
                    trade_url: "https://www.pathofexile.com/trade2/search/poe2/Test/xyz".into(),
                    listings: vec![LiveCompListing {
                        id: "l1".into(),
                        name: "Storm Hold".into(),
                        base_type: "Sirenscale Gloves".into(),
                        ilvl: 82,
                        price_amount: 5.2,
                        price_currency: "divine".into(),
                        price_div: 5.2,
                        price_label: "5.2d".into(),
                        indexed_utc: "2026-12-26T18:00:00Z".into(),
                        key_stats: "340 ES".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                source: V3PriceSource::LiveCompsAndMl,
                reliability: PriceReliability::High,
                observed_es: Some(170),
                projected_es: Some(336),
                unfinished_finish_note: Some(
                    "Unfinished Q0 2S (170 -> 336 ES after Q20 + Iron): proj 6.80d".into(),
                ),
                elapsed_ms: 95,
                ..Default::default()
            },
            verdict: AdvisorMove {
                move_id: "essence_horror".into(),
                short_name: "Essence of Horror".into(),
                action_label: "Apply Essence of Horror (100% targets Suffix)".into(),
                badge: "CRAFT".into(),
                target_slot: "S1..S3".into(),
                target_mod: "Random unfractured Suffix".into(),
                cost_div: 0.45,
                ev_div: 11.2,
                net_div: 4.25,
                hit_prob: 0.85,
                expected_downside_div: 0.0,
                transparent_summary: "100% hits Suffix (0% Prefix risk) -> ~11.20d finished".into(),
                outcomes: vec![
                    OutcomeDetail {
                        label: "Horror + 2x Greater Iron (410 ES)".into(),
                        prob: 0.85,
                        value_div: 12.2,
                        is_hit: true,
                        synthesized_text: None,
                        continuation_confidence: None,
                    },
                    OutcomeDetail {
                        label: "Removes best resist suffix".into(),
                        prob: 0.15,
                        value_div: 5.5,
                        is_hit: false,
                        synthesized_text: None,
                        continuation_confidence: None,
                    },
                ],
                plan_steps: vec!["Apply Essence of Horror".into(), "Q20 + 2x Greater Iron".into()],
                top_mod_odds: Vec::new(),
                ..Default::default()
            },
            alternatives: vec![
                AdvisorMove {
                    move_id: "essence_horror".into(),
                    short_name: "Essence of Horror".into(),
                    badge: "CRAFT".into(),
                    cost_div: 0.45,
                    ev_div: 11.2,
                    net_div: 4.25,
                    transparent_summary: "100% hits Suffix -> ~11.20d".into(),
                    ..Default::default()
                },
                AdvisorMove {
                    move_id: "stop".into(),
                    short_name: "Sell As-Is".into(),
                    badge: "STOP".into(),
                    cost_div: 0.0,
                    ev_div: 6.5,
                    net_div: 0.0,
                    transparent_summary: "List 6.5d as-is".into(),
                    ..Default::default()
                },
            ],
            warnings: vec!["Check explicit %ES <= 100% before Hide.".into()],
            elapsed_ms: 140,
            depth: 2,
            search_depth_reached: 2,
            policy_states_explored: 1,
            confidence_score: 89,
            confidence_gated: false,
            confidence_error: None,
            auto_resolve_queued: false,
        };

        let out = format_advise_report_terminal(&report, "Conquerors of Wraeclast", 25.0);
        assert!(out.contains("Phoenix Clutches (Sirenscale Gloves)"), "out={out}");
        assert!(out.contains("ES 170 -> 336 (Q20 + Greater Iron)"), "out={out}");
        assert!(out.contains("UNIFIED PRICE: Fair 6.50d"), "out={out}");
        assert!(out.contains("Live Trade2 + ML"), "out={out}");
        assert!(out.contains("Storm Hold"), "out={out}");
        assert!(out.contains("VERDICT: #1 Essence of Horror [CRAFT]"), "out={out}");
        assert!(out.contains("OUTCOMES:"), "out={out}");
        assert!(out.contains("85.0% [HIT ]"), "out={out}");
        assert!(out.contains("Alternatives (#2..#6):"), "out={out}");
        assert!(out.contains("#2  Sell As-Is"), "out={out}");
        assert!(out.contains("WARN: Check explicit %ES"), "out={out}");
    }
}
