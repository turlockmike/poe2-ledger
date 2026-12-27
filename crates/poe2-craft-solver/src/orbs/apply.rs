//! State transition engine for composable PoE2 1.0 orb operations (`apply_orb_op`).

use super::*;

// =========================================================================
// Core Composable Primitives: Removal Selector + Weighted Pool Roll
// =========================================================================

/// Select the indices of all candidate modifiers targeted for removal by `sel` (uniformly chosen).
/// Also returns the minimum `ilvl` when `sel` is `LowestIlvl` (else `0`).
pub fn select_remove_indices(st: &CraftState, sel: RemoveSelector) -> ([usize; 6], usize, u8) {
    let mut idxs = [0usize; 6];
    let mut cnt = 0usize;
    match sel {
        RemoveSelector::AnyUnfrac(side_f) => {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & FLG_FRAC) == 0 && side_f.matches(mod_side(m)) {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, 0)
        }
        RemoveSelector::LowestIlvl(side_f) => {
            // Unrevealed Forgemark/Bloodmark veils (`FLG_FM_VEILED`) are NOT fractured yet and do NOT
            // shield or shift `Omen of Whittling` targeting.
            // If an unfractured candidate has `mod_ilvl == 0`:
            // - With `FLG_CRAFTED`, treat its effective ilvl as `1` (Essence/Crafted Whittle-magnet).
            // - Without `FLG_CRAFTED`, its true ilvl is unknown — bail conservatively (`cnt = 0, lo_i = 0`)
            //   so Whittling never claims deterministic targeting by silently skipping an unmapped mod.
            let skip_mask = FLG_FRAC | FLG_VEILED;
            let mut lo_i = 255u8;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & skip_mask) != 0 || !side_f.matches(mod_side(m)) {
                    continue;
                }
                let raw_il = mod_ilvl(m);
                let eff_il = if raw_il == 0 {
                    if (mod_flags(m) & FLG_CRAFTED) != 0 {
                        1u8
                    } else {
                        return (idxs, 0, 0);
                    }
                } else {
                    raw_il
                };
                if eff_il < lo_i {
                    lo_i = eff_il;
                }
            }
            if lo_i == 255 {
                return (idxs, 0, 255);
            }
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & skip_mask) != 0 || !side_f.matches(mod_side(m)) {
                    continue;
                }
                let raw_il = mod_ilvl(m);
                let eff_il = if raw_il == 0 { 1u8 } else { raw_il };
                if eff_il == lo_i {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, lo_i)
        }
        RemoveSelector::Desecrated => {
            for i in 0..(st.len as usize) {
                let f = mod_flags(st.mods[i]);
                if (f & (FLG_DESEC | FLG_VEILED)) != 0 && (f & FLG_FRAC) == 0 {
                    idxs[cnt] = i;
                    cnt += 1;
                    break;
                }
            }
            (idxs, cnt, 0)
        }
        RemoveSelector::ExplicitEleRes => {
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let mf = mod_flags(m);
                let f = mod_fam(m);
                if (mf & (FLG_FRAC | FLG_CRAFTED | FLG_VEILED | FLG_FM_VEILED)) == 0
                    && matches!(f, FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1)
                {
                    idxs[cnt] = i;
                    cnt += 1;
                }
            }
            (idxs, cnt, 0)
        }
    }
}

