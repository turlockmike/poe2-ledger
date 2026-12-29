//! Exact Infinite-Horizon Bellman MDP Policy Move (`craft_advisor::moves::mdp_policy`).
//!
//! Bridges `poe2_craft_sim::solve_mdp_with_full_policy` directly into interactive `Ctrl+C`
//! `craft_advisor` for uncorrupted, uncrafted, non-veiled Normal / Magic / Rare items with
//! `0` or `1` fractured modifiers (`FRAC_NONE`, `FRAC_HIT`, `FRAC_JUNK_P`, `FRAC_JUNK_S`)
//! in slots with a data-driven [`LearnedCraftArchetype`].
//!
//! Solved MDPs (`rollouts = 0`, `< 3ms`) are cached in-process by `(slot_key, ilvl,
//! archetype, start_cfg, slot_db_sig, prices_sig)` so repeated `Ctrl+C` lookups complete
//! in `< 0.1ms`.
//!
//! Zero hardcoded slot names or modifier lists, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use super::prices::round_4dp;
use super::{CandidateMove, CandidateOutcome, MoveContext};
use crate::local_model::LearnedCraftArchetype;
use poe2_craft_sim::{
    AffixSide, DESEC_HIT, DESEC_JUNK, DESEC_JUNK_S, DESEC_NONE, FRAC_HIT, FRAC_JUNK_P,
    FRAC_JUNK_S, FRAC_NONE, MdpPolicyRow, MdpSpec, MdpState, RecoveryConfig, StartRarity,
    TargetModSpec, solve_mdp_with_full_policy,
};
use poe2_craft_solver::poe2db::{SlotModDb, normalize_mod_template};
use poe2_craft_solver::state::{RARITY_MAGIC, RARITY_NORMAL, RARITY_RARE};
use poe2_craft_solver::{ParsedItem, Poe2Db, SolverPrices, shares_group};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const MAX_MDP_CACHE_ENTRIES: usize = 256;

#[derive(Clone, Debug)]
struct CachedMdpSolution {
    expected_cost_div: f64,
    full_policy: HashMap<MdpState, MdpPolicyRow>,
}

#[derive(Clone, Debug)]
struct MdpStartConfig {
    ordered_targets: Vec<(String, String, u8)>,
    start_rarity: StartRarity,
    start_hits: Vec<usize>,
    start_junk_p: u8,
    start_junk_s: u8,
    start_fractured: u8,
    recycle_3_to_1: bool,
    base_cost_div: f64,
}

static MDP_CACHE: OnceLock<Mutex<HashMap<u64, CachedMdpSolution>>> = OnceLock::new();

#[inline]
fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

fn compute_mdp_cache_key(
    slot_key: &str,
    ilvl: u8,
    arch: &LearnedCraftArchetype,
    cfg: &MdpStartConfig,
    slot_db: &SlotModDb,
    prices: &SolverPrices,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_update(h, slot_key.as_bytes());
    h = fnv1a_update(
        h,
        &[
            0xff,
            ilvl,
            arch.min_sockets,
            cfg.start_rarity.as_u8(),
            cfg.start_fractured,
            cfg.start_junk_p,
            cfg.start_junk_s,
            u8::from(cfg.recycle_3_to_1),
            cfg.start_hits.len() as u8,
        ],
    );
    for &hi in &cfg.start_hits {
        h = fnv1a_update(h, &[hi as u8]);
    }
    for (side, fam, mt) in &cfg.ordered_targets {
        h = fnv1a_update(h, side.as_bytes());
        h = fnv1a_update(h, &[0xfe]);
        h = fnv1a_update(h, fam.as_bytes());
        h = fnv1a_update(h, &[*mt]);
    }
    h = fnv1a_update(h, &arch.market_price_div.to_bits().to_le_bytes());
    let quantized_base_tenths = (cfg.base_cost_div.max(0.0) * 10.0).round() as u64;
    h = fnv1a_update(h, &quantized_base_tenths.to_le_bytes());

    // Structural fingerprint of `slot_db` so test fixtures and full `poe2db_1_0.json` never collide.
    let counts = [
        slot_db.prefix.len() as u64,
        slot_db.suffix.len() as u64,
        slot_db.desecrated_prefix.len() as u64,
        slot_db.desecrated_suffix.len() as u64,
        slot_db.essence.len() as u64,
        slot_db.perfect_essence.len() as u64,
    ];
    for c in counts {
        h = fnv1a_update(h, &c.to_le_bytes());
    }
    for fam in slot_db.prefix.iter().chain(slot_db.suffix.iter()) {
        h = fnv1a_update(h, fam.family.as_bytes());
        h = fnv1a_update(h, &(fam.tiers.len() as u64).to_le_bytes());
    }

    // Deterministic fingerprint of live currency prices (`BTreeMap` -> sorted order).
    h = fnv1a_update(h, &prices.cpd.to_bits().to_le_bytes());
    h = fnv1a_update(h, &prices.ex_per_div.to_bits().to_le_bytes());
    for (k, v) in &prices.prices_chaos {
        h = fnv1a_update(h, k.as_bytes());
        h = fnv1a_update(h, &v.to_bits().to_le_bytes());
    }
    h
}

