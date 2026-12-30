//! `pcb model`: Manage, inspect, seed, and tune the per-league self-learning Local Factor Model
//! (`local_factor_model.json`, `model_overrides.json`, `model_observations.jsonl`).

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::Poe2Db;
use poe2_merchant::{
    CompBracketConfig, CompRecencyMode, CvVariantScoreboard, DEFAULT_BASE_TYPE_KEY, GbdtConfig,
    HighValueScoreboard, LOCAL_MODEL_COMP_BRACKET_DENSITY_CLAMP, LOCAL_MODEL_COMP_BRACKET_LAMBDA,
    LOCAL_MODEL_COMP_BRACKET_TANH_SCALE, LOCAL_MODEL_COMP_BRACKET_WEIGHT,
    LOCAL_MODEL_GBDT_ALPHA_MAX, LocalFactorModel, LocalModelCvReport, ModelOverridesFile,
    ModelVariantMetrics, SynergyOverride, evaluate_local_model_cv_with_full_config,
    load_local_factor_model, load_model_overrides, load_model_overrides_strict,
    local_factor_model_path, model_observations_path, model_overrides_path,
    read_model_observations, save_model_overrides_atomic, seed_local_model_from_caches,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

/// Top-level arguments for `pcb model`.
#[derive(Args, Debug, Clone)]
pub struct ModelArgs {
    #[command(subcommand)]
    pub action: ModelSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ModelSubcommand {
    /// Show model coverage, learned slots/curves, overrides, rolling MAPE, and top 10 worst disagreements.
    Status {
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Seed `local_factor_model.json` offline (0 API calls) from existing league caches & JSONL logs.
    Seed {
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Inspect or edit human/agent overrides in `model_overrides.json` (never overwritten by online learning).
    Override {
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// List all configured overrides in `model_overrides.json`.
        #[arg(long)]
        list: bool,
        /// Target slot key (e.g. "Focus", "Ring", "Boots (INT)", "Amulet").
        #[arg(long)]
        slot: Option<String>,
        /// Normalized modifier key (e.g. "+# to Level of all Minion Skills").
        #[arg(long = "mod-key")]
        mod_key: Option<String>,
        /// Base type name (for base-mult override) or base substring (with `--synergy`).
        #[arg(long)]
        base: Option<String>,
        /// Direct multiplier value (e.g. `2.5`).
        #[arg(long)]
        mult: Option<f64>,
        /// Add/update a multi-mod synergy override rule.
        #[arg(long)]
        synergy: bool,
        /// Comma-separated required mod substrings for `--synergy` (e.g. "minion skills,chaos resistance").
        #[arg(long)]
        require: Option<String>,
        /// Optional human note for a `--synergy` rule.
        #[arg(long)]
        note: Option<String>,
        /// Remove the `--mod-key` override for `--slot`.
        #[arg(long = "clear-mod")]
        clear_mod: bool,
        /// Remove the `--base` override for `--slot`.
        #[arg(long = "clear-base")]
        clear_base: bool,
        /// Remove the 1-based synergy rule `#INDEX` (matching `model override --list`).
        #[arg(long = "clear-synergy", value_name = "INDEX")]
        clear_synergy: Option<usize>,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Inspect learned base intercepts and top modifier roll curves for one slot.
    Inspect {
        /// Target slot key (case-insensitive; e.g. "Focus", "Ring", "Boots (INT)").
        #[arg(long)]
        slot: String,
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Run reproducible out-of-sample CV (chronological 70/30 time-split + 100% held-out Ange sales).
    Eval {
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Evaluate raw base model without applying `model_overrides.json`.
        #[arg(long = "no-overrides")]
        no_overrides: bool,
        /// Optional Comp-Bracketing blend weight override (`0.0..=1.0`) for zero-leakage CV sweeps.
        #[arg(long = "comp-weight")]
        comp_weight: Option<f64>,
        /// Optional Comp-Bracketing dominance slope `lambda` override (`0.0..=1.5`) for CV sweeps.
        #[arg(long = "comp-lambda")]
        comp_lambda: Option<f64>,
        /// Optional Comp-Bracketing recency mode (`adaptive`, `legacy`, or fixed half-life days e.g. `4.0`).
        #[arg(long = "comp-hl")]
        comp_hl: Option<String>,
        /// Optional Comp-Bracketing smooth `tanh` dominance scale (`0.0` = legacy hard clamp).
        #[arg(long = "comp-tanh")]
        comp_tanh: Option<f64>,
        /// Optional Comp-Bracketing density-gated asymmetric bracket clamp (`true` / `false`).
        #[arg(long = "comp-density-clamp")]
        comp_density_clamp: Option<bool>,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SlotStatusRow {
    slot_key: String,
    bases: usize,
    mod_curves: usize,
    eval_count: u64,
    rolling_abs_log_err: f64,
    rolling_mape_pct: f64,
    default_base_ex: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DisagreementRow {
    timestamp_utc: String,
    slot_key: String,
    base_type: String,
    item_name: String,
    local_pred_ex: f64,
    local_conf: u32,
    truth_ex: f64,
    truth_source: String,
    abs_log_err: f64,
    pct_err: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelStatusOutput {
    league: String,
    model_path: String,
    overrides_path: String,
    observations_path: String,
    updated_at_utc: String,
    slots_learned: usize,
    total_mod_curves: usize,
    total_overrides: usize,
    total_poe2price_obs: u64,
    total_live_comp_obs: u64,
    observations_logged: usize,
    slots: Vec<SlotStatusRow>,
    worst_disagreements: Vec<DisagreementRow>,
}

fn load_poe2db_best_effort(state_dir: &Path, data_dir: &Path, league: &str) -> Poe2Db {
    crate::item_cmd::load_poe2db_required(state_dir, data_dir, league).unwrap_or_default()
}

fn cached_ex_per_div(state_dir: &Path, league: &str) -> f64 {
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let epd = ninja.load_cached_book(league).ex_per_div;
    if epd.is_finite() && epd > 0.0 {
        epd
    } else {
        250.0
    }
}

fn find_slot_key_case_insensitive<'a>(
    model: &'a LocalFactorModel,
    query: &str,
) -> Option<&'a str> {
    let q = query.trim();
    if model.slots.contains_key(q) {
        return model.slots.get_key_value(q).map(|(k, _)| k.as_str());
    }
    let q_low = q.to_ascii_lowercase();
    if let Some((k, _)) = model
        .slots
        .iter()
        .find(|(k, _)| k.to_ascii_lowercase() == q_low)
    {
        return Some(k.as_str());
    }
    let matches: Vec<&str> = model
        .slots
        .keys()
        .filter(|k| k.to_ascii_lowercase().contains(&q_low))
        .map(String::as_str)
        .collect();
    if matches.len() == 1 {
        Some(matches[0])
    } else {
        None
    }
}

/// Execute `pcb model <subcommand>`.
pub fn run_model(
    args: &ModelArgs,
    resolved_league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let league_dir = league_state_dir(state_dir, resolved_league);

    match &args.action {
        ModelSubcommand::Status { json, .. } => run_status(&league_dir, resolved_league, *json),
        ModelSubcommand::Seed { json, .. } => {
            let epd = cached_ex_per_div(state_dir, resolved_league);
            let pdb = load_poe2db_best_effort(state_dir, data_dir, resolved_league);
            let summary = seed_local_model_from_caches(&league_dir, resolved_league, epd, &pdb)?;
            if *json {
                return Ok(serde_json::to_string_pretty(&summary)?);
            }
            let mut out = String::new();
            let _ = writeln!(out, "Local Factor Model Seeded — {resolved_league}");
            let _ = writeln!(
                out,
                "  live surface rows    : {}",
                summary.live_surface_seeded
            );
            let _ = writeln!(
                out,
                "  ange sales seeded    : {}",
                summary.ange_sales_seeded
            );
            let _ = writeln!(
                out,
                "  live comps seeded    : {}",
                summary.live_comps_seeded
            );
            let _ = writeln!(out, "  slots learned        : {}", summary.slots_learned);
            let _ = writeln!(out, "  mod curves learned   : {}", summary.mod_curves);
            let _ = writeln!(
                out,
                "  saved to             : {}",
                local_factor_model_path(&league_dir).display()
            );
            Ok(out)
        }
        ModelSubcommand::Override {
            list,
            slot,
            mod_key,
            base,
            mult,
            synergy,
            require,
            note,
            clear_mod,
            clear_base,
            clear_synergy,
            json,
            ..
        } => run_override(
            &league_dir,
            *list,
            slot.as_deref(),
            mod_key.as_deref(),
            base.as_deref(),
            *mult,
            *synergy,
            require.as_deref(),
            note.as_deref(),
            *clear_mod,
            *clear_base,
            *clear_synergy,
            *json,
        ),
        ModelSubcommand::Inspect { slot, json, .. } => {
            run_inspect(&league_dir, resolved_league, slot, *json)
        }
        ModelSubcommand::Eval {
            no_overrides,
            comp_weight,
            comp_lambda,
            comp_hl,
            comp_tanh,
            comp_density_clamp,
            json,
            ..
        } => run_eval(
            &league_dir,
            resolved_league,
            state_dir,
            data_dir,
            *no_overrides,
            *comp_weight,
            *comp_lambda,
            comp_hl.as_deref(),
            *comp_tanh,
            *comp_density_clamp,
            *json,
        ),
    }
}

fn run_status(league_dir: &Path, league: &str, json: bool) -> Result<String> {
    let model = load_local_factor_model(league_dir, league);
    let overrides = load_model_overrides(league_dir);
    let obs = read_model_observations(league_dir);

    let mut slot_rows: Vec<SlotStatusRow> = Vec::with_capacity(model.slots.len());
    for (sk, sm) in &model.slots {
        let base_count = sm
            .base_ex_by_type
            .keys()
            .filter(|k| k.as_str() != DEFAULT_BASE_TYPE_KEY)
            .count();
        let approx_mape_pct = if sm.eval_count > 0 {
            ((sm.rolling_abs_log_err.exp() - 1.0) * 100.0).max(0.0)
        } else {
            0.0
        };
        slot_rows.push(SlotStatusRow {
            slot_key: sk.clone(),
            bases: base_count,
            mod_curves: sm.mods.len(),
            eval_count: sm.eval_count,
            rolling_abs_log_err: sm.rolling_abs_log_err,
            rolling_mape_pct: (approx_mape_pct * 10.0).round() / 10.0,
            default_base_ex: sm
                .base_ex_by_type
                .get(DEFAULT_BASE_TYPE_KEY)
                .map(|s| s.value),
        });
    }

    let mut disagreements: Vec<DisagreementRow> = Vec::new();
    for r in &obs {
        let Some(pred_ex) = r.local_pred_ex.filter(|v| v.is_finite() && *v > 0.0) else {
            continue;
        };
        let (truth_ex, src) = if let Some(lc) = r.live_comps_fair_ex.filter(|v| v.is_finite() && *v > 0.0) {
            (lc, format!("Live ({} comps)", r.live_comps_count))
        } else if let Some(p2p) = r.poe2price_ex.filter(|v| v.is_finite() && *v > 0.0) {
            (p2p, "poe2price".to_string())
        } else {
            continue;
        };
        let abs_log_err = (truth_ex / pred_ex).ln().abs();
        let pct_err = ((pred_ex - truth_ex).abs() / truth_ex.max(0.1)) * 100.0;
        disagreements.push(DisagreementRow {
            timestamp_utc: r.timestamp_utc.clone(),
            slot_key: r.slot_key.clone(),
            base_type: r.base_type.clone(),
            item_name: r.item_name.clone(),
            local_pred_ex: pred_ex,
            local_conf: r.local_conf,
            truth_ex,
            truth_source: src,
            abs_log_err: (abs_log_err * 1000.0).round() / 1000.0,
            pct_err: (pct_err * 10.0).round() / 10.0,
        });
    }
    disagreements.sort_by(|a, b| b.abs_log_err.total_cmp(&a.abs_log_err));
    disagreements.truncate(10);

    let status = ModelStatusOutput {
        league: league.to_string(),
        model_path: local_factor_model_path(league_dir).display().to_string(),
        overrides_path: model_overrides_path(league_dir).display().to_string(),
        observations_path: model_observations_path(league_dir).display().to_string(),
        updated_at_utc: model.updated_at_utc.clone(),
        slots_learned: model.slots.len(),
        total_mod_curves: model.total_mod_curves(),
        total_overrides: overrides.total_overrides(),
        total_poe2price_obs: model.total_poe2price_obs,
        total_live_comp_obs: model.total_live_comp_obs,
        observations_logged: obs.len(),
        slots: slot_rows,
        worst_disagreements: disagreements,
    };

    if json {
        return Ok(serde_json::to_string_pretty(&status)?);
    }

    let mut out = String::new();
    let _ = writeln!(out, "Local Factor Model Status — {}", status.league);
    let _ = writeln!(
        out,
        "  Slots learned      : {} | Mod curves: {} | Manual overrides: {}",
        status.slots_learned, status.total_mod_curves, status.total_overrides
    );
    let _ = writeln!(
        out,
        "  Ground-truth obs   : {} live market & Ange obs | {} logged evaluations",
        status.total_live_comp_obs, status.observations_logged
    );
    let _ = writeln!(out, "  Model file         : {}", status.model_path);
    let _ = writeln!(out, "  Overrides file     : {}", status.overrides_path);

    if status.slots.is_empty() {
        let _ = writeln!(
            out,
            "\n  (Model is empty — run `pcb model seed` to seed offline from existing caches.)"
        );
    } else {
        let _ = writeln!(
            out,
            "\n  {:<24} {:>5} {:>7} {:>6} {:>10} {:>10}",
            "Slot", "Bases", "Curves", "Evals", "MAPE%", "Base(ex)"
        );
        let _ = writeln!(out, "  {}", "-".repeat(67));
        for row in &status.slots {
            let mape = if row.eval_count > 0 {
                format!("{:.1}%", row.rolling_mape_pct)
            } else {
                "—".to_string()
            };
            let base = row
                .default_base_ex
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "—".to_string());
            let _ = writeln!(
                out,
                "  {:<24} {:>5} {:>7} {:>6} {:>10} {:>10}",
                row.slot_key, row.bases, row.mod_curves, row.eval_count, mape, base
            );
        }
    }

    if !status.worst_disagreements.is_empty() {
        let _ = writeln!(out, "\n  Top Worst Disagreements (model_observations.jsonl):");
        for (i, d) in status.worst_disagreements.iter().enumerate() {
            let _ = writeln!(
                out,
                "  {:>2}. {:<28} [{}] local {:.1}ex (c{}) vs {} {:.1}ex (|ln|={:.2}, {:.0}%)",
                i + 1,
                d.item_name.chars().take(28).collect::<String>(),
                d.slot_key,
                d.local_pred_ex,
                d.local_conf,
                d.truth_source,
                d.truth_ex,
                d.abs_log_err,
                d.pct_err
            );
        }
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn run_override(
    league_dir: &Path,
    list: bool,
    slot: Option<&str>,
    mod_key: Option<&str>,
    base: Option<&str>,
    mult: Option<f64>,
    synergy: bool,
    require: Option<&str>,
    note: Option<&str>,
    clear_mod: bool,
    clear_base: bool,
    clear_synergy: Option<usize>,
    json: bool,
) -> Result<String> {
    let is_mutation =
        clear_mod || clear_base || clear_synergy.is_some() || synergy || mult.is_some();
    let mut ov = if is_mutation {
        // P0 safety: refuse to overwrite a syntactically corrupt model_overrides.json
        load_model_overrides_strict(league_dir)?
    } else {
        load_model_overrides(league_dir)
    };
    if list || !is_mutation {
        if json {
            return Ok(serde_json::to_string_pretty(&ov)?);
        }
        return Ok(format_overrides_list(league_dir, &ov));
    }

    if let Some(idx_1based) = clear_synergy {
        if ov.synergy_rules.is_empty() {
            bail!("No synergy rules configured to clear (requested #{idx_1based})");
        }
        if idx_1based == 0 || idx_1based > ov.synergy_rules.len() {
            bail!(
                "Synergy rule #{idx_1based} out of range (valid: 1..={})",
                ov.synergy_rules.len()
            );
        }
        let removed = ov.synergy_rules.remove(idx_1based - 1);
        save_model_overrides_atomic(league_dir, &ov)?;
        return Ok(if json {
            serde_json::to_string_pretty(&ov)?
        } else {
            format!(
                "Removed synergy override #{idx_1based}: [{}] require=[{}]",
                removed.slot,
                removed.required_mods.join(", ")
            )
        });
    }

    let slot_key = slot
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("--slot <slot> is required when modifying overrides"))?;

    if clear_mod {
        let mk = mod_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("--mod-key <key> is required with --clear-mod"))?;
        let removed = ov
            .mod_mult_overrides
            .get_mut(slot_key)
            .and_then(|m| m.remove(mk))
            .is_some();
        if ov
            .mod_mult_overrides
            .get(slot_key)
            .is_some_and(|m| m.is_empty())
        {
            ov.mod_mult_overrides.remove(slot_key);
        }
        save_model_overrides_atomic(league_dir, &ov)?;
        return Ok(if json {
            serde_json::to_string_pretty(&ov)?
        } else if removed {
            format!("Removed mod override [{slot_key}] \"{mk}\"")
        } else {
            format!("No mod override existed for [{slot_key}] \"{mk}\"")
        });
    }

    if clear_base {
        let bt = base
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("--base <base_type> is required with --clear-base"))?;
        let removed = ov
            .slot_base_mult
            .get_mut(slot_key)
            .and_then(|m| m.remove(bt))
            .is_some();
        if ov
            .slot_base_mult
            .get(slot_key)
            .is_some_and(|m| m.is_empty())
        {
            ov.slot_base_mult.remove(slot_key);
        }
        save_model_overrides_atomic(league_dir, &ov)?;
        return Ok(if json {
            serde_json::to_string_pretty(&ov)?
        } else if removed {
            format!("Removed base override [{slot_key}] \"{bt}\"")
        } else {
            format!("No base override existed for [{slot_key}] \"{bt}\"")
        });
    }

    let mult_val = mult.ok_or_else(|| anyhow::anyhow!("--mult <f64> is required"))?;
    if !mult_val.is_finite() || mult_val <= 0.01 || mult_val >= 1_000.0 {
        bail!("--mult must be finite and in (0.01, 1000.0), got {mult_val}");
    }

    if synergy {
        let req_raw = require
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("--require <mod1,mod2> is required with --synergy")
            })?;
        let required_mods: Vec<String> = req_raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if required_mods.is_empty() {
            bail!("--require must contain at least one non-empty mod substring");
        }
        let base_contains = base
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let rule = SynergyOverride {
            slot: slot_key.to_string(),
            required_mods: required_mods.clone(),
            base_type_contains: base_contains.clone(),
            multiplier: mult_val,
            note: note.unwrap_or("").trim().to_string(),
            ..Default::default()
        };
        if let Some(existing) = ov.synergy_rules.iter_mut().find(|r| {
            r.slot.eq_ignore_ascii_case(slot_key)
                && r.required_mods == required_mods
                && r.base_type_contains == base_contains
        }) {
            *existing = rule;
        } else {
            ov.synergy_rules.push(rule);
        }
        save_model_overrides_atomic(league_dir, &ov)?;
        return Ok(if json {
            serde_json::to_string_pretty(&ov)?
        } else {
            format!(
                "Saved synergy override [{slot_key}] require=[{}] mult=x{mult_val:.2}",
                required_mods.join(", ")
            )
        });
    }

    if let Some(mk) = mod_key.map(str::trim).filter(|s| !s.is_empty()) {
        ov.mod_mult_overrides
            .entry(slot_key.to_string())
            .or_default()
            .insert(mk.to_string(), mult_val);
        save_model_overrides_atomic(league_dir, &ov)?;
        return Ok(if json {
            serde_json::to_string_pretty(&ov)?
        } else {
            format!("Saved mod override [{slot_key}] \"{mk}\" = x{mult_val:.2}")
        });
    }

    if let Some(bt) = base.map(str::trim).filter(|s| !s.is_empty()) {
        ov.slot_base_mult
            .entry(slot_key.to_string())
            .or_default()
            .insert(bt.to_string(), mult_val);
        save_model_overrides_atomic(league_dir, &ov)?;
        return Ok(if json {
            serde_json::to_string_pretty(&ov)?
        } else {
            format!("Saved base override [{slot_key}] \"{bt}\" = x{mult_val:.2}")
        });
    }

    bail!(
        "Specify one of --list, --mod-key, --base, --synergy, --clear-mod, --clear-base, or --clear-synergy"
    )
}

fn format_overrides_list(league_dir: &Path, ov: &ModelOverridesFile) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Model Overrides ({} total) — {}",
        ov.total_overrides(),
        model_overrides_path(league_dir).display()
    );
    if ov.total_overrides() == 0 {
        let _ = writeln!(out, "  (No overrides configured.)");
        return out;
    }
    if !ov.slot_base_mult.is_empty() {
        let _ = writeln!(out, "\n  Base Multipliers:");
        for (slot, bases) in &ov.slot_base_mult {
            for (bt, mult) in bases {
                let _ = writeln!(out, "    [{slot}] {bt} -> x{mult:.2}");
            }
        }
    }
    if !ov.mod_mult_overrides.is_empty() {
        let _ = writeln!(out, "\n  Mod Multiplier Overrides:");
        for (slot, mods) in &ov.mod_mult_overrides {
            for (mk, mult) in mods {
                let _ = writeln!(out, "    [{slot}] {mk} -> x{mult:.2}");
            }
        }
    }
    if !ov.synergy_rules.is_empty() {
        let _ = writeln!(out, "\n  Synergy Rules:");
        for (idx, r) in ov.synergy_rules.iter().enumerate() {
            let base_str = r
                .base_type_contains
                .as_deref()
                .map(|b| format!(" base~\"{b}\""))
                .unwrap_or_default();
            let note_str = if r.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", r.note)
            };
            let _ = writeln!(
                out,
                "    #{}: [{}]{} require=[{}] -> x{:.2}{}",
                idx + 1,
                r.slot,
                base_str,
                r.required_mods.join(" + "),
                r.multiplier,
                note_str
            );
        }
    }
    out
}

fn run_inspect(league_dir: &Path, league: &str, slot_query: &str, json: bool) -> Result<String> {
    let model = load_local_factor_model(league_dir, league);
    let overrides = load_model_overrides(league_dir);

    let Some(slot_key) = find_slot_key_case_insensitive(&model, slot_query) else {
        let avail: Vec<&str> = model.slots.keys().map(String::as_str).collect();
        bail!(
            "Slot \"{slot_query}\" not found in local model. Available slots: [{}]",
            avail.join(", ")
        );
    };
    let slot = &model.slots[slot_key];

    if json {
        return Ok(serde_json::to_string_pretty(&serde_json::json!({
            "league": league,
            "slot_key": slot_key,
            "model": slot,
            "base_overrides": overrides.slot_base_mult.get(slot_key),
            "mod_overrides": overrides.mod_mult_overrides.get(slot_key),
        }))?);
    }

    let mut out = String::new();
    let mape = if slot.eval_count > 0 {
        format!("{:.1}%", ((slot.rolling_abs_log_err.exp() - 1.0) * 100.0).max(0.0))
    } else {
        "—".to_string()
    };
    let _ = writeln!(
        out,
        "Local Factor Model Inspect — [{slot_key}] ({league}) | evals={} | rolling MAPE={mape}",
        slot.eval_count
    );

    let _ = writeln!(out, "\n  Base Intercepts (base_ex_by_type):");
    let _ = writeln!(
        out,
        "  {:<32} {:>10} {:>8} {:>8} {:>10}",
        "Base Type", "Base (ex)", "Samples", "Weight", "Override"
    );
    let _ = writeln!(out, "  {}", "-".repeat(72));
    for (bt, st) in &slot.base_ex_by_type {
        let ov_str = overrides
            .slot_base_mult
            .get(slot_key)
            .and_then(|m| m.get(bt))
            .map(|m| format!("x{m:.2}"))
            .unwrap_or_else(|| "—".to_string());
        let _ = writeln!(
            out,
            "  {:<32} {:>10.1} {:>8} {:>8.2} {:>10}",
            bt, st.value, st.samples, st.weight, ov_str
        );
    }

    // Sort mod curves by max multiplier impact descending
    let mut curves: Vec<(&String, &poe2_merchant::ModFactorCurve, f64)> = slot
        .mods
        .iter()
        .map(|(k, c)| {
            let max_abs_log = c
                .knots
                .iter()
                .map(|kn| kn.log_mult.abs())
                .fold(0.0_f64, f64::max);
            (k, c, max_abs_log)
        })
        .collect();
    curves.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| b.1.total_samples.cmp(&a.1.total_samples))
    });

    let _ = writeln!(
        out,
        "\n  Learned Modifier Curves ({} total, sorted by impact):",
        curves.len()
    );
    for (mod_key, curve, _) in curves.into_iter().take(40) {
        let knots_str = curve
            .knots
            .iter()
            .map(|k| format!("{:.0}->x{:.2}(n={})", k.roll, k.log_mult.exp(), k.samples))
            .collect::<Vec<_>>()
            .join(", ");
        let ov_tag = overrides
            .mod_mult_overrides
            .get(slot_key)
            .and_then(|m| m.get(mod_key))
            .map(|m| format!(" [OVERRIDE x{m:.2}]"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "  - {} [n={}]{}\n      {}",
            mod_key, curve.total_samples, ov_tag, knots_str
        );
    }

    Ok(out)
}

