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
use crate::craft_advisor::pool_eval::{estimate_mod_value_div, render_poe2db_midroll_text};
use crate::local_model::{LearnedCraftArchetype, normalize_mod_key_and_roll};
use poe2_craft_sim::{
    AffixSide, DESEC_HIT, DESEC_JUNK, DESEC_JUNK_S, DESEC_NONE, FRAC_2P_JUNK, FRAC_2S_JUNK,
    FRAC_BREACH_ONLY, FRAC_HIT, FRAC_JUNK_P, FRAC_JUNK_S, FRAC_NONE, MdpPolicyRow, MdpSpec,
    MdpState, RecoveryConfig, StartRarity, TargetModSpec, solve_mdp_with_full_policy_and_seed,
};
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
    if target_max_tier > 0 && eff_tier > 0 && eff_tier > target_max_tier {
        return false;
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

/// Resolve a concrete rollable `ParsedMod` for one archetype target `(side, family, max_tier)` at
/// `ilvl` strictly from `slot_db` (`poe2db_1_0.json`) + `ctx.model`, with zero hardcoded mod lists.
/// Returns `None` if `ilvl` cannot roll any tier matching `max_tier` in core/essence/desecrated pools.
fn resolve_archetype_target_mod(
    ctx: &MoveContext,
    slot_db: &SlotModDb,
    side: &str,
    family: &str,
    max_tier: u8,
    ilvl: u8,
) -> Option<ParsedMod> {
    let is_prefix = side.eq_ignore_ascii_case("prefix");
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

            // Among subladders at the same tier rank (e.g. Amulet `+3` Minion vs Spell vs Melee),
            // select the one with highest learned value in `ctx.model`, breaking ties by weight/ilvl.
            let chosen = pool.iter().copied().max_by(|a, b| {
                let ma = render_poe2db_midroll_text(&a.text);
                let mb = render_poe2db_midroll_text(&b.text);
                let va = estimate_mod_value_div(
                    ctx.parsed,
                    &ma,
                    a.tier_rank(),
                    ctx.root_div.max(1.0),
                    ctx.model,
                    ctx.overrides,
                );
                let vb = estimate_mod_value_div(
                    ctx.parsed,
                    &mb,
                    b.tier_rank(),
                    ctx.root_div.max(1.0),
                    ctx.model,
                    ctx.overrides,
                );
                va.total_cmp(&vb)
                    .then_with(|| a.weight.cmp(&b.weight))
                    .then_with(|| a.ilvl.cmp(&b.ilvl))
                    .then_with(|| b.text.cmp(&a.text))
            })?;
            let text = render_poe2db_midroll_text(&chosen.text);
            if !text.is_empty() {
                return Some(ParsedMod {
                    side: if is_prefix {
                        "prefix".to_string()
                    } else {
                        "suffix".to_string()
                    },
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
                });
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
        })
    {
        let text = render_poe2db_midroll_text(&ess.text);
        if !text.is_empty() {
            return Some(ParsedMod {
                side: if is_prefix {
                    "prefix".to_string()
                } else {
                    "suffix".to_string()
                },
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
            });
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
            return Some(ParsedMod {
                side: if is_prefix {
                    "prefix".to_string()
                } else {
                    "suffix".to_string()
                },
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
            });
        }
    }

    None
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

/// Synthesize a realistic terminal target `ParsedItem` on THIS EXACT item's `base_type`, `ilvl`,
/// `sockets`, `implicits`, and (when 1- or 2-fractured) its actual `fractured` mod(s), populating
/// the archetype's target families at rollable `poe2db_1_0.json` midpoints plus projected Q20 +
/// Greater Iron Runes defences/DPS, and price it via `ctx.model.predict_item_local_scalar`.
///
/// Returns `None` if `parsed.ilvl` cannot even roll one of the archetype's target families/tiers.
fn synthesize_and_price_archetype_target(
    ctx: &MoveContext,
    cfg: &MdpStartConfig,
    slot_db: &SlotModDb,
    frac_indices: &[usize],
) -> Option<f64> {
    let parsed = ctx.parsed;
    let ilvl = parsed.ilvl.max(1);
    let mut term = parsed.clone();
    term.rarity = "Rare".to_string();
    term.mods.clear();
    term.runes.clear();
    term.fractured_item = !frac_indices.is_empty();
    term.quality = parsed.quality.max(20);
    term.sockets = parsed.sockets.max(normal_max_sockets(&parsed.slot_key));
    term.filled_rune_sockets = 0;
    term.filled_iron_rune_sockets = 0;
    term.rune_es_inc = 0;
    term.rune_ev_inc = 0;
    term.rune_ar_inc = 0;
    term.rune_phys_inc = 0;
    term.energy_shield = 0;
    term.evasion = 0;
    term.armour = 0;
    term.total_dps = 0.0;
    term.phys_dps = 0.0;
    term.ele_dps = 0.0;

    for &fidx in frac_indices {
        if let Some(fm) = parsed.mods.get(fidx) {
            term.mods.push(fm.clone());
        }
    }

    for (ti, (t_side, t_fam, t_max_tier)) in cfg.ordered_targets.iter().enumerate() {
        if matches!(cfg.start_fractured, FRAC_HIT | FRAC_BREACH_ONLY) && ti == 0 {
            continue;
        }
        let target_mod = resolve_archetype_target_mod(ctx, slot_db, t_side, t_fam, *t_max_tier, ilvl)?;
        term.mods.push(target_mod);
    }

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

    let synth_div = ctx.model.predict_item_local_scalar(
        ctx.overrides,
        &term.slot_key,
        &term.base_type,
        &term_text,
        &term,
        ctx.prices.effective_epd(),
    );
    Some(synth_div)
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

fn human_label_for_archetype_target(
    ctx: &MoveContext,
    slot_db: &SlotModDb,
    side: &str,
    family: &str,
    max_tier: u8,
    ilvl: u8,
) -> String {
    let resolved = resolve_archetype_target_mod(ctx, slot_db, side, family, max_tier, ilvl)
        .or_else(|| {
            (max_tier > 0)
                .then(|| resolve_archetype_target_mod(ctx, slot_db, side, family, 0, ilvl))
                .flatten()
        });
    if let Some(m) = resolved {
        let ess_name = (m.crafted && !m.name.trim().is_empty()).then_some(m.name.as_str());
        let label = compact_resolved_mod_label(&m.text, ess_name);
        if !label.is_empty() {
            return label;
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

    for arch in &slot_model.archetypes {
        let effective_base_cost_div = grounded_normal_base_div
            .unwrap_or(arch.base_cost_div)
            .max(0.05);
        if parsed.sockets < arch.min_sockets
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
        // Runes projection and pricing through `LocalFactorModel` (`predict_item_local_scalar`).
        // Eliminates fantasy 45d/20d MDP targets on 0S/1S junk bases, low-tier bases, or 2-mod
        // rings before solving the Bellman MDP!
        let Some(synth_target_div) = synthesize_and_price_archetype_target(
            ctx,
            &start_cfg,
            slot_db,
            &mapped.frac_indices,
        ) else {
            continue;
        };
        let effective_target_div = if synth_target_div.is_finite() && synth_target_div > 0.0 {
            round_4dp(synth_target_div.min(arch.market_price_div))
        } else {
            arch.market_price_div
        };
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
                human_label_for_archetype_target(ctx, slot_db, side, fam, *mt, parsed.ilvl.max(1))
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
                    let p_hit = row.p_progress.clamp(0.05, 0.95);
                    let p_miss = 1.0 - p_hit;
                    // PoE2 1.0 3-to-1 Reforging Bench salvage floor for a bricked Rare item
                    // (`recycle_3_to_1_salvage_value`, 1/3 of base floor capped at current value;
                    // zero arbitrary 0.50 heuristics).
                    let salvage_floor = poe2_craft_sim::recycle_3_to_1_salvage_value(
                        effective_base_cost_div.min(ctx.root_div).max(0.0),
                        true,
                        parsed.corrupted,
                        0.0,
                    );
                    let miss_val = round_4dp(salvage_floor.min(ctx.root_div).max(0.0));
                    let hit_val =
                        round_4dp(((mdp_gross_ev - p_miss * miss_val) / p_hit).max(miss_val));
                    vec![
                        CandidateOutcome {
                            label: outcome_label,
                            prob: p_hit,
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

        let cand = CandidateMove {
            move_id,
            short_name,
            action_label,
            badge: "MDP".to_string(),
            target_slot,
            target_mod: target_summary,
            cost_div: step_cost_div,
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
}
