//! Crafting math & simulation CLI subcommands powered by `poe2-craft-sim`:
//! - `pcb odds`: Exact single-step crafting odds, confidence-interval tries, mod-blocking gain,
//!   2-draw `Omen of Greater Exaltation`, Desecration, Forgemark, Essence, and Bloodvial costs.
//! - `pcb sweetspot`: `ilvl` dilution-trap analyzer across modifier-tier breakpoints.
//! - `pcb markov`: Exact absorbing Markov chain `(I - Q)` solver & stop-point counterfactuals.
//! - `pcb funnel`: Deterministic seeded Monte Carlo profit-craft batch funnel & sensitivity sweep.

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use poe2_core::market::NinjaClient;
use poe2_craft_sim::{
    AffixSide, CraftMechanic, CurrencyGrade, DEFAULT_BATCH_SIZE, DEFAULT_SEED,
    DEFAULT_SENSITIVITY_MULTS, DEFAULT_SWEETSPOT_MAX_ILVL, DEFAULT_TRIALS, FunnelRecipe,
    FunnelReport, MarkovChain, MarkovSolution, OddsReport, OddsRequest, Poe2Db, SensitivityTarget,
    SolverPrices, SweetspotReport, SweetspotRequest, analyze_sweetspot, compute_odds_with_prices,
    simulate_funnel_with_sensitivity,
};
use poe2_merchant::paths::{league_dir_under, resolve_league_dir};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Canonical filename for the PoE2 1.0 modifier database.
pub const POE2DB_FILENAME: &str = "poe2db_1_0.json";

/// CLI affix side argument matching `poe2_craft_sim::AffixSide`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum SideArg {
    Prefix,
    Suffix,
    #[default]
    Both,
}

impl From<SideArg> for AffixSide {
    fn from(value: SideArg) -> Self {
        match value {
            SideArg::Prefix => Self::Prefix,
            SideArg::Suffix => Self::Suffix,
            SideArg::Both => Self::Both,
        }
    }
}

/// CLI currency grade argument matching `poe2_craft_sim::CurrencyGrade`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum GradeArg {
    #[default]
    Normal,
    Greater,
    Perfect,
    Forgemark,
    Ancient,
}

impl From<GradeArg> for CurrencyGrade {
    fn from(value: GradeArg) -> Self {
        match value {
            GradeArg::Normal => Self::Normal,
            GradeArg::Greater => Self::Greater,
            GradeArg::Perfect => Self::Perfect,
            GradeArg::Forgemark => Self::ForgemarkBase,
            GradeArg::Ancient => Self::AncientBone,
        }
    }
}

/// CLI crafting mechanic selector.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum MechanicArg {
    #[default]
    Exalt,
    Desecrate,
    Forgemark,
    Essence,
    Bloodvial,
}

/// CLI 1D sensitivity target selector for `pcb funnel --sensitivity`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum SensitivityTargetArg {
    #[default]
    StepCosts,
    BaseCost,
    HitResale,
    SalvageResale,
}

impl From<SensitivityTargetArg> for SensitivityTarget {
    fn from(value: SensitivityTargetArg) -> Self {
        match value {
            SensitivityTargetArg::StepCosts => Self::StepCosts,
            SensitivityTargetArg::BaseCost => Self::BaseCost,
            SensitivityTargetArg::HitResale => Self::HitResale,
            SensitivityTargetArg::SalvageResale => Self::SalvageResale,
        }
    }
}

