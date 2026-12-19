//! `pcb advise` & `pcb warm-surface`: Fast (`< 150ms` cached) multi-step crafting advisor
//! powered by Depth-3/4 Rust Expectimax + Live Trade2 Slot Surface (`live_surface_<slot>.json`).

use crate::craft_solve::{
    ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book,
};
use anyhow::{Context, Result};
use chrono::Utc;
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::state::{FAM_HORROR, FLG_CRAFTED, SLOT_BOOTS, pack_mod};
use poe2_craft_solver::{
    CraftSolverEngine, DEFAULT_SOLVE_DEPTH, ParsedItem, RankedMove, SolveReport,
    is_attack_weapon_slot, projected_es, state_from_parsed,
};
use poe2_merchant::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftHistoryAlt, CraftHistoryRecord, LIVE_SURFACE_TTL_SECS,
    LiveSurfaceValuator, OutcomeBranch, StratumSummary, SurfaceCompMatch, append_history_record,
    craft_history_path, format_listable_price, hash_item_text, is_craftable_clipboard_item,
    is_live_surface_supported, live_surface_path, load_fresh_live_surface, load_live_surface,
    summarize_move_outcomes, warm_slot_surface,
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
    #[arg(long, conflicts_with_all = ["stdin", "clipboard"])]
    pub file: Option<PathBuf>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub divine_tip: Option<String>,
    #[serde(default)]
    pub branches: Vec<OutcomeBranch>,
    pub live_comps: Vec<SurfaceCompMatch>,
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
        "CHAOS_1C" | "CHAOS_LOOP" => "chaos_1c".into(),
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
    proj_es: i32,
    proj_es_horror: Option<i32>,
) -> Vec<String> {
    let mut out = Vec::new();
    if parsed.corrupted || is_attack_weapon_slot(poe2_craft_solver::slot_key_to_id(&parsed.slot_key))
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
        })
        .collect();
    let missing_q = parsed.quality < 20;
    let missing_runes = parsed.filled_rune_sockets < parsed.sockets.max(1);
    let delta_es = proj_es - parsed.energy_shield;
    if (!non_es_runes.is_empty() || missing_q || missing_runes) && delta_es >= 25 {
        let mut reasons: Vec<String> = Vec::new();
        if missing_q {
            reasons.push(format!("Q{}%", parsed.quality));
        }
        if !non_es_runes.is_empty() {
            reasons.push(format!("non-ES runes ({})", non_es_runes.join(", ")));
        } else if missing_runes {
            let eff_s = parsed.sockets.max(1);
            reasons.push(format!(
                "{}/{} empty rune socket(s)",
                eff_s.saturating_sub(parsed.filled_rune_sockets),
                eff_s
            ));
        }
        let horror_part = match proj_es_horror {
            Some(he) if he > proj_es => format!(" ({he} ES w/ Horror)"),
            _ => String::new(),
        };
        out.push(format!(
            "{} hide true {} ES{} as {} ES — finish with Q20 + {}× Greater Iron Rune!",
            reasons.join(" + "),
            proj_es,
            horror_part,
            parsed.energy_shield,
            parsed.sockets.max(1)
        ));
    }
    out
}

fn summarize_hit_miss(
    mv: &RankedMove,
    sell_as_is_d: f64,
    cpd: f64,
    sockets: u8,
) -> (Vec<String>, String, String, Vec<OutcomeBranch>) {
    let summary = summarize_move_outcomes(mv, sell_as_is_d, cpd, sockets);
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
    let surface = warm_slot_surface(
        &args.slot,
        league,
        &league_dir,
        prices.cpd,
        prices.ex_per_div,
        args.force,
    )?;
    let valuator = LiveSurfaceValuator::from_surface(surface.clone());
    let report = WarmSurfaceReport {
        league: surface.league.clone(),
        slot_key: surface.slot_key.clone(),
        fetched_at_utc: surface.fetched_at_utc.clone(),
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
    let _ = writeln!(
        out,
        "=== Warm Live Trade2 Surface: {} ({}) [{:.0}ms] ===",
        report.slot_key, report.league, report.elapsed_ms
    );
    let _ = writeln!(
        out,
        "Listings: {} unique | Base Floor: {:.2}d | NO-Horror/Horror Ratio: {:.2}x | Fetched: {}",
        report.total_listings,
        report.clean_base_floor_div,
        report.horror_discount_ratio,
        report.fetched_at_utc
    );
    let _ = writeln!(out, "Cache:    {}", report.path);
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "  {:<24} {:>5}  {:>11}  {:>8}  {:>8}",
        "Stratum", "Count", "Proj ES", "Fast q25", "Fair Med"
    );
    let _ = writeln!(out, "  {}", "-".repeat(64));
    for s in &report.strata {
        let _ = writeln!(
            out,
            "  {:<24} {:>5}  {:>4}..{:<4} ES  {:>7.2}d  {:>7.2}d",
            s.label, s.count, s.min_es, s.max_es, s.q25_div, s.median_div
        );
    }
    Ok(out)
}

