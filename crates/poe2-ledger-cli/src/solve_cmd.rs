//! `pcb solve` — Pure-Rust exact target-spec Bellman MDP crafting optimizer CLI.
//!
//! Solves a multi-mod target specification (either from a JSON `--file` or inline CLI flags)
//! using Howard Policy Iteration + Tarjan SCC decomposition over live `poe2db_1_0.json` pools
//! and cached `poe.ninja` prices, returning exact expected craft cost, Craft-vs-Buy verdict,
//! deterministic Monte Carlo percentiles (`p10/p50/p90/p95`), and optimal per-state policy.

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use poe2_craft_sim::{
    AffixSide, DEFAULT_MDP_ROLLOUTS, DEFAULT_MDP_SEED, FRAC_2P_JUNK, FRAC_2S_JUNK, FRAC_HIT,
    FRAC_JUNK_P, FRAC_JUNK_S, FRAC_NONE, MdpSolution, MdpSpec, Poe2Db, RecoveryConfig,
    SolverPrices, StartRarity, TargetModSpec, solve_mdp_with_slots,
};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::craft_sim::{extra_slot_keys_if_needed, load_league_prices, load_poe2db};

/// CLI starting rarity selector matching `poe2_craft_sim::StartRarity`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum StartRarityArg {
    Normal,
    #[default]
    Magic,
    Rare,
}

impl From<StartRarityArg> for StartRarity {
    fn from(value: StartRarityArg) -> Self {
        match value {
            StartRarityArg::Normal => Self::Normal,
            StartRarityArg::Magic => Self::Magic,
            StartRarityArg::Rare => Self::Rare,
        }
    }
}

/// CLI starting fracture selector matching `poe2_craft_sim::FRAC_*`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum StartFracturedArg {
    #[default]
    None,
    #[value(name = "junk-p")]
    JunkP,
    #[value(name = "junk-s")]
    JunkS,
    Hit,
    #[value(name = "2p")]
    TwoP,
    #[value(name = "2s")]
    TwoS,
}

impl StartFracturedArg {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::None => FRAC_NONE,
            Self::JunkP => FRAC_JUNK_P,
            Self::JunkS => FRAC_JUNK_S,
            Self::Hit => FRAC_HIT,
            Self::TwoP => FRAC_2P_JUNK,
            Self::TwoS => FRAC_2S_JUNK,
        }
    }
}

