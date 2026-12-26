//! `pcb advise` & `pcb warm-surface`: Fast (`< 150ms` cached) multi-step crafting advisor
//! powered by Depth-3/4 Rust Expectimax + Live Trade2 Slot Surface (`live_surface_<slot>.json`).

use crate::craft_solve::{
    ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book,
};
use anyhow::{Context, Result};
use chrono::Utc;
use clap::Args;
use poe2_core::market::{NinjaClient, trade2_entry_to_item_text};
use poe2_core::state::league_state_dir;
use poe2_craft_solver::state::{FAM_HORROR, FLG_CRAFTED, FLG_FRAC, SLOT_BOOTS, mod_flags, mod_side, pack_mod};
use poe2_craft_solver::{
    CraftSolverEngine, DEFAULT_SOLVE_DEPTH, ParsedItem, Poe2Db, RankedMove, SolveReport,
    is_attack_weapon_slot, projected_defences, projected_es, state_from_parsed,
};
use poe2_merchant::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftHistoryAlt, CraftHistoryRecord,
    LIVE_SURFACE_STALE_WARN_SECS, LIVE_SURFACE_TTL_SECS, LiveSurfaceValuator, OutcomeBranch,
    PriceReliability, StratumSummary, SurfaceCompMatch, append_history_record,
    compute_price_reliability, craft_history_path, format_listable_price, hash_item_text,
    is_craftable_clipboard_item, is_live_surface_supported, live_surface_path,
    load_fresh_live_surface, load_live_surface, non_craftable_reason,
    summarize_move_outcomes_for_slot, warm_slot_surface_with_cookie,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Arguments for `pcb warm-surface`.