/// Add ONE random modifier from `pools` onto `base` according to `side`, `min_ilvl`, optional `catalyst_bit`,
/// and `fractured` flag, scaling all emitted probabilities by `prob_scale`.
/// When `dedup_linear` is false, entries are pushed directly (caller MUST call `coalesce_trans(out)`).
#[allow(clippy::too_many_arguments)]
fn roll_one_mod_raw_into(
    base: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    side: SideFilter,
    min_ilvl: u8,
    fractured: bool,
    catalyst_bit: u16,
    prob_scale: f64,
    dedup_linear: bool,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    #[inline]
    fn push_one(out: &mut Vec<(f64, CraftState)>, p: f64, ns: CraftState, dedup_linear: bool) {
        if dedup_linear {
            add_trans(out, p, ns);
        } else if p > 1e-12 {
            out.push((p, ns));
        }
    }
    let (open_p, open_s) = base.open_ps_for(meta);
    match side {
        SideFilter::Prefix if open_p == 0 => {}
        SideFilter::Suffix if open_s == 0 => {}
        SideFilter::Prefix => {
            let blk = base.prefix_blocked_mask_for(meta.slot_id);
            let (bg, bgn) = pools.blocked_group_ids(base, meta, 0);
            if catalyst_bit != 0 {
                pools.prefix_outcomes_catalysed_with_groups(min_ilvl, blk, &bg[..bgn], catalyst_bit, pbuf);
            } else {
                pools.prefix_outcomes_with_groups(min_ilvl, blk, &bg[..bgn], fractured, pbuf);
            }
            for &(pr, tok) in pbuf.iter() {
                push_one(out, prob_scale * pr, base.with_added(tok), dedup_linear);
            }
        }
        SideFilter::Suffix => {
            let sblk = base.suffix_blocked_mask();
            let (sbg, sbgn) = pools.blocked_group_ids(base, meta, 1);
            if catalyst_bit != 0 {
                pools.suffix_outcomes_catalysed_with_groups(min_ilvl, sblk, &sbg[..sbgn], catalyst_bit, pbuf);
            } else {
                pools.suffix_outcomes_with_groups(min_ilvl, sblk, &sbg[..sbgn], fractured, pbuf);
            }
            for &(pr, tok) in pbuf.iter() {
                push_one(out, prob_scale * pr, base.with_added(tok), dedup_linear);
            }
        }
        SideFilter::Any => {
            let p_open = open_p > 0;
            let s_open = open_s > 0;
            let blk = base.prefix_blocked_mask_for(meta.slot_id);
            let sblk = base.suffix_blocked_mask();
            let (pbg, pbgn) = pools.blocked_group_ids(base, meta, 0);
            let (sbg, sbgn) = pools.blocked_group_ids(base, meta, 1);
            if p_open {
                pools.prefix_outcomes_with_groups(min_ilvl, blk, &pbg[..pbgn], fractured, pbuf);
            } else {
                pbuf.clear();
            }
            if s_open {
                pools.suffix_outcomes_with_groups(min_ilvl, sblk, &sbg[..sbgn], fractured, pbuf2);
            } else {
                pbuf2.clear();
            }
            let p_w = if p_open && !pbuf.is_empty() {
                pools.unblocked_prefix_weight_with_groups(min_ilvl, blk, &pbg[..pbgn])
            } else {
                0.0
            };
            let s_w = if s_open && !pbuf2.is_empty() {
                pools.unblocked_suffix_weight_with_groups(min_ilvl, sblk, &sbg[..sbgn])
            } else {
                0.0
            };
            let tot = p_w + s_w;
            let p_share = if tot > 0.0 {
                p_w / tot
            } else if !pbuf.is_empty() && !pbuf2.is_empty() {
                0.5
            } else if !pbuf.is_empty() {
                1.0
            } else {
                0.0
            };
            if p_share > 0.0 {
                for &(pr, tok) in pbuf.iter() {
                    push_one(
                        out,
                        prob_scale * p_share * pr,
                        base.with_added(tok),
                        dedup_linear,
                    );
                }
            }
            if 1.0 - p_share > 0.0 {
                for &(pr, tok) in pbuf2.iter() {
                    push_one(
                        out,
                        prob_scale * (1.0 - p_share) * pr,
                        base.with_added(tok),
                        dedup_linear,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn roll_one_mod_into(
    base: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    side: SideFilter,
    min_ilvl: u8,
    fractured: bool,
    catalyst_bit: u16,
    prob_scale: f64,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    roll_one_mod_raw_into(
        base,
        meta,
        pools,
        side,
        min_ilvl,
        fractured,
        catalyst_bit,
        prob_scale,
        true,
        pbuf,
        pbuf2,
        out,
    );
}

// =========================================================================
// Unified Transition Engine (Replaces 874 lines of duplicated match arms!)
// =========================================================================

pub fn apply_orb_op(
    st: &CraftState,
    act: &Action,
    meta: &ItemMeta,
    pools: &ModPools,
    pbuf: &mut Vec<(f64, u64)>,
    pbuf2: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    out.clear();
    if act.kind == ACT_CHAOS_LOOP {
        return;
    }
    let cat = slot_category(meta.slot_id);
    let caps = resolve_caps(meta, Some(pools));
    let op = decode_orb_op(act, meta);
    let locked = meta.corrupted || st.is_unique() || meta.is_unique_item;
    if locked && !matches!(op, OrbOp::Stop) {
        return;
    }

    match op {
        OrbOp::Stop => out.push((1.0, *st)),

        OrbOp::Transmute { grade } => {
            let magic = st.as_magic();
            roll_one_mod_into(
                &magic,
                meta,
                pools,
                SideFilter::Any,
                grade.magic_min_ilvl(),
                false,
                0,
                1.0,
                pbuf,
                pbuf2,
                out,
            );
        }

        OrbOp::Augment { grade } => {
            let min_i = grade.magic_min_ilvl();
            let (p_cnt, s_cnt) = st.count_ps();
            let side = if p_cnt < 1 {
                SideFilter::Prefix
            } else if s_cnt < 1 {
                SideFilter::Suffix
            } else {
                out.push((1.0, *st));
                return;
            };
            roll_one_mod_into(st, meta, pools, side, min_i, false, 0, 1.0, pbuf, pbuf2, out);
            if out.is_empty() && min_i > 0 {
                roll_one_mod_into(st, meta, pools, side, 0, false, 0, 1.0, pbuf, pbuf2, out);
            }
        }

        OrbOp::Regal { grade } => {
            let rare = st.as_rare();
            roll_one_mod_into(
                &rare,
                meta,
                pools,
                SideFilter::Any,
                grade.rare_min_ilvl(),
                false,
                0,
                1.0,
                pbuf,
                pbuf2,
                out,
            );
        }

        OrbOp::Alchemy => apply_alchemy(st, meta, pools, pbuf, out),

        OrbOp::Exalt {
            grade,
            side,
            count,
            catalyst_idx,
        } => {
            let min_i = grade.rare_min_ilvl();
            let cat_bit = catalyst_idx
                .and_then(|ci| CATALYST_SPECS.get(ci))
                .map_or(0, |&(b, _)| b);
            if count <= 1 {
                roll_one_mod_raw_into(
                    st, meta, pools, side, min_i, false, cat_bit, 1.0, false, pbuf, pbuf2, out,
                );
                coalesce_trans(out);
            } else {
                let mut step1 = Vec::with_capacity(32);
                roll_one_mod_raw_into(
                    st, meta, pools, side, min_i, false, cat_bit, 1.0, false, pbuf, pbuf2, &mut step1,
                );
                coalesce_trans(&mut step1);
                if step1.len() > 24 {
                    prune_states_top_k(&mut step1, 24);
                }
                for &(pr1, ns1) in &step1 {
                    roll_one_mod_raw_into(
                        &ns1, meta, pools, side, min_i, false, cat_bit, pr1, false, pbuf, pbuf2, out,
                    );
                }
                coalesce_trans(out);
                if out.len() > 28 {
                    prune_states_top_k(out, 28);
                }
            }
        }

        // ONE unified Chaos transition handles Regular/Greater/Perfect Chaos,
        // Omen of Whittling, Sinistral/Dextral Erasure, AND stacked Whittling + Erasure!
        OrbOp::Chaos { grade, remove } => {
            let (idxs, cnt, _) = select_remove_indices(st, remove);
            if cnt == 0 {
                return;
            }
            let min_i = grade.rare_min_ilvl();
            let p_rem = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                let tmp = st.with_removed(idx);
                roll_one_mod_raw_into(
                    &tmp,
                    meta,
                    pools,
                    SideFilter::Any,
                    min_i,
                    false,
                    0,
                    p_rem,
                    false,
                    pbuf,
                    pbuf2,
                    out,
                );
            }
            coalesce_trans(out);
            if out.len() > 28 {
                prune_states_top_k(out, 28);
            }
        }

        // ONE unified Annul transition handles Plain Annul, Sinistral/Dextral Annul, and Omen of Light!
        OrbOp::Annul { remove } => {
            let (idxs, cnt, _) = select_remove_indices(st, remove);
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                add_trans(out, pr, st.with_removed(idx));
            }
        }

        OrbOp::Essence {
            idx,
            is_magic_upgrade,
            remove_side,
            ..
        } => {
            let Some(ess) = caps.essences.get(idx) else {
                return;
            };
            // Verified live PoE2 1.0: BOTH Greater Essences (Magic -> Rare) and Perfect/Corrupted
            // Essences (Rare -> Rare) stamp `FLG_CRAFTED`, consuming the 1/1 Crafted modifier cap.
            // `Essence of the Breach` (`+20% to Maximum Quality`) ALSO fractures its added mod
            // (`{ Fractured Crafted Prefix Modifier "Breachlord's" }`), making the item a
            // `Fractured Item` so NO Forgemark / Hide / Bloodvial / Fracturing Orb can be used
            // afterwards, and protecting `+20% Max Quality` from Annul/Chaos/Whittling!
            let is_breach = ess.name.eq_ignore_ascii_case("Essence of the Breach");
            if is_breach
                && (meta.fractured_item
                    || (st.flags_union() & (FLG_FRAC | FLG_FM_VEILED)) != 0)
            {
                return;
            }
            let flg = if is_breach {
                FLG_CRAFTED | FLG_FRAC
            } else {
                FLG_CRAFTED
            };
            let tok = pack_mod(ess.side, ess.fam, ess.tier, ess.ilvl, ess.val, flg);
            if is_magic_upgrade {
                out.push((1.0, st.as_rare().with_added(tok)));
                return;
            }
            let same_f = SideFilter::from_side(ess.side);
            let eff_remove_side = if remove_side == SideFilter::Any {
                same_f
            } else {
                remove_side
            };
            if eff_remove_side != same_f {
                // Cross-side Crystallisation requires an open slot on `ess.side`.
                let (op, os) = st.open_ps_for(meta);
                let open_same = if ess.side == 0 { op } else { os };
                if open_same == 0 {
                    return;
                }
            }
            let (idxs, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(eff_remove_side));
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &rm in idxs.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(rm, tok));
            }
        }

        OrbOp::SocketAstrid => {
            if !meta.corrupted
                && st.is_rare()
                && meta.sockets >= 2
                && st.eff_astrids_rune_sockets(meta) == 0
                && st.eff_crafted_mod_cap(meta) == 1
            {
                out.push((1.0, st.with_astrid_socketed()));
            }
        }

        OrbOp::Forgemark { kind, target_idx } => {
            if target_idx < 0 || (target_idx as usize) >= (st.len as usize) {
                return;
            }
            let idx = target_idx as usize;
            let m = st.mods[idx];
            match kind {
                ForgemarkKind::Upgrade => {
                    if meta.ilvl > 35 || mod_tier(m) < 2 {
                        return;
                    }
                    let (side, fam) = (mod_side(m), mod_fam(m));
                    let Some((new_t, new_ilvl, new_v)) =
                        pools.next_tier_upgrade(side, fam, mod_tier(m), mod_val(m))
                    else {
                        return;
                    };
                    let new_flg =
                        (mod_flags(m) & !(FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) | FLG_FRAC;
                    let upg =
                        pack_mod(side, fam, new_t, mod_ilvl(m).max(new_ilvl), new_v, new_flg);
                    out.push((1.0, st.with_replaced(idx, upg)));
                }
                ForgemarkKind::Bloodvial { is_sevira } => {
                    let fam = if is_sevira {
                        FAM_SEVIRA_VEIL
                    } else {
                        FAM_ELDRA_VEIL
                    };
                    let veil = pack_mod(1, fam, 0, 65, 0, FLG_FM_VEILED);
                    out.push((1.0, st.with_replaced(idx, veil)));
                }
                ForgemarkKind::Tier1 | ForgemarkKind::Tier35 | ForgemarkKind::Tier50 => {
                    if kind == ForgemarkKind::Tier1 && meta.ilvl > 64 {
                        return;
                    }
                    let fam = match kind {
                        ForgemarkKind::Tier1 => FAM_HIDE1_VEIL,
                        ForgemarkKind::Tier50 => FAM_HIDE50_VEIL,
                        _ => FAM_HIDE35_VEIL,
                    };
                    let veil = pack_mod(mod_side(m), fam, 0, 65, 0, FLG_FM_VEILED);
                    out.push((1.0, st.with_replaced(idx, veil)));
                }
            }
        }

        OrbOp::ForgemarkStacked2 {
            kind,
            target_idx1,
            target_idx2,
        } => {
            if target_idx1 < 0
                || target_idx2 < 0
                || target_idx1 == target_idx2
                || (target_idx1 as usize) >= (st.len as usize)
                || (target_idx2 as usize) >= (st.len as usize)
            {
                return;
            }
            let (i1, i2) = (target_idx1 as usize, target_idx2 as usize);
            let (m1, m2) = (st.mods[i1], st.mods[i2]);
            let locked_mask = FLG_FRAC | FLG_VEILED | FLG_FM_VEILED;
            if (mod_flags(m1) & locked_mask) != 0 || (mod_flags(m2) & locked_mask) != 0 {
                return;
            }
            let vfam = match kind {
                ForgemarkKind::Tier50 => FAM_HIDE50_VEIL,
                _ => FAM_HIDE35_VEIL,
            };
            let v1 = pack_mod(mod_side(m1), vfam, 0, 65, 0, FLG_FM_VEILED);
            let v2 = pack_mod(mod_side(m2), vfam, 0, 65, 0, FLG_FM_VEILED);
            let mut st_veiled = st.empty_preserving_meta();
            for i in 0..(st.len as usize) {
                if i == i1 {
                    st_veiled = st_veiled.with_added(v1);
                } else if i == i2 {
                    st_veiled = st_veiled.with_added(v2);
                } else {
                    st_veiled = st_veiled.with_added(st.mods[i]);
                }
            }
            apply_forgemark_reveal(&st_veiled, meta, cat, pools, &caps, true, pbuf, out);
        }

        OrbOp::RevealForgemarks => {
            apply_forgemark_reveal(st, meta, cat, pools, &caps, false, pbuf, out);
        }

        // ONE unified Desecration transition handles Preserved/Ancient/Gnawed + Prefix/Suffix + Abyssal Lords!
        OrbOp::Desecrate {
            bone,
            side,
            lord_idx,
        } => {
            if (bone == BoneGrade::Gnawed && meta.ilvl > 64)
                || (bone == BoneGrade::Ancient && meta.ilvl < 40)
            {
                return;
            }
            let vfam = match lord_idx {
                Some(0) => FAM_LORD_ULAMAN_VEIL,
                Some(1) => FAM_LORD_AMANAMU_VEIL,
                Some(_) => FAM_LORD_KURGAL_VEIL,
                None => match (bone, side) {
                    (BoneGrade::Ancient, 0) => FAM_DESEC_VEIL_ANC_P,
                    (BoneGrade::Ancient, _) => FAM_DESEC_VEIL_ANC_S,
                    (_, 0) => FAM_DESEC_VEIL_P,
                    _ => FAM_DESEC_VEIL,
                },
            };
            let veil = pack_mod(side, vfam, 0, 65, 0, FLG_DESEC | FLG_VEILED);
            let (open_p, open_s) = st.open_ps_for(meta);
            let open_same = if side == 0 { open_p } else { open_s };
            if open_same > 0 {
                out.push((1.0, st.with_added(veil)));
                return;
            }
            let side_f = SideFilter::from_side(side);
            let (idxs, cnt, _) = select_remove_indices(st, RemoveSelector::AnyUnfrac(side_f));
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                add_trans(out, pr, st.with_replaced(idx, veil));
            }
        }

        OrbOp::Unveil { echo } => {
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
            let blk = if side == 0 {
                base.prefix_blocked_mask_for(meta.slot_id)
            } else {
                base.suffix_blocked_mask()
            };
            let (bg, bgn) = pools.blocked_group_ids(&base, meta, side);
            pools.unveil_outcomes_with_opts(side, blk, &bg[..bgn], meta, echo, min_ilvl, lord_idx, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, base.with_added(tok));
            }
        }

        OrbOp::ResFlux { flux } => {
            if flux != ResFluxKind::Void {
                out.push((1.0, *st));
                return;
            }
            let (idxs, cnt, _) = select_remove_indices(st, RemoveSelector::ExplicitEleRes);
            if cnt == 0 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &idx in idxs.iter().take(cnt) {
                let m = st.mods[idx];
                let raw_t = mod_tier(m);
                let t = if raw_t == 0 { 4 } else { raw_t.clamp(1, 6) };
                let (c_ilvl, c_val) = pools
                    .tier_table
                    .iter()
                    .find(|&&(s, f, tt, _, _)| s == 1 && f == FAM_GOOD_CHAOS_RES && tt == t)
                    .map(|&(_, _, _, il, v)| (il.max(1), v))
                    .unwrap_or_else(|| {
                        let fallback_val = match t {
                            1 => 25u16,
                            2 => 21,
                            3 => 17,
                            4 => 14,
                            5 => 10,
                            _ => 7,
                        };
                        (mod_ilvl(m).max(16), fallback_val)
                    });
                // Preserve FLG_DESEC if a Desecrated single Ele Res was converted
                let new_flg = mod_flags(m);
                let chaos_tok = pack_mod(1, FAM_GOOD_CHAOS_RES, t, c_ilvl, c_val, new_flg);
                add_trans(out, pr, st.with_replaced(idx, chaos_tok));
            }
        }

        OrbOp::Fracture => {
            let mut idxs = [0usize; 6];
            let mut cnt = 0usize;
            for k in 0..(st.len as usize) {
                let m = st.mods[k];
                if (mod_flags(m) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
                    idxs[cnt] = k;
                    cnt += 1;
                }
            }
            if cnt < 4 {
                return;
            }
            let pr = 1.0 / (cnt as f64);
            for &k in idxs.iter().take(cnt) {
                let m = st.mods[k];
                add_trans(out, pr, st.with_replaced(k, m | (FLG_FRAC as u64)));
            }
        }

        OrbOp::EssenceDesecCycle {
            side,
            target_idx,
            min_ilvl,
            lord_idx,
            ..
        } => {
            if target_idx < 0 || (target_idx as usize) >= (st.len as usize) {
                return;
            }
            let base = st.with_removed(target_idx as usize);
            let blk = if side == 0 {
                base.prefix_blocked_mask_for(meta.slot_id)
            } else {
                base.suffix_blocked_mask()
            };
            let (bg, bgn) = pools.blocked_group_ids(&base, meta, side);
            pools.unveil_outcomes_with_opts(side, blk, &bg[..bgn], meta, false, min_ilvl, lord_idx, pbuf);
            for &(pr, tok) in pbuf.iter() {
                add_trans(out, pr, base.with_added(tok));
            }
        }
    }
}

fn apply_alchemy(
    st: &CraftState,
    meta: &ItemMeta,
    pools: &ModPools,
    pbuf: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    let mut rare = st.empty_preserving_meta().as_rare();
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FRAC) != 0 {
            rare = rare.with_added(m);
        }
    }
    let (cur_p, cur_s) = rare.count_ps();
    let (max_p, max_s) = meta.max_ps();
    let target_total = 4u8.min(max_p + max_s);
    let need = target_total.saturating_sub(cur_p + cur_s);
    if need == 0 {
        out.push((1.0, rare));
        return;
    }
    let combos: Vec<(f64, u8, u8)> = if cur_p == 0 && cur_s == 0 {
        if max_p >= 3 && max_s >= 3 {
            vec![(0.50, 2, 2), (0.25, 3, 1), (0.25, 1, 3)]
        } else {
            vec![(1.0, max_p.min(2), need.saturating_sub(max_p.min(2)))]
        }
    } else {
        let mut valid = Vec::new();
        for add_p in 0..=need {
            let add_s = need - add_p;
            if cur_p + add_p <= max_p && cur_s + add_s <= max_s {
                valid.push((add_p, add_s));
            }
        }
        let inv = if valid.is_empty() {
            0.0
        } else {
            1.0 / (valid.len() as f64)
        };
        valid.into_iter().map(|(ap, as_)| (inv, ap, as_)).collect()
    };
    let mut cur: Vec<(f64, CraftState)> = Vec::with_capacity(16);
    let mut nxt: Vec<(f64, CraftState)> = Vec::with_capacity(64);
    for &(combo_p, np, ns) in &combos {
        cur.clear();
        cur.push((1.0, rare));
        for _ in 0..np {
            nxt.clear();
            for &(p0, s0) in &cur {
                let (held, n) = pools.blocked_group_ids(&s0, meta, 0);
                let mask = s0.prefix_blocked_mask_for(meta.slot_id);
                pools.prefix_outcomes_with_groups(0, mask, &held[..n], false, pbuf);
                for &(dp, tok) in pbuf.iter() {
                    add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                }
            }
            prune_states_top_k(&mut nxt, 10);
            std::mem::swap(&mut cur, &mut nxt);
        }
        for _ in 0..ns {
            nxt.clear();
            for &(p0, s0) in &cur {
                let (held, n) = pools.blocked_group_ids(&s0, meta, 1);
                pools.suffix_outcomes_with_groups(0, s0.suffix_blocked_mask(), &held[..n], false, pbuf);
                for &(dp, tok) in pbuf.iter() {
                    add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                }
            }
            prune_states_top_k(&mut nxt, 12);
            std::mem::swap(&mut cur, &mut nxt);
        }
        for &(p_st, s_fin) in &cur {
            add_trans(out, combo_p * p_st, s_fin);
        }
    }
    prune_states_top_k(out, 24);
}