/// Arguments for `pcb solve`.
#[derive(Args, Debug, Clone)]
pub struct SolveArgs {
    /// Path to a JSON `MdpSpec` file (other CLI flags override loaded JSON fields when provided).
    #[arg(long)]
    pub file: Option<PathBuf>,
    /// Canonical `poe2db_1_0.json` slot key (e.g. "Ring", "Boots (INT)", "Amulet").
    #[arg(long)]
    pub slot: Option<String>,
    /// Item level of the crafting base (default: 82).
    #[arg(long)]
    pub ilvl: Option<u8>,
    /// Upfront base item purchase cost in Divine Orbs (default: 0.0).
    #[arg(long)]
    pub base_cost: Option<f64>,
    /// Target mod spec `[prefix|suffix:]<fam1|fam2>[:t<N>]` (repeatable, up to 6 targets).
    #[arg(long = "target")]
    pub target: Vec<String>,
    /// Known market buy price of the finished item in Divine Orbs (for Craft-vs-Buy verdict).
    #[arg(long)]
    pub market_price: Option<f64>,
    /// Number of deterministic Monte Carlo rollouts under the optimal policy (default: 10000).
    #[arg(long)]
    pub rollouts: Option<usize>,
    /// Deterministic PRNG seed for policy rollouts (default: 42).
    #[arg(long)]
    pub seed: Option<u64>,
    /// Enable PoE2 3-to-1 Reforging Bench recovery on uncorrupted bricks (`2/3` replacement base cost).
    #[arg(long)]
    pub three_to_one: bool,
    /// Flat off-meta resale bailout value in Divine Orbs when restarting a bricked craft.
    #[arg(long)]
    pub bailout: Option<f64>,
    /// Partial-hit resale value(s) in Divines: `<hits>=<divine>` (e.g. `1=2.5`, `2=12.0`) or `<divine>` for any >=1 hit.
    #[arg(long = "partial-resale", value_delimiter = ',')]
    pub partial_resale: Vec<String>,
    /// Mark base/bricks as corrupted (disables 3-to-1 Reforging Bench recovery).
    #[arg(long)]
    pub corrupted: bool,
    /// Starting rarity of the purchased crafting base (`normal`, `magic`, or `rare`).
    #[arg(long, value_enum)]
    pub start_rarity: Option<StartRarityArg>,
    /// Starting fracture state (`none`, `junk-p`, `junk-s`, `hit`, `2p`, `2s`).
    #[arg(long, value_enum)]
    pub start_fractured: Option<StartFracturedArg>,
    /// Starting count of non-target junk Prefixes on the base.
    #[arg(long)]
    pub start_junk_p: Option<u8>,
    /// Starting count of non-target junk Suffixes on the base.
    #[arg(long)]
    pub start_junk_s: Option<u8>,
    /// 0-based target indices already present on the starting base (repeatable or comma-separated).
    #[arg(long = "start-hits", value_delimiter = ',')]
    pub start_hits: Vec<usize>,
    /// Opt-in `Fracturing Orb` (`>= 4` non-desecrated explicit modifiers required).
    #[arg(long)]
    pub allow_fracture: bool,
    /// Disable `Omen of Catalysing Exaltation` + Catalyst moves (Ring/Amulet).
    #[arg(long)]
    pub no_catalysts: bool,
    /// Disable Abyssal Bone + Well of Souls Desecration moves.
    #[arg(long)]
    pub no_desecrate: bool,
    /// Disable Abyssal Lord Omens (`Sovereign` / `Liege` / `Blackblooded`).
    #[arg(long)]
    pub no_lord_omens: bool,
    /// Disable `Orb of Annulment` (+ Sinistral/Dextral Annulment) moves.
    #[arg(long)]
    pub no_annul: bool,
    /// Disable `Chaos Orb` / `Greater Chaos Orb` / `Perfect Chaos Orb` reroll moves.
    #[arg(long)]
    pub no_chaos: bool,
    /// Disable `Omen of Light + Annul` (junk Desecrated cleanup) moves.
    #[arg(long)]
    pub no_omen_of_light: bool,
    /// Disable Greater/Perfect Essence & Alloy moves.
    #[arg(long)]
    pub no_essences: bool,
    /// Weight Prefix vs Suffix 50/50 when both sides are open (instead of by total pool weight).
    #[arg(long)]
    pub side_split: bool,
    /// Optional maximum reachable MDP state count guard.
    #[arg(long)]
    pub max_states: Option<usize>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Explicit path override for `poe2db_1_0.json`.
    #[arg(long)]
    pub poe2db: Option<PathBuf>,
    /// Emit structured `poe2_craft_sim::MdpSolution` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

/// Collect lowercase -> canonical family maps for prefix and suffix sides of `slot_key` from `Poe2Db`.
fn slot_side_family_maps(
    db: &Poe2Db,
    slot_key: &str,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut prefix_fams: BTreeMap<String, String> = BTreeMap::new();
    let mut suffix_fams: BTreeMap<String, String> = BTreeMap::new();
    let Some(slot_db) = db.slot_db(slot_key) else {
        return (prefix_fams, suffix_fams);
    };

    for fam in &slot_db.prefix {
        if !fam.family.is_empty() {
            prefix_fams
                .entry(fam.family.to_ascii_lowercase())
                .or_insert_with(|| fam.family.clone());
        }
    }
    for fam in &slot_db.suffix {
        if !fam.family.is_empty() {
            suffix_fams
                .entry(fam.family.to_ascii_lowercase())
                .or_insert_with(|| fam.family.clone());
        }
    }
    for d in &slot_db.desecrated_prefix {
        if !d.family.is_empty() {
            prefix_fams
                .entry(d.family.to_ascii_lowercase())
                .or_insert_with(|| d.family.clone());
        }
    }
    for d in &slot_db.desecrated_suffix {
        if !d.family.is_empty() {
            suffix_fams
                .entry(d.family.to_ascii_lowercase())
                .or_insert_with(|| d.family.clone());
        }
    }
    for e in slot_db.essence.iter().chain(slot_db.perfect_essence.iter()) {
        if e.family.is_empty() {
            continue;
        }
        let target_map = if e.side.eq_ignore_ascii_case("prefix") {
            Some(&mut prefix_fams)
        } else if e.side.eq_ignore_ascii_case("suffix") {
            Some(&mut suffix_fams)
        } else {
            None
        };
        if let Some(map) = target_map {
            map.entry(e.family.to_ascii_lowercase())
                .or_insert_with(|| e.family.clone());
            if !e.name.trim().is_empty() {
                map.entry(e.name.trim().to_ascii_lowercase())
                    .or_insert_with(|| e.family.clone());
            }
        }
    }

    (prefix_fams, suffix_fams)
}

/// Parse one CLI `--target` specification of the form `[prefix|suffix:]<fam1|fam2>[:t<N>]`.
///
/// Expands friendly aliases via `poe2_craft_sim::odds::resolve_target_alias_families`, validates
/// families against `Poe2Db` for `slot_key`, and infers the affix side automatically when omitted
/// (returning a descriptive error if a family is unknown or ambiguous across both sides).
pub fn parse_target_spec(db: &Poe2Db, slot_key: &str, raw: &str) -> Result<TargetModSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Target specification cannot be empty.");
    }

    // 1. Optional leading side selector: `prefix:` / `p:` / `suffix:` / `s:`
    let mut explicit_side: Option<AffixSide> = None;
    let mut rest = trimmed;
    if let Some((head, tail)) = rest.split_once(':') {
        match head.trim().to_ascii_lowercase().as_str() {
            "prefix" | "p" => {
                explicit_side = Some(AffixSide::Prefix);
                rest = tail;
            }
            "suffix" | "s" => {
                explicit_side = Some(AffixSide::Suffix);
                rest = tail;
            }
            _ => {}
        }
    }

    // 2. Optional trailing tier cap: `:t<N>` (case-insensitive)
    let mut max_tier: Option<u8> = None;
    if let Some((before, after)) = rest.rsplit_once(':') {
        let after_t = after.trim();
        let digits = after_t
            .strip_prefix('t')
            .or_else(|| after_t.strip_prefix('T'));
        if let Some(d) = digits
            && !d.is_empty()
            && d.chars().all(|c| c.is_ascii_digit())
        {
            let parsed: u8 = d
                .parse()
                .with_context(|| format!("Invalid tier cap ':{after_t}' in target '{trimmed}'"))?;
            if parsed == 0 {
                bail!("Invalid tier cap ':t0' in target '{trimmed}': tier must be >= 1.");
            }
            max_tier = Some(parsed);
            rest = before;
        }
    }

    let raw_tokens: Vec<&str> = rest
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if raw_tokens.is_empty() {
        bail!("Target '{trimmed}' contains no modifier family names.");
    }

    let (prefix_fams, suffix_fams) = slot_side_family_maps(db, slot_key);
    let mut resolved_families: Vec<String> = Vec::new();
    let mut seen_lower: HashSet<String> = HashSet::new();
    let mut found_on_prefix = false;
    let mut found_on_suffix = false;

    for tok in &raw_tokens {
        let expanded = poe2_craft_sim::odds::resolve_target_alias_families(tok);
        let candidates: Vec<&str> = if !expanded.is_empty() {
            expanded.to_vec()
        } else {
            vec![*tok]
        };

        let mut token_matched = false;
        for cand in candidates {
            let low = cand.to_ascii_lowercase();
            let in_p = prefix_fams.get(&low);
            let in_s = suffix_fams.get(&low);

            let allowed_here = match explicit_side {
                Some(AffixSide::Prefix) => in_p.is_some(),
                Some(AffixSide::Suffix) => in_s.is_some(),
                _ => in_p.is_some() || in_s.is_some(),
            };
            if !allowed_here {
                continue;
            }
            token_matched = true;
            if in_p.is_some() {
                found_on_prefix = true;
            }
            if in_s.is_some() {
                found_on_suffix = true;
            }
            let canonical = match explicit_side {
                Some(AffixSide::Prefix) => in_p.or(in_s),
                Some(AffixSide::Suffix) => in_s.or(in_p),
                _ => in_p.or(in_s),
            };
            if let Some(name) = canonical
                && seen_lower.insert(low)
            {
                resolved_families.push(name.clone());
            }
        }

        if !token_matched {
            let side_hint = match explicit_side {
                Some(AffixSide::Prefix) => " prefix",
                Some(AffixSide::Suffix) => " suffix",
                _ => "",
            };
            bail!(
                "Unknown{side_hint} modifier family '{tok}' on slot '{slot_key}' (from target '{trimmed}')."
            );
        }
    }

    let side = match explicit_side {
        Some(s) => s,
        None => match (found_on_prefix, found_on_suffix) {
            (true, false) => AffixSide::Prefix,
            (false, true) => AffixSide::Suffix,
            (true, true) => bail!(
                "Ambiguous target '{trimmed}' matches both prefix and suffix on '{slot_key}'; disambiguate with 'prefix:{trimmed}' or 'suffix:{trimmed}'."
            ),
            (false, false) => {
                bail!("Target '{trimmed}' matched no modifier families on slot '{slot_key}'.")
            }
        },
    };

    let tier_lbl = match max_tier {
        Some(1) => "T1 ".to_string(),
        Some(t) => format!("T1-{t} "),
        None => String::new(),
    };
    let label = format!("{tier_lbl}{}", resolved_families.join("|"));

    Ok(TargetModSpec {
        label,
        side,
        families: resolved_families,
        max_tier,
        allow_desecrated: true,
        allow_essence: true,
    })
}