#[derive(Args, Debug, Clone)]
pub struct WarmSurfaceArgs {
    /// Canonical PoE2 slot key to warm (default: `"Boots (INT)"`).
    #[arg(long, default_value = "Boots (INT)")]
    pub slot: String,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Force fresh Trade2 fetch even if disk cache is within the 30-min TTL.
    #[arg(long)]
    pub force: bool,
    /// Emit structured JSON summary to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `pcb advise`.
#[derive(Args, Debug, Clone)]
pub struct AdviseArgs {
    /// Read raw PoE2 item text (`Ctrl+C` / `Ctrl+Alt+C`) from a file.
    #[arg(long, conflicts_with_all = ["trade2_json", "stdin", "clipboard"])]
    pub file: Option<PathBuf>,
    /// Read a GGG Trade2 fetch JSON (`{ "item": ..., "listing": ... }`, `{ "result": [...] }`, or raw `item`) from a file (or `-` for stdin) and convert via the canonical Rust serializer.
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
    /// Expectimax search depth (default: 3, auto-bumping to 4 on full 3P/3S Rare items).
    #[arg(long, default_value_t = DEFAULT_SOLVE_DEPTH)]
    pub depth: u8,
    /// Force-refresh the Live Trade2 Slot Surface before solving.
    #[arg(long)]
    pub warm: bool,
    /// Skip Live Trade2 surface auto-warming if cache is missing (use stale cache or GBDT).
    #[arg(long)]
    pub no_warm: bool,
    /// Skip appending this solve to `craft_history.jsonl` (ideal for automated benchmarks/replays).
    #[arg(long)]
    pub no_log: bool,
    /// Minimum net crafting profit in Divines; crafts below this promote `Sell As-Is` to #1 (default: 0.0 = Off).
    #[arg(long = "min-net", value_name = "DIV", default_value_t = 0.0)]
    pub min_net: f64,
    /// Emit structured `AdviseReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdviseAlternative {
    pub rank: usize,
    pub move_id: String,
    pub short_name: String,
    pub action: String,
    pub badge: String,
    pub target_mod: String,
    pub cost_d: f64,
    pub ev_d: f64,
    pub net_d: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdviseFlags {
    pub crafted: bool,
    pub fractured: bool,
    pub desecrated: bool,
    pub corrupted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdviseReport {
    pub league: String,
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub rarity: String,
    pub ilvl: u8,
    pub quality: u8,
    pub sockets: u8,
    pub prefixes: u8,
    pub suffixes: u8,
    #[serde(default)]
    pub max_prefixes: u8,
    #[serde(default)]
    pub max_suffixes: u8,
    pub flags: AdviseFlags,
    pub observed_es: i32,
    pub projected_es: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_dps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projected_es_with_horror: Option<i32>,
    pub chaos_per_div: f64,
    pub warnings: Vec<String>,
    pub verdict_kind: String,
    pub verdict_move_id: String,
    pub verdict_move: String,
    pub verdict_action: String,
    pub verdict_badge: String,
    pub target_slot: String,
    pub target_mod: String,
    pub plan_steps: Vec<String>,
    pub cost_d: f64,
    pub ev_d: f64,
    pub net_d: f64,
    pub sell_as_is_d: f64,
    pub list_fair_div: f64,
    pub list_fast_div: f64,
    pub hit_summary: String,
    pub miss_summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unveil_picks: Vec<poe2_craft_solver::UnveilPickTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unveil_pick_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_net_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_net_skipped: Option<poe2_craft_solver::MinCraftNetSkipped>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub divine_tip: Option<String>,
    #[serde(default)]
    pub branches: Vec<OutcomeBranch>,
    pub live_comps: Vec<SurfaceCompMatch>,
    #[serde(default)]
    pub comp_reliability: PriceReliability,
    pub alternatives: Vec<AdviseAlternative>,
    pub engine: String,
    pub surface_used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface_age_secs: Option<u64>,
    pub states_evaluated: usize,
    pub elapsed_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WarmSurfaceReport {
    pub league: String,
    pub slot_key: String,
    pub fetched_at_utc: String,
    pub complete: bool,
    pub missing_tags_count: usize,
    pub total_listings: usize,
    pub clean_base_floor_div: f64,
    pub horror_discount_ratio: f64,
    pub strata: Vec<StratumSummary>,
    pub path: String,
    pub elapsed_ms: f64,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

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

/// Map a solver [`RankedMove`] into a canonical machine-readable move slug.
pub fn canonical_move_id(mv: &RankedMove) -> String {
    let k = mv.kind.to_ascii_uppercase();
    let act_low = mv.action.to_ascii_lowercase();
    let tgt_low = mv.target_mod_text.to_ascii_lowercase();
    match k.as_str() {
        "STOP" => "sell_as_is".into(),
        "ESSENCE_RARE" | "HORROR" => {
            if act_low.contains("horror") {
                "essence_horror".into()
            } else if act_low.contains("hysteria") {
                "essence_hysteria".into()
            } else {
                let clean: String = mv
                    .short_name
                    .to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                format!("essence_{}", clean.trim_matches('_'))
            }
        }
        "HIDE_1" | "HIDE_35" | "HIDE_50" => {
            if tgt_low.contains("mana") {
                "incurable_hide_prefix_mana".into()
            } else if tgt_low.contains("move speed") || tgt_low.contains("movement speed") {
                "incurable_hide_prefix_ms".into()
            } else if tgt_low.contains("stun") {
                "incurable_hide_prefix_hybrid".into()
            } else if tgt_low.contains("es") || tgt_low.contains("energy shield") {
                "incurable_hide_prefix_es".into()
            } else {
                "incurable_hide".into()
            }
        }
        "HIDE_S_1" | "HIDE_S_35" | "HIDE_S_50" => "incurable_hide_suffix".into(),
        "HIDE_2X_P" => "forgemark_2x_prefix".into(),
        "HIDE_2X_S" => "forgemark_2x_suffix".into(),
        "ESSENCE_DESEC_CYCLE_P" => "essence_desec_cycle_prefix".into(),
        "ESSENCE_DESEC_CYCLE_S" => "essence_desec_cycle_suffix".into(),
        "ELDRA" => "bloodvial_eldra".into(),
        "RIB_P" => {
            if act_low.contains("sinistral") {
                "sinistral_necro_rib".into()
            } else {
                "preserved_rib".into()
            }
        }
        "RIB_S" => {
            if act_low.contains("dextral") {
                "dextral_necro_rib".into()
            } else {
                "preserved_rib_suffix".into()
            }
        }
        "ANCIENT_RIB_P" => {
            if act_low.contains("sinistral") {
                "sinistral_necro_ancient_rib".into()
            } else {
                "ancient_rib".into()
            }
        }
        "ANCIENT_RIB_S" => {
            if act_low.contains("dextral") {
                "dextral_necro_ancient_rib".into()
            } else {
                "ancient_rib_suffix".into()
            }
        }
        "GNAWED_RIB_P" => {
            if act_low.contains("sinistral") {
                "sinistral_necro_gnawed_rib".into()
            } else {
                "gnawed_rib".into()
            }
        }
        "GNAWED_RIB_S" => {
            if act_low.contains("dextral") {
                "dextral_necro_gnawed_rib".into()
            } else {
                "gnawed_rib_suffix".into()
            }
        }
        "VOID_FLUX" => "void_flux".into(),
        "BLAZING_FLUX" => "blazing_flux".into(),
        "CHILLING_FLUX" => "chilling_flux".into(),
        "CRACKLING_FLUX" => "crackling_flux".into(),
        "ANNUL_P" => "sinistral_annul".into(),
        "ANNUL_S" => "dextral_annul".into(),
        "LORD_DESEC" => "lord_desec".into(),
        "EXALT_S2" => "dextral_greater_exalt_2".into(),
        "EXALT_S" => "dextral_exalt".into(),
        "EXALT_P2" | "EXALT_P" => "sinistral_exalt".into(),
        "AUGMENT" => {
            if act_low.contains("perfect") {
                "perfect_augment".into()
            } else {
                "augment".into()
            }
        }
        "REGAL" => {
            if act_low.contains("perfect") {
                "perfect_regal".into()
            } else {
                "greater_regal".into()
            }
        }
        "G_ESSENCE" => "greater_essence".into(),
        "CHAOS_1C" | "CHAOS_LOOP" => {
            let short_low = mv.short_name.to_ascii_lowercase();
            if act_low.contains("perfect chaos") || short_low.contains("perfect chaos") {
                "perfect_chaos".into()
            } else if act_low.contains("greater chaos") || short_low.contains("greater chaos") {
                "greater_chaos".into()
            } else {
                "chaos_1c".into()
            }
        }
        "WHITTLE" | "WHITTLE_G" | "WHITTLE_P" => "whittle".into(),
        "WHITTLE_ERASURE_P" => "whittle_sinistral_erasure".into(),
        "WHITTLE_ERASURE_S" => "whittle_dextral_erasure".into(),
        "ANNUL" => "annul".into(),
        "UNVEIL_NO_ECHO" | "UNVEIL_ECHO" | "UNVEIL_FM" => "unveil".into(),
        other => other.to_ascii_lowercase(),
    }
}

fn build_es_hiding_warnings(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
    proj_es: i32,
    proj_es_horror: Option<i32>,
) -> Vec<String> {
    let mut out = Vec::new();
    if parsed.corrupted
        || meta.corrupted
        || meta.base_es <= 0
        || is_attack_weapon_slot(meta.slot_id)
        || is_attack_weapon_slot(poe2_craft_solver::slot_key_to_id(&parsed.slot_key))
    {
        return out;
    }
    if proj_es <= 0 || parsed.energy_shield <= 0 {
        return out;
    }
    let non_es_runes: Vec<&str> = parsed
        .runes
        .iter()
        .map(String::as_str)
        .filter(|r| {
            let rl = r.to_ascii_lowercase();
            !(rl.contains("increased") && rl.contains("energy shield"))
                && !rl.contains("additional crafted modifier")
                && !rl.contains("astrid")
                && !rl.trim_start().starts_with("bonded:")
        })
        .collect();
    let locked_non_iron_sockets = meta.astrids_rune_sockets;
    let total_sockets = parsed.sockets.max(1);
    let usable_iron_sockets = total_sockets.saturating_sub(locked_non_iron_sockets);
    let missing_q = parsed.quality < 20;
    let missing_runes = parsed.filled_rune_sockets < total_sockets && usable_iron_sockets > 0;
    let delta_es = proj_es - parsed.energy_shield;
    if (!non_es_runes.is_empty() || missing_q || missing_runes) && delta_es >= 25 {
        let mut reasons: Vec<String> = Vec::new();
        if missing_q {
            reasons.push(format!("Q{}%", parsed.quality));
        }
        if !non_es_runes.is_empty() {
            reasons.push(format!("non-ES runes ({})", non_es_runes.join(", ")));
        } else if missing_runes {
            reasons.push(format!(
                "{}/{} empty rune socket(s)",
                total_sockets.saturating_sub(parsed.filled_rune_sockets),
                total_sockets
            ));
        }
        let horror_part = match proj_es_horror {
            Some(he) if he > proj_es => format!(" ({he} ES w/ Horror)"),
            _ => String::new(),
        };
        let finish_tail = if usable_iron_sockets > 0 {
            format!("Q20 + {usable_iron_sockets}× Greater Iron Rune!")
        } else {
            "Q20!".to_string()
        };
        out.push(format!(
            "{} hide true {} ES{} as {} ES — finish with {}",
            reasons.join(" + "),
            proj_es,
            horror_part,
            parsed.energy_shield,
            finish_tail
        ));
    }
    out
}

fn summarize_hit_miss(
    mv: &RankedMove,
    sell_as_is_d: f64,
    cpd: f64,
    sockets: u8,
    slot_key: &str,
) -> (Vec<String>, String, String, Vec<OutcomeBranch>) {
    let summary = summarize_move_outcomes_for_slot(mv, sell_as_is_d, cpd, sockets, slot_key);
    (
        summary.plan_steps,
        summary.hit_summary,
        summary.miss_summary,
        summary.branches,
    )
}

/// Execute `pcb warm-surface`.
pub fn run_warm_surface(
    args: &WarmSurfaceArgs,
    league: &str,
    state_dir: &Path,
) -> Result<String> {
    let t0 = Instant::now();
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_cached_book(league);
    let prices = solver_prices_from_book(&book);

    let league_dir = league_state_dir(state_dir, league);
    let surf_path = live_surface_path(&league_dir, &args.slot);
    let session = poe2_win::credential::read_poe_session();
    let surface = warm_slot_surface_with_cookie(
        &args.slot,
        league,
        &league_dir,
        prices.cpd,
        prices.ex_per_div,
        args.force,
        session.as_deref(),
    )?;
    let valuator = LiveSurfaceValuator::from_surface(surface.clone());
    let report = WarmSurfaceReport {
        league: surface.league.clone(),
        slot_key: surface.slot_key.clone(),
        fetched_at_utc: surface.fetched_at_utc.clone(),
        complete: surface.complete,
        missing_tags_count: surface.missing_tags_count,
        total_listings: surface.listings.len(),
        clean_base_floor_div: (valuator.clean_base_floor_div() * 100.0).round() * 0.01,
        horror_discount_ratio: (valuator.horror_discount_ratio() * 1000.0).round() * 0.001,
        strata: valuator.strata_summaries(),
        path: surf_path.display().to_string(),
        elapsed_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() * 0.1,
    };

    if args.json {
        return serde_json::to_string_pretty(&report)
            .context("Failed to serialize WarmSurfaceReport");
    }

    let mut out = String::new();
    let status_lbl = if report.complete {
        "COMPLETE (0 missing tags)".to_string()
    } else {
        format!("PARTIAL ({} missing tag(s))", report.missing_tags_count)
    };
    let _ = writeln!(
        out,
        "=== Warm Live Trade2 Surface: {} ({}) [{:.0}ms] ===",
        report.slot_key, report.league, report.elapsed_ms
    );
    let _ = writeln!(
        out,
        "Status:   {} | Listings: {} unique | Base Floor: {:.2}d | NO-Horror/Horror Ratio: {:.2}x | Fetched: {}",
        status_lbl,
        report.total_listings,
        report.clean_base_floor_div,
        report.horror_discount_ratio,
        report.fetched_at_utc
    );
    let _ = writeln!(out, "Cache:    {}", report.path);
    let _ = writeln!(out);
    let (col_hdr, unit_lbl) = match report.slot_key.as_str() {
        "Amulet" | "Sceptre" => ("Spirit", "Sp"),
        "Two-Hand Sword" | "Quarterstaff" => ("pDPS", "pDPS"),
        "Crossbow" | "Bow" => ("DPS", "DPS"),
        "Ring" | "Belt" | "Wand" | "Quiver" | "Sapphire Jewel" | "Ruby Jewel" | "Emerald Jewel" => {
            ("Score", "pts")
        }
        _ => ("Proj ES", "ES"),
    };
    let _ = writeln!(
        out,
        "  {:<24} {:>5}  {:>13}  {:>8}  {:>8}",
        "Stratum", "Count", col_hdr, "Fast q25", "Fair Med"
    );
    let _ = writeln!(out, "  {}", "-".repeat(66));
    for s in &report.strata {
        let _ = writeln!(
            out,
            "  {:<24} {:>5}  {:>4}..{:<4} {:<4} {:>7.2}d  {:>7.2}d",
            s.label, s.count, s.min_es, s.max_es, unit_lbl, s.q25_div, s.median_div
        );
    }
    Ok(out)
}

fn read_trade2_json_item_text(path: &Path) -> Result<String> {
    let raw = if path == Path::new("-") {
        use std::io::Read as _;
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("Failed to read Trade2 JSON from stdin")?;
        buf
    } else {
        std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read Trade2 JSON file {}", path.display()))?
    };
    let val: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse Trade2 JSON from {}", path.display()))?;
    trade2_entry_to_item_text(&val)
}

const POE2DB_FILENAME: &str = "poe2db_1_0.json";

/// Load the solver, refusing to continue without a usable `poe2db_1_0.json`.
///
/// `CraftSolverEngine::load_optional` treats a missing or damaged file as an empty mod database.
/// Every craft then has no possible outcomes, and `advise` would report a confident `+0.00d`.
fn load_advise_engine(state_dir: &Path, data_dir: &Path, league: &str) -> Result<CraftSolverEngine> {
    let Some(poe2db_path) = resolve_solver_artifact(state_dir, data_dir, league, POE2DB_FILENAME) else {
        anyhow::bail!(
            "Cannot advise: {POE2DB_FILENAME} is missing, so no craft outcomes can be worked out.\n\
             Searched:\n  1. {}\n  2. {}\n\
             Copy {POE2DB_FILENAME} into the league folder and run this again.",
            league_state_dir(state_dir, league).join(POE2DB_FILENAME).display(),
            data_dir.join(POE2DB_FILENAME).display(),
        );
    };
    let gbdt_path = resolve_solver_artifact(state_dir, data_dir, league, "eval_trees_1_0.bin");
    let engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), Some(&poe2db_path));
    if !engine.has_poe2db() {
        let reason = match Poe2Db::load_from_file(&poe2db_path) {
            Err(e) => e,
            Ok(_) => "it contains no item slots".to_owned(),
        };
        anyhow::bail!(
            "Cannot advise: {} could not be used ({reason}).\nReplace it with a good copy and run this again.",
            poe2db_path.display(),
        );
    }
    Ok(engine)
}

/// Execute `pcb advise` (`< 150ms` cached with Live Trade2 Slot Surface + Depth-3/4 Expectimax).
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

/// Execute `pcb advise` directly on an in-memory PoE2 item text string (used by `pcb mcp`).
pub fn run_advise_item_text(
    item_text: &str,
    args: &AdviseArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let t0 = Instant::now();
    if let Some(reason) = non_craftable_reason(item_text) {
        anyhow::bail!("{reason}");
    }

    let mut engine = load_advise_engine(state_dir, data_dir, league)?;

    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = if args.no_warm {
        ninja.load_cached_book(league)
    } else {
        ninja.load_or_refresh_exchange(league, 1800)
    };
    let prices = solver_prices_from_book(&book);
    engine.set_prices(prices.clone());

    let parsed = engine
        .parse_item(item_text)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (root, meta) = state_from_parsed(&parsed);

    let league_dir = league_state_dir(state_dir, league);
    let surf_path = live_surface_path(&league_dir, &parsed.slot_key);
    let now_s = now_epoch_secs();

    // Load fresh surface (<2ms), or auto-warm if supported & requested, falling back smoothly to stale cache
    let surface_opt = if args.warm {
        let session = poe2_win::credential::read_poe_session();
        warm_slot_surface_with_cookie(
            &parsed.slot_key,
            league,
            &league_dir,
            prices.cpd,
            prices.ex_per_div,
            true,
            session.as_deref(),
        )
        .ok()
        .or_else(|| load_live_surface(&surf_path))
    } else if let Some(fresh) = load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS) {
        Some(fresh)
    } else if !args.no_warm
        && is_live_surface_supported(&parsed.slot_key)
        && (meta.slot_id != SLOT_BOOTS || meta.sockets >= 2)
    {
        let session = poe2_win::credential::read_poe_session();
        warm_slot_surface_with_cookie(
            &parsed.slot_key,
            league,
            &league_dir,
            prices.cpd,
            prices.ex_per_div,
            false,
            session.as_deref(),
        )
        .ok()
        .or_else(|| load_live_surface(&surf_path))
    } else {
        load_live_surface(&surf_path)
    };

    let (mut report, live_comps, surface_used, surface_age_secs, surface_listings, active_valuator): (
        SolveReport,
        Vec<SurfaceCompMatch>,
        bool,
        Option<u64>,
        usize,
        Option<LiveSurfaceValuator>,
    ) = if let Some(surf) = surface_opt {
        let age = now_s.saturating_sub(surf.fetched_at_epoch_s);
        let n_listings = surf.listings.len();
        let valuator = LiveSurfaceValuator::from_surface(surf);
        if valuator.covers_item(&meta) {
            let comps = valuator.matching_comps(&root, &meta, 5);
            let rep = engine
                .solve_item_with_valuator(item_text, args.depth, &valuator)
                .map_err(|e| anyhow::anyhow!("Advise solver failed: {e}"))?;
            (rep, comps, true, Some(age), n_listings, Some(valuator))
        } else {
            let rep = engine
                .solve_item(item_text, args.depth, false)
                .map_err(|e| anyhow::anyhow!("Advise solver failed: {e}"))?;
            (rep, Vec::new(), false, None, 0, None)
        }
    } else {
        let rep = engine
            .solve_item(item_text, args.depth, false)
            .map_err(|e| anyhow::anyhow!("Advise solver failed: {e}"))?;
        (rep, Vec::new(), false, None, 0, None)
    };

    let cpd = report.chaos_per_div.max(1.0);
    if args.min_net.is_finite() && args.min_net > 0.0 {
        report.apply_min_craft_net_threshold(args.min_net);
    }
    let (p_cnt, s_cnt) = root.count_ps();
    let flg = root.flags_union();
    let flags = AdviseFlags {
        crafted: (flg & FLG_CRAFTED) != 0,
        fractured: meta.fractured_item || (flg & poe2_craft_solver::state::FLG_FRAC) != 0,
        desecrated: (flg & (poe2_craft_solver::state::FLG_DESEC | poe2_craft_solver::state::FLG_VEILED)) != 0,
        corrupted: meta.corrupted,
    };

    let is_atk = poe2_craft_solver::is_attack_weapon_slot(meta.slot_id);
    let (max_p, max_s) = meta.max_ps();
    let proj_es = if is_atk || meta.base_es <= 0 {
        0
    } else {
        projected_es(&root, &meta, false)
    };
    let projected_dps = if is_atk {
        let (tot_dps, _, _) = projected_defences(&root, &meta, false);
        if tot_dps > 0 {
            Some(tot_dps as f64)
        } else if report.total_dps > 0.0 {
            Some(report.total_dps)
        } else {
            None
        }
    } else {
        None
    };
    let (_, open_s) = root.open_ps_for(&meta);
    let unfrac_s = (0..(root.len as usize))
        .filter(|&i| {
            let m = root.mods[i];
            mod_side(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0
        })
        .count();
    let can_apply_horror = open_s > 0 || unfrac_s > 0;
    let proj_es_with_horror = if !root.has_horror()
        && !flags.crafted
        && !meta.corrupted
        && can_apply_horror
        && meta.sockets >= 2
        && matches!(
            meta.slot_id,
            poe2_craft_solver::state::SLOT_BOOTS | poe2_craft_solver::state::SLOT_GLOVES
        )
    {
        let h_tok = pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED);
        let st_h = if root.len >= 6 {
            if let Some(s_idx) = (0..(root.len as usize))
                .find(|&i| mod_side(root.mods[i]) == 1 && (mod_flags(root.mods[i]) & FLG_FRAC) == 0)
            {
                root.with_replaced(s_idx, h_tok)
            } else {
                root.with_replaced(0, h_tok)
            }
        } else {
            root.with_added(h_tok)
        };
        Some(projected_es(&st_h, &meta, false))
    } else {
        None
    };

    let mut warnings = build_es_hiding_warnings(&parsed, &meta, proj_es, proj_es_with_horror);
    if surface_used
        && let Some(age) = surface_age_secs
        && age > LIVE_SURFACE_STALE_WARN_SECS
    {
        warnings.push(format!(
            "Live Trade2 Surface for {} is stale ({:.1}h old > 6h) — run `pcb warm-surface --slot \"{}\" --force` to refresh.",
            parsed.slot_key,
            age as f64 / 3600.0,
            parsed.slot_key
        ));
    }
    if surface_used && live_comps.is_empty() {
        warnings.push(format!(
            "Live Trade2 Surface for {} had 0 exact local comps — price is extrapolated from the slot curve.",
            parsed.slot_key
        ));
    }
    for w in &report.warnings {
        if !warnings.contains(w) {
            warnings.push(w.clone());
        }
    }

    let top = report.ranked_lines.first();
    let (
        verdict_kind,
        verdict_move_id,
        verdict_move,
        verdict_action,
        verdict_badge,
        target_slot,
        target_mod,
        plan_steps,
        cost_d,
        ev_d,
        net_d,
        hit_summary,
        miss_summary,
        branches,
    ) = if let Some(mv) = top {
        let (steps, hit_s, miss_s, br) =
            summarize_hit_miss(mv, report.current_value_d, cpd, meta.sockets, &parsed.slot_key);
        (
            mv.kind.clone(),
            canonical_move_id(mv),
            mv.short_name.clone(),
            mv.action.clone(),
            mv.badge.clone(),
            poe2_craft_solver::format_target_slot_1based(&mv.target_slot_id),
            mv.target_mod_text.clone(),
            steps,
            mv.cost_d,
            mv.ev_d,
            mv.gain_d,
            hit_s,
            miss_s,
            br,
        )
    } else {
        (
            "STOP".into(),
            "sell_as_is".into(),
            "Sell As-Is".into(),
            "STOP & SELL AS-IS".into(),
            "DONE".into(),
            String::new(),
            String::new(),
            vec!["STOP & LIST".into()],
            0.0,
            report.current_value_d,
            0.0,
            String::new(),
            String::new(),
            Vec::new(),
        )
    };

    let alternatives: Vec<AdviseAlternative> = report
        .ranked_lines
        .iter()
        .skip(1)
        .take(3)
        .enumerate()
        .map(|(i, mv)| AdviseAlternative {
            rank: i + 2,
            move_id: canonical_move_id(mv),
            short_name: mv.short_name.clone(),
            action: mv.action.clone(),
            badge: mv.badge.clone(),
            target_mod: mv.target_mod_text.clone(),
            cost_d: mv.cost_d,
            ev_d: mv.ev_d,
            net_d: mv.gain_d,
        })
        .collect();

    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() * 0.1;

    // Best-effort Schema v2 telemetry log to `craft_history.jsonl` unless `--no-log` is passed.
    if !args.no_log && is_craftable_clipboard_item(item_text) {
        let hist_path = craft_history_path(&league_dir);
        let click_target = if !target_slot.is_empty() && !target_mod.is_empty() {
            format!("{target_slot}: {target_mod}")
        } else if !target_mod.is_empty() {
            target_mod.clone()
        } else {
            target_slot.clone()
        };
        let mut hist_alts: Vec<CraftHistoryAlt> = Vec::with_capacity(4);
        for mv in report.ranked_lines.iter().take(4) {
            let threshold = mv.ev_d.max(report.current_value_d);
            let p_hit = if mv.kind == "STOP" || mv.outcomes.is_empty() {
                1.0
            } else {
                let s: f64 = mv
                    .outcomes
                    .iter()
                    .filter(|o| o.ev_from_here_d >= threshold - 0.05)
                    .map(|o| o.prob)
                    .sum();
                (s.clamp(0.0, 1.0) * 1000.0).round() * 0.001
            };
            hist_alts.push(CraftHistoryAlt {
                action: mv.action.clone(),
                short_action: mv.short_name.clone(),
                ev_div: mv.ev_d,
                net_div: mv.gain_d,
                cost_div: mv.cost_d,
                p_hit,
                badge: mv.badge.clone(),
            });
        }
        let live_comps_median_div = if live_comps.is_empty() {
            None
        } else {
            let mut vals: Vec<f64> = live_comps
                .iter()
                .map(|c| c.price_div)
                .filter(|v| v.is_finite() && *v > 0.0)
                .collect();
            if vals.is_empty() {
                None
            } else {
                vals.sort_by(|a, b| a.total_cmp(b));
                let m = vals.len() / 2;
                let med = if vals.len() % 2 == 1 {
                    vals[m]
                } else {
                    0.5 * (vals[m - 1] + vals[m])
                };
                Some((med * 100.0).round() * 0.01)
            }
        };
        let rec = CraftHistoryRecord {
            schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
            timestamp_utc: Utc::now().to_rfc3339(),
            league: league.to_string(),
            hash: hash_item_text(item_text),
            item_name: parsed.name.clone(),
            base_type: parsed.base_type.clone(),
            slot_key: parsed.slot_key.clone(),
            ilvl: meta.ilvl,
            rarity: parsed.rarity.clone(),
            sell_div: report.current_value_d,
            top_action: verdict_action.clone(),
            top_short_action: verdict_move.clone(),
            top_badge: verdict_badge.clone(),
            top_ev_div: ev_d,
            top_net_div: net_d,
            top_cost_div: cost_d,
            click_target,
            vendor_for_gold: report.vendor_for_gold,
            source: "pcb_advise".to_string(),
            engine: if surface_used {
                "LiveSurface".to_string()
            } else {
                "GBDT".to_string()
            },
            depth: report.depth,
            elapsed_ms,
            surface_age_secs,
            surface_listings,
            observed_es: (parsed.energy_shield > 0).then_some(parsed.energy_shield as f64),
            projected_es: (proj_es > 0).then_some(proj_es as f64),
            projected_es_with_horror: proj_es_with_horror.map(|v| v as f64),
            sockets: meta.actual_sockets,
            n_prefixes: p_cnt,
            n_suffixes: s_cnt,
            is_fractured: flags.fractured,
            is_desecrated: flags.desecrated,
            has_horror: root.has_horror(),
            is_corrupted: flags.corrupted,
            plan_steps: plan_steps.clone(),
            alternatives: hist_alts,
            live_comps_count: live_comps.len(),
            live_comps_median_div,
            warnings: warnings.clone(),
            listed_ask_div: report.listed_ask_div,
            listed_ask_label: report.listed_ask_label.clone(),
            raw_text: item_text.to_string(),
        };
        let _ = append_history_record(&hist_path, &rec);
    }

    let eval_ceiling_div = |st_hi: &poe2_craft_solver::CraftState,
                            meta_hi: &poe2_craft_solver::ItemMeta|
     -> f64 {
        use poe2_craft_solver::state::LeafValuator as _;
        let fallback = poe2_craft_solver::state::GbdtValuator(engine.gbdt_bank());
        if let Some(ref lv) = active_valuator {
            if lv.eval_state_checked(st_hi, meta_hi).is_some() {
                poe2_craft_solver::solver::eval_terminal_net_with_valuator(
                    st_hi,
                    meta_hi,
                    lv,
                    engine.prices(),
                )
                .1
            } else {
                poe2_craft_solver::solver::eval_terminal_net_with_valuator(
                    st_hi,
                    meta_hi,
                    &fallback,
                    engine.prices(),
                )
                .1
            }
        } else {
            poe2_craft_solver::solver::eval_terminal_net_with_valuator(
                st_hi,
                meta_hi,
                &fallback,
                engine.prices(),
            )
            .1
        }
    };
    let divine_tip = compute_divine_tip_with_ev(
        &parsed,
        &meta,
        proj_es,
        report.current_value_d,
        &eval_ceiling_div,
    );
    let comp_reliability = if surface_used && !live_comps.is_empty() {
        let mut vals: Vec<f64> = live_comps
            .iter()
            .map(|c| c.price_div)
            .filter(|v| v.is_finite() && *v > 0.0)
            .collect();
        vals.sort_by(f64::total_cmp);
        if vals.is_empty() {
            PriceReliability::Low
        } else {
            let pct = |p: f64| -> f64 {
                if vals.len() == 1 {
                    vals[0]
                } else {
                    let idx = p * ((vals.len() - 1) as f64);
                    let lo = idx.floor() as usize;
                    let hi = idx.ceil() as usize;
                    let frac = idx - (lo as f64);
                    vals[lo] * (1.0 - frac) + vals[hi] * frac
                }
            };
            let q25 = pct(0.25);
            let q75 = pct(0.75);
            let age_h = surface_age_secs.map(|s| s as f64 / 3600.0).unwrap_or(0.0);
            let n_comps = (report.local_k_comps as usize).max(vals.len());
            compute_price_reliability(n_comps, q25, q75, age_h)
        }
    } else {
        PriceReliability::Low
    };
    let advise = AdviseReport {
        league: league.to_string(),
        item_name: parsed.name,
        base_type: parsed.base_type,
        slot_key: parsed.slot_key,
        rarity: parsed.rarity,
        ilvl: meta.ilvl,
        quality: meta.actual_quality,
        sockets: meta.actual_sockets,
        prefixes: p_cnt,
        suffixes: s_cnt,
        max_prefixes: max_p,
        max_suffixes: max_s,
        flags,
        observed_es: if is_atk { 0 } else { parsed.energy_shield },
        projected_es: proj_es,
        projected_dps,
        projected_es_with_horror: proj_es_with_horror,
        chaos_per_div: cpd,
        warnings,
        verdict_kind,
        verdict_move_id,
        verdict_move,
        verdict_action,
        verdict_badge,
        target_slot,
        target_mod,
        plan_steps,
        cost_d,
        ev_d,
        net_d,
        sell_as_is_d: report.current_value_d,
        list_fair_div: report.current_median_q50_d,
        list_fast_div: report.current_floor_q30_d,
        hit_summary,
        miss_summary,
        unveil_picks: top.map(|m| m.unveil_picks.clone()).unwrap_or_default(),
        unveil_pick_hint: top.and_then(|m| m.unveil_pick_hint.clone()),
        min_net_note: report.min_net_skipped.as_ref().map(|s| s.note.clone()),
        min_net_skipped: report.min_net_skipped.clone(),
        divine_tip,
        branches,
        live_comps,
        comp_reliability,
        alternatives,
        engine: report.engine,
        surface_used,
        surface_age_secs,
        states_evaluated: report.states_evaluated,
        elapsed_ms,
    };

    if args.json {
        return serde_json::to_string_pretty(&advise).context("Failed to serialize AdviseReport");
    }
    Ok(format_advise_terminal(&advise))
}

/// Parse all `cur(lo-hi)` integer roll ranges from a PoE2 advanced mod line
/// (e.g. `Adds 25(22-30) to 48(45-56) Physical Damage` -> `[(25, 22, 30), (48, 45, 56)]`).
fn parse_all_roll_ranges(line: &str) -> Vec<(i32, i32, i32)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut cursor = 0usize;
    while cursor < line.len() {
        let Some(rel_open) = line[cursor..].find('(') else {
            break;
        };
        let open = cursor + rel_open;
        let Some(rel_close) = line[open + 1..].find(')') else {
            break;
        };
        let close = open + 1 + rel_close;
        let inner = &line[open + 1..close];
        if let Some(sep) = inner.find('-').or_else(|| inner.find('–')) {
            let sep_len = if inner[sep..].starts_with('–') {
                '–'.len_utf8()
            } else {
                1
            };
            if let (Ok(lo), Ok(hi)) = (
                inner[..sep].trim().parse::<i32>(),
                inner[sep + sep_len..].trim().parse::<i32>(),
            ) && hi >= lo
            {
                let mut end = open;
                while end > 0 && bytes[end - 1].is_ascii_whitespace() {
                    end -= 1;
                }
                let mut start = end;
                while start > 0 && bytes[start - 1].is_ascii_digit() {
                    start -= 1;
                }
                if start < end
                    && let Ok(cur) = line[start..end].parse::<i32>()
                {
                    out.push((cur, lo, hi));
                }
            }
        }
        cursor = close + 1;
    }
    out
}

/// Parse the first varying `(lo-hi)` integer roll range from a PoE2 advanced mod line
/// (e.g. `102(101-110)%` -> `(102, 101, 110)`).
fn parse_roll_and_range(line: &str) -> Option<(i32, i32, i32)> {
    parse_all_roll_ranges(line)
        .into_iter()
        .find(|&(_, lo, hi)| hi > lo)
}

/// Exact PMF (unnormalized integer weights) for the sum of independent uniform integer ranges `[lo..=hi]`.
/// Returns `(min_sum, counts)` where `counts[i]` is the number of ways to achieve `min_sum + i`.
fn convolve_uniform_ranges(ranges: &[(i32, i32)]) -> Option<(i32, Vec<u128>)> {
    let mut min_sum = 0i32;
    let mut counts: Vec<u128> = vec![1];
    for &(lo, hi) in ranges {
        if hi < lo {
            return None;
        }
        let span = (hi - lo) as usize;
        let new_len = counts.len().checked_add(span)?;
        if new_len > 20_000 {
            return None;
        }
        let mut next = vec![0u128; new_len];
        for (i, &w) in counts.iter().enumerate() {
            if w == 0 {
                continue;
            }
            for d in 0..=span {
                next[i + d] = next[i + d].checked_add(w)?;
            }
        }
        min_sum = min_sum.checked_add(lo)?;
        counts = next;
    }
    Some((min_sum, counts))
}

fn fmt_divine_pct(pct: f64) -> String {
    if pct < 1.0 {
        format!("{pct:.1}%")
    } else {
        format!("{pct:.0}%")
    }
}

/// Exact uniform Divine Orb ES upside check when `Ctrl+Alt+C` roll ranges are present on unfractured ES prefixes.
fn compute_divine_es_tip_raw(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
    proj_es: i32,
) -> Option<(String, f64)> {
    if meta.corrupted || is_attack_weapon_slot(meta.slot_id) || meta.base_es <= 0 || proj_es <= 0 {
        return None;
    }
    let mut fixed_flat = meta.base_es;
    let mut fixed_pct = meta.actual_rune_es_inc.max((meta.sockets as i32) * 18);
    let mut var_flat: Vec<(i32, i32)> = Vec::new();
    let mut var_pct: Vec<(i32, i32)> = Vec::new();
    let mut cur_flat = 0i32;
    let mut cur_pct = 0i32;

    for m in &parsed.mods {
        if m.side != "prefix" {
            continue;
        }
        for sub in m.text.split(" + ").flat_map(|s| s.lines()) {
            let sl = sub.to_ascii_lowercase();
            let is_flat = sl.contains("to maximum energy shield") && !sl.contains("increased");
            let is_pct = sl.contains("increased energy shield") && !sl.contains("recharge");
            if !is_flat && !is_pct {
                continue;
            }
            if let Some((cur, lo, hi)) = parse_roll_and_range(sub) {
                if m.fractured {
                    if is_flat {
                        fixed_flat += cur;
                    } else {
                        fixed_pct += cur;
                    }
                } else if is_flat {
                    cur_flat += cur;
                    var_flat.push((lo, hi));
                } else {
                    cur_pct += cur;
                    var_pct.push((lo, hi));
                }
            } else {
                let v = poe2_craft_solver::parser::extract_midpoint_int(sub) as i32;
                if is_flat {
                    fixed_flat += v;
                } else {
                    fixed_pct += v;
                }
            }
        }
    }

    if var_flat.is_empty() && var_pct.is_empty() {
        return None;
    }
    let q_mult = 1.0 + (meta.quality.max(20) as f64) * 0.01;
    let cur_es = (((fixed_flat + cur_flat) as f64)
        * (1.0 + ((fixed_pct + cur_pct) as f64) * 0.01)
        * q_mult)
        .round() as i32;

    let (flat_min, flat_counts) = convolve_uniform_ranges(&var_flat)?;
    let (pct_min, pct_counts) = convolve_uniform_ranges(&var_pct)?;
    let total_flat: u128 = flat_counts.iter().copied().sum();
    let total_pct: u128 = pct_counts.iter().copied().sum();
    let total_ways = total_flat.checked_mul(total_pct)?;
    if total_ways == 0 {
        return None;
    }

    let mut outcomes: Vec<(i32, u128)> = Vec::with_capacity(flat_counts.len() * pct_counts.len());
    for (df, &wf) in flat_counts.iter().enumerate() {
        if wf == 0 {
            continue;
        }
        let f = fixed_flat + flat_min + df as i32;
        for (dp, &wp) in pct_counts.iter().enumerate() {
            if wp == 0 {
                continue;
            }
            let p = fixed_pct + pct_min + dp as i32;
            let es = ((f as f64) * (1.0 + (p as f64) * 0.01) * q_mult).round() as i32;
            outcomes.push((es, wf * wp));
        }
    }
    outcomes.sort_unstable_by_key(|&(es, _)| es);
    let min_es = outcomes.first()?.0;
    let max_es = outcomes.last()?.0;
    let min_upside = if meta.slot_id == poe2_craft_solver::state::SLOT_BODY {
        18
    } else {
        12
    };
    if max_es - cur_es < min_upside {
        return None;
    }

    // Exact 65th percentile over the weighted distribution
    let rank_target = (total_ways * 65) / 100;
    let mut cum = 0u128;
    let mut p65_es = max_es;
    for &(es, w) in &outcomes {
        cum += w;
        if cum > rank_target {
            p65_es = es;
            break;
        }
    }
    let target = p65_es.max(cur_es + min_upside / 2);
    let hits: u128 = outcomes
        .iter()
        .filter(|&&(e, _)| e >= target)
        .map(|&(_, w)| w)
        .sum();
    if hits == 0 {
        return None;
    }
    let pct = (hits as f64) * 100.0 / (total_ways as f64);
    let avg_div = (total_ways as f64) / (hits as f64);
    Some((
        format!(
            "Roll {cur_es} ES is below ceiling [{min_es}..{max_es} ES] — {} per Divine Orb to hit >={target} ES (avg {avg_div:.1}d)!",
            fmt_divine_pct(pct)
        ),
        avg_div,
    ))
}

#[cfg(test)]
fn compute_divine_es_tip(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
    proj_es: i32,
) -> Option<String> {
    compute_divine_es_tip_raw(parsed, meta, proj_es).map(|(s, _)| s)
}

/// Exact uniform Divine Orb `+Spirit` upside check on Body Armour, Amulet, and Sceptre.
fn compute_divine_spirit_tip_raw(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
) -> Option<(String, f64)> {
    if meta.corrupted
        || !matches!(
            meta.slot_id,
            poe2_craft_solver::state::SLOT_BODY
                | poe2_craft_solver::state::SLOT_AMULET
                | poe2_craft_solver::state::SLOT_SCEPTRE
        )
    {
        return None;
    }

    for m in &parsed.mods {
        if m.fractured {
            continue;
        }
        for sub in m.text.split(" + ").flat_map(|s| s.lines()) {
            let sl = sub.to_ascii_lowercase();
            let is_flat_spirit =
                sl.contains("to spirit") && !sl.contains("reservation") && !sl.contains("increased");
            let is_pct_spirit = meta.slot_id == poe2_craft_solver::state::SLOT_SCEPTRE
                && sl.contains("% increased spirit")
                && !sl.contains("reservation");
            if !is_flat_spirit && !is_pct_spirit {
                continue;
            }
            let Some((cur, lo, hi)) = parse_roll_and_range(sub) else {
                continue;
            };
            if cur >= hi {
                continue;
            }
            let span = hi - lo + 1;
            let target = if span <= 6 {
                hi
            } else {
                let top_k = (span / 5).max(1);
                (hi - top_k + 1).max(cur + 1).min(hi)
            };
            let hits = hi - target + 1;
            if hits <= 0 {
                continue;
            }
            let pct = (hits as f64) * 100.0 / (span as f64);
            let avg_div = (span as f64) / (hits as f64);
            if is_flat_spirit {
                if target == hi {
                    return Some((
                        format!(
                            "Spirit roll +{cur} is below max [+{lo}..+{hi}] — {} per Divine Orb to hit +{hi} Spirit (avg {avg_div:.1}d)!",
                            fmt_divine_pct(pct)
                        ),
                        avg_div,
                    ));
                }
                return Some((
                    format!(
                        "Spirit roll +{cur} is below ceiling [+{lo}..+{hi}] — {} per Divine Orb to hit >=+{target} Spirit (avg {avg_div:.1}d)!",
                        fmt_divine_pct(pct)
                    ),
                    avg_div,
                ));
            }
            if target == hi {
                return Some((
                    format!(
                        "Spirit roll {cur}% is below max [{lo}%..{hi}%] — {} per Divine Orb to hit {hi}% Spirit (avg {avg_div:.1}d)!",
                        fmt_divine_pct(pct)
                    ),
                    avg_div,
                ));
            }
            return Some((
                format!(
                    "Spirit roll {cur}% is below ceiling [{lo}%..{hi}%] — {} per Divine Orb to hit >={target}% Spirit (avg {avg_div:.1}d)!",
                    fmt_divine_pct(pct)
                ),
                avg_div,
            ));
        }
    }
    None
}

#[cfg(test)]
fn compute_divine_spirit_tip(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
) -> Option<String> {
    compute_divine_spirit_tip_raw(parsed, meta).map(|(s, _)| s)
}

/// Exact uniform Divine Orb Physical DPS upside check on Attack Weapons (`>= +5%` DPS).
fn compute_divine_weapon_phys_tip_raw(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
) -> Option<(String, f64)> {
    if meta.corrupted || !is_attack_weapon_slot(meta.slot_id) {
        return None;
    }
    let mut fixed_flat = 0.0f64;
    let mut fixed_pct = meta.weapon_rune_phys_inc;
    let mut fixed_ele = meta.base_ele_avg_dmg;
    let mut fixed_atk_speed = 0i32;

    let mut var_flat_twice: Vec<(i32, i32)> = Vec::new();
    let mut var_pct: Vec<(i32, i32)> = Vec::new();
    let mut cur_var_flat_twice = 0i32;
    let mut cur_var_pct = 0i32;

    for m in &parsed.mods {
        for sub in m.text.split(" + ").flat_map(|s| s.lines()) {
            let sl = sub.to_ascii_lowercase();
            if sl.contains("% increased physical damage")
                && !sl.contains("minion")
                && !sl.contains("companion")
            {
                if !m.fractured
                    && let Some((cur, lo, hi)) = parse_roll_and_range(sub)
                {
                    cur_var_pct += cur;
                    var_pct.push((lo, hi));
                } else {
                    let v = parse_all_roll_ranges(sub)
                        .first()
                        .map(|&(c, _, _)| c)
                        .unwrap_or_else(|| poe2_craft_solver::parser::extract_midpoint_int(sub) as i32);
                    fixed_pct += v;
                }
            } else if sl.contains("adds") && sl.contains(" to ") && sl.contains("physical damage") {
                let ranges = parse_all_roll_ranges(sub);
                if !m.fractured
                    && ranges.len() >= 2
                    && (ranges[0].2 > ranges[0].1 || ranges[1].2 > ranges[1].1)
                {
                    cur_var_flat_twice += ranges[0].0 + ranges[1].0;
                    var_flat_twice.push((ranges[0].1, ranges[0].2));
                    var_flat_twice.push((ranges[1].1, ranges[1].2));
                } else if !m.fractured && ranges.len() == 1 && ranges[0].2 > ranges[0].1 {
                    cur_var_flat_twice += ranges[0].0 * 2;
                    var_flat_twice.push((ranges[0].1 * 2, ranges[0].2 * 2));
                } else {
                    let mid = if ranges.len() >= 2 {
                        0.5 * (ranges[0].0 + ranges[1].0) as f64
                    } else {
                        poe2_craft_solver::parser::extract_midpoint_int(sub) as f64
                    };
                    fixed_flat += mid;
                }
            } else if sl.contains("adds")
                && sl.contains(" to ")
                && (sl.contains("fire damage")
                    || sl.contains("cold damage")
                    || sl.contains("lightning damage")
                    || sl.contains("chaos damage"))
            {
                let ranges = parse_all_roll_ranges(sub);
                let mid = if ranges.len() >= 2 {
                    0.5 * (ranges[0].0 + ranges[1].0) as f64
                } else {
                    poe2_craft_solver::parser::extract_midpoint_int(sub) as f64
                };
                fixed_ele += mid;
            } else if sl.contains("% increased attack speed")
                && !sl.contains("companion")
                && !sl.contains("minion")
            {
                let v = parse_all_roll_ranges(sub)
                    .first()
                    .map(|&(c, _, _)| c)
                    .unwrap_or_else(|| poe2_craft_solver::parser::extract_midpoint_int(sub) as i32);
                fixed_atk_speed += v;
            } else if sl.contains("% reduced attack speed") {
                let v = parse_all_roll_ranges(sub)
                    .first()
                    .map(|&(c, _, _)| c)
                    .unwrap_or_else(|| poe2_craft_solver::parser::extract_midpoint_int(sub) as i32);
                fixed_atk_speed -= v;
            }
        }
    }

    if var_pct.is_empty() && var_flat_twice.is_empty() {
        return None;
    }
    let base_phys = meta.base_phys_avg_dmg;
    if base_phys <= 0.0 && fixed_flat + (cur_var_flat_twice as f64) * 0.5 <= 0.0 {
        return None;
    }
    let q_mult = 1.0 + (meta.quality.max(20) as f64) * 0.01;
    let eff_aps = if meta.base_aps > 0.0 {
        meta.base_aps * (1.0 + (fixed_atk_speed as f64) * 0.01)
    } else if parsed.weapon_aps > 0.0 {
        parsed.weapon_aps
    } else {
        1.0
    };
    let dps_for = |flat_twice: i32, pct: i32| -> f64 {
        let phys_avg = (base_phys + fixed_flat + (flat_twice as f64) * 0.5)
            * (1.0 + ((fixed_pct + pct) as f64) * 0.01)
            * q_mult;
        (phys_avg + fixed_ele) * eff_aps
    };

    let cur_dps = dps_for(cur_var_flat_twice, cur_var_pct);
    if cur_dps <= 0.0 {
        return None;
    }

    let (flat_min, flat_counts) = convolve_uniform_ranges(&var_flat_twice)?;
    let (pct_min, pct_counts) = convolve_uniform_ranges(&var_pct)?;
    let total_flat: u128 = flat_counts.iter().copied().sum();
    let total_pct: u128 = pct_counts.iter().copied().sum();
    let total_ways = total_flat.checked_mul(total_pct)?;
    if total_ways == 0 {
        return None;
    }

    let min_dps = dps_for(flat_min, pct_min);
    let max_dps = dps_for(
        flat_min + (flat_counts.len() - 1) as i32,
        pct_min + (pct_counts.len() - 1) as i32,
    );
    let target_dps = cur_dps * 1.05;
    if max_dps < target_dps - 1e-9 {
        return None;
    }

    let mut hits = 0u128;
    for (df, &wf) in flat_counts.iter().enumerate() {
        if wf == 0 {
            continue;
        }
        let ft = flat_min + df as i32;
        for (dp, &wp) in pct_counts.iter().enumerate() {
            if wp == 0 {
                continue;
            }
            let p = pct_min + dp as i32;
            if dps_for(ft, p) >= target_dps - 1e-9 {
                hits += wf * wp;
            }
        }
    }
    if hits == 0 {
        return None;
    }
    let pct = (hits as f64) * 100.0 / (total_ways as f64);
    let avg_div = (total_ways as f64) / (hits as f64);
    Some((
        format!(
            "Phys roll {cur_dps:.0} DPS is below ceiling [{min_dps:.0}..{max_dps:.0} DPS] — {} per Divine Orb to hit >={target_dps:.0} DPS (+5%+, avg {avg_div:.1}d)!",
            fmt_divine_pct(pct)
        ),
        avg_div,
    ))
}

#[cfg(test)]
fn compute_divine_weapon_phys_tip(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
) -> Option<String> {
    compute_divine_weapon_phys_tip_raw(parsed, meta).map(|(s, _)| s)
}

/// Replace every `N(lo-hi)` roll expression in `text` with `hi(lo-hi)` to construct a ceiling-rolled
/// `ParsedItem` state for exact Divine Orb `+EV` gating.
fn maximize_roll_ranges_in_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let num_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'(' {
                let paren_start = i + 1;
                if let Some(rel_end) = text[paren_start..].find(')') {
                    let inner = &text[paren_start..(paren_start + rel_end)];
                    let sep = inner
                        .find('-')
                        .or_else(|| inner.find('—'))
                        .or_else(|| inner.find('–'));
                    if let Some(sp) = sep {
                        let lo_s = inner[..sp].trim();
                        let sep_len = inner[sp..].chars().next().map_or(1, char::len_utf8);
                        let hi_s = inner[(sp + sep_len)..].trim();
                        if !lo_s.is_empty()
                            && !hi_s.is_empty()
                            && lo_s.bytes().all(|b| b.is_ascii_digit())
                            && hi_s.bytes().all(|b| b.is_ascii_digit())
                        {
                            out.push_str(hi_s);
                            out.push('(');
                            out.push_str(inner);
                            out.push(')');
                            i = paren_start + rel_end + 1;
                            continue;
                        }
                    }
                }
            }
            out.push_str(&text[num_start..i]);
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Build the ceiling-rolled `(CraftState, ItemMeta)` assuming unfractured explicit mods matching
/// `mod_filter` hit the top of their `Ctrl+Alt+C` roll ranges.
fn ceiling_state_for_divine(
    parsed: &ParsedItem,
    mod_filter: impl Fn(&poe2_craft_solver::parser::ParsedMod) -> bool,
) -> (poe2_craft_solver::CraftState, poe2_craft_solver::ItemMeta) {
    let mut p_hi = parsed.clone();
    for m in &mut p_hi.mods {
        if !m.fractured && mod_filter(m) {
            m.text = maximize_roll_ranges_in_text(&m.text);
        }
    }
    state_from_parsed(&p_hi)
}

/// Exact uniform Divine Orb upside check gated strictly on `+EV` (`ceiling_val_d - current_val_d > avg_div`)
/// using the active valuator so `0.00d` / low-value items never emit negative-EV `DIVINE:` tips!
fn compute_divine_tip_with_ev(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
    proj_es: i32,
    current_val_d: f64,
    eval_ceiling_div: &dyn Fn(&poe2_craft_solver::CraftState, &poe2_craft_solver::ItemMeta) -> f64,
) -> Option<String> {
    if meta.corrupted {
        return None;
    }
    if is_attack_weapon_slot(meta.slot_id) {
        let (tip, avg_div) = compute_divine_weapon_phys_tip_raw(parsed, meta)?;
        let (st_hi, meta_hi) = ceiling_state_for_divine(parsed, |m| {
            m.text.to_ascii_lowercase().contains("physical damage")
        });
        let ceil_d = eval_ceiling_div(&st_hi, &meta_hi);
        return (ceil_d - current_val_d > avg_div).then_some(tip);
    }
    let mut tips: Vec<String> = Vec::new();
    if let Some((es_tip, avg_div)) = compute_divine_es_tip_raw(parsed, meta, proj_es) {
        let (st_hi, meta_hi) = ceiling_state_for_divine(parsed, |m| {
            m.side == "prefix" && m.text.to_ascii_lowercase().contains("energy shield")
        });
        let ceil_d = eval_ceiling_div(&st_hi, &meta_hi);
        if ceil_d - current_val_d > avg_div {
            tips.push(es_tip);
        }
    }
    if let Some((spirit_tip, avg_div)) = compute_divine_spirit_tip_raw(parsed, meta) {
        let (st_hi, meta_hi) = ceiling_state_for_divine(parsed, |m| {
            m.text.to_ascii_lowercase().contains("spirit")
        });
        let ceil_d = eval_ceiling_div(&st_hi, &meta_hi);
        if ceil_d - current_val_d > avg_div {
            tips.push(spirit_tip);
        }
    }
    if tips.is_empty() {
        None
    } else {
        Some(tips.join(" | "))
    }
}

/// Exact uniform Divine Orb upside check across ES bases, `+Spirit` (Body/Amulet/Sceptre),
/// and Attack Weapon Physical DPS roll ranges (`Ctrl+Alt+C`).
#[cfg(test)]
fn compute_divine_tip(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
    proj_es: i32,
) -> Option<String> {
    if meta.corrupted {
        return None;
    }
    if is_attack_weapon_slot(meta.slot_id) {
        return compute_divine_weapon_phys_tip(parsed, meta);
    }
    let mut tips: Vec<String> = Vec::new();
    if let Some(es_tip) = compute_divine_es_tip(parsed, meta, proj_es) {
        tips.push(es_tip);
    }
    if let Some(spirit_tip) = compute_divine_spirit_tip(parsed, meta) {
        tips.push(spirit_tip);
    }
    if tips.is_empty() {
        None
    } else {
        Some(tips.join(" | "))
    }
}

/// Crisp, scannable, zero-fluff terminal output for `pcb advise`.
pub fn format_advise_terminal(a: &AdviseReport) -> String {
    let mut out = String::new();
    let cpd = a.chaos_per_div.max(1.0);
    let title = if a.item_name.is_empty() {
        a.base_type.clone()
    } else {
        format!("{} ({})", a.item_name, a.base_type)
    };
    let mut flag_bits: Vec<&str> = Vec::new();
    if a.flags.crafted {
        flag_bits.push("Crafted");
    }
    if a.flags.fractured {
        flag_bits.push("Fractured");
    }
    if a.flags.desecrated {
        flag_bits.push("Desecrated");
    }
    if a.flags.corrupted {
        flag_bits.push("Corrupted");
    }
    let flags_str = if flag_bits.is_empty() {
        "Clean".to_string()
    } else {
        flag_bits.join(", ")
    };

    let max_p = if a.max_prefixes > 0 { a.max_prefixes } else { 3 };
    let max_s = if a.max_suffixes > 0 { a.max_suffixes } else { 3 };
    let _ = writeln!(
        out,
        "{title} | {} | i{} | {}S | P={}/{max_p} S={}/{max_s} | [{}]",
        a.slot_key, a.ilvl, a.sockets, a.prefixes, a.suffixes, flags_str
    );

    if let Some(dps) = a.projected_dps {
        let q_lbl = a.quality.max(20);
        let _ = writeln!(
            out,
            "DPS:    {dps:.0} DPS proj (Q{q_lbl} + {}S runes)",
            a.sockets.max(1)
        );
    } else if a.projected_es > 0 {
        let horror_str = match a.projected_es_with_horror {
            Some(he) => format!(" | w/ Horror: {he} ES"),
            None => String::new(),
        };
        let q_lbl = a.quality.max(20);
        let _ = writeln!(
            out,
            "ES:     {} observed -> {} ES proj (Q{q_lbl} + {}S runes){}",
            a.observed_es,
            a.projected_es,
            a.sockets.max(1),
            horror_str
        );
    }
    if let Some(tip) = &a.divine_tip {
        let _ = writeln!(out, "DIVINE: {tip}");
    }
    for w in &a.warnings {
        let _ = writeln!(out, "WARN:   {w}");
    }

    let _ = writeln!(out);
    if a.verdict_kind == "STOP" {
        let fair_lbl = format_listable_price(a.list_fair_div, cpd);
        let fast_lbl = format_listable_price(a.list_fast_div, cpd);
        let _ = writeln!(
            out,
            "VERDICT: STOP & LIST {fair_lbl} ({fast_lbl} fast) | Fair {} | Fast {}",
            fmt_val(a.list_fair_div, cpd),
            fmt_val(a.list_fast_div, cpd),
        );
        if a.verdict_badge == "CATALYSE" && !a.target_mod.is_empty() {
            let _ = writeln!(out, "  Finish: {}", a.target_mod);
        }
        if let Some(ref note) = a.min_net_note {
            let _ = writeln!(out, "  Note: {note}");
        }
    } else {
        let click = if !a.target_slot.is_empty() && !a.target_mod.is_empty() {
            format!(" | Click: {} ({})", a.target_slot, a.target_mod)
        } else if !a.target_mod.is_empty() {
            format!(" | Click: {}", a.target_mod)
        } else if !a.target_slot.is_empty() {
            format!(" | Click: {}", a.target_slot)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "VERDICT: #1 {} [{}]{} | Cost {} | EV {} | Net {}",
            a.verdict_move,
            a.verdict_badge,
            click,
            fmt_val(a.cost_d, cpd),
            fmt_val(a.ev_d, cpd),
            fmt_signed(a.net_d, cpd),
        );
        let _ = writeln!(out, "  Plan: {}", a.plan_steps.join(" -> "));
        if let Some(ref pick_hint) = a.unveil_pick_hint {
            let _ = writeln!(out, "  {pick_hint}");
        }
        if !a.hit_summary.is_empty() {
            let _ = writeln!(out, "  HIT:  {}", a.hit_summary);
        }
        if !a.miss_summary.is_empty() {
            let _ = writeln!(out, "  MISS: {}", a.miss_summary);
        }
        if a.branches.len() > 1 {
            let _ = writeln!(out, "  OUTCOMES:");
            let max_w = a
                .branches
                .iter()
                .map(|b| b.outcome.chars().count())
                .max()
                .unwrap_or(16)
                .clamp(16, 40);
            for b in &a.branches {
                let next_str = if b.next_steps.is_empty() {
                    "Sell As-Is".to_string()
                } else {
                    b.next_steps.join(" -> ")
                };
                let _ = writeln!(
                    out,
                    "    {:>3.0}%  {:<width$} -> EV {:>6} | Next: {}",
                    (b.prob * 100.0).min(100.0),
                    b.outcome,
                    fmt_val(b.ev_d, cpd),
                    next_str,
                    width = max_w
                );
            }
        }
    }

    if !a.live_comps.is_empty() {
        let mut comp_prices: Vec<f64> = a
            .live_comps
            .iter()
            .map(|c| c.price_div)
            .filter(|p| p.is_finite() && *p > 0.0)
            .collect();
        comp_prices.sort_by(f64::total_cmp);
        let range_part = if let (Some(&lo), Some(&hi)) = (comp_prices.first(), comp_prices.last())
            && comp_prices.len() >= 2
        {
            format!(" | Range {}–{}", fmt_val(lo, cpd), fmt_val(hi, cpd))
        } else {
            String::new()
        };
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "LIVE COMPS (Trade2 Surface): Reliability: {}{}",
            a.comp_reliability.as_str(),
            range_part
        );
        for c in &a.live_comps {
            if is_attack_weapon_slot(poe2_craft_solver::slot_key_to_id(&a.slot_key)) {
                let metric_lbl = if a.slot_key.eq_ignore_ascii_case("Two-Hand Sword") {
                    "pDPS"
                } else {
                    "DPS"
                };
                let _ = writeln!(
                    out,
                    "  {:>6} | {:>4.0} {metric_lbl} ({:.0} listed) | {}S | Score {:>4.0} | {}",
                    c.price_label,
                    c.proj_es,
                    c.listed_es,
                    c.sockets.max(1),
                    c.eff_res_score,
                    c.key_stats
                );
            } else if a.slot_key.eq_ignore_ascii_case("Amulet") {
                let _ = writeln!(
                    out,
                    "  {:>6} | {:>3.0} Spirit | Score {:>4.0} | {}",
                    c.price_label, c.proj_es, c.eff_res_score, c.key_stats
                );
            } else if a.slot_key.eq_ignore_ascii_case("Focus") {
                let sk_tag = match (c.minion_skills, c.spell_skills) {
                    (m, s) if m > 0 && s > 0 => format!("+{m}M/+{s}S"),
                    (m, 0) if m > 0 => format!("+{m} Min"),
                    (0, s) if s > 0 => format!("+{s} Spl"),
                    _ => "0-Skl ".into(),
                };
                let _ = writeln!(
                    out,
                    "  {:>6} | {:>3.0} ES proj ({:.0} listed) | {:<6} | Score {:>4.0} | {}",
                    c.price_label, c.proj_es, c.listed_es, sk_tag, c.eff_res_score, c.key_stats
                );
            } else if a.slot_key.starts_with("Gloves") {
                let h_tag = if c.has_horror { "Horror" } else { "NoHor" };
                let _ = writeln!(
                    out,
                    "  {:>6} | {:>3.0} ES proj ({:.0} listed) | {}S | {:<6} | Score {:>4.0} | {}",
                    c.price_label,
                    c.proj_es,
                    c.listed_es,
                    c.sockets.max(1),
                    h_tag,
                    c.eff_res_score,
                    c.key_stats
                );
            } else {
                let h_tag = if c.has_horror { "Horror" } else { "NoHor" };
                let _ = writeln!(
                    out,
                    "  {:>6} | {:>3.0} ES proj ({:.0} listed) | {}% MS | {:<6} | ResScore {:>4.0} | {}",
                    c.price_label, c.proj_es, c.listed_es, c.ms, h_tag, c.eff_res_score, c.key_stats
                );
            }
        }
    }