/// Arguments for `pcb odds`.
#[derive(Args, Debug, Clone)]
pub struct OddsArgs {
    /// Canonical `poe2db_1_0.json` slot key (e.g. "Boots (INT)", "Ring", "Helmet (INT)").
    #[arg(long)]
    pub slot: String,
    /// Target mod family name (e.g. "MovementVelocity") or text substring (repeatable).
    #[arg(long, required = true)]
    pub target: Vec<String>,
    /// Item level of the crafting base.
    #[arg(long, default_value_t = 82)]
    pub ilvl: u8,
    /// Minimum Modifier Level currency grade.
    #[arg(long, value_enum)]
    pub grade: Option<GradeArg>,
    /// PoE2 1.0 crafting mechanic to evaluate.
    #[arg(long, value_enum, default_value_t = MechanicArg::Exalt)]
    pub mechanic: MechanicArg,
    /// Affix side to evaluate.
    #[arg(long, value_enum, default_value_t = SideArg::Both)]
    pub side: SideArg,
    /// Mod family/group names blocked on the item (repeatable).
    #[arg(long = "block")]
    pub block: Vec<String>,
    /// Evaluate exact 2-draw `Omen of Greater Exaltation` odds without family replacement.
    #[arg(long)]
    pub two_draw: bool,
    /// Override per-attempt cost in Divine Orbs (defaults to cached league rates / SolverPrices).
    #[arg(long)]
    pub cost_div: Option<f64>,
    /// Maximum acceptable PoE2 tier rank (`1` = T1 only, `2` = T1-T2).
    #[arg(long, alias = "tier")]
    pub max_tier: Option<u8>,
    /// Number of `Omen of Abyssal Echoes` rerolls for `--mechanic desecrate`.
    #[arg(long, default_value_t = 0)]
    pub echoes: u8,
    /// Number of Well-of-Souls choices for `--mechanic desecrate`.
    #[arg(long, default_value_t = 3)]
    pub choices: u8,
    /// Override open prefix slots (defaults to slot cap).
    #[arg(long)]
    pub open_prefixes: Option<u8>,
    /// Override open suffix slots (defaults to slot cap).
    #[arg(long)]
    pub open_suffixes: Option<u8>,
    /// Weight Prefix vs Suffix 50/50 when `--side both` and both sides are open.
    #[arg(long)]
    pub side_split: bool,
    /// Guaranteed mod family for `--mechanic essence` (defaults to first `--target`).
    #[arg(long)]
    pub essence_family: Option<String>,
    /// Total equal-weight Bloodmark candidates for `--mechanic bloodvial`.
    #[arg(long, default_value_t = 10)]
    pub bloodvial_total: usize,
    /// Matching Bloodmark candidates for `--mechanic bloodvial`.
    #[arg(long, default_value_t = 1)]
    pub bloodvial_hits: usize,
    /// Minimum item level required for `--mechanic bloodvial` (65 standard, 75 Sevira).
    #[arg(long, default_value_t = 65)]
    pub bloodvial_min_ilvl: u8,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Explicit path override for `poe2db_1_0.json`.
    #[arg(long)]
    pub poe2db: Option<PathBuf>,
    /// Emit structured `poe2_craft_sim::OddsReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `pcb sweetspot`.
#[derive(Args, Debug, Clone)]
pub struct SweetspotArgs {
    /// Canonical `poe2db_1_0.json` slot key (e.g. "Boots (INT)", "Ring", "Helmet (INT)").
    #[arg(long)]
    pub slot: String,
    /// Target mod family name (e.g. "MovementVelocity") or text substring (repeatable).
    #[arg(long, required = true)]
    pub target: Vec<String>,
    /// Affix side to evaluate.
    #[arg(long, value_enum, default_value_t = SideArg::Both)]
    pub side: SideArg,
    /// Minimum item level to sweep.
    #[arg(long, default_value_t = 1)]
    pub min_ilvl: u8,
    /// Maximum item level to sweep.
    #[arg(long, default_value_t = DEFAULT_SWEETSPOT_MAX_ILVL)]
    pub max_ilvl: u8,
    /// Minimum Modifier Level currency grade.
    #[arg(long, value_enum, default_value_t = GradeArg::Normal)]
    pub grade: GradeArg,
    /// Maximum acceptable PoE2 tier rank (`1` = T1 only, `2` = T1-T2).
    #[arg(long, alias = "tier")]
    pub max_tier: Option<u8>,
    /// Mod family/group names assumed already blocked on the item (repeatable).
    #[arg(long = "block")]
    pub block: Vec<String>,
    /// Evaluate exact 2-draw `Omen of Greater Exaltation` odds at each `ilvl`.
    #[arg(long)]
    pub two_draw: bool,
    /// Weight Prefix vs Suffix 50/50 when `--side both`.
    #[arg(long)]
    pub side_split: bool,
    /// Optional per-attempt cost in Divine Orbs (for expected cost per breakpoint).
    #[arg(long)]
    pub cost_div: Option<f64>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Explicit path override for `poe2db_1_0.json`.
    #[arg(long)]
    pub poe2db: Option<PathBuf>,
    /// Emit structured `poe2_craft_sim::SweetspotReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `pcb markov`.
#[derive(Args, Debug, Clone)]
pub struct MarkovArgs {
    /// Path to a `MarkovChain` JSON definition file.
    #[arg(long)]
    pub file: PathBuf,
    /// Focus/compute a stop-and-sell counterfactual for a specific intermediate transient state.
    #[arg(long)]
    pub stop_state: Option<String>,
    /// Override resale value (in Divines) for `--stop-state` (defaults to state's `stop_value` or 0.0).
    #[arg(long)]
    pub stop_value: Option<f64>,
    /// Emit structured `poe2_craft_sim::MarkovSolution` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `pcb funnel`.
#[derive(Args, Debug, Clone)]
pub struct FunnelArgs {
    /// Path to a `FunnelRecipe` JSON definition file.
    #[arg(long)]
    pub file: PathBuf,
    /// Number of Monte Carlo crafting trials.
    #[arg(long, default_value_t = DEFAULT_TRIALS)]
    pub trials: usize,
    /// Batch size (number of crafts per bankroll batch).
    #[arg(long, default_value_t = DEFAULT_BATCH_SIZE)]
    pub batch: usize,
    /// Deterministic PRNG seed.
    #[arg(long, default_value_t = DEFAULT_SEED)]
    pub seed: u64,
    /// Run 1D cost/resale sensitivity sweep across `[0.5x .. 2.0x]`.
    #[arg(long)]
    pub sensitivity: bool,
    /// Economic parameter to scale when `--sensitivity` is enabled.
    #[arg(long, value_enum, default_value_t = SensitivityTargetArg::StepCosts)]
    pub sensitivity_target: SensitivityTargetArg,
    /// Emit structured `poe2_craft_sim::FunnelReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Locate `poe2db_1_0.json` using `--poe2db` override, the resolved league directory
/// (`poe2_merchant::paths::resolve_league_dir`), or `data_dir` fallback.
pub fn resolve_poe2db_path(
    override_path: Option<&Path>,
    explicit_state_dir: Option<&Path>,
    data_dir: &Path,
    league: &str,
) -> Result<PathBuf> {
    if let Some(p) = override_path {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        bail!(
            "{POE2DB_FILENAME} not found at {} (from --poe2db). Verify the path or omit --poe2db to auto-locate it.",
            p.display()
        );
    }

    let league_dir = match explicit_state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    };
    let league_candidate = league_dir.join(POE2DB_FILENAME);
    if league_candidate.is_file() {
        return Ok(league_candidate);
    }

    let data_candidate = data_dir.join(POE2DB_FILENAME);
    if data_candidate.is_file() {
        return Ok(data_candidate);
    }