fn format_variant_row(out: &mut String, label: &str, m: &ModelVariantMetrics) {
    let _ = writeln!(
        out,
        "  {:<16} {:>7} {:>9.4} {:>9.4} {:>9.2}% {:>9.2}% {:>+9.4}",
        label, m.samples, m.mae_log, m.vw_mae_log, m.mdape_pct, m.within_50_pct, m.bias_log
    );
}

fn format_scoreboard_table(out: &mut String, title: &str, sb: &CvVariantScoreboard) {
    let _ = writeln!(out, "\n{title}");
    let _ = writeln!(
        out,
        "  {:<16} {:>7} {:>9} {:>9} {:>10} {:>10} {:>9}",
        "Variant", "N", "MAE_log", "VW_MAE", "MdAPE%", "Within50%", "Bias_log"
    );
    let _ = writeln!(out, "  {}", "-".repeat(76));
    format_variant_row(out, "slot_median", &sb.slot_median);
    format_variant_row(out, "additive_only", &sb.additive_only);
    format_variant_row(out, "gbdt_only", &sb.gbdt_only);
    if sb.comp_bracket.samples > 0 {
        format_variant_row(out, "comp_bracket", &sb.comp_bracket);
    }
    format_variant_row(out, "hybrid", &sb.hybrid);
}