    if !a.alternatives.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Alternatives:");
        for alt in &a.alternatives {
            let tgt = if alt.target_mod.is_empty() {
                String::new()
            } else {
                format!(" ({})", alt.target_mod)
            };
            let _ = writeln!(
                out,
                "  #{} {:<24} | Cost {:>6} | EV {:>7} | Net {:>8}{}",
                alt.rank,
                alt.short_name,
                fmt_val(alt.cost_d, cpd),
                fmt_val(alt.ev_d, cpd),
                fmt_signed(alt.net_d, cpd),
                tgt
            );
        }
    }

    let fmt_age = |age: u64| -> String {
        let base = if age < 60 {
            format!("{age}s old")
        } else if age < 3600 {
            format!("{}m old", age / 60)
        } else {
            format!("{:.1}h old", age as f64 / 3600.0)
        };
        if age > LIVE_SURFACE_STALE_WARN_SECS {
            format!("{base} [STALE]")
        } else {
            base
        }
    };
    let surf_tag = if a.surface_used {
        let age_part = a.surface_age_secs.map(fmt_age);
        let comps_part = if a.live_comps.is_empty() {
            "0 local matches · Extrap · Reliability: Low"
        } else {
            ""
        };
        match (age_part, comps_part.is_empty()) {
            (Some(age_s), true) => format!("Live Surface ({age_s})"),
            (Some(age_s), false) => format!("Live Surface ({age_s}, {comps_part})"),
            (None, true) => "Live Surface".into(),
            (None, false) => format!("Live Surface ({comps_part})"),
        }
    } else {
        "EST · Offline GBDT fallback (no live surface | Reliability: Low)".into()
    };
    let _ = writeln!(
        out,
        "\n[{:.1}ms | {} states | {}]",
        a.elapsed_ms, a.states_evaluated, surf_tag
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::parse_poe2_item;

    /// Smallest mod database `advise` accepts for INT boots and gloves.
    fn write_sample_poe2db(dir: &Path) {
        let slot = serde_json::json!({
            "prefix": [{
                "family": "BaseLocalDefences",
                "tiers": [
                    {"ilvl": 65, "weight": 1000, "str": "+(50-65) to maximum Energy Shield"},
                    {"ilvl": 35, "weight": 1000, "str": "+(25-35) to maximum Energy Shield"}
                ]
            }],
            "suffix": [{
                "family": "FireResistance",
                "tiers": [
                    {"ilvl": 65, "weight": 1000, "str": "+(36-40)% to Fire Resistance"},
                    {"ilvl": 35, "weight": 1000, "str": "+(26-30)% to Fire Resistance"}
                ]
            }]
        });
        let db = serde_json::json!({ "Boots (INT)": slot, "Gloves (INT)": slot });
        std::fs::write(dir.join(POE2DB_FILENAME), db.to_string()).expect("write sample poe2db");
    }

    #[test]
    fn advise_refuses_to_run_without_a_usable_mod_database() {
        const LEAGUE: &str = "Standard";
        let tmp_dir = std::env::temp_dir().join(format!("pcb-advise-no-poe2db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (state_dir, data_dir) = (tmp_dir.join("state"), tmp_dir.join("data"));
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let item_path = tmp_dir.join("boot.txt");
        std::fs::write(
            &item_path,
            "Item Class: Boots\nRarity: Rare\nGrim Tread\nSekhema Sandals\n--------\nEnergy Shield: 242 (augmented)\n--------\nSockets: S S\n--------\nItem Level: 82\n--------\n35% increased Movement Speed\n+48 to maximum Energy Shield\n",
        )
        .unwrap();
        let args = AdviseArgs {
            file: Some(item_path),
            trade2_json: None,
            stdin: false,
            clipboard: false,
            league: Some(LEAGUE.into()),
            depth: 2,
            warm: false,
            no_warm: true,
            no_log: true,
            min_net: 0.0,
            json: false,
        };
        let run = || run_advise(&args, LEAGUE, &state_dir, &data_dir);

        // Missing: names the file and both places searched.
        let missing = run().expect_err("a missing mod database must stop advise").to_string();
        let league_file = league_state_dir(&state_dir, LEAGUE).join(POE2DB_FILENAME);
        let data_file = data_dir.join(POE2DB_FILENAME);
        for path in [&league_file, &data_file] {
            assert!(missing.contains(&path.display().to_string()), "got:\n{missing}");
        }

        // Damaged or empty: also an error, naming the bad file.
        for bad in ["{ not json", "{}"] {
            std::fs::write(&data_file, bad).unwrap();
            let msg = run().expect_err("an unusable mod database must stop advise").to_string();
            assert!(msg.contains(&data_file.display().to_string()), "got:\n{msg}");
        }

        // Usable: runs.
        write_sample_poe2db(&data_dir);
        run().expect("advise runs with a usable mod database");
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    fn dummy_report() -> AdviseReport {
        AdviseReport {
            league: "Conquerors of Wraeclast".into(),
            item_name: String::new(),
            base_type: String::new(),
            slot_key: String::new(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 20,
            sockets: 2,
            prefixes: 3,
            suffixes: 3,
            max_prefixes: 3,
            max_suffixes: 3,
            flags: AdviseFlags {
                crafted: false,
                fractured: false,
                desecrated: false,
                corrupted: false,
            },
            observed_es: 0,
            projected_es: 0,
            projected_dps: None,
            projected_es_with_horror: None,
            chaos_per_div: 25.0,
            warnings: Vec::new(),
            verdict_kind: "STOP".into(),
            verdict_move_id: "sell_as_is".into(),
            verdict_move: "Sell As-Is".into(),
            verdict_action: "STOP & SELL AS-IS".into(),
            verdict_badge: "DONE".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            plan_steps: vec!["STOP & LIST".into()],
            cost_d: 0.0,
            ev_d: 10.0,
            net_d: 0.0,
            sell_as_is_d: 10.0,
            list_fair_div: 10.0,
            list_fast_div: 9.0,
            hit_summary: String::new(),
            miss_summary: String::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
            min_net_note: None,
            min_net_skipped: None,
            divine_tip: None,
            branches: Vec::new(),
            live_comps: Vec::new(),
            comp_reliability: PriceReliability::Low,
            alternatives: Vec::new(),
            engine: "GBDT".into(),
            surface_used: false,
            surface_age_secs: None,
            states_evaluated: 12,
            elapsed_ms: 1.5,
        }
    }

    #[test]
    fn canonical_move_id_maps_composable_chaos_grades() {
        let mk = |action: &str, short: &str| RankedMove {
            action: action.into(),
            kind: "CHAOS_1C".into(),
            short_name: short.into(),
            badge: "REROLL".into(),
            cost_d: 0.1,
            ev_d: 2.0,
            floor_ev_d: Some(1.5),
            gain_d: 0.5,
            exp_total_spend_d: Some(0.1),
            std_d: None,
            target_slot_id: String::new(),
            target_mod_text: String::new(),
            target_mode: "random".into(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        assert_eq!(
            canonical_move_id(&mk("Greater Chaos Orb (i35+, preserves 3-mod count)", "Greater Chaos")),
            "greater_chaos"
        );
        assert_eq!(
            canonical_move_id(&mk("Perfect Chaos Orb (i50+, preserves 3-mod count)", "Perfect Chaos")),
            "perfect_chaos"
        );
        assert_eq!(
            canonical_move_id(&mk("Chaos Orb (1c)", "Chaos Orb")),
            "chaos_1c"
        );
    }

    #[test]
    fn format_advise_terminal_attack_weapon_shows_dps_and_no_es_line() {
        let mut rep = dummy_report();
        rep.item_name = "Gale String".into();
        rep.base_type = "Gemini Bow".into();
        rep.slot_key = "Bow".into();
        rep.projected_dps = Some(723.0);
        rep.projected_es = 0;
        rep.observed_es = 0;

        let out = format_advise_terminal(&rep);
        assert!(
            out.contains("DPS:    723 DPS proj (Q20 + 2S runes)"),
            "expected DPS line, got:\n{out}"
        );
        assert!(
            !out.contains("\nES:"),
            "attack weapon must NOT print an ES: line, got:\n{out}"
        );
    }

    #[test]
    fn format_advise_terminal_lament_amulet_shows_p2_of_2_s2_of_3_header() {
        let txt = "\
Item Class: Amulets
Rarity: Rare
Empyrean Braid
Lament Amulet
--------
Requires: Level 48
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
{ Prefix Modifier \"Marchioness'\" (Tier: 2) }
+43(43-46) to Spirit
{ Prefix Modifier \"Hopeful\" (Tier: 3) — Life }
3(3-4)% increased maximum Life
{ Fractured Suffix Modifier \"of Battle\" (Tier: 1) — Attack }
+3 to Level of all Melee Skills
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance
--------
Fractured Item";
        let pdb = Poe2Db::empty();
        let parsed = parse_poe2_item(txt, &pdb).expect("parse Lament Amulet");
        let (st, meta) = state_from_parsed(&parsed);
        let (p_cnt, s_cnt) = st.count_ps();
        let (max_p, max_s) = meta.max_ps();
        assert_eq!((p_cnt, s_cnt), (2, 2));
        assert_eq!((max_p, max_s), (2, 3));

        let mut rep = dummy_report();
        rep.item_name = parsed.name.clone();
        rep.base_type = parsed.base_type.clone();
        rep.slot_key = parsed.slot_key.clone();
        rep.ilvl = meta.ilvl;
        rep.sockets = meta.actual_sockets;
        rep.prefixes = p_cnt;
        rep.suffixes = s_cnt;
        rep.max_prefixes = max_p;
        rep.max_suffixes = max_s;
        rep.flags.fractured = true;
        rep.divine_tip = compute_divine_tip(&parsed, &meta, 0);

        let out = format_advise_terminal(&rep);
        assert!(
            out.contains("P=2/2 S=2/3"),
            "Lament Amulet header must render P=2/2 S=2/3, got:\n{out}"
        );
        assert!(
            out.contains("DIVINE: Spirit roll +43 is below max [+43..+46] — 25% per Divine Orb to hit +46 Spirit (avg 4.0d)!"),
            "Lament Amulet must surface exact +Spirit Divine Orb tip, got:\n{out}"
        );
        assert!(
            !out.contains("\nES:"),
            "Amulet must not emit an ES: line, got:\n{out}"
        );
    }

    #[test]
    fn compute_divine_tip_es_body_armour_and_spirit_ranges() {
        let pdb = Poe2Db::empty();

        // 1. ES Body Armour with low-rolled unfractured Flat ES + %ES prefixes
        let body_txt = "\
Item Class: Body Armours
Rarity: Rare
Sorrow Jack
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 774 (augmented)
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Defences }
+71(70-82) to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Defences }
101(101-110)% increased Energy Shield
{ Suffix Modifier \"of the Kiln\" (Tier: 2) — Elemental, Fire, Resistance }
+38(36-40)% to Fire Resistance";
        let parsed_body = parse_poe2_item(body_txt, &pdb).expect("parse ES Body Armour");
        let (st_body, meta_body) = state_from_parsed(&parsed_body);
        let proj_es = projected_es(&st_body, &meta_body, false);
        assert!(meta_body.base_es > 0 && proj_es > 0);

        let tip_body = compute_divine_tip(&parsed_body, &meta_body, proj_es)
            .expect("low-rolled ES Body Armour must emit Divine ES tip");
        assert!(
            tip_body.contains("ES is below ceiling") && tip_body.contains("per Divine Orb to hit >="),
            "unexpected ES Divine tip: {tip_body}"
        );

        // 2. Amulet with unfractured +47(47-50) to Spirit -> exact 25% (1/4, avg 4.0d)
        let amu_txt = "\
Item Class: Amulets
Rarity: Rare
Soul Locket
Solar Amulet
--------
Item Level: 82
--------
{ Prefix Modifier \"Duchess'\" (Tier: 1) }
+47(47-50) to Spirit
{ Suffix Modifier \"of the Volcano\" (Tier: 2) — Elemental, Fire, Resistance }
+38(36-40)% to Fire Resistance";
        let parsed_amu = parse_poe2_item(amu_txt, &pdb).expect("parse Spirit Amulet");
        let (_, meta_amu) = state_from_parsed(&parsed_amu);
        let tip_amu = compute_divine_tip(&parsed_amu, &meta_amu, 0)
            .expect("low-rolled +Spirit Amulet must emit exact Divine tip");
        assert_eq!(
            tip_amu,
            "Spirit roll +47 is below max [+47..+50] — 25% per Divine Orb to hit +50 Spirit (avg 4.0d)!"
        );

        // Max-rolled or fractured +Spirit emits no Divine tip
        let amu_max = amu_txt.replace("+47(47-50) to Spirit", "+50(47-50) to Spirit");
        let parsed_max = parse_poe2_item(&amu_max, &pdb).expect("parse max Spirit Amulet");
        let (_, meta_max) = state_from_parsed(&parsed_max);
        assert!(compute_divine_tip(&parsed_max, &meta_max, 0).is_none());

        let amu_frac = amu_txt.replace(
            "{ Prefix Modifier \"Duchess'\" (Tier: 1) }",
            "{ Fractured Prefix Modifier \"Duchess'\" (Tier: 1) }",
        );
        let parsed_frac = parse_poe2_item(&amu_frac, &pdb).expect("parse fractured Spirit Amulet");
        let (_, meta_frac) = state_from_parsed(&parsed_frac);
        assert!(compute_divine_tip(&parsed_frac, &meta_frac, 0).is_none());

        // 3. Sceptre with unfractured +Spirit range
        let scep_txt = "\
Item Class: Sceptres
Rarity: Rare
Brimstone Gavel
Rattling Sceptre
--------
Spirit: 100
Item Level: 82
--------
{ Prefix Modifier \"Lordly\" (Tier: 1) }
+47(47-50) to Spirit";
        let parsed_scep = parse_poe2_item(scep_txt, &pdb).expect("parse Sceptre");
        let (_, meta_scep) = state_from_parsed(&parsed_scep);
        let tip_scep = compute_divine_tip(&parsed_scep, &meta_scep, 0)
            .expect("Sceptre +Spirit roll range must emit Divine tip");
        assert!(tip_scep.contains("25% per Divine Orb to hit +50 Spirit"));
    }

    #[test]
    fn compute_divine_tip_attack_weapon_phys_dps_and_no_es_warnings() {
        let pdb = Poe2Db::empty();
        let bow_txt = "\
Item Class: Bows
Rarity: Rare
Gale String
Gemini Bow
--------
Quality: +20% (augmented)
Physical Damage: 190-350 (augmented)
Attacks per Second: 1.50 (augmented)
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Tyrannical\" (Tier: 1) }
155(155-169)% increased Physical Damage
{ Prefix Modifier \"Flaring\" (Tier: 1) }
Adds 21(21-29) to 41(41-54) Physical Damage
{ Suffix Modifier \"of Celebration\" (Tier: 1) }
20(20-25)% increased Attack Speed";
        let parsed_bow = parse_poe2_item(bow_txt, &pdb).expect("parse Bow");
        let (_, meta_bow) = state_from_parsed(&parsed_bow);
        assert!(is_attack_weapon_slot(meta_bow.slot_id));

        let tip_bow = compute_divine_tip(&parsed_bow, &meta_bow, 0)
            .expect("low-rolled Phys Bow must emit Divine DPS tip");
        assert!(
            tip_bow.contains("Phys roll")
                && tip_bow.contains("DPS is below ceiling")
                && tip_bow.contains("+5%+"),
            "unexpected Attack Weapon Divine tip: {tip_bow}"
        );

        // build_es_hiding_warnings must never fire on attack weapons or non-ES bases
        let mut fake_parsed = parsed_bow.clone();
        fake_parsed.energy_shield = 100;
        fake_parsed.quality = 0;
        assert!(build_es_hiding_warnings(&fake_parsed, &meta_bow, 400, None).is_empty());

        let mut non_es_meta = meta_bow;
        non_es_meta.slot_id = poe2_craft_solver::state::SLOT_RING;
        non_es_meta.base_es = 0;
        fake_parsed.slot_key = "Ring".into();
        assert!(build_es_hiding_warnings(&fake_parsed, &non_es_meta, 400, None).is_empty());
    }

    #[test]
    fn compute_divine_tip_with_ev_suppresses_negative_ev_zero_div_items() {
        let bricked_focus = "\
Item Class: Foci
Rarity: Rare
Doom Chant
Sacred Focus
--------
Energy Shield: 291 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Cobalt\" (Tier: 3) — Mana }
+109(105-124) to maximum Mana
{ Fractured Prefix Modifier \"Unassailable\" (Tier: 1) — Defences, Energy Shield }
98(92-100)% increased Energy Shield
{ Prefix Modifier \"Pulsing\" (Tier: 3) — Defences, Energy Shield }
+61(61-73) to maximum Energy Shield
{ Suffix Modifier \"of the Furnace\" (Tier: 3) — Elemental, Fire, Resistance }
+31(31-35)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+42(41-45)% to Cold Resistance
{ Suffix Modifier \"of Finesse\" (Tier: 1) — Caster, Speed }
26(25-27)% increased Cast Speed
--------
Fractured Item";
        let pdb = poe2_craft_solver::poe2db::Poe2Db::empty();
        let parsed = parse_poe2_item(bricked_focus, &pdb).expect("parse Doom Chant");
        let (root, meta) = state_from_parsed(&parsed);
        let proj_es = projected_es(&root, &meta, false);
        assert!(
            compute_divine_tip(&parsed, &meta, proj_es).is_some(),
            "Raw roll range check should detect ES roll below ceiling"
        );
        // On a 0.00d bricked Focus whose ceiling ES is also 0.00d, +EV gate MUST suppress the DIVINE tip!
        let zero_eval = |_s: &poe2_craft_solver::CraftState, _m: &poe2_craft_solver::ItemMeta| 0.0;
        assert!(
            compute_divine_tip_with_ev(&parsed, &meta, proj_es, 0.0, &zero_eval).is_none(),
            "DIVINE tip MUST be suppressed when ceiling_val_d - current_val_d <= avg_div"
        );
        // When ceiling ES adds +15d upside (> avg_div ~2.6d), +EV gate MUST preserve the DIVINE tip!
        let jackpot_eval = |_s: &poe2_craft_solver::CraftState, _m: &poe2_craft_solver::ItemMeta| 25.0;
        assert!(
            compute_divine_tip_with_ev(&parsed, &meta, proj_es, 10.0, &jackpot_eval).is_some(),
            "DIVINE tip MUST fire when ceiling_val_d - current_val_d > avg_div"
        );
    }

    #[test]
    fn inv_20_crossbow_grenade_live_surface_and_stacked_forgemark() {
        use poe2_craft_solver::solver::{ACT_HIDE_2X_P, SolverPrices, transitions};
        use poe2_craft_solver::state::{
            FAM_BOW_PROJ_DMG, FAM_FLAT_ELE, FAM_PROJ_LVL, FLG_FRAC, mod_fam, mod_flags, mod_tier,
            mod_val,
        };
        use poe2_merchant::live_surface::{
            LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, SurfaceListing,
        };

        const DREAD_CORE: &str = concat!(
            "Item Class: Crossbows\n",
            "Rarity: Rare\n",
            "Dread Core\n",
            "Desolate Crossbow\n",
            "--------\n",
            "Physical Damage: 47-146 (augmented)\n",
            "Elemental Damage: 111-167 (cold), 5-97 (lightning)\n",
            "Critical Hit Chance: 5.00%\n",
            "Attacks per Second: 1.55\n",
            "Reload Time: 1.00\n",
            "--------\n",
            "Requires: Level 75, 89 Str, 89 Dex\n",
            "--------\n",
            "Sockets: S S \n",
            "--------\n",
            "Item Level: 82\n",
            "--------\n",
            "{ Implicit Modifier }\n",
            "20(15-25)% increased Cooldown Recovery Rate\n",
            "--------\n",
            "{ Prefix Modifier \"Crystalising\" (Tier: 1) — Damage, Elemental, Cold, Attack }\n",
            "Adds 111(102-114) to 167(154-173) Cold Damage\n",
            "{ Prefix Modifier \"Gleaming\" (Tier: 5) — Damage, Physical, Attack }\n",
            "Adds 19(13-20) to 33(23-34) Physical Damage\n",
            "{ Prefix Modifier \"Arcing\" (Tier: 5) — Damage, Elemental, Lightning, Attack }\n",
            "Adds 5(1-6) to 97(85-112) Lightning Damage\n",
            "{ Suffix Modifier \"of the Leviathan\" (Tier: 2) — Attribute }\n",
            "+30(28-30) to Strength\n",
            "{ Suffix Modifier \"of the Sniper\" (Tier: 1) }\n",
            "+5 to Level of all Projectile Skills\n",
            "{ Desecrated Suffix Modifier \"of Amanamu\" (Tier: 1) }\n",
            "Grenades have 16(15-25)% chance to activate a second time\n",
        );

        let pdb_json = r#"{
          "Crossbow": {
            "prefix": [
              {
                "family": "LocalPhysicalDamagePercent",
                "tags": ["damage", "physical", "attack"],
                "tiers": [
                  {"ilvl": 82, "weight": 200, "str": "(155-169)% increased Physical Damage"},
                  {"ilvl": 73, "weight": 350, "str": "(135-154)% increased Physical Damage"},
                  {"ilvl": 60, "weight": 550, "str": "(110-134)% increased Physical Damage"},
                  {"ilvl": 46, "weight": 800, "str": "(85-109)% increased Physical Damage"}
                ]
              },
              {
                "family": "PhysicalDamage",
                "tags": ["damage", "physical", "attack"],
                "tiers": [
                  {"ilvl": 77, "weight": 400, "str": "Adds (40-54) to (72-92) Physical Damage"},
                  {"ilvl": 65, "weight": 600, "str": "Adds (31-42) to (55-71) Physical Damage"},
                  {"ilvl": 46, "weight": 1000, "str": "Adds (13-20) to (23-34) Physical Damage"}
                ]
              },
              {
                "family": "FireDamage",
                "tags": ["damage", "elemental", "fire", "attack"],
                "tiers": [
                  {"ilvl": 79, "weight": 400, "str": "Adds (112-135) to (172-205) Fire Damage"},
                  {"ilvl": 67, "weight": 600, "str": "Adds (88-108) to (135-165) Fire Damage"},
                  {"ilvl": 45, "weight": 1000, "str": "Adds (45-62) to (72-95) Fire Damage"}
                ]
              },
              {
                "family": "LightningDamage",
                "tags": ["damage", "elemental", "lightning", "attack"],
                "tiers": [
                  {"ilvl": 79, "weight": 400, "str": "Adds (15-25) to (220-265) Lightning Damage"},
                  {"ilvl": 45, "weight": 1000, "str": "Adds (1-6) to (85-112) Lightning Damage"}
                ]
              },
              {
                "family": "IncreasedAccuracy",
                "tags": ["attack"],
                "tiers": [
                  {"ilvl": 40, "weight": 1200, "str": "+250 to Accuracy Rating"}
                ]
              }
            ],
            "suffix": [
              {
                "family": "AttackSpeed",
                "tags": ["attack", "speed"],
                "tiers": [
                  {"ilvl": 77, "weight": 600, "str": "(16-19)% increased Attack Speed"}
                ]
              },
              {
                "family": "Strength",
                "tags": ["attribute"],
                "tiers": [
                  {"ilvl": 66, "weight": 1000, "str": "+(28-30) to Strength"}
                ]
              }
            ]
          }
        }"#;
        let pdb = Poe2Db::load_from_str(pdb_json).expect("parse Crossbow poe2db");
        let parsed = parse_poe2_item(DREAD_CORE, &pdb).expect("parse Dread Core");
        let (root, meta) = state_from_parsed(&parsed);

        // 0. Q0% 2S Dread Core projects Q20% + 2x Greater Iron (~539 DPS, not raw 444 or 474)
        let (proj_dps, _, _) = projected_defences(&root, &meta, false);
        assert!(
            (535..=545).contains(&proj_dps),
            "Q0% 2S Dread Core must project Q20 + 2x Greater Iron (~539 DPS), got {proj_dps}"
        );

        // 1. Live Crossbow surface matching + valuation (offline fixture mirroring live_surface_crossbow.json)
        let mk_xb = |id: &str, dps: f64, flat_gr: f64, eff: f64, price: f64, q: &str| SurfaceListing {
            id: id.into(),
            name: format!("Core {id}"),
            base_type: "Siege Crossbow".into(),
            ilvl: 82,
            sockets: 2,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false, // Intentionally false to test source_query.contains("desec") stratification (and verify non-grenade flat_atk_dmg does NOT false-positive!)
            listed_es: dps,
            proj_es: dps,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 25.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 5,
            cast_speed: 0.0,
            atk_speed: 15.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: flat_gr,
            spirit: 0.0,
            quality: 20,
            eff_res_score: eff,
            fractured: false,
            crafted: false,
            desecrated: true,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.0}d"),
            indexed_utc: String::new(),
            key_stats: format!("{dps:.0} DPS · i82 · +5 to Level of all Projectile Skills"),
            source_query: q.into(),
            ..Default::default()
        };
        let surface = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Crossbow".into(),
            slot_id: meta.slot_id,
            fetched_at_utc: "2026-12-21T23:00:00Z".into(),
            fetched_at_epoch_s: 1_797_894_000,
            chaos_per_div: 28.0,
            ex_per_div: 350.0,
            queries: Vec::new(),
            listings: vec![
                mk_xb("snipe", 496.0, 60.0, 72.0, 1.0, "xb_2s_dps450_proj5"),
                mk_xb("d1", 606.0, 0.0, 10.0, 25.0, "xb_2s_dps600_proj5_desec"),
                mk_xb("p1", 611.0, 66.0, 91.0, 5.0, "xb_2s_dps600_proj5"),
                mk_xb("d2", 617.0, 0.0, 27.0, 21.0, "xb_2s_dps600_proj5_desec"),
                mk_xb("p2", 617.0, 63.0, 63.0, 7.0, "xb_2s_dps600_proj5"),
                mk_xb("d3", 651.0, 75.0, 104.0, 23.0, "xb_2s_dps600_proj5_desec"),
                mk_xb("p3", 666.0, 48.0, 73.0, 13.0, "xb_2s_dps600_proj5"),
                mk_xb("d4", 673.0, 51.0, 78.0, 25.0, "xb_2s_dps600_proj5_desec"),
                mk_xb("d5", 682.0, 72.0, 99.0, 25.0, "xb_2s_dps600_proj5_desec"),
                mk_xb("d6", 720.0, 75.0, 102.0, 23.0, "xb_2s_dps600_proj5_desec"),
                mk_xb("h1", 801.0, 66.0, 93.0, 66.0, "xb_2s_dps750_proj5"),
                mk_xb("h2", 828.0, 75.0, 100.0, 105.0, "xb_2s_dps750_proj5"),
            ],
            clean_base_floor_by_base: Default::default(),
            ..Default::default()
        };
        let valuator = LiveSurfaceValuator::from_surface(surface);
        assert!(valuator.covers_item(&meta));
        let comps = valuator.matching_comps(&root, &meta, 5);
        assert!(
            !comps.is_empty(),
            "Dread Core must match live Crossbow comps (got 0)"
        );

        let prices = SolverPrices::test_fixture();
        let mut eng = CraftSolverEngine::from_parts(None, pdb.clone(), prices.clone());
        let rep = eng
            .solve_item_with_valuator(DREAD_CORE, 3, &valuator)
            .expect("solve Dread Core with live surface");
        assert!(
            rep.current_value_d >= 10.0 && rep.current_value_d <= 19.0,
            "Dread Core (~539 proj DPS, +5 Proj, Double Grenade) must value realistically in the Grenade stratum (~12-18d, unpolluted by 5-7d non-grenade comps), got {:.2}d",
            rep.current_value_d
        );

        // 2. Stacked 2x Sanguine Iron action generated, priced at exact 2x Sanguine Iron cost,
        //    names BOTH T5 Phys + T5 Light targets, and preserves T1 Cold / +5 Proj / Double Grenade at 0% risk!
        let fm2 = rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "HIDE_2X_P" && m.short_name == "2x Sanguine Iron")
            .expect("2x Sanguine Iron stacked Forgemark action must be emitted on Dread Core");
        let fm1 = rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "HIDE_35" && m.short_name == "Sanguine Iron")
            .expect("1x Sanguine Iron action must also be present");
        assert!(
            (fm2.cost_d - 2.0 * fm1.cost_d).abs() < 0.02,
            "2x Sanguine Iron cost ({:.3}d) must equal 2x 1x Sanguine Iron cost ({:.3}d)",
            fm2.cost_d,
            fm1.cost_d
        );
        assert!(
            fm2.target_mod_text.contains("Physical Damage")
                && fm2.target_mod_text.contains("Lightning Damage"),
            "2x Sanguine Iron must name both bad prefixes, got '{}'",
            fm2.target_mod_text
        );
        assert!(
            fm2.ev_d > rep.current_value_d,
            "2x Sanguine Iron EV ({:.2}d) should beat Sell As-Is ({:.2}d) on Dread Core",
            fm2.ev_d,
            rep.current_value_d
        );

        // Verify transition invariant: 0% risk to T1 Cold, +5 Proj, Double Grenade, and fractures both newly unveiled prefixes!
        let (pools, _) = pdb.build_mod_pools("Crossbow", 82);
        let mut acts = Vec::new();
        poe2_craft_solver::solver::legal_actions_with_pools(
            &root,
            &meta,
            &prices,
            Some(&pools),
            &mut acts,
        );
        let act_2x = acts
            .iter()
            .copied()
            .find(|a| a.kind == ACT_HIDE_2X_P && !a.grade_perfect)
            .expect("ACT_HIDE_2X_P must be in legal_actions");
        let mut pbuf = Vec::new();
        let mut pbuf2 = Vec::new();
        let mut trans = Vec::new();
        transitions(&root, &act_2x, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert!(!trans.is_empty(), "2x Sanguine Iron transitions must be non-empty");
        let sum_p: f64 = trans.iter().map(|&(p, _)| p).sum();
        assert!(
            (sum_p - 1.0).abs() < 1e-4,
            "2x Sanguine Iron probabilities must sum to 1.0, got {sum_p}"
        );
        for &(_, ns) in &trans {
            let mut has_t1_cold = false;
            let mut has_proj5 = false;
            let mut has_grenade = false;
            let mut frac_prefix_cnt = 0usize;
            for i in 0..(ns.len as usize) {
                let m = ns.mods[i];
                if mod_fam(m) == FAM_FLAT_ELE && mod_tier(m) == 1 && (mod_flags(m) & FLG_FRAC) == 0 {
                    has_t1_cold = true;
                }
                if mod_fam(m) == FAM_PROJ_LVL && mod_val(m) >= 5 {
                    has_proj5 = true;
                }
                if mod_fam(m) == FAM_BOW_PROJ_DMG && mod_val(m) >= 45 {
                    has_grenade = true;
                }
                if poe2_craft_solver::state::mod_side(m) == 0 && (mod_flags(m) & FLG_FRAC) != 0 {
                    frac_prefix_cnt += 1;
                }
            }
            assert!(has_t1_cold, "2x Sanguine Iron must preserve T1 Cold at 0% risk");
            assert!(has_proj5, "2x Sanguine Iron must preserve +5 Proj Skills at 0% risk");
            assert!(has_grenade, "2x Sanguine Iron must preserve Double Grenade at 0% risk");
            assert_eq!(
                frac_prefix_cnt, 2,
                "Single Reveal of 2x Sanguine Iron must fracture BOTH new prefixes"
            );
        }

        // 3. Weapon advise terminal output prints DPS everywhere (never "ES proj" or " ES)")
        let top = rep.ranked_lines.first().expect("non-empty ranked_lines");
        let (steps, hit_s, miss_s, branches) =
            summarize_hit_miss(top, rep.current_value_d, prices.cpd, meta.sockets, &parsed.slot_key);
        let mut advise = dummy_report();
        advise.item_name = parsed.name;
        advise.base_type = parsed.base_type;
        advise.slot_key = parsed.slot_key;
        advise.ilvl = meta.ilvl;
        advise.quality = meta.actual_quality;
        advise.sockets = meta.actual_sockets;
        advise.projected_dps = Some(proj_dps as f64);
        advise.verdict_kind = top.kind.clone();
        advise.verdict_move_id = canonical_move_id(top);
        advise.verdict_move = top.short_name.clone();
        advise.verdict_action = top.action.clone();
        advise.verdict_badge = top.badge.clone();
        advise.target_slot = top.target_slot_id.clone();
        advise.target_mod = top.target_mod_text.clone();
        advise.plan_steps = steps;
        advise.cost_d = top.cost_d;
        advise.ev_d = top.ev_d;
        advise.net_d = top.gain_d;
        advise.sell_as_is_d = rep.current_value_d;
        advise.hit_summary = hit_s;
        advise.miss_summary = miss_s;
        advise.branches = branches;
        advise.live_comps = comps;
        advise.surface_used = true;

        let rendered = format_advise_terminal(&advise);
        assert!(
            rendered.contains("DPS:    539 DPS proj (Q20 + 2S runes)")
                || rendered.contains("DPS proj (Q20 + 2S runes)"),
            "expected projected weapon DPS header, got:\n{rendered}"
        );
        assert!(
            rendered.contains("LIVE COMPS (Trade2 Surface):") && rendered.contains(" DPS ("),
            "Crossbow LIVE COMPS must print DPS, got:\n{rendered}"
        );
        assert!(
            !rendered.contains("ES proj") && !rendered.contains(" ES)"),
            "Crossbow advise output must NEVER print 'ES proj' or ' ES)', got:\n{rendered}"
        );
    }

    #[test]
    fn format_advise_terminal_human_age_stale_extrap_and_1indexed_target() {
        let mut rep = dummy_report();
        rep.item_name = "Storm Stride".into();
        rep.base_type = "Sekhema Sandals".into();
        rep.slot_key = "Boots (INT)".into();
        rep.verdict_kind = "HIDE_2X_P".into();
        rep.verdict_move = "2x Sanguine Iron".into();
        rep.verdict_badge = "2x VEIL".into();
        rep.target_slot = "P2 + P3".into();
        rep.target_mod = "+12 Mana + +8 Life".into();
        rep.surface_used = true;
        rep.surface_age_secs = Some(23_400); // 6.5h > 6h stale
        let out_stale = format_advise_terminal(&rep);
        assert!(out_stale.contains("Click: P2 + P3 (+12 Mana + +8 Life)"), "got:\n{out_stale}");
        assert!(out_stale.contains("6.5h old [STALE]"), "got:\n{out_stale}");
        assert!(out_stale.contains("0 local matches · Extrap"), "got:\n{out_stale}");

        rep.surface_age_secs = Some(840); // 14m old
        let out_fresh = format_advise_terminal(&rep);
        assert!(out_fresh.contains("14m old"), "got:\n{out_fresh}");
        assert!(!out_fresh.contains("[STALE]"), "got:\n{out_fresh}");
    }

    #[test]
    fn advise_trade2_json_behemoth_grip_blocks_horror_and_emits_fractured_warning() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "pcb-advise-behemoth-grip-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let json_path = tmp_dir.join("behemoth_grip.json");
        let state_dir = tmp_dir.join("state");
        let data_dir = tmp_dir.join("data");
        std::fs::create_dir_all(&state_dir).expect("create state dir");
        std::fs::create_dir_all(&data_dir).expect("create data dir");

        let entry = serde_json::json!({
            "id": "behemoth-grip-cli-test",
            "listing": {
                "price": { "type": "~price", "amount": 4, "currency": "divine" }
            },
            "item": {
                "ilvl": 82,
                "frameType": 2,
                "rarity": "Rare",
                "name": "Behemoth Grip",
                "typeLine": "Vaal Gloves",
                "baseType": "Vaal Gloves",
                "fractured": true,
                "corrupted": false,
                "identified": true,
                "sockets": [{ "group": 0 }, { "group": 1 }],
                "properties": [
                    { "name": "Quality", "values": [["+20%", 1]] },
                    { "name": "Energy Shield", "values": [["245", 1]] }
                ],
                "explicitMods": [
                    {
                        "description": "+48 to maximum Energy Shield",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "Incandescent", "tier": "P1", "flags": {} }]
                    },
                    {
                        "description": "95% increased Energy Shield",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "Unassailable", "tier": "P1", "flags": {} }]
                    },
                    {
                        "description": "+33% to Cold Resistance",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "of the Walrus", "tier": "S2", "flags": { "fractured": true } }]
                    },
                    {
                        "description": "+34% to Lightning Resistance",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "of the Tempest", "tier": "S2", "flags": { "fractured": true } }]
                    },
                    {
                        "description": "+25 to Intelligence",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "of the Genius", "tier": "S2", "flags": { "fractured": true } }]
                    }
                ],
                "extended": { "category": "armour", "subcategories": ["gloves"] }
            }
        });
        std::fs::write(&json_path, serde_json::to_string_pretty(&entry).unwrap())
            .expect("write Behemoth Grip JSON");

        write_sample_poe2db(&data_dir);
        let args = AdviseArgs {
            file: None,
            trade2_json: Some(json_path.clone()),
            stdin: false,
            clipboard: false,
            league: Some("Conquerors of Wraeclast".into()),
            depth: 3,
            warm: false,
            no_warm: true,
            no_log: true,
            min_net: 0.0,
            json: true,
        };
        let out = run_advise(&args, "Conquerors of Wraeclast", &state_dir, &data_dir)
            .expect("run_advise --trade2-json on Behemoth Grip");
        let rep: AdviseReport = serde_json::from_str(&out).expect("parse AdviseReport JSON");
        assert_eq!(rep.item_name, "Behemoth Grip");
        assert_eq!(rep.base_type, "Vaal Gloves");
        assert_eq!(rep.slot_key, "Gloves (INT)");
        assert_eq!(rep.sockets, 2);
        assert_eq!(rep.prefixes, 2);
        assert_eq!(rep.suffixes, 3);
        assert!(rep.flags.fractured);
        assert!(
            rep.projected_es_with_horror.is_none(),
            "3/3 fractured suffixes must NOT project ES with Horror"
        );
        assert!(
            !rep.warnings
                .iter()
                .any(|w| w.contains("needs NO Dextral Crystallisation")),
            "bogus 'needs NO Dextral Crystallisation' warning leaked: {:?}",
            rep.warnings
        );
        assert!(
            rep.warnings.iter().any(|w| w
                == "3/3 Suffixes Fractured — Essence of Horror / Suffix Essences are impossible!"),
            "expected fractured-suffixes warning, got: {:?}",
            rep.warnings
        );
        assert_ne!(
            rep.verdict_move_id, "essence_horror",
            "Essence of Horror must NEVER be the verdict on 3/3 fractured suffixes"
        );
        assert!(
            !rep.alternatives
                .iter()
                .any(|a| a.move_id == "essence_horror"),
            "Essence of Horror must NEVER appear in alternatives on 3/3 fractured suffixes: {:?}",
            rep.alternatives
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn advise_min_net_promotes_sell_as_is_and_emits_note_and_runner_up() {
        // Test AdviseReport + terminal formatting with min_net_note & #2 skipped craft
        let mut rep = dummy_report();
        rep.item_name = "Dread Stride".into();
        rep.base_type = "Sekhema Sandals".into();
        rep.slot_key = "Boots (INT)".into();
        rep.ilvl = 66;
        rep.verdict_kind = "STOP".into();
        rep.verdict_move_id = "sell_as_is".into();
        rep.verdict_move = "Sell As-Is".into();
        rep.min_net_note = Some("Best craft +0.15d < 1.0d min (2x Incurable Hide)".into());
        rep.min_net_skipped = Some(poe2_craft_solver::MinCraftNetSkipped {
            min_net_div: 1.0,
            skipped_move: "2x Incurable Hide".into(),
            skipped_net_div: 0.15,
            note: "Best craft +0.15d < 1.0d min (2x Incurable Hide)".into(),
            hud_note: "Best craft +0.15d < 1.0d min".into(),
        });
        rep.alternatives = vec![AdviseAlternative {
            rank: 2,
            move_id: "forgemark_2x_prefix".into(),
            short_name: "2x Incurable Hide".into(),
            action: "2x Incurable Hide".into(),
            badge: "2x VEIL".into(),
            target_mod: "+12 Mana + +8 Life".into(),
            cost_d: 0.70,
            ev_d: 10.15,
            net_d: 0.15,
        }];
        let rendered = format_advise_terminal(&rep);
        assert!(rendered.contains("VERDICT: STOP & LIST"), "got:\n{rendered}");
        assert!(
            rendered.contains("Note: Best craft +0.15d < 1.0d min (2x Incurable Hide)"),
            "expected min_net note in terminal output, got:\n{rendered}"
        );
        assert!(
            rendered.contains("#2 2x Incurable Hide"),
            "expected skipped move as #2 alternative, got:\n{rendered}"
        );

        // End-to-end run_advise with --min-net 0.0 vs --min-net 999.0 on a craftable item
        let tmp_dir = std::env::temp_dir().join(format!(
            "pcb-advise-min-net-e2e-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let item_path = tmp_dir.join("boot.txt");
        let state_dir = tmp_dir.join("state");
        let data_dir = tmp_dir.join("data");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        write_sample_poe2db(&data_dir);
        std::fs::write(
            &item_path,
            "Item Class: Boots\nRarity: Rare\nGrim Tread\nSekhema Sandals\n--------\nQuality: +20% (augmented)\nEnergy Shield: 242 (augmented)\n--------\nSockets: S S\n--------\nItem Level: 82\n--------\n35% increased Movement Speed\n+48 to maximum Energy Shield\n88% increased Energy Shield\n+38% to Fire Resistance\n+14 to Stun Threshold\n",
        )
        .unwrap();

        let mk_args = |min_net: f64| AdviseArgs {
            file: Some(item_path.clone()),
            trade2_json: None,
            stdin: false,
            clipboard: false,
            league: Some("Standard".into()),
            depth: 2,
            warm: false,
            no_warm: true,
            no_log: true,
            min_net,
            json: true,
        };
        let out0 = run_advise(&mk_args(0.0), "Standard", &state_dir, &data_dir).unwrap();
        let rep0: AdviseReport = serde_json::from_str(&out0).unwrap();
        assert!(rep0.min_net_note.is_none());

        let out_hi = run_advise(&mk_args(999.0), "Standard", &state_dir, &data_dir).unwrap();
        let rep_hi: AdviseReport = serde_json::from_str(&out_hi).unwrap();
        if rep0.verdict_kind != "STOP" {
            assert_eq!(rep_hi.verdict_kind, "STOP");
            assert_eq!(rep_hi.verdict_move, "Sell As-Is");
            assert!(rep_hi.min_net_note.as_deref().is_some_and(|n| n.contains("< 999.0d min")));
            assert_eq!(
                rep_hi.alternatives.first().map(|a| a.short_name.as_str()),
                Some(rep0.verdict_move.as_str())
            );
        }
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn warm_surface_report_serializes_completeness_fields() {
        let rep = WarmSurfaceReport {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            fetched_at_utc: "2026-12-24T00:00:00Z".into(),
            complete: false,
            missing_tags_count: 3,
            total_listings: 45,
            clean_base_floor_div: 0.5,
            horror_discount_ratio: 0.72,
            strata: Vec::new(),
            path: "live_surface_boots_int.json".into(),
            elapsed_ms: 120.5,
        };
        let v: serde_json::Value = serde_json::to_value(&rep).unwrap();
        assert_eq!(v["complete"], false);
        assert_eq!(v["missing_tags_count"], 3);
    }

    #[test]
    fn format_advise_terminal_prints_reliability_and_range_for_live_comps_and_uncovered_slots() {
        let mut uncovered = dummy_report();
        uncovered.slot_key = "Spear".into();
        uncovered.surface_used = false;
        let uncovered_out = format_advise_terminal(&uncovered);
        assert!(
            uncovered_out.contains("Reliability: Low"),
            "uncovered slot must show Reliability: Low, got:\n{uncovered_out}"
        );

        let mut covered = dummy_report();
        covered.slot_key = "Boots (INT)".into();
        covered.surface_used = true;
        covered.comp_reliability = PriceReliability::High;
        covered.live_comps = vec![
            SurfaceCompMatch {
                id: "c1".into(),
                name: "Storm Stride".into(),
                base_type: "Sekhema Sandals".into(),
                price_label: "12d".into(),
                price_div: 12.0,
                listed_es: 220.0,
                proj_es: 220.0,
                ms: 35,
                sockets: 2,
                has_horror: false,
                eff_res_score: 60.0,
                minion_skills: 0,
                spell_skills: 0,
                key_stats: "220 ES".into(),
            },
            SurfaceCompMatch {
                id: "c2".into(),
                name: "Gale Tread".into(),
                base_type: "Sekhema Sandals".into(),
                price_label: "16d".into(),
                price_div: 16.0,
                listed_es: 240.0,
                proj_es: 240.0,
                ms: 35,
                sockets: 2,
                has_horror: false,
                eff_res_score: 70.0,
                minion_skills: 0,
                spell_skills: 0,
                key_stats: "240 ES".into(),
            },
        ];
        let covered_out = format_advise_terminal(&covered);
        assert!(
            covered_out.contains("Reliability: High | Range 12.00d–16.00d"),
            "live comps header must show Reliability and Range, got:\n{covered_out}"
        );
    }
}