/// Execute `pcb advise` (`< 150ms` cached with Live Trade2 Slot Surface + Depth-3/4 Expectimax).
pub fn run_advise(
    args: &AdviseArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let t0 = Instant::now();
    let input = if let Some(ref path) = args.file {
        ItemInputSource::File(path.clone())
    } else if args.stdin {
        ItemInputSource::Stdin
    } else if args.clipboard {
        ItemInputSource::Clipboard
    } else {
        ItemInputSource::Auto
    };
    let item_text = read_item_text(&input)?;

    let gbdt_path = resolve_solver_artifact(state_dir, data_dir, league, "eval_trees_1_0.bin");
    let poe2db_path = resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json");
    let mut engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());

    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_cached_book(league);
    let prices = solver_prices_from_book(&book);
    engine.set_prices(prices.clone());

    let parsed = engine
        .parse_item(&item_text)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (root, meta) = state_from_parsed(&parsed);

    let league_dir = league_state_dir(state_dir, league);
    let surf_path = live_surface_path(&league_dir, &parsed.slot_key);
    let now_s = now_epoch_secs();

    // Load fresh surface (<2ms), or auto-warm if supported & requested, falling back smoothly to stale cache
    let surface_opt = if args.warm {
        warm_slot_surface(
            &parsed.slot_key,
            league,
            &league_dir,
            prices.cpd,
            prices.ex_per_div,
            true,
        )
        .ok()
        .or_else(|| load_live_surface(&surf_path))
    } else if let Some(fresh) = load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS) {
        Some(fresh)
    } else if !args.no_warm
        && is_live_surface_supported(&parsed.slot_key)
        && (meta.slot_id != SLOT_BOOTS || meta.sockets >= 2)
    {
        warm_slot_surface(
            &parsed.slot_key,
            league,
            &league_dir,
            prices.cpd,
            prices.ex_per_div,
            false,
        )
        .ok()
        .or_else(|| load_live_surface(&surf_path))
    } else {
        load_live_surface(&surf_path)
    };

    let (report, live_comps, surface_used, surface_age_secs, surface_listings): (
        SolveReport,
        Vec<SurfaceCompMatch>,
        bool,
        Option<u64>,
        usize,
    ) = if let Some(surf) = surface_opt {
        let age = now_s.saturating_sub(surf.fetched_at_epoch_s);
        let n_listings = surf.listings.len();
        let valuator = LiveSurfaceValuator::from_surface(surf);
        if valuator.covers_item(&meta) {
            let comps = valuator.matching_comps(&root, &meta, 5);
            let rep = engine
                .solve_item_with_valuator(&item_text, args.depth, &valuator)
                .map_err(|e| anyhow::anyhow!("Advise solver failed: {e}"))?;
            (rep, comps, true, Some(age), n_listings)
        } else {
            let rep = engine
                .solve_item(&item_text, args.depth, false)
                .map_err(|e| anyhow::anyhow!("Advise solver failed: {e}"))?;
            (rep, Vec::new(), false, Some(age), n_listings)
        }
    } else {
        let rep = engine
            .solve_item(&item_text, args.depth, false)
            .map_err(|e| anyhow::anyhow!("Advise solver failed: {e}"))?;
        (rep, Vec::new(), false, None, 0)
    };

    let cpd = report.chaos_per_div.max(1.0);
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
    let projected_dps = (is_atk && report.total_dps > 0.0).then_some(report.total_dps);
    let proj_es_with_horror = if !root.has_horror()
        && !flags.crafted
        && !meta.corrupted
        && meta.sockets >= 2
        && matches!(
            meta.slot_id,
            poe2_craft_solver::state::SLOT_BOOTS | poe2_craft_solver::state::SLOT_GLOVES
        )
    {
        let h_tok = pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED);
        let st_h = if root.len >= 6 {
            if let Some(s_idx) = (0..(root.len as usize))
                .find(|&i| poe2_craft_solver::state::mod_side(root.mods[i]) == 1)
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

    let mut warnings = build_es_hiding_warnings(&parsed, proj_es, proj_es_with_horror);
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
            summarize_hit_miss(mv, report.current_value_d, cpd, meta.sockets);
        (
            mv.kind.clone(),
            canonical_move_id(mv),
            mv.short_name.clone(),
            mv.action.clone(),
            mv.badge.clone(),
            mv.target_slot_id.clone(),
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
    if !args.no_log && is_craftable_clipboard_item(&item_text) {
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
            hash: hash_item_text(&item_text),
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
            raw_text: item_text.clone(),
        };
        let _ = append_history_record(&hist_path, &rec);
    }

    let divine_tip = compute_divine_es_tip(&parsed, &meta, proj_es);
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
        divine_tip,
        branches,
        live_comps,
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

/// Parse `(lo-hi)` integer roll range from a PoE2 advanced mod line (e.g. `102(101-110)%` -> `(102, 101, 110)`).
fn parse_roll_and_range(line: &str) -> Option<(i32, i32, i32)> {
    let bytes = line.as_bytes();
    let open = line.find('(')?;
    let close = line[open + 1..].find(')')? + open + 1;
    let inner = &line[open + 1..close];
    let sep = inner.find('-').or_else(|| inner.find('–'))?;
    let sep_len = if inner[sep..].starts_with('–') { '–'.len_utf8() } else { 1 };
    let lo: i32 = inner[..sep].trim().parse().ok()?;
    let hi: i32 = inner[sep + sep_len..].trim().parse().ok()?;
    if hi <= lo {
        return None;
    }
    let mut start = open;
    while start > 0 && bytes[start - 1].is_ascii_digit() {
        start -= 1;
    }
    let cur: i32 = line[start..open].parse().ok()?;
    Some((cur, lo, hi))
}

/// Exact uniform Divine Orb ES upside check when `Ctrl+Alt+C` roll ranges are present on unfractured ES prefixes.
fn compute_divine_es_tip(
    parsed: &ParsedItem,
    meta: &poe2_craft_solver::ItemMeta,
    proj_es: i32,
) -> Option<String> {
    if meta.corrupted || meta.base_es <= 0 || proj_es <= 0 {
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
        for sub in m.text.split(" + ") {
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
    let cur_es = (((fixed_flat + cur_flat) as f64) * (1.0 + ((fixed_pct + cur_pct) as f64) * 0.01) * q_mult)
        .round() as i32;

    // Enumerate exact flat sums & pct sums (capped for safety)
    let mut flat_sums = vec![fixed_flat];
    for (lo, hi) in var_flat {
        if flat_sums.len() * ((hi - lo + 1) as usize) > 4000 {
            return None;
        }
        let mut next = Vec::with_capacity(flat_sums.len() * ((hi - lo + 1) as usize));
        for &b in &flat_sums {
            for v in lo..=hi {
                next.push(b + v);
            }
        }
        flat_sums = next;
    }
    let mut pct_sums = vec![fixed_pct];
    for (lo, hi) in var_pct {
        if pct_sums.len() * ((hi - lo + 1) as usize) > 4000 {
            return None;
        }
        let mut next = Vec::with_capacity(pct_sums.len() * ((hi - lo + 1) as usize));
        for &b in &pct_sums {
            for v in lo..=hi {
                next.push(b + v);
            }
        }
        pct_sums = next;
    }
    let total = flat_sums.len() * pct_sums.len();
    if total == 0 || total > 20_000 {
        return None;
    }
    let mut outcomes = Vec::with_capacity(total);
    for &f in &flat_sums {
        for &p in &pct_sums {
            outcomes.push(((f as f64) * (1.0 + (p as f64) * 0.01) * q_mult).round() as i32);
        }
    }
    outcomes.sort_unstable();
    let min_es = outcomes[0];
    let max_es = outcomes[total - 1];
    let min_upside = if meta.slot_id == poe2_craft_solver::state::SLOT_BODY { 18 } else { 12 };
    if max_es - cur_es < min_upside {
        return None;
    }
    // Target ~70th percentile (e.g. 1120 ES on Sorrow Jack [1087..1139])
    let target = outcomes[(total * 65) / 100].max(cur_es + min_upside / 2);
    let hits = outcomes.iter().filter(|&&e| e >= target).count();
    if hits == 0 {
        return None;
    }
    let pct = (hits as f64) * 100.0 / (total as f64);
    let avg_div = (total as f64) / (hits as f64);
    Some(format!(
        "Roll {cur_es} ES is below ceiling [{min_es}..{max_es} ES] — {pct:.0}% per Divine Orb to hit >={target} ES (avg {avg_div:.1}d)!"
    ))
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
    } else {
        let click = if a.target_mod.is_empty() {
            String::new()
        } else {
            format!(" | Click: {}", a.target_mod)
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
        let _ = writeln!(out);
        let _ = writeln!(out, "LIVE COMPS (Trade2 Surface):");
        for c in &a.live_comps {
            if a.slot_key.eq_ignore_ascii_case("Focus") {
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

    let surf_tag = if a.surface_used {
        match a.surface_age_secs {
            Some(age) => format!("Live Surface ({age}s old)"),
            None => "Live Surface".into(),
        }
    } else {
        "Offline GBDT fallback".into()
    };
    let _ = writeln!(
        out,
        "\n[{:.1}ms | {} states | {}]",
        a.elapsed_ms, a.states_evaluated, surf_tag
    );
    out
}
