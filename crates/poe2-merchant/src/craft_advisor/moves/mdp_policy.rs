//! Exact Infinite-Horizon Bellman MDP Policy Move (`craft_advisor::moves::mdp_policy`).
//!
//! Bridges `poe2_craft_sim::solve_mdp_with_full_policy_and_seed` directly into interactive `Ctrl+C`
//! `craft_advisor` for uncorrupted, non-veiled Normal / Magic / Rare items — including mid-craft
//! `{ Crafted }` items (`Essence of Horror`, `Essence of the Breach`, Greater Essences, and
//! non-target crafted junk), `1-Fractured` Magic/Rare bases (`FRAC_HIT`, `FRAC_JUNK_P`,
//! `FRAC_JUNK_S`, `FRAC_BREACH_ONLY`), and same-side `2-Fractured` Rare bases (`FRAC_2P_JUNK`,
//! `FRAC_2S_JUNK`) — in slots with a data-driven [`LearnedCraftArchetype`].
//!
//! Solved MDPs (`rollouts = 0`, `< 3ms`) are cached in-process by `(slot_key, ilvl,
//! archetype, start_cfg, extra_seed, slot_db_sig, prices_sig)` so repeated `Ctrl+C` lookups
//! complete in `< 0.1ms`.
//!
//! Zero hardcoded slot names or modifier lists, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use super::prices::round_4dp;
use super::{CandidateMove, CandidateOutcome, MoveContext};
use crate::craft_advisor::pool_eval::render_poe2db_midroll_text;
use crate::gbdt::is_gbdt_header_or_rarity_feature;
use crate::local_model::{
    LearnedCraftArchetype, LocalFactorModel, normalize_mod_key_and_roll,
};
use poe2_craft_sim::{
    AffixSide, DESEC_HIT, DESEC_JUNK, DESEC_JUNK_S, DESEC_NONE, FRAC_2P_JUNK, FRAC_2S_JUNK,
    FRAC_BREACH_ONLY, FRAC_HIT, FRAC_JUNK_P, FRAC_JUNK_S, FRAC_NONE, MdpPolicyRow, MdpSpec,
    MdpState, RecoveryConfig, StartRarity, TargetModSpec, solve_mdp_with_full_policy_and_seed,
};
use poe2_craft_solver::base_items::{TOP_TIER_BASE_RATIO, base_items_db};
use poe2_craft_solver::poe2db::{SlotModDb, normalize_mod_template};
use poe2_craft_solver::state::{RARITY_MAGIC, RARITY_NORMAL, RARITY_RARE};
use poe2_craft_solver::{
    ParsedItem, ParsedMod, Poe2Db, SolverPrices, is_attack_weapon_slot, normal_max_sockets,
    projected_defences, shares_group, state_from_parsed,
};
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
    start_crafted_used: bool,
    allow_essences: bool,
    recycle_3_to_1: bool,
    base_cost_div: f64,
}

#[derive(Clone, Debug)]
struct MappedMdpInput {
    cur_state: MdpState,
    cfg: MdpStartConfig,
    frac_indices: Vec<usize>,
    matched_frac_hits: usize,
    needs_seed: bool,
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

#[allow(clippy::too_many_arguments)]
fn compute_mdp_cache_key(
    slot_key: &str,
    ilvl: u8,
    max_ps: (u8, u8),
    arch: &LearnedCraftArchetype,
    effective_target_div: f64,
    cfg: &MdpStartConfig,
    extra_seed: Option<MdpState>,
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
            max_ps.0,
            max_ps.1,
            arch.min_sockets,
            cfg.start_rarity.as_u8(),
            cfg.start_fractured,
            cfg.start_junk_p,
            cfg.start_junk_s,
            u8::from(cfg.start_crafted_used),
            u8::from(cfg.allow_essences),
            u8::from(cfg.recycle_3_to_1),
            cfg.start_hits.len() as u8,
        ],
    );
    if let Some(seed) = extra_seed {
        h = fnv1a_update(
            h,
            &[
                1u8,
                seed.rarity,
                seed.hit_mask,
                seed.junk_p,
                seed.junk_s,
                seed.desec_state,
                seed.fractured,
                u8::from(seed.crafted_used),
                u8::from(seed.crafted_junk),
            ],
        );
    } else {
        h = fnv1a_update(h, &[0u8]);
    }
    for &hi in &cfg.start_hits {
        h = fnv1a_update(h, &[hi as u8]);
    }
    for (side, fam, mt) in &cfg.ordered_targets {
        h = fnv1a_update(h, side.as_bytes());
        h = fnv1a_update(h, &[0xfe]);
        h = fnv1a_update(h, fam.as_bytes());
        h = fnv1a_update(h, &[*mt]);
    }
    let quantized_target_tenths = (effective_target_div.max(0.0) * 10.0).round() as u64;
    h = fnv1a_update(h, &quantized_target_tenths.to_le_bytes());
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
    if target_max_tier > 0 {
        if eff_tier > 0 {
            return eff_tier <= target_max_tier;
        }
        let m = &parsed.mods[mod_idx];
        return slot_db.tierless_mod_meets_core_max_tier(
            target_side,
            target_family,
            &m.text,
            m.ilvl,
            target_max_tier,
        );
    }
    true
}

/// Pure data-driven check matching `poe2-craft-sim::mdp`: true iff `(side, family)` is produced
/// exclusively by `Essence of the Breach` (`{ Fractured, Crafted }`) in `slot_db` at `<= ilvl`.
fn is_breach_only_target(slot_db: &SlotModDb, side: &str, family: &str, ilvl: u8) -> bool {
    let matches_breach = slot_db.perfect_essence.iter().any(|ess| {
        ess.name.eq_ignore_ascii_case("Essence of the Breach")
            && ess.side.eq_ignore_ascii_case(side)
            && (ess.family.eq_ignore_ascii_case(family) || shares_group(&ess.family, family))
    });
    if !matches_breach {
        return false;
    }
    let is_prefix = side.eq_ignore_ascii_case("prefix");
    let core_fams = if is_prefix {
        &slot_db.prefix
    } else {
        &slot_db.suffix
    };
    let desec_pool = if is_prefix {
        &slot_db.desecrated_prefix
    } else {
        &slot_db.desecrated_suffix
    };
    let has_other_source = core_fams.iter().any(|f| {
        (f.family.eq_ignore_ascii_case(family) || shares_group(&f.family, family))
            && f.tiers.iter().any(|t| t.ilvl <= ilvl)
    }) || desec_pool.iter().any(|d| {
        d.ilvl <= ilvl && (d.family.eq_ignore_ascii_case(family) || shares_group(&d.family, family))
    }) || slot_db.essence.iter().any(|e| {
        e.side.eq_ignore_ascii_case(side)
            && (e.family.eq_ignore_ascii_case(family) || shares_group(&e.family, family))
    }) || slot_db.perfect_essence.iter().any(|e| {
        !e.name.eq_ignore_ascii_case("Essence of the Breach")
            && e.side.eq_ignore_ascii_case(side)
            && (e.family.eq_ignore_ascii_case(family) || shares_group(&e.family, family))
    });
    !has_other_source
}