fn format_headline_5d_row(out: &mut String, label: &str, hv: &HighValueScoreboard) {
    let misses = format!("{}/{}", hv.big_misses_count, hv.samples);
    let _ = writeln!(
        out,
        "  {:<38} {:>5} {:>9.2}% {:>10.2}% {:>10} {:>+9.4}",
        label, hv.samples, hv.mdape_pct, hv.within_35_pct, misses, hv.bias_log
    );
}

fn format_eval_report(report: &LocalModelCvReport, used_overrides: bool) -> String {
    let mut out = String::new();
    let ov_tag = if used_overrides {
        "with model_overrides.json"
    } else {
        "no overrides (raw base model)"
    };
    let _ = writeln!(
        out,
        "Local Factor Model Out-of-Sample CV Benchmark — {} ({ov_tag})",
        report.league
    );
    let _ = writeln!(
        out,
        "  Sources: {} live_surface + {} live_comps | ex/div={:.1} | rate_snaps={} | elapsed={}ms",
        report.live_surface_rows,
        report.live_comps_rows,
        report.ex_per_div,
        report.rate_snapshots_loaded,
        report.elapsed_ms
    );
    let _ = writeln!(
        out,
        "  Decontamination (Hard Invariant #3): purged {} own-account/stash rows + {} Ange-overlap rows",
        report.purged_own_account_rows, report.purged_ange_overlap_rows
    );
    let _ = writeln!(
        out,
        "  Primary Value-Weighted Clearing Score (VW-Clearing-MAE = 0.60*WF_Ange + 0.40*Fresh<=24h): {:.4}",
        report.vw_clearing_mae
    );

    let _ = writeln!(
        out,
        "\nHeadline >=5d Real-Sale Scoreboard (Hybrid, Decontaminated & Observation-Time Rate-Normalized):"
    );
    let _ = writeln!(
        out,
        "  {:<38} {:>5} {:>10} {:>11} {:>10} {:>9}",
        "Real-Sale Slice (>= 5.0d)", "N", "MdAPE%", "Within+-35%", "Big>2.5x", "Bias_log"
    );
    let _ = writeln!(out, "  {}", "-".repeat(88));
    format_headline_5d_row(
        &mut out,
        "Standard Decontaminated Held-Out Ange",
        &report.ange_5d_headline,
    );
    format_headline_5d_row(
        &mut out,
        "Strict Time-Causal Walk-Forward Ange",
        &report.ange_wf_5d_headline,
    );

    format_scoreboard_table(
        &mut out,
        &format!(
            "(WF) Strict Time-Causal Walk-Forward Held-Out Ange (observed_ts <= sale_ts | eval={}, skipped={}):",
            report.ange_wf_evaluated, report.ange_wf_skipped_insufficient_history
        ),
        &report.ange_wf_overall,
    );

    format_scoreboard_table(
        &mut out,
        "(A) Chronological 70/30 Time-Split Overall (oldest 70% train -> newest 30% test):",
        &report.time_split_overall,
    );

    if !report.time_split_slots.is_empty() {
        let _ = writeln!(
            out,
            "\n  Per-Slot Chronological 70/30 Breakdown ({} slots):",
            report.time_split_slots.len()
        );
        let _ = writeln!(
            out,
            "  {:<22} {:>5} {:>4} {:>4} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6}",
            "Slot", "Train", "Test", "GBDT", "MedMAE", "AddMAE", "GbdMAE", "HybMAE", "MdAPE%", "<=50%"
        );
        let _ = writeln!(out, "  {}", "-".repeat(88));
        for s in &report.time_split_slots {
            let _ = writeln!(
                out,
                "  {:<22} {:>5} {:>4} {:>4} {:>7.3} {:>7.3} {:>7.3} {:>7.3} {:>6.1}% {:>5.1}%",
                s.slot_key,
                s.train_samples,
                s.test_samples,
                if s.has_gbdt { "yes" } else { "no" },
                s.variants.slot_median.mae_log,
                s.variants.additive_only.mae_log,
                s.variants.gbdt_only.mae_log,
                s.variants.hybrid.mae_log,
                s.variants.hybrid.mdape_pct,
                s.variants.hybrid.within_50_pct,
            );
        }
    }

    format_scoreboard_table(
        &mut out,
        &format!(
            "(B) 100% Held-Out Ange Confirmed Sales (0 Ange in train | eval={}, skipped_unmodeled={}):",
            report.ange_evaluated, report.ange_skipped_unmodeled
        ),
        &report.ange_overall,
    );

    if !report.ange_by_slot.is_empty() {
        let _ = writeln!(
            out,
            "\n  Held-Out Ange Sales By Slot ({} slots):",
            report.ange_by_slot.len()
        );
        let _ = writeln!(
            out,
            "  {:<22} {:>5} {:>4} {:>4} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6}",
            "Slot", "Train", "Ange", "GBDT", "MedMAE", "AddMAE", "GbdMAE", "HybMAE", "MdAPE%", "<=50%"
        );
        let _ = writeln!(out, "  {}", "-".repeat(88));
        for s in &report.ange_by_slot {
            let _ = writeln!(
                out,
                "  {:<22} {:>5} {:>4} {:>4} {:>7.3} {:>7.3} {:>7.3} {:>7.3} {:>6.1}% {:>5.1}%",
                s.slot_key,
                s.train_samples,
                s.test_samples,
                if s.has_gbdt { "yes" } else { "no" },
                s.variants.slot_median.mae_log,
                s.variants.additive_only.mae_log,
                s.variants.gbdt_only.mae_log,
                s.variants.hybrid.mae_log,
                s.variants.hybrid.mdape_pct,
                s.variants.hybrid.within_50_pct,
            );
        }
    }

    if !report.ange_worst_residuals.is_empty() {
        let _ = writeln!(out, "\n  Top Worst Held-Out Ange Residuals (sorted by Hybrid |ln err|):");
        let _ = writeln!(
            out,
            "  {:>2} {:<18} {:<5} {:<26} {:>7} {:>7} {:>7} {:>7} {:>6}",
            "#", "Slot", "Rar", "Item / Base", "Act(d)", "Add(d)", "Gbd(d)", "Hyb(d)", "|ln|"
        );
        let _ = writeln!(out, "  {}", "-".repeat(93));
        for (i, r) in report.ange_worst_residuals.iter().take(15).enumerate() {
            let label = if r.item_name.is_empty() {
                r.base_type.clone()
            } else {
                format!("{} ({})", r.item_name, r.base_type)
            };
            let short_label: String = label.chars().take(26).collect();
            let _ = writeln!(
                out,
                "  {:>2} {:<18} {:<5} {:<26} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6.2}",
                i + 1,
                r.slot_key.chars().take(18).collect::<String>(),
                r.rarity.chars().take(5).collect::<String>(),
                short_label,
                r.actual_div,
                r.additive_div,
                r.gbdt_div,
                r.hybrid_div,
                r.hybrid_abs_log_err,
            );
        }
    }

    format_scoreboard_table(
        &mut out,
        &format!(
            "(C) Fresh Clearing Comps (<=24h unsold age, newest 30% test split | eval={}, skipped_stale_or_unknown={}):",
            report.fresh_time_split_overall.hybrid.samples,
            report.fresh_test_skipped_stale_or_unknown,
        ),
        &report.fresh_time_split_overall,
    );

    if !report.fresh_time_split_slots.is_empty() {
        let _ = writeln!(
            out,
            "\n  Per-Slot Fresh <=24h Clearing Breakdown ({} slots):",
            report.fresh_time_split_slots.len()
        );
        let _ = writeln!(
            out,
            "  {:<22} {:>5} {:>5} {:>4} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6}",
            "Slot", "Train", "Fresh", "GBDT", "MedMAE", "AddMAE", "GbdMAE", "HybMAE", "MdAPE%", "<=50%"
        );
        let _ = writeln!(out, "  {}", "-".repeat(89));
        for s in &report.fresh_time_split_slots {
            let _ = writeln!(
                out,
                "  {:<22} {:>5} {:>5} {:>4} {:>7.3} {:>7.3} {:>7.3} {:>7.3} {:>6.1}% {:>5.1}%",
                s.slot_key,
                s.train_samples,
                s.test_samples,
                if s.has_gbdt { "yes" } else { "no" },
                s.variants.slot_median.mae_log,
                s.variants.additive_only.mae_log,
                s.variants.gbdt_only.mae_log,
                s.variants.hybrid.mae_log,
                s.variants.hybrid.mdape_pct,
                s.variants.hybrid.within_50_pct,
            );
        }
    }

    let _ = writeln!(
        out,
        "\nClearing Accuracy Summary (<=24h Fresh Test Comps + Held-Out Ange Realized Sales — Hybrid):"
    );
    let _ = writeln!(
        out,
        "  {:<30} {:>7} {:>9} {:>10} {:>10} {:>9}",
        "Benchmark Slice", "N", "MAE_log", "MdAPE%", "Within50%", "Bias_log"
    );
    let _ = writeln!(out, "  {}", "-".repeat(80));
    let fmt_slice = |out: &mut String, name: &str, m: &ModelVariantMetrics| {
        let _ = writeln!(
            out,
            "  {:<30} {:>7} {:>9.4} {:>9.2}% {:>9.2}% {:>+9.4}",
            name, m.samples, m.mae_log, m.mdape_pct, m.within_50_pct, m.bias_log
        );
    };
    fmt_slice(
        &mut out,
        "<=24h Fresh Test Comps",
        &report.fresh_time_split_overall.hybrid,
    );
    fmt_slice(
        &mut out,
        "Held-Out Ange Realized Sales",
        &report.ange_overall.hybrid,
    );
    fmt_slice(
        &mut out,
        "Combined Clearing (Pooled)",
        &report.clearing_combined_overall.hybrid,
    );

    format_scoreboard_table(
        &mut out,
        "Combined Clearing Scoreboard (<=24h Fresh Test Comps + Held-Out Ange Realized Sales):",
        &report.clearing_combined_overall,
    );

    out
}

