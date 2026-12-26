//! Depth-limited Expectimax search, dynamic action pruning, chaos optimal stopping, and BiCGSTAB Policy Iteration MDP.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use super::*;
use super::report::{
    EssenceDesecCyclePlan, RawOutcomeEntry, action_target_mods, add_weighted_key,
    build_essence_desec_cycle_outcomes, compute_unveil_pick_targets,
    dedup_stacked_forgemark_pairs, diff_craft_states, format_essence_desec_cycle_label,
    stop_ranked_line, summarize_raw_outcomes,
};
use crate::gbdt::{GbdtBank, MAX_SLOT_FEATURES, N_BASE_FEATURES};
use crate::state::*;

/// Dynamically prune high-branching data-driven action families (`ACT_ESSENCE_RARE`, `ACT_G_ESSENCE`,
/// `ACT_CATALYSE_P`, `ACT_CATALYSE_S`) using live 1-step ΔEV from the active [`LeafValuator`]
/// so all slot-legal `poe2db_1_0.json` Essences/Alloys and Catalysts compete on merit.
///
/// Uses a 1-pass dot-product scorer for Catalysts (evaluates each unique pool outcome ONCE
/// instead of 12×) and skips redundant Essence pruning when `prune_essences == false` (e.g. `d == 1`).
#[allow(clippy::too_many_arguments)]
fn prune_dynamic_actions_with_valuator(
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    chaos_c: f64,
    cpd: f64,
    pools: &ModPools,
    valuator: &dyn LeafValuator,
    finishing_cost_div: f64,
    mut state_eval_cache: Option<&mut FastMap<CraftState, f64>>,
    mut eval_cache: Option<&mut FastMap<(u64, u64), f64>>,
    feat_buf: &mut [f64; MAX_SLOT_FEATURES],
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    trans: &mut Vec<(f64, CraftState)>,
    is_root: bool,
    prune_essences: bool,
    acts: &mut Vec<Action>,
) {
    let ess_limit = if is_root { 6usize } else { 1usize };
    let cat_limit = if is_root { 2usize } else { 1usize };

    let ess_cnt = if prune_essences {
        acts.iter()
            .filter(|a| {
                matches!(
                    a.kind,
                    ACT_ESSENCE_RARE
                        | ACT_ESSENCE_RARE_CROSS_P
                        | ACT_ESSENCE_RARE_CROSS_S
                        | ACT_G_ESSENCE
                )
            })
            .count()
    } else {
        0
    };
    let cat_p_cnt = acts.iter().filter(|a| a.kind == ACT_CATALYSE_P).count();
    let cat_s_cnt = acts.iter().filter(|a| a.kind == ACT_CATALYSE_S).count();
    if ess_cnt <= ess_limit && cat_p_cnt <= cat_limit && cat_s_cnt <= cat_limit {
        return;
    }

    let include_flags = valuator.uses_flags_in_eval();
    let mut eval_cached = |s: &CraftState| -> f64 {
        if let Some(scache) = state_eval_cache.as_deref_mut()
            && let Some(&v) = scache.get(*s, s.fx_hash())
        {
            return v;
        }
        let q50 = if let Some(cache) = eval_cache.as_deref_mut() {
            let (fh, len) = eval_feature_hash_and_vec(s, meta, include_flags, feat_buf);
            if let Some(&v) = cache.get(fh, fh.0) {
                v
            } else {
                let raw_q50 = valuator.eval_q50_with_features(s, meta, feat_buf, len);
                let floor = effective_base_floor_d_fast(s, meta, valuator, chaos_c, cpd);
                let eff_fin = if s.astrid_socketed || s.has_crafted_chase() {
                    compute_finishing_cost_for_state(s, meta, pr).total_div
                } else {
                    finishing_cost_div
                };
                let net_q50 =
                    apply_finishing_cost_net(raw_q50, eff_fin, floor, meta.slot_id);
                cache.insert(fh, fh.0, net_q50, |k| k.0);
                net_q50
            }
        } else {
            let (_, raw_q50) = valuator.eval_state(s, meta);
            let floor = effective_base_floor_d_fast(s, meta, valuator, chaos_c, cpd);
            let eff_fin = if s.astrid_socketed || s.has_crafted_chase() {
                compute_finishing_cost_for_state(s, meta, pr).total_div
            } else {
                finishing_cost_div
            };
            apply_finishing_cost_net(raw_q50, eff_fin, floor, meta.slot_id)
        };
        if let Some(scache) = state_eval_cache.as_deref_mut() {
            scache.insert(*s, s.fx_hash(), q50, |k| k.fx_hash());
        }
        q50
    };

    let base_q50 = eval_cached(st);

    // 1-pass Catalyst scorer: all 12 catalysts on a side roll the EXACT same unblocked pool entries;
    // only the weights change (5× for matching `catalyst_mask`). Evaluate each outcome state ONCE!
    // Uses fixed-size stack arrays to avoid per-node heap allocations inside Expectimax.
    let mut cat_p_scored = [(0usize, 0.0f64); 16];
    let mut cat_p_len = 0usize;
    let mut cat_s_scored = [(0usize, 0.0f64); 16];
    let mut cat_s_len = 0usize;
    let mut items_stack = [(0.0f64, 0u16, 0.0f64); 96];
    let mut items_overflow: Vec<(f64, u16, f64)> = Vec::new();
    for &(side, act_kind, cnt) in &[
        (0u8, ACT_CATALYSE_P, cat_p_cnt),
        (1u8, ACT_CATALYSE_S, cat_s_cnt),
    ] {
        if cnt <= cat_limit {
            continue;
        }
        let (src, dead_fam, blk) = if side == 0 {
            (
                pools.prefix_slice(35),
                FAM_DEAD_P,
                st.prefix_blocked_mask_for(meta.slot_id),
            )
        } else {
            (pools.suffix_slice(35), FAM_DEAD_S, st.suffix_blocked_mask())
        };
        let mut items_len = 0usize;
        items_overflow.clear();
        let mut base_w_sum = 0.0f64;
        let mut base_wv_sum = 0.0f64;
        for e in src {
            let fam = mod_fam(e.mod_u64);
            if fam == dead_fam || (blk & (1u64 << fam)) == 0 {
                let ns = st.with_added(e.mod_u64);
                let v = eval_cached(&ns);
                if items_len < items_stack.len() {
                    items_stack[items_len] = (e.weight, e.catalyst_mask, v);
                    items_len += 1;
                } else {
                    items_overflow.push((e.weight, e.catalyst_mask, v));
                }
                base_w_sum += e.weight;
                base_wv_sum += e.weight * v;
            }
        }
        let (dst, dst_len) = if side == 0 {
            (&mut cat_p_scored, &mut cat_p_len)
        } else {
            (&mut cat_s_scored, &mut cat_s_len)
        };
        let boost_delta = CATALYST_20Q_WEIGHT_MULT - 1.0;
        for (i, a) in acts.iter().enumerate() {
            if a.kind != act_kind || *dst_len >= dst.len() {
                continue;
            }
            if items_len == 0 {
                dst[*dst_len] = (i, f64::NEG_INFINITY);
                *dst_len += 1;
                continue;
            }
            let cat_bit = CATALYST_SPECS
                .get(a.target_idx.max(0) as usize)
                .map_or(0, |&(b, _)| b);
            let mut tot_w = base_w_sum;
            let mut tot_wv = base_wv_sum;
            if cat_bit != 0 {
                for &(w, mask, v) in &items_stack[..items_len] {
                    if (mask & cat_bit) != 0 {
                        let dw = w * boost_delta;
                        tot_w += dw;
                        tot_wv += dw * v;
                    }
                }
                for &(w, mask, v) in &items_overflow {
                    if (mask & cat_bit) != 0 {
                        let dw = w * boost_delta;
                        tot_w += dw;
                        tot_wv += dw * v;
                    }
                }
            }
            let ev = if tot_w > 0.0 {
                (tot_wv / tot_w) - a.cost_d - base_q50
            } else {
                f64::NEG_INFINITY
            };
            dst[*dst_len] = (i, ev);
            *dst_len += 1;
        }
    }

    let mut ess_scored_stack = [(0usize, 0.0f64); 48];
    let mut ess_scored_len = 0usize;
    let mut ess_scored_overflow: Vec<(usize, f64)> = Vec::new();
    if ess_cnt > ess_limit {
        for (i, a) in acts.iter().enumerate() {
            if matches!(
                a.kind,
                ACT_ESSENCE_RARE
                    | ACT_ESSENCE_RARE_CROSS_P
                    | ACT_ESSENCE_RARE_CROSS_S
                    | ACT_G_ESSENCE
            ) {
                transitions(st, a, meta, pools, pbuf, pbuf2, trans);
                let score = if trans.is_empty() {
                    f64::NEG_INFINITY
                } else {
                    let mut ev = -a.cost_d;
                    for &(p, ns) in trans.iter() {
                        ev += p * eval_cached(&ns);
                    }
                    ev - base_q50
                };
                if ess_scored_overflow.is_empty() && ess_scored_len < ess_scored_stack.len() {
                    ess_scored_stack[ess_scored_len] = (i, score);
                    ess_scored_len += 1;
                } else {
                    if ess_scored_overflow.is_empty() {
                        ess_scored_overflow.extend_from_slice(&ess_scored_stack[..ess_scored_len]);
                    }
                    ess_scored_overflow.push((i, score));
                }
            }
        }
    }

    let mut keep_stack = [true; 128];
    let mut keep_heap: Vec<bool> = if acts.len() > 128 {
        vec![true; acts.len()]
    } else {
        Vec::new()
    };
    let keep: &mut [bool] = if acts.len() > 128 {
        &mut keep_heap[..]
    } else {
        &mut keep_stack[..acts.len()]
    };
    let ess_slice: &mut [(usize, f64)] = if ess_scored_overflow.is_empty() {
        &mut ess_scored_stack[..ess_scored_len]
    } else {
        &mut ess_scored_overflow[..]
    };
    for (scored, limit) in [
        (ess_slice, ess_limit),
        (&mut cat_p_scored[..cat_p_len], cat_limit),
        (&mut cat_s_scored[..cat_s_len], cat_limit),
    ] {
        if scored.len() > limit {
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for &(idx, _) in scored.iter().skip(limit) {
                let is_horror_anchor = matches!(
                    acts[idx].kind,
                    ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S
                ) && pools
                    .caps
                    .essences
                    .get(acts[idx].target_idx.max(0) as usize)
                    .is_some_and(|e| e.fam == FAM_HORROR);
                if !is_horror_anchor {
                    keep[idx] = false;
                }
            }
        }
    }

    let mut w = 0usize;
    for r in 0..acts.len() {
        if keep[r] {
            acts[w] = acts[r];
            w += 1;
        }
    }
    acts.truncate(w);
}

struct MdpActionCtx<'a> {
    pr: &'a SolverPrices,
    rpr: crate::orbs::ResolvedPrices,
    caps: std::borrow::Cow<'a, SlotCapabilities>,
    finishing_cost_div: f64,
    chaos_c: f64,
    state_eval_cache: FastMap<CraftState, f64>,
    eval_cache: FastMap<(u64, u64), f64>,
    feat_buf: [f64; MAX_SLOT_FEATURES],
    pbuf: Vec<(f64, u64)>,
    pbuf2: Vec<(f64, u64)>,
    trans: Vec<(f64, CraftState)>,
}

impl<'a> MdpActionCtx<'a> {
    fn new(meta: &ItemMeta, pr: &'a SolverPrices, pools: &'a ModPools) -> Self {
        let caps = resolve_caps(meta, Some(pools));
        let rpr = crate::orbs::ResolvedPrices::resolve(meta, pr, &caps);
        let finishing_cost_div = compute_finishing_cost(meta, pr).total_div;
        let chaos_c = rpr.chaos.unwrap_or(1.0);
        Self {
            pr,
            rpr,
            caps,
            finishing_cost_div,
            chaos_c,
            state_eval_cache: FastMap::with_capacity(
                8192,
                CraftState::empty().with_rarity(255),
                0.0,
            ),
            eval_cache: FastMap::with_capacity(8192, (u64::MAX, u64::MAX), 0.0),
            feat_buf: [0.0f64; MAX_SLOT_FEATURES],
            pbuf: Vec::with_capacity(28),
            pbuf2: Vec::with_capacity(28),
            trans: Vec::with_capacity(16),
        }
    }
}

fn prune_dynamic_actions_by_gbdt_cached(
    st: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    is_root: bool,
    ctx: &mut MdpActionCtx<'_>,
    acts: &mut Vec<Action>,
) {
    let v = GbdtValuator(bank);
    prune_dynamic_actions_with_valuator(
        st,
        meta,
        ctx.pr,
        ctx.chaos_c,
        ctx.rpr.cpd,
        pools,
        &v,
        ctx.finishing_cost_div,
        Some(&mut ctx.state_eval_cache),
        Some(&mut ctx.eval_cache),
        &mut ctx.feat_buf,
        &mut ctx.pbuf,
        &mut ctx.pbuf2,
        &mut ctx.trans,
        is_root,
        true,
        acts,
    );
}

// =========================================================================
// Canonical MDP Abstraction & True 1c Chaos Transitions
// =========================================================================
#[inline]
fn abstract_mod(m: u64, collapse_s_ilvl: bool) -> u64 {
    let flg = mod_flags(m);
    if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
        return m;
    }
    let f = mod_fam(m);
    if mod_side(m) == 0 {
        if f <= FAM_MINION
            || f == FAM_HORROR
            || f == FAM_CRAFTED_CHASE
            || f == FAM_ELDRA_S
            || f == FAM_DESEC_CB
            || (FAM_FLAT_EV..=FAM_FLAT_ELE).contains(&f)
            || matches!(
                f,
                FAM_PCT_AR_ES
                    | FAM_PCT_EV_ES
                    | FAM_PCT_AR_EV
                    | FAM_PCT_AR_EV_ES
                    | FAM_HYB_ES_FLAT
            )
        {
            if f == FAM_FLAT_ES && mod_tier(m) >= 5 {
                let il = if mod_ilvl(m) < 20 { 8 } else { 35 };
                return pack_mod(0, FAM_FLAT_ES, 6, il, mod_val(m), flg);
            }
            return m;
        }
        let il = if !collapse_s_ilvl {
            mod_ilvl(m)
        } else if mod_ilvl(m) < 45 {
            35
        } else {
            60
        };
        return pack_mod(0, FAM_DEAD_P, 4, il, 0, flg);
    }
    if f == FAM_MINION
        || f == FAM_ES_RECHARGE
        || f == FAM_ALL_RES
        || f == FAM_CRAFTED_CHASE
        || (FAM_HORROR..=FAM_GOOD_INT).contains(&f)
        || (FAM_GOOD_LIFE..=FAM_GOOD_RARITY).contains(&f)
    {
        if collapse_s_ilvl && (flg & FLG_FRAC) == 0 && f != FAM_HORROR && f != FAM_CRAFTED_CHASE {
            return pack_mod(1, f, mod_tier(m), 55, mod_val(m), flg);
        }
        return m;
    }
    let il = if !collapse_s_ilvl {
        mod_ilvl(m)
    } else if (flg & FLG_FRAC) == 0 {
        55
    } else if mod_ilvl(m) < 40 {
        25
    } else {
        55
    };
    pack_mod(1, FAM_DEAD_S, 4, il, 0, flg)
}

#[inline]
pub fn abstract_state(st: &CraftState) -> CraftState {
    let mut has_whittle_target = false;
    let n = st.len as usize;
    for i in 0..n {
        let m = st.mods[i];
        if (mod_flags(m) & (FLG_FRAC | FLG_FM_VEILED)) == 0 && !mod_is_good(m) {
            let il = mod_ilvl(m);
            if il > 0 && il <= 55 {
                has_whittle_target = true;
                break;
            }
        }
    }
    let collapse = !has_whittle_target;
    let mut ns = st.empty_preserving_meta();
    ns.len = st.len;
    for i in 0..n {
        ns.mods[i] = abstract_mod(st.mods[i], collapse);
    }
    ns.sort_in_place();
    ns
}

fn mdp_legal_actions(
    st: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    is_root: bool,
    ctx: &mut MdpActionCtx<'_>,
    out: &mut Vec<Action>,
) {
    crate::orbs::generate_legal_actions_resolved(
        st,
        meta,
        &ctx.rpr,
        Some(pools),
        &ctx.caps,
        crate::orbs::ActionEmitFilter::root(),
        out,
    );
    if meta.corrupted || st.is_unique() || st.is_normal() {
        return;
    }
    if st.is_magic() {
        prune_dynamic_actions_by_gbdt_cached(st, meta, pools, bank, is_root, ctx, out);
        return;
    }
    out.retain(|a| {
        !matches!(
            a.kind,
            ACT_CHAOS_LOOP
                | ACT_ESSENCE_DESEC_CYCLE_P
                | ACT_ESSENCE_DESEC_CYCLE_S
                | ACT_BLAZING_FLUX
                | ACT_CHILLING_FLUX
                | ACT_CRACKLING_FLUX
        )
    });

    let (open_p, open_s) = st.open_ps_for(meta);
    if !is_root {
        if open_p >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_P || (!a.grade_perfect && st.len <= 3));
        }
        if open_s >= 2 {
            out.retain(|a| a.kind != ACT_EXALT_S || (!a.grade_perfect && st.len <= 3));
        }
        // Keep MDP state graph compact: prune symmetric ele-to-ele Fluxes, extra Chaos grades, and low-tier duplicate bones in inner nodes
        let has_reg_chaos = out
            .iter()
            .any(|a| a.kind == ACT_CHAOS_1C && a.target_idx <= 0);
        out.retain(|a| {
            !(has_reg_chaos && a.kind == ACT_CHAOS_1C && a.target_idx > 0)
                && !matches!(
                    a.kind,
                    ACT_BLAZING_FLUX
                        | ACT_CHILLING_FLUX
                        | ACT_CRACKLING_FLUX
                        | ACT_GNAWED_RIB_P
                        | ACT_GNAWED_RIB_S
                        | ACT_LORD_DESEC
                )
        });
    }

    prune_dynamic_actions_by_gbdt_cached(st, meta, pools, bank, is_root, ctx, out);
}