    bail!(
        "Could not locate {POE2DB_FILENAME} for league \"{league}\".\n\
         Searched:\n  1. {}\n  2. {}\n\
         Pass --poe2db <PATH> to specify a {POE2DB_FILENAME} file directly.",
        league_candidate.display(),
        data_candidate.display(),
    );
}

/// Load `Poe2Db` from disk with friendly error context.
pub fn load_poe2db(
    override_path: Option<&Path>,
    explicit_state_dir: Option<&Path>,
    data_dir: &Path,
    league: &str,
) -> Result<(Poe2Db, PathBuf)> {
    let path = resolve_poe2db_path(override_path, explicit_state_dir, data_dir, league)?;
    let db = Poe2Db::load_from_file(&path)
        .map_err(|e| anyhow::anyhow!("Failed to load {POE2DB_FILENAME} from {}: {e}", path.display()))?;
    Ok((db, path))
}

fn load_league_prices(state_dir: &Path, league: &str) -> SolverPrices {
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_cached_book(league);
    crate::craft_solve::solver_prices_from_book(&book)
}

/// Partition CLI `--target` inputs into exact `Poe2Db` family keys vs text/name substring matchers.
fn partition_targets(
    db: &Poe2Db,
    slot_key: &str,
    raw_targets: &[String],
) -> (Vec<String>, Vec<String>) {
    let empty = HashSet::new();
    let mut known_families: HashSet<String> = HashSet::new();
    for side in ["prefix", "suffix"] {
        let (tiers, _) = db.build_mod_pool(slot_key, side, 0, 100, &empty);
        for t in tiers {
            known_families.insert(t.family.to_ascii_lowercase());
        }
    }

    let mut target_families = Vec::new();
    let mut target_text_contains = Vec::new();
    for raw in raw_targets {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if known_families.is_empty() || known_families.contains(&trimmed.to_ascii_lowercase()) {
            target_families.push(trimmed.to_string());
        } else {
            target_text_contains.push(trimmed.to_string());
        }
    }
    (target_families, target_text_contains)
}

fn build_mechanic(args: &OddsArgs) -> CraftMechanic {
    match args.mechanic {
        MechanicArg::Exalt => CraftMechanic::Exalt {
            grade: args.grade.map(Into::into).unwrap_or(CurrencyGrade::Normal),
            greater_exalt_omen: args.two_draw,
        },
        MechanicArg::Desecrate => CraftMechanic::Desecrate {
            ancient_bone: matches!(args.grade, Some(GradeArg::Ancient)),
            echoes: args.echoes,
            choices: args.choices.max(1),
        },
        MechanicArg::Forgemark => CraftMechanic::Forgemark {
            grade: args.grade.map(Into::into).unwrap_or(CurrencyGrade::Greater),
        },
        MechanicArg::Essence => CraftMechanic::Essence {
            guaranteed_family: args
                .essence_family
                .clone()
                .or_else(|| args.target.first().cloned())
                .unwrap_or_default(),
        },
        MechanicArg::Bloodvial => CraftMechanic::Bloodvial {
            total_candidates: args.bloodvial_total,
            matching_candidates: args.bloodvial_hits,
            min_item_ilvl: args.bloodvial_min_ilvl,
        },
    }
}

fn format_grade_label(grade: CurrencyGrade) -> String {
    match grade {
        CurrencyGrade::Normal => "Normal (min 0)".to_string(),
        CurrencyGrade::ForgemarkBase => "Forgemark Base (min 1)".to_string(),
        CurrencyGrade::Greater => "Greater (min 35)".to_string(),
        CurrencyGrade::AncientBone => "Ancient Bone (min 40)".to_string(),
        CurrencyGrade::Perfect => "Perfect (min 50)".to_string(),
        CurrencyGrade::Custom(lvl) => format!("Custom (min {lvl})"),
    }
}

fn format_mechanic_label(mech: &CraftMechanic) -> String {
    match mech {
        CraftMechanic::Exalt {
            grade,
            greater_exalt_omen,
        } => {
            if *greater_exalt_omen {
                format!("Exalt [{} + 2-Draw Omen]", format_grade_label(*grade))
            } else {
                format!("Exalt [{}]", format_grade_label(*grade))
            }
        }
        CraftMechanic::Desecrate {
            ancient_bone,
            echoes,
            choices,
        } => {
            let bone = if *ancient_bone {
                "Ancient Bone (min 40)"
            } else {
                "Preserved Bone"
            };
            format!("Desecrate [{bone}, {choices} choices, {echoes} echoes]")
        }
        CraftMechanic::Forgemark { grade } => {
            format!("Forgemark [{}]", format_grade_label(*grade))
        }
        CraftMechanic::Essence { guaranteed_family } => {
            format!("Essence [guaranteed: {guaranteed_family}]")
        }
        CraftMechanic::Bloodvial {
            total_candidates,
            matching_candidates,
            min_item_ilvl,
        } => format!(
            "Bloodvial [{matching_candidates}/{total_candidates} mods, min ilvl {min_item_ilvl}]"
        ),
    }
}

fn fmt_pct(prob: f64) -> String {
    format!("{:.2}%", prob * 100.0)
}

fn fmt_opt_f64(v: Option<f64>, decimals: usize, suffix: &str) -> String {
    match v {
        Some(x) => format!("{x:.decimals$}{suffix}"),
        None => "-".to_string(),
    }
}

fn fmt_opt_u64(v: Option<u64>) -> String {
    match v {
        Some(x) => x.to_string(),
        None => "-".to_string(),
    }
}

fn fmt_div(v: f64) -> String {
    format!("{v:.2}d")
}

fn fmt_signed_div(v: f64) -> String {
    format!("{v:+.2}d")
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

/// Execute `pcb odds` and return formatted terminal output or pretty JSON.
pub fn run_odds(
    args: &OddsArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let (db, _) = load_poe2db(args.poe2db.as_deref(), explicit_state_dir, data_dir, league)?;
    let prices = load_league_prices(state_dir, league);
    let report = compute_odds_for_args(&db, args, &prices);

    if args.json {
        serde_json::to_string_pretty(&report).context("Failed to serialize OddsReport to JSON")
    } else {
        Ok(format_odds_terminal(&report))
    }
}

/// Pure computation helper for `pcb odds` (testable without disk I/O).
pub fn compute_odds_for_args(db: &Poe2Db, args: &OddsArgs, prices: &SolverPrices) -> OddsReport {
    let (target_families, target_text_contains) = partition_targets(db, &args.slot, &args.target);
    let req = OddsRequest {
        slot_key: args.slot.clone(),
        ilvl: args.ilvl,
        side: args.side.into(),
        target_families,
        target_text_contains,
        max_tier: args.max_tier,
        blocked_groups: args.block.clone(),
        mechanic: build_mechanic(args),
        open_prefixes: args.open_prefixes,
        open_suffixes: args.open_suffixes,
        side_split: args.side_split,
        attempt_cost_div: args.cost_div,
    };
    compute_odds_with_prices(db, &req, prices)
}

/// Format an `OddsReport` into a crisp human terminal readout.
pub fn format_odds_terminal(report: &OddsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== Crafting Odds: {} (ilvl {}, side={}) ===",
        report.slot_key,
        report.ilvl,
        report.side.as_str()
    );
    let _ = writeln!(out, "Mechanic: {}", format_mechanic_label(&report.mechanic));
    let _ = writeln!(
        out,
        "Pool:     target weight {:.0} / total weight {:.0}{}",
        report.target_weight,
        report.total_weight,
        if report.unknown_weights > 0 {
            format!(" ({} unknown-weight tiers)", report.unknown_weights)
        } else {
            String::new()
        }
    );

    let _ = writeln!(out);
    if let Some(p2) = report.draw2_conditional_prob {
        let _ = writeln!(
            out,
            "Hit Odds: {} (draw 1: {} | draw 2 | miss1: {})",
            fmt_pct(report.hit_prob),
            fmt_pct(report.draw1_prob),
            fmt_pct(p2)
        );
    } else {
        let _ = writeln!(out, "Hit Odds: {}", fmt_pct(report.hit_prob));
    }

    let _ = writeln!(
        out,
        "Attempts: Avg {} | 63% CI: {} | 80% CI: {} | 90% CI: {}",
        fmt_opt_f64(report.expected_attempts, 2, ""),
        fmt_opt_u64(report.ci_63),
        fmt_opt_u64(report.ci_80),
        fmt_opt_u64(report.ci_90),
    );
    let _ = writeln!(
        out,
        "Cost:     Per Try {} | Avg {} | 63% CI: {} | 80% CI: {} | 90% CI: {}",
        fmt_div(report.attempt_cost_div),
        fmt_opt_f64(report.expected_cost_div, 2, "d"),
        fmt_opt_f64(report.ci_63_cost_div, 2, "d"),
        fmt_opt_f64(report.ci_80_cost_div, 2, "d"),
        fmt_opt_f64(report.ci_90_cost_div, 2, "d"),
    );

    if let Some(ref bi) = report.block_impact {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Mod Blocking Impact (blocked: {}):",
            bi.blocked_groups.join(", ")
        );
        let _ = writeln!(
            out,
            "  Weight: {:.0} -> {:.0} (removed {:.0}) | Hit Odds: {} -> {} ({:+.2}% relative)",
            bi.unblocked_weight,
            bi.blocked_weight,
            bi.weight_removed,
            fmt_pct(bi.unblocked_prob),
            fmt_pct(bi.blocked_prob),
            bi.gain_pct,
        );
    }