fn map_parsed_to_mdp_state_and_config(
    parsed: &ParsedItem,
    max_ps: (u8, u8),
    arch: &LearnedCraftArchetype,
    pdb: &Poe2Db,
    slot_db: &SlotModDb,
    frac_count: usize,
    crafted_cap: usize,
) -> Option<MappedMdpInput> {
    let rarity = if parsed.rarity.eq_ignore_ascii_case("Normal") {
        RARITY_NORMAL
    } else if parsed.rarity.eq_ignore_ascii_case("Magic") {
        RARITY_MAGIC
    } else if parsed.rarity.eq_ignore_ascii_case("Rare") {
        RARITY_RARE
    } else {
        return None;
    };

    if frac_count > 2 {
        return None;
    }
    if frac_count > 0 && rarity == RARITY_NORMAL {
        return None;
    }
    if frac_count == 2 && rarity != RARITY_RARE {
        return None;
    }

    let ilvl = parsed.ilvl.max(1);
    let (max_p, max_s) = max_ps;
    let arch_p_targets = arch
        .target_families
        .iter()
        .filter(|(s, _, _)| s.eq_ignore_ascii_case("prefix"))
        .count() as u8;
    let arch_s_targets = arch
        .target_families
        .iter()
        .filter(|(s, _, _)| s.eq_ignore_ascii_case("suffix"))
        .count() as u8;
    if arch_p_targets > max_p || arch_s_targets > max_s {
        return None;
    }

    // Prohibitive restart cost on fractured bases so the Bellman solver NEVER shortcuts via
    // `Restart (buy new base)` and `expected_remaining_div` is purely the remaining currency cost
    // on this exact fractured base, while staying independent of `ctx.root_div` so `MDP_CACHE`
    // hits remain 100% across repeated `Ctrl+C` lookups.
    let no_restart_base_cost = (arch.market_price_div * 100.0).max(10_000.0);

    let (frac_indices, matched_frac_hits, cfg) = if frac_count == 0 {
        (
            Vec::new(),
            0usize,
            MdpStartConfig {
                ordered_targets: arch.target_families.clone(),
                start_rarity: StartRarity::Normal,
                start_hits: Vec::new(),
                start_junk_p: 0,
                start_junk_s: 0,
                start_fractured: FRAC_NONE,
                start_crafted_used: false,
                allow_essences: true,
                recycle_3_to_1: true,
                base_cost_div: arch.base_cost_div.max(0.05),
            },
        )
    } else if frac_count == 1 {
        let frac_idx = parsed.mods.iter().position(|m| m.fractured)?;
        let start_rarity = if rarity == RARITY_MAGIC {
            StartRarity::Magic
        } else {
            StartRarity::Rare
        };
        let frac_is_crafted_lock = parsed.mods[frac_idx].crafted && crafted_cap <= 1;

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
            let first_is_breach = is_breach_only_target(
                slot_db,
                &ordered_targets[0].0,
                &ordered_targets[0].1,
                ilvl,
            );
            // Live-verified PoE2 1.0 rule: `Essence of the Breach` is strictly blocked on already-
            // fractured items (and Rare-only, never Magic).
            if first_is_breach && rarity != RARITY_RARE {
                return None;
            }
            if ordered_targets
                .iter()
                .skip(1)
                .any(|(s, f, _)| is_breach_only_target(slot_db, s, f, ilvl))
            {
                return None;
            }
            let (start_fractured, start_crafted_used, allow_essences) = if first_is_breach {
                (FRAC_BREACH_ONLY, true, false)
            } else if frac_is_crafted_lock {
                (FRAC_HIT, true, false)
            } else {
                (FRAC_HIT, false, true)
            };
            (
                vec![frac_idx],
                1usize,
                MdpStartConfig {
                    ordered_targets,
                    start_rarity,
                    start_hits: vec![0],
                    start_junk_p: 0,
                    start_junk_s: 0,
                    start_fractured,
                    start_crafted_used,
                    allow_essences,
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
            // Live-verified PoE2 1.0 rule: `Essence of the Breach` is strictly blocked on already-
            // fractured items.
            if arch
                .target_families
                .iter()
                .any(|(s, f, _)| is_breach_only_target(slot_db, s, f, ilvl))
            {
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
            let p_targets = arch
                .target_families
                .iter()
                .filter(|(s, _, _)| s.eq_ignore_ascii_case("prefix"))
                .count() as u8;
            let s_targets = arch
                .target_families
                .iter()
                .filter(|(s, _, _)| s.eq_ignore_ascii_case("suffix"))
                .count() as u8;
            if (start_fractured == FRAC_JUNK_P && p_targets > max_p.saturating_sub(1))
                || (start_fractured == FRAC_JUNK_S && s_targets > max_s.saturating_sub(1))
            {
                return None;
            }
            (
                vec![frac_idx],
                0usize,
                MdpStartConfig {
                    ordered_targets: arch.target_families.clone(),
                    start_rarity,
                    start_hits: Vec::new(),
                    start_junk_p,
                    start_junk_s,
                    start_fractured,
                    start_crafted_used: frac_is_crafted_lock,
                    allow_essences: !frac_is_crafted_lock,
                    recycle_3_to_1: false,
                    base_cost_div: no_restart_base_cost,
                },
            )
        }
    } else {
        // `frac_count == 2` on a Rare item: map same-side 2-fractured bases cleanly into
        // `FRAC_2P_JUNK` / `FRAC_2S_JUNK` (handling 0, 1, or 2 fractured archetype target hits by
        // solving the exact remaining targets while keeping both fractured slots locked).
        // Cross-side (`1P + 1S`) fractures have no exact `MdpState::fractured` variant and are
        // skipped cleanly rather than mis-modeling fracture protection.
        let f_idxs: Vec<usize> = parsed
            .mods
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.fractured.then_some(i))
            .collect();
        if f_idxs.len() != 2 {
            return None;
        }
        let all_p = f_idxs
            .iter()
            .all(|&i| parsed.mods[i].side.eq_ignore_ascii_case("prefix"));
        let all_s = f_idxs
            .iter()
            .all(|&i| parsed.mods[i].side.eq_ignore_ascii_case("suffix"));
        if !all_p && !all_s {
            return None;
        }

        let mut matched_targets: Vec<usize> = Vec::new();
        for &fidx in &f_idxs {
            let hit_ti = arch.target_families.iter().enumerate().find_map(
                |(ti, (t_side, t_fam, t_max_tier))| {
                    if matched_targets.contains(&ti) {
                        return None;
                    }
                    mod_matches_target(parsed, fidx, t_side, t_fam, *t_max_tier, pdb, slot_db)
                        .then_some(ti)
                },
            );
            if let Some(ti) = hit_ti {
                matched_targets.push(ti);
            } else {
                // Non-target fractured mod must not share a group with any remaining archetype target.
                let (eff_fam, _) = effective_mod_family_and_tier(parsed, fidx, pdb);
                let blocks_remaining =
                    arch.target_families
                        .iter()
                        .enumerate()
                        .any(|(ti, (t_side, t_fam, _))| {
                            !matched_targets.contains(&ti)
                                && mod_matches_target_family(
                                    parsed, fidx, &eff_fam, t_side, t_fam, slot_db,
                                )
                        });
                if blocks_remaining {
                    return None;
                }
            }
        }

        let ordered_targets: Vec<(String, String, u8)> = arch
            .target_families
            .iter()
            .enumerate()
            .filter_map(|(ti, t)| (!matched_targets.contains(&ti)).then_some(t.clone()))
            .collect();
        if ordered_targets.is_empty() {
            // All archetype targets are already satisfied by the 2 fractured mods.
            return None;
        }
        // Live-verified PoE2 1.0 rule: `Essence of the Breach` is strictly blocked on already-
        // fractured items.
        if ordered_targets
            .iter()
            .any(|(s, f, _)| is_breach_only_target(slot_db, s, f, ilvl))
        {
            return None;
        }

        let rem_p_targets = ordered_targets
            .iter()
            .filter(|(s, _, _)| s.eq_ignore_ascii_case("prefix"))
            .count() as u8;
        let rem_s_targets = ordered_targets
            .iter()
            .filter(|(s, _, _)| s.eq_ignore_ascii_case("suffix"))
            .count() as u8;
        if (all_p && rem_p_targets > max_p.saturating_sub(2))
            || (all_s && rem_s_targets > max_s.saturating_sub(2))
        {
            return None;
        }

        let frac_crafted_count = f_idxs.iter().filter(|&&i| parsed.mods[i].crafted).count();
        let perm_crafted_locked = frac_crafted_count >= crafted_cap;
        let (start_fractured, start_junk_p, start_junk_s) = if all_p {
            (FRAC_2P_JUNK, 2u8, 0u8)
        } else {
            (FRAC_2S_JUNK, 0u8, 2u8)
        };
        (
            f_idxs,
            matched_targets.len(),
            MdpStartConfig {
                ordered_targets,
                start_rarity: StartRarity::Rare,
                start_hits: Vec::new(),
                start_junk_p,
                start_junk_s,
                start_fractured,
                start_crafted_used: perm_crafted_locked,
                allow_essences: !perm_crafted_locked,
                recycle_3_to_1: false,
                base_cost_div: no_restart_base_cost,
            },
        )
    };

    let mut hit_mask: u8 = 0;
    let mut junk_p: u8 = 0;
    let mut junk_s: u8 = 0;
    let mut desec_state: u8 = DESEC_NONE;
    let mut crafted_total = 0usize;
    let mut crafted_matched_hit = false;
    let mut crafted_is_frac = false;
    let mut crafted_unfrac_junk_p = 0usize;
    let mut crafted_unfrac_junk_s = 0usize;

    if !frac_indices.is_empty() {
        match cfg.start_fractured {
            FRAC_HIT | FRAC_BREACH_ONLY => hit_mask |= 1u8 << 0,
            FRAC_JUNK_P => junk_p = junk_p.saturating_add(1),
            FRAC_JUNK_S => junk_s = junk_s.saturating_add(1),
            FRAC_2P_JUNK => junk_p = junk_p.saturating_add(2),
            FRAC_2S_JUNK => junk_s = junk_s.saturating_add(2),
            _ => {}
        }
        for &fidx in &frac_indices {
            if parsed.mods[fidx].crafted {
                crafted_total += 1;
                crafted_is_frac = true;
                if matches!(cfg.start_fractured, FRAC_HIT | FRAC_BREACH_ONLY) {
                    crafted_matched_hit = true;
                }
            }
        }
    }

    for (idx, m) in parsed.mods.iter().enumerate() {
        if frac_indices.contains(&idx) {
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
            if m.crafted {
                crafted_total += 1;
                crafted_matched_hit = true;
            }
        } else if m.side.eq_ignore_ascii_case("prefix") {
            junk_p = junk_p.saturating_add(1);
            if m.desecrated && desec_state == DESEC_NONE {
                desec_state = DESEC_JUNK;
            }
            if m.crafted {
                crafted_total += 1;
                crafted_unfrac_junk_p += 1;
            }
        } else if m.side.eq_ignore_ascii_case("suffix") {
            junk_s = junk_s.saturating_add(1);
            if m.desecrated && desec_state == DESEC_NONE {
                desec_state = DESEC_JUNK_S;
            }
            if m.crafted {
                crafted_total += 1;
                crafted_unfrac_junk_s += 1;
            }
        }
    }

    // Validate slot bounds before querying or seeding the MDP.
    let (cap_p, cap_s) = match rarity {
        RARITY_NORMAL => (0u8, 0u8),
        RARITY_MAGIC => (1u8, 1u8),
        _ => (max_p, max_s),
    };
    let mut hp = 0u8;
    let mut hs = 0u8;
    for (ti, (t_side, _, _)) in cfg.ordered_targets.iter().enumerate() {
        if (hit_mask & (1u8 << ti)) != 0 {
            if t_side.eq_ignore_ascii_case("prefix") {
                hp = hp.saturating_add(1);
            } else {
                hs = hs.saturating_add(1);
            }
        }
    }
    if hp + junk_p > cap_p || hs + junk_s > cap_s {
        return None;
    }

    let cur_crafted_used = crafted_total >= crafted_cap || cfg.start_crafted_used;
    let cur_crafted_junk = if !cur_crafted_used || crafted_matched_hit || crafted_is_frac {
        false
    } else if cfg.start_fractured == FRAC_2P_JUNK {
        crafted_unfrac_junk_p > 0
    } else if cfg.start_fractured == FRAC_2S_JUNK {
        crafted_unfrac_junk_s > 0
    } else {
        crafted_unfrac_junk_p + crafted_unfrac_junk_s > 0
    };

    let cur_state = MdpState {
        rarity,
        hit_mask,
        junk_p,
        junk_s,
        desec_state,
        fractured: cfg.start_fractured,
        crafted_used: cur_crafted_used,
        crafted_junk: cur_crafted_junk,
    };

    // States with non-target crafted junk (outside 2-frac full-side scrubber states) or 0-hit
    // crafted_used are not reached by Normal-start BFS unless explicitly seeded.
    let is_2frac_scrubber =
        (cfg.start_fractured == FRAC_2P_JUNK && max_p >= 3 && junk_p == max_p && cur_crafted_junk)
            || (cfg.start_fractured == FRAC_2S_JUNK
                && max_s >= 3
                && junk_s == max_s
                && cur_crafted_junk);
    let needs_seed = (cur_crafted_junk && !is_2frac_scrubber)
        || (cur_crafted_used && !cfg.start_crafted_used && hit_mask == 0);

    Some(MappedMdpInput {
        cur_state,
        cfg,
        frac_indices,
        matched_frac_hits,
        needs_seed,
    })
}

/// Maximum distinct subladders evaluated per multi-subladder target family (e.g. Amulet
/// `IncreaseSocketedGemLevel` has 5 subladders; Wand `IncreaseSocketedGemLevel` has 6).
const MAX_SUBLADDERS_PER_TARGET: usize = 6;

/// Maximum total subladder combinations priced per archetype terminal target (keeps `<0.2ms`).
const MAX_TARGET_SUBLADDER_COMBOS: usize = 12;

/// Resolve all distinct rollable subladder `(weight, ParsedMod)` candidates for one archetype
/// target `(side, family, max_tier)` at `ilvl` strictly from `slot_db` (`poe2db_1_0.json`), with
/// zero hardcoded mod lists and zero jackpot cherry-picking.
///
/// For single-subladder families (99% of targets), returns 1 element. For multi-subladder families
/// whose MDP weight pools all subladders together (e.g. Amulet `IncreaseSocketedGemLevel` `+3`
/// Spell/Minion/Melee/Projectile/Trap), returns all distinct subladders (up to 6) with their exact
/// `poe2db` roll weights so [`synthesize_and_price_archetype_target`] computes the true
/// weight-weighted expected target price!
fn resolve_archetype_target_subladders(
    slot_db: &SlotModDb,
    side: &str,
    family: &str,
    max_tier: u8,
    ilvl: u8,
) -> Vec<(f64, ParsedMod)> {
    let is_prefix = side.eq_ignore_ascii_case("prefix");
    let side_str = if is_prefix { "prefix" } else { "suffix" };
    let core_fams = if is_prefix {
        &slot_db.prefix
    } else {
        &slot_db.suffix
    };

    if let Some(mf) = core_fams
        .iter()
        .find(|f| f.family.eq_ignore_ascii_case(family))
    {
        let eligible: Vec<_> = mf
            .tiers
            .iter()
            .filter(|t| {
                t.ilvl <= ilvl && (max_tier == 0 || (t.tier_rank() > 0 && t.tier_rank() <= max_tier))
            })
            .collect();
        if !eligible.is_empty() {
            // Pick the conservative target tier rank within `1..=max_tier` (exact `max_tier` if
            // rollable, else highest available rank <= `max_tier`, or median rank if untiered).
            let target_rank = if max_tier > 0 {
                if eligible.iter().any(|t| t.tier_rank() == max_tier) {
                    max_tier
                } else {
                    eligible
                        .iter()
                        .map(|t| t.tier_rank())
                        .max()
                        .unwrap_or(1)
                }
            } else {
                let mut ranks: Vec<u8> = eligible.iter().map(|t| t.tier_rank()).collect();
                ranks.sort_unstable();
                ranks[ranks.len() / 2]
            };

            let at_rank: Vec<_> = eligible
                .iter()
                .copied()
                .filter(|t| t.tier_rank() == target_rank)
                .collect();
            let pool = if at_rank.is_empty() {
                &eligible
            } else {
                &at_rank
            };

            // Deduplicate distinct subladder templates deterministically, preserving exact poe2db
            // roll weight for each subladder so multi-subladder targets are weight-averaged.
            let mut by_tmpl: std::collections::BTreeMap<String, &poe2_craft_solver::ModTier> =
                std::collections::BTreeMap::new();
            for &t in pool {
                let key = normalize_mod_template(&t.text);
                if key.is_empty() {
                    continue;
                }
                by_tmpl
                    .entry(key)
                    .and_modify(|prev| {
                        if (t.weight, t.ilvl) > (prev.weight, prev.ilvl) {
                            *prev = t;
                        }
                    })
                    .or_insert(t);
            }
            let mut distinct: Vec<&poe2_craft_solver::ModTier> = by_tmpl.into_values().collect();
            distinct.sort_by(|a, b| {
                b.weight
                    .cmp(&a.weight)
                    .then_with(|| b.ilvl.cmp(&a.ilvl))
                    .then_with(|| a.text.cmp(&b.text))
            });
            distinct.truncate(MAX_SUBLADDERS_PER_TARGET);

            let mut out = Vec::with_capacity(distinct.len());
            for chosen in distinct {
                let text = render_poe2db_midroll_text(&chosen.text);
                if !text.is_empty() {
                    out.push((
                        f64::from(chosen.weight.max(1)),
                        ParsedMod {
                            side: side_str.to_string(),
                            text,
                            name: chosen.name.clone(),
                            family: mf.family.clone(),
                            tier: chosen.tier_rank(),
                            ilvl: chosen.ilvl,
                            crafted: false,
                            fractured: false,
                            desecrated: false,
                            quality_inc_pct: 0,
                            quality_dec_pct: 0,
                            is_good: true,
                        },
                    ));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    // Essence / Perfect Essence / Alloy target (e.g. SoulCore / Essence of Horror, Breach Max Quality).
    if let Some(ess) = slot_db
        .perfect_essence
        .iter()
        .chain(slot_db.essence.iter())
        .find(|e| {
            e.side.eq_ignore_ascii_case(side)
                && e.family.eq_ignore_ascii_case(family)
                && e.ilvl <= ilvl
                && (max_tier == 0
                    || slot_db.tierless_mod_meets_core_max_tier(
                        side_str,
                        &e.family,
                        &e.text,
                        e.ilvl,
                        max_tier,
                    ))
        })
    {
        let text = render_poe2db_midroll_text(&ess.text);
        if !text.is_empty() {
            return vec![(
                1.0,
                ParsedMod {
                    side: side_str.to_string(),
                    text,
                    name: ess.name.clone(),
                    family: ess.family.clone(),
                    tier: 0,
                    ilvl: ess.ilvl,
                    crafted: true,
                    fractured: false,
                    desecrated: false,
                    quality_inc_pct: 0,
                    quality_dec_pct: 0,
                    is_good: true,
                },
            )];
        }
    }

    // Desecrated-only target pool.
    let desec_pool = if is_prefix {
        &slot_db.desecrated_prefix
    } else {
        &slot_db.desecrated_suffix
    };
    if let Some(dm) = desec_pool
        .iter()
        .filter(|d| d.family.eq_ignore_ascii_case(family) && d.ilvl <= ilvl)
        .max_by(|a, b| a.weight.cmp(&b.weight).then_with(|| a.ilvl.cmp(&b.ilvl)))
    {
        let text = render_poe2db_midroll_text(&dm.text);
        if !text.is_empty() {
            return vec![(
                f64::from(dm.weight.max(1)),
                ParsedMod {
                    side: side_str.to_string(),
                    text,
                    name: String::new(),
                    family: dm.family.clone(),
                    tier: 0,
                    ilvl: dm.ilvl,
                    crafted: false,
                    fractured: false,
                    desecrated: true,
                    quality_inc_pct: 0,
                    quality_dec_pct: 0,
                    is_good: true,
                },
            )];
        }
    }

    Vec::new()
}

/// Accumulate flat (`+# to Spirit`) and percentage (`#% increased Spirit`) contributions across
/// single-line AND multi-line hybrid modifiers (e.g. `Diplomat's` `31% increased Spirit\n+39 to
/// maximum Mana`, `poe2db_1_0.json` concatenated `(35—38)% increased Spirit+(42—45) to maximum Mana`,
/// or ` / ` / ` + ` separated lines).
fn accumulate_spirit_mod_lines(text: &str, flat_out: &mut f64, pct_out: &mut f64) {
    for line in text
        .lines()
        .flat_map(|l| l.split(" / "))
        .flat_map(|l| l.split(" + "))
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Handle `poe2db_1_0.json` concatenated hybrid strings like
        // `(35—38)% increased Spirit+(42—45) to maximum Mana` where `+` has no spaces.
        if let Some(idx) = trimmed.find("Spirit+") {
            let first = &trimmed[..idx + "Spirit".len()];
            let (k, r) = normalize_mod_key_and_roll(first);
            if k.eq_ignore_ascii_case("#% increased Spirit") {
                *pct_out += r;
            } else if k.eq_ignore_ascii_case("+# to Spirit") {
                *flat_out += r;
            }
            continue;
        }
        let (k, r) = normalize_mod_key_and_roll(trimmed);
        if k.eq_ignore_ascii_case("+# to Spirit") {
            *flat_out += r;
        } else if k.eq_ignore_ascii_case("#% increased Spirit") {
            *pct_out += r;
        }
    }
}

/// Infer unaugmented base Spirit from `item_text` + `parsed.mods` + `parsed.runes` (for Sceptres
/// carrying a `Spirit: <N>` header) and project the synthesized terminal item's Spirit header cleanly.
fn project_terminal_spirit_header(
    item_text: &str,
    parsed: &ParsedItem,
    term_mods: &[ParsedMod],
) -> Option<i32> {
    let mut obs_spirit = 0.0_f64;
    for line in item_text.lines().take(24) {
        if let Some(rest) = line.trim().strip_prefix("Spirit:") {
            let (_, sr) = normalize_mod_key_and_roll(rest.trim());
            if sr.is_finite() && sr > 0.0 {
                obs_spirit = sr;
                break;
            }
        }
    }
    if obs_spirit <= 0.0 {
        return None;
    }
    let mut old_flat = 0.0_f64;
    let mut old_pct = 0.0_f64;
    for m in &parsed.mods {
        accumulate_spirit_mod_lines(&m.text, &mut old_flat, &mut old_pct);
    }
    for r in &parsed.runes {
        accumulate_spirit_mod_lines(r, &mut old_flat, &mut old_pct);
    }
    let old_q_mult = 1.0 + f64::from(parsed.quality) * 0.01;
    let denom = (1.0 + old_pct * 0.01) * old_q_mult;
    let base_spirit = ((obs_spirit / denom.max(1e-6)) - old_flat).max(1.0);

    let mut new_flat = 0.0_f64;
    let mut new_pct = 0.0_f64;
    for m in term_mods {
        accumulate_spirit_mod_lines(&m.text, &mut new_flat, &mut new_pct);
    }
    let proj = ((base_spirit + new_flat) * (1.0 + new_pct * 0.01) * 1.20)
        .round()
        .max(1.0) as i32;
    Some(proj)
}

/// Price one concrete synthesized terminal `ParsedItem` (with `mods` populated) via
/// `ctx.model.predict_item_local_fast_with_bracket`, returning
/// `(price_div, confidence, pure_ceiling_only, target_affix_keys_lower)`.
///
/// When `comp_bracket` reports `n_floor == 0 && n_near == 0 && n_ceiling > 0` (every single comp
/// in the slot is strictly stronger than this bare target — e.g. bare 3-mod gloves matched only
/// against 6-mod finished gloves), caps `price_div` conservatively at `<= 0.50 * ceiling_min_div`
/// and flags `pure_ceiling_only = true`.
fn price_synthesized_terminal_mods(
    ctx: &MoveContext,
    term_template: &ParsedItem,
    mods: Vec<ParsedMod>,
) -> (f64, u8, bool, std::collections::HashSet<String>) {
    let parsed = ctx.parsed;
    let mut term = term_template.clone();
    term.mods = mods;

    // Project realistic Q20 + Greater Iron Runes (with Horror +60% scaling when SoulCore is in
    // `term.mods`) identically to `eval.rs` / `v3_pricer.rs` on THIS base and socket count.
    let (st, mut meta) = state_from_parsed(&term);
    if meta.base_es == 0 {
        meta.base_es = ctx.meta.base_es;
    }
    if meta.base_ev == 0 {
        meta.base_ev = ctx.meta.base_ev;
    }
    if meta.base_ar == 0 {
        meta.base_ar = ctx.meta.base_ar;
    }
    if meta.base_aps <= 0.0 {
        meta.base_aps = ctx.meta.base_aps;
        meta.base_phys_avg_dmg = ctx.meta.base_phys_avg_dmg;
        meta.base_ele_avg_dmg = ctx.meta.base_ele_avg_dmg;
    }
    meta.astrids_rune_sockets = ctx.meta.astrids_rune_sockets;
    meta.actual_rune_es_inc = 0;
    meta.weapon_rune_phys_inc = 0;
    meta.filled_rune_sockets = 0;
    meta.actual_quality = 0;

    let (proj_a, proj_b, proj_c) = projected_defences(&st, &meta, false);
    if is_attack_weapon_slot(meta.slot_id) {
        if proj_a > 0 {
            term.total_dps = f64::from(proj_a);
        }
        if proj_b > 0 {
            term.phys_dps = f64::from(proj_b);
        }
        if proj_c > 0 {
            term.ele_dps = f64::from(proj_c);
        }
    } else {
        if meta.base_es > 0 || parsed.energy_shield > 0 {
            term.energy_shield = proj_a.max(0);
        }
        if meta.base_ev > 0 || parsed.evasion > 0 {
            term.evasion = proj_b.max(0);
        }
        if meta.base_ar > 0 || parsed.armour > 0 {
            term.armour = proj_c.max(0);
        }
    }

    let proj_spirit = project_terminal_spirit_header(ctx.item_text, parsed, &term.mods);

    // Assemble minimal clipboard text so `extract_model_features` (Spirit header) and
    // `evaluate_synergy_overrides` see the exact synthesized terminal item.
    let mut lines: Vec<String> = Vec::with_capacity(term.mods.len() + term.implicits.len() + 10);
    lines.push("Rarity: Rare".to_string());
    lines.push(term.base_type.clone());
    lines.push("--------".to_string());
    if term.quality > 0 {
        lines.push(format!("Quality: +{}% (augmented)", term.quality));
    }
    if term.energy_shield > 0 {
        lines.push(format!("Energy Shield: {} (augmented)", term.energy_shield));
    }
    if term.evasion > 0 {
        lines.push(format!("Evasion Rating: {} (augmented)", term.evasion));
    }
    if term.armour > 0 {
        lines.push(format!("Armour: {} (augmented)", term.armour));
    }
    if let Some(sp) = proj_spirit {
        lines.push(format!("Spirit: {sp} (augmented)"));
    }
    lines.push("--------".to_string());
    lines.push(format!("Item Level: {}", term.ilvl));
    if !term.implicits.is_empty() {
        lines.push("--------".to_string());
        for imp in &term.implicits {
            lines.push(imp.clone());
        }
    }
    if !term.mods.is_empty() {
        lines.push("--------".to_string());
        for m in &term.mods {
            lines.push(m.text.clone());
        }
    }
    let term_text = lines.join("\n");

    let (_, extracted_feats) = LocalFactorModel::extract_features_for_item(&term_text, &term);
    let target_affix_keys: std::collections::HashSet<String> = extracted_feats
        .into_iter()
        .filter(|(k, _)| !is_gbdt_header_or_rarity_feature(k))
        .map(|(k, _)| k.to_ascii_lowercase())
        .collect();

    let pred = ctx.model.predict_item_local_fast_with_bracket(
        ctx.overrides,
        &term.slot_key,
        &term.base_type,
        &term_text,
        &term,
        ctx.prices.effective_epd(),
    );
    let (price_div, pure_ceiling_only) = super::mdp_grounding::apply_unpaid_ceiling_bracket_guard(
        pred.price_div,
        pred.comp_bracket.as_ref(),
    );
    (
        price_div,
        pred.confidence.min(95) as u8,
        pure_ceiling_only,
        target_affix_keys,
    )
}

struct SynthesizedArchetypeTarget {
    price_div: f64,
    confidence: u8,
    pure_ceiling_only: bool,
    target_affix_keys_lower: std::collections::HashSet<String>,
}

/// Synthesize realistic terminal target `ParsedItem`(s) on THIS EXACT item's `base_type`, `ilvl`,
/// `sockets`, `implicits`, and (when 1- or 2-fractured) its actual `fractured` mod(s), populating
/// the archetype's target families at rollable `poe2db_1_0.json` midpoints plus projected Q20 +
/// Greater Iron Runes defences/DPS, and price via `ctx.model.predict_item_local_fast_with_bracket`.
///
/// When a target family contains multiple distinct subladder templates at the target rank (e.g.
/// Amulet `IncreaseSocketedGemLevel` `+3` Spell / Minion / Melee / Projectile / Trap), computes
/// the **exact `poe2db` weight-weighted average** target price & calibrated confidence across all
/// distinct subladders instead of cherry-picking the single jackpot subladder.
///
/// Returns `None` if `parsed.ilvl` cannot even roll one of the archetype's target families/tiers.
fn synthesize_and_price_archetype_target(
    ctx: &MoveContext,
    cfg: &MdpStartConfig,
    slot_db: &SlotModDb,
    frac_indices: &[usize],
) -> Option<SynthesizedArchetypeTarget> {
    let parsed = ctx.parsed;
    let ilvl = parsed.ilvl.max(1);
    let mut term_template = parsed.clone();
    term_template.rarity = "Rare".to_string();
    term_template.mods.clear();
    term_template.runes.clear();
    term_template.fractured_item = !frac_indices.is_empty();
    term_template.quality = parsed.quality.max(20);
    term_template.sockets = parsed.sockets.max(normal_max_sockets(&parsed.slot_key));
    term_template.filled_rune_sockets = 0;
    term_template.filled_iron_rune_sockets = 0;
    term_template.rune_es_inc = 0;
    term_template.rune_ev_inc = 0;
    term_template.rune_ar_inc = 0;
    term_template.rune_phys_inc = 0;
    term_template.energy_shield = 0;
    term_template.evasion = 0;
    term_template.armour = 0;
    term_template.total_dps = 0.0;
    term_template.phys_dps = 0.0;
    term_template.ele_dps = 0.0;

    let mut base_frac_mods: Vec<ParsedMod> = Vec::with_capacity(frac_indices.len());
    for &fidx in frac_indices {
        if let Some(fm) = parsed.mods.get(fidx) {
            base_frac_mods.push(fm.clone());
        }
    }

    let mut combos: Vec<(f64, Vec<ParsedMod>)> = vec![(1.0, base_frac_mods)];
    for (ti, (t_side, t_fam, t_max_tier)) in cfg.ordered_targets.iter().enumerate() {
        if matches!(cfg.start_fractured, FRAC_HIT | FRAC_BREACH_ONLY) && ti == 0 {
            continue;
        }
        let subladders = resolve_archetype_target_subladders(slot_db, t_side, t_fam, *t_max_tier, ilvl);
        if subladders.is_empty() {
            return None;
        }
        if subladders.len() == 1 {
            let (_w, tm) = &subladders[0];
            for (_, mods) in &mut combos {
                mods.push(tm.clone());
            }
        } else {
            let max_branch = (MAX_TARGET_SUBLADDER_COMBOS / combos.len().max(1))
                .clamp(1, subladders.len());
            let mut next_combos = Vec::with_capacity(combos.len() * max_branch);
            for (cw, cmods) in combos {
                for (sw, sm) in subladders.iter().take(max_branch) {
                    let mut nm = cmods.clone();
                    nm.push(sm.clone());
                    next_combos.push((cw * *sw, nm));
                }
            }
            combos = next_combos;
        }
    }

    let mut weight_sum = 0.0_f64;
    let mut weighted_price = 0.0_f64;
    let mut weighted_conf = 0.0_f64;
    let mut all_pure_ceiling = true;
    let mut union_affix_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (w, mods) in combos {
        let eff_w = if w.is_finite() && w > 0.0 { w } else { 1.0 };
        let (p_div, conf, pure_ceil, affix_keys) =
            price_synthesized_terminal_mods(ctx, &term_template, mods);
        weight_sum += eff_w;
        weighted_price += eff_w * p_div;
        weighted_conf += eff_w * f64::from(conf);
        if !pure_ceil {
            all_pure_ceiling = false;
        }
        union_affix_keys.extend(affix_keys);
    }
    if weight_sum <= 1e-12 {
        return None;
    }
    let avg_price = weighted_price / weight_sum;
    let avg_conf = (weighted_conf / weight_sum).round().clamp(0.0, 95.0) as u8;
    Some(SynthesizedArchetypeTarget {
        price_div: avg_price,
        confidence: avg_conf,
        pure_ceiling_only: all_pure_ceiling,
        target_affix_keys_lower: union_affix_keys,
    })
}

/// Synthesize and price the same archetype target mods on a specific reference `base_name`
/// (e.g. the slot's top-tier Q0 base from `base_items_1_0.json`) at the exact same `ilvl` and
/// `sockets` so sub-top defence/weapon bases can scale `arch.market_price_div` by their true
/// relative `LocalFactorModel` valuation `(actual_base / top_base)` with zero hardcoding.
fn synthesize_and_price_on_override_base(
    ctx: &MoveContext,
    cfg: &MdpStartConfig,
    slot_db: &SlotModDb,
    frac_indices: &[usize],
    override_base_name: &str,
) -> Option<f64> {
    let parsed = ctx.parsed;
    let ilvl = parsed.ilvl.max(1);
    let mut term_template = parsed.clone();
    term_template.base_type = override_base_name.to_string();
    term_template.rarity = "Rare".to_string();
    term_template.mods.clear();
    term_template.runes.clear();
    term_template.fractured_item = !frac_indices.is_empty();
    term_template.quality = parsed.quality.max(20);
    term_template.sockets = parsed.sockets.max(normal_max_sockets(&parsed.slot_key));
    term_template.filled_rune_sockets = 0;
    term_template.filled_iron_rune_sockets = 0;
    term_template.rune_es_inc = 0;
    term_template.rune_ev_inc = 0;
    term_template.rune_ar_inc = 0;
    term_template.rune_phys_inc = 0;
    term_template.energy_shield = 0;
    term_template.evasion = 0;
    term_template.armour = 0;
    term_template.total_dps = 0.0;
    term_template.phys_dps = 0.0;
    term_template.ele_dps = 0.0;

    let mut base_frac_mods: Vec<ParsedMod> = Vec::with_capacity(frac_indices.len());
    for &fidx in frac_indices {
        if let Some(fm) = parsed.mods.get(fidx) {
            base_frac_mods.push(fm.clone());
        }
    }

    let mut combos: Vec<(f64, Vec<ParsedMod>)> = vec![(1.0, base_frac_mods)];
    for (ti, (t_side, t_fam, t_max_tier)) in cfg.ordered_targets.iter().enumerate() {
        if matches!(cfg.start_fractured, FRAC_HIT | FRAC_BREACH_ONLY) && ti == 0 {
            continue;
        }
        let subladders = resolve_archetype_target_subladders(slot_db, t_side, t_fam, *t_max_tier, ilvl);
        if subladders.is_empty() {
            return None;
        }
        if subladders.len() == 1 {
            let (_w, tm) = &subladders[0];
            for (_, mods) in &mut combos {
                mods.push(tm.clone());
            }
        } else {
            let max_branch = (MAX_TARGET_SUBLADDER_COMBOS / combos.len().max(1))
                .clamp(1, subladders.len());
            let mut next_combos = Vec::with_capacity(combos.len() * max_branch);
            for (cw, cmods) in combos {
                for (sw, sm) in subladders.iter().take(max_branch) {
                    let mut nm = cmods.clone();
                    nm.push(sm.clone());
                    next_combos.push((cw * *sw, nm));
                }
            }
            combos = next_combos;
        }
    }

    let mut weight_sum = 0.0_f64;
    let mut weighted_price = 0.0_f64;
    for (w, mods) in combos {
        let eff_w = if w.is_finite() && w > 0.0 { w } else { 1.0 };
        let (p_div, _, _, _) = price_synthesized_terminal_mods(ctx, &term_template, mods);
        weight_sum += eff_w;
        weighted_price += eff_w * p_div;
    }
    (weight_sum > 1e-12).then_some(weighted_price / weight_sum)
}

use super::mdp_grounding::ground_sub_top_base_target_div;
#[cfg(test)]
use super::mdp_grounding::empirical_same_base_comp_ceiling_div;

/// Calibrate `(p_eff, hit_val, miss_val)` for a stochastic MDP move so that:
/// 1. `hit_val <= effective_target_div` (never invents fantasy values above the terminal target),
/// 2. `p_eff * hit_val + (1.0 - p_eff) * miss_val == mdp_gross_ev` (exact Bellman EV conservation).
fn calibrate_mdp_stochastic_outcomes(
    mdp_gross_ev: f64,
    effective_target_div: f64,
    raw_p_hit: f64,
    raw_miss_val: f64,
) -> (f64, f64, f64) {
    let p_hit = raw_p_hit.clamp(0.05, 0.95);
    let target_cap = round_4dp(effective_target_div.max(0.0));
    let miss_val = round_4dp(raw_miss_val.max(0.0).min(target_cap));
    let eff_gross = mdp_gross_ev.min(target_cap).max(miss_val);
    let raw_hit_val = (eff_gross - (1.0 - p_hit) * miss_val) / p_hit;
    if raw_hit_val <= target_cap + 1e-6 {
        (p_hit, round_4dp(raw_hit_val.clamp(miss_val, target_cap)), miss_val)
    } else {
        let hit_val = target_cap;
        let denom = (hit_val - miss_val).max(1e-9);
        let p_eff = ((eff_gross - miss_val) / denom).clamp(p_hit, 0.99);
        let adj_miss = if p_eff >= 0.99 - 1e-9 {
            let rem = ((eff_gross - p_eff * hit_val) / (1.0 - p_eff)).clamp(miss_val, hit_val);
            round_4dp(rem)
        } else {
            miss_val
        };
        (p_eff, hit_val, adj_miss)
    }
}

/// True ONLY for genuinely zero-risk deterministic/open-slot MDP actions (never removes or
/// overwrites existing modifiers). Destructive or stochastic actions (`Chaos`, `Annul`, `Restart` /
/// `3-to-1 Reforge`, Rare `Essence`/`Alloy`, `Fracturing Orb`, Magic `Alchemy`, full-side
/// `Necromancy`) return `false` so `eval.rs` enforces the `0.10 * downside` safety hurdle.
fn mdp_action_is_zero_risk(
    action: &str,
    cur_state: &MdpState,
    max_ps: (u8, u8),
    targets: &[(String, String, u8)],
) -> bool {
    let low = action.to_ascii_lowercase();
    if low.starts_with("restart")
        || low.contains("reforge")
        || low.contains("chaos")
        || low.contains("annul")
        || low.contains("whittl")
        || low.contains("erasure")
        || low.contains("fractur")
        || low.contains("alloy")
        || low.contains("scrub")
        || low.contains("(replace)")
    {
        return false;
    }
    if low.contains("essence") {
        // Greater Essence on a Magic item upgrades Magic -> Rare without removing existing mods.
        return cur_state.rarity == RARITY_MAGIC && low.contains("greater essence");
    }
    if low.contains("alchemy") {
        // Alchemy on Normal adds 4 mods to a blank base; on Magic it wipes existing mods.
        return cur_state.rarity == RARITY_NORMAL;
    }
    if low.contains("necromancy")
        || low.contains("rib")
        || low.contains("collarbone")
        || low.contains("jawbone")
        || low.contains("cranium")
    {
        let (max_p, max_s) = max_ps;
        let mut cur_p = cur_state.junk_p;
        let mut cur_s = cur_state.junk_s;
        for (ti, (side, _, _)) in targets.iter().enumerate() {
            if (cur_state.hit_mask & (1u8 << ti)) != 0 {
                if side.eq_ignore_ascii_case("prefix") {
                    cur_p = cur_p.saturating_add(1);
                } else {
                    cur_s = cur_s.saturating_add(1);
                }
            }
        }
        if low.contains("sinistral") {
            return cur_p < max_p;
        }
        if low.contains("dextral") {
            return cur_s < max_s;
        }
        return cur_p < max_p && cur_s < max_s;
    }
    low.contains("transmut")
        || low.contains("augment")
        || low.contains("regal")
        || low.contains("exalt")
        || low.starts_with("sell")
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

/// Derive a clean human-readable modifier label strictly from resolved `poe2db_1_0.json` mod text
/// (zero hardcoded mod lists), falling back to a structural PascalCase split on internal family IDs.
fn compact_resolved_mod_label(mod_text: &str, crafted_essence_name: Option<&str>) -> String {
    if let Some(ess_name) = crafted_essence_name {
        let trimmed = ess_name.trim();
        if !trimmed.is_empty() {
            for pfx in [
                "Perfect Essence of the ",
                "Greater Essence of the ",
                "Essence of the ",
                "Perfect Essence of ",
                "Greater Essence of ",
                "Essence of ",
            ] {
                if let Some(rest) = trimmed.strip_prefix(pfx) {
                    let short = rest.trim();
                    if !short.is_empty() {
                        return short.to_string();
                    }
                }
            }
            return trimmed.to_string();
        }
    }

    let first_line = mod_text.lines().next().unwrap_or(mod_text).trim();
    let stripped = crate::craft_advisor::synth::strip_inline_roll_ranges(first_line);
    let starts_with_num = stripped
        .trim_start()
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || c == '#');

    let mut had_pct = false;
    let mut had_plus = false;
    let mut cleaned = String::with_capacity(stripped.len());
    let chars: Vec<char> = stripped.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '+'
            && i + 1 < chars.len()
            && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '#')
        {
            had_plus = true;
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '#' {
            while i < chars.len()
                && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | '-' | '#' | '–'))
            {
                i += 1;
            }
            if i < chars.len() && chars[i] == '%' {
                had_pct = true;
                i += 1;
            }
            continue;
        }
        cleaned.push(c);
        i += 1;
    }

    let mut s = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    for pat in [
        "to maximum ",
        "to Maximum ",
        "to Level of all ",
        "increased ",
        "Increased ",
        "additional ",
        "Additional ",
        "Adds to ",
        "Adds ",
        "to ",
    ] {
        if let Some(rest) = s.strip_prefix(pat) {
            s = rest.trim().to_string();
        }
    }
    s = s
        .replace(" of Items found", "")
        .replace(" of items found", "")
        .replace(" have increased ", " ")
        .replace(" have to ", " ")
        .replace(" increased ", " ")
        .replace(" to maximum ", " Max ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    if s.is_empty() {
        return first_line.to_string();
    }
    if had_pct && starts_with_num && !s.contains('%') && !s.to_ascii_lowercase().contains("resistance") {
        format!("% {s}")
    } else if had_plus && !had_pct && !s.starts_with('+') {
        if s.to_ascii_lowercase().ends_with("skills") {
            format!("+{s}")
        } else {
            format!("Flat {s}")
        }
    } else {
        s
    }
}

fn humanize_pascal_family(family: &str) -> String {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in trimmed.chars() {
        if ch == '_' || ch == '-' {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if ch.is_ascii_uppercase() && !cur.is_empty() {
            let prev_upper = cur.chars().last().is_some_and(|p| p.is_ascii_uppercase());
            if !prev_upper {
                words.push(std::mem::take(&mut cur));
            }
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut slice = words.as_slice();
    while let Some(first) = slice.first() {
        if matches!(
            first.to_ascii_lowercase().as_str(),
            "local" | "base" | "additional"
        ) {
            slice = &slice[1..];
        } else {
            break;
        }
    }
    if slice.is_empty() {
        return words.join(" ");
    }
    if slice[0].eq_ignore_ascii_case("increased") && slice.len() > 1 {
        format!("% {}", slice[1..].join(" "))
    } else {
        slice.join(" ")
    }
}

fn compact_multi_subladder_label(labels: &[String]) -> String {
    let mut uniq: Vec<&str> = Vec::with_capacity(labels.len());
    for l in labels {
        let t = l.trim();
        if !t.is_empty() && !uniq.iter().any(|&u| u.eq_ignore_ascii_case(t)) {
            uniq.push(t);
        }
    }
    if uniq.is_empty() {
        return String::new();
    }
    if uniq.len() == 1 {
        return uniq[0].to_string();
    }
    if uniq
        .iter()
        .all(|u| u.starts_with('+') && u.ends_with(" Skills"))
    {
        let inners: Vec<&str> = uniq
            .iter()
            .filter_map(|u| u.strip_prefix('+').and_then(|s| s.strip_suffix(" Skills")))
            .collect();
        if inners.len() == uniq.len() {
            return if inners.len() <= 3 {
                format!("+{} Skills", inners.join("/"))
            } else {
                format!("+{}… Skills", inners[..3].join("/"))
            };
        }
    }
    if uniq.len() <= 2 {
        uniq.join("/")
    } else {
        format!("{}…", uniq[..2].join("/"))
    }
}

fn human_label_for_archetype_target(
    slot_db: &SlotModDb,
    side: &str,
    family: &str,
    max_tier: u8,
    ilvl: u8,
) -> String {
    let mut resolved = resolve_archetype_target_subladders(slot_db, side, family, max_tier, ilvl);
    if resolved.is_empty() && max_tier > 0 {
        resolved = resolve_archetype_target_subladders(slot_db, side, family, 0, ilvl);
    }
    if !resolved.is_empty() {
        let labels: Vec<String> = resolved
            .iter()
            .map(|(_, m)| {
                let ess_name = (m.crafted && !m.name.trim().is_empty()).then_some(m.name.as_str());
                compact_resolved_mod_label(&m.text, ess_name)
            })
            .filter(|l| !l.is_empty())
            .collect();
        let combined = compact_multi_subladder_label(&labels);
        if !combined.is_empty() {
            return combined;
        }
    }
    humanize_pascal_family(family)
}

fn build_mdp_spec(
    slot_key: &str,
    ilvl: u8,
    max_p_override: u8,
    max_s_override: u8,
    effective_target_div: f64,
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
        start_crafted_used: cfg.start_crafted_used,
        targets,
        recovery: RecoveryConfig {
            base_cost_div: cfg.base_cost_div.max(0.05),
            recycle_3_to_1: cfg.recycle_3_to_1,
            corrupted: false,
            reforge_fee_div: 0.0,
            bailout_value_div: 0.0,
            partial_hit_resale_div: Default::default(),
        },
        market_price_div: Some(effective_target_div),
        allow_catalysts: true,
        allow_desecrate: true,
        allow_lord_omens: true,
        allow_annul: true,
        allow_chaos: true,
        allow_omen_of_light: true,
        allow_essences: cfg.allow_essences,
        allow_fracture: false,
        side_split: false,
        rollouts: 0,
        seed: 42,
        max_states: Some(12_000),
        max_p_override,
        max_s_override,
    })
}

#[allow(clippy::too_many_arguments)]
fn solve_or_get_cached(
    slot_key: &str,
    ilvl: u8,
    max_ps: (u8, u8),
    max_p_override: u8,
    max_s_override: u8,
    arch: &LearnedCraftArchetype,
    effective_target_div: f64,
    cfg: &MdpStartConfig,
    extra_seed: Option<MdpState>,
    pdb: &Poe2Db,
    slot_db: &SlotModDb,
    prices: &SolverPrices,
) -> Option<CachedMdpSolution> {
    let key = compute_mdp_cache_key(
        slot_key,
        ilvl,
        max_ps,
        arch,
        effective_target_div,
        cfg,
        extra_seed,
        slot_db,
        prices,
    );
    let cache = MDP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&key)
    {
        return Some(hit.clone());
    }

    let spec = build_mdp_spec(
        slot_key,
        ilvl,
        max_p_override,
        max_s_override,
        effective_target_div,
        cfg,
    )?;
    let (sol, full_policy) =
        solve_mdp_with_full_policy_and_seed(pdb, &spec, prices, extra_seed).ok()?;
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

/// Emit the exact Bellman MDP optimal action for an uncorrupted, non-veiled Normal / Magic / Rare
/// item (including mid-craft `{ Crafted }`, `1-Fractured` Magic/Rare, and same-side `2-Fractured`
/// Rare bases) matching a slot's learned profitable [`LearnedCraftArchetype`].
pub(super) fn optimal_mdp_move(ctx: &MoveContext) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    if parsed.corrupted
        || parsed.rarity.eq_ignore_ascii_case("Unique")
        || ctx.has_veiled
        || ctx.pdb.is_empty()
    {
        return None;
    }

    let frac_count = parsed.mods.iter().filter(|m| m.fractured).count();
    if frac_count > 2 || (parsed.fractured_item && frac_count == 0) {
        return None;
    }

    let crafted_cap = usize::from(ctx.state.eff_crafted_mod_cap(&ctx.meta));
    let max_ps = ctx.meta.max_ps();
    let max_p_override = ctx.meta.max_p_override;
    let max_s_override = ctx.meta.max_s_override;
    let slot_model = ctx.model.slots.get(&parsed.slot_key)?;
    if slot_model.archetypes.is_empty() {
        return None;
    }
    let slot_db = ctx.pdb.slot_db(&parsed.slot_key)?;

    // Ground the uncorrupted Normal crafting base cost for THIS EXACT `(base_type, ilvl, sockets)`
    // from `normal_base_prices.json` when available (preventing a slot archetype learned on a
    // cheaper 1S base or a pricier top-tier base from distorting Transmute/Augment/Restart math).
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let grounded_normal_base_div: Option<f64> = ctx
        .normal_bases
        .lookup(
            &parsed.base_type,
            &parsed.slot_key,
            parsed.ilvl,
            parsed.sockets,
            parsed.quality,
            now_s,
        )
        .map(|hit| hit.fair_div)
        .filter(|v| v.is_finite() && *v > 0.0);

    let mut best_choice: Option<(f64, CandidateMove)> = None;
    let mut seen_target_sigs: std::collections::HashSet<Vec<(String, String, u8)>> =
        std::collections::HashSet::new();

    let norm_max_sock = normal_max_sockets(&parsed.slot_key);
    let item_is_exc_sockets = norm_max_sock > 0 && parsed.sockets > norm_max_sock;
    let base_db = base_items_db();
    let base_tier_ratio = base_db
        .base_tier_ratio_by_name(&parsed.base_type)
        .or_else(|| poe2_craft_solver::base_items::base_tier_ratio_for_meta(&ctx.meta));
    let is_sub_top_base = base_tier_ratio.is_some_and(|r| r < TOP_TIER_BASE_RATIO);
    let top_base_name: Option<&str> = if is_sub_top_base {
        base_db
            .top_base_for_name(&parsed.base_type)
            .map(|s| s.name.as_str())
            .filter(|nm| !nm.eq_ignore_ascii_case(poe2_craft_solver::strip_base_prefixes(&parsed.base_type).trim()))
    } else {
        None
    };
    const MIN_MDP_ARCHETYPE_SUPPORT: usize = 10;

    for arch in &slot_model.archetypes {
        let effective_base_cost_div = grounded_normal_base_div
            .unwrap_or(arch.base_cost_div)
            .max(0.05);
        let requires_horror_2s = arch
            .target_families
            .iter()
            .any(|(_, fam, _)| fam.eq_ignore_ascii_case("SoulCore"));
        if arch.support < MIN_MDP_ARCHETYPE_SUPPORT
            || parsed.sockets < arch.min_sockets
            || (requires_horror_2s && parsed.sockets < 2)
            || arch.target_families.len() < 2
            || arch.target_families.len() > 3
            || !arch.market_price_div.is_finite()
            || !arch.base_cost_div.is_finite()
            || arch.market_price_div <= effective_base_cost_div * 2.0
        {
            continue;
        }
        // Order-insensitive deduplication across socket buckets so duplicate archetypes in
        // existing `local_factor_model.json` files (e.g. `min_sockets=2` and `min_sockets=0`
        // with the exact same 3 targets in different order) do not solve the same MDP twice.
        let mut target_sig: Vec<(String, String, u8)> = arch
            .target_families
            .iter()
            .map(|(s, f, mt)| (s.to_ascii_lowercase(), f.to_ascii_lowercase(), *mt))
            .collect();
        target_sig.sort();
        if !seen_target_sigs.insert(target_sig) {
            continue;
        }

        let Some(mapped) = map_parsed_to_mdp_state_and_config(
            parsed,
            max_ps,
            arch,
            ctx.pdb,
            slot_db,
            frac_count,
            crafted_cap,
        ) else {
            continue;
        };
        let cur_state = mapped.cur_state;
        let mut start_cfg = mapped.cfg;
        let goal_mask = (1u8 << start_cfg.ordered_targets.len()) - 1;
        if cur_state.hit_mask == goal_mask {
            // Item already satisfies every target of this archetype — let normal advisor handle finishing/selling.
            continue;
        }

        // Ground `V_target` on THIS EXACT item's base_type, ilvl, sockets, implicits, and
        // fractured mod(s) by synthesizing the archetype's rollable target mods + Q20/Greater Iron
        // Runes projection and pricing through `LocalFactorModel` (`predict_item_local_fast_with_bracket`).
        // Eliminates fantasy 45d/20d MDP targets on 0S/1S junk bases, low-tier bases, or 2-mod
        // rings before solving the Bellman MDP!
        let Some(synth_target) = synthesize_and_price_archetype_target(
            ctx,
            &start_cfg,
            slot_db,
            &mapped.frac_indices,
        ) else {
            continue;
        };
        let synth_target_div = synth_target.price_div;
        let synth_target_conf = synth_target.confidence;
        let mut effective_target_div = if synth_target_div.is_finite() && synth_target_div > 0.0 {
            round_4dp(synth_target_div.min(arch.market_price_div))
        } else {
            arch.market_price_div
        };
        // Sub-top defence/weapon base grounding (zero hardcoded base names):
        // 1. Scale `arch.market_price_div` by `LocalFactorModel`'s relative prediction on THIS
        //    actual base vs the slot's top-tier base (`base_items_1_0.json`).
        // 2. Enforce socket-compatible AND chase-mod-unconfounded same-base clearing-price ceiling
        //    directly from `slot_model.comp_prototypes` (excluding `+1S` Exceptional comps on
        //    non-exceptional items and excluding comps with `extra_pos_log_lift >= 0.65` outside
        //    this archetype's target affixes).
        if is_sub_top_base
            && let Some(top_nm) = top_base_name
            && synth_target_div.is_finite()
            && synth_target_div > 0.0
            && let Some(top_div) = synthesize_and_price_on_override_base(
                ctx,
                &start_cfg,
                slot_db,
                &mapped.frac_indices,
                top_nm,
            )
            && top_div.is_finite()
            && top_div > synth_target_div
        {
            let rel_scale = (synth_target_div / top_div).clamp(0.05, 1.0);
            effective_target_div =
                round_4dp(effective_target_div.min(arch.market_price_div * rel_scale));
        }
        let base_floor = effective_base_cost_div.max(ctx.root_div);
        let Some(grounded_target) = ground_sub_top_base_target_div(
            slot_model, &parsed.base_type, item_is_exc_sockets,
            &synth_target.target_affix_keys_lower, ctx.prices.effective_epd(),
            (is_sub_top_base, effective_target_div, base_floor),
        ) else {
            continue;
        };
        effective_target_div = grounded_target;
        if synth_target.pure_ceiling_only && effective_target_div > base_floor * 10.0 {
            continue;
        }
        if !effective_target_div.is_finite()
            || effective_target_div <= effective_base_cost_div * 2.0
            || effective_target_div <= ctx.root_div + 0.05
        {
            continue;
        }
        if frac_count == 0 {
            start_cfg.base_cost_div = effective_base_cost_div;
        } else {
            start_cfg.base_cost_div = (effective_target_div * 100.0).max(10_000.0);
        }

        // Protect genuine high-value off-meta Rares (`0` archetype hits, worth well above base
        // floor & >= 15% of finished archetype value) from being treated as bricked craft bases.
        let total_archetype_hits =
            (cur_state.hit_mask.count_ones() as usize) + mapped.matched_frac_hits;
        let offmeta_rare_cap = (effective_base_cost_div * 2.0)
            .max(effective_target_div * 0.15)
            .max(2.0);
        if cur_state.rarity == RARITY_RARE
            && total_archetype_hits == 0
            && ctx.root_div > offmeta_rare_cap
        {
            continue;
        }

        let initial_seed = mapped.needs_seed.then_some(cur_state);
        let Some(mut cached) = solve_or_get_cached(
            &parsed.slot_key,
            parsed.ilvl,
            max_ps,
            max_p_override,
            max_s_override,
            arch,
            effective_target_div,
            &start_cfg,
            initial_seed,
            ctx.pdb,
            slot_db,
            ctx.prices,
        ) else {
            continue;
        };

        if !cached.full_policy.contains_key(&cur_state) && initial_seed.is_none() {
            if let Some(seeded) = solve_or_get_cached(
                &parsed.slot_key,
                parsed.ilvl,
                max_ps,
                max_p_override,
                max_s_override,
                arch,
                effective_target_div,
                &start_cfg,
                Some(cur_state),
                ctx.pdb,
                slot_db,
                ctx.prices,
            ) {
                cached = seeded;
            } else {
                continue;
            }
        }

        let Some(row) = cached.full_policy.get(&cur_state) else {
            continue;
        };

        let is_restart = row.action.starts_with("Restart");
        // Never emit a Restart / 3-to-1 Reforge move on a fractured item!
        if is_restart && frac_count >= 1 {
            continue;
        }

        // Only activate when the solved exact Bellman MDP is genuinely profitable (< 85% of grounded target).
        if frac_count == 0 && (total_archetype_hits == 0 || is_restart) {
            if !cached.expected_cost_div.is_finite()
                || cached.expected_cost_div >= effective_target_div * 0.85
            {
                continue;
            }
        } else if !row.expected_remaining_div.is_finite()
            || row.expected_remaining_div >= effective_target_div * 0.85
        {
            continue;
        }

        // Never recommend 3-to-1 reforging an item whose current market value clearly exceeds
        // brick/base salvage territory.
        if is_restart && ctx.root_div > offmeta_rare_cap {
            continue;
        }

        let target_labels: Vec<String> = arch
            .target_families
            .iter()
            .map(|(side, fam, mt)| {
                human_label_for_archetype_target(slot_db, side, fam, *mt, parsed.ilvl.max(1))
            })
            .collect();
        let target_summary = target_labels.join(" + ");
        let target_detail = arch
            .target_families
            .iter()
            .zip(target_labels.iter())
            .map(|((_, _, mt), lbl)| {
                if *mt > 0 {
                    format!("{lbl} (T{mt})")
                } else {
                    lbl.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" + ");

        let learned_target_step = if frac_count == 0 {
            format!(
                "Learned target ({}+S): {target_detail} (~{:.1}d grounded vs {:.1}d exact MDP cost, n={})",
                arch.min_sockets, effective_target_div, cached.expected_cost_div, arch.support
            )
        } else {
            format!(
                "Learned target ({}+S, fractured): {target_detail} (~{:.1}d grounded vs {:.1}d exact MDP rem., n={})",
                arch.min_sockets, effective_target_div, row.expected_remaining_div, arch.support
            )
        };

        let (mdp_net_wealth, step_cost_div, is_zero_risk, move_id, short_name, action_label, target_slot, outcomes, mut plan_steps) =
            if is_restart {
                // PoE2 1.0 Economic Law (Opportunity Cost of 3-to-1 Reforge):
                // Recycling 1 brick via the Reforging Bench (3 bricks of the same base & rarity ->
                // 1 fresh item of that SAME rarity, never Rare -> Normal) ONLY recovers its 1/3
                // base-salvage share (`fresh_base_value_div / 3.0`), NEVER the multi-step crafting
                // profit (`V_target - V*(fresh_base)`) which can be earned directly by buying a
                // fresh base on Trade2 without sacrificing 3 bricks.
                let fresh_base_value_div = round_4dp(effective_base_cost_div.max(0.0));
                let salvage_div = round_4dp(poe2_craft_sim::recycle_3_to_1_salvage_value(
                    fresh_base_value_div,
                    true,
                    parsed.corrupted,
                    0.0,
                ));
                if salvage_div <= ctx.root_div + 0.05 {
                    continue;
                }
                let rarity_name = parsed.rarity.as_str();
                let outcome_label = format!(
                    "3-to-1 Reforge salvage (1/3 of ~{fresh_base_value_div:.2}d fresh {rarity_name} base = {salvage_div:.2}d)"
                );
                let first_step = format!(
                    "Recycle brick via 3-to-1 Reforging Bench (3 {rarity_name}s -> 1 fresh {rarity_name}; 1/3 base salvage = {salvage_div:.2}d vs ~{fresh_base_value_div:.2}d fresh base)"
                );
                let outcomes = vec![CandidateOutcome {
                    label: outcome_label,
                    prob: 1.0,
                    is_hit: true,
                    synthesized_text: None,
                    extra_cost_div: 0.0,
                    fixed_value_div: Some(salvage_div),
                    algebra: None,
                }];
                (
                    salvage_div,
                    0.0,
                    false,
                    "mdp_restart_3to1".to_string(),
                    "3-to-1 Reforge".to_string(),
                    format!("3-to-1 Reforge Bench (1/3 {rarity_name} Base Salvage)"),
                    "3:1".to_string(),
                    outcomes,
                    vec![first_step, learned_target_step],
                )
            } else {
                let step_cost_div = round_4dp(row.step_cost_div.max(0.0));
                let mdp_net_wealth = (effective_target_div - row.expected_remaining_div).max(0.0);
                if mdp_net_wealth <= ctx.root_div + 0.05 {
                    continue;
                }
                // `eval.rs` computes `ev_div = gross_ev - cost_div`, so setting expected gross outcome
                // equal to `mdp_net_wealth + step_cost_div` preserves exact Bellman `ev_div = V_target - V*(s)`!
                let mdp_gross_ev = round_4dp(mdp_net_wealth + step_cost_div);
                let is_zero_risk = mdp_action_is_zero_risk(
                    &row.action,
                    &cur_state,
                    max_ps,
                    &start_cfg.ordered_targets,
                );
                let outcome_label = format!(
                    "{} (step {step_cost_div:.2}d; ~{:.1}d exp. rem -> {:.1}d target)",
                    row.action, row.expected_remaining_div, effective_target_div
                );
                let first_step = format!(
                    "Apply {} (~{step_cost_div:.2}d; expected remaining to finish {:.2}d)",
                    row.action, row.expected_remaining_div
                );
                // Preserve exact Bellman `ev_div = effective_target_div - expected_remaining_div` while
                // exposing honest downside on destructive/stochastic moves so `eval.rs`'s `0.10 * downside`
                // safety hurdle engages cleanly.
                let outcomes = if is_zero_risk || row.p_progress >= 0.999 {
                    vec![CandidateOutcome {
                        label: outcome_label,
                        prob: 1.0,
                        is_hit: true,
                        synthesized_text: None,
                        extra_cost_div: 0.0,
                        fixed_value_div: Some(mdp_gross_ev),
                        algebra: None,
                    }]
                } else {
                    // PoE2 1.0 3-to-1 Reforging Bench salvage floor for a bricked Rare item
                    // (`recycle_3_to_1_salvage_value`, 1/3 of base floor capped at current value;
                    // zero arbitrary 0.50 heuristics).
                    let salvage_floor = poe2_craft_sim::recycle_3_to_1_salvage_value(
                        effective_base_cost_div.min(ctx.root_div).max(0.0),
                        true,
                        parsed.corrupted,
                        0.0,
                    );
                    let raw_miss_val = salvage_floor.min(ctx.root_div).max(0.0);
                    let (p_eff, hit_val, miss_val) = calibrate_mdp_stochastic_outcomes(
                        mdp_gross_ev,
                        effective_target_div,
                        row.p_progress,
                        raw_miss_val,
                    );
                    let p_miss = 1.0 - p_eff;
                    vec![
                        CandidateOutcome {
                            label: outcome_label,
                            prob: p_eff,
                            is_hit: true,
                            synthesized_text: None,
                            extra_cost_div: 0.0,
                            fixed_value_div: Some(hit_val),
                            algebra: None,
                        },
                        CandidateOutcome {
                            label: "Miss / lose existing mod value".to_string(),
                            prob: p_miss,
                            is_hit: false,
                            synthesized_text: None,
                            extra_cost_div: 0.0,
                            fixed_value_div: Some(miss_val),
                            algebra: None,
                        },
                    ]
                };
                (
                    mdp_net_wealth,
                    step_cost_div,
                    is_zero_risk,
                    format!("mdp_{}", action_slug(&row.action)),
                    row.action.clone(),
                    format!("{} (Exact Bellman MDP)", row.action),
                    "MDP".to_string(),
                    outcomes,
                    vec![first_step, learned_target_step],
                )
            };

        if !row.estimates.is_empty() {
            plan_steps.push(format!("MDP assumptions: {}", row.estimates.join(", ")));
        }

        let total_expected_cost_div = if is_restart {
            Some(0.0)
        } else {
            Some(round_4dp(row.expected_remaining_div.max(step_cost_div)))
        };
        let outcome_confidence = if is_restart {
            None
        } else {
            Some(synth_target_conf)
        };

        let cand = CandidateMove {
            move_id,
            short_name,
            action_label,
            badge: "MDP".to_string(),
            target_slot,
            target_mod: target_summary,
            cost_div: step_cost_div,
            total_expected_cost_div,
            outcome_confidence,
            is_zero_risk,
            outcomes,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k24a_mdp_target_labels_are_human_readable_and_free_of_raw_pascal_families() {
        assert_eq!(
            compact_resolved_mod_label("110% increased Energy Shield", None),
            "% Energy Shield"
        );
        assert_eq!(
            compact_resolved_mod_label("+85 to maximum Energy Shield", None),
            "Flat Energy Shield"
        );
        assert_eq!(
            compact_resolved_mod_label("100% increased effect of Socketed Items", Some("Essence of Horror")),
            "Horror"
        );
        assert_eq!(
            compact_resolved_mod_label("+95 to maximum Life", None),
            "Flat Life"
        );
        assert_eq!(
            compact_resolved_mod_label("18% increased Rarity of Items found", None),
            "% Rarity"
        );
        assert_eq!(
            compact_resolved_mod_label("+3 to Level of all Minion Skills", None),
            "+Minion Skills"
        );
        assert_eq!(
            humanize_pascal_family("LocalIncreasedEnergyShield"),
            "% Energy Shield"
        );
        assert_eq!(humanize_pascal_family("LocalEnergyShield"), "Energy Shield");
        assert_eq!(humanize_pascal_family("SoulCore"), "Soul Core");
    }

    #[test]
    fn k85_project_terminal_spirit_header_strips_hybrid_spirit_mana_and_runes() {
        // Regression for `Rift Chant` (Rattling Sceptre, Spirit: 131, hybrid Diplomat's
        // `31(31-34)% increased Spirit\n+39(38-41) to maximum Mana`): previously
        // `project_terminal_spirit_header` failed to split multi-line hybrid mods, inflating
        // base Spirit to 131 -> projected Spirit 157 (or 186 on 55% Spirit) and causing
        // 2-mod Ally Crit MDP targets with zero Spirit mods to price at 29d-49d instead of 12c!
        let rift_chant_txt = "\
Item Class: Sceptres
Rarity: Rare
Rift Chant
Rattling Sceptre
--------
Spirit: 131 (augmented)
--------
Item Level: 82
--------
31(31-34)% increased Spirit
+39(38-41) to maximum Mana
Allies in your Presence deal 1 to 27(23-27) added Attack Lightning Damage";

        let parsed = ParsedItem {
            slot_key: "Sceptre".to_string(),
            base_type: "Rattling Sceptre".to_string(),
            rarity: "Rare".to_string(),
            ilvl: 82,
            quality: 0,
            mods: vec![ParsedMod {
                side: "prefix".to_string(),
                text: "31(31-34)% increased Spirit\n+39(38-41) to maximum Mana".to_string(),
                family: "LocalIncreasedSpiritAndMana".to_string(),
                tier: 2,
                ilvl: 58,
                ..Default::default()
            }],
            ..Default::default()
        };

        // 2-mod Ally Crit terminal target carries NO Spirit mod -> must project Q20 base Spirit = 120!
        let crit_targets = vec![
            ParsedMod {
                side: "suffix".to_string(),
                text: "Allies in your Presence have 32% increased Critical Hit Chance".to_string(),
                family: "CriticalStrikeChanceIncrease".to_string(),
                tier: 2,
                ..Default::default()
            },
            ParsedMod {
                side: "suffix".to_string(),
                text: "Allies in your Presence have 32% increased Critical Damage Bonus".to_string(),
                family: "CriticalStrikeMultiplier".to_string(),
                tier: 2,
                ..Default::default()
            },
        ];
        assert_eq!(
            project_terminal_spirit_header(rift_chant_txt, &parsed, &crit_targets),
            Some(120)
        );

        // When a rune also adds 10% increased Spirit (`obs_spirit = 141`), stripping both hybrid
        // mod + rune must still recover base Spirit 100 -> Q20 projected Spirit 120.
        let mut with_rune = parsed.clone();
        with_rune
            .runes
            .push("10% increased Spirit (rune)".to_string());
        let with_rune_txt = rift_chant_txt.replace("Spirit: 131", "Spirit: 141");
        assert_eq!(
            project_terminal_spirit_header(&with_rune_txt, &with_rune, &crit_targets),
            Some(120)
        );

        // When `term_mods` DOES target a hybrid Spirit+Mana mod (poe2db concatenated format),
        // it must project `(100 * 1.36 * 1.20) = 163`.
        let hybrid_target = vec![ParsedMod {
            side: "prefix".to_string(),
            text: "36% increased Spirit+43 to maximum Mana".to_string(),
            family: "LocalIncreasedSpiritAndMana".to_string(),
            tier: 1,
            ..Default::default()
        }];
        assert_eq!(
            project_terminal_spirit_header(rift_chant_txt, &parsed, &hybrid_target),
            Some(163)
        );
    }

    #[test]
    fn mdp_multi_subladder_target_uses_weight_averaged_value_not_cherry_picked_max() {
        use crate::local_model::{
            DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel,
            ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel,
        };
        use crate::v3_pricer::V3PriceVerdict;
        use poe2_craft_solver::parse_poe2_item;

        let raw_db = r#"{
            "Amulet": {
                "prefix": [
                    {
                        "family": "IncreasedLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 75, "weight": 600, "str": "+(100—119) to maximum Life", "name": "Athlete's"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "IncreaseSocketedGemLevel",
                        "tags": ["caster", "gem"],
                        "tiers": [
                            {"ilvl": 75, "weight": 100, "str": "+3 to Level of all Minion Skills", "name": "of the Overseer"},
                            {"ilvl": 75, "weight": 100, "str": "+3 to Level of all Spell Skills", "name": "of the Sorcerer"},
                            {"ilvl": 75, "weight": 100, "str": "+3 to Level of all Melee Skills", "name": "of Battle"},
                            {"ilvl": 75, "weight": 100, "str": "+3 to Level of all Projectile Skills", "name": "of the Sharpshooter"}
                        ]
                    }
                ]
            }
        }"#;
        let pdb = Poe2Db::load_from_str(raw_db).expect("load amulet db");
        let slot_db = pdb.slot_db("Amulet").expect("Amulet slot_db");

        // Build a LocalFactorModel where +3 Minion is a 10x jackpot (20d), +3 Spell is 2x (4d),
        // and +3 Melee / +3 Projectile are 1x (2d each) on a 2d base (ex_per_div = 100, base_ex = 200).
        let now_s = 1_800_000_000u64;
        let mk_curve = |mult: f64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll: 3.0,
                log_mult: mult.ln(),
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 20,
            last_seen_epoch_s: now_s,
        };
        let mut slot_model = SlotFactorModel::default();
        slot_model.eval_count = 30;
        slot_model.rolling_abs_log_err = 0.20;
        slot_model.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 200.0,
                weight: 50.0,
                samples: 50,
                last_seen_epoch_s: now_s,
            },
        );
        slot_model
            .mods
            .insert("+# to Level of all Minion Skills".to_string(), mk_curve(10.0));
        slot_model
            .mods
            .insert("+# to Level of all Spell Skills".to_string(), mk_curve(2.0));
        slot_model
            .mods
            .insert("+# to Level of all Melee Skills".to_string(), mk_curve(1.0));
        slot_model.mods.insert(
            "+# to Level of all Projectile Skills".to_string(),
            mk_curve(1.0),
        );
        slot_model
            .mods
            .insert("+# to maximum Life".to_string(), ModFactorCurve {
                knots: vec![ModRollKnot {
                    roll: 110.0,
                    log_mult: 0.0,
                    weight: 20.0,
                    samples: 20,
                    last_seen_epoch_s: now_s,
                }],
                total_samples: 20,
                last_seen_epoch_s: now_s,
            });

        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.slots.insert("Amulet".to_string(), slot_model);
        let overrides = ModelOverridesFile::default();

        let amu_txt = "\
Item Class: Amulets
Rarity: Normal
Solar Amulet
--------
Item Level: 82";
        let parsed = parse_poe2_item(amu_txt, &pdb).expect("parse solar amulet");
        let prices = SolverPrices::empty(20.0, 100.0);
        let pricing = V3PriceVerdict {
            fair_div: 0.05,
            ..V3PriceVerdict::default()
        };
        let ctx = MoveContext::new(&parsed, amu_txt, &pdb, &prices, &pricing, &model, &overrides);

        let cfg = MdpStartConfig {
            ordered_targets: vec![
                ("prefix".to_string(), "IncreasedLife".to_string(), 1),
                ("suffix".to_string(), "IncreaseSocketedGemLevel".to_string(), 1),
            ],
            start_rarity: StartRarity::Normal,
            start_hits: Vec::new(),
            start_junk_p: 0,
            start_junk_s: 0,
            start_fractured: FRAC_NONE,
            start_crafted_used: false,
            allow_essences: true,
            recycle_3_to_1: false,
            base_cost_div: 0.05,
        };

        let synth = synthesize_and_price_archetype_target(&ctx, &cfg, slot_db, &[])
            .expect("synthesize multi-subladder amulet");
        let avg_price = synth.price_div;

        // Exact equal-weight average across the 4 subladders: (20 + 4 + 2 + 2) / 4 = 7.0d
        // (NOT cherry-picked jackpot 20.0d!).
        assert!(
            (avg_price - 7.0).abs() < 0.75,
            "expected weight-averaged target price ~7.0d (not 20.0d jackpot), got {avg_price:.4}d"
        );
        assert!(
            avg_price < 12.0,
            "must NOT cherry-pick 20d jackpot subladder, got {avg_price:.4}d"
        );

        // Display label must honestly reflect multiple subladders rather than claiming only Minion.
        let lbl = human_label_for_archetype_target(slot_db, "suffix", "IncreaseSocketedGemLevel", 1, 82);
        assert!(
            lbl.contains('/') && lbl.contains("Skills"),
            "expected multi-subladder label with '/' and 'Skills', got '{lbl}'"
        );
    }

    #[test]
    fn bug12a_calibrate_mdp_stochastic_outcomes_caps_hit_at_target_and_preserves_exact_bellman_ev() {
        // Exact real-world Bug 12A parameters: target=116.5d, mdp_gross_ev=24.67d, p_progress=0.05,
        // miss_val=0.0 -> naive formula gave 5.0% -> 493.40d (> 4x above target!).
        let target = 116.5;
        let mdp_gross_ev = 24.67;
        let (p_eff, hit_val, miss_val) =
            calibrate_mdp_stochastic_outcomes(mdp_gross_ev, target, 0.05, 0.0);

        assert!(
            hit_val <= target + 1e-6,
            "Bug 12A: hit_val ({hit_val}) must NEVER exceed effective_target_div ({target})"
        );
        assert!(
            (hit_val - target).abs() < 1e-4,
            "capped hit_val must equal effective_target_div ({target}), got {hit_val}"
        );
        assert!(
            p_eff > 0.05 && p_eff <= 0.99,
            "implied p_eff must sit cleanly in (0.05, 0.99], got {p_eff}"
        );
        let reconstructed_ev = p_eff * hit_val + (1.0 - p_eff) * miss_val;
        assert!(
            (reconstructed_ev - mdp_gross_ev).abs() < 1e-3,
            "exact Bellman EV must be preserved: expected {mdp_gross_ev:.4}, got {reconstructed_ev:.4}"
        );

        // High-EV edge case hitting the 0.99 p_eff clamp must STILL preserve exact Bellman EV.
        let (p_hi, hit_hi, miss_hi) =
            calibrate_mdp_stochastic_outcomes(99.5, 100.0, 0.10, 0.0);
        assert!(hit_hi <= 100.0 + 1e-6 && miss_hi <= hit_hi + 1e-6);
        let recon_hi = p_hi * hit_hi + (1.0 - p_hi) * miss_hi;
        assert!(
            (recon_hi - 99.5).abs() < 1e-2,
            "high-EV clamped case must still preserve Bellman EV 99.5, got {recon_hi:.4}"
        );
    }

    #[test]
    fn bug12b_non_exceptional_0s_and_sub_top_base_grounding_excludes_exc_comps_and_respects_base_defence() {
        use crate::local_model::{
            CompBracketConfig, CompPrototype, DEFAULT_BASE_TYPE_KEY, DecayedStat,
            LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel, ModelOverridesFile, SlotFactorModel,
        };

        let now_s = 1_800_000_000u64;
        let epd = 250.0;

        // 1. Non-exceptional 0S item MUST exclude `+1S` Exceptional comps in BOTH
        //    `predict_comp_bracket_with_config` AND `empirical_same_base_comp_ceiling_div`!
        let mut gloves_slot = SlotFactorModel::default();
        gloves_slot.comp_base_types = vec!["Massive Mitts".to_string()];
        gloves_slot.comp_feature_vocab = vec![
            "Armour: #".to_string(),
            "+# to Level of all Melee Skills".to_string(),
            "Rune Sockets: #".to_string(),
        ];
        // 6 non-exceptional (0-1S) comps where model predicted 8.0d (2000 ex) but market clears
        // at ~2.0d (500 ex) — strong negative residual!
        for i in 0..6u64 {
            gloves_slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (500.0_f64).ln() as f32,
                model_ln_ex: (2000.0_f64).ln() as f32,
                total_score: 2.0,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(0, 1.0), (1, 1.0)],
            });
        }
        // 12 Exceptional (2S) comps clearing at ~25.6d (6400 ex) carrying `"Rune Sockets: #"` (fid 2)
        for i in 0..12u64 {
            gloves_slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (6400.0_f64).ln() as f32,
                model_ln_ex: (2000.0_f64).ln() as f32,
                total_score: 3.0,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(0, 1.0), (1, 1.0), (2, 1.0)],
            });
        }

        // Non-exceptional 0S query (no `"Rune Sockets: #"` feature):
        let q_feats_non_exc = vec![("Armour: #", 1.0), ("+# to Level of all Melee Skills", 1.0)];
        let (ln_non_exc, summary_non_exc) = gloves_slot
            .predict_comp_bracket_with_config(
                "Massive Mitts",
                (2000.0_f64).ln(),
                &q_feats_non_exc,
                epd,
                CompBracketConfig::default(),
                Some(now_s),
            )
            .expect("non-exc comp bracket");
        let div_non_exc = ln_non_exc.exp() / epd;
        assert!(
            div_non_exc < 4.0,
            "Bug 12B: non-exceptional 0S Massive Mitts must match 2.0d non-exc comps, NOT 25.6d 2S Exc comps! Got {div_non_exc:.2}d (summary={summary_non_exc:?})"
        );
        assert!(
            summary_non_exc.ceiling_max_div.is_none_or(|c| c < 5.0),
            "Bug 12B: 25.6d 2S Exceptional comps must NEVER enter non-exceptional CompBracket: {summary_non_exc:?}"
        );

        let ceil_non_exc =
            empirical_same_base_comp_ceiling_div(&gloves_slot, "Massive Mitts", false, None, epd)
                .expect("non-exc ceiling");
        let ceil_exc =
            empirical_same_base_comp_ceiling_div(&gloves_slot, "Massive Mitts", true, None, epd)
                .expect("exc ceiling");
        assert!(
            ceil_non_exc <= 2.5 && ceil_exc >= 20.0,
            "same-base ceiling must separate non-exc ({ceil_non_exc:.2}d) from 2S exc ({ceil_exc:.2}d)"
        );

        // 2. Sub-top defence base (`Oracular Focus`, Q0 ES 54 vs top `Tasalian Focus` Q0 ES 91)
        //    must have `base_tier_ratio < TOP_TIER_BASE_RATIO`, discover `Tasalian Focus` via
        //    `base_items_db().top_base_for_name`, and cap MDP target to its own empirical base
        //    comps (~4d) instead of inheriting the 499d / 48d top-base Tasalian Focus target!
        let db = base_items_db();
        let orac_ratio = db
            .base_tier_ratio_by_name("Oracular Focus")
            .expect("Oracular Focus ratio");
        assert!(
            orac_ratio < TOP_TIER_BASE_RATIO,
            "Oracular Focus must be sub-top (<0.92), got {orac_ratio}"
        );
        let top_focus = db
            .top_base_for_name("Oracular Focus")
            .expect("top focus base");
        assert!(
            top_focus.es > 80.0 && top_focus.name != "Oracular Focus",
            "expected higher-ES top Focus base, got {:?}",
            top_focus
        );

        let focus_db = Poe2Db::load_from_str(
            r#"{
              "Focus": {
                "prefix": [
                  {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
                    {"ilvl":65,"weight":500,"str":"+1 to Level of all Spell Skills","name":"Mage's"}
                  ]},
                  {"family":"BaseLocalDefences","tags":["defences"],"tiers":[
                    {"ilvl":70,"weight":1000,"str":"+(65—75) to maximum Energy Shield","name":"Incandescent"}
                  ]},
                  {"family":"DefencesPercent","tags":["defences"],"tiers":[
                    {"ilvl":70,"weight":1000,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"}
                  ]}
                ],
                "suffix": [
                  {"family":"IncreasedCastSpeed","tags":["caster","speed"],"tiers":[
                    {"ilvl":60,"weight":1000,"str":"(20—24)% increased Cast Speed","name":"of Legerdemain"}
                  ]}
                ]
              }
            }"#,
        )
        .expect("load focus db");

        let mut focus_slot = SlotFactorModel::default();
        focus_slot.eval_count = 30;
        focus_slot.rolling_abs_log_err = 0.20;
        focus_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat { value: 2500.0, weight: 50.0, samples: 50, last_seen_epoch_s: now_s },
        );
        focus_slot.base_ex_by_type.insert(
            "Oracular Focus".to_string(),
            DecayedStat { value: 2500.0, weight: 20.0, samples: 20, last_seen_epoch_s: now_s },
        );
        focus_slot.base_ex_by_type.insert(
            top_focus.name.clone(),
            DecayedStat { value: 12500.0, weight: 50.0, samples: 50, last_seen_epoch_s: now_s },
        );
        focus_slot.comp_base_types = vec!["Oracular Focus".to_string(), top_focus.name.clone()];
        // Empirical Oracular Focus comps clear at 3.0d (750 ex), while Tasalian Focus clears at 100d.
        for i in 0..8u64 {
            focus_slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (750.0_f64).ln() as f32,
                model_ln_ex: (750.0_f64).ln() as f32,
                total_score: 2.0,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![],
            });
        }
        focus_slot.archetypes.push(LearnedCraftArchetype {
            min_sockets: 2,
            target_families: vec![
                ("prefix".into(), "IncreaseSocketedGemLevel".into(), 1),
                ("prefix".into(), "BaseLocalDefences".into(), 1),
            ],
            market_price_div: 200.0,
            base_cost_div: 0.50,
            support: 12,
        });

        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.slots.insert("Focus".to_string(), focus_slot);
        let overrides = ModelOverridesFile::default();
        let mut prices = SolverPrices::empty(20.0, epd);
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Greater Orb of Transmutation", 0.1);
        prices.insert("Perfect Orb of Transmutation", 2.0);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Greater Orb of Augmentation", 0.1);
        prices.insert("Perfect Orb of Augmentation", 2.0);
        prices.insert("Regal Orb", 0.2);
        prices.insert("Greater Regal Orb", 1.0);
        prices.insert("Perfect Regal Orb", 4.0);
        prices.insert("Exalted Orb", 0.2);
        prices.insert("Greater Exalted Orb", 1.0);
        prices.insert("Orb of Annulment", 5.0);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Orb of Alchemy", 0.2);

        let orac_txt = "\
Item Class: Foci
Rarity: Normal
Exceptional Oracular Focus
--------
Energy Shield: 54
--------
Sockets: S S
--------
Item Level: 81";
        let parsed = poe2_craft_solver::parse_poe2_item(orac_txt, &focus_db).expect("parse oracular");
        let pricing = crate::v3_pricer::V3PriceVerdict {
            fair_div: 0.10,
            ..Default::default()
        };
        let ctx = MoveContext::new(&parsed, orac_txt, &focus_db, &prices, &pricing, &model, &overrides);
        if let Some(mv) = optimal_mdp_move(&ctx) {
            let max_out_val = mv
                .outcomes
                .iter()
                .filter_map(|o| o.fixed_value_div)
                .fold(0.0_f64, f64::max);
            assert!(
                max_out_val <= 3.5,
                "Bug 12B: sub-top Oracular Focus MDP target must be grounded to its <=3.0d market comps (NOT 48d/200d!), got max_out_val={max_out_val:.2}d steps={:?}",
                mv.plan_steps
            );
        }
    }

    #[test]
    fn bug16b_mdp_target_price_capped_by_actual_synthesized_target_only_mods_no_unpaid_mirror_credit() {
        use crate::local_model::{
            CompPrototype, DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION,
            LocalFactorModel, ModelOverridesFile, SlotFactorModel,
        };

        let epd = 250.0;
        let now_s = 1_750_000_000;
        let gloves_db = Poe2Db::load_from_str(
            r#"{
              "Gloves (STR)": {
                "prefix": [
                  {"family":"IncreasedLife","tags":["life"],"tiers":[
                    {"ilvl":72,"weight":800,"str":"+(85—95) to maximum Life","name":"Athlete's"}
                  ]},
                  {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
                    {"ilvl":65,"weight":800,"str":"Adds (10—14) to (18—22) Physical Damage to Attacks","name":"Flaring"}
                  ]}
                ],
                "suffix": [
                  {"family":"AttackSpeed","tags":["attack","speed"],"tiers":[
                    {"ilvl":60,"weight":800,"str":"(16—18)% increased Attack Speed","name":"of Skill"}
                  ]},
                  {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
                    {"ilvl":60,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
                  ]}
                ]
              }
            }"#,
        )
        .expect("load gloves db");

        let mut prices = SolverPrices::empty(20.0, epd);
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Greater Orb of Transmutation", 0.1);
        prices.insert("Perfect Orb of Transmutation", 2.0);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Greater Orb of Augmentation", 0.1);
        prices.insert("Perfect Orb of Augmentation", 2.0);
        prices.insert("Regal Orb", 0.2);
        prices.insert("Greater Regal Orb", 1.0);
        prices.insert("Perfect Regal Orb", 4.0);
        prices.insert("Exalted Orb", 0.2);
        prices.insert("Greater Exalted Orb", 1.0);
        prices.insert("Orb of Annulment", 5.0);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Orb of Alchemy", 0.2);

        let mitts_0s = "\
Item Class: Gloves
Rarity: Normal
Massive Mitts
--------
Armour: 145
--------
Item Level: 81";
        let parsed = poe2_craft_solver::parse_poe2_item(mitts_0s, &gloves_db).expect("parse mitts");
        let pricing = crate::v3_pricer::V3PriceVerdict {
            fair_div: 0.10,
            ..Default::default()
        };
        let overrides = ModelOverridesFile::default();

        // 1. Sparse archetype (`support = 9 < 10`) MUST be rejected at inference time even if
        //    present in a pre-reseed `local_factor_model.json`!
        let mut sparse_slot = SlotFactorModel::default();
        sparse_slot.eval_count = 30;
        sparse_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat { value: 20.0 * epd, weight: 30.0, samples: 30, last_seen_epoch_s: now_s },
        );
        sparse_slot.archetypes.push(LearnedCraftArchetype {
            min_sockets: 0,
            target_families: vec![
                ("prefix".into(), "IncreasedLife".into(), 1),
                ("suffix".into(), "AttackSpeed".into(), 1),
            ],
            market_price_div: 125.0,
            base_cost_div: 0.10,
            support: 9,
        });
        let mut sparse_model = LocalFactorModel::default();
        sparse_model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        sparse_model.slots.insert("Gloves (STR)".into(), sparse_slot);
        let ctx_sparse = MoveContext::new(
            &parsed,
            mitts_0s,
            &gloves_db,
            &prices,
            &pricing,
            &sparse_model,
            &overrides,
        );
        assert!(
            optimal_mdp_move(&ctx_sparse).is_none(),
            "Bug 16B: archetype with support=9 (<10) MUST be skipped at inference time"
        );

        // 2. Top-tier base (`Massive Mitts 0S`, `!is_sub_top_base`) with a `min_sockets = 0`
        //    archetype claiming `50d` (`support = 32`), while:
        //    - actual 2-mod synthesized item (`IncreasedLife + AttackSpeed`) prices at ~4d locally,
        //    - empirical `0S/1S` `Massive Mitts` comps clear at `3.0d`, while `2S` comps clear at `50d`!
        //    BOTH target-only local valuation AND socket-isolated `empirical_same_base_comp_ceiling_div`
        //    must cap `effective_target_div <= 3.5d` (never `50d`!).
        let mut top_slot = SlotFactorModel::default();
        top_slot.eval_count = 40;
        top_slot.rolling_abs_log_err = 0.20;
        top_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat { value: 4.0 * epd, weight: 40.0, samples: 40, last_seen_epoch_s: now_s },
        );
        top_slot.base_ex_by_type.insert(
            "Massive Mitts".to_string(),
            DecayedStat { value: 4.0 * epd, weight: 40.0, samples: 40, last_seen_epoch_s: now_s },
        );
        top_slot.comp_base_types = vec!["Massive Mitts".to_string()];
        top_slot.comp_feature_vocab = vec!["Rune Sockets: #".to_string()];
        for i in 0..8u64 {
            // Non-exceptional 0S/1S Massive Mitts clear at 3.0d (750 ex)
            top_slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (3.0 * epd).ln() as f32,
                model_ln_ex: (3.0 * epd).ln() as f32,
                total_score: 1.0,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![],
            });
            // 2S Exceptional Massive Mitts clear at 50.0d (must be excluded for 0S query!)
            top_slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (50.0 * epd).ln() as f32,
                model_ln_ex: (50.0 * epd).ln() as f32,
                total_score: 3.0,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(0, 2.5)],
            });
        }
        top_slot.archetypes.push(LearnedCraftArchetype {
            min_sockets: 0,
            target_families: vec![
                ("prefix".into(), "IncreasedLife".into(), 1),
                ("suffix".into(), "AttackSpeed".into(), 1),
            ],
            market_price_div: 50.0,
            base_cost_div: 0.10,
            support: 32,
        });
        let mut top_model = LocalFactorModel::default();
        top_model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        top_model.slots.insert("Gloves (STR)".into(), top_slot);
        let ctx_top = MoveContext::new(
            &parsed,
            mitts_0s,
            &gloves_db,
            &prices,
            &pricing,
            &top_model,
            &overrides,
        );
        if let Some(mv) = optimal_mdp_move(&ctx_top) {
            let max_out_val = mv
                .outcomes
                .iter()
                .filter_map(|o| o.fixed_value_div)
                .fold(0.0_f64, f64::max);
            assert!(
                max_out_val <= 3.5,
                "Bug 16B: top-tier Massive Mitts 0S MDP must cap target <= 3.0d (excluding 50d 2S comps & mirror credit), got {max_out_val:.2}d steps={:?}",
                mv.plan_steps
            );
        }
    }

    #[test]
    fn mdp_archetype_pure_armour_0s_gloves_cannot_extrapolate_into_2s_horror_prices() {
        use crate::local_model::{
            CompPrototype, DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION,
            LocalFactorModel, ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel,
            SlotTrainingExample, discover_slot_archetypes,
        };
        use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
        use poe2_craft_solver::parse_poe2_item;

        let epd = 250.0;
        let now_s = 1_750_000_000u64;
        let gloves_db = Poe2Db::load_from_str(
            r#"{
              "Gloves (STR)": {
                "prefix": [
                  {"family":"LocalIncreasedPhysicalDamageReductionRatingPercent","tiers":[
                    {"ilvl":74,"weight":1000,"str":"(80—99)% increased Armour","name":"Unassailable"},
                    {"ilvl":60,"weight":1000,"str":"(60—79)% increased Armour","name":"Indomitable"},
                    {"ilvl":45,"weight":1000,"str":"(43—59)% increased Armour","name":"Dauntless"}
                  ]},
                  {"family":"LocalBasePhysicalDamageReductionRating","tiers":[
                    {"ilvl":74,"weight":1000,"str":"+(65—82) to Armour","name":"Carapaced"}
                  ]},
                  {"family":"IncreasedLife","tiers":[
                    {"ilvl":64,"weight":1000,"str":"+(80—99) to maximum Life","name":"Vigorous"}
                  ]}
                ],
                "suffix": [
                  {"family":"IncreaseSocketedGemLevel","tiers":[
                    {"ilvl":70,"weight":300,"str":"+2 to Level of all Melee Skills","name":"of the Duelist"}
                  ]},
                  {"family":"AttackSpeed","tiers":[
                    {"ilvl":70,"weight":600,"str":"(14—16)% increased Attack Speed","name":"of Mastery"}
                  ]},
                  {"family":"FireResistance","tiers":[
                    {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
                  ]}
                ]
              }
            }"#,
        )
        .expect("parse gloves_db");

        // Part A: `discover_slot_archetypes` must reject 2-mod archetypes mined from 4+ mod items
        // even when `market_price_div <= 5.0` (e.g. `Vaal Mitts 0S` `% Armour T3 + Flat Armour T1 = 2.60d`).
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..14usize {
            examples.push(SlotTrainingExample {
                base_type: "Vaal Mitts".into(),
                price_ex: 0.15 * epd,
                features: vec![
                    ("Armour: #".into(), 180.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s - (i as u64) * 60,
            });
        }
        for i in 0..14usize {
            examples.push(SlotTrainingExample {
                base_type: "Vaal Mitts".into(),
                price_ex: 2.60 * epd,
                features: vec![
                    ("Armour: #".into(), 420.0),
                    ("#% increased Armour".into(), 52.0),
                    ("+# to Armour".into(), 75.0),
                    ("+# to maximum Life".into(), 90.0),
                    ("+# to Level of all Melee Skills".into(), 2.0),
                    ("#% increased Attack Speed".into(), 15.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s - (i as u64) * 60,
            });
        }
        let mined = discover_slot_archetypes("Gloves (STR)", &examples, epd, &gloves_db);
        assert!(
            !mined.iter().any(|a| a.target_families.len() < 3),
            "Critical #2a: 2-mod pure-Armour archetype mined from 4+ mod 2.60d gloves MUST be rejected (no >5.0d loophole!), got {mined:?}"
        );

        // Part B: Even if a legacy serialized `local_factor_model.json` already holds a 2-mod
        // pure-Armour archetype (`min_sockets=0, market_price_div=2.60d`), `optimal_mdp_move` on
        // `Vaal Mitts 0S` must filter out chase-mod (`+2 Melee`) & `2S` Horror comps from
        // `empirical_same_base_comp_ceiling_div` so `effective_target_div` stays anchored to
        // unconfounded `0S` pure-Armour comps (`0.30d`), NEVER extrapolating into `20d`/`45d`!
        let mitts_0s = "\
Item Class: Gloves
Rarity: Normal
Vaal Mitts
--------
Armour: 245
--------
Item Level: 81";
        let parsed = parse_poe2_item(mitts_0s, &gloves_db).expect("parse Vaal Mitts 0S");
        let mut prices = SolverPrices {
            cpd: epd,
            ex_per_div: epd,
            ..Default::default()
        };
        prices.insert("Orb of Transmutation", 0.1);
        prices.insert("Perfect Orb of Transmutation", 1.0);
        prices.insert("Perfect Orb of Augmentation", 1.0);
        prices.insert("Perfect Regal Orb", 5.0);
        prices.insert("Orb of Alchemy", 1.0);
        prices.insert("Orb of Annulment", 5.0);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Exalted Orb", 1.0);
        prices.insert("Perfect Exalted Orb", 10.0);

        let mk_curve = |roll: f64, lm: f64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll,
                log_mult: lm,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 20,
            last_seen_epoch_s: now_s,
        };
        let mut slot = SlotFactorModel::default();
        slot.eval_count = 60;
        slot.rolling_abs_log_err = 0.20;
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.into(),
            DecayedStat {
                value: 2.0 * epd,
                weight: 60.0,
                samples: 60,
                last_seen_epoch_s: now_s,
            },
        );
        slot.base_ex_by_type.insert(
            "Vaal Mitts".into(),
            DecayedStat {
                value: 2.0 * epd,
                weight: 40.0,
                samples: 40,
                last_seen_epoch_s: now_s,
            },
        );
        slot.mods.insert("Armour: #".into(), mk_curve(500.0, 2.2));
        slot.mods
            .insert("+# to Level of all Melee Skills".into(), mk_curve(2.0, 1.1));
        slot.mods
            .insert("#% increased Attack Speed".into(), mk_curve(15.0, 0.7));
        slot.comp_base_types = vec!["Vaal Mitts".into()];
        slot.comp_feature_vocab = vec![
            "Rune Sockets: #".into(),
            "Armour: #".into(),
            "+# to Level of all Melee Skills".into(),
            "#% increased Attack Speed".into(),
        ];
        for i in 0..5u64 {
            // Unconfounded 0S pure-Armour Vaal Mitts clear at 0.30d
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (0.30 * epd).ln() as f32,
                model_ln_ex: (0.30 * epd).ln() as f32,
                total_score: 0.4,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(1, 0.4)],
            });
            // Chase-mod 0S Vaal Mitts (+2 Melee + AS) clear at 20.0d (must be excluded!)
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (20.0 * epd).ln() as f32,
                model_ln_ex: (20.0 * epd).ln() as f32,
                total_score: 2.2,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(1, 0.4), (2, 1.1), (3, 0.7)],
            });
            // 2S Exceptional Horror Vaal Mitts clear at 45.0d (must be excluded!)
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (45.0 * epd).ln() as f32,
                model_ln_ex: (45.0 * epd).ln() as f32,
                total_score: 3.5,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(0, 2.0), (1, 1.5), (2, 1.1)],
            });
        }
        slot.archetypes.push(LearnedCraftArchetype {
            min_sockets: 0,
            target_families: vec![
                ("prefix".into(), "LocalIncreasedPhysicalDamageReductionRatingPercent".into(), 3),
                ("prefix".into(), "LocalBasePhysicalDamageReductionRating".into(), 1),
            ],
            market_price_div: 2.60,
            base_cost_div: 0.05,
            support: 14,
        });
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.slots.insert("Gloves (STR)".into(), slot);
        let ov = ModelOverridesFile::default();
        let pricing = V3PriceVerdict {
            fair_div: 0.05,
            fast_div: 0.04,
            as_is_ml_div: 0.05,
            source: V3PriceSource::LocalModel,
            ..Default::default()
        };
        let ctx = MoveContext::new(&parsed, mitts_0s, &gloves_db, &prices, &pricing, &model, &ov);
        if let Some(mv) = optimal_mdp_move(&ctx) {
            let max_out_val = mv
                .outcomes
                .iter()
                .filter_map(|o| o.fixed_value_div)
                .fold(0.0_f64, f64::max);
            assert!(
                max_out_val <= 0.40,
                "Critical #2b: pure-Armour 0S Vaal Mitts MDP must stay anchored to <= 0.30d unconfounded 0S comps (never 20d/45d!), got {max_out_val:.2}d steps={:?}",
                mv.plan_steps
            );
        }
    }

    #[test]
    fn mdp_subtop_gauntlets_3mod_target_cannot_inherit_6mod_finished_price() {
        use crate::local_model::{
            CompPrototype, DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION,
            LocalFactorModel, ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel,
        };
        use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
        use poe2_craft_solver::parse_poe2_item;

        let epd = 250.0;
        let now_s = 1_750_000_000u64;
        let gloves_db = Poe2Db::load_from_str(
            r#"{
              "Gloves (STR)": {
                "prefix": [
                  {"family":"IncreasedLife","tiers":[
                    {"ilvl":64,"weight":1000,"str":"+(80—99) to maximum Life","name":"Vigorous"}
                  ]},
                  {"family":"LocalBasePhysicalDamageReductionRating","tiers":[
                    {"ilvl":74,"weight":1000,"str":"+(65—82) to Armour","name":"Carapaced"}
                  ]}
                ],
                "suffix": [
                  {"family":"AttackSpeed","tiers":[
                    {"ilvl":70,"weight":600,"str":"(14—16)% increased Attack Speed","name":"of Mastery"}
                  ]},
                  {"family":"IncreasedAccuracy","tiers":[
                    {"ilvl":65,"weight":1000,"str":"+(250—300) to Accuracy Rating","name":"of the Eagle"}
                  ]}
                ]
              }
            }"#,
        )
        .expect("parse gloves_db");

        let gauntlets_txt = "\
Item Class: Gloves
Rarity: Normal
Ornate Gauntlets
--------
Armour: 140
--------
Item Level: 81";
        let parsed = parse_poe2_item(gauntlets_txt, &gloves_db).expect("parse Ornate Gauntlets");
        let mut prices = SolverPrices {
            cpd: epd,
            ex_per_div: epd,
            ..Default::default()
        };
        prices.insert("Orb of Transmutation", 0.1);
        prices.insert("Perfect Orb of Transmutation", 1.0);
        prices.insert("Perfect Orb of Augmentation", 1.0);
        prices.insert("Perfect Regal Orb", 5.0);
        prices.insert("Orb of Alchemy", 1.0);
        prices.insert("Orb of Annulment", 5.0);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Exalted Orb", 1.0);
        prices.insert("Perfect Exalted Orb", 10.0);

        let mk_curve = |roll: f64, lm: f64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll,
                log_mult: lm,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 20,
            last_seen_epoch_s: now_s,
        };
        let mut slot = SlotFactorModel::default();
        slot.eval_count = 60;
        slot.rolling_abs_log_err = 0.20;
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.into(),
            DecayedStat {
                value: 3.0 * epd,
                weight: 60.0,
                samples: 60,
                last_seen_epoch_s: now_s,
            },
        );
        slot.base_ex_by_type.insert(
            "Ornate Gauntlets".into(),
            DecayedStat {
                value: 2.5 * epd,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            },
        );
        slot.mods
            .insert("+# to maximum Life".into(), mk_curve(90.0, 0.5));
        slot.mods
            .insert("#% increased Attack Speed".into(), mk_curve(15.0, 0.6));
        slot.mods
            .insert("+# to Accuracy Rating".into(), mk_curve(275.0, 0.3));
        slot.mods
            .insert("+# to Level of all Melee Skills".into(), mk_curve(2.0, 1.1));
        slot.mods.insert(
            "Adds # to # Physical Damage to Attacks".into(),
            mk_curve(16.0, 0.7),
        );
        slot.mods
            .insert("+#% to Chaos Resistance".into(), mk_curve(25.0, 0.5));

        // ALL comps in `slot.comp_prototypes` are strictly stronger 6-mod finished gloves (`14d–20d`)
        // carrying +2 Melee + Flat Phys + Chaos Res (`extra_pos_log_lift = 2.3 >= 0.65`) ->
        // `comp_bracket` has `n_floor == 0 && n_near == 0 && n_ceiling > 0`!
        slot.comp_base_types = vec!["Ornate Gauntlets".into(), "Massive Mitts".into()];
        slot.comp_feature_vocab = vec![
            "+# to maximum Life".into(),
            "#% increased Attack Speed".into(),
            "+# to Accuracy Rating".into(),
            "+# to Level of all Melee Skills".into(),
            "Adds # to # Physical Damage to Attacks".into(),
            "+#% to Chaos Resistance".into(),
        ];
        for i in 0..12u64 {
            let p_div = 14.0 + (i % 7) as f64;
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: (i % 2) as u16,
                ln_clear_ex: (p_div * epd).ln() as f32,
                model_ln_ex: (p_div * epd).ln() as f32,
                total_score: 3.7,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(0, 0.5), (1, 0.6), (2, 0.3), (3, 1.1), (4, 0.7), (5, 0.5)],
            });
        }
        slot.archetypes.push(LearnedCraftArchetype {
            min_sockets: 0,
            target_families: vec![
                ("prefix".into(), "IncreasedLife".into(), 1),
                ("suffix".into(), "AttackSpeed".into(), 1),
                ("suffix".into(), "IncreasedAccuracy".into(), 1),
            ],
            market_price_div: 16.0,
            base_cost_div: 0.08,
            support: 12,
        });
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.slots.insert("Gloves (STR)".into(), slot);
        let ov = ModelOverridesFile::default();
        let pricing = V3PriceVerdict {
            fair_div: 0.08,
            fast_div: 0.06,
            as_is_ml_div: 0.08,
            source: V3PriceSource::LocalModel,
            ..Default::default()
        };
        let ctx = MoveContext::new(
            &parsed,
            gauntlets_txt,
            &gloves_db,
            &prices,
            &pricing,
            &model,
            &ov,
        );
        let mv = optimal_mdp_move(&ctx);
        assert!(
            mv.is_none(),
            "Critical #2b: bare 3-mod sub-top Ornate Gauntlets matched ONLY against 6-mod finished Ceil comps (`n_floor==0 && n_near==0`, >10x base) MUST NOT emit a fantasy 6-mod MDP target, got {:?}",
            mv.map(|m| (m.short_name, m.plan_steps))
        );
    }
}