struct MdpScratch {
    pbuf: Vec<(f64, u64)>,
    pbuf2: Vec<(f64, u64)>,
    raw: Vec<(f64, CraftState)>,
}

fn mdp_transitions(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: &ModPools,
    scratch: &mut MdpScratch,
    out: &mut Vec<(f64, CraftState)>,
) {
    out.clear();
    transitions(
        st,
        act,
        meta,
        pools,
        &mut scratch.pbuf,
        &mut scratch.pbuf2,
        &mut scratch.raw,
    );
    for &(p, ns) in &scratch.raw {
        let ans = abstract_state(&ns);
        add_trans(out, p, ans);
    }
    if matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) && out.len() > 48 {
        let mut kept_sum = 0.0f64;
        out.retain(|&(p, _)| {
            if p >= 0.0005 {
                kept_sum += p;
                true
            } else {
                false
            }
        });
        if kept_sum > 0.0 {
            let inv = 1.0 / kept_sum;
            for item in out.iter_mut() {
                item.0 *= inv;
            }
        }
    }
}

// =========================================================================
// Universal 128-Bit Non-Associative Feature Hash + Engine 1: Memoized Depth-N Expectimax
// =========================================================================
/// Effective crafting base floor (in Divines) for terminal valuation:
/// an uncorrupted, unfractured, uncrafted item carrying a `[Desec]` / Veiled mod can always be
/// scrubbed back to a clean undesecrated base via `Chaos Orb` (`1/N` per click -> `N * chaos_c`),
/// so its floor is `(clean_base_floor - expected_scrub_cost).max(0.0)`.
#[inline]
pub(crate) fn effective_base_floor_d_fast(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    chaos_c: f64,
    cpd: f64,
) -> f64 {
    let mut floor = valuator.base_floor_d(st, meta);
    if floor > 0.0 && (st.flags_union() & (FLG_DESEC | FLG_VEILED)) != 0 {
        let unfrac_cnt = (0..(st.len as usize))
            .filter(|&i| (mod_flags(st.mods[i]) & FLG_FRAC) == 0)
            .count()
            .max(1);
        let scrub_d = ((unfrac_cnt as f64) * chaos_c) / cpd;
        floor = (floor - scrub_d).max(0.0);
    }
    floor
}

#[inline]
pub(crate) fn effective_base_floor_d(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    pr: &SolverPrices,
) -> f64 {
    let chaos_c = pr.price_chaos("Chaos Orb").unwrap_or(1.0);
    effective_base_floor_d_fast(st, meta, valuator, chaos_c, pr.effective_cpd())
}

/// Deduct finishing cost from gross value without forcing optional Ring Catalyst spend to drive
/// a positive-value un-catalyzed Ring to `0.00d VENDOR`: a rational player never pays 40× Necrotic
/// Catalyst (~1.1d) on a 0.40d ring, so below the catalyst breakeven (`raw_v < 1.54 * fin`) the
/// ring smoothly retains its un-catalyzed resale floor (`0.35 * raw_v`), while full `fin` is
/// deducted above breakeven. Continuous and strictly monotonic in `raw_v`.
#[inline]
pub(crate) fn apply_finishing_cost_net(raw_v: f64, fin: f64, floor: f64, slot_id: u8) -> f64 {
    let after_fin = if slot_id == SLOT_RING && fin > 0.0 && raw_v > 0.0 {
        (raw_v - fin).max(raw_v * 0.35)
    } else {
        raw_v - fin
    };
    (after_fin.max(floor).max(0.0) * 100.0).round() * 0.01
}

#[inline]
pub fn eval_terminal_net_with_valuator(
    st: &CraftState,
    meta: &ItemMeta,
    valuator: &dyn LeafValuator,
    pr: &SolverPrices,
) -> (f64, f64) {
    let (q30, q50) = valuator.eval_state(st, meta);
    let fin = compute_finishing_cost_for_state(st, meta, pr).total_div;
    let floor = effective_base_floor_d(st, meta, valuator, pr);
    let net_q30 = apply_finishing_cost_net(q30, fin, floor * 0.85, meta.slot_id);
    let net_q50 = apply_finishing_cost_net(q50, fin, floor, meta.slot_id);
    (net_q30, net_q50)
}

#[inline]
pub fn eval_terminal_net(
    st: &CraftState,
    meta: &ItemMeta,
    bank: Option<&GbdtBank>,
    pr: &SolverPrices,
) -> (f64, f64) {
    eval_terminal_net_with_valuator(st, meta, &GbdtValuator(bank), pr)
}