    if !report.matched_mods.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Matched Mod Tiers ({}):", report.matched_mods.len());
        let _ = writeln!(
            out,
            "  {:<6} {:<4} {:>4} {:>7} {:>7}  {:<24}  Text",
            "Side", "Tier", "iLvl", "Weight", "Draw1", "Family"
        );
        let _ = writeln!(out, "  {}", "-".repeat(94));
        for m in report.matched_mods.iter().take(20) {
            let tier_lbl = if m.tier > 0 {
                format!("T{}", m.tier)
            } else {
                "-".to_string()
            };
            let _ = writeln!(
                out,
                "  {:<6} {:<4} {:>4} {:>7.0} {:>7}  {:<24}  {}",
                truncate_chars(&m.side, 6),
                tier_lbl,
                m.ilvl,
                m.weight,
                fmt_pct(m.prob),
                truncate_chars(&m.family, 24),
                truncate_chars(&m.text, 36),
            );
        }
        if report.matched_mods.len() > 20 {
            let _ = writeln!(
                out,
                "  ... and {} more matched tiers (pass --json for full list)",
                report.matched_mods.len() - 20
            );
        }
    } else if report.total_weight <= 0.0 {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Note: No modifiers found in pool for slot \"{}\" at ilvl {} (verify exact slot name in poe2db_1_0.json).",
            report.slot_key, report.ilvl
        );
    }

    out
}

/// Execute `pcb sweetspot` and return formatted terminal output or pretty JSON.
pub fn run_sweetspot(
    args: &SweetspotArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    data_dir: &Path,
) -> Result<String> {
    let (db, _) = load_poe2db(args.poe2db.as_deref(), explicit_state_dir, data_dir, league)?;
    let report = compute_sweetspot_for_args(&db, args);

    if args.json {
        serde_json::to_string_pretty(&report).context("Failed to serialize SweetspotReport to JSON")
    } else {
        Ok(format_sweetspot_terminal(&report))
    }
}

/// Pure computation helper for `pcb sweetspot` (testable without disk I/O).
pub fn compute_sweetspot_for_args(db: &Poe2Db, args: &SweetspotArgs) -> SweetspotReport {
    let (target_families, target_text_contains) = partition_targets(db, &args.slot, &args.target);
    let req = SweetspotRequest {
        slot_key: args.slot.clone(),
        target_families,
        target_text_contains,
        max_tier: args.max_tier,
        side: args.side.into(),
        grade: args.grade.into(),
        min_ilvl: args.min_ilvl,
        max_ilvl: args.max_ilvl,
        blocked_groups: args.block.clone(),
        side_split: args.side_split,
        greater_exalt_omen: args.two_draw,
        attempt_cost_div: args.cost_div,
    };
    analyze_sweetspot(db, &req)
}