fn parse_comp_recency_mode(raw: Option<&str>) -> Result<CompRecencyMode> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(CompBracketConfig::default().recency);
    };
    if s.eq_ignore_ascii_case("adaptive") || s.eq_ignore_ascii_case("m4b") {
        return Ok(CompRecencyMode::AdaptiveDrift);
    }
    if s.eq_ignore_ascii_case("legacy") {
        return Ok(CompRecencyMode::LegacySampleWeight);
    }
    let days: f64 = s
        .trim_end_matches(['d', 'D'])
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid --comp-hl \"{s}\": expected adaptive, legacy, or positive days (e.g. 4.0)"))?;
    if !days.is_finite() || days <= 0.0 {
        bail!("--comp-hl days must be finite and > 0, got {days}");
    }
    Ok(CompRecencyMode::FixedDays(days))
}

#[allow(clippy::too_many_arguments)]
fn run_eval(
    league_dir: &Path,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
    no_overrides: bool,
    comp_weight: Option<f64>,
    comp_lambda: Option<f64>,
    comp_hl: Option<&str>,
    comp_tanh: Option<f64>,
    comp_density_clamp: Option<bool>,
    json: bool,
) -> Result<String> {
    let epd = cached_ex_per_div(state_dir, league);
    let pdb = load_poe2db_best_effort(state_dir, data_dir, league);
    let overrides = if no_overrides {
        ModelOverridesFile::default()
    } else {
        load_model_overrides(league_dir)
    };
    let comp_cfg = CompBracketConfig {
        w_comp: comp_weight.unwrap_or(LOCAL_MODEL_COMP_BRACKET_WEIGHT),
        lambda: comp_lambda.unwrap_or(LOCAL_MODEL_COMP_BRACKET_LAMBDA),
        recency: parse_comp_recency_mode(comp_hl)?,
        tanh_scale: comp_tanh.unwrap_or(LOCAL_MODEL_COMP_BRACKET_TANH_SCALE),
        density_clamp: comp_density_clamp.unwrap_or(LOCAL_MODEL_COMP_BRACKET_DENSITY_CLAMP),
    };
    let report = evaluate_local_model_cv_with_full_config(
        league_dir,
        epd,
        &pdb,
        &overrides,
        GbdtConfig::default(),
        LOCAL_MODEL_GBDT_ALPHA_MAX,
        comp_cfg,
    )?;
    if json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }
    Ok(format_eval_report(&report, !no_overrides))
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::{Poe2PriceEstimate, Poe2PriceModFactor, save_local_factor_model_atomic};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempState(PathBuf);
    impl TempState {
        fn new(label: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "pcb-model-cmd-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempState {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn model_override_status_and_inspect_roundtrip() {
        let tmp = TempState::new("roundtrip");
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_state_dir(&tmp.0, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        // Save a learned slot into local_factor_model.json
        let mut model = LocalFactorModel::new(league);
        let est = Poe2PriceEstimate {
            price_ex: 500.0,
            price_div: 2.0,
            confidence: 80,
            mod_factors: vec![Poe2PriceModFactor {
                factor: 6.5,
                text: "+1 to Level of all Minion Skills".into(),
            }],
            ..Default::default()
        };
        model.observe_poe2price("Focus", "Sacred Focus", &est, 1_750_000_000);
        save_local_factor_model_atomic(&lg_dir, &model).unwrap();

        // Set mod override, base override, and synergy rule via CLI handlers
        let s1 = run_override(
            &lg_dir,
            false,
            Some("Focus"),
            Some("+# to Level of all Minion Skills"),
            None,
            Some(8.0),
            false,
            None,
            None,
            false,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(s1.contains("x8.00"));

        let s2 = run_override(
            &lg_dir,
            false,
            Some("Focus"),
            None,
            Some("Sacred Focus"),
            Some(1.25),
            false,
            None,
            None,
            false,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(s2.contains("x1.25"));

        let s3 = run_override(
            &lg_dir,
            false,
            Some("Focus"),
            None,
            Some("Sacred"),
            Some(1.4),
            true,
            Some("minion skills,chaos resistance"),
            Some("Sacred Minion+Chaos"),
            false,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(s3.contains("synergy"));

        // List & status & inspect
        let listed = run_override(
            &lg_dir, true, None, None, None, None, false, None, None, false, false, None, false,
        )
        .unwrap();
        assert!(listed.contains("3 total"));
        assert!(listed.contains("Sacred Minion+Chaos"));

        let status = run_status(&lg_dir, league, false).unwrap();
        assert!(status.contains("Focus"));
        assert!(status.contains("Manual overrides: 3"));

        let inspected = run_inspect(&lg_dir, league, "focus", false).unwrap();
        assert!(inspected.contains("Sacred Focus"));
        assert!(inspected.contains("[OVERRIDE x8.00]"));

        // Clear mod override
        let cleared = run_override(
            &lg_dir,
            false,
            Some("Focus"),
            Some("+# to Level of all Minion Skills"),
            None,
            None,
            false,
            None,
            None,
            true,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(cleared.contains("Removed mod override"));
        assert_eq!(load_model_overrides(&lg_dir).total_overrides(), 2);
    }

    #[test]
    fn model_override_clear_synergy_removes_by_1based_index_and_validates_bounds() {
        let tmp = TempState::new("clear-synergy");
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_state_dir(&tmp.0, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        // Clearing when empty errors cleanly
        let empty_err = run_override(
            &lg_dir, false, None, None, None, None, false, None, None, false, false, Some(1), false,
        )
        .expect_err("clearing from empty synergy list must error");
        assert!(format!("{empty_err}").contains("No synergy rules"));

        // Add two synergy rules
        run_override(
            &lg_dir,
            false,
            Some("Focus"),
            None,
            Some("Sacred"),
            Some(1.4),
            true,
            Some("minion skills,chaos resistance"),
            Some("First rule"),
            false,
            false,
            None,
            false,
        )
        .unwrap();
        run_override(
            &lg_dir,
            false,
            Some("Boots (INT)"),
            None,
            None,
            Some(1.6),
            true,
            Some("movement speed,chaos resistance"),
            Some("Second rule"),
            false,
            false,
            None,
            false,
        )
        .unwrap();
        assert_eq!(load_model_overrides(&lg_dir).synergy_rules.len(), 2);

        // Index 0 and out-of-range fail without mutating file
        assert!(
            run_override(
                &lg_dir, false, None, None, None, None, false, None, None, false, false, Some(0),
                false,
            )
            .is_err()
        );
        assert!(
            run_override(
                &lg_dir, false, None, None, None, None, false, None, None, false, false, Some(3),
                false,
            )
            .is_err()
        );
        assert_eq!(load_model_overrides(&lg_dir).synergy_rules.len(), 2);

        // Remove #1 without requiring --slot; #2 becomes the remaining rule
        let msg = run_override(
            &lg_dir, false, None, None, None, None, false, None, None, false, false, Some(1), false,
        )
        .expect("clear synergy #1");
        assert!(msg.contains("Removed synergy override #1"), "msg={msg}");
        assert!(msg.contains("Focus"), "msg={msg}");
        let after = load_model_overrides(&lg_dir);
        assert_eq!(after.synergy_rules.len(), 1);
        assert_eq!(after.synergy_rules[0].slot, "Boots (INT)");
    }

    #[test]
    fn model_eval_text_and_json_roundtrip() {
        let tmp = TempState::new("eval");
        let league = "Conquerors of Wraeclast";
        let lg_dir = league_state_dir(&tmp.0, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let listings: Vec<serde_json::Value> = (0..50u64)
            .map(|i| {
                let high = i % 2 == 0;
                serde_json::json!({
                    "base_type": "Vaal Gloves",
                    "sockets": 2,
                    "proj_es": if high { 280.0 } else { 55.0 },
                    "has_horror": high,
                    "price_div": if high { 20.0 } else { 0.5 },
                    "corrupted": false,
                    "indexed_utc_secs": 1_750_000_000u64 + i * 600,
                })
            })
            .collect();
        std::fs::write(
            lg_dir.join("live_surface_gloves_int.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "league": league,
                "slot_key": "Gloves (INT)",
                "fetched_at_epoch_s": 1_750_050_000u64,
                "listings": listings,
            }))
            .unwrap(),
        )
        .unwrap();

        let text = run_eval(
            &lg_dir, league, &tmp.0, &tmp.0, false, None, None, None, None, None, false,
        )
        .unwrap();
        assert!(text.contains("Chronological 70/30 Time-Split Overall"));
        assert!(text.contains("100% Held-Out Ange Confirmed Sales"));
        assert!(text.contains("(C) Fresh Clearing Comps (<=24h unsold age"));
        assert!(text.contains("Clearing Accuracy Summary"));
        assert!(text.contains("Headline >=5d Real-Sale Scoreboard"));
        assert!(text.contains("VW-Clearing-MAE"));
        assert!(text.contains("Gloves (INT)"));

        let json_out = run_eval(
            &lg_dir, league, &tmp.0, &tmp.0, true, None, None, None, None, None, true,
        )
        .unwrap();
        let parsed: LocalModelCvReport = serde_json::from_str(&json_out).unwrap();
        assert_eq!(parsed.time_split_slots.len(), 1);
        assert_eq!(parsed.time_split_slots[0].train_samples, 35);
        assert_eq!(parsed.time_split_slots[0].test_samples, 15);
        assert!(parsed.time_split_slots[0].has_gbdt);
        assert_eq!(parsed.fresh_time_split_overall.hybrid.samples, 15);
        assert_eq!(parsed.fresh_test_skipped_stale_or_unknown, 0);
        assert_eq!(parsed.clearing_combined_overall.hybrid.samples, 15);
    }
}