#[inline]
pub(crate) fn eval_feature_hash_and_vec(
    st: &CraftState,
    meta: &ItemMeta,
    include_flags: bool,
    x: &mut [f64; MAX_SLOT_FEATURES],
) -> ((u64, u64), usize) {
    if st.is_chaos_cont() {
        return (
            (
                (1u64 << 63) | (mod_val(st.mods[0]) as u64),
                0xdeadbeefcafebabe,
            ),
            0,
        );
    }
    let len = build_feature_vec_into(st, meta, FeaturizeMode::Projected, x);
    let raw_flg = st.flags_union();
    let has_chase = st.has_crafted_chase();
    let flg = if include_flags || st.is_normal() || st.is_magic() || st.astrid_socketed || has_chase
    {
        ((raw_flg & (FLG_FRAC | FLG_CRAFTED | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) as u64)
            | ((st.rarity as u64) << 8)
            | (if st.is_magic() { 1u64 << 12 } else { 0 })
            | ((st.len as u64) << 13)
            | (if st.astrid_socketed { 1u64 << 18 } else { 0 })
            | (if has_chase { 1u64 << 19 } else { 0 })
    } else {
        0u64
    };
    let mut h1: u64 = 0x243f6a8885a308d3u64 ^ flg.wrapping_mul(0x517cc1b727220a95);
    let mut h2: u64 = 0x13198a2e03707344u64 ^ flg.wrapping_mul(0x94d049bb133111eb);
    // When `include_flags` is true (e.g. LiveSurfaceValuator / SurfaceWithGbdtFallback), mix
    // LiveSurface-sensitive mod families that are NOT uniquely represented in GBDT's 28 base
    // features (`FAM_ES_RECHARGE`, `FAM_ELDRA_S` val=1 vs 2, `FAM_CRAFTED_CHASE`, and root
    // minion-scored tokens) so e.g. `24% ES Recharge (FLG_FRAC)` NEVER collides in `eval_cache`
    // with `FAM_ELDRA_DECOMP (FLG_FRAC)`!
    if include_flags {
        let mut es_rech: u64 = 0;
        let mut eldra_val: u64 = 0;
        let mut crafted_chase: u64 = 0;
        let mut root_min_mask: u64 = 0;
        let mut flat_es_sig: u64 = 0;
        let mut pct_es_sig: u64 = 0;
        let mut ring_as_min_sig: u64 = 0;
        let mut ring_as_ply_sig: u64 = 0;
        let has_horror_bit: u64 = u64::from(st.has_horror());
        let st_len = (st.len as usize).min(st.mods.len());
        for i in 0..st_len {
            let m = st.mods[i];
            match mod_fam(m) {
                FAM_ES_RECHARGE => es_rech = es_rech.wrapping_add(mod_val(m) as u64),
                FAM_ELDRA_S => eldra_val = eldra_val.wrapping_add((mod_val(m) as u64).wrapping_add(1)),
                FAM_CRAFTED_CHASE => {
                    crafted_chase = crafted_chase.wrapping_add((mod_val(m) as u64).wrapping_add(1))
                }
                FAM_FLAT_ES if meta.base_es == 0 => {
                    flat_es_sig = flat_es_sig.wrapping_add(mod_val(m) as u64);
                }
                FAM_PCT_ES if meta.base_es == 0 => {
                    pct_es_sig = pct_es_sig.wrapping_add(mod_val(m) as u64);
                }
                FAM_ATK_SPEED if meta.slot_id == SLOT_RING => {
                    let mv = mod_val(m) as u64;
                    if mv <= 4 {
                        ring_as_min_sig = ring_as_min_sig.wrapping_add(mv.wrapping_add(1));
                    } else {
                        ring_as_ply_sig = ring_as_ply_sig.wrapping_add(mv);
                    }
                }
                _ => {}
            }
        }
        for (ri, &(rtok, rscore)) in meta.root_mod_minion_scores.iter().enumerate() {
            if rscore <= 0.0 || rtok == 0 {
                continue;
            }
            let r_side = mod_side(rtok);
            let r_fam = mod_fam(rtok);
            let r_val = mod_val(rtok);
            let is_dead_fam = r_fam == FAM_DEAD_P || r_fam == FAM_DEAD_S;
            if st.mods[..st_len].iter().any(|&m| {
                m == rtok
                    || (mod_side(m) == r_side
                        && mod_fam(m) == r_fam
                        && mod_val(m) == r_val
                        && (!is_dead_fam
                            || (mod_tier(m) == mod_tier(rtok) && mod_ilvl(m) == mod_ilvl(rtok))))
            }) {
                root_min_mask |= 1u64 << (ri & 63);
            }
        }
        let extra_sig = es_rech
            | (eldra_val << 16)
            | (crafted_chase << 32)
            | (root_min_mask << 48);
        if extra_sig != 0 {
            h1 = (h1.rotate_left(13) ^ extra_sig.wrapping_mul(0xbf58476d1ce4e5b9))
                .wrapping_mul(0x517cc1b727220a95);
            h2 = (h2.rotate_left(19) ^ extra_sig.wrapping_mul(0x94d049bb133111eb))
                .wrapping_mul(0x9e3779b97f4a7c15);
        }
        let extra_sig2 = (has_horror_bit)
            | ((flat_es_sig & 0xFFFF) << 1)
            | ((pct_es_sig & 0xFFFF) << 17)
            | ((ring_as_min_sig & 0xFFFF) << 33)
            | ((ring_as_ply_sig & 0x7FFF) << 49);
        if extra_sig2 != 0 {
            h1 = (h1.rotate_left(7) ^ extra_sig2.wrapping_mul(0x94d049bb133111eb))
                .wrapping_mul(0x517cc1b727220a95);
            h2 = (h2.rotate_left(23) ^ extra_sig2.wrapping_mul(0xbf58476d1ce4e5b9))
                .wrapping_mul(0x9e3779b97f4a7c15);
        }
    }
    let eff_len = len.max(N_BASE_FEATURES);
    for (i, &val) in x.iter().enumerate().take(eff_len) {
        let bits = if val.is_finite() {
            (val * 100.0).round() as i64 as u64
        } else {
            0
        };
        if bits != 0 {
            let mut z = bits
                .wrapping_add(((i as u64).wrapping_add(1)).wrapping_mul(0x9e3779b97f4a7c15));
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^= z >> 31;
            h1 = (h1.rotate_left(11) ^ z).wrapping_mul(0x517cc1b727220a95);
            h2 = (h2.rotate_left(17)
                ^ z.wrapping_add((i as u64).wrapping_mul(0xbf58476d1ce4e5b9)))
            .wrapping_mul(0x9e3779b97f4a7c15);
        }
    }
    ((h1 ^ (h1 >> 32), h2 ^ (h2 >> 32)), eff_len)
}

#[inline]
pub(crate) fn eval_feature_hash(st: &CraftState, meta: &ItemMeta) -> (u64, u64) {
    let mut x = [0.0f64; MAX_SLOT_FEATURES];
    eval_feature_hash_and_vec(st, meta, true, &mut x).0
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct ExpKey {
    st: CraftState,
    d: u8,
}

impl ExpKey {
    #[inline]
    fn hash(&self) -> u64 {
        (self.st.fx_hash() ^ ((self.d as u64).wrapping_mul(0x9e3779b97f4a7c15)))
            .wrapping_mul(0x517cc1b727220a95)
    }
}

type UnveilCacheKey = (u64, u64, u64, u8, bool, u8, Option<usize>);
type UnveilCache = HashMap<UnveilCacheKey, Vec<(f64, u64)>>;

struct ExpectimaxEngine<'a> {
    meta: ItemMeta,
    pr: &'a SolverPrices,
    rpr: crate::orbs::ResolvedPrices,
    caps: std::borrow::Cow<'a, SlotCapabilities>,
    pools: &'a ModPools,
    valuator: &'a dyn LeafValuator,
    risk: SolverRiskConfig,
    finishing_cost_div: f64,
    chaos_c_floor: f64,
    /// True when the search root is a Normal (`0`-mod) base so nested Magic->Regal subtrees
    /// don't expand all 40 Regal outcomes at `d=1` on top of Transmute fanout.
    root_is_normal: bool,
    /// When the search root is a clean unfractured `P_max/(S_max-1)` or `(P_max-1)/S_max` item with a
    /// cycle scrubber on the almost-full side, allow `ACT_HIDE_2X_P/S` on that side at inner nodes
    /// (after a side-filling Exalt) without blowing up full `3P/3S` or `2`-open-slot items.
    allow_inner_hide_2x_side: Option<u8>,
    /// Bitmask of top-ranked `caps.essences` indices allowed for `ACT_ESSENCE_RARE` at inner nodes (`u128::MAX` = all).
    inner_rare_essence_mask: u128,
    /// Bitmask of top-ranked `caps.essences` indices allowed for `ACT_G_ESSENCE` at inner nodes (`u128::MAX` = all).
    inner_greater_essence_mask: u128,
    state_eval_cache: FastMap<CraftState, f64>,
    eval_cache: FastMap<(u64, u64), f64>,
    unveil_cache: UnveilCache,
    memo: FastMap<ExpKey, (f64, Action)>,
    /// Reusable per-ply scratch buffers (max depth <= 4 -> eliminates ~26k heap alloc/frees per solve!).
    scratch_acts: Vec<Vec<Action>>,
    scratch_pbuf: Vec<Vec<(f64, u64)>>,
    scratch_trans: Vec<Vec<(f64, CraftState)>>,
    /// Reusable leaf feature buffer (avoids 2KB stack zero-init per `eval_q50` call).
    scratch_feat: [f64; MAX_SLOT_FEATURES],
    /// Reusable scratch buffers for `eval_essence_desec_cycle` (zero per-call heap allocations).
    scratch_unveil_buf: Vec<(f64, u64)>,
    scratch_cycle_scored: Vec<(f64, u64, f64, CraftState)>,
    scratch_tok_val_cache: Vec<(u64, f64)>,
}

impl<'a> ExpectimaxEngine<'a> {
    #[inline]
    fn eval_q50(&mut self, st: &CraftState) -> f64 {
        let sh = st.fx_hash();
        if let Some(&v) = self.state_eval_cache.get(*st, sh) {
            return v;
        }
        let (fh, len) = eval_feature_hash_and_vec(
            st,
            &self.meta,
            self.valuator.uses_flags_in_eval(),
            &mut self.scratch_feat,
        );
        let p50 = if let Some(&v) = self.eval_cache.get(fh, fh.0) {
            v
        } else {
            let raw_q50 = self
                .valuator
                .eval_q50_with_features(st, &self.meta, &self.scratch_feat, len);
            let floor = effective_base_floor_d_fast(
                st,
                &self.meta,
                self.valuator,
                self.chaos_c_floor,
                self.rpr.cpd,
            );
            let eff_fin = if st.astrid_socketed || st.has_crafted_chase() {
                compute_finishing_cost_for_state(st, &self.meta, self.pr).total_div
            } else {
                self.finishing_cost_div
            };
            let net_q50 = apply_finishing_cost_net(raw_q50, eff_fin, floor, self.meta.slot_id);
            self.eval_cache.insert(fh, fh.0, net_q50, |k| k.0);
            net_q50
        };
        self.state_eval_cache.insert(*st, sh, p50, |k| k.fx_hash());
        p50
    }

    /// Ensure `(blk, bg_key, other_archetype_mask, side, echo, min_ilvl, lord_idx)` is populated in
    /// `self.unveil_cache` using exact valuator-backed Well of Souls ranking (`eval_q50(&base.with_added(tok))`).
    ///
    /// Keeping the active side's full `blk` + exact `poe2db` `blocked_group_ids` PLUS the opposite
    /// side's build-archetype bits (`Minion`/`Spell`/`Melee`/`Proj`/`Horror`/`MS`) preserves full
    /// build-context sensitivity while cutting redundant inner-tree GBDT unveil rescorings by ~10x.
    fn ensure_unveil_cached(
        &mut self,
        base: &CraftState,
        side: u8,
        echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
    ) -> UnveilCacheKey {
        const ARCHETYPE_MASK: u64 = (1u64 << FAM_MINION)
            | (1u64 << FAM_SPELL_LVL)
            | (1u64 << FAM_MELEE_LVL)
            | (1u64 << FAM_PROJ_LVL)
            | (1u64 << FAM_HORROR)
            | (1u64 << FAM_CRAFTED_CHASE)
            | (1u64 << FAM_MS);
        let p_blk = base.prefix_blocked_mask_for(self.meta.slot_id);
        let s_blk = base.suffix_blocked_mask();
        let (blk, other_arch) = if side == 0 {
            (p_blk, s_blk & ARCHETYPE_MASK)
        } else {
            (s_blk, p_blk & ARCHETYPE_MASK)
        };
        let (mut bg, bgn) = self.pools.blocked_group_ids(base, &self.meta, side);
        bg[..bgn].sort_unstable();
        let mut bg_key = 0u64;
        for (i, &gid) in bg[..bgn.min(4)].iter().enumerate() {
            bg_key |= (gid as u64) << (i * 16);
        }
        let key = (blk, bg_key, other_arch, side, echo, min_ilvl, lord_idx);
        if !self.unveil_cache.contains_key(&key) {
            let pools = self.pools;
            let meta = self.meta;
            let mut v = Vec::with_capacity(28);
            pools.unveil_outcomes_with_scorer(
                side,
                blk,
                &bg[..bgn],
                &meta,
                echo,
                min_ilvl,
                lord_idx,
                |tok| self.eval_q50(&base.with_added(tok)),
                &mut v,
            );
            self.unveil_cache.insert(key, v);
        }
        key
    }

    /// Copy cached valuator-backed Well of Souls unveil outcomes into `out` (zero per-call `Vec` allocation).
    fn unveil_outcomes_into(
        &mut self,
        base: &CraftState,
        side: u8,
        echo: bool,
        min_ilvl: u8,
        lord_idx: Option<usize>,
        out: &mut Vec<(f64, u64)>,
    ) {
        let key = self.ensure_unveil_cached(base, side, echo, min_ilvl, lord_idx);
        out.clear();
        if let Some(src) = self.unveil_cache.get(&key) {
            out.extend_from_slice(src);
        }
    }

    /// Cached transitions for `ACT_UNVEIL_NO_ECHO` / `ACT_UNVEIL_ECHO` using exact valuator-backed
    /// Well of Souls ranking over `(base, side, echo, min_ilvl, lord_idx)`.
    fn transitions_cached(
        &mut self,
        st: &CraftState,
        act: &Action,
        pbuf: &mut Vec<(f64, u64)>,
        pbuf2: &mut Vec<(f64, u64)>,
        out: &mut Vec<(f64, CraftState)>,
    ) {
        if matches!(act.kind, ACT_UNVEIL_NO_ECHO | ACT_UNVEIL_ECHO) {
            out.clear();
            let Some(v_idx) =
                (0..(st.len as usize)).find(|&i| (mod_flags(st.mods[i]) & FLG_VEILED) != 0)
            else {
                return;
            };
            let vm = st.mods[v_idx];
            let base = st.with_removed(v_idx);
            let side = mod_side(vm);
            let (min_ilvl, lord_idx) = match mod_fam(vm) {
                FAM_DESEC_VEIL_ANC_P | FAM_DESEC_VEIL_ANC_S => (40u8, None),
                FAM_LORD_ULAMAN_VEIL => (0u8, Some(0usize)),
                FAM_LORD_AMANAMU_VEIL => (0u8, Some(1usize)),
                FAM_LORD_KURGAL_VEIL => (0u8, Some(2usize)),
                _ => (0u8, None),
            };
            let echo = act.kind == ACT_UNVEIL_ECHO;
            let key = self.ensure_unveil_cached(&base, side, echo, min_ilvl, lord_idx);
            if let Some(outcomes) = self.unveil_cache.get(&key) {
                for &(pr, tok) in outcomes {
                    if pr > 1e-12 {
                        out.push((pr, base.with_added(tok)));
                    }
                }
            }
            return;
        }
        transitions(st, act, &self.meta, self.pools, pbuf, pbuf2, out);
    }

    /// Exact `~10µs` closed-form Pandora's Box optimal-stopping evaluator for the Double-Fracture
    /// Essence-Desecration Cycle ("Free Omen of Light" Loop) on `side` (`0`=Prefix, `1`=Suffix).
    ///
    /// Evaluates over `bone ∈ {Preserved, Ancient (ilvl >= 40)}` and
    /// `lord ∈ {None, Ulaman/Amanamu/Kurgal (Weapon/Quiver/Jewellery)}` without recursion,
    /// returning the highest-EV legal cycle plan with `P_hit >= 0.02`.
    fn eval_essence_desec_cycle(
        &mut self,
        st: &CraftState,
        side: u8,
        need_keep_list: bool,
    ) -> Option<EssenceDesecCyclePlan> {
        let (lone_idx, lone_is_desec) =
            crate::orbs::find_essence_desec_cycle_target(st, &self.meta, side)?;
        let has_pool = !self.caps.from_poe2db
            || if side == 0 {
                self.caps.has_desecrated_p || !self.pools.p0.is_empty()
            } else {
                self.caps.has_desecrated_s || !self.pools.s0.is_empty()
            };
        if !has_pool {
            return None;
        }
        let (ess_idx, ess_c) = {
            let (ess_entry, ess_c) = crate::orbs::cheapest_cycle_essence_resolved(
                st,
                &self.meta,
                side,
                lone_idx,
                lone_is_desec,
                &self.caps,
                &self.rpr,
            )?;
            let idx = self.caps.cycle_essences[side as usize]
                .iter()
                .position(|e| std::ptr::eq(e, ess_entry))
                .unwrap_or(0);
            (idx, ess_c)
        };
        let necro_c = if side == 0 {
            self.rpr.sin_necro?
        } else {
            self.rpr.dex_necro?
        };
        let cpd = self.rpr.cpd;
        let ess_d = ess_c / cpd;
        let (pres_nm, anc_nm, _) = crate::orbs::slot_bone_names(self.meta.slot_id);
        let cat = slot_category(self.meta.slot_id);

        // Stack-allocated candidate `(bone_name, bone_c, min_ilvl, lord_idx, lord_c)` array (max 5).
        let mut variants: [(&'static str, f64, u8, Option<usize>, f64); 6] =
            [("", 0.0, 0, None, 0.0); 6];
        let mut n_variants = 0usize;
        if !pres_nm.is_empty()
            && let Some(bc) = self.rpr.bone_pres
        {
            variants[n_variants] = (pres_nm, bc, 0u8, None, 0.0);
            n_variants += 1;
            if matches!(cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY) {
                for (li, &lord_opt) in self.rpr.lord_omens.iter().enumerate() {
                    let has_lord_pool = if side == 0 {
                        !self.pools.desec_p_lords[li].is_empty()
                    } else {
                        !self.pools.desec_s_lords[li].is_empty()
                    };
                    if has_lord_pool
                        && let Some(lc) = lord_opt
                    {
                        variants[n_variants] = (pres_nm, bc, 0u8, Some(li), lc);
                        n_variants += 1;
                    }
                }
            }
        }
        if self.meta.ilvl >= 40
            && !anc_nm.is_empty()
            && let Some(ac) = self.rpr.bone_anc
        {
            variants[n_variants] = (anc_nm, ac, 40u8, None, 0.0);
            n_variants += 1;
        }
        if n_variants == 0 {
            return None;
        }

        let cur_val = self.eval_q50(st);
        let opp_side = 1u8 - side;
        let base = st.with_removed(lone_idx);
        let has_opp_finisher = !self.meta.corrupted
            && !self.caps.essences.is_empty()
            && (0..(base.len as usize))
                .filter(|&i| (mod_flags(base.mods[i]) & FLG_CRAFTED) != 0)
                .count()
                < (base.eff_crafted_mod_cap(&self.meta) as usize)
            && (0..(base.len as usize)).any(|i| {
                mod_side(base.mods[i]) == opp_side && (mod_flags(base.mods[i]) & FLG_FRAC) == 0
            })
            && self.caps.essences.iter().enumerate().any(|(ei, ess)| {
                ess.is_perfect
                    && ess.side == opp_side
                    && !ess.name.eq_ignore_ascii_case("Essence of the Breach")
                    && (ess.fam == FAM_HORROR || is_chase_family(ess.fam))
                    && self.rpr.essences.get(ei).copied().flatten().is_some()
                    && !(0..(base.len as usize)).any(|i| {
                        mod_side(base.mods[i]) == opp_side
                            && mod_fams_collide(mod_fam(base.mods[i]), ess.fam)
                    })
            });
        let base_stop_val = if has_opp_finisher {
            self.eval_post_cycle_finisher(st, opp_side)
        } else {
            cur_val
        };

        let mut best_plan: Option<EssenceDesecCyclePlan> = None;
        let mut unveil_buf = std::mem::take(&mut self.scratch_unveil_buf);
        let mut scored = std::mem::take(&mut self.scratch_cycle_scored);
        let mut tok_val_cache = std::mem::take(&mut self.scratch_tok_val_cache);
        tok_val_cache.clear();

        for &(bone_name, bone_c, min_ilvl, lord_idx, lord_c) in &variants[..n_variants] {
            self.unveil_outcomes_into(&base, side, false, min_ilvl, lord_idx, &mut unveil_buf);
            if unveil_buf.is_empty() {
                continue;
            }

            let c_cyc = (ess_c + necro_c + bone_c + lord_c) / cpd;
            if !c_cyc.is_finite() || c_cyc <= 0.0 {
                continue;
            }
            let c_first = if lone_is_desec {
                c_cyc
            } else {
                (c_cyc - ess_d).max(1e-4)
            };

            scored.clear();
            for &(p_i, tok_i) in &unveil_buf {
                if p_i <= 1e-12 {
                    continue;
                }
                let ns_i = base.with_added(tok_i);
                let v_i = if has_opp_finisher && mod_is_good_for_slot(tok_i, self.meta.slot_id) {
                    if let Some(&(_, cached_v)) = tok_val_cache.iter().find(|&&(k, _)| k == tok_i) {
                        cached_v
                    } else {
                        let v = self.eval_post_cycle_finisher(&ns_i, opp_side);
                        tok_val_cache.push((tok_i, v));
                        v
                    }
                } else {
                    self.eval_q50(&ns_i)
                };
                scored.push((p_i, tok_i, v_i, ns_i));
            }
            if scored.is_empty() {
                continue;
            }
            scored.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.1.cmp(&b.1)));

            let min_loop_v = base_stop_val.max(cur_val).max(0.0);
            let mut sum_p = 0.0f64;
            let mut sum_pv = 0.0f64;
            let mut best_v_loop = f64::NEG_INFINITY;
            let mut best_k = 0usize;
            let mut best_p_hit = 0.0f64;
            for (idx, &(p_i, _, v_i, _)) in scored.iter().enumerate() {
                if v_i <= min_loop_v {
                    break;
                }
                sum_p += p_i;
                sum_pv += p_i * v_i;
                if sum_p >= 0.02 {
                    let v_loop = (sum_pv - c_cyc) / sum_p;
                    if v_loop > min_loop_v && v_i > v_loop && v_loop > best_v_loop {
                        best_v_loop = v_loop;
                        best_k = idx + 1;
                        best_p_hit = sum_p;
                    }
                }
            }
            if best_k == 0 || !best_v_loop.is_finite() {
                continue;
            }
            if !lone_is_desec && best_p_hit >= 0.999 {
                continue;
            }
            let v_start = if lone_is_desec {
                best_v_loop
            } else {
                best_v_loop + ess_d
            };
            let p_hit_clamped = best_p_hit.clamp(0.02, 1.0);
            let expected_cycles = 1.0 / p_hit_clamped;
            let expected_total_spend_d = c_first + (expected_cycles - 1.0).max(0.0) * c_cyc;
            let click_friction_d = self.risk.click_friction_div(cpd);
            let min_gain_d = self.risk.min_actionable_gain_div(cpd);
            let sigma_spend = c_cyc * (1.0 - p_hit_clamped).max(0.0).sqrt() / p_hit_clamped;
            let ce_ev_d = v_start
                - self.risk.risk_aversion_lambda * sigma_spend
                - (click_friction_d * expected_cycles);
            if ce_ev_d <= base_stop_val.max(cur_val) + min_gain_d {
                continue;
            }
            let is_better = match &best_plan {
                None => true,
                Some(prev) => ce_ev_d > prev.ce_ev_d + 1e-9,
            };
            if is_better {
                let keep_outcomes = if need_keep_list {
                    scored
                        .iter()
                        .take(best_k)
                        .map(|&(p_i, tok_i, v_i, ns_i)| {
                            (p_i, tok_i, v_i, projected_es(&ns_i, &self.meta, false))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                best_plan = Some(EssenceDesecCyclePlan {
                    side,
                    lone_idx,
                    essence_name: self.caps.cycle_essences[side as usize][ess_idx].name.clone(),
                    bone_name,
                    lord_idx,
                    first_step_needs_essence: lone_is_desec,
                    first_cycle_cost_d: c_first,
                    v_loop_d: best_v_loop,
                    optimal_ev_d: v_start,
                    p_hit: p_hit_clamped,
                    miss_prob: (1.0 - p_hit_clamped).max(0.0),
                    expected_cycles,
                    expected_total_spend_d,
                    std_spend_d: sigma_spend,
                    ce_ev_d,
                    keep_outcomes,
                });
            }
        }
        self.scratch_unveil_buf = unveil_buf;
        self.scratch_cycle_scored = scored;
        self.scratch_tok_val_cache = tok_val_cache;
        best_plan
    }

    /// Value a post-cycle state `st` including any legal, zero-recursion 1-step opposite-side anchor
    /// Perfect/Corrupted Essence or Alloy finisher (e.g. `Essence of Horror` after finishing a
    /// 2-fractured Prefix Essence-Desecration Cycle on 2S Gloves/Boots, or `Perfect Essence of Battle`
    /// / `Sovereign Alloy` on Weapons, or `Perfect Essence of Sorcery` on Wands/Staves).
    fn eval_post_cycle_finisher(&mut self, st: &CraftState, opp_side: u8) -> f64 {
        let mut best = self.eval_q50(st);
        if self.caps.essences.is_empty() || self.meta.corrupted {
            return best;
        }
        let crafted_cap = st.eff_crafted_mod_cap(&self.meta);
        let crafted_cnt = (0..(st.len as usize))
            .filter(|&i| (mod_flags(st.mods[i]) & FLG_CRAFTED) != 0)
            .count() as u8;
        if crafted_cnt >= crafted_cap {
            return best;
        }
        let (open_p, open_s) = st.open_ps_for(&self.meta);
        let open_opp = if opp_side == 0 { open_p } else { open_s };
        let mut opp_unfrac = [0usize; 6];
        let mut opp_unfrac_cnt = 0usize;
        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            if mod_side(m) == opp_side && (mod_flags(m) & FLG_FRAC) == 0 {
                opp_unfrac[opp_unfrac_cnt] = i;
                opp_unfrac_cnt += 1;
            }
        }
        if opp_unfrac_cnt == 0 {
            return best;
        }
        let cpd = self.rpr.cpd;
        let omen_c_opt = if open_opp > 0 {
            if opp_side == 0 {
                self.rpr.sin_cryst
            } else {
                self.rpr.dex_cryst
            }
        } else {
            Some(0.0)
        };
        let Some(omen_c) = omen_c_opt else {
            return best;
        };
        let inv_n = 1.0 / (opp_unfrac_cnt as f64);
        let is_fractured_or_fm_veiled =
            self.meta.fractured_item || (st.flags_union() & (FLG_FRAC | FLG_FM_VEILED)) != 0;
        let n_ess = self.caps.essences.len();
        for ei in 0..n_ess {
            let (side, fam, tier, ilvl, val, is_perfect, is_breach) = {
                let ess = &self.caps.essences[ei];
                (
                    ess.side,
                    ess.fam,
                    ess.tier,
                    ess.ilvl,
                    ess.val,
                    ess.is_perfect,
                    ess.name.eq_ignore_ascii_case("Essence of the Breach"),
                )
            };
            if !is_perfect
                || side != opp_side
                || (is_breach && is_fractured_or_fm_veiled)
                || !(fam == FAM_HORROR || is_chase_family(fam))
            {
                continue;
            }
            let Some(ess_c) = self.rpr.essences.get(ei).copied().flatten() else {
                continue;
            };
            let already_has = (0..(st.len as usize)).any(|i| {
                mod_side(st.mods[i]) == opp_side && mod_fams_collide(mod_fam(st.mods[i]), fam)
            });
            if already_has {
                continue;
            }
            let tok = pack_mod(side, fam, tier, ilvl, val, FLG_CRAFTED);
            let mut ev = -((ess_c + omen_c) / cpd);
            for &idx in &opp_unfrac[..opp_unfrac_cnt] {
                let ns = st.with_replaced(idx, tok);
                ev += inv_n * self.eval_q50(&ns);
            }
            if ev > best {
                best = ev;
            }
        }
        best
    }

    /// Leaf evaluator that preserves the exact O(1) Double-Fracture Essence-Desecration Cycle
    /// continuation whenever `st` has `max_side - 1` fractured mods on a full side (e.g. immediately
    /// after `ACT_HIDE_2X_P/S` or `ACT_UNVEIL_FM` reveal at depth 0/1!).
    #[inline]
    fn eval_leaf_with_cycle(&mut self, st: &CraftState) -> f64 {
        let flg = st.flags_union();
        if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
            return self.solve(*st, 0).0;
        }
        if (flg & FLG_FRAC) != 0
            && st.is_rare()
            && !self.meta.corrupted
            && slot_category(self.meta.slot_id) != CAT_JEWEL
            && (crate::orbs::find_essence_desec_cycle_target(st, &self.meta, 0).is_some()
                || crate::orbs::find_essence_desec_cycle_target(st, &self.meta, 1).is_some())
        {
            return self.solve(*st, 0).0;
        }
        self.eval_q50(st)
    }

    fn solve(&mut self, st: CraftState, d: u8) -> (f64, Action) {
        let stop_act = Action::stop();
        if st.is_chaos_cont() {
            return (self.eval_q50(&st), stop_act);
        }
        if d == 0 {
            // Terminal auto-reveal: an unrevealed Forgemark/Bloodmark or Desecration veil costs 0c to reveal
            // and has 0 stats while veiled — resolve its expected unveiled value instead of valuing the placeholder as 0!
            let flg = st.flags_union();
            if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                let ek = ExpKey { st, d: 0 };
                let eh = ek.hash();
                if let Some(&res) = self.memo.get(ek, eh) {
                    return res;
                }
                let reveal_act = Action {
                    kind: if (flg & FLG_VEILED) != 0 {
                        ACT_UNVEIL_NO_ECHO
                    } else {
                        ACT_UNVEIL_FM
                    },
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: 0.0,
                };
                let mut pbuf = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
                let mut pbuf2 = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
                let mut trans = self.scratch_trans.pop().unwrap_or_else(|| Vec::with_capacity(32));
                self.transitions_cached(&st, &reveal_act, &mut pbuf, &mut pbuf2, &mut trans);
                let res_opt = if !trans.is_empty() {
                    let mut ev = 0.0f64;
                    let is_fm_reveal = reveal_act.kind == ACT_UNVEIL_FM;
                    for &(pr, ns) in &trans {
                        ev += pr
                            * if is_fm_reveal {
                                self.eval_leaf_with_cycle(&ns)
                            } else {
                                self.eval_q50(&ns)
                            };
                    }
                    Some((ev, reveal_act))
                } else {
                    None
                };
                self.scratch_pbuf.push(pbuf);
                self.scratch_pbuf.push(pbuf2);
                self.scratch_trans.push(trans);
                if let Some(res) = res_opt {
                    self.memo.insert(ek, eh, res, |k| k.hash());
                    return res;
                }
            }
            // Fast O(1) leaf continuation for Double-Fracture Essence-Desecration Cycle
            // (e.g. immediately after `ACT_HIDE_2X_P/S` reveals 2 fractured mods on a full side!).
            let leaf_val = self.eval_q50(&st);
            if st.is_rare()
                && !self.meta.corrupted
                && (flg & FLG_FRAC) != 0
                && slot_category(self.meta.slot_id) != CAT_JEWEL
            {
                let t0 = crate::orbs::find_essence_desec_cycle_target(&st, &self.meta, 0);
                let t1 = crate::orbs::find_essence_desec_cycle_target(&st, &self.meta, 1);
                if t0.is_some() || t1.is_some() {
                    let ek = ExpKey { st, d: 0 };
                    let eh = ek.hash();
                    if let Some(&res) = self.memo.get(ek, eh) {
                        return res;
                    }
                    let mut best_v = leaf_val;
                    let mut best_a = stop_act;
                    let min_gain_d = self.risk.min_actionable_gain_div(self.pr.effective_cpd());
                    for (side, tgt) in [(0u8, t0), (1u8, t1)] {
                        if let Some((lone_idx, _)) = tgt
                            && let Some(plan) = self.eval_essence_desec_cycle(&st, side, false)
                            && plan.p_hit >= 0.02
                            && plan.ce_ev_d > best_v + min_gain_d
                        {
                            best_v = plan.ce_ev_d;
                            best_a = Action {
                                kind: if side == 0 {
                                    ACT_ESSENCE_DESEC_CYCLE_P
                                } else {
                                    ACT_ESSENCE_DESEC_CYCLE_S
                                },
                                grade_perfect: plan.bone_name.starts_with("Ancient "),
                                target_idx: lone_idx as i8,
                                cost_d: plan.first_cycle_cost_d,
                            };
                        }
                    }
                    let res = (best_v, best_a);
                    self.memo.insert(ek, eh, res, |k| k.hash());
                    return res;
                }
            }
            return (leaf_val, stop_act);
        }
        let ek = ExpKey { st, d };
        let eh = ek.hash();
        if let Some(&res) = self.memo.get(ek, eh) {
            return res;
        }

        let flg_cur = st.flags_union();
        let must_resolve_veil =
            !self.meta.corrupted && !st.is_unique() && (flg_cur & (FLG_VEILED | FLG_FM_VEILED)) != 0;
        let cur_eval = self.eval_q50(&st);
        let mut best_v = if must_resolve_veil {
            f64::NEG_INFINITY
        } else {
            cur_eval
        };
        let mut best_a = stop_act;

        let mut acts = self.scratch_acts.pop().unwrap_or_else(|| Vec::with_capacity(20));
        let filter = crate::orbs::ActionEmitFilter::inner(
            d,
            cur_eval,
            self.allow_inner_hide_2x_side,
            self.inner_rare_essence_mask,
            self.inner_greater_essence_mask,
        );
        crate::orbs::generate_legal_actions_resolved(
            &st,
            &self.meta,
            &self.rpr,
            Some(self.pools),
            &self.caps,
            filter,
            &mut acts,
        );
        let mut pbuf = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
        let mut pbuf2 = self.scratch_pbuf.pop().unwrap_or_else(|| Vec::with_capacity(28));
        let mut trans = self.scratch_trans.pop().unwrap_or_else(|| Vec::with_capacity(64));

        prune_dynamic_actions_with_valuator(
            &st,
            &self.meta,
            self.pr,
            self.chaos_c_floor,
            self.rpr.cpd,
            self.pools,
            self.valuator,
            self.finishing_cost_div,
            Some(&mut self.state_eval_cache),
            Some(&mut self.eval_cache),
            &mut self.scratch_feat,
            &mut pbuf,
            &mut pbuf2,
            &mut trans,
            false,
            d >= 2,
            &mut acts,
        );

        for &act in &acts {
            if act.kind == ACT_STOP {
                continue;
            }
            // Exact closed-form Double-Fracture Essence-Desecration Cycle (<15µs, zero recursion!)
            if matches!(
                act.kind,
                ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
            ) {
                let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
                if let Some(plan) = self.eval_essence_desec_cycle(&st, side, false)
                    && plan.p_hit >= 0.02
                    && plan.ce_ev_d > best_v + 1e-6
                {
                    best_v = plan.ce_ev_d;
                    best_a = Action {
                        kind: act.kind,
                        grade_perfect: false,
                        target_idx: plan.lone_idx as i8,
                        cost_d: plan.first_cycle_cost_d,
                    };
                }
                continue;
            }
            let next_d = d - 1;
            // Exact optimal stopping for Omen of Abyssal Echoes over single-roll D_3:
            // EV_echo = sum_{i in D_3} p_i * max(V(i), EV_no_echo) - cost_echo
            // (guaranteed EV_echo + cost_echo >= EV_no_echo for ANY pool & valuator!).
            if act.kind == ACT_UNVEIL_ECHO {
                let no_echo_act = Action {
                    kind: ACT_UNVEIL_NO_ECHO,
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: 0.0,
                };
                self.transitions_cached(&st, &no_echo_act, &mut pbuf, &mut pbuf2, &mut trans);
                if trans.is_empty() {
                    continue;
                }
                let echo_max_rec = if next_d == 0 {
                    0usize
                } else if d >= 3 {
                    3usize
                } else if d >= 2 {
                    if trans.len() > 16 || st.len <= 2 { 3usize } else { 4usize }
                } else {
                    trans.len()
                };
                if echo_max_rec > 0 && trans.len() > echo_max_rec {
                    trans.sort_by(|a, b| {
                        state_chase_priority(&b.1)
                            .cmp(&state_chase_priority(&a.1))
                            .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                    });
                }
                let mut d3_stack = [(0.0f64, 0.0f64); 64];
                let mut d3_len = 0usize;
                let mut d3_overflow: Vec<(f64, f64)> = Vec::new();
                let mut ev_no_echo = 0.0f64;
                for (i, &(pr, ns)) in trans.iter().enumerate() {
                    let sv = if next_d == 0 || i >= echo_max_rec {
                        if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                            self.solve(ns, 0).0
                        } else {
                            self.eval_q50(&ns)
                        }
                    } else {
                        self.solve(ns, next_d).0
                    };
                    if d3_overflow.is_empty() && d3_len < d3_stack.len() {
                        d3_stack[d3_len] = (pr, sv);
                        d3_len += 1;
                    } else {
                        if d3_overflow.is_empty() {
                            d3_overflow.extend_from_slice(&d3_stack[..d3_len]);
                        }
                        d3_overflow.push((pr, sv));
                    }
                    ev_no_echo += pr * sv;
                }
                let mut ev = -act.cost_d;
                let d3_slice: &[(f64, f64)] = if d3_overflow.is_empty() {
                    &d3_stack[..d3_len]
                } else {
                    &d3_overflow[..]
                };
                for &(pr, sv) in d3_slice {
                    ev += pr * sv.max(ev_no_echo);
                }
                if ev > best_v + 1e-6 {
                    best_v = ev;
                    best_a = act;
                }
                continue;
            }
            self.transitions_cached(&st, &act, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                continue;
            }
            let is_hide_2x = matches!(act.kind, ACT_HIDE_2X_P | ACT_HIDE_2X_S);
            let eff_next_d = if is_hide_2x {
                // 2x Forgemark reveals & fractures 2 mods immediately; leaf O(1) Essence-Desec Cycle
                // captures its exact continuation without expanding 80 subtrees at inner nodes!
                0
            } else {
                next_d
            };
            let mut ev = -act.cost_d;
            if eff_next_d == 0 {
                for &(pr, ns) in &trans {
                    let sv = if is_hide_2x {
                        self.eval_leaf_with_cycle(&ns)
                    } else if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                        self.solve(ns, 0).0
                    } else {
                        self.eval_q50(&ns)
                    };
                    ev += pr * sv;
                }
            } else {
                // Keep exact probabilities across ALL outcomes: recurse into the top-K highest-leverage
                // branches and value the remaining tail at exact terminal `eval_leaf_with_cycle`
                // (never renormalizing surviving probabilities to 1.0).
                let is_inner_exalt = matches!(
                    act.kind,
                    ACT_EXALT_P | ACT_EXALT_S | ACT_EXALT_P2 | ACT_EXALT_S2
                );
                let max_rec = if d >= 3 {
                    if is_inner_exalt { 16 } else { 3 }
                } else if d == 2
                    && st.is_magic()
                    && matches!(act.kind, ACT_REGAL | ACT_G_ESSENCE)
                {
                    // Symmetric lookahead with root REGAL/G_ESSENCE: full expansion on compact pools
                    // (e.g. Helmet <= 12 outcomes, preserving exact Magic Augment vs Regal symmetry)
                    // while capping wide 35-45 outcome Jewellery/Weapon pools chase-first so
                    // Normal->Transmute->Regal and Magic->Augment->Regal stay <85ms p95.
                    if self.root_is_normal {
                        trans.len().min(6)
                    } else if trans.len() <= 22 {
                        trans.len()
                    } else {
                        12
                    }
                } else if d >= 2 {
                    if is_inner_exalt && trans.len() <= 16 {
                        6
                    } else if trans.len() > 16 || st.len <= 2 {
                        3
                    } else {
                        4
                    }
                } else {
                    trans.len()
                };
                if trans.len() > max_rec {
                    if is_inner_exalt && d >= 3 {
                        // Hybrid chase + bulk-mass selection for deep inner Exalts:
                        // keep top-3 chase jackpots (e.g. 9% Flat ES) first, then highest-probability
                        // outcomes so BOTH jackpot lines AND bulk `2x Exalt S -> Horror -> Rib` lines
                        // are accurately evaluated!
                        trans.sort_by(|a, b| {
                            state_chase_priority(&b.1)
                                .cmp(&state_chase_priority(&a.1))
                                .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                        });
                        let k_chase = 3usize.min(max_rec);
                        trans[k_chase..].sort_by(|a, b| {
                            b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal)
                        });
                    } else {
                        trans.sort_by(|a, b| {
                            state_chase_priority(&b.1)
                                .cmp(&state_chase_priority(&a.1))
                                .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                        });
                    }
                }
                for (i, &(pr, ns)) in trans.iter().enumerate() {
                    let sv = if i < max_rec {
                        self.solve(ns, eff_next_d).0
                    } else if is_hide_2x {
                        self.eval_leaf_with_cycle(&ns)
                    } else if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                        self.solve(ns, 0).0
                    } else {
                        self.eval_q50(&ns)
                    };
                    ev += pr * sv;
                }
            }
            if ev > best_v + 1e-6 {
                best_v = ev;
                best_a = act;
            }
        }

        self.scratch_acts.push(acts);
        self.scratch_pbuf.push(pbuf);
        self.scratch_pbuf.push(pbuf2);
        self.scratch_trans.push(trans);

        if !best_v.is_finite() {
            best_v = cur_eval;
            best_a = stop_act;
        }
        self.memo.insert(ek, eh, (best_v, best_a), |k| k.hash());
        (best_v, best_a)
    }
}