fn parse_partial_resale(
    entries: &[String],
    target_count: usize,
) -> Result<BTreeMap<u8, f64>> {
    let mut out: BTreeMap<u8, f64> = BTreeMap::new();
    for raw in entries {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        if let Some((lhs, rhs)) = s.split_once('=') {
            let hits: u8 = lhs.trim().parse().with_context(|| {
                format!("Invalid --partial-resale hit count '{lhs}' in '{s}' (expected `<hits>=<divine>`).")
            })?;
            let val: f64 = rhs.trim().parse().with_context(|| {
                format!("Invalid --partial-resale Divine value '{rhs}' in '{s}'.")
            })?;
            if hits == 0 {
                bail!("Invalid --partial-resale '{s}': hit count must be >= 1 (use --bailout for 0-hit resale).");
            }
            if !val.is_finite() || val < 0.0 {
                bail!("Invalid --partial-resale value ({val}) in '{s}': must be finite and >= 0.0.");
            }
            out.insert(hits, val);
        } else {
            let val: f64 = s.parse().with_context(|| {
                format!("Invalid --partial-resale '{s}' (expected `<hits>=<divine>` or `<divine>`).")
            })?;
            if !val.is_finite() || val < 0.0 {
                bail!("Invalid --partial-resale value ({val}): must be finite and >= 0.0.");
            }
            for h in 1..=(target_count.clamp(1, poe2_craft_sim::MAX_MDP_TARGETS) as u8) {
                out.insert(h, val);
            }
        }
    }
    Ok(out)
}

