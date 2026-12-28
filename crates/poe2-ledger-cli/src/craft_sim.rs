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
use poe2_craft_solver::WELL_CHOICES;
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
    ForgemarkUpgrade,
    Ancient,
}

impl From<GradeArg> for CurrencyGrade {
    fn from(value: GradeArg) -> Self {
        match value {
            GradeArg::Normal => Self::Normal,
            GradeArg::Greater => Self::Greater,
            GradeArg::Perfect => Self::Perfect,
            GradeArg::Forgemark => Self::ForgemarkBase,
            GradeArg::ForgemarkUpgrade => Self::ForgemarkUpgrade,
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
    #[arg(long, allow_negative_numbers = true)]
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
    #[arg(long, allow_negative_numbers = true)]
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

/// Locate `poe2db_1_0.json` using `--poe2db` override, the active league directory,
/// `<data_dir>/poe2db_1_0.json`, `<exe_dir>/data/poe2db_1_0.json`, or the default
/// `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\poe2db_1_0.json` fallback.
pub fn resolve_poe2db_path(
    override_path: Option<&Path>,
    explicit_state_dir: Option<&Path>,
    data_dir: &Path,
    league: &str,
) -> Result<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let default_league_dir = resolve_league_dir(league);
    resolve_poe2db_path_inner(
        override_path,
        explicit_state_dir,
        data_dir,
        exe_dir.as_deref(),
        &default_league_dir,
        league,
    )
}

fn resolve_poe2db_path_inner(
    override_path: Option<&Path>,
    explicit_state_dir: Option<&Path>,
    data_dir: &Path,
    exe_dir: Option<&Path>,
    default_league_dir: &Path,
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

    let mut candidates: Vec<PathBuf> = Vec::with_capacity(4);
    let mut push_unique = |p: PathBuf| {
        if !candidates.iter().any(|existing| existing == &p) {
            candidates.push(p);
        }
    };

    if let Some(root) = explicit_state_dir {
        push_unique(league_dir_under(root, league).join(POE2DB_FILENAME));
    } else {
        push_unique(default_league_dir.join(POE2DB_FILENAME));
    }
    push_unique(data_dir.join(POE2DB_FILENAME));
    if let Some(ed) = exe_dir {
        push_unique(ed.join("data").join(POE2DB_FILENAME));
    }
    if explicit_state_dir.is_some() {
        push_unique(default_league_dir.join(POE2DB_FILENAME));
    }

    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    let mut searched = String::new();
    for (idx, c) in candidates.iter().enumerate() {
        let _ = writeln!(searched, "  {}. {}", idx + 1, c.display());
    }
    bail!(
        "Could not locate {POE2DB_FILENAME} for league \"{league}\".\n\
         Searched:\n{searched}\
         Place {POE2DB_FILENAME} in your league or data directory, or pass --poe2db <PATH>."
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

/// Load any additional slot keys present in a custom `poe2db_1_0.json` beyond the
/// built-in `KNOWN_POE2DB_SLOTS` table so case-insensitive matching and suggestions stay exact.
pub(crate) fn extra_slot_keys_if_needed(db: &Poe2Db, path: &Path) -> Vec<String> {
    if poe2_craft_sim::odds::loaded_slot_keys(db).len() >= db.slot_count() {
        return Vec::new();
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(top) = serde_json::from_str::<HashMap<String, serde_json::Value>>(&raw) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = top
        .into_iter()
        .filter(|(k, v)| k != "_meta" && v.is_object() && db.slot_db(k).is_some())
        .map(|(k, _)| k)
        .collect();
    keys.sort();
    keys
}

/// Validate `pcb odds` CLI arguments before evaluation.
pub fn validate_odds_args(args: &OddsArgs) -> Result<()> {
    poe2_craft_sim::odds::validate_cost_div(args.cost_div).map_err(|e| anyhow::anyhow!(e))?;
    poe2_craft_sim::odds::validate_max_tier(args.max_tier).map_err(|e| anyhow::anyhow!(e))?;
    if !(1..=WELL_CHOICES).contains(&usize::from(args.choices)) {
        bail!("Invalid --choices value ({}): the Well of Souls offers 1 to {WELL_CHOICES} mods.", args.choices);
    }
    if args.bloodvial_total == 0 {
        bail!("Invalid --bloodvial-total value (0): must be >= 1.");
    }
    if args.bloodvial_hits > args.bloodvial_total {
        bail!(
            "Invalid Bloodvial counts: --bloodvial-hits ({}) cannot exceed --bloodvial-total ({}).",
            args.bloodvial_hits,
            args.bloodvial_total
        );
    }
    Ok(())
}

/// Validate `pcb sweetspot` CLI arguments before evaluation.
pub fn validate_sweetspot_args(args: &SweetspotArgs) -> Result<()> {
    poe2_craft_sim::odds::validate_cost_div(args.cost_div).map_err(|e| anyhow::anyhow!(e))?;
    poe2_craft_sim::odds::validate_max_tier(args.max_tier).map_err(|e| anyhow::anyhow!(e))?;
    if args.min_ilvl == 0 {
        bail!("Invalid --min-ilvl value (0): must be >= 1.");
    }
    if args.min_ilvl > args.max_ilvl {
        bail!(
            "Invalid ilvl range: --min-ilvl ({}) cannot exceed --max-ilvl ({}).",
            args.min_ilvl,
            args.max_ilvl
        );
    }
    Ok(())
}

pub(crate) fn load_league_prices(state_dir: &Path, league: &str) -> SolverPrices {
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_cached_book(league);
    crate::item_cmd::solver_prices_from_book(&book)
}

/// Partition CLI `--target` inputs into exact `Poe2Db` family keys (including friendly aliases)
/// vs family/text/name substring matchers.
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
        if poe2_craft_sim::odds::resolve_target_alias(trimmed).is_some()
            || known_families.is_empty()
            || known_families.contains(&trimmed.to_ascii_lowercase())
        {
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
            choices: args.choices,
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
            sevira: false,
        },
    }
}

fn format_grade_label(grade: CurrencyGrade) -> String {
    match grade {
        CurrencyGrade::Normal => "Normal (min 0)".to_string(),
        CurrencyGrade::ForgemarkBase => "Forgemark Base (min 1, ilvl <= 64)".to_string(),
        CurrencyGrade::ForgemarkUpgrade => "Forgemark Upgrade (Sanguar, ilvl <= 35)".to_string(),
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
            sevira,
        } => format!(
            "Bloodvial{} [{matching_candidates}/{total_candidates} mods, min ilvl {min_item_ilvl}]",
            if *sevira { " (Sevira)" } else { "" }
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
    validate_odds_args(args)?;
    let (db, path) = load_poe2db(args.poe2db.as_deref(), explicit_state_dir, data_dir, league)?;
    let extra_slots = extra_slot_keys_if_needed(&db, &path);
    let prices = load_league_prices(state_dir, league);
    let report = if extra_slots.is_empty() {
        compute_odds_for_args(&db, args, &prices)?
    } else {
        compute_odds_for_args_with_slots(&db, args, &prices, &extra_slots)?
    };

    if args.json {
        serde_json::to_string_pretty(&report).context("Failed to serialize OddsReport to JSON")
    } else {
        Ok(format_odds_terminal(&report))
    }
}

/// Pure computation helper for `pcb odds` (testable without disk I/O).
pub fn compute_odds_for_args(
    db: &Poe2Db,
    args: &OddsArgs,
    prices: &SolverPrices,
) -> Result<OddsReport> {
    compute_odds_for_args_with_slots(db, args, prices, &[])
}

fn compute_odds_for_args_with_slots(
    db: &Poe2Db,
    args: &OddsArgs,
    prices: &SolverPrices,
    extra_slot_keys: &[String],
) -> Result<OddsReport> {
    validate_odds_args(args)?;
    let slot_key = poe2_craft_sim::odds::resolve_slot_key_with_candidates(
        db,
        &args.slot,
        extra_slot_keys,
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    let (target_families, target_text_contains) = partition_targets(db, &slot_key, &args.target);
    let req = OddsRequest {
        slot_key,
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
    poe2_craft_sim::odds::validate_odds_request_with_slots(db, &req, extra_slot_keys)
        .map_err(|e| anyhow::anyhow!(e))?;
    Ok(compute_odds_with_prices(db, &req, prices))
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
    if !report.missing_price_currencies.is_empty() {
        let _ = writeln!(
            out,
            "Cost: Unavailable (missing prices: {})",
            report.missing_price_currencies.join(", "),
        );
    } else {
        let _ = writeln!(
            out,
            "Cost:     Per Try {} | Avg {} | 63% CI: {} | 80% CI: {} | 90% CI: {}",
            fmt_div(report.attempt_cost_div),
            fmt_opt_f64(report.expected_cost_div, 2, "d"),
            fmt_opt_f64(report.ci_63_cost_div, 2, "d"),
            fmt_opt_f64(report.ci_80_cost_div, 2, "d"),
            fmt_opt_f64(report.ci_90_cost_div, 2, "d"),
        );
    }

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
            "Side",
            "Tier",
            "iLvl",
            "Weight",
            // A bone offers several mods at once, so this is the chance that the mod is among them.
            if matches!(report.mechanic, CraftMechanic::Desecrate { .. }) { "Offered" } else { "Draw1" },
            "Family"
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
    } else if report.target_weight <= 0.0 && !report.suggestions.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Suggestions: Target matched 0 weight on \"{}\" ({}). Try: {}",
            report.slot_key,
            report.side.as_str(),
            report.suggestions.join(", ")
        );
    }

    write_estimates(&mut out, &report.estimates);

    if !report.warnings.is_empty() {
        let _ = writeln!(out);
        for w in &report.warnings {
            let _ = writeln!(out, "WARN: {w}");
        }
    }

    out
}

/// Say what the odds assume because the game data does not have it.
fn write_estimates(out: &mut String, estimates: &[String]) {
    if !estimates.is_empty() {
        let _ = writeln!(out);
    }
    for e in estimates {
        let _ = writeln!(out, "{e}");
    }
}

/// Execute `pcb sweetspot` and return formatted terminal output or pretty JSON.
pub fn run_sweetspot(
    args: &SweetspotArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    data_dir: &Path,
) -> Result<String> {
    validate_sweetspot_args(args)?;
    let (db, path) = load_poe2db(args.poe2db.as_deref(), explicit_state_dir, data_dir, league)?;
    let extra_slots = extra_slot_keys_if_needed(&db, &path);
    let report = if extra_slots.is_empty() {
        compute_sweetspot_for_args(&db, args)?
    } else {
        compute_sweetspot_for_args_with_slots(&db, args, &extra_slots)?
    };

    if args.json {
        serde_json::to_string_pretty(&report).context("Failed to serialize SweetspotReport to JSON")
    } else {
        Ok(format_sweetspot_terminal(&report))
    }
}

/// Pure computation helper for `pcb sweetspot` (testable without disk I/O).
pub fn compute_sweetspot_for_args(db: &Poe2Db, args: &SweetspotArgs) -> Result<SweetspotReport> {
    compute_sweetspot_for_args_with_slots(db, args, &[])
}

fn compute_sweetspot_for_args_with_slots(
    db: &Poe2Db,
    args: &SweetspotArgs,
    extra_slot_keys: &[String],
) -> Result<SweetspotReport> {
    validate_sweetspot_args(args)?;
    let slot_key = poe2_craft_sim::odds::resolve_slot_key_with_candidates(
        db,
        &args.slot,
        extra_slot_keys,
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    let (target_families, target_text_contains) = partition_targets(db, &slot_key, &args.target);
    let req = SweetspotRequest {
        slot_key,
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
    poe2_craft_sim::sweetspot::validate_sweetspot_request_with_slots(db, &req, extra_slot_keys)
        .map_err(|e| anyhow::anyhow!(e))?;
    Ok(analyze_sweetspot(db, &req))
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
    if report.optimal_ilvl.is_none() && !report.suggestions.is_empty() {
        let _ = writeln!(out, "Suggest:  Try: {}", report.suggestions.join(", "));
    }
    write_estimates(&mut out, &report.estimates);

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
        let report = compute_odds_for_args(&db, &args, &SolverPrices::default())
            .expect("valid odds args should succeed");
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
        let report =
            compute_sweetspot_for_args(&db, &args).expect("valid sweetspot args should succeed");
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

        // Empty ninja cache returns empty price map (zero stale hardcoded defaults)
        let empty_pr = load_league_prices(&tmp, "TestLeague");
        assert!((empty_pr.cpd - 22.5).abs() < 1e-9);
        assert_eq!(empty_pr.price_chaos("Greater Exalted Orb"), None);
        assert_eq!(empty_pr.live_count(), 0);

        // Populated on-disk ninja cache resolves live currency prices into the dynamic price map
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
        assert!((live.price_chaos("Greater Exalted Orb").unwrap() - 5.0).abs() < 1e-9);
        assert!((live.price_chaos("Perfect Exalted Orb").unwrap() - 60.0).abs() < 1e-9);
        assert_eq!(live.live_count(), 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn missing_poe2db_produces_friendly_error() {
        let tmp = std::env::temp_dir().join(format!("pcb-missing-db-{}", std::process::id()));
        let err = resolve_poe2db_path(None, Some(&tmp), &tmp, "NonexistentTestLeague")
            .expect_err("should fail cleanly when missing");
        let msg = format!("{err}");
        assert!(msg.contains("poe2db_1_0.json"), "msg={msg}");
        assert!(msg.contains("--poe2db"), "msg={msg}");
    }

    #[test]
    fn resolve_poe2db_path_checks_exe_data_and_default_league_fallbacks() {
        let base = std::env::temp_dir().join(format!("pcb-db-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let fresh_state = base.join("fresh_state");
        let empty_data = base.join("empty_data");
        let exe_dir = base.join("exe_dir");
        let exe_data = exe_dir.join("data");
        let default_league = base.join("default_appdata").join("leagues").join("test_league");
        std::fs::create_dir_all(&fresh_state).unwrap();
        std::fs::create_dir_all(&empty_data).unwrap();
        std::fs::create_dir_all(&exe_data).unwrap();
        std::fs::create_dir_all(&default_league).unwrap();

        // 1. Default league fallback found when fresh --state-dir, data_dir, and exe_dir/data are empty
        let default_db = default_league.join(POE2DB_FILENAME);
        std::fs::write(&default_db, "{}").unwrap();
        let found_default = resolve_poe2db_path_inner(
            None,
            Some(&fresh_state),
            &empty_data,
            Some(&exe_dir),
            &default_league,
            "Test League",
        )
        .expect("should fall back to default league dir");
        assert_eq!(found_default, default_db);

        // 2. <exe_dir>/data/poe2db_1_0.json takes priority over default league fallback
        let exe_db = exe_data.join(POE2DB_FILENAME);
        std::fs::write(&exe_db, "{}").unwrap();
        let found_exe = resolve_poe2db_path_inner(
            None,
            Some(&fresh_state),
            &empty_data,
            Some(&exe_dir),
            &default_league,
            "Test League",
        )
        .expect("should resolve exe_dir/data fallback");
        assert_eq!(found_exe, exe_db);

        // 3. <data_dir>/poe2db_1_0.json takes priority over exe_dir/data
        let data_db = empty_data.join(POE2DB_FILENAME);
        std::fs::write(&data_db, "{}").unwrap();
        let found_data = resolve_poe2db_path_inner(
            None,
            Some(&fresh_state),
            &empty_data,
            Some(&exe_dir),
            &default_league,
            "Test League",
        )
        .expect("should resolve data_dir");
        assert_eq!(found_data, data_db);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn odds_terminal_shows_unavailable_cost_and_warnings_when_prices_missing() {
        let db = sample_poe2db();
        let mut args = base_odds_args();
        args.grade = Some(GradeArg::Greater);
        args.cost_div = None;

        // Empty SolverPrices leaves Greater Exalted Orb unpriced
        let report = compute_odds_for_args(&db, &args, &SolverPrices::default())
            .expect("odds with empty prices should succeed with warnings");
        assert!(
            !report.missing_price_currencies.is_empty(),
            "expected missing_price_currencies to be populated"
        );
        assert!(
            !report.warnings.is_empty(),
            "expected warnings to be populated when currency price is missing"
        );

        let term = format_odds_terminal(&report);
        let expected_cost_line = format!(
            "Cost: Unavailable (missing prices: {})",
            report.missing_price_currencies.join(", ")
        );
        assert!(
            term.contains(&expected_cost_line),
            "expected `{expected_cost_line}`, got:\n{term}"
        );
        assert!(
            term.contains("Greater Exalted Orb"),
            "expected Greater Exalted Orb in missing prices:\n{term}"
        );
        assert!(
            !term.contains("Per Try 0.00d"),
            "must NOT print fake Per Try 0.00d when prices are missing:\n{term}"
        );
        for w in &report.warnings {
            assert!(
                term.contains(&format!("WARN: {w}")),
                "missing warning `{w}` in terminal output:\n{term}"
            );
        }
    }

    #[test]
    fn odds_that_depend_on_estimates_say_so() {
        let db = Poe2Db::load_from_str(
            r#"{"Ring": {
                "prefix": [{"family": "IncreasedLife", "tiers": [{"ilvl": 1, "weight": 1000, "str": "+(10-19) to maximum Life"}]},
                           {"family": "IncreasedMana", "tiers": [{"ilvl": 1, "weight": 1000, "str": "+(10-19) to maximum Mana"}]}],
                "suffix": [],
                "desecrated_prefix": [{"ilvl": 65, "weight": 1, "family": "A", "lord": "Kurgal", "str": "a"},
                                      {"ilvl": 65, "weight": 1, "family": "B", "lord": "Kurgal", "str": "b"}]
            }}"#,
        )
        .expect("pool loads");
        let mut args = base_odds_args();
        args.slot = "Ring".into();
        args.target = vec!["IncreasedLife".into()];
        args.cost_div = Some(0.1);
        let show = |args: &OddsArgs| {
            format_odds_terminal(&compute_odds_for_args(&db, args, &SolverPrices::default()).expect("valid"))
        };
        assert!(!show(&args).contains("Estimate"));
        args.mechanic = MechanicArg::Desecrate;
        let bone = show(&args);
        assert!(bone.contains("Estimate (likely): one Well of Souls choice is always"), "{bone}");
        assert!(bone.contains("Offered"), "{bone}");
        args.ilvl = 64;
        assert!(!show(&args).contains("Estimate"));
    }

    #[test]
    fn odds_and_sweetspot_cli_support_aliases_and_display_zero_weight_suggestions() {
        let db = sample_poe2db();

        // Friendly alias "ms" hits MovementVelocity in pcb odds
        let odds_ms = OddsArgs {
            slot: "Boots (INT)".into(),
            target: vec!["ms".into()],
            ilvl: 82,
            grade: None,
            mechanic: MechanicArg::Exalt,
            side: SideArg::Prefix,
            block: Vec::new(),
            two_draw: false,
            cost_div: Some(0.1),
            max_tier: None,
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
        let rep_ms = compute_odds_for_args(&db, &odds_ms, &SolverPrices::default())
            .expect("alias odds should succeed");
        assert!(rep_ms.target_weight > 0.0);
        assert!(rep_ms.suggestions.is_empty());

        // Typo miss displays Suggestions in pcb odds terminal output
        let mut odds_miss = odds_ms.clone();
        odds_miss.target = vec!["MovmentVelocity".into()];
        let rep_miss = compute_odds_for_args(&db, &odds_miss, &SolverPrices::default())
            .expect("miss odds on valid slot should succeed");
        assert_eq!(rep_miss.target_weight, 0.0);
        assert!(!rep_miss.suggestions.is_empty());
        let odds_term = format_odds_terminal(&rep_miss);
        assert!(odds_term.contains("Suggestions:"));
        assert!(odds_term.contains("MovementVelocity"));

        // Zero-weight miss displays Suggest line in pcb sweetspot terminal output
        let ss_miss = SweetspotArgs {
            slot: "Boots (INT)".into(),
            target: vec!["MovmentVelocity".into()],
            side: SideArg::Prefix,
            min_ilvl: 1,
            max_ilvl: 84,
            grade: GradeArg::Normal,
            max_tier: None,
            block: Vec::new(),
            two_draw: false,
            side_split: false,
            cost_div: None,
            league: None,
            poe2db: None,
            json: false,
        };
        let rep_ss = compute_sweetspot_for_args(&db, &ss_miss)
            .expect("miss sweetspot on valid slot should succeed");
        assert_eq!(rep_ss.optimal_ilvl, None);
        assert!(!rep_ss.suggestions.is_empty());
        let ss_term = format_sweetspot_terminal(&rep_ss);
        assert!(ss_term.contains("Suggest:"));
        assert!(ss_term.contains("MovementVelocity"));
    }

    fn base_odds_args() -> OddsArgs {
        OddsArgs {
            slot: "Boots (INT)".into(),
            target: vec!["MovementVelocity".into()],
            ilvl: 82,
            grade: None,
            mechanic: MechanicArg::Exalt,
            side: SideArg::Prefix,
            block: Vec::new(),
            two_draw: false,
            cost_div: None,
            max_tier: None,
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
        }
    }

    fn base_sweetspot_args() -> SweetspotArgs {
        SweetspotArgs {
            slot: "Boots (INT)".into(),
            target: vec!["MovementVelocity".into()],
            side: SideArg::Prefix,
            min_ilvl: 1,
            max_ilvl: 84,
            grade: GradeArg::Normal,
            max_tier: None,
            block: Vec::new(),
            two_draw: false,
            side_split: false,
            cost_div: None,
            league: None,
            poe2db: None,
            json: false,
        }
    }

    fn multi_slot_poe2db() -> Poe2Db {
        let json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {
                        "family": "MovementVelocity",
                        "tags": ["speed"],
                        "tiers": [
                            {"ilvl": 82, "weight": 1000, "str": "35% increased Movement Speed", "name": "Hellion's"}
                        ]
                    }
                ],
                "suffix": []
            },
            "Two-Hand Sword": { "prefix": [], "suffix": [] },
            "One-Hand Sword": { "prefix": [], "suffix": [] },
            "Ring": { "prefix": [], "suffix": [] }
        }"#;
        Poe2Db::load_from_str(json).expect("load multi-slot poe2db")
    }

    #[test]
    fn cli_rejects_negative_nan_and_infinite_cost_div() {
        let db = multi_slot_poe2db();
        let prices = SolverPrices::default();

        for bad in [-5.0, -0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut odds = base_odds_args();
            odds.cost_div = Some(bad);
            let err = compute_odds_for_args(&db, &odds, &prices)
                .expect_err("odds must reject bad cost_div");
            assert!(format!("{err}").contains("--cost-div"), "err: {err}");

            let mut ss = base_sweetspot_args();
            ss.cost_div = Some(bad);
            let ss_err =
                compute_sweetspot_for_args(&db, &ss).expect_err("sweetspot must reject bad cost_div");
            assert!(format!("{ss_err}").contains("--cost-div"), "err: {ss_err}");
        }
    }

    #[test]
    fn cli_validates_slot_case_insensitively_and_suggests_closest_slots() {
        let db = multi_slot_poe2db();
        let prices = SolverPrices::default();

        // Case-insensitive valid slot resolves to canonical slot key
        let mut odds_ci = base_odds_args();
        odds_ci.slot = "boots (int)".into();
        let rep = compute_odds_for_args(&db, &odds_ci, &prices)
            .expect("case-insensitive slot must succeed");
        assert_eq!(rep.slot_key, "Boots (INT)");
        assert!(rep.target_weight > 0.0);

        let mut ss_ci = base_sweetspot_args();
        ss_ci.slot = "BOOTS (INT)".into();
        let ss_rep = compute_sweetspot_for_args(&db, &ss_ci)
            .expect("case-insensitive sweetspot slot must succeed");
        assert_eq!(ss_rep.slot_key, "Boots (INT)");
        assert_eq!(ss_rep.optimal_ilvl, Some(82));

        // Typo slot fails with closest suggestion
        let mut odds_typo = base_odds_args();
        odds_typo.slot = "Two Hand Sword".into();
        let err = compute_odds_for_args(&db, &odds_typo, &prices)
            .expect_err("typo slot must fail in odds");
        let msg = format!("{err}");
        assert!(msg.contains("Unknown slot 'Two Hand Sword'"), "msg: {msg}");
        assert!(msg.contains("Closest valid slots: Two-Hand Sword"), "msg: {msg}");

        let mut ss_bogus = base_sweetspot_args();
        ss_bogus.slot = "BogusSlot".into();
        let ss_err = compute_sweetspot_for_args(&db, &ss_bogus)
            .expect_err("bogus slot must fail in sweetspot");
        let ss_msg = format!("{ss_err}");
        assert!(ss_msg.contains("Unknown slot 'BogusSlot'"), "msg: {ss_msg}");
        assert!(ss_msg.contains("Closest valid slots:"), "msg: {ss_msg}");
    }

    #[test]
    fn cli_rejects_inverted_ilvl_range_and_zero_max_tier() {
        let db = multi_slot_poe2db();
        let prices = SolverPrices::default();

        // sweetspot: min_ilvl > max_ilvl
        let mut ss_inv = base_sweetspot_args();
        ss_inv.min_ilvl = 84;
        ss_inv.max_ilvl = 10;
        let err = compute_sweetspot_for_args(&db, &ss_inv)
            .expect_err("min_ilvl > max_ilvl must fail");
        let msg = format!("{err}");
        assert!(msg.contains("--min-ilvl"), "msg: {msg}");
        assert!(msg.contains("--max-ilvl"), "msg: {msg}");

        // sweetspot: min_ilvl == 0
        let mut ss_min0 = base_sweetspot_args();
        ss_min0.min_ilvl = 0;
        let err_min0 =
            compute_sweetspot_for_args(&db, &ss_min0).expect_err("min_ilvl 0 must fail");
        assert!(format!("{err_min0}").contains("--min-ilvl"));

        // sweetspot: max_tier == 0
        let mut ss_tier0 = base_sweetspot_args();
        ss_tier0.max_tier = Some(0);
        let err_ss_t0 =
            compute_sweetspot_for_args(&db, &ss_tier0).expect_err("max_tier 0 must fail");
        assert!(format!("{err_ss_t0}").contains("--max-tier"));

        // odds: max_tier == 0
        let mut odds_tier0 = base_odds_args();
        odds_tier0.max_tier = Some(0);
        let err_o_t0 = compute_odds_for_args(&db, &odds_tier0, &prices)
            .expect_err("odds max_tier 0 must fail");
        assert!(format!("{err_o_t0}").contains("--max-tier"));
    }

    #[test]
    fn cli_rejects_zero_choices_zero_bloodvial_total_and_hits_exceeding_total() {
        let db = multi_slot_poe2db();
        let prices = SolverPrices::default();

        // --choices 0
        let mut ch0 = base_odds_args();
        ch0.mechanic = MechanicArg::Desecrate;
        ch0.choices = 0;
        let err_ch0 =
            compute_odds_for_args(&db, &ch0, &prices).expect_err("choices 0 must fail");
        assert!(format!("{err_ch0}").contains("--choices"));

        // --bloodvial-total 0
        let mut bv0 = base_odds_args();
        bv0.mechanic = MechanicArg::Bloodvial;
        bv0.bloodvial_total = 0;
        bv0.bloodvial_hits = 0;
        let err_bv0 =
            compute_odds_for_args(&db, &bv0, &prices).expect_err("bloodvial-total 0 must fail");
        assert!(format!("{err_bv0}").contains("--bloodvial-total"));

        // --bloodvial-hits > --bloodvial-total
        let mut bv_gt = base_odds_args();
        bv_gt.mechanic = MechanicArg::Bloodvial;
        bv_gt.bloodvial_hits = 10;
        bv_gt.bloodvial_total = 3;
        let err_bv_gt = compute_odds_for_args(&db, &bv_gt, &prices)
            .expect_err("bloodvial-hits > bloodvial-total must fail");
        let msg = format!("{err_bv_gt}");
        assert!(msg.contains("--bloodvial-hits"), "msg: {msg}");
        assert!(msg.contains("--bloodvial-total"), "msg: {msg}");
    }
}