/// Exact undiscounted Pandora's Box / optimal-stopping fixed point for repeatable Chaos Spam
/// using effective per-click cost `eff_cost_d = cost_d + click_friction_d`:
/// solves `V* = (sum_{i <= k} p_i * v_i - eff_cost_d) / sum_{i <= k} p_i` in `O(K log K)`
/// (same exact optimal-stopping math as `eval_essence_desec_cycle`, with zero arbitrary `gamma`).
pub(super) fn chaos_spam_bellman_ev(
    outcomes: &[(f64, f64)],
    cost_d: f64,
    click_friction_d: f64,
    fallback_ev: f64,
) -> f64 {
    let mut sorted: Vec<(f64, f64)> = outcomes.to_vec();
    sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    let eff_cost_d = (cost_d + click_friction_d.max(0.0)).max(1e-6);
    let mut best_v = fallback_ev;
    let mut sum_p = 0.0f64;
    let mut sum_pv = 0.0f64;
    for &(p, v) in &sorted {
        if p <= 0.0 {
            continue;
        }
        sum_p += p;
        sum_pv += p * v;
        if sum_p >= 1e-6 {
            let cand = (sum_pv - eff_cost_d) / sum_p;
            if v > cand && cand > best_v {
                best_v = cand;
            }
        }
    }
    best_v
}

/// Sort ranked lines descending by EV with deterministic, strictly transitive tie-breaking
/// governed by [`SolverRiskConfig`] scaled by `cpd` (zero hardcoded Divine thresholds or item-specific hacks).
pub(super) fn sort_ranked_lines_with_tie_break(
    ranked: &mut [RawRankedLine],
    root_unfrac_undesec: bool,
    risk: SolverRiskConfig,
    cpd: f64,
) {
    if ranked.len() <= 1 {
        return;
    }
    let tie_prio = |kind: &str| -> u8 {
        if kind == "UNVEIL_NO_ECHO" {
            return 0;
        }
        if root_unfrac_undesec {
            match kind {
                "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => 1,
                "ESSENCE_RARE" | "HORROR" => 2,
                "RIB_P" | "RIB_S" | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" => 3,
                "HIDE_35" | "HIDE_50" | "HIDE_1" | "HIDE_2X_P" => 4,
                "EXALT_S2" | "EXALT_P2" | "EXALT_S" | "EXALT_P" => 5,
                "STOP" => 6,
                "HIDE_S_35" | "HIDE_S_50" | "HIDE_S_1" | "HIDE_2X_S" => 7,
                "ELDRA" => 8,
                _ => 9,
            }
        } else {
            match kind {
                "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S" => 1,
                "ESSENCE_RARE" | "HORROR" => 2,
                "HIDE_35" | "HIDE_50" | "HIDE_1" | "HIDE_2X_P" => 3,
                "EXALT_S2" | "EXALT_P2" | "EXALT_S" | "EXALT_P" | "RIB_P" | "RIB_S"
                | "ANCIENT_RIB_P" | "ANCIENT_RIB_S" => 4,
                "STOP" => 5,
                "HIDE_S_35" | "HIDE_S_50" | "HIDE_S_1" | "HIDE_2X_S" => 6,
                "ELDRA" => 7,
                _ => 8,
            }
        }
    };

    // 1. Strictly transitive primary sort: EV descending, then tie priority ascending.
    ranked.sort_by(|a, b| {
        b.ev_d
            .partial_cmp(&a.ev_d)
            .unwrap_or(Ordering::Equal)
            .then_with(|| tie_prio(&a.kind).cmp(&tie_prio(&b.kind)))
    });

    let min_gain_d = risk.min_actionable_gain_div(cpd);
    let tie_band_d = risk.tie_band_div(cpd);

    // 2. Never break a tie in favor of paid gambling over STOP; if STOP is within `min_actionable_gain_div`
    //    of the best EV, prefer selling cleanly over risking a finished item for sub-noise variance.
    //    Exception: FREE (0.00d cost) `UNVEIL_NO_ECHO` on a pending veiled mod strictly dominates `STOP`
    //    whenever its EV >= STOP (non-destructive free option value — never sell an unrevealed veil!).
    let best_ev = ranked[0].ev_d;
    if ranked[0].kind != "UNVEIL_NO_ECHO"
        && let Some(stop_idx) = ranked.iter().position(|l| l.kind == "STOP")
        && best_ev - ranked[stop_idx].ev_d <= min_gain_d
    {
        if stop_idx > 0 {
            ranked[..=stop_idx].rotate_right(1);
        }
        return;
    }

    // 3. Break tight top-band commutative/risk ties within `tie_band_div`.
    let mut best_idx = 0usize;
    let mut best_prio = tie_prio(&ranked[0].kind);
    for (i, line) in ranked.iter().enumerate().skip(1) {
        if best_ev - line.ev_d > tie_band_d {
            break;
        }
        let p = tie_prio(&line.kind);
        if p < best_prio {
            best_prio = p;
            best_idx = i;
        }
    }
    if best_idx > 0 {
        ranked[..=best_idx].rotate_right(1);
    }
}