#[allow(clippy::too_many_arguments)]
fn apply_forgemark_reveal(
    st: &CraftState,
    meta: &ItemMeta,
    cat: u8,
    pools: &ModPools,
    caps: &SlotCapabilities,
    exact_two_mod: bool,
    pbuf: &mut Vec<(f64, u64)>,
    out: &mut Vec<(f64, CraftState)>,
) {
    let mut fm_mods = [0u64; 6];
    let mut fm_cnt = 0usize;
    let mut base = st.empty_preserving_meta();
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & FLG_FM_VEILED) != 0 {
            fm_mods[fm_cnt] = m;
            fm_cnt += 1;
        } else {
            base = base.with_added(m);
        }
    }
    if fm_cnt == 0 {
        return;
    }
    // Fast zero-allocation path for single Forgemark/Bloodmark reveal (~95% of calls).
    if fm_cnt == 1 {
        let vm = fm_mods[0];
        let vfam = mod_fam(vm);
        if vfam == FAM_ELDRA_VEIL || vfam == FAM_SEVIRA_VEIL {
            let bm_slice =
                if vfam == FAM_SEVIRA_VEIL && !caps.sevira_bloodmark_outcomes.is_empty() {
                    &caps.sevira_bloodmark_outcomes
                } else {
                    &caps.bloodmark_outcomes
                };
            if !bm_slice.is_empty() {
                for &(dp, tok) in bm_slice {
                    add_trans(out, dp, base.with_added(tok));
                }
            } else {
                let t_other = pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC);
                add_trans(out, 1.0, base.with_added(t_other));
            }
        } else {
            let mi = if cat == CAT_JEWEL || vfam == FAM_HIDE1_VEIL {
                0
            } else if vfam == FAM_HIDE50_VEIL {
                50
            } else {
                35
            };
            if mod_side(vm) == 1 {
                let (sbg, sbgn) = pools.blocked_group_ids(&base, meta, 1);
                pools.suffix_outcomes_with_groups(mi, base.suffix_blocked_mask(), &sbg[..sbgn], true, pbuf);
            } else {
                let (pbg, pbgn) = pools.blocked_group_ids(&base, meta, 0);
                pools.prefix_outcomes_with_groups(mi, base.prefix_blocked_mask_for(meta.slot_id), &pbg[..pbgn], true, pbuf);
            }
            for &(dp, tok) in pbuf.iter() {
                add_trans(out, dp, base.with_added(tok));
            }
        }
        return;
    }
    let mut cur: Vec<(f64, CraftState)> = vec![(1.0, base)];
    let mut nxt: Vec<(f64, CraftState)> = Vec::new();
    for (step, &vm) in fm_mods.iter().take(fm_cnt).enumerate() {
        nxt.clear();
        let vfam = mod_fam(vm);
        if vfam == FAM_ELDRA_VEIL || vfam == FAM_SEVIRA_VEIL {
            let bm_slice =
                if vfam == FAM_SEVIRA_VEIL && !caps.sevira_bloodmark_outcomes.is_empty() {
                    &caps.sevira_bloodmark_outcomes
                } else {
                    &caps.bloodmark_outcomes
                };
            if !bm_slice.is_empty() {
                for &(p0, s0) in &cur {
                    for &(dp, tok) in bm_slice {
                        add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                    }
                }
            } else {
                let t_other = pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC);
                for &(p0, s0) in &cur {
                    add_trans(&mut nxt, p0, s0.with_added(t_other));
                }
            }
        } else {
            let mi = if cat == CAT_JEWEL || vfam == FAM_HIDE1_VEIL {
                0
            } else if vfam == FAM_HIDE50_VEIL {
                50
            } else {
                35
            };
            let is_suffix = mod_side(vm) == 1;
            for &(p0, s0) in &cur {
                if is_suffix {
                    let (sbg, sbgn) = pools.blocked_group_ids(&s0, meta, 1);
                    pools.suffix_outcomes_with_groups(mi, s0.suffix_blocked_mask(), &sbg[..sbgn], true, pbuf);
                } else {
                    let (pbg, pbgn) = pools.blocked_group_ids(&s0, meta, 0);
                    pools.prefix_outcomes_with_groups(mi, s0.prefix_blocked_mask_for(meta.slot_id), &pbg[..pbgn], true, pbuf);
                }
                for &(dp, tok) in pbuf.iter() {
                    add_trans(&mut nxt, p0 * dp, s0.with_added(tok));
                }
            }
        }
        if fm_cnt == 2 {
            let cap = if exact_two_mod {
                if step == 0 { 24 } else { 48 }
            } else if step == 0 {
                18
            } else {
                36
            };
            prune_states_top_k(&mut nxt, cap);
        } else if fm_cnt >= 3 {
            let cap = if step + 1 < fm_cnt { 20 } else { 32 };
            prune_states_top_k(&mut nxt, cap);
        }
        std::mem::swap(&mut cur, &mut nxt);
    }
    for (p, s) in cur {
        add_trans(out, p, s);
    }
}