/// Format a `SweetspotReport` into a crisp terminal table.
pub fn format_sweetspot_terminal(report: &SweetspotReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== iLvl Sweetspot Analyzer: {} (side={}, {}, ilvl {}..={}) ===",
        report.slot_key,
        report.side.as_str(),
        format_grade_label(report.grade),
        report.min_ilvl,
        report.max_ilvl,
    );

    if let Some(opt) = report.optimal_ilvl {
        let unlock = report
            .unlock_ilvl
            .map(|u| u.to_string())
            .unwrap_or_else(|| "-".to_string());
        let _ = writeln!(
            out,
            "Optimal:  ilvl {} (unlocks ilvl {}) | Hit {} | Avg {} tries | Weight {:.0}/{:.0}",
            opt,
            unlock,
            fmt_pct(report.optimal_hit_prob),
            fmt_opt_f64(report.optimal_expected_attempts, 2, ""),
            report.optimal_target_weight,
            report.optimal_total_weight,
        );
        let vs82 = report
            .gain_vs_ilvl82_pct
            .map(|g| format!("{g:+.1}%"))
            .unwrap_or_else(|| "n/a".to_string());
        let vs84 = report
            .gain_vs_ilvl84_pct
            .map(|g| format!("{g:+.1}%"))
            .unwrap_or_else(|| "n/a".to_string());
        let _ = writeln!(
            out,
            "Compare:  vs ilvl 82 ({}, {}) | vs ilvl 84 ({}, {})",
            fmt_pct(report.ilvl82_hit_prob),
            vs82,
            fmt_pct(report.ilvl84_hit_prob),
            vs84,
        );
    }
    let _ = writeln!(out, "Advice:   {}", report.recommendation);

    if let Some(ref cliff) = report.worst_dilution_cliff {
        let fams = if cliff.added_families.is_empty() {
            "-".to_string()
        } else {
            cliff.added_families.join(", ")
        };
        let _ = writeln!(
            out,
            "Cliff:    ilvl {} -> {} | {} -> {} (-{:.1}% rel, +{:.0} wt) | {}",
            cliff.from_ilvl,
            cliff.to_ilvl,
            fmt_pct(cliff.prob_before),
            fmt_pct(cliff.prob_after),
            cliff.relative_drop_pct,
            cliff.added_weight,
            truncate_chars(&fams, 48),
        );
    }

    if !report.breakpoints.is_empty() {
        let has_cost = report
            .breakpoints
            .iter()
            .any(|r| r.expected_cost_div.is_some());
        let _ = writeln!(out);
        let _ = writeln!(out, "iLvl Breakpoints (* = optimal):");
        if has_cost {
            let _ = writeln!(
                out,
                "  {:<5} {:>7} {:>8} {:>6} {:>9} {:>13} {:>8}  New Dilution",
                "iLvl", "Hit %", "Tries", "CI80", "Exp Cost", "Tgt / Tot Wt", "Delta"
            );
            let _ = writeln!(out, "  {}", "-".repeat(94));
        } else {
            let _ = writeln!(
                out,
                "  {:<5} {:>7} {:>8} {:>6} {:>13} {:>8}  New Dilution",
                "iLvl", "Hit %", "Tries", "CI80", "Tgt / Tot Wt", "Delta"
            );
            let _ = writeln!(out, "  {}", "-".repeat(84));
        }

        for row in &report.breakpoints {
            let star = if report.optimal_ilvl == Some(row.ilvl) {
                "*"
            } else {
                " "
            };
            let lvl_lbl = format!("{}{:>3}", star, row.ilvl);
            let wt = format!("{:.0}/{:.0}", row.target_weight, row.total_weight);
            let delta = if row.prob_delta_from_prev.abs() < 1e-9 {
                "-".to_string()
            } else {
                format!("{:+.2}%", row.prob_delta_from_prev * 100.0)
            };
            let dil = if row.newly_unlocked_families.is_empty() {
                "-".to_string()
            } else {
                format!(
                    "+{:.0}w ({})",
                    row.newly_unlocked_dilution_weight,
                    truncate_chars(&row.newly_unlocked_families.join(", "), 26)
                )
            };
            if has_cost {
                let _ = writeln!(
                    out,
                    "  {:<5} {:>7} {:>8} {:>6} {:>9} {:>13} {:>8}  {}",
                    lvl_lbl,
                    fmt_pct(row.hit_prob),
                    fmt_opt_f64(row.expected_attempts, 2, ""),
                    fmt_opt_u64(row.ci_80),
                    fmt_opt_f64(row.expected_cost_div, 2, "d"),
                    wt,
                    delta,
                    dil,
                );
            } else {
                let _ = writeln!(
                    out,
                    "  {:<5} {:>7} {:>8} {:>6} {:>13} {:>8}  {}",
                    lvl_lbl,
                    fmt_pct(row.hit_prob),
                    fmt_opt_f64(row.expected_attempts, 2, ""),
                    fmt_opt_u64(row.ci_80),
                    wt,
                    delta,
                    dil,
                );
            }
        }
    }

    if !report.dilution_traps.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Top Dilution Traps Avoided Above Optimal iLvl (top {} of {}):",
            report.dilution_traps.len().min(10),
            report.dilution_traps.len()
        );
        let _ = writeln!(
            out,
            "  {:<6} {:<6} {:<24} {:>10} {:>5}  Sample Mod",
            "Unlock", "Side", "Family", "Avoided Wt", "Tiers"
        );
        let _ = writeln!(out, "  {}", "-".repeat(88));
        for trap in report.dilution_traps.iter().take(10) {
            let _ = writeln!(
                out,
                "  i{:<5} {:<6} {:<24} {:>10.0} {:>5}  {}",
                trap.unlock_ilvl,
                truncate_chars(&trap.side, 6),
                truncate_chars(&trap.family, 24),
                trap.avoided_weight,
                trap.tiers_avoided,
                truncate_chars(&trap.sample_text, 30),
            );
        }
    }

    out
}

/// Solve a `MarkovChain`, optionally computing/updating a focused `--stop-state` counterfactual.
pub fn solve_markov_chain(
    chain: &MarkovChain,
    stop_state: Option<&str>,
    stop_value: Option<f64>,
) -> Result<MarkovSolution> {
    let mut solution = chain
        .solve()
        .map_err(|e| anyhow::anyhow!("Markov chain solve failed: {e}"))?;

    if let Some(target_state) = stop_state {
        let Some(spec) = chain.transient_states.iter().find(|s| s.name == target_state) else {
            let available: Vec<&str> = chain
                .transient_states
                .iter()
                .map(|s| s.name.as_str())
                .collect();
            bail!(
                "Transient state \"{target_state}\" not found in Markov chain (available: {})",
                if available.is_empty() {
                    "none".to_string()
                } else {
                    available.join(", ")
                }
            );
        };
        let sell_val = stop_value.or(spec.stop_value).unwrap_or(0.0);
        let cf = chain
            .stop_counterfactual(target_state, sell_val)
            .map_err(|e| anyhow::anyhow!("Stop counterfactual failed: {e}"))?;
        if let Some(existing) = solution
            .stop_counterfactuals
            .iter_mut()
            .find(|c| c.state == target_state)
        {
            *existing = cf;
        } else {
            solution.stop_counterfactuals.push(cf);
        }
    }

    Ok(solution)
}

/// Execute `pcb markov` and return formatted terminal output or pretty JSON.
pub fn run_markov(args: &MarkovArgs) -> Result<String> {
    let raw = std::fs::read_to_string(&args.file)
        .with_context(|| format!("Failed to read Markov chain JSON at {}", args.file.display()))?;
    let chain: MarkovChain = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid MarkovChain JSON in {}", args.file.display()))?;
    let solution = solve_markov_chain(&chain, args.stop_state.as_deref(), args.stop_value)?;

    if args.json {
        serde_json::to_string_pretty(&solution)
            .context("Failed to serialize MarkovSolution to JSON")
    } else {
        Ok(format_markov_terminal(
            &chain,
            &solution,
            args.stop_state.as_deref(),
        ))
    }
}