pub fn run_expectimax_with_valuator(
    root: CraftState,
    meta: ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    valuator: &dyn LeafValuator,
    depth: u8,
) -> ExpectimaxOutput {
    let t0 = std::time::Instant::now();
    let risk = SolverRiskConfig::default();
    let eff_cpd = pr.effective_cpd();
    let min_gain_d = risk.min_actionable_gain_div(eff_cpd);
    let click_friction_d = risk.click_friction_div(eff_cpd);
    let finishing_cost_div = compute_finishing_cost_for_state(&root, &meta, pr).total_div;
    let (root_p_cnt_init, root_s_cnt_init) = root.count_ps();
    let (root_max_p_init, root_max_s_init) = meta.max_ps();
    let root_caps_init = resolve_caps(&meta, Some(pools));
    let root_clean_unfrac_init = root.is_rare()
        && !meta.corrupted
        && !meta.fractured_item
        && (root.flags_union() & (FLG_FRAC | FLG_DESEC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED))
            == 0;
    let allow_inner_hide_2x_side = if root_clean_unfrac_init {
        if root_p_cnt_init == root_max_p_init
            && root_s_cnt_init == root_max_s_init.saturating_sub(1)
            && !root_caps_init.cycle_essences[1].is_empty()
        {
            Some(1u8)
        } else if root_s_cnt_init == root_max_s_init
            && root_p_cnt_init == root_max_p_init.saturating_sub(1)
            && !root_caps_init.cycle_essences[0].is_empty()
        {
            Some(0u8)
        } else {
            None
        }
    } else {
        None
    };
    let rpr = crate::orbs::ResolvedPrices::resolve(&meta, pr, &root_caps_init);
    let chaos_c_floor = rpr.chaos.unwrap_or(1.0);
    let mut eng = ExpectimaxEngine {
        meta,
        pr,
        rpr,
        caps: root_caps_init,
        pools,
        valuator,
        risk,
        finishing_cost_div,
        chaos_c_floor,
        root_is_normal: root.is_normal(),
        allow_inner_hide_2x_side,
        inner_rare_essence_mask: u128::MAX,
        inner_greater_essence_mask: u128::MAX,
        state_eval_cache: FastMap::with_capacity(8192, CraftState::empty().with_rarity(255), 0.0),
        eval_cache: FastMap::with_capacity(8192, (u64::MAX, u64::MAX), 0.0),
        unveil_cache: HashMap::with_capacity(32),
        memo: FastMap::with_capacity(
            16384,
            ExpKey {
                st: CraftState::empty(),
                d: 255,
            },
            (0.0, Action::stop()),
        ),
        scratch_acts: Vec::with_capacity(6),
        scratch_pbuf: Vec::with_capacity(12),
        scratch_trans: Vec::with_capacity(6),
        scratch_feat: [0.0f64; MAX_SLOT_FEATURES],
        scratch_unveil_buf: Vec::with_capacity(28),
        scratch_cycle_scored: Vec::with_capacity(28),
        scratch_tok_val_cache: Vec::with_capacity(28),
    };

    let (cur_q30, cur_q50) = eval_terminal_net_with_valuator(&root, &meta, valuator, pr);
    let cur_val = cur_q50;

    let mut root_acts = Vec::with_capacity(28);
    crate::orbs::generate_legal_actions_resolved(
        &root,
        &meta,
        &eng.rpr,
        Some(pools),
        &eng.caps,
        crate::orbs::ActionEmitFilter::root(),
        &mut root_acts,
    );
    // Non-Void Elemental Fluxes (`Blazing`/`Chilling`/`Crackling Flux`) swap element identity
    // without changing `CraftState` (paid `(1.0, *st)` no-op in valuation space); keep them in
    // `legal_actions` for `legal-moves` reporting, but exclude them from Expectimax search.
    root_acts.retain(|a| {
        !matches!(
            a.kind,
            ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX
        )
    });
    let root_rare_ess_before = root_acts
        .iter()
        .filter(|a| {
            matches!(
                a.kind,
                ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S
            )
        })
        .count();
    let root_greater_ess_before = root_acts
        .iter()
        .filter(|a| a.kind == ACT_G_ESSENCE)
        .count();
    let mut root_pbuf = Vec::with_capacity(28);
    let mut root_pbuf2 = Vec::with_capacity(28);
    let mut root_trans = Vec::with_capacity(16);
    prune_dynamic_actions_with_valuator(
        &root,
        &meta,
        pr,
        eng.chaos_c_floor,
        eng.rpr.cpd,
        pools,
        valuator,
        finishing_cost_div,
        Some(&mut eng.state_eval_cache),
        Some(&mut eng.eval_cache),
        &mut eng.scratch_feat,
        &mut root_pbuf,
        &mut root_pbuf2,
        &mut root_trans,
        true,
        true,
        &mut root_acts,
    );
    // Restrict inner nodes to top-4 slot-relevant Perfect/Alloy Essences and top-4 Greater Essences
    // across ALL root rarities (Normal, Magic, and Rare), preventing 15-22x redundant inner Essence
    // evaluations at `d == 1` Rare leaves reached from Normal/Magic starts.
    if root_rare_ess_before > 4 {
        let mut mask = 0u128;
        let mut kept = 0usize;
        for a in &root_acts {
            if matches!(
                a.kind,
                ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S
            ) {
                let idx = a.target_idx.max(0) as u32;
                let is_anchor = pools
                    .caps
                    .essences
                    .get(idx as usize)
                    .is_some_and(|e| e.fam == FAM_HORROR || e.is_alloy);
                if idx < 128 && (kept < 4 || is_anchor) {
                    mask |= 1u128 << idx;
                    kept += 1;
                }
            }
        }
        // Retain opposite-side chase/Horror anchor essences (e.g. `Essence of Horror` on `S1/3 [Frac]`
        // Gloves/Boots) when that side had 0 unfractured mods at root and was absent from `root_acts`,
        // without leaking pruned dead Alloys back into inner nodes on full 3P/3S weapons!
        let (_, r_unfrac_p, _) = crate::orbs::select_remove_indices(
            &root,
            crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Prefix),
        );
        let (_, r_unfrac_s, _) = crate::orbs::select_remove_indices(
            &root,
            crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Suffix),
        );
        if r_unfrac_p == 0 || r_unfrac_s == 0 {
            for (idx, e) in resolve_caps(&meta, Some(pools)).essences.iter().enumerate() {
                let missing_side = (e.side == 0 && r_unfrac_p == 0) || (e.side == 1 && r_unfrac_s == 0);
                if idx < 128
                    && e.is_perfect
                    && missing_side
                    && (e.fam == FAM_HORROR || is_chase_family(e.fam))
                {
                    mask |= 1u128 << (idx as u32);
                }
            }
        }
        if mask != 0 {
            eng.inner_rare_essence_mask = mask;
        }
    } else if root.is_normal() || root.is_magic() {
        let caps = resolve_caps(&meta, Some(pools));
        let mut scored: Vec<(usize, f64, bool)> = Vec::new();
        let probe_rare = if root.is_magic() {
            root.as_rare()
        } else {
            CraftState::empty().as_rare()
        };
        let cpd = pr.effective_cpd();
        for (idx, e) in caps.essences.iter().enumerate() {
            if e.is_greater || idx >= 128 {
                continue;
            }
            let Some(cost_c) = pr.price_chaos(&e.name) else {
                continue;
            };
            let tok = pack_mod(e.side, e.fam, e.tier, e.ilvl, e.val, FLG_CRAFTED);
            let sc = eng.eval_q50(&probe_rare.with_added(tok)) - (cost_c / cpd);
            scored.push((idx, sc, e.fam == FAM_HORROR || e.is_alloy));
        }
        if scored.len() > 4 {
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
            let mut mask = 0u128;
            for (rank, &(idx, _, is_anchor)) in scored.iter().enumerate() {
                if rank < 4 || is_anchor {
                    mask |= 1u128 << (idx as u32);
                }
            }
            if mask != 0 {
                eng.inner_rare_essence_mask = mask;
            }
        }
    }
    if root_greater_ess_before > 4 {
        let mut mask = 0u128;
        let mut kept = 0usize;
        for a in &root_acts {
            if a.kind == ACT_G_ESSENCE {
                let idx = a.target_idx.max(0) as u32;
                if idx < 128 && kept < 4 {
                    mask |= 1u128 << idx;
                    kept += 1;
                }
            }
        }
        if mask != 0 {
            eng.inner_greater_essence_mask = mask;
        }
    } else if root.is_normal() {
        let caps = resolve_caps(&meta, Some(pools));
        let mut scored: Vec<(usize, f64)> = Vec::new();
        let probe_rare = CraftState::empty().as_rare();
        let cpd = pr.effective_cpd();
        for (idx, e) in caps.essences.iter().enumerate() {
            if !e.is_greater || idx >= 128 {
                continue;
            }
            let Some(cost_c) = pr.price_chaos(&e.name) else {
                continue;
            };
            let tok = pack_mod(e.side, e.fam, e.tier, e.ilvl, e.val, 0);
            let sc = eng.eval_q50(&probe_rare.with_added(tok)) - (cost_c / cpd);
            scored.push((idx, sc));
        }
        if scored.len() > 4 {
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
            let mut mask = 0u128;
            for &(idx, _) in scored.iter().take(4) {
                mask |= 1u128 << (idx as u32);
            }
            if mask != 0 {
                eng.inner_greater_essence_mask = mask;
            }
        }
    }

    let mut pbuf = Vec::with_capacity(28);
    let mut pbuf2 = Vec::with_capacity(28);
    let mut trans = Vec::with_capacity(64);
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(root_acts.len());

    let (root_p_cnt, root_s_cnt) = root.count_ps();
    let (root_max_p, root_max_s) = meta.max_ps();
    let root_caps = resolve_caps(&meta, Some(pools));
    let root_flg_pre = root.flags_union();
    let root_clean_unfrac = !meta.fractured_item
        && (root_flg_pre & (FLG_FRAC | FLG_DESEC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0;
    let slot_has_horror = !root.has_horror()
        && root_caps
            .essences
            .iter()
            .any(|e| e.is_perfect && e.fam == FAM_HORROR);
    let has_root_suffix_essence = root_acts.iter().any(|a| {
        a.kind == ACT_ESSENCE_RARE
            && root_caps
                .essences
                .get(a.target_idx.max(0) as usize)
                .is_some_and(|e| e.side == 1)
    });
    let has_root_prefix_essence = root_acts.iter().any(|a| {
        a.kind == ACT_ESSENCE_RARE
            && root_caps
                .essences
                .get(a.target_idx.max(0) as usize)
                .is_some_and(|e| e.side == 0)
    });
    let (_, root_unfrac_p, _) = crate::orbs::select_remove_indices(
        &root,
        crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Prefix),
    );
    let (_, root_unfrac_s, _) = crate::orbs::select_remove_indices(
        &root,
        crate::orbs::RemoveSelector::AnyUnfrac(crate::orbs::SideFilter::Suffix),
    );
    // Filling a `2/3` (or `1/3` via 2x Exalt) side unlocks:
    // 1. `0-Omen Perfect/Corrupted Essence -> 0-Omen Bone -> Unveil` (saving Crystallisation & Necromancy), AND
    // 2. Clean `2x Forgemark -> Reveal -> 5c Essence-Desecration Cycle` (e.g. `P3/3 S2/3` or `P2/3 S3/3`).
    // Giving these cheap side-fill prep steps `root_next_d = 3` avoids prep-step depth starvation.
    let is_essence_fill_prep = |act: Action| -> bool {
        if !root.is_rare() || meta.corrupted || depth < 3 {
            return false;
        }
        let ess_fill = (act.kind == ACT_EXALT_S
            && root_s_cnt == root_max_s.saturating_sub(1)
            && (slot_has_horror || (has_root_suffix_essence && root_p_cnt < root_max_p)))
            || (act.kind == ACT_EXALT_S2
                && root_s_cnt == root_max_s.saturating_sub(2)
                && slot_has_horror)
            || (act.kind == ACT_EXALT_P
                && root_p_cnt == root_max_p.saturating_sub(1)
                && has_root_prefix_essence
                && root_s_cnt < root_max_s);
        let cycle_fill = root_clean_unfrac
            && ((act.kind == ACT_EXALT_S
                && root_s_cnt == root_max_s.saturating_sub(1)
                && root_p_cnt == root_max_p
                && !root_caps.cycle_essences[1].is_empty())
                || (act.kind == ACT_EXALT_P
                    && root_p_cnt == root_max_p.saturating_sub(1)
                    && root_s_cnt == root_max_s
                    && !root_caps.cycle_essences[0].is_empty()));
        ess_fill || cycle_fill
    };
    // Surgical 1-sided Annul (e.g. `0` removable Suffixes + `2-3` removable Prefixes on a Fractured
    // item): has only 2-3 outcomes and can open a prefix/suffix slot for `2x Exalt -> Horror -> Rib -> Unveil`,
    // which needs `root_next_d = 3` (4-ply total) and must not be truncated by Pass-1 root-beam screening.
    let is_surgical_annul_prep = |act: Action| -> bool {
        act.kind == ACT_ANNUL
            && root.is_rare()
            && !meta.corrupted
            && depth >= 3
            && (root_unfrac_p == 0 || root_unfrac_s == 0)
            && (root_unfrac_p + root_unfrac_s) <= 3
    };

    // 2-Pass Iterative Deepening Root Beam for `depth >= 3`:
    // Screen all root actions quickly at `child_d = 1` (2-ply total, warming `eval_cache`, `unveil_cache`,
    // and `memo`), then promote top contenders to full `depth = 3/4` search. Hopeless -3d..-7d
    // gambles keep their honest 2-ply EV without burning 150ms on dead 3/4-ply subtrees.
    let use_root_beam = depth >= 3 && root_acts.len() > 8;
    let mut promote_depth: Vec<u8> = vec![depth.saturating_sub(1); root_acts.len()];
    let mut skip_dominated_root: Vec<bool> = vec![false; root_acts.len()];
    if use_root_beam {
        let mut screen_scores: Vec<(usize, f64)> = Vec::with_capacity(root_acts.len());
        let mut best_screen = cur_val;
        for (idx, act) in root_acts.iter().enumerate() {
            if act.kind == ACT_STOP {
                screen_scores.push((idx, cur_val));
                continue;
            }
            if matches!(
                act.kind,
                ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
            ) {
                let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
                let sev = eng
                    .eval_essence_desec_cycle(&root, side, false)
                    .filter(|p| p.p_hit >= 0.02 && p.ce_ev_d > cur_val + min_gain_d)
                    .map_or(f64::NEG_INFINITY, |p| p.ce_ev_d);
                if sev > best_screen {
                    best_screen = sev;
                }
                screen_scores.push((idx, sev));
                continue;
            }
            eng.transitions_cached(&root, act, &mut pbuf, &mut pbuf2, &mut trans);
            if trans.is_empty() {
                screen_scores.push((idx, f64::NEG_INFINITY));
                continue;
            }
            // Fast screen pass: 1-ply (`d=0`) for wide/expensive surgical gambles and wide Exalt/Catalyst
            // tails, and 2-ply (`d=1`) for compact multi-step lines (<= 10 outcomes, plus top-8 of wider
            // lines) so screening takes <10ms while spotting every multi-step contender accurately.
            let screen_d = if matches!(
                act.kind,
                ACT_VOID_FLUX
                    | ACT_BLAZING_FLUX
                    | ACT_CHILLING_FLUX
                    | ACT_CRACKLING_FLUX
                    | ACT_WHITTLE_G
                    | ACT_WHITTLE_P
                    | ACT_ERASURE_P
                    | ACT_ERASURE_S
                    | ACT_WHITTLE_ERASURE_P
                    | ACT_WHITTLE_ERASURE_S
                    | ACT_FRACTURE
                    | ACT_HIDE_2X_P
                    | ACT_HIDE_2X_S
            ) {
                0
            } else {
                1
            };
            let screen_rec = if screen_d >= 1 && trans.len() > 8 {
                trans.sort_by(|a, b| {
                    state_chase_priority(&b.1)
                        .cmp(&state_chase_priority(&a.1))
                        .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                });
                8usize
            } else {
                trans.len()
            };
            let mut sev = -act.cost_d;
            for (ti, &(p, ns)) in trans.iter().enumerate() {
                let sv = if ti < screen_rec {
                    eng.solve(ns, screen_d).0
                } else {
                    eng.solve(ns, 0).0
                };
                sev += p * sv;
            }
            if sev > best_screen {
                best_screen = sev;
            }
            screen_scores.push((idx, sev));
        }
        promote_depth.fill(1);
        let mut sorted = screen_scores.clone();
        sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        let band_d3 = (best_screen.max(cur_val) * 0.20).clamp(0.15, 2.5);
        let full_d = depth.saturating_sub(1);
        let d3_cap = full_d.min(2);
        // Promote top 5 + contention band to at least depth-3 (`child_d = 2`)
        for (rank, &(idx, sc)) in sorted.iter().enumerate() {
            if rank < 5 || (best_screen - sc) <= band_d3 {
                promote_depth[idx] = promote_depth[idx].max(d3_cap);
            }
        }
        // For depth-4 (`full_d >= 3`), promote ONLY contenders within `band_d4`
        // (stop promoting `-5d` dead buckets to full `child_d = 3`!).
        let band_d4 = (best_screen.max(cur_val) * 0.15).clamp(0.25, 1.5);
        let bucket_band_d4 = (best_screen.max(cur_val) * 0.08).clamp(0.20, 1.0);
        let mut seen_core_bucket = [false; 8];
        for (rank, &(idx, sc)) in sorted.iter().enumerate() {
            if !sc.is_finite() {
                continue;
            }
            let gap = best_screen - sc;
            let act = root_acts[idx];
            if depth >= 4
                && rank < 3
                && gap <= band_d4
                && (!matches!(act.kind, ACT_HIDE_50 | ACT_HIDE_S_50) || gap <= 0.40)
            {
                promote_depth[idx] = full_d;
            }
            let bucket = match act.kind {
                ACT_STOP => Some(0),
                ACT_ESSENCE_RARE
                    | ACT_ESSENCE_RARE_CROSS_P
                    | ACT_ESSENCE_RARE_CROSS_S
                    | ACT_G_ESSENCE
                    | ACT_SOCKET_ASTRID => Some(1),
                ACT_RIB_P | ACT_ANCIENT_RIB_P => Some(2),
                ACT_RIB_S | ACT_ANCIENT_RIB_S => Some(3),
                ACT_LORD_DESEC => Some(4),
                ACT_HIDE_1
                    | ACT_HIDE_35
                    | ACT_HIDE_50
                    | ACT_HIDE_S_1
                    | ACT_HIDE_S_35
                    | ACT_HIDE_S_50
                    | ACT_ELDRA => Some(5),
                ACT_EXALT_P | ACT_EXALT_P2 => Some(6),
                ACT_EXALT_S | ACT_EXALT_S2 => Some(7),
                _ => None,
            };
            if let Some(b) = bucket
                && !seen_core_bucket[b]
            {
                seen_core_bucket[b] = true;
                if gap <= bucket_band_d4 {
                    promote_depth[idx] = promote_depth[idx].max(full_d);
                } else if gap <= band_d3 {
                    promote_depth[idx] = promote_depth[idx].max(d3_cap);
                }
            }
        }
        // Always promote cheap side-filling Exalt prep and surgical 1-sided Annul prep past Pass-1
        // screening so multi-step continuations (`Exalt -> 2x Hide -> 5c Cycle`, `Exalt -> 0-Omen Horror -> Rib`,
        // `Annul -> 2x Exalt -> 0-Omen Horror -> Rib`) compete fairly without depth starvation.
        for (i, &a) in root_acts.iter().enumerate() {
            if (is_essence_fill_prep(a) && !a.grade_perfect) || is_surgical_annul_prep(a) {
                promote_depth[i] = promote_depth[i].max(3);
            }
        }
        // Promote only the top-ranked `ACT_HIDE_2X_P` and `ACT_HIDE_2X_S` pair to `d=1` (`promote_depth = 1`),
        // keeping clearly dominated alternate pairs at their exact `d=0` (with O(1) Cycle) EV so 6-pair
        // clean 3P/3S weapons stay well under 75ms!
        for k2x in [ACT_HIDE_2X_P, ACT_HIDE_2X_S] {
            for gp in [false, true] {
                let best_i = root_acts
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.kind == k2x && a.grade_perfect == gp)
                    .max_by(|&(i, _), &(j, _)| {
                        screen_scores[i]
                            .1
                            .partial_cmp(&screen_scores[j].1)
                            .unwrap_or(Ordering::Equal)
                    })
                    .map(|(i, _)| i);
                if let Some(bi) = best_i {
                    let best_sc = screen_scores[bi].1;
                    for (i, a) in root_acts.iter().enumerate() {
                        if a.kind == k2x && a.grade_perfect == gp && i != bi {
                            promote_depth[i] = 0;
                            if best_sc.is_finite() && (best_sc - screen_scores[i].1) > 0.50 {
                                skip_dominated_root[i] = true;
                            }
                        }
                    }
                }
            }
        }
        // Keep Forgemark tier siblings (`HIDE_1/35/50` and `HIDE_S_1/35/50`) at identical depth
        // up to `d3_cap` (`d=2`), so Undying Hide / Sovereign Iron (i50+) preserves exact gross-EV
        // tier dominance over i35+ without triggering expensive `d=3` (Depth-4) trees on `-4d` losers.
        for group in [
            [ACT_HIDE_1, ACT_HIDE_35, ACT_HIDE_50],
            [ACT_HIDE_S_1, ACT_HIDE_S_35, ACT_HIDE_S_50],
        ] {
            let max_d_g = root_acts
                .iter()
                .enumerate()
                .filter(|(_, a)| group.contains(&a.kind))
                .map(|(i, _)| promote_depth[i])
                .max()
                .unwrap_or(1)
                .min(d3_cap);
            if max_d_g > 1 {
                for (i, a) in root_acts.iter().enumerate() {
                    if group.contains(&a.kind)
                        && (depth <= 3 || !matches!(a.kind, ACT_HIDE_50 | ACT_HIDE_S_50))
                    {
                        promote_depth[i] = promote_depth[i].max(max_d_g);
                    }
                }
            }
        }
        // Keep competitive Greater vs Perfect Exalt sibling grades at identical depth (zero asymmetric bias),
        // without promoting hopeless -1.5d Perfect Exalts on 0.2d bases.
        let sib_band = (best_screen.max(cur_val) * 0.25).clamp(0.25, 1.0);
        for k in [ACT_EXALT_P, ACT_EXALT_S, ACT_EXALT_P2, ACT_EXALT_S2] {
            let max_d_k = root_acts
                .iter()
                .enumerate()
                .filter(|(_, a)| a.kind == k)
                .map(|(i, _)| promote_depth[i])
                .max()
                .unwrap_or(1);
            if max_d_k > 1 {
                for (i, a) in root_acts.iter().enumerate() {
                    if a.kind == k && (best_screen - screen_scores[i].1) <= sib_band {
                        promote_depth[i] = promote_depth[i].max(max_d_k);
                    }
                }
            }
        }
    }

    let mut downsides_by_key: HashMap<(String, String), f64> = HashMap::with_capacity(root_acts.len());
    let mut raw_evs_by_key: HashMap<(String, String), f64> = HashMap::with_capacity(root_acts.len());
    for (act_idx, act) in root_acts.into_iter().enumerate() {
        if skip_dominated_root[act_idx] {
            continue;
        }
        let lbl = action_label_with_pools(&root, &act, &meta, pr, Some(pools));
        let kstr = action_kind_str(act.kind).to_string();
        if act.kind == ACT_STOP {
            ranked.push(stop_ranked_line(lbl, &root, &meta, cur_val, cur_q30, false));
            continue;
        }
        if matches!(
            act.kind,
            ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S
        ) {
            let side = u8::from(act.kind == ACT_ESSENCE_DESEC_CYCLE_S);
            if let Some(plan) = eng.eval_essence_desec_cycle(&root, side, true)
                && plan.p_hit >= 0.02
                && plan.ce_ev_d > cur_val + min_gain_d
            {
                let cyc_lbl = format_essence_desec_cycle_label(&plan, pr.effective_cpd());
                let outs = build_essence_desec_cycle_outcomes(&root, &meta, &plan);
                let cyc_targets = if plan.lone_idx < (root.len as usize) {
                    vec![root.mods[plan.lone_idx]]
                } else {
                    Vec::new()
                };
                // Pass real geometric spend-tail downside into risk calibration (never hardcoded 0.0).
                downsides_by_key.insert((kstr.clone(), cyc_lbl.clone()), plan.std_spend_d);
                raw_evs_by_key.insert((kstr.clone(), cyc_lbl.clone()), plan.ce_ev_d);
                ranked.push(RawRankedLine {
                    action: cyc_lbl,
                    kind: kstr,
                    cost_d: ((plan.first_cycle_cost_d * 10_000.0).round() * 0.0001).max(0.0001),
                    ev_d: (plan.ce_ev_d * 100.0).round() * 0.01,
                    floor_ev_d: None,
                    gain_d: ((plan.ce_ev_d - cur_val) * 100.0).round() * 0.01,
                    exp_total_spend_d: Some((plan.expected_total_spend_d * 100.0).round() * 0.01),
                    std_d: Some((plan.std_spend_d * 100.0).round() * 0.01),
                    outcomes: outs,
                    target_mods: cyc_targets,
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                });
            }
            continue;
        }
        let is_unveil_echo = act.kind == ACT_UNVEIL_ECHO;
        let query_act = if is_unveil_echo {
            Action {
                kind: ACT_UNVEIL_NO_ECHO,
                grade_perfect: false,
                target_idx: -1,
                cost_d: 0.0,
            }
        } else {
            act
        };
        eng.transitions_cached(&root, &query_act, &mut pbuf, &mut pbuf2, &mut trans);
        if trans.is_empty() {
            continue;
        }
        trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
        // Keep root EXALT_P2/S2 snappy without distorting EV
        if depth >= 3 && matches!(act.kind, ACT_EXALT_P2 | ACT_EXALT_S2) && trans.len() > 24 {
            prune_states_top_k(&mut trans, 24);
        }
        let full_root_next_d = if matches!(
            act.kind,
            ACT_VOID_FLUX | ACT_BLAZING_FLUX | ACT_CHILLING_FLUX | ACT_CRACKLING_FLUX
        ) {
            // Resistance Flux is a finisher swap (never optimal before Horror/prefix crafting); evaluate 1-step net directly
            0
        } else if matches!(act.kind, ACT_TRANSMUTE | ACT_AUGMENT) {
            // Magic prep step: give Augment/Transmute fair Rare lookahead alongside direct Regal/Essence
            depth.min(3)
        } else if is_essence_fill_prep(act) || is_surgical_annul_prep(act) {
            // Side-fill Exalt prep / surgical 1-sided Annul prep needs 3 post-root plies
            3
        } else if depth >= 2 && matches!(act.kind, ACT_HIDE_2X_P | ACT_HIDE_2X_S) {
            // 2x Forgemark reveals & fractures both mods immediately; 1 post-reveal ply captures
            // optimal follow-up while staying <5ms and preserving Bellman monotonicity.
            1
        } else if (depth >= 3
            && matches!(
                act.kind,
                ACT_WHITTLE_G
                    | ACT_WHITTLE_P
                    | ACT_ERASURE_P
                    | ACT_ERASURE_S
                    | ACT_WHITTLE_ERASURE_P
                    | ACT_WHITTLE_ERASURE_S
                    | ACT_FRACTURE
            ))
            || (depth >= 4
                && !matches!(
                    act.kind,
                    ACT_ESSENCE_RARE
                        | ACT_ESSENCE_RARE_CROSS_P
                        | ACT_ESSENCE_RARE_CROSS_S
                        | ACT_SOCKET_ASTRID
                        | ACT_HIDE_1
                        | ACT_HIDE_S_1
                        | ACT_HIDE_35
                        | ACT_HIDE_S_35
                        | ACT_HIDE_50
                        | ACT_HIDE_S_50
                        | ACT_ELDRA
                        | ACT_RIB_P
                        | ACT_RIB_S
                        | ACT_ANCIENT_RIB_P
                        | ACT_ANCIENT_RIB_S
                        | ACT_LORD_DESEC
                ))
        {
            2
        } else {
            depth.saturating_sub(1)
        };
        let root_next_d = if use_root_beam {
            if act.kind == ACT_SOCKET_ASTRID {
                full_root_next_d.min(2)
            } else {
                full_root_next_d.min(promote_depth[act_idx])
            }
        } else {
            full_root_next_d
        };
        // Keep compact Exalts (<= 24 buckets, e.g. Gloves/Boots/Helmets) 100% full-depth across all buckets so
        // Greater vs Perfect Exalt never suffer asymmetric truncation; cap Depth-4 (`root_next_d >= 3`) at 8
        // and wide (>24-bucket) or multi-outcome Chaos/2x-Exalt/Catalyst tails while preserving chase jackpots first.
        let essence_prep = is_essence_fill_prep(act) || is_surgical_annul_prep(act);
        let max_root_rec = if essence_prep && trans.len() <= 48 {
            // Keep ALL 1-mod Exalt buckets at full `root_next_d = 3` so tail buckets never drop to
            // `d = 1` (which would skip `0-Omen Bone -> Unveil` and lose ~2d of true EV!). Memoized
            // post-Essence states collapse across outcomes so this stays fast (<15ms).
            trans.len()
        } else if essence_prep {
            24usize
        } else if (matches!(act.kind, ACT_HIDE_2X_P | ACT_HIDE_2X_S) && root_next_d >= 1)
            || root_next_d >= 3
        {
            6usize
        } else if root_next_d >= 2 {
            if matches!(
                act.kind,
                ACT_CHAOS_1C
                    | ACT_WHITTLE_G
                    | ACT_WHITTLE_P
                    | ACT_ERASURE_P
                    | ACT_ERASURE_S
                    | ACT_WHITTLE_ERASURE_P
                    | ACT_WHITTLE_ERASURE_S
                    | ACT_FRACTURE
                    | ACT_EXALT_P2
                    | ACT_EXALT_S2
                    | ACT_CATALYSE_P
                    | ACT_CATALYSE_S
            ) || (matches!(
                act.kind,
                ACT_TRANSMUTE | ACT_EXALT_P | ACT_EXALT_S | ACT_UNVEIL_FM
            ) && trans.len() > 12)
            {
                8usize
            } else if matches!(act.kind, ACT_AUGMENT | ACT_REGAL) && trans.len() > 18 {
                10usize
            } else {
                trans.len()
            }
        } else {
            trans.len()
        };
        if trans.len() > max_root_rec {
            if essence_prep {
                // Preserve highest-probability buckets first (including dead filler) so EV is unbiased
                trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
            } else {
                trans.sort_by(|a, b| {
                    state_chase_priority(&b.1)
                        .cmp(&state_chase_priority(&a.1))
                        .then_with(|| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal))
                });
            }
        }
        let mut ev = -act.cost_d;
        let mut chaos_pvs: Vec<(f64, f64)> = if act.kind == ACT_CHAOS_1C {
            Vec::with_capacity(trans.len())
        } else {
            Vec::new()
        };
        let mut raw_outs: Vec<RawOutcomeEntry> = Vec::with_capacity(trans.len());
        let mut step2_pbuf = Vec::with_capacity(28);
        let mut step2_pbuf2 = Vec::with_capacity(28);
        let mut step2_trans = Vec::with_capacity(32);
        for (ti, &(p, ns)) in trans.iter().enumerate() {
            let eff_child_d = if ti < max_root_rec {
                root_next_d
            } else {
                root_next_d.saturating_sub(1).min(1)
            };
            let (sv, sa) = eng.solve(ns, eff_child_d);
            ev += p * sv;
            if act.kind == ACT_CHAOS_1C {
                chaos_pvs.push((p, sv));
            }
            let nb = if sa.kind == ACT_STOP {
                "STOP".to_string()
            } else {
                action_label_with_pools(&ns, &sa, &meta, pr, Some(pools))
            };
            let mut next_steps: Vec<String> = Vec::with_capacity(2);
            if sa.kind == ACT_STOP {
                next_steps.push("Sell As-Is".to_string());
            } else {
                next_steps.push(concise_action_label_with_prices(
                    &ns,
                    &sa,
                    &meta,
                    pr,
                    Some(pools),
                ));
                // Look up dominant 2nd continuation step strictly from already-memoized `eng.memo`
                // (never launching new unmemoized recursive subtrees during report formatting!).
                if eff_child_d >= 1 && (trans.len() <= 8 || p >= 0.03) {
                    eng.transitions_cached(
                        &ns,
                        &sa,
                        &mut step2_pbuf,
                        &mut step2_pbuf2,
                        &mut step2_trans,
                    );
                    if !step2_trans.is_empty() {
                        let d2 = eff_child_d.saturating_sub(1);
                        let mut step2_weights: Vec<(String, f64)> = Vec::new();
                        let mut step2_is_fm_stack_w = 0.0f64;
                        for &(p2, ns2) in &step2_trans {
                            let sa2 = if d2 == 0 {
                                let flg2 = ns2.flags_union();
                                if (flg2 & FLG_VEILED) != 0 {
                                    Action {
                                        kind: ACT_UNVEIL_NO_ECHO,
                                        grade_perfect: false,
                                        target_idx: -1,
                                        cost_d: 0.0,
                                    }
                                } else if (flg2 & FLG_FM_VEILED) != 0 {
                                    Action {
                                        kind: ACT_UNVEIL_FM,
                                        grade_perfect: false,
                                        target_idx: -1,
                                        cost_d: 0.0,
                                    }
                                } else {
                                    Action::stop()
                                }
                            } else {
                                let ek2 = ExpKey { st: ns2, d: d2 };
                                eng.memo
                                    .get(ek2, ek2.hash())
                                    .map(|&(_, a)| a)
                                    .unwrap_or_else(Action::stop)
                            };
                            if sa2.kind != ACT_STOP {
                                if matches!(
                                    sa2.kind,
                                    ACT_HIDE_1
                                        | ACT_HIDE_35
                                        | ACT_HIDE_50
                                        | ACT_HIDE_S_1
                                        | ACT_HIDE_S_35
                                        | ACT_HIDE_S_50
                                        | ACT_ELDRA
                                        | ACT_UPGRADE_FM
                                ) {
                                    step2_is_fm_stack_w += p2;
                                }
                                add_weighted_key(
                                    &mut step2_weights,
                                    concise_action_label_with_prices(
                                        &ns2,
                                        &sa2,
                                        &meta,
                                        pr,
                                        Some(pools),
                                    ),
                                    p2,
                                );
                            }
                        }
                        step2_weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                        if let Some((top2, p2_tot)) = step2_weights.first()
                            && *p2_tot >= 0.20
                        {
                            next_steps.push(top2.clone());
                            // When a 3-veil Forgemark/Bloodvial stack is planned, terminate with Reveal Forgemark!
                            if step2_is_fm_stack_w >= 0.20 && !top2.contains("Reveal Forgemark") {
                                next_steps.push("Reveal Forgemark".to_string());
                            }
                        }
                    }
                }
            }
            let (removed, added) = diff_craft_states(&root, &ns);
            raw_outs.push(RawOutcomeEntry {
                prob: p,
                es_proj: projected_es(&ns, &meta, false),
                ev_from_here_d: sv,
                next_best: nb,
                next_steps,
                removed,
                added,
            });
        }
        // Exact optimal stopping for Omen of Abyssal Echoes over D_3:
        // EV_echo = sum_{i in D_3} p_i * max(V(i), EV_no_echo) - cost_echo
        // with induced post-reroll outcome probabilities matching EV_echo exactly!
        if is_unveil_echo {
            let ev_no_echo: f64 = raw_outs.iter().map(|o| o.prob * o.ev_from_here_d).sum();
            let p_reroll: f64 = raw_outs
                .iter()
                .filter(|o| o.ev_from_here_d < ev_no_echo)
                .map(|o| o.prob)
                .sum();
            ev = -act.cost_d;
            for o in &mut raw_outs {
                let p_eff = if o.ev_from_here_d >= ev_no_echo {
                    o.prob * (1.0 + p_reroll)
                } else {
                    o.prob * p_reroll
                };
                o.prob = p_eff;
                ev += p_eff * o.ev_from_here_d;
            }
        }
        let expected_downside_d: f64 = raw_outs
            .iter()
            .filter(|o| o.ev_from_here_d < cur_val)
            .map(|o| o.prob * (cur_val - o.ev_from_here_d))
            .sum();
        downsides_by_key.insert((kstr.clone(), lbl.clone()), expected_downside_d);
        let (unveil_picks, unveil_pick_hint) =
            compute_unveil_pick_targets(act.kind, &meta, &raw_outs, eff_cpd);
        let outs = summarize_raw_outcomes(&act, cur_val, &meta, raw_outs);
        // Generic stationary-renewal Bellman EV for repeatable un-omened Chaos Spam across ALL slots:
        // applies to fractured 1-unfrac-mod bases, 0-strong-unfrac brick bases, OR unfractured/uncrafted
        // Rare bases sitting right at their clean crafting base floor (zero mod equity lost on misses!).
        let root_flg = root.flags_union();
        let root_floor_d = effective_base_floor_d(&root, &meta, valuator, pr);
        let at_unfrac_base_floor = !meta.fractured_item
            && (root_flg & (FLG_FRAC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0
            && root_floor_d > 0.0
            && cur_val <= root_floor_d + 0.05;
        if act.kind == ACT_CHAOS_1C
            && (crate::orbs::is_repeatable_chaos_base(&root, &meta) || at_unfrac_base_floor)
            && !chaos_pvs.is_empty()
        {
            ev = chaos_spam_bellman_ev(&chaos_pvs, act.cost_d, click_friction_d, ev);
        }
        raw_evs_by_key.insert((kstr.clone(), lbl.clone()), ev);
        let target_mods = action_target_mods(&root, &act, &meta);
        ranked.push(RawRankedLine {
            action: lbl,
            kind: kstr,
            cost_d: if act.cost_d > 0.0 {
                ((act.cost_d * 10_000.0).round() * 0.0001).max(0.0001)
            } else {
                0.0
            },
            ev_d: (ev * 100.0).round() * 0.01,
            floor_ev_d: None,
            gain_d: ((ev - cur_val) * 100.0).round() * 0.01,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: outs,
            target_mods,
            unveil_picks,
            unveil_pick_hint,
        });
    }

    dedup_stacked_forgemark_pairs(&mut ranked, &raw_evs_by_key, &downsides_by_key);
    let root_unfrac_undesec = (root.flags_union() & (FLG_FRAC | FLG_DESEC | FLG_VEILED)) == 0;
    sort_ranked_lines_with_tie_break(&mut ranked, root_unfrac_undesec, risk, eff_cpd);
    // Risk / Brick-Downside Calibration:
    // Promote STOP ahead of risky gambles (`expected_downside_d > 0.25`) unless
    // `gain_d > max(min_gain_d, 0.015 * cur_val, 0.08 * expected_downside_d)`.
    // Zero-downside open-slot moves (`expected_downside_d <= 0.25`) stay unaffected!
    if let Some(stop_idx) = ranked.iter().position(|l| l.kind == "STOP")
        && stop_idx > 0
    {
        let mut keep_above = Vec::with_capacity(stop_idx);
        let mut demote_below = Vec::new();
        let tail = ranked.split_off(stop_idx);
        let mut tail_iter = tail.into_iter();
        let stop_line = tail_iter.next().unwrap();
        for line in ranked {
            let ds = downsides_by_key
                .get(&(line.kind.clone(), line.action.clone()))
                .copied()
                .unwrap_or(0.0);
            let min_req_gain = min_gain_d.max(0.015 * cur_val).max(0.08 * ds);
            if ds > 0.25 && line.gain_d <= min_req_gain && line.kind != "UNVEIL_NO_ECHO" {
                demote_below.push(line);
            } else {
                keep_above.push(line);
            }
        }
        ranked = keep_above;
        ranked.push(stop_line);
        ranked.extend(demote_below);
        ranked.extend(tail_iter);
    }
    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01;

    ExpectimaxOutput {
        engine: format!("Rust Expectimax (20-Slot) + {}", valuator.label()),
        current_value_d: cur_val,
        current_floor_q30_d: cur_q30,
        current_median_q50_d: cur_q50,
        depth,
        states_evaluated: eng.memo.len(),
        elapsed_ms,
        ranked_lines: ranked,
    }
}