/// Build an [`MdpSpec`] and solve it directly in memory (testable without disk I/O).
pub fn solve_for_args(
    db: &Poe2Db,
    args: &SolveArgs,
    prices: &SolverPrices,
) -> Result<MdpSolution> {
    solve_for_args_with_slots(db, args, prices, &[])
}

fn solve_for_args_with_slots(
    db: &Poe2Db,
    args: &SolveArgs,
    prices: &SolverPrices,
    extra_slot_keys: &[String],
) -> Result<MdpSolution> {
    let mut spec = if let Some(ref path) = args.file {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read MDP spec file {}", path.display()))?;
        serde_json::from_str::<MdpSpec>(&raw)
            .with_context(|| format!("Failed to parse MdpSpec JSON from {}", path.display()))?
    } else {
        let Some(ref raw_slot) = args.slot else {
            bail!("Missing required --slot (or pass --file <spec.json>).");
        };
        if args.target.is_empty() {
            bail!("Missing required --target <spec> (pass at least one --target or use --file <spec.json>).");
        }
        MdpSpec {
            name: String::new(),
            slot_key: raw_slot.clone(),
            ilvl: args.ilvl.unwrap_or(82),
            start_rarity: args.start_rarity.map(Into::into).unwrap_or_default(),
            start_hits: Vec::new(),
            start_junk_p: 0,
            start_junk_s: 0,
            start_desec_state: 0,
            start_fractured: 0,
            start_crafted_used: false,
            targets: Vec::new(),
            recovery: RecoveryConfig::default(),
            market_price_div: None,
            allow_catalysts: true,
            allow_desecrate: true,
            allow_lord_omens: true,
            allow_annul: true,
            allow_chaos: true,
            allow_omen_of_light: true,
            allow_essences: true,
            allow_fracture: false,
            side_split: false,
            rollouts: DEFAULT_MDP_ROLLOUTS,
            seed: DEFAULT_MDP_SEED,
            max_states: None,
            max_p_override: 0,
            max_s_override: 0,
        }
    };

    // Apply CLI overrides (works both for fresh specs and `--file` overrides).
    if let Some(ref slot) = args.slot {
        spec.slot_key = slot.clone();
    }
    let canonical_slot = poe2_craft_sim::odds::resolve_slot_key_with_candidates(
        db,
        &spec.slot_key,
        extra_slot_keys,
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    spec.slot_key = canonical_slot;

    if let Some(ilvl) = args.ilvl {
        spec.ilvl = ilvl;
    }
    if let Some(base_cost) = args.base_cost {
        spec.recovery.base_cost_div = base_cost;
    }
    if !args.target.is_empty() {
        let mut parsed = Vec::with_capacity(args.target.len());
        for raw_t in &args.target {
            parsed.push(parse_target_spec(db, &spec.slot_key, raw_t)?);
        }
        spec.targets = parsed;
    }
    if let Some(mp) = args.market_price {
        spec.market_price_div = Some(mp);
    }
    if let Some(rollouts) = args.rollouts {
        spec.rollouts = rollouts;
    }
    if let Some(seed) = args.seed {
        spec.seed = seed;
    }
    if args.three_to_one {
        spec.recovery.recycle_3_to_1 = true;
    }
    if let Some(bailout) = args.bailout {
        spec.recovery.bailout_value_div = bailout;
    }
    if !args.partial_resale.is_empty() {
        let parsed_partial = parse_partial_resale(&args.partial_resale, spec.targets.len())?;
        for (k, v) in parsed_partial {
            spec.recovery.partial_hit_resale_div.insert(k, v);
        }
    }
    if args.corrupted {
        spec.recovery.corrupted = true;
    }
    if let Some(sr) = args.start_rarity {
        spec.start_rarity = sr.into();
    }
    if let Some(jp) = args.start_junk_p {
        spec.start_junk_p = jp;
    }
    if let Some(js) = args.start_junk_s {
        spec.start_junk_s = js;
    }
    if let Some(sf) = args.start_fractured {
        spec.start_fractured = sf.as_u8();
        match sf {
            StartFracturedArg::JunkP => {
                spec.start_junk_p = spec.start_junk_p.max(1);
            }
            StartFracturedArg::JunkS => {
                spec.start_junk_s = spec.start_junk_s.max(1);
            }
            StartFracturedArg::TwoP => {
                if args.start_rarity.is_none() {
                    spec.start_rarity = StartRarity::Rare;
                }
                spec.start_junk_p = spec.start_junk_p.max(2);
            }
            StartFracturedArg::TwoS => {
                if args.start_rarity.is_none() {
                    spec.start_rarity = StartRarity::Rare;
                }
                spec.start_junk_s = spec.start_junk_s.max(2);
            }
            StartFracturedArg::None | StartFracturedArg::Hit => {}
        }
    }
    if !args.start_hits.is_empty() {
        spec.start_hits = args.start_hits.clone();
    }
    if args.allow_fracture {
        spec.allow_fracture = true;
    }
    if args.no_catalysts {
        spec.allow_catalysts = false;
    }
    if args.no_desecrate {
        spec.allow_desecrate = false;
    }
    if args.no_lord_omens {
        spec.allow_lord_omens = false;
    }
    if args.no_annul {
        spec.allow_annul = false;
    }
    if args.no_chaos {
        spec.allow_chaos = false;
    }
    if args.no_omen_of_light {
        spec.allow_omen_of_light = false;
    }
    if args.no_essences {
        spec.allow_essences = false;
    }
    if args.side_split {
        spec.side_split = true;
    }
    if let Some(ms) = args.max_states {
        spec.max_states = Some(ms);
    }

    solve_mdp_with_slots(db, &spec, prices, extra_slot_keys).map_err(|e| anyhow::anyhow!(e))
}

/// Execute `pcb solve` and return formatted terminal readout or pretty JSON.
pub fn run_solve(
    args: &SolveArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let (db, path) = load_poe2db(args.poe2db.as_deref(), explicit_state_dir, data_dir, league)?;
    let extra_slots = extra_slot_keys_if_needed(&db, &path);
    let prices = load_league_prices(state_dir, league);
    let sol = if extra_slots.is_empty() {
        solve_for_args(&db, args, &prices)?
    } else {
        solve_for_args_with_slots(&db, args, &prices, &extra_slots)?
    };

    if args.json {
        serde_json::to_string_pretty(&sol).context("Failed to serialize MdpSolution to JSON")
    } else {
        Ok(format_solve_terminal(&sol))
    }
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

/// Format an [`MdpSolution`] into a crisp terminal summary + optimal policy table.
pub fn format_solve_terminal(sol: &MdpSolution) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== Exact Bellman MDP Craft Solver: {} (ilvl {}) ===",
        sol.name, sol.ilvl
    );
    let _ = writeln!(
        out,
        "Slot: {} | Base: {:.2}d | Restart: {:.2}d (bailout {:.2}d{}{})",
        sol.slot_key,
        sol.base_cost_div,
        sol.effective_restart_cost_div,
        sol.effective_bailout_div,
        if sol.recycle_3_to_1 { ", 3-to-1" } else { "" },
        if sol.corrupted { ", corrupted" } else { "" },
    );
    let _ = writeln!(
        out,
        "Exact Expected Cost: {:.3}d (base {:.3}d + crafting {:.3}d)",
        sol.expected_cost_div, sol.base_cost_div, sol.expected_remaining_div,
    );
    let _ = writeln!(
        out,
        "Solver: {} states explored, {} reachable policy states, {} PI iters, Bellman residual {:.2e}",
        sol.states_explored,
        sol.reachable_policy_states,
        sol.policy_iterations,
        sol.bellman_residual,
    );

    if sol.rollouts > 0 {
        let _ = writeln!(
            out,
            "Monte Carlo ({}/{} rollouts, seed={}): mean {:.3}d ± {:.3}d | p10 {:.2}d | p50 {:.2}d | p90 {:.2}d | p95 {:.2}d",
            sol.rollouts_completed,
            sol.rollouts,
            sol.seed,
            sol.mc_mean_div,
            sol.mc_std_div,
            sol.mc_p10_div,
            sol.mc_p50_div,
            sol.mc_p90_div,
            sol.mc_p95_div,
        );
    }

    if let Some(ref cvb) = sol.craft_vs_buy {
        let _ = writeln!(
            out,
            "Craft vs Buy: {} | Market {:.2}d vs Craft {:.2}d | Expected Profit {:+.2}d (ROI {:+.1}%, cost {:+.1}% vs market) | P(profit > 0) = {:.1}%",
            cvb.verdict.profit_label(),
            cvb.market_price_div,
            cvb.expected_craft_cost_div,
            cvb.savings_div,
            cvb.roi_pct,
            cvb.delta_pct,
            cvb.prob_cheaper_than_buy * 100.0,
        );
        if cvb.batch_size > 0 {
            let _ = writeln!(
                out,
                "{}-Craft Batch: Expected Profit {:+.2}d | P(batch profit > 0) = {:.1}%",
                cvb.batch_size,
                cvb.batch_expected_profit_div,
                cvb.batch_prob_profitable * 100.0,
            );
        }
    }

    if !sol.policy.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Optimal Policy ({} states):", sol.policy.len());
        let _ = writeln!(
            out,
            "  {:<36}  {:<34}  {:>8}  {:>7}  {:>9}",
            "State", "Action", "Step", "P(prog)", "E[Rem]"
        );
        let _ = writeln!(out, "  {}", "-".repeat(102));
        for row in sol.policy.iter().take(25) {
            let _ = writeln!(
                out,
                "  {:<36}  {:<34}  {:>7.3}d  {:>6.1}%  {:>8.3}d",
                truncate_chars(&row.state_label, 36),
                truncate_chars(&row.action, 34),
                row.step_cost_div,
                row.p_progress * 100.0,
                row.expected_remaining_div,
            );
        }
        if sol.policy.len() > 25 {
            let _ = writeln!(
                out,
                "  ... and {} more states (pass --json for full policy)",
                sol.policy.len() - 25
            );
        }
    }

    if !sol.estimates.is_empty() {
        let _ = writeln!(out);
        for est in &sol.estimates {
            let _ = writeln!(out, "{est}");
        }
    }

    if !sol.missing_prices.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Skipped unpriced currencies ({}): {}",
            sol.missing_prices.len(),
            sol.missing_prices.join(", ")
        );
    }

    if !sol.warnings.is_empty() {
        let _ = writeln!(out);
        for w in &sol.warnings {
            let _ = writeln!(out, "WARN: {w}");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_solve_db() -> Poe2Db {
        let json = r#"{
          "Ring": {
            "prefix": [
              {
                "family": "IncreasedLife",
                "tags": ["life"],
                "tiers": [
                  {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(70-89) to maximum Life", "name": "Vigorous"},
                  {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "+(40-59) to maximum Life", "name": "Stalwart"}
                ]
              },
              {
                "family": "ItemFoundRarityIncreasePrefix",
                "tags": [],
                "tiers": [
                  {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16-19)% increased Rarity of Items found", "name": "Dragon's"}
                ]
              },
              {
                "family": "IncreasedMana",
                "tags": ["mana"],
                "tiers": [
                  {"ilvl": 30, "weight": 2000, "weight_known": true, "str": "+(30-49) to maximum Mana", "name": "Cobalt"}
                ]
              }
            ],
            "suffix": [
              {
                "family": "FireResistance",
                "tags": ["fire", "resistance"],
                "tiers": [
                  {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(41-45)% to Fire Resistance", "name": "of the Magma"}
                ]
              },
              {
                "family": "ItemFoundRarityIncrease",
                "tags": [],
                "tiers": [
                  {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15-18)% increased Rarity of Items found", "name": "of Excavation"}
                ]
              },
              {
                "family": "Strength",
                "tags": ["attribute"],
                "tiers": [
                  {"ilvl": 20, "weight": 2000, "weight_known": true, "str": "+(10-15) to Strength", "name": "of the Brute"}
                ]
              }
            ]
          }
        }"#;
        Poe2Db::load_from_str(json).expect("valid sample Ring db")
    }

    fn base_args() -> SolveArgs {
        SolveArgs {
            file: None,
            slot: Some("Ring".to_string()),
            ilvl: Some(82),
            base_cost: Some(0.5),
            target: vec!["life:t1".to_string()],
            market_price: Some(2.0),
            rollouts: Some(500),
            seed: Some(42),
            three_to_one: false,
            bailout: None,
            partial_resale: Vec::new(),
            corrupted: false,
            start_rarity: Some(StartRarityArg::Rare),
            start_fractured: None,
            start_junk_p: None,
            start_junk_s: None,
            start_hits: Vec::new(),
            allow_fracture: false,
            no_catalysts: false,
            no_desecrate: true,
            no_lord_omens: true,
            no_annul: true,
            no_chaos: true,
            no_omen_of_light: true,
            no_essences: true,
            side_split: false,
            max_states: None,
            league: None,
            poe2db: None,
            json: false,
        }
    }

    #[test]
    fn parse_target_spec_alias_inference_and_disambiguation() {
        let db = sample_solve_db();

        // Alias `life:t1` auto-infers Prefix + IncreasedLife + max_tier=1
        let t1 = parse_target_spec(&db, "Ring", "life:t1").expect("parse life:t1");
        assert_eq!(t1.side, AffixSide::Prefix);
        assert_eq!(t1.families, vec!["IncreasedLife".to_string()]);
        assert_eq!(t1.max_tier, Some(1));

        // Ambiguous `rarity:t1` (exists on both Prefix & Suffix on Ring) errors cleanly
        let amb = parse_target_spec(&db, "Ring", "rarity:t1");
        assert!(amb.is_err(), "ambiguous rarity must require prefix:/suffix:");
        let msg = amb.unwrap_err().to_string();
        assert!(msg.contains("Ambiguous"), "msg={msg}");

        // Explicit `suffix:rarity:t1` resolves cleanly
        let suf = parse_target_spec(&db, "Ring", "suffix:rarity:t1").expect("explicit suffix rarity");
        assert_eq!(suf.side, AffixSide::Suffix);
        assert_eq!(suf.families, vec!["ItemFoundRarityIncrease".to_string()]);
        assert_eq!(suf.max_tier, Some(1));

        // Unknown family errors cleanly
        assert!(parse_target_spec(&db, "Ring", "NotARealModFamily").is_err());
    }

    #[test]
    fn solve_for_args_json_roundtrip_and_terminal_format() {
        let db = sample_solve_db();
        let prices = SolverPrices::test_fixture();
        let args = base_args();

        let sol = solve_for_args(&db, &args, &prices).expect("solve_for_args succeeds");
        assert!(sol.bellman_residual < 1e-10);
        assert!(sol.expected_cost_div > sol.base_cost_div);
        assert!(sol.craft_vs_buy.is_some());

        let json_str = serde_json::to_string_pretty(&sol).expect("serialize MdpSolution");
        let parsed: MdpSolution = serde_json::from_str(&json_str).expect("deserialize MdpSolution");
        assert_eq!(parsed.slot_key, sol.slot_key);
        assert!((parsed.expected_cost_div - sol.expected_cost_div).abs() < 1e-12);

        let term = format_solve_terminal(&sol);
        assert!(term.contains("Exact Bellman MDP Craft Solver"), "term={term}");
        assert!(term.contains("Craft vs Buy:"), "term={term}");
        assert!(term.contains("Expected Profit"), "term={term}");
        assert!(term.contains("P(profit > 0)"), "term={term}");
        assert!(term.contains("10-Craft Batch:"), "term={term}");
        assert!(term.contains("Optimal Policy"), "term={term}");
    }

    #[test]
    fn solve_normal_gloves_with_essence_of_horror_soulcore_target() {
        let json = r#"{
          "Gloves (INT)": {
            "prefix": [
              {
                "family": "DefencesPercent",
                "tags": ["defences"],
                "tiers": [
                  {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
                  {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Dazzling"}
                ]
              },
              {
                "family": "BaseLocalDefences",
                "tags": ["defences"],
                "tiers": [
                  {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"},
                  {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(42—47) to maximum Energy Shield", "name": "Seething"},
                  {"ilvl": 16, "weight": 2000, "weight_known": true, "str": "+(18—24) to maximum Energy Shield", "name": "Glimmering"}
                ]
              },
              {
                "family": "IncreasedLife",
                "tags": ["life"],
                "tiers": [
                  {"ilvl": 60, "weight": 2000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}
                ]
              }
            ],
            "suffix": [
              {
                "family": "FireResistance",
                "tags": ["fire", "resistance"],
                "tiers": [
                  {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}
                ]
              },
              {
                "family": "Intelligence",
                "tags": ["attribute"],
                "tiers": [
                  {"ilvl": 60, "weight": 2000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
                ]
              },
              {
                "family": "Dexterity",
                "tags": ["attribute"],
                "tiers": [
                  {"ilvl": 20, "weight": 2000, "weight_known": true, "str": "+(10—15) to Dexterity", "name": "of the Fox"}
                ]
              }
            ],
            "perfect_essence": [
              {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SoulCore", "str": "60% increased effect of Socketed Augment Items"}
            ]
          }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("valid Gloves (INT) db");
        let mut prices = SolverPrices::test_fixture();
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Regal Orb", 0.06);

        // Parse SoulCore explicitly, inferred, and by Essence name.
        let t_explicit =
            parse_target_spec(&db, "Gloves (INT)", "suffix:SoulCore").expect("suffix:SoulCore");
        assert_eq!(t_explicit.side, AffixSide::Suffix);
        assert_eq!(t_explicit.families, vec!["SoulCore".to_string()]);

        let t_inferred = parse_target_spec(&db, "Gloves (INT)", "SoulCore").expect("SoulCore");
        assert_eq!(t_inferred.side, AffixSide::Suffix);
        assert_eq!(t_inferred.families, vec!["SoulCore".to_string()]);

        let t_by_name = parse_target_spec(&db, "Gloves (INT)", "Essence of Horror")
            .expect("Essence of Horror");
        assert_eq!(t_by_name.side, AffixSide::Suffix);
        assert_eq!(t_by_name.families, vec!["SoulCore".to_string()]);

        let mut args = base_args();
        args.slot = Some("Gloves (INT)".to_string());
        args.ilvl = Some(81);
        args.start_rarity = Some(StartRarityArg::Normal);
        args.base_cost = Some(1.5);
        args.market_price = Some(25.0);
        args.target = vec![
            "prefix:DefencesPercent:t1".to_string(),
            "prefix:BaseLocalDefences:t2".to_string(),
            "suffix:SoulCore".to_string(),
        ];
        args.no_annul = false;
        args.no_chaos = false;
        args.no_desecrate = false;
        args.no_essences = false;
        args.no_omen_of_light = false;
        args.rollouts = Some(5_000);

        let sol = solve_for_args(&db, &args, &prices).expect("solve Normal Gloves with SoulCore");
        assert_eq!(sol.start_state.rarity, 0);
        assert!(sol.bellman_residual < 1e-9);
        assert!(
            sol.policy
                .iter()
                .any(|r| r.action.contains("Essence of Horror")),
            "expected Essence of Horror in policy: {:?}",
            sol.policy
        );
        let term = format_solve_terminal(&sol);
        assert!(
            term.contains("PROFITABLE (CRAFT)"),
            "expected PROFITABLE (CRAFT) in terminal output: {term}"
        );
        assert!(term.contains("10-Craft Batch:"), "term={term}");

        // Flip market price below expected craft cost -> NOT PROFITABLE (BUY)
        args.market_price = Some(1.0);
        let sol_buy = solve_for_args(&db, &args, &prices).expect("solve buy verdict");
        let term_buy = format_solve_terminal(&sol_buy);
        assert!(
            term_buy.contains("NOT PROFITABLE (BUY)"),
            "expected NOT PROFITABLE (BUY) in terminal output: {term_buy}"
        );
    }

    #[test]
    fn solve_for_args_start_fractured_2p_and_2s_cli_flags() {
        let json = r#"{
          "Gloves (INT)": {
            "prefix": [
              {"family": "LocalEnergyShield", "tags": ["defences"], "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(50—60) to maximum Energy Shield", "name": "Resplendent"}
              ]},
              {"family": "IncreasedLife", "tags": ["life"], "tiers": [
                {"ilvl": 60, "weight": 1200, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}
              ]},
              {"family": "IncreasedMana", "tags": ["mana"], "tiers": [
                {"ilvl": 40, "weight": 1200, "weight_known": true, "str": "+(50—69) to maximum Mana", "name": "Cobalt"}
              ]},
              {"family": "Accuracy", "tags": ["attack"], "tiers": [
                {"ilvl": 40, "weight": 1200, "weight_known": true, "str": "+(60—80) to Accuracy Rating", "name": "Sharp"}
              ]}
            ],
            "suffix": [
              {"family": "IncreaseSocketedGemLevel", "tags": ["attack", "gem"], "tiers": [
                {"ilvl": 75, "weight": 500, "weight_known": true, "str": "+2 to Level of all Melee Skills", "name": "of the Grandmaster"}
              ]},
              {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
                {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Magma"}
              ]},
              {"family": "ColdResistance", "tags": ["cold", "resistance"], "tiers": [
                {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar"}
              ]},
              {"family": "Intelligence", "tags": ["attribute"], "tiers": [
                {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
              ]}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 25, "name": "Sovereign Alloy", "family": "LocalRunicWardPercent", "is_alloy": true, "str": "(24—30)% increased Runic Ward"},
              {"gen": "suffix", "ilvl": 72, "name": "Perfect Essence of Opulence", "family": "EssenceGoldDropped", "is_alloy": false, "str": "(10—15)% increased Quantity of Gold Dropped by Slain Enemies"}
            ]
          }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("valid db");
        let prices = SolverPrices::test_fixture();

        // --start-fractured 2s auto-defaults start_rarity=Rare and start_junk_s=2
        let mut args_2s = base_args();
        args_2s.slot = Some("Gloves (INT)".to_string());
        args_2s.start_rarity = None;
        args_2s.start_fractured = Some(StartFracturedArg::TwoS);
        args_2s.target = vec!["suffix:IncreaseSocketedGemLevel:t1".to_string()];
        args_2s.no_desecrate = false;
        args_2s.no_essences = false;
        args_2s.no_omen_of_light = false;
        let sol_2s = solve_for_args(&db, &args_2s, &prices).expect("2s solve succeeds");
        assert_eq!(sol_2s.start_state.fractured, FRAC_2S_JUNK);
        assert_eq!(sol_2s.start_state.junk_s, 2);
        assert!(sol_2s.bellman_residual < 1e-9);

        // --start-fractured 2p auto-defaults start_rarity=Rare and start_junk_p=2
        let mut args_2p = base_args();
        args_2p.slot = Some("Gloves (INT)".to_string());
        args_2p.start_rarity = None;
        args_2p.start_fractured = Some(StartFracturedArg::TwoP);
        args_2p.target = vec!["prefix:LocalEnergyShield:t1".to_string()];
        args_2p.no_desecrate = false;
        args_2p.no_essences = false;
        args_2p.no_omen_of_light = false;
        let sol_2p = solve_for_args(&db, &args_2p, &prices).expect("2p solve succeeds");
        assert_eq!(sol_2p.start_state.fractured, FRAC_2P_JUNK);
        assert_eq!(sol_2p.start_state.junk_p, 2);
        assert!(sol_2p.bellman_residual < 1e-9);
    }
}