/// Format a `MarkovSolution` into a crisp human terminal readout.
pub fn format_markov_terminal(
    chain: &MarkovChain,
    solution: &MarkovSolution,
    focused_stop_state: Option<&str>,
) -> String {
    let mut out = String::new();
    let title = if solution.name.is_empty() {
        "Unnamed Chain"
    } else {
        solution.name.as_str()
    };
    let _ = writeln!(
        out,
        "=== Absorbing Markov Chain: {} (start: {}) ===",
        title, solution.start_state
    );
    let _ = writeln!(
        out,
        "Expected: Steps {:.2} | Base {} | Currency {} | Total Cost {}",
        solution.expected_steps,
        fmt_div(solution.base_cost),
        fmt_div(solution.expected_currency_cost),
        fmt_div(solution.expected_total_cost),
    );
    let _ = writeln!(
        out,
        "Value:    Payout {} | Net EV {} | ROI {:+.1}%",
        fmt_div(solution.expected_payout),
        fmt_signed_div(solution.expected_net_ev),
        solution.roi_pct,
    );

    if !solution.absorption_probabilities.is_empty() {
        let payout_map: HashMap<&str, f64> = chain
            .absorbing_states
            .iter()
            .map(|s| (s.name.as_str(), s.payout))
            .collect();
        let _ = writeln!(out);
        let _ = writeln!(out, "Terminal Outcomes:");
        let _ = writeln!(
            out,
            "  {:<24} {:>9} {:>10} {:>12}",
            "Absorbing State", "Prob", "Payout", "EV Contrib"
        );
        let _ = writeln!(out, "  {}", "-".repeat(60));
        for (name, prob) in &solution.absorption_probabilities {
            let payout = payout_map.get(name.as_str()).copied().unwrap_or(0.0);
            let contrib = prob * payout;
            let _ = writeln!(
                out,
                "  {:<24} {:>9} {:>10} {:>12}",
                truncate_chars(name, 24),
                fmt_pct(*prob),
                fmt_div(payout),
                fmt_div(contrib),
            );
        }
    }

    if !chain.transient_states.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Transient States:");
        let _ = writeln!(
            out,
            "  {:<18} {:<20} {:>8} {:>8} {:>8} {:>11}",
            "State", "Action", "Cost", "Visits", "Steps", "Continue EV"
        );
        let _ = writeln!(out, "  {}", "-".repeat(79));
        for st in &chain.transient_states {
            let visits = solution
                .expected_visits
                .get(&st.name)
                .copied()
                .unwrap_or(0.0);
            let steps = solution
                .state_expected_steps
                .get(&st.name)
                .copied()
                .unwrap_or(0.0);
            let cont_ev = solution
                .state_continue_ev
                .get(&st.name)
                .copied()
                .unwrap_or(0.0);
            let act = if st.action.is_empty() {
                "-"
            } else {
                st.action.as_str()
            };
            let _ = writeln!(
                out,
                "  {:<18} {:<20} {:>8} {:>8.2} {:>8.2} {:>11}",
                truncate_chars(&st.name, 18),
                truncate_chars(act, 20),
                fmt_div(st.cost),
                visits,
                steps,
                fmt_signed_div(cont_ev),
            );
        }
    }

    if !solution.stop_counterfactuals.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Stop-Point Counterfactuals:");
        let _ = writeln!(
            out,
            "  {:<16} {:>7} {:>9} {:>9} {:>10} {:>10}  Verdict",
            "State", "Visits", "Cont EV", "Stop Val", "Local dEV", "Global dEV"
        );
        let _ = writeln!(out, "  {}", "-".repeat(82));
        for cf in &solution.stop_counterfactuals {
            let marker = if focused_stop_state == Some(cf.state.as_str()) {
                "*"
            } else {
                " "
            };
            let lbl = format!("{marker}{}", truncate_chars(&cf.state, 15));
            let _ = writeln!(
                out,
                "  {:<16} {:>7.2} {:>9} {:>9} {:>10} {:>10}  {}",
                lbl,
                cf.expected_visits,
                fmt_signed_div(cf.continue_ev),
                fmt_div(cf.stop_sell_value),
                fmt_signed_div(cf.local_delta),
                fmt_signed_div(cf.global_delta),
                cf.recommendation,
            );
        }
    }

    out
}

/// Run a `FunnelRecipe` simulation according to CLI arguments (testable without disk I/O).
pub fn simulate_funnel_for_args(recipe: &FunnelRecipe, args: &FunnelArgs) -> FunnelReport {
    let mults: &[f64] = if args.sensitivity {
        DEFAULT_SENSITIVITY_MULTS
    } else {
        &[]
    };
    simulate_funnel_with_sensitivity(
        recipe,
        args.trials,
        args.batch,
        args.seed,
        args.sensitivity_target.into(),
        mults,
    )
}

/// Execute `pcb funnel` and return formatted terminal output or pretty JSON.
pub fn run_funnel(args: &FunnelArgs) -> Result<String> {
    let raw = std::fs::read_to_string(&args.file)
        .with_context(|| format!("Failed to read funnel recipe JSON at {}", args.file.display()))?;
    let recipe: FunnelRecipe = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid FunnelRecipe JSON in {}", args.file.display()))?;
    let report = simulate_funnel_for_args(&recipe, args);

    if args.json {
        serde_json::to_string_pretty(&report).context("Failed to serialize FunnelReport to JSON")
    } else {
        Ok(format_funnel_terminal(&report))
    }
}