pub fn run_expectimax(
    root: CraftState,
    meta: ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    depth: u8,
) -> ExpectimaxOutput {
    run_expectimax_with_valuator(root, meta, pr, pools, &GbdtValuator(bank), depth)
}

// =========================================================================
// Engine 2: Native Rust Infinite-Horizon Howard Policy Iteration (BiCGSTAB + xoshiro256**)
// =========================================================================
type ActionEdges = (Action, Vec<(f64, usize)>);
type PolicyAdj = [Vec<ActionEdges>];

fn solve_linear_policy(n: usize, adj: &PolicyAdj, pol_idx: &[usize], rhs: &[f64], x: &mut [f64]) {
    let mut inv_d = vec![1.0f64; n];
    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        if act.kind != ACT_STOP && !edges.is_empty() {
            let mut p_self = 0.0f64;
            for &(p, ns) in edges {
                if ns == s {
                    p_self += p;
                }
            }
            inv_d[s] = 1.0 / (1.0 - p_self).max(1e-9);
        }
    }

    let matvec = |v: &[f64], out: &mut [f64]| {
        for s in 0..n {
            let (act, ref edges) = adj[s][pol_idx[s]];
            if act.kind == ACT_STOP || edges.is_empty() {
                out[s] = v[s];
            } else {
                let mut acc = v[s];
                for &(p, ns) in edges {
                    acc -= p * v[ns];
                }
                out[s] = acc;
            }
        }
    };

    let mut r = vec![0.0f64; n];
    let mut ax = vec![0.0f64; n];
    matvec(x, &mut ax);
    let mut norm_b = 0.0f64;
    for s in 0..n {
        r[s] = rhs[s] - ax[s];
        norm_b += rhs[s] * rhs[s];
    }
    let tol = 1e-10 * norm_b.sqrt().max(1.0);
    let r_hat = r.clone();

    let mut p = vec![0.0f64; n];
    let mut v = vec![0.0f64; n];
    let mut y = vec![0.0f64; n];
    let mut z = vec![0.0f64; n];
    let mut s_vec = vec![0.0f64; n];
    let mut t = vec![0.0f64; n];

    let mut rho_old = 1.0f64;
    let mut alpha = 1.0f64;
    let mut omega = 1.0f64;
    let mut converged = false;

    for _ in 0..250 {
        let r_norm: f64 = r.iter().map(|&rv| rv * rv).sum();
        if r_norm.sqrt() <= tol {
            converged = true;
            break;
        }
        let rho: f64 = r_hat.iter().zip(r.iter()).map(|(&a, &b)| a * b).sum();
        if rho.abs() < 1e-30 || omega.abs() < 1e-30 {
            break;
        }

        let beta = (rho / rho_old) * (alpha / omega);
        for i in 0..n {
            p[i] = r[i] + beta * (p[i] - omega * v[i]);
            y[i] = inv_d[i] * p[i];
        }
        matvec(&y, &mut v);

        let denom: f64 = r_hat.iter().zip(v.iter()).map(|(&a, &b)| a * b).sum();
        if denom.abs() < 1e-30 {
            break;
        }
        alpha = rho / denom;

        let mut s_norm = 0.0f64;
        for i in 0..n {
            s_vec[i] = r[i] - alpha * v[i];
            s_norm += s_vec[i] * s_vec[i];
        }
        if s_norm.sqrt() <= tol {
            for i in 0..n {
                x[i] += alpha * y[i];
            }
            converged = true;
            break;
        }

        for i in 0..n {
            z[i] = inv_d[i] * s_vec[i];
        }
        matvec(&z, &mut t);

        let mut tt = 0.0f64;
        let mut ts = 0.0f64;
        for i in 0..n {
            tt += t[i] * t[i];
            ts += t[i] * s_vec[i];
        }
        if tt.abs() < 1e-30 {
            break;
        }
        omega = ts / tt;

        for i in 0..n {
            x[i] += alpha * y[i] + omega * z[i];
            r[i] = s_vec[i] - omega * t[i];
        }
        rho_old = rho;
    }

    if !converged {
        for _ in 0..3000 {
            let mut max_d = 0.0f64;
            for s in 0..n {
                let (act, ref edges) = adj[s][pol_idx[s]];
                let new_v = if act.kind == ACT_STOP || edges.is_empty() {
                    rhs[s]
                } else {
                    let mut acc = rhs[s];
                    for &(p, ns) in edges {
                        if ns != s {
                            acc += p * x[ns];
                        }
                    }
                    acc * inv_d[s]
                };
                let diff = (new_v - x[s]).abs();
                if diff > max_d {
                    max_d = diff;
                }
                x[s] = new_v;
            }
            if max_d < 1e-9 {
                break;
            }
        }
    }
}