fn effective_mod_family_and_tier(
    parsed: &ParsedItem,
    mod_idx: usize,
    pdb: &Poe2Db,
) -> (String, u8) {
    let m = &parsed.mods[mod_idx];
    if !m.family.is_empty() && m.tier > 0 {
        (m.family.clone(), m.tier)
    } else {
        let (f, _ilvl, t) =
            pdb.lookup_mod_meta_with_tier(&parsed.slot_key, &m.side, &m.name, &m.text, m.desecrated);
        let fam = if !m.family.is_empty() { m.family.clone() } else { f };
        let tier = if m.tier > 0 { m.tier } else { t };
        (fam, tier)
    }
}

fn mod_matches_target_family(
    parsed: &ParsedItem,
    mod_idx: usize,
    eff_fam: &str,
    target_side: &str,
    target_family: &str,
    slot_db: &SlotModDb,
) -> bool {
    let m = &parsed.mods[mod_idx];
    if !m.side.eq_ignore_ascii_case(target_side) {
        return false;
    }

    (!eff_fam.is_empty()
        && (eff_fam.eq_ignore_ascii_case(target_family) || shares_group(eff_fam, target_family)))
        || {
            let norm = normalize_mod_template(&m.text);
            !norm.is_empty()
                && slot_db
                    .perfect_essence
                    .iter()
                    .chain(slot_db.essence.iter())
                    .any(|e| {
                        e.side.eq_ignore_ascii_case(target_side)
                            && e.family.eq_ignore_ascii_case(target_family)
                            && normalize_mod_template(&e.text) == norm
                    })
        }
}

fn mod_matches_target(
    parsed: &ParsedItem,
    mod_idx: usize,
    target_side: &str,
    target_family: &str,
    target_max_tier: u8,
    pdb: &Poe2Db,
    slot_db: &SlotModDb,
) -> bool {
    let (eff_fam, eff_tier) = effective_mod_family_and_tier(parsed, mod_idx, pdb);
    if !mod_matches_target_family(parsed, mod_idx, &eff_fam, target_side, target_family, slot_db) {
        return false;
    }
    if target_max_tier > 0 && eff_tier > 0 && eff_tier > target_max_tier {
        return false;
    }
    true
}