/// Format a `FunnelReport` into a crisp human terminal readout.
pub fn format_funnel_terminal(report: &FunnelReport) -> String {
    let mut out = String::new();
    let title = if report.recipe_name.is_empty() {
        "Unnamed Funnel"
    } else {
        report.recipe_name.as_str()
    };
    let _ = writeln!(
        out,
        "=== Monte Carlo Profit Funnel: {} ({} trials, batch={}, seed={}) ===",
        title, report.trials, report.batch_size, report.seed
    );
    let _ = writeln!(
        out,
        "Per Craft: Mean Cost {} | Mean Rev {} | Net EV {} | ROI {:+.1}%",
        fmt_div(report.mean_cost_div),
        fmt_div(report.mean_revenue_div),
        fmt_signed_div(report.net_ev_div),
        report.roi_pct,
    );
    let _ = writeln!(
        out,
        "Rates:     Hit {} | P(Profit > 0): {} | Profit p10/p50/p90: {} / {} / {}",
        fmt_pct(report.hit_rate),
        fmt_pct(report.prob_profit_single),
        fmt_signed_div(report.p10_profit_div),
        fmt_signed_div(report.p50_profit_div),
        fmt_signed_div(report.p90_profit_div),
    );
    let _ = writeln!(
        out,
        "Batch x{}: Bankroll p50/p90: {} / {} | Batch Net p10/p50/p90: {} / {} / {} | P(Loss): {}",
        report.batch_size,
        fmt_div(report.batch_bankroll_p50_div),
        fmt_div(report.batch_bankroll_p90_div),
        fmt_signed_div(report.batch_profit_p10_div),
        fmt_signed_div(report.batch_profit_p50_div),
        fmt_signed_div(report.batch_profit_p90_div),
        fmt_pct(report.prob_net_loss_batch),
    );

    if !report.outcomes.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Outcome Breakdown:");
        let _ = writeln!(
            out,
            "  {:<22} {:<5} {:>7} {:>7} {:>9} {:>9} {:>10} {:>8}",
            "Outcome", "Type", "Count", "Rate", "Cost", "Revenue", "Net", "Rev Shr"
        );
        let _ = writeln!(out, "  {}", "-".repeat(86));
        for o in &report.outcomes {
            let kind = if o.is_hit { "HIT" } else { "EXIT" };
            let _ = writeln!(
                out,
                "  {:<22} {:<5} {:>7} {:>7} {:>9} {:>9} {:>10} {:>8}",
                truncate_chars(&o.label, 22),
                kind,
                o.count,
                fmt_pct(o.rate),
                fmt_div(o.mean_cost_div),
                fmt_div(o.mean_revenue_div),
                fmt_signed_div(o.mean_net_profit_div),
                fmt_pct(o.revenue_share),
            );
        }
    }

    if !report.sensitivity.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "1D Sensitivity Sweep:");
        let _ = writeln!(
            out,
            "  {:>6} {:>10} {:>9} {:>9} {:>10} {:>8} {:>7} {:>9}",
            "Mult", "Param", "Cost", "Revenue", "Net EV", "ROI %", "Hit %", "BatchLoss"
        );
        let _ = writeln!(out, "  {}", "-".repeat(78));
        for pt in &report.sensitivity {
            let _ = writeln!(
                out,
                "  {:>5.2}x {:>10} {:>9} {:>9} {:>10} {:>+7.1}% {:>7} {:>9}",
                pt.multiplier,
                fmt_div(pt.parameter_value_div),
                fmt_div(pt.mean_cost_div),
                fmt_div(pt.mean_revenue_div),
                fmt_signed_div(pt.net_ev_div),
                pt.roi_pct,
                fmt_pct(pt.hit_rate),
                fmt_pct(pt.prob_net_loss_batch),
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_sim::{FunnelStep, MarkovTransition};

    fn sample_poe2db() -> Poe2Db {
        let json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {
                        "family": "MovementVelocity",
                        "tags": ["speed"],
                        "tiers": [
                            {"ilvl": 82, "weight": 1000, "str": "35% increased Movement Speed", "name": "Hellion's"},
                            {"ilvl": 65, "weight": 1000, "str": "30% increased Movement Speed", "name": "Cheetah's"}
                        ]
                    },
                    {
                        "family": "IncreasedLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 50, "weight": 2000, "str": "+(60-79) to maximum Life", "name": "Virile"},
                            {"ilvl": 82, "weight": 2000, "str": "+(80-99) to maximum Life", "name": "Athlete's"}
                        ]
                    },
                    {
                        "family": "IncreasedMana",
                        "tags": ["mana"],
                        "tiers": [
                            {"ilvl": 75, "weight": 3000, "str": "+(50-69) to maximum Mana", "name": "Sapphire"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "FireResistance",
                        "tags": ["resistance"],
                        "tiers": [
                            {"ilvl": 60, "weight": 1000, "str": "+(36-40)% to Fire Resistance", "name": "of the Magma"}
                        ]
                    }
                ]
            }
        }"#;
        Poe2Db::load_from_str(json).expect("load sample poe2db")
    }

    #[test]
    fn odds_terminal_and_json_cover_blocking_and_two_draw() {
        let db = sample_poe2db();
        let args = OddsArgs {
            slot: "Boots (INT)".into(),
            target: vec!["MovementVelocity".into()],
            ilvl: 82,
            grade: Some(GradeArg::Greater),
            mechanic: MechanicArg::Exalt,
            side: SideArg::Prefix,
            block: vec!["IncreasedLife".into()],
            two_draw: true,
            cost_div: Some(0.25),
            max_tier: Some(1),
            echoes: 0,
            choices: 3,
            open_prefixes: None,
            open_suffixes: None,
            side_split: false,
            essence_family: None,
            bloodvial_total: 10,
            bloodvial_hits: 1,
            bloodvial_min_ilvl: 65,
            league: None,
            poe2db: None,
            json: false,
        };
        let report = compute_odds_for_args(&db, &args, &SolverPrices::default());
        assert!(report.hit_prob > 0.0);
        assert!(report.draw2_conditional_prob.is_some());
        assert!(report.block_impact.is_some());
        assert!((report.attempt_cost_div - 0.25).abs() < 1e-9);

        let term = format_odds_terminal(&report);
        assert!(term.contains("Crafting Odds: Boots (INT)"));
        assert!(term.contains("2-Draw Omen"));
        assert!(term.contains("Mod Blocking Impact"));
        assert!(term.contains("MovementVelocity"));

        let raw_json = serde_json::to_string_pretty(&report).expect("serialize odds");
        let parsed: OddsReport = serde_json::from_str(&raw_json).expect("deserialize odds");
        assert_eq!(parsed.slot_key, "Boots (INT)");
    }

    #[test]
    fn sweetspot_detects_dilution_cliff_and_formats_table() {
        let db = sample_poe2db();
        let args = SweetspotArgs {
            slot: "Boots (INT)".into(),
            target: vec!["Movement Speed".into()],
            side: SideArg::Prefix,
            min_ilvl: 1,
            max_ilvl: 84,
            grade: GradeArg::Normal,
            max_tier: None,
            block: Vec::new(),
            two_draw: false,
            side_split: false,
            cost_div: Some(0.10),
            league: None,
            poe2db: None,
            json: false,
        };
        let report = compute_sweetspot_for_args(&db, &args);
        assert_eq!(report.optimal_ilvl, Some(65));
        assert!(report.worst_dilution_cliff.is_some());
        let term = format_sweetspot_terminal(&report);
        assert!(term.contains("iLvl Sweetspot Analyzer: Boots (INT)"));
        assert!(term.contains("Optimal:  ilvl 65"));
        assert!(term.contains("iLvl Breakpoints"));
        assert!(term.contains("Top Dilution Traps"));
    }

    #[test]
    fn markov_solves_chain_and_applies_stop_state_override() {
        let chain = MarkovChain::new("Test Boots Tree", "START", 2.0)
            .add_transient(
                "START",
                "Essence",
                1.0,
                vec![
                    MarkovTransition::new("MID", 0.5),
                    MarkovTransition::new("BRICK", 0.5),
                ],
                None,
            )
            .add_transient(
                "MID",
                "Exalt",
                2.0,
                vec![
                    MarkovTransition::new("HIT", 0.5),
                    MarkovTransition::new("BRICK", 0.5),
                ],
                Some(5.0),
            )
            .add_absorbing("HIT", 12.0)
            .add_absorbing("BRICK", 0.5);

        let sol = solve_markov_chain(&chain, Some("MID"), Some(8.0)).expect("solve markov");
        let cf = sol
            .stop_counterfactuals
            .iter()
            .find(|c| c.state == "MID")
            .expect("MID counterfactual present");
        assert!(cf.recommend_stop);
        assert!((cf.stop_sell_value - 8.0).abs() < 1e-9);

        let term = format_markov_terminal(&chain, &sol, Some("MID"));
        assert!(term.contains("Absorbing Markov Chain: Test Boots Tree"));
        assert!(term.contains("Terminal Outcomes:"));
        assert!(term.contains("Stop-Point Counterfactuals:"));
        assert!(term.contains("*MID"));
        assert!(term.contains("STOP & SELL"));
    }

    #[test]
    fn funnel_respects_sensitivity_flag_and_formats_tables() {
        let recipe = FunnelRecipe::new(
            "Test Ring Funnel",
            1.5,
            18.0,
            vec![
                FunnelStep::gate("Exalt 1", 0.5, 0.4, 0.5),
                FunnelStep::gate("Desecrate", 1.0, 0.5, 2.0),
            ],
        );

        let base_args = FunnelArgs {
            file: PathBuf::from("recipe.json"),
            trials: 500,
            batch: 10,
            seed: 42,
            sensitivity: false,
            sensitivity_target: SensitivityTargetArg::StepCosts,
            json: false,
        };
        let rep_no_sens = simulate_funnel_for_args(&recipe, &base_args);
        assert!(rep_no_sens.sensitivity.is_empty());

        let mut sens_args = base_args.clone();
        sens_args.sensitivity = true;
        let rep_sens = simulate_funnel_for_args(&recipe, &sens_args);
        assert_eq!(rep_sens.sensitivity.len(), DEFAULT_SENSITIVITY_MULTS.len());

        let term = format_funnel_terminal(&rep_sens);
        assert!(term.contains("Monte Carlo Profit Funnel: Test Ring Funnel"));
        assert!(term.contains("Outcome Breakdown:"));
        assert!(term.contains("1D Sensitivity Sweep:"));
    }

    #[test]
    fn load_league_prices_uses_cached_pricebook_and_falls_back_when_empty() {
        let tmp = std::env::temp_dir().join(format!(
            "pcb-craft-sim-prices-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // Empty ninja cache falls back cleanly to SolverPrices defaults
        let fallback = load_league_prices(&tmp, "TestLeague");
        let defaults = SolverPrices::default();
        assert!((fallback.cpd - defaults.cpd).abs() < 1e-9);
        assert!((fallback.greater_exalt - defaults.greater_exalt).abs() < 1e-9);
        assert_eq!(fallback.live_resolved, 0);

        // Populated on-disk ninja cache resolves live currency prices via SolverPrices::from_lookup
        let league_dir = tmp.join("ninja").join("TestLeague");
        std::fs::create_dir_all(&league_dir).unwrap();
        let currency_body = serde_json::json!({
            "core": {
                "primary": "divine",
                "rates": { "divine": 1.0, "chaos": 50.0, "exalted": 500.0 }
            },
            "items": [
                { "id": "greater-ex", "name": "Greater Exalted Orb" },
                { "id": "perfect-ex", "name": "Perfect Exalted Orb" }
            ],
            "lines": [
                { "id": "greater-ex", "primaryValue": 0.1 },
                { "id": "perfect-ex", "primaryValue": 1.2 }
            ]
        });
        let cached = serde_json::json!({
            "fetched_at": "2026-12-18T00:00:00Z",
            "etag": null,
            "body": currency_body.to_string()
        });
        std::fs::write(
            league_dir.join("Currency.json"),
            serde_json::to_string(&cached).unwrap(),
        )
        .unwrap();

        let live = load_league_prices(&tmp, "TestLeague");
        assert!((live.cpd - 50.0).abs() < 1e-9);
        assert!((live.ex_per_div - 500.0).abs() < 1e-9);
        assert!((live.greater_exalt - 5.0).abs() < 1e-9);
        assert!((live.perfect_exalt - 60.0).abs() < 1e-9);
        assert_eq!(live.live_resolved, 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn missing_poe2db_produces_friendly_error() {
        let tmp = std::env::temp_dir().join(format!("pcb-missing-db-{}", std::process::id()));
        let err = resolve_poe2db_path(None, Some(&tmp), &tmp, "Conquerors of Wraeclast")
            .expect_err("should fail cleanly when missing");
        let msg = format!("{err}");
        assert!(msg.contains("poe2db_1_0.json"));
        assert!(msg.contains("--poe2db"));
    }
}