struct Xoshiro256 {
    s: [u64; 4],
}

impl Xoshiro256 {
    fn new(seed: u64) -> Self {
        let mut z = seed;
        let mut splitmix = || {
            z = z.wrapping_add(0x9e3779b97f4a7c15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
            x ^ (x >> 31)
        };
        Self {
            s: [splitmix(), splitmix(), splitmix(), splitmix()],
        }
    }

    #[inline]
    fn next_f64(&mut self) -> f64 {
        let res = (self.s[1].wrapping_mul(5)).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        ((res >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

struct MdpFrontierExpectimax<'a> {
    meta: ItemMeta,
    pools: &'a ModPools,
    bank: Option<&'a GbdtBank>,
    act_ctx: MdpActionCtx<'a>,
    memo: FastMap<ExpKey, f64>,
    scratch: MdpScratch,
    scratch_acts: Vec<Vec<Action>>,
    scratch_trans: Vec<Vec<(f64, CraftState)>>,
    nodes_left: usize,
}

impl<'a> MdpFrontierExpectimax<'a> {
    #[inline]
    fn eval_q50(&mut self, st: &CraftState) -> f64 {
        let sh = st.fx_hash();
        if let Some(&v) = self.act_ctx.state_eval_cache.get(*st, sh) {
            return v;
        }
        let (fh, len) =
            eval_feature_hash_and_vec(st, &self.meta, false, &mut self.act_ctx.feat_buf);
        let p50 = if let Some(&v) = self.act_ctx.eval_cache.get(fh, fh.0) {
            v
        } else {
            let val = GbdtValuator(self.bank);
            let raw_q50 =
                val.eval_q50_with_features(st, &self.meta, &self.act_ctx.feat_buf, len);
            let floor = effective_base_floor_d_fast(
                st,
                &self.meta,
                &val,
                self.act_ctx.chaos_c,
                self.act_ctx.rpr.cpd,
            );
            let eff_fin = if st.astrid_socketed
                || st.has_crafted_chase()
                || matches!(self.meta.slot_id, SLOT_RING | SLOT_AMULET)
            {
                compute_finishing_cost_for_state(st, &self.meta, self.act_ctx.pr).total_div
            } else {
                self.act_ctx.finishing_cost_div
            };
            let net = apply_finishing_cost_net(raw_q50, eff_fin, floor, self.meta.slot_id);
            self.act_ctx.eval_cache.insert(fh, fh.0, net, |k| k.0);
            net
        };
        self.act_ctx
            .state_eval_cache
            .insert(*st, sh, p50, |k| k.fx_hash());
        p50
    }

    fn solve(&mut self, st: CraftState, d: u8) -> f64 {
        if d == 0 || self.nodes_left == 0 {
            let flg = st.flags_union();
            if (flg & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                let ek = ExpKey { st, d: 0 };
                let eh = ek.hash();
                if let Some(&v) = self.memo.get(ek, eh) {
                    return v;
                }
                let reveal_act = Action {
                    kind: if (flg & FLG_VEILED) != 0 {
                        ACT_UNVEIL_NO_ECHO
                    } else {
                        ACT_UNVEIL_FM
                    },
                    grade_perfect: false,
                    target_idx: -1,
                    cost_d: 0.0,
                };
                let mut trans = self
                    .scratch_trans
                    .pop()
                    .unwrap_or_else(|| Vec::with_capacity(32));
                mdp_transitions(
                    &st,
                    &reveal_act,
                    &self.meta,
                    self.pools,
                    &mut self.scratch,
                    &mut trans,
                );
                let v = if !trans.is_empty() {
                    let mut ev = 0.0f64;
                    for &(p, ns) in &trans {
                        ev += p * self.eval_q50(&ns);
                    }
                    ev
                } else {
                    self.eval_q50(&st)
                };
                self.scratch_trans.push(trans);
                self.memo.insert(ek, eh, v, |k| k.hash());
                return v;
            }
            return self.eval_q50(&st);
        }
        let ek = ExpKey { st, d };
        let eh = ek.hash();
        if let Some(&v) = self.memo.get(ek, eh) {
            return v;
        }
        self.nodes_left -= 1;
        let mut best_v = self.eval_q50(&st);
        let mut acts = self
            .scratch_acts
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(20));
        mdp_legal_actions(
            &st,
            &self.meta,
            self.pools,
            self.bank,
            false,
            &mut self.act_ctx,
            &mut acts,
        );
        let mut trans = self
            .scratch_trans
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(32));

        for &act in &acts {
            if act.kind == ACT_STOP {
                continue;
            }
            mdp_transitions(&st, &act, &self.meta, self.pools, &mut self.scratch, &mut trans);
            if trans.is_empty() {
                continue;
            }
            let next_d = if matches!(act.kind, ACT_TRANSMUTE | ACT_AUGMENT) {
                d
            } else {
                d - 1
            };
            let mut ev = -act.cost_d;
            if next_d == 0 {
                for &(p, ns) in &trans {
                    ev += p
                        * if (ns.flags_union() & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                            self.solve(ns, 0)
                        } else {
                            self.eval_q50(&ns)
                        };
                }
            } else {
                for &(p, ns) in &trans {
                    ev += p * self.solve(ns, next_d);
                }
            }
            if ev > best_v + 1e-6 {
                best_v = ev;
            }
        }
        self.scratch_acts.push(acts);
        self.scratch_trans.push(trans);
        self.memo.insert(ek, eh, best_v, |k| k.hash());
        best_v
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_mdp(
    root: CraftState,
    meta: ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    bank: Option<&GbdtBank>,
    max_states: usize,
    max_iters: usize,
    rollout_trials: usize,
) -> MdpSummary {
    let t0 = std::time::Instant::now();
    let max_states = max_states.max(1);
    let r0 = abstract_state(&root);

    let mut states: Vec<CraftState> = Vec::with_capacity(max_states);
    states.push(r0);
    let mut depth_of: Vec<u8> = Vec::with_capacity(max_states);
    depth_of.push(0);
    let mut mass_of: Vec<u64> = Vec::with_capacity(max_states);
    mass_of.push(1_000_000_000u64);
    let mut idx_of: FastMap<CraftState, usize> =
        FastMap::with_capacity(max_states, CraftState::empty(), 0);
    idx_of.insert(r0, r0.fx_hash(), 0, |k| k.fx_hash());
    let mut adj: Vec<Vec<ActionEdges>> = vec![Vec::new(); max_states];
    let mut expanded: Vec<bool> = vec![false; max_states];
    let mut truncated: Vec<bool> = vec![false; max_states];
    // Priority key: (depth_tier, mass_u, sid) so ALL depth-1 children of root expand before
    // deep subtrees can starve low-branching vs high-branching root actions (P0-4).
    let mut heap: BinaryHeap<(u8, u64, usize)> = BinaryHeap::with_capacity(max_states);
    heap.push((u8::MAX, 1_000_000_000u64, 0usize));

    let mut acts = Vec::with_capacity(24);
    let mut act_ctx = MdpActionCtx::new(&meta, pr, pools);
    let mut scratch = MdpScratch {
        pbuf: Vec::with_capacity(28),
        pbuf2: Vec::with_capacity(28),
        raw: Vec::with_capacity(64),
    };
    let mut trans = Vec::with_capacity(64);

    while let Some((_tier, mass_u, sid)) = heap.pop() {
        if expanded[sid] {
            continue;
        }
        expanded[sid] = true;
        if states.len() >= max_states && depth_of[sid] >= 2 {
            truncated[sid] = true;
            continue;
        }
        let st = states[sid];
        mdp_legal_actions(&st, &meta, pools, bank, sid == 0, &mut act_ctx, &mut acts);
        acts.sort_by_key(|a| match a.kind {
            ACT_STOP
            | ACT_TRANSMUTE
            | ACT_AUGMENT
            | ACT_G_ESSENCE
            | ACT_UPGRADE_FM
            | ACT_ANNUL
            | ACT_CHAOS_1C
            | ACT_UNVEIL_FM
            | ACT_UNVEIL_NO_ECHO
            | ACT_ESSENCE_RARE
            | ACT_ELDRA
            | ACT_RIB_S
            | ACT_RIB_P
            | ACT_OMEN_LIGHT
            | ACT_FRACTURE => 0u8,
            _ => 1u8,
        });
        let mass_f = (mass_u as f64) * 1e-9;
        let mut acts_out: Vec<ActionEdges> = Vec::with_capacity(acts.len());
        for &act in &acts {
            if act.kind == ACT_STOP {
                acts_out.push((act, Vec::new()));
                continue;
            }
            // On a 1-mod Magic root (sid == 0), do not penalize AUGMENT with an extra Rare-crafting
            // depth hop so AUGMENT->REGAL/G_ESSENCE competes at the exact same BFS tier (depth 1)
            // as direct REGAL/G_ESSENCE without blowing up Normal->Transmute->Augment fan-out!
            let edge_depth = if sid == 0 && act.kind == ACT_AUGMENT {
                0
            } else {
                depth_of[sid].saturating_add(1)
            };
            mdp_transitions(&st, &act, &meta, pools, &mut scratch, &mut trans);
            if trans.is_empty() {
                continue;
            }
            let mut edges: Vec<(f64, usize)> = Vec::with_capacity(trans.len());
            let mut overflow = false;
            for &(p, ns) in &trans {
                let nh = ns.fx_hash();
                let nid = if let Some(&id) = idx_of.get(ns, nh) {
                    id
                } else {
                    if states.len() >= max_states {
                        overflow = true;
                        break;
                    }
                    let id = states.len();
                    idx_of.insert(ns, nh, id, |k| k.fx_hash());
                    states.push(ns);
                    depth_of.push(edge_depth);
                    let child_tier = if ns.is_normal() || ns.is_magic() {
                        u8::MAX.saturating_sub(edge_depth.min(2))
                    } else {
                        u8::MAX.saturating_sub(edge_depth.saturating_add(1).min(3))
                    };
                    let p_prio = if depth_of[sid] <= 1 { p.sqrt() } else { p };
                    let cm = ((mass_f * p_prio * 0.90) * 1e9).round() as u64;
                    let cm_clamped = cm.max(1);
                    mass_of.push(cm_clamped);
                    heap.push((child_tier, cm_clamped, id));
                    id
                };
                edges.push((p, nid));
            }
            if overflow {
                truncated[sid] = true;
            } else if !edges.is_empty() {
                acts_out.push((act, edges));
            }
        }
        adj[sid] = acts_out;
    }

    let stop_act = Action::stop();
    let n = states.len();
    adj.truncate(n);
    expanded.truncate(n);
    truncated.truncate(n);
    for (s, slot) in adj.iter_mut().enumerate() {
        if !expanded[s] {
            truncated[s] = true;
        }
        if slot.is_empty() {
            slot.push((stop_act, Vec::new()));
        }
    }

    let mut q30_vals = vec![0.0f64; n];
    let mut q50_vals = vec![0.0f64; n];
    let mut eval_cache: FastMap<(u64, u64), (f64, f64)> =
        FastMap::with_capacity(4096, (u64::MAX, u64::MAX), (0.0, 0.0));
    for i in 0..n {
        let fh = eval_feature_hash(&states[i], &meta);
        let (f30, f50) = if let Some(&hit) = eval_cache.get(fh, fh.0) {
            hit
        } else {
            let v = eval_terminal_net(&states[i], &meta, bank, pr);
            eval_cache.insert(fh, fh.0, v, |k| k.0);
            v
        };
        q30_vals[i] = f30;
        q50_vals[i] = f50;
    }

    // P0-4: Evaluate truncated frontier states with a fast shared-memo bounded Expectimax fallback
    // (depth = 2) so budget truncation NEVER collapses frontier states to immediate STOP value.
    let mut term_q50 = q50_vals.clone();
    let mut term_q30 = q30_vals.clone();
    let any_truncated = (1..n).any(|s| truncated[s]);
    if any_truncated {
        let mut f_eng = MdpFrontierExpectimax {
            meta,
            pools,
            bank,
            act_ctx,
            memo: FastMap::with_capacity(
                16384,
                ExpKey {
                    st: CraftState::empty(),
                    d: 255,
                },
                0.0,
            ),
            scratch,
            scratch_acts: Vec::with_capacity(4),
            scratch_trans: Vec::with_capacity(4),
            nodes_left: 20_000,
        };
        let mut frontier: Vec<usize> = (1..n).filter(|&s| truncated[s]).collect();
        // Evaluate highest-probability shallow frontier states FIRST so budget never runs out
        // on low-mass tail states while starving AUGMENT -> G_ESSENCE / REGAL branches!
        frontier.sort_unstable_by(|&a, &b| {
            depth_of[a]
                .cmp(&depth_of[b])
                .then_with(|| mass_of[b].cmp(&mass_of[a]))
                .then_with(|| states[a].len.cmp(&states[b].len))
        });
        for s in frontier {
            if f_eng.nodes_left == 0 {
                break;
            }
            let st_s = states[s];
            // Normal/Magic states and shallow Rare states (depth <= 1, len <= 3) get d=2;
            // deeper/larger Rare frontier states get fast 1-step lookahead (d=1) so the 20k
            // budget covers hundreds of high-mass branches instead of burning out on 50 tail states.
            let fallback_d = if st_s.is_normal() || st_s.is_magic() || (depth_of[s] <= 1 && st_s.len <= 3) {
                2u8
            } else {
                1u8
            };
            let fv = f_eng.solve(st_s, fallback_d);
            if fv > term_q50[s] + 1e-6 {
                let ratio = if q50_vals[s] > 1e-6 {
                    (q30_vals[s] / q50_vals[s]).clamp(0.5, 1.0)
                } else {
                    0.75
                };
                term_q50[s] = fv;
                term_q30[s] = q30_vals[s].max((fv * ratio).min(fv));
            }
        }
    }

    let mut pol_idx: Vec<usize> = (0..n)
        .map(|s| {
            adj[s]
                .iter()
                .position(|(a, _)| a.kind == ACT_STOP)
                .unwrap_or(0)
        })
        .collect();
    let mut v = term_q50.clone();
    let mut rhs = vec![0.0f64; n];
    let mut iters = 0usize;

    for it in 1..=max_iters {
        iters = it;
        let mut changed = 0usize;
        for s in 0..n {
            let cur_ai = pol_idx[s];
            let mut best_ai = cur_ai;
            let cur_q = {
                let (act, ref edges) = adj[s][cur_ai];
                if act.kind == ACT_STOP || edges.is_empty() {
                    term_q50[s]
                } else {
                    let mut qv = -act.cost_d;
                    for &(p, ns) in edges {
                        qv += p * v[ns];
                    }
                    qv
                }
            };
            let mut best_q = cur_q;
            for (ai, (act, edges)) in adj[s].iter().enumerate() {
                let qv = if act.kind == ACT_STOP || edges.is_empty() {
                    term_q50[s]
                } else {
                    let mut acc = -act.cost_d;
                    for &(p, ns) in edges {
                        acc += p * v[ns];
                    }
                    acc
                };
                if qv > best_q + 1e-6 {
                    best_q = qv;
                    best_ai = ai;
                }
            }
            if best_ai != cur_ai {
                pol_idx[s] = best_ai;
                changed += 1;
            }
        }
        if changed == 0 {
            break;
        }
        for s in 0..n {
            let (act, ref edges) = adj[s][pol_idx[s]];
            rhs[s] = if act.kind == ACT_STOP || edges.is_empty() {
                term_q50[s]
            } else {
                -act.cost_d
            };
        }
        solve_linear_policy(n, &adj, &pol_idx, &rhs, &mut v);
    }

    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        rhs[s] = if act.kind == ACT_STOP || edges.is_empty() {
            term_q50[s]
        } else {
            -act.cost_d
        };
    }
    solve_linear_policy(n, &adj, &pol_idx, &rhs, &mut v);

    let mut c_rhs = vec![0.0f64; n];
    let mut m2_rhs = vec![0.0f64; n];
    let mut fl_rhs = vec![0.0f64; n];
    for s in 0..n {
        let (act, ref edges) = adj[s][pol_idx[s]];
        if act.kind == ACT_STOP || edges.is_empty() {
            c_rhs[s] = 0.0;
            m2_rhs[s] = term_q50[s] * term_q50[s];
            fl_rhs[s] = term_q30[s];
        } else {
            let r = -act.cost_d;
            c_rhs[s] = act.cost_d;
            m2_rhs[s] = 2.0 * r * v[s] - r * r;
            fl_rhs[s] = r;
        }
    }
    let mut c_vec = vec![0.0f64; n];
    let mut m2_vec: Vec<f64> = v.iter().map(|&x| x * x).collect();
    let mut v_floor = term_q30.clone();
    solve_linear_policy(n, &adj, &pol_idx, &c_rhs, &mut c_vec);
    solve_linear_policy(n, &adj, &pol_idx, &m2_rhs, &mut m2_vec);
    solve_linear_policy(n, &adj, &pol_idx, &fl_rhs, &mut v_floor);
    let mut s_std = vec![0.0f64; n];
    for s in 0..n {
        s_std[s] = (m2_vec[s] - v[s] * v[s]).max(0.0).sqrt();
        if v_floor[s] > v[s] {
            v_floor[s] = v[s];
        }
    }

    let rollout = if rollout_trials > 0 {
        let mut rng = Xoshiro256::new(42);
        let mut nets = Vec::with_capacity(rollout_trials);
        let mut spends = Vec::with_capacity(rollout_trials);
        let mut exits = Vec::with_capacity(rollout_trials);
        let mut hit30 = 0usize;
        for _ in 0..rollout_trials {
            let mut cur = 0usize;
            let mut sp = 0.0f64;
            for _ in 0..500 {
                let (act, ref edges) = adj[cur][pol_idx[cur]];
                if act.kind == ACT_STOP || edges.is_empty() {
                    break;
                }
                sp += act.cost_d;
                let u = rng.next_f64();
                let mut acc = 0.0f64;
                let mut nxt = edges[edges.len() - 1].1;
                for &(p, ns) in edges {
                    acc += p;
                    if u <= acc {
                        nxt = ns;
                        break;
                    }
                }
                cur = nxt;
            }
            let ex = term_q50[cur];
            if ex >= 30.0 {
                hit30 += 1;
            }
            exits.push(ex);
            spends.push(sp);
            nets.push(ex - sp);
        }
        nets.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        spends.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        exits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        let pct = |arr: &[f64], q: f64| -> f64 {
            let idx = (((arr.len() - 1) as f64 * q).round() as usize).min(arr.len() - 1);
            (arr[idx] * 100.0).round() * 0.01
        };
        RiskRollout {
            p10_net_d: pct(&nets, 0.10),
            p50_net_d: pct(&nets, 0.50),
            p90_net_d: pct(&nets, 0.90),
            p50_spend_d: pct(&spends, 0.50),
            p90_spend_d: pct(&spends, 0.90),
            p90_exit_d: pct(&exits, 0.90),
            pct_hit_30d: ((hit30 as f64) * 100.0 / (rollout_trials as f64) * 10.0).round() * 0.1,
        }
    } else {
        RiskRollout {
            p10_net_d: 0.0,
            p50_net_d: 0.0,
            p90_net_d: 0.0,
            p50_spend_d: 0.0,
            p90_spend_d: 0.0,
            p90_exit_d: 0.0,
            pct_hit_30d: 0.0,
        }
    };

    let cur_val = q50_vals[0];
    let cur_floor = q30_vals[0];
    let mut ranked: Vec<RawRankedLine> = Vec::with_capacity(adj[0].len());
    for (act, edges) in &adj[0] {
        let lbl = action_label_with_pools(&states[0], act, &meta, pr, Some(pools));
        let kstr = action_kind_str(act.kind).to_string();
        if act.kind == ACT_STOP || edges.is_empty() {
            ranked.push(stop_ranked_line(lbl, &states[0], &meta, cur_val, cur_floor, true));
            continue;
        }
        let mut q_ev = -act.cost_d;
        let mut q_fl = -act.cost_d;
        let mut q_sp = act.cost_d;
        let mut pv = 0.0f64;
        let mut m2_after = 0.0f64;
        for &(p, ns) in edges {
            q_ev += p * v[ns];
            q_fl += p * v_floor[ns];
            q_sp += p * c_vec[ns];
            pv += p * v[ns];
            m2_after += p * (s_std[ns] * s_std[ns] + v[ns] * v[ns]);
        }
        let r_s = -act.cost_d;
        let q_std = (r_s * r_s + 2.0 * r_s * pv + m2_after - q_ev * q_ev)
            .max(0.0)
            .sqrt();

        let mut raw_outs: Vec<RawOutcomeEntry> = Vec::with_capacity(edges.len());
        for &(p, ns) in edges {
            let (nb_act, nb_edges) = &adj[ns][pol_idx[ns]];
            let nb = if nb_act.kind == ACT_STOP {
                "STOP".to_string()
            } else {
                action_label_with_pools(&states[ns], nb_act, &meta, pr, Some(pools))
            };
            let mut next_steps: Vec<String> = Vec::with_capacity(2);
            if nb_act.kind == ACT_STOP {
                next_steps.push("Sell As-Is".to_string());
            } else {
                next_steps.push(concise_action_label_with_prices(
                    &states[ns],
                    nb_act,
                    &meta,
                    pr,
                    Some(pools),
                ));
                let mut step2_weights: Vec<(String, f64)> = Vec::new();
                for &(p2, ns2) in nb_edges {
                    let nb_act2 = &adj[ns2][pol_idx[ns2]].0;
                    if nb_act2.kind != ACT_STOP {
                        add_weighted_key(
                            &mut step2_weights,
                            concise_action_label_with_prices(
                                &states[ns2],
                                nb_act2,
                                &meta,
                                pr,
                                Some(pools),
                            ),
                            p2,
                        );
                    }
                }
                step2_weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                if let Some((top2, p2_tot)) = step2_weights.first()
                    && *p2_tot >= 0.20
                {
                    next_steps.push(top2.clone());
                }
            }
            let (removed, added) = diff_craft_states(&states[0], &states[ns]);
            raw_outs.push(RawOutcomeEntry {
                prob: p,
                es_proj: projected_es(&states[ns], &meta, false),
                ev_from_here_d: v[ns],
                next_best: nb,
                next_steps,
                removed,
                added,
            });
        }
        let (unveil_picks, unveil_pick_hint) =
            compute_unveil_pick_targets(act.kind, &meta, &raw_outs, pr.effective_cpd());
        let outs = summarize_raw_outcomes(act, cur_val, &meta, raw_outs);
        let target_mods = action_target_mods(&states[0], act, &meta);
        ranked.push(RawRankedLine {
            action: lbl,
            kind: kstr,
            cost_d: if act.cost_d > 0.0 {
                ((act.cost_d * 10_000.0).round() * 0.0001).max(0.0001)
            } else {
                0.0
            },
            ev_d: (q_ev * 100.0).round() * 0.01,
            floor_ev_d: Some((q_fl.min(q_ev) * 100.0).round() * 0.01),
            gain_d: ((q_ev - cur_val) * 100.0).round() * 0.01,
            exp_total_spend_d: Some((q_sp * 100.0).round() * 0.01),
            std_d: Some((q_std * 100.0).round() * 0.01),
            outcomes: outs,
            target_mods,
            unveil_picks,
            unveil_pick_hint,
        });
    }
    let empty_map: HashMap<(String, String), f64> = HashMap::new();
    dedup_stacked_forgemark_pairs(&mut ranked, &empty_map, &empty_map);
    let root_unfrac_undesec =
        (states[0].flags_union() & (FLG_FRAC | FLG_DESEC | FLG_VEILED)) == 0;
    sort_ranked_lines_with_tie_break(
        &mut ranked,
        root_unfrac_undesec,
        SolverRiskConfig::default(),
        pr.effective_cpd(),
    );

    let mut pareto_frontier: Vec<ParetoMove> = Vec::new();
    let mut min_std = f64::INFINITY;
    for r in &ranked {
        let r_std = r.std_d.unwrap_or(0.0);
        if r_std < min_std - 0.25 {
            pareto_frontier.push(ParetoMove {
                action: r.action.clone(),
                kind: r.kind.clone(),
                ev_d: r.ev_d,
                floor_ev_d: r.floor_ev_d.unwrap_or(r.ev_d),
                std_d: r_std,
                exp_total_spend_d: r.exp_total_spend_d.unwrap_or(0.0),
            });
            min_std = r_std;
        }
    }

    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() * 0.01;
    MdpSummary {
        engine: "Rust Howard Policy Iteration (20-Slot BiCGSTAB) + Monotonic Quantile GBDT".into(),
        current_value_d: cur_val,
        current_floor_q30_d: cur_floor,
        optimal_ev_d: (v[0] * 100.0).round() * 0.01,
        optimal_floor_ev_d: (v_floor[0] * 100.0).round() * 0.01,
        optimal_exp_spend_d: (c_vec[0] * 100.0).round() * 0.01,
        optimal_std_d: (s_std[0] * 100.0).round() * 0.01,
        states_in_mdp: n,
        policy_iterations: iters,
        elapsed_ms,
        rollout,
        pareto_frontier,
        ranked_lines: ranked,
    }
}