fn map_parsed_to_mdp_state_and_config(
    parsed: &ParsedItem,
    arch: &LearnedCraftArchetype,
    pdb: &Poe2Db,
    slot_db: &SlotModDb,
    frac_count: usize,
) -> Option<(MdpState, MdpStartConfig)> {
    let rarity = if parsed.rarity.eq_ignore_ascii_case("Normal") {
        RARITY_NORMAL
    } else if parsed.rarity.eq_ignore_ascii_case("Magic") {
        RARITY_MAGIC
    } else if parsed.rarity.eq_ignore_ascii_case("Rare") {
        RARITY_RARE
    } else {
        return None;
    };

    if frac_count > 1 {
        return None;
    }
    if frac_count == 1 && rarity != RARITY_RARE {
        return None;
    }

    // Prohibitive restart cost on 1-fractured bases so the Bellman solver NEVER shortcuts
    // via `Restart (buy new base)` and `expected_remaining_div` is purely the remaining
    // currency cost on this exact fractured base, while staying independent of `ctx.root_div`
    // so `MDP_CACHE` hits remain 100% across repeated `Ctrl+C` lookups.
    let no_restart_base_cost = (arch.market_price_div * 100.0).max(10_000.0);

    let (frac_idx_opt, cfg) = if frac_count == 0 {
        (
            None,
            MdpStartConfig {
                ordered_targets: arch.target_families.clone(),
                start_rarity: StartRarity::Normal,
                start_hits: Vec::new(),
                start_junk_p: 0,
                start_junk_s: 0,
                start_fractured: FRAC_NONE,
                recycle_3_to_1: true,
                base_cost_div: arch.base_cost_div.max(0.05),
            },
        )
    } else {
        let frac_idx = parsed.mods.iter().position(|m| m.fractured)?;
        let matched_frac_target = arch
            .target_families
            .iter()
            .enumerate()
            .find_map(|(ti, (t_side, t_fam, t_max_tier))| {
                mod_matches_target(parsed, frac_idx, t_side, t_fam, *t_max_tier, pdb, slot_db)
                    .then_some(ti)
            });

        if let Some(ti) = matched_frac_target {
            // `poe2-craft-sim::mdp` protects the lowest-index hit bit when `fractured == FRAC_HIT`.
            // Place the fractured target at index `0` so bit `0` is ALWAYS the exact fractured mod.
            let mut ordered_targets = Vec::with_capacity(arch.target_families.len());
            ordered_targets.push(arch.target_families[ti].clone());
            for (j, t) in arch.target_families.iter().enumerate() {
                if j != ti {
                    ordered_targets.push(t.clone());
                }
            }
            (
                Some(frac_idx),
                MdpStartConfig {
                    ordered_targets,
                    start_rarity: StartRarity::Rare,
                    start_hits: vec![0],
                    start_junk_p: 0,
                    start_junk_s: 0,
                    start_fractured: FRAC_HIT,
                    recycle_3_to_1: false,
                    base_cost_div: no_restart_base_cost,
                },
            )
        } else {
            // If the non-target fractured mod shares a mod group with ANY archetype target
            // (e.g. fractured T5 Flat ES when the archetype requires T1 Flat ES), that target
            // family is permanently blocked on this base — skip this archetype cleanly.
            let (eff_fam, _) = effective_mod_family_and_tier(parsed, frac_idx, pdb);
            let blocks_any_target = arch.target_families.iter().any(|(t_side, t_fam, _)| {
                mod_matches_target_family(parsed, frac_idx, &eff_fam, t_side, t_fam, slot_db)
            });
            if blocks_any_target {
                return None;
            }
            let frac_side = &parsed.mods[frac_idx].side;
            let (start_fractured, start_junk_p, start_junk_s) =
                if frac_side.eq_ignore_ascii_case("prefix") {
                    (FRAC_JUNK_P, 1u8, 0u8)
                } else if frac_side.eq_ignore_ascii_case("suffix") {
                    (FRAC_JUNK_S, 0u8, 1u8)
                } else {
                    return None;
                };
            (
                Some(frac_idx),
                MdpStartConfig {
                    ordered_targets: arch.target_families.clone(),
                    start_rarity: StartRarity::Rare,
                    start_hits: Vec::new(),
                    start_junk_p,
                    start_junk_s,
                    start_fractured,
                    recycle_3_to_1: false,
                    base_cost_div: no_restart_base_cost,
                },
            )
        }
    };

    let mut hit_mask: u8 = 0;
    let mut junk_p: u8 = 0;
    let mut junk_s: u8 = 0;
    let mut desec_state: u8 = DESEC_NONE;

    if frac_idx_opt.is_some() {
        match cfg.start_fractured {
            FRAC_HIT => hit_mask |= 1u8 << 0,
            FRAC_JUNK_P => junk_p = junk_p.saturating_add(1),
            FRAC_JUNK_S => junk_s = junk_s.saturating_add(1),
            _ => {}
        }
    }

    for (idx, m) in parsed.mods.iter().enumerate() {
        if frac_idx_opt == Some(idx) {
            continue;
        }
        let mut matched_target: Option<usize> = None;
        for (ti, (t_side, t_fam, t_max_tier)) in cfg.ordered_targets.iter().enumerate() {
            if (hit_mask & (1u8 << ti)) != 0 {
                continue;
            }
            if mod_matches_target(parsed, idx, t_side, t_fam, *t_max_tier, pdb, slot_db) {
                matched_target = Some(ti);
                break;
            }
        }
        if let Some(ti) = matched_target {
            hit_mask |= 1u8 << ti;
            if m.desecrated {
                desec_state = DESEC_HIT;
            }
        } else if m.side.eq_ignore_ascii_case("prefix") {
            junk_p = junk_p.saturating_add(1);
            if m.desecrated && desec_state == DESEC_NONE {
                desec_state = DESEC_JUNK;
            }
        } else if m.side.eq_ignore_ascii_case("suffix") {
            junk_s = junk_s.saturating_add(1);
            if m.desecrated && desec_state == DESEC_NONE {
                desec_state = DESEC_JUNK_S;
            }
        }
    }

    let state = MdpState {
        rarity,
        hit_mask,
        junk_p,
        junk_s,
        desec_state,
        fractured: cfg.start_fractured,
        crafted_used: false,
        crafted_junk: false,
    };
    Some((state, cfg))
}

fn action_slug(action: &str) -> String {
    let mut out = String::with_capacity(action.len());
    let mut last_us = false;
    for ch in action.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us && !out.is_empty() {
            out.push('_');
            last_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "step".to_string()
    } else {
        out
    }
}

fn build_mdp_spec(
    slot_key: &str,
    ilvl: u8,
    arch: &LearnedCraftArchetype,
    cfg: &MdpStartConfig,
) -> Option<MdpSpec> {
    if cfg.ordered_targets.is_empty() || cfg.ordered_targets.len() > 3 {
        return None;
    }
    let mut targets = Vec::with_capacity(cfg.ordered_targets.len());
    for (side_s, fam, max_tier) in &cfg.ordered_targets {
        let side = if side_s.eq_ignore_ascii_case("prefix") {
            AffixSide::Prefix
        } else if side_s.eq_ignore_ascii_case("suffix") {
            AffixSide::Suffix
        } else {
            return None;
        };
        let label = if *max_tier > 0 {
            format!("{fam} (T1-T{max_tier})")
        } else {
            fam.clone()
        };
        targets.push(TargetModSpec {
            label,
            side,
            families: vec![fam.clone()],
            max_tier: (*max_tier > 0).then_some(*max_tier),
            allow_desecrated: true,
            allow_essence: true,
        });
    }

    Some(MdpSpec {
        name: format!("{slot_key} learned archetype"),
        slot_key: slot_key.to_string(),
        ilvl: ilvl.clamp(1, 100),
        start_rarity: cfg.start_rarity,
        start_hits: cfg.start_hits.clone(),
        start_junk_p: cfg.start_junk_p,
        start_junk_s: cfg.start_junk_s,
        start_desec_state: DESEC_NONE,
        start_fractured: cfg.start_fractured,
        start_crafted_used: false,
        targets,
        recovery: RecoveryConfig {
            base_cost_div: cfg.base_cost_div.max(0.05),
            recycle_3_to_1: cfg.recycle_3_to_1,
            corrupted: false,
            reforge_fee_div: 0.0,
            bailout_value_div: 0.0,
            partial_hit_resale_div: Default::default(),
        },
        market_price_div: Some(arch.market_price_div),
        allow_catalysts: true,
        allow_desecrate: true,
        allow_lord_omens: true,
        allow_annul: true,
        allow_chaos: true,
        allow_omen_of_light: true,
        allow_essences: true,
        allow_fracture: false,
        side_split: false,
        rollouts: 0,
        seed: 42,
        max_states: Some(12_000),
    })
}

fn solve_or_get_cached(
    slot_key: &str,
    ilvl: u8,
    arch: &LearnedCraftArchetype,
    cfg: &MdpStartConfig,
    pdb: &Poe2Db,
    slot_db: &SlotModDb,
    prices: &SolverPrices,
) -> Option<CachedMdpSolution> {
    let key = compute_mdp_cache_key(slot_key, ilvl, arch, cfg, slot_db, prices);
    let cache = MDP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&key)
    {
        return Some(hit.clone());
    }

    let spec = build_mdp_spec(slot_key, ilvl, arch, cfg)?;
    let (sol, full_policy) = solve_mdp_with_full_policy(pdb, &spec, prices).ok()?;
    let entry = CachedMdpSolution {
        expected_cost_div: sol.expected_cost_div,
        full_policy,
    };

    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_MDP_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(key, entry.clone());
    }
    Some(entry)
}

/// Emit the exact Bellman MDP optimal action for an uncorrupted, uncrafted, non-veiled
/// Normal / Magic / Rare item with `0` or `1` fractured modifiers matching a slot's learned
/// profitable [`LearnedCraftArchetype`].
pub(super) fn optimal_mdp_move(ctx: &MoveContext) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    if parsed.corrupted
        || parsed.rarity.eq_ignore_ascii_case("Unique")
        || ctx.has_veiled
        || ctx.pdb.is_empty()
        || parsed.mods.iter().any(|m| m.crafted)
    {
        return None;
    }

    let frac_count = parsed.mods.iter().filter(|m| m.fractured).count();
    if frac_count > 1 || (parsed.fractured_item && frac_count == 0) {
        return None;
    }

    let slot_model = ctx.model.slots.get(&parsed.slot_key)?;
    if slot_model.archetypes.is_empty() {
        return None;
    }
    let slot_db = ctx.pdb.slot_db(&parsed.slot_key)?;

    let mut best_choice: Option<(f64, CandidateMove)> = None;

    for arch in &slot_model.archetypes {
        if parsed.sockets < arch.min_sockets
            || arch.target_families.len() < 2
            || arch.target_families.len() > 3
            || !arch.market_price_div.is_finite()
            || !arch.base_cost_div.is_finite()
            || arch.market_price_div <= arch.base_cost_div * 2.0
        {
            continue;
        }

        let Some((cur_state, start_cfg)) =
            map_parsed_to_mdp_state_and_config(parsed, arch, ctx.pdb, slot_db, frac_count)
        else {
            continue;
        };
        let goal_mask = (1u8 << arch.target_families.len()) - 1;
        if cur_state.hit_mask == goal_mask {
            // Item already satisfies every target of this archetype — let normal advisor handle finishing/selling.
            continue;
        }

        // Protect genuine high-value off-meta Rares (`0` archetype hits, worth well above base
        // floor & >= 15% of finished archetype value) from being treated as bricked craft bases.
        let offmeta_rare_cap = (arch.base_cost_div * 2.0)
            .max(arch.market_price_div * 0.15)
            .max(2.0);
        if cur_state.rarity == RARITY_RARE
            && cur_state.hit_mask == 0
            && ctx.root_div > offmeta_rare_cap
        {
            continue;
        }

        let Some(cached) = solve_or_get_cached(
            &parsed.slot_key,
            parsed.ilvl,
            arch,
            &start_cfg,
            ctx.pdb,
            slot_db,
            ctx.prices,
        ) else {
            continue;
        };

        let Some(row) = cached.full_policy.get(&cur_state) else {
            continue;
        };

        let is_restart = row.action.starts_with("Restart");
        // Never emit a Restart / 3-to-1 Reforge move on a fractured item!
        if is_restart && frac_count >= 1 {
            continue;
        }

        // Only activate when the solved exact Bellman MDP is genuinely profitable (< 85% of market price).
        if frac_count == 0 {
            if !cached.expected_cost_div.is_finite()
                || cached.expected_cost_div >= arch.market_price_div * 0.85
            {
                continue;
            }
        } else if !row.expected_remaining_div.is_finite()
            || row.expected_remaining_div >= arch.market_price_div * 0.85
        {
            continue;
        }

        // Never recommend 3-to-1 reforging an item whose current market value clearly exceeds
        // brick/base salvage territory.
        if is_restart && ctx.root_div > offmeta_rare_cap {
            continue;
        }

        let step_cost_div = round_4dp(row.step_cost_div.max(0.0));
        let mdp_net_wealth = (arch.market_price_div - row.expected_remaining_div).max(0.0);
        if mdp_net_wealth <= ctx.root_div + 0.05 {
            continue;
        }
        // `eval.rs` computes `ev_div = gross_ev - cost_div`, so setting `fixed_value_div =
        // mdp_net_wealth + step_cost_div` preserves exact Bellman `ev_div = market - V*(s)`!
        let mdp_gross_ev = round_4dp(mdp_net_wealth + step_cost_div);

        let target_summary = arch
            .target_families
            .iter()
            .map(|(_, fam, mt)| {
                if *mt > 0 {
                    format!("{fam} (T{mt})")
                } else {
                    fam.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" + ");

        let (move_id, short_name, action_label, target_slot, outcome_label, first_step) =
            if is_restart {
                (
                    "mdp_restart_3to1".to_string(),
                    "3-to-1 Reforge".to_string(),
                    "3-to-1 Reforge Bench (Restart Base)".to_string(),
                    "3:1".to_string(),
                    format!(
                        "3-to-1 Reforge -> restart (~{:.1}d exp. rem -> {:.1}d target)",
                        row.expected_remaining_div, arch.market_price_div
                    ),
                    format!(
                        "Recycle brick via 3-to-1 Reforging Bench (amortized restart ~{step_cost_div:.2}d; expected remaining {:.2}d)",
                        row.expected_remaining_div
                    ),
                )
            } else {
                (
                    format!("mdp_{}", action_slug(&row.action)),
                    row.action.clone(),
                    format!("{} (Exact Bellman MDP)", row.action),
                    "MDP".to_string(),
                    format!(
                        "{} (step {step_cost_div:.2}d; ~{:.1}d exp. rem -> {:.1}d target)",
                        row.action, row.expected_remaining_div, arch.market_price_div
                    ),
                    format!(
                        "Apply {} (~{step_cost_div:.2}d; expected remaining to finish {:.2}d)",
                        row.action, row.expected_remaining_div
                    ),
                )
            };

        let learned_target_step = if frac_count == 0 {
            format!(
                "Learned target ({}+S): {target_summary} (~{:.1}d market vs {:.1}d exact MDP cost, n={})",
                arch.min_sockets, arch.market_price_div, cached.expected_cost_div, arch.support
            )
        } else {
            format!(
                "Learned target ({}+S, fractured): {target_summary} (~{:.1}d market vs {:.1}d exact MDP rem., n={})",
                arch.min_sockets, arch.market_price_div, row.expected_remaining_div, arch.support
            )
        };
        let mut plan_steps = vec![first_step, learned_target_step];
        if !row.estimates.is_empty() {
            plan_steps.push(format!("MDP assumptions: {}", row.estimates.join(", ")));
        }

        let cand = CandidateMove {
            move_id,
            short_name,
            action_label,
            badge: "MDP".to_string(),
            target_slot,
            target_mod: target_summary,
            cost_div: step_cost_div,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: outcome_label,
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: Some(mdp_gross_ev),
                algebra: None,
            }],
            plan_steps,
            top_mod_odds: Vec::new(),
        };

        if best_choice
            .as_ref()
            .is_none_or(|(best_w, _)| mdp_net_wealth > *best_w)
        {
            best_choice = Some((mdp_net_wealth, cand));
        }
    }

    best_choice.map(|(_, mv)| mv)
}
